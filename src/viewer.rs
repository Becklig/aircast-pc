//! Client spectateur : se connecte au partageur, s'authentifie, reçoit et
//! décode les trames JPEG.

use crate::audio::AudioPlayer;
use crate::control::ControlEvent;
use crate::net;
use crate::protocol::{
    read_audio_payload, read_frame_payload, read_packet_header, read_server_hello,
    read_server_hello_v4, read_server_hello_v5, write_ack, write_ack_v5,
    write_client_hello_code_v4, write_client_hello_code_v5, write_client_hello_token_v4,
    write_client_hello_token_v5, write_client_hello_version, write_control_event, PacketHeader,
    DEFAULT_PORT, PROTOCOL_VERSION, PROTOCOL_VERSION_ACK, PROTOCOL_VERSION_AUDIO,
    PROTOCOL_VERSION_CONTROL, PROTOCOL_VERSION_TRUST, STATUS_BAD_CODE, STATUS_BAD_TOKEN, STATUS_OK,
};
use std::io::{BufReader, BufWriter, ErrorKind};
use std::net::{Shutdown, SocketAddr, TcpStream, ToSocketAddrs};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};
use std::time::Duration;

const CONNECT_TIMEOUT: Duration = Duration::from_secs(5);
const HANDSHAKE_TIMEOUT: Duration = Duration::from_secs(5);

/// Dernière image décodée, prête à être affichée (RGB 8 bits, sans alpha).
#[derive(Debug)]
pub struct ReceivedFrame {
    pub width: u32,
    pub height: u32,
    /// Taille du JPEG reçu sur le réseau (pour les statistiques).
    pub jpeg_len: usize,
    pub rgb: Vec<u8>,
}

/// Méthode d'authentification demandée par le spectateur.
#[derive(Debug, Clone)]
pub enum ViewerAuth {
    Code(u32),
    Token { host_id: String, token: String },
}

/// Informations d'appairage renvoyées par un hôte v4 après une connexion.
#[derive(Debug, Clone)]
pub struct ViewerPairing {
    pub host_id: String,
    pub host_name: String,
    pub token: String,
}

#[derive(Debug)]
pub enum ViewerEvent {
    Connected {
        server_name: String,
        pairing: Option<ViewerPairing>,
    },
    TokenRejected {
        host_id: String,
    },
    Error(String),
}

/// Message sortant du spectateur, traité par un thread d'écriture dédié pour
/// ne jamais bloquer la réception/décodage vidéo ni le traitement des ACK.
enum Outgoing {
    Ack(u64),
    Control(ControlEvent),
}

/// État partagé du contrôle à distance côté spectateur.
#[derive(Default)]
struct ControlShared {
    supported: AtomicBool,
    allowed: AtomicBool,
    active: AtomicBool,
    outgoing: Mutex<Option<Sender<Outgoing>>>,
}

pub struct ViewerHandle {
    stop: Arc<AtomicBool>,
    stream: Arc<Mutex<Option<TcpStream>>>,
    /// Événements de connexion et d'erreur (peu nombreux).
    pub events: Receiver<ViewerEvent>,
    /// Dernière trame décodée. Une seule trame est conservée : si l'interface
    /// est en retard, les images intermédiaires sont remplacées par la plus
    /// récente au lieu de s'accumuler et de créer un retard croissant.
    latest: Arc<Mutex<Option<ReceivedFrame>>>,
    audio_packets: Arc<AtomicU64>,
    audio_error: Arc<Mutex<Option<String>>>,
    control: Arc<ControlShared>,
    thread: Option<JoinHandle<()>>,
}

impl ViewerHandle {
    /// Récupère la dernière trame décodée, si une nouvelle est arrivée.
    pub fn take_frame(&self) -> Option<ReceivedFrame> {
        self.latest.lock().unwrap_or_else(|e| e.into_inner()).take()
    }

    /// Nombre de paquets audio reçus depuis la connexion.
    pub fn audio_packets(&self) -> u64 {
        self.audio_packets.load(Ordering::Relaxed)
    }

    /// Dernière erreur de lecture audio, si la lecture est indisponible.
    pub fn audio_error(&self) -> Option<String> {
        self.audio_error
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
    }

    /// Indique si le protocole v5 (contrôle à distance) a été négocié.
    pub fn control_supported(&self) -> bool {
        self.control.supported.load(Ordering::Relaxed)
    }

    /// Indique si l'hôte autorise le contrôle à distance sur cette connexion.
    pub fn control_allowed(&self) -> bool {
        self.control.allowed.load(Ordering::Relaxed)
    }

    /// Indique si l'hôte signale une activité de contrôle en cours.
    pub fn control_active(&self) -> bool {
        self.control.active.load(Ordering::Relaxed)
    }

    /// Envoie un événement de contrôle dans la file d'écriture non bloquante.
    /// Renvoie `false` si la connexion n'utilise pas le protocole v5 ou si le
    /// canal d'écriture est fermé. L'autorisation hôte est vérifiée par le
    /// serveur, et par l'interface avant d'appeler cette méthode.
    pub fn send_control(&self, event: ControlEvent) -> bool {
        if !self.control.supported.load(Ordering::Relaxed)
            || !self.control.allowed.load(Ordering::Relaxed)
        {
            return false;
        }
        let guard = self
            .control
            .outgoing
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        match guard.as_ref() {
            Some(sender) => sender.send(Outgoing::Control(event)).is_ok(),
            None => false,
        }
    }

    /// Demande l'arrêt de la réception. Le thread se termine rapidement.
    pub fn stop(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
        self.control
            .outgoing
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .take();
        if let Some(stream) = self.stream.lock().unwrap_or_else(|e| e.into_inner()).take() {
            let _ = stream.shutdown(Shutdown::Both);
        }
        // On ne joint pas le thread : en cas de connexion en cours, il peut
        // mettre jusqu'à CONNECT_TIMEOUT à se terminer, sans bloquer l'UI.
        self.thread.take();
    }
}

impl Drop for ViewerHandle {
    fn drop(&mut self) {
        self.stop();
    }
}

/// Transforme une saisie utilisateur (`192.168.1.20` ou `192.168.1.20:47800`)
/// en adresse socket. Le port par défaut est ajouté si absent.
pub fn resolve_address(input: &str) -> Result<SocketAddr, String> {
    let trimmed = input.trim();
    if trimmed.is_empty() {
        return Err("Saisissez l'adresse du PC qui partage son écran.".to_string());
    }
    if trimmed.chars().any(char::is_whitespace) {
        return Err("L'adresse ne doit pas contenir d'espace.".to_string());
    }
    let with_port = if trimmed.contains(':') {
        trimmed.to_string()
    } else {
        format!("{trimmed}:{DEFAULT_PORT}")
    };
    let mut addrs = with_port
        .to_socket_addrs()
        .map_err(|_| "Adresse invalide. Exemple : 192.168.1.20:47800".to_string())?;
    addrs
        .next()
        .ok_or_else(|| "Adresse introuvable.".to_string())
}

fn connect_first(addrs: &[SocketAddr]) -> Result<TcpStream, String> {
    let mut last_error = String::new();
    for addr in addrs {
        match TcpStream::connect_timeout(addr, CONNECT_TIMEOUT) {
            Ok(stream) => return Ok(stream),
            Err(error) => last_error = error.to_string(),
        }
    }
    Err(format!(
        "Connexion impossible (le PC est-il allumé, sur le même réseau, avec le partage lancé et autorisé dans son pare-feu ?) : {last_error}"
    ))
}

/// Lance la connexion avec un code de sécurité dans un thread dédié.
///
/// `wake` est appelé à chaque événement pour réveiller l'interface ; les
/// images décodées sont récupérées avec [`ViewerHandle::take_frame`].
#[cfg_attr(not(test), allow(dead_code))]
pub fn connect_viewer<W>(address: SocketAddr, code: u32, wake: W) -> ViewerHandle
where
    W: Fn() + Send + 'static,
{
    connect_viewer_with_auth(address, ViewerAuth::Code(code), &net::device_name(), wake)
}

/// Lance la connexion avec un code ou un jeton mémorisé dans un thread dédié.
pub fn connect_viewer_with_auth<W>(
    address: SocketAddr,
    auth: ViewerAuth,
    client_name: &str,
    wake: W,
) -> ViewerHandle
where
    W: Fn() + Send + 'static,
{
    let stop = Arc::new(AtomicBool::new(false));
    let stream_slot: Arc<Mutex<Option<TcpStream>>> = Arc::new(Mutex::new(None));
    let latest_slot: Arc<Mutex<Option<ReceivedFrame>>> = Arc::new(Mutex::new(None));
    let audio_packets = Arc::new(AtomicU64::new(0));
    let audio_error: Arc<Mutex<Option<String>>> = Arc::new(Mutex::new(None));
    let control = Arc::new(ControlShared::default());
    let (sender, receiver) = mpsc::channel();

    let stop_thread = stop.clone();
    let stream_thread = stream_slot.clone();
    let latest_thread = latest_slot.clone();
    let audio_packets_thread = audio_packets.clone();
    let audio_error_thread = audio_error.clone();
    let control_thread = control.clone();
    let client_name = client_name.to_string();
    let thread = thread::Builder::new()
        .name("aircast-viewer".to_string())
        .spawn(move || {
            let result = run_viewer(
                address,
                &auth,
                &client_name,
                stop_thread.clone(),
                &stream_thread,
                &latest_thread,
                &audio_packets_thread,
                &audio_error_thread,
                &control_thread,
                &wake,
                &sender,
            );
            if let Err(message) = result {
                if !stop_thread.load(Ordering::Relaxed) {
                    let _ = sender.send(ViewerEvent::Error(message));
                    wake();
                }
            }
        })
        .expect("impossible de démarrer le thread spectateur");

    ViewerHandle {
        stop,
        stream: stream_slot,
        events: receiver,
        latest: latest_slot,
        audio_packets,
        audio_error,
        control,
        thread: Some(thread),
    }
}

fn can_fallback_to_v1(error: &std::io::Error) -> bool {
    matches!(
        error.kind(),
        ErrorKind::UnexpectedEof
            | ErrorKind::ConnectionReset
            | ErrorKind::ConnectionAborted
            | ErrorKind::BrokenPipe
            | ErrorKind::InvalidData
    )
}

fn previous_protocol_version(version: u16) -> Option<u16> {
    match version {
        PROTOCOL_VERSION_CONTROL => Some(PROTOCOL_VERSION_TRUST),
        PROTOCOL_VERSION_TRUST => Some(PROTOCOL_VERSION_AUDIO),
        PROTOCOL_VERSION_AUDIO => Some(PROTOCOL_VERSION_ACK),
        PROTOCOL_VERSION_ACK => Some(PROTOCOL_VERSION),
        _ => None,
    }
}

fn next_fallback_version(
    error: &std::io::Error,
    version: u16,
    token_auth: bool,
    stop: &AtomicBool,
) -> Option<u16> {
    if stop.load(Ordering::Relaxed) || !can_fallback_to_v1(error) {
        return None;
    }
    let next = previous_protocol_version(version)?;
    // La connexion par jeton mémorisé exige au moins la version 4.
    if token_auth && next < PROTOCOL_VERSION_TRUST {
        return None;
    }
    Some(next)
}

fn accept_trust_hello(
    status: u8,
    server_name: String,
    host_id: String,
    token: String,
    expected_host_id: Option<&str>,
    events: &Sender<ViewerEvent>,
) -> Result<(String, Option<ViewerPairing>), String> {
    match status {
        STATUS_OK => {
            if let Some(expected) = expected_host_id {
                if host_id != expected {
                    return Err(
                        "L'hôte ne correspond pas à l'appareil mémorisé. Saisissez le code de sécurité pour l'appairer à nouveau."
                            .to_string(),
                    );
                }
            }
            let pairing = if !host_id.is_empty() && !token.is_empty() {
                Some(ViewerPairing {
                    host_id,
                    host_name: server_name.clone(),
                    token,
                })
            } else {
                None
            };
            Ok((server_name, pairing))
        }
        STATUS_BAD_CODE => Err("Code de sécurité incorrect.".to_string()),
        STATUS_BAD_TOKEN => {
            if let Some(host_id) = expected_host_id {
                let _ = events.send(ViewerEvent::TokenRejected {
                    host_id: host_id.to_string(),
                });
            }
            Err(
                "Cet appareil n'est plus autorisé par l'hôte. Saisissez le code de sécurité pour le réassocier."
                    .to_string(),
            )
        }
        _ => Err("Le partageur a refusé la connexion.".to_string()),
    }
}

#[allow(clippy::too_many_arguments)]
fn run_viewer<W>(
    address: SocketAddr,
    auth: &ViewerAuth,
    client_name: &str,
    stop: Arc<AtomicBool>,
    stream_slot: &Mutex<Option<TcpStream>>,
    latest_slot: &Mutex<Option<ReceivedFrame>>,
    audio_packets: &AtomicU64,
    audio_error: &Mutex<Option<String>>,
    control: &ControlShared,
    wake: &W,
    events: &Sender<ViewerEvent>,
) -> Result<(), String>
where
    W: Fn(),
{
    // Un spectateur récent demande d'abord le protocole v5 (contrôle à
    // distance), puis se rabat sur v4 (jeton mémorisé et audio), v3, v2 puis
    // v1 si l'hôte est plus ancien. La connexion par jeton mémorisé exige au
    // moins un hôte v4.
    let token_auth = matches!(auth, ViewerAuth::Token { .. });
    let expected_host_id = match auth {
        ViewerAuth::Token { host_id, .. } => Some(host_id.as_str()),
        ViewerAuth::Code(_) => None,
    };
    let mut version = PROTOCOL_VERSION_CONTROL;
    let (mut reader, writer_stream, server_name, pairing, control_allowed_at_hello) = loop {
        let stream = connect_first(&[address])?;
        if stop.load(Ordering::Relaxed) {
            return Ok(());
        }
        let _ = stream.set_nodelay(true);

        let reader_stream = stream.try_clone().map_err(|e| e.to_string())?;
        let mut writer = stream.try_clone().map_err(|e| e.to_string())?;
        // Sous Windows, chaque descripteur obtenu par `try_clone` peut garder
        // son propre délai : on règle donc explicitement les délais sur les
        // deux descripteurs utilisés pendant la poignée de main.
        for handle in [&reader_stream, &writer] {
            handle
                .set_read_timeout(Some(HANDSHAKE_TIMEOUT))
                .map_err(|e| format!("Configuration du réseau impossible : {e}"))?;
            handle
                .set_write_timeout(Some(HANDSHAKE_TIMEOUT))
                .map_err(|e| format!("Configuration du réseau impossible : {e}"))?;
        }
        *stream_slot.lock().unwrap_or_else(|e| e.into_inner()) =
            Some(stream.try_clone().map_err(|e| e.to_string())?);

        let mut reader = BufReader::new(reader_stream);

        let hello_result = match auth {
            ViewerAuth::Code(code) if version >= PROTOCOL_VERSION_CONTROL => {
                write_client_hello_code_v5(&mut writer, *code, client_name)
            }
            ViewerAuth::Code(code) if version >= PROTOCOL_VERSION_TRUST => {
                write_client_hello_code_v4(&mut writer, *code, client_name)
            }
            ViewerAuth::Code(code) => write_client_hello_version(&mut writer, version, *code),
            ViewerAuth::Token { token, .. } if version >= PROTOCOL_VERSION_CONTROL => {
                write_client_hello_token_v5(&mut writer, token, client_name)
            }
            ViewerAuth::Token { token, .. } => {
                write_client_hello_token_v4(&mut writer, token, client_name)
            }
        };
        if let Err(error) = hello_result {
            if let Some(next_version) = next_fallback_version(&error, version, token_auth, &stop) {
                *stream_slot.lock().unwrap_or_else(|e| e.into_inner()) = None;
                version = next_version;
                continue;
            }
            return Err(format!(
                "Impossible d'envoyer la demande de connexion : {error}"
            ));
        }

        if version >= PROTOCOL_VERSION_CONTROL {
            match read_server_hello_v5(&mut reader) {
                Ok(hello) => {
                    match accept_trust_hello(
                        hello.status,
                        hello.server_name,
                        hello.host_id,
                        hello.token,
                        expected_host_id,
                        events,
                    ) {
                        Ok((server_name, connected_pairing)) => {
                            break (
                                reader,
                                writer,
                                server_name,
                                connected_pairing,
                                hello.control_allowed,
                            );
                        }
                        Err(message) => return Err(message),
                    }
                }
                Err(error) => {
                    if let Some(next_version) =
                        next_fallback_version(&error, version, token_auth, &stop)
                    {
                        *stream_slot.lock().unwrap_or_else(|e| e.into_inner()) = None;
                        version = next_version;
                        continue;
                    }
                    if token_auth {
                        return Err(
                            "Ce PC hôte ne prend pas en charge la connexion sans code (AirCast 1.4.4 ou plus récent requis sur l'hôte). Saisissez le code de sécurité."
                                .to_string(),
                        );
                    }
                    return Err(format!("Réponse du partageur invalide : {error}"));
                }
            }
        } else if version >= PROTOCOL_VERSION_TRUST {
            match read_server_hello_v4(&mut reader) {
                Ok(hello) => {
                    match accept_trust_hello(
                        hello.status,
                        hello.server_name,
                        hello.host_id,
                        hello.token,
                        expected_host_id,
                        events,
                    ) {
                        Ok((server_name, connected_pairing)) => {
                            break (reader, writer, server_name, connected_pairing, false);
                        }
                        Err(message) => return Err(message),
                    }
                }
                Err(error) => {
                    if let Some(next_version) =
                        next_fallback_version(&error, version, token_auth, &stop)
                    {
                        *stream_slot.lock().unwrap_or_else(|e| e.into_inner()) = None;
                        version = next_version;
                        continue;
                    }
                    if token_auth {
                        return Err(
                            "Ce PC hôte ne prend pas en charge la connexion sans code (AirCast 1.4.4 ou plus récent requis sur l'hôte). Saisissez le code de sécurité."
                                .to_string(),
                        );
                    }
                    return Err(format!("Réponse du partageur invalide : {error}"));
                }
            }
        } else {
            match read_server_hello(&mut reader) {
                Ok((STATUS_OK, server_name)) => {
                    break (reader, writer, server_name, None, false);
                }
                Ok((STATUS_BAD_CODE, _)) => {
                    return Err("Code de sécurité incorrect.".to_string());
                }
                Ok((_status, _)) => {
                    return Err("Le partageur a refusé la connexion.".to_string());
                }
                Err(error) => {
                    if let Some(next_version) =
                        next_fallback_version(&error, version, token_auth, &stop)
                    {
                        *stream_slot.lock().unwrap_or_else(|e| e.into_inner()) = None;
                        version = next_version;
                        continue;
                    }
                    return Err(format!("Réponse du partageur invalide : {error}"));
                }
            }
        }
    };

    // Plus aucun délai de lecture pendant la diffusion : un écran statique
    // peut rester silencieux longtemps sans que le flux soit considéré comme
    // interrompu. Le délai doit être retiré sur le descripteur du lecteur
    // lui-même (le clone peut avoir conservé le délai de la poignée de main).
    reader
        .get_ref()
        .set_read_timeout(None)
        .map_err(|e| format!("Configuration du réseau impossible : {e}"))?;
    writer_stream
        .set_write_timeout(None)
        .map_err(|e| format!("Configuration du réseau impossible : {e}"))?;

    let control_capable = version >= PROTOCOL_VERSION_CONTROL;
    control.supported.store(control_capable, Ordering::Relaxed);
    control.allowed.store(
        control_capable && control_allowed_at_hello,
        Ordering::Relaxed,
    );
    control.active.store(false, Ordering::Relaxed);

    // Un unique thread écrit tous les messages sortants (ACK et entrées de
    // contrôle) : la boucle de réception ne fait qu'empiler les ACK dans un
    // canal non bloquant et n'attend jamais une écriture réseau.
    let (out_tx, out_rx) = mpsc::channel::<Outgoing>();
    if control_capable {
        *control.outgoing.lock().unwrap_or_else(|e| e.into_inner()) = Some(out_tx.clone());
    }
    let writer_stop = stop.clone();
    let writer_thread = thread::Builder::new()
        .name("aircast-viewer-writer".to_string())
        .spawn(move || {
            let mut writer = BufWriter::new(writer_stream);
            loop {
                if writer_stop.load(Ordering::Relaxed) {
                    break;
                }
                match out_rx.recv_timeout(Duration::from_millis(50)) {
                    Ok(Outgoing::Ack(seq)) => {
                        let result = if version >= PROTOCOL_VERSION_CONTROL {
                            write_ack_v5(&mut writer, seq)
                        } else {
                            write_ack(&mut writer, seq)
                        };
                        if result.is_err() {
                            break;
                        }
                    }
                    Ok(Outgoing::Control(event)) => {
                        if version >= PROTOCOL_VERSION_CONTROL
                            && write_control_event(&mut writer, event).is_err()
                        {
                            break;
                        }
                    }
                    Err(RecvTimeoutError::Timeout) => {}
                    Err(RecvTimeoutError::Disconnected) => break,
                }
            }
        })
        .ok();

    let _ = events.send(ViewerEvent::Connected {
        server_name,
        pairing,
    });
    wake();

    let result: Result<(), String> = (|| {
        let player = AudioPlayer::new();
        loop {
            if stop.load(Ordering::Relaxed) {
                return Ok(());
            }
            let header = match read_packet_header(&mut reader) {
                Ok(header) => header,
                Err(error) if is_disconnect(&error) => {
                    if !stop.load(Ordering::Relaxed) {
                        return Err("Le partageur a mis fin au partage.".to_string());
                    }
                    return Ok(());
                }
                Err(error) => return Err(format!("Flux vidéo interrompu : {error}")),
            };
            match header {
                PacketHeader::Video(header) => {
                    let payload = read_frame_payload(&mut reader, header.payload_len as usize)
                        .map_err(|e| format!("Flux vidéo interrompu : {e}"))?;
                    if stop.load(Ordering::Relaxed) {
                        return Ok(());
                    }
                    let jpeg_len = payload.len();
                    let (rgb, width, height) = decode_jpeg(&payload)
                        .map_err(|e| format!("Flux vidéo interrompu : {e}"))?;
                    *latest_slot.lock().unwrap_or_else(|e| e.into_inner()) = Some(ReceivedFrame {
                        width,
                        height,
                        jpeg_len,
                        rgb,
                    });
                    if version >= PROTOCOL_VERSION_ACK {
                        // Accusé envoyé après le décodage : l'hôte ne prépare la trame
                        // suivante qu'une fois celle-ci réellement prête à l'affichage.
                        if out_tx.send(Outgoing::Ack(header.seq)).is_err() {
                            if stop.load(Ordering::Relaxed) {
                                return Ok(());
                            }
                            return Err(
                                "Flux vidéo interrompu : connexion d'écriture fermée.".to_string()
                            );
                        }
                    }
                    wake();
                }
                PacketHeader::Audio(header) => {
                    if version < PROTOCOL_VERSION_AUDIO {
                        return Err(
                            "Flux vidéo interrompu : paquet audio inattendu en protocole ancien."
                                .to_string(),
                        );
                    }
                    let payload = read_audio_payload(&mut reader, header.payload_len as usize)
                        .map_err(|e| format!("Flux audio interrompu : {e}"))?;
                    if stop.load(Ordering::Relaxed) {
                        return Ok(());
                    }
                    audio_packets.fetch_add(1, Ordering::Relaxed);
                    player.push(&payload);
                    if let Some(error) = player.error() {
                        let mut slot = audio_error.lock().unwrap_or_else(|e| e.into_inner());
                        if slot.as_deref() != Some(error.as_str()) {
                            *slot = Some(error);
                        }
                    }
                }
                PacketHeader::ControlState(state) => {
                    if version < PROTOCOL_VERSION_CONTROL {
                        return Err(
                            "Flux vidéo interrompu : état de contrôle inattendu en protocole ancien."
                                .to_string(),
                        );
                    }
                    let changed_allowed =
                        control.allowed.swap(state.allowed, Ordering::Relaxed) != state.allowed;
                    let changed_active =
                        control.active.swap(state.active, Ordering::Relaxed) != state.active;
                    if changed_allowed || changed_active {
                        wake();
                    }
                }
            }
        }
    })();

    // Ferme le canal d'écriture puis attend le thread d'écriture (réveillé au
    // plus tard par son délai de 50 ms).
    drop(out_tx);
    *control.outgoing.lock().unwrap_or_else(|e| e.into_inner()) = None;
    if let Some(handle) = writer_thread {
        let _ = handle.join();
    }
    result
}

fn is_disconnect(error: &std::io::Error) -> bool {
    matches!(
        error.kind(),
        ErrorKind::UnexpectedEof
            | ErrorKind::ConnectionReset
            | ErrorKind::ConnectionAborted
            | ErrorKind::BrokenPipe
    )
}

/// Décode une trame JPEG reçue en pixels RGB 8 bits.
pub fn decode_jpeg(jpeg: &[u8]) -> Result<(Vec<u8>, u32, u32), String> {
    let image = image::load_from_memory_with_format(jpeg, image::ImageFormat::Jpeg)
        .map_err(|e| format!("Image reçue illisible : {e}"))?;
    let width = image.width();
    let height = image.height();
    let rgb = image.into_rgb8().into_raw();
    Ok((rgb, width, height))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::control::ControlKey;
    use crate::protocol::*;
    use std::io::Write;
    use std::time::Instant;

    fn sample_jpeg(width: u32, height: u32) -> Vec<u8> {
        let mut raw = Vec::with_capacity((width * height * 4) as usize);
        for y in 0..height {
            for x in 0..width {
                raw.extend_from_slice(&[
                    (x * 255 / width.max(1)) as u8,
                    (y * 255 / height.max(1)) as u8,
                    90,
                    255,
                ]);
            }
        }
        crate::capture::encode_rgba_jpeg(&raw, width, height, 0, 80)
            .unwrap()
            .0
    }

    fn wait_for_frame(viewer: &ViewerHandle, timeout: Duration) -> Option<ReceivedFrame> {
        let deadline = Instant::now() + timeout;
        while Instant::now() < deadline {
            if let Some(frame) = viewer.take_frame() {
                return Some(frame);
            }
            thread::sleep(Duration::from_millis(10));
        }
        viewer.take_frame()
    }

    #[test]
    fn resolves_address_with_and_without_port() {
        let addr = resolve_address("127.0.0.1").unwrap();
        assert_eq!(addr.port(), DEFAULT_PORT);
        let addr = resolve_address(" 127.0.0.1:5000 ").unwrap();
        assert_eq!(addr.port(), 5000);
        assert!(resolve_address("").is_err());
        assert!(resolve_address("pas une adresse").is_err());
    }

    #[test]
    fn jpeg_decode_roundtrip() {
        let raw = vec![200u8; 8 * 8 * 4];
        let (jpeg, width, height) = crate::capture::encode_rgba_jpeg(&raw, 8, 8, 0, 80).unwrap();
        let (rgb, decoded_width, decoded_height) = decode_jpeg(&jpeg).unwrap();
        assert_eq!((decoded_width, decoded_height), (width, height));
        assert_eq!(rgb.len(), 8 * 8 * 3);
        assert!(decode_jpeg(b"pas un jpeg").is_err());
    }

    #[test]
    fn viewer_receives_frame_from_fake_server() {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let jpeg = sample_jpeg(32, 24);
        let jpeg_for_server = jpeg.clone();
        let server = thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            let mut reader = BufReader::new(stream.try_clone().unwrap());
            let hello = read_client_hello_info(&mut reader).unwrap();
            assert_eq!(hello.version, PROTOCOL_VERSION_CONTROL);
            assert_eq!(hello.code, 424_242);
            let mut writer = BufWriter::new(stream.try_clone().unwrap());
            write_server_hello_v5(
                &mut writer,
                STATUS_OK,
                "Serveur test",
                "host-test",
                "token-test",
                true,
            )
            .unwrap();
            write_control_state(
                &mut writer,
                ControlState {
                    allowed: true,
                    active: false,
                },
            )
            .unwrap();
            write_frame(
                &mut writer,
                FrameHeader {
                    width: 32,
                    height: 24,
                    seq: 7,
                    payload_len: jpeg_for_server.len() as u32,
                },
                &jpeg_for_server,
            )
            .unwrap();
            writer.flush().unwrap();
            // Garde la connexion ouverte un court instant.
            thread::sleep(Duration::from_millis(100));
            let _ = stream.write_all(&[]);
        });

        let mut viewer = connect_viewer(addr, 424_242, || {});
        let mut connected = false;
        let deadline = Instant::now() + Duration::from_secs(5);
        let mut frame = None;
        while Instant::now() < deadline && (frame.is_none() || !connected) {
            while let Ok(event) = viewer.events.try_recv() {
                match event {
                    ViewerEvent::Connected {
                        server_name,
                        pairing,
                    } => {
                        assert_eq!(server_name, "Serveur test");
                        let pairing = pairing.expect("appairage attendu");
                        assert_eq!(pairing.host_id, "host-test");
                        assert_eq!(pairing.token, "token-test");
                        connected = true;
                    }
                    ViewerEvent::TokenRejected { .. } => panic!("jeton rejeté de façon inattendue"),
                    ViewerEvent::Error(message) => panic!("erreur inattendue : {message}"),
                }
            }
            if frame.is_none() {
                frame = viewer.take_frame();
            }
            if frame.is_none() || !connected {
                thread::sleep(Duration::from_millis(10));
            }
        }
        assert!(connected, "le spectateur aurait dû être connecté");
        let frame = frame.expect("le spectateur aurait dû recevoir une trame");
        assert_eq!((frame.width, frame.height), (32, 24));
        assert_eq!(frame.jpeg_len, jpeg.len());
        assert_eq!(frame.rgb.len(), 32 * 24 * 3);
        viewer.stop();
        server.join().unwrap();
    }

    #[test]
    fn viewer_keeps_waiting_when_server_is_idle() {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let jpeg = sample_jpeg(16, 16);
        let jpeg_for_server = jpeg.clone();
        let server = thread::spawn(move || {
            let (stream, _) = listener.accept().unwrap();
            let mut reader = BufReader::new(stream.try_clone().unwrap());
            let _ = read_client_hello_info(&mut reader).unwrap();
            let mut writer = BufWriter::new(stream.try_clone().unwrap());
            write_server_hello_v5(
                &mut writer,
                STATUS_OK,
                "Serveur muet",
                "host-test",
                "token",
                false,
            )
            .unwrap();
            write_control_state(
                &mut writer,
                ControlState {
                    allowed: false,
                    active: false,
                },
            )
            .unwrap();
            // Écran statique : aucune trame pendant un moment.
            thread::sleep(Duration::from_millis(800));
            write_frame(
                &mut writer,
                FrameHeader {
                    width: 16,
                    height: 16,
                    seq: 1,
                    payload_len: jpeg_for_server.len() as u32,
                },
                &jpeg_for_server,
            )
            .unwrap();
            writer.flush().unwrap();
            thread::sleep(Duration::from_millis(150));
        });

        let mut viewer = connect_viewer(addr, 123_456, || {});
        let frame = wait_for_frame(&viewer, Duration::from_secs(5))
            .expect("la trame envoyée après une pause aurait dû arriver");
        assert_eq!((frame.width, frame.height), (16, 16));
        while let Ok(event) = viewer.events.try_recv() {
            match event {
                ViewerEvent::Connected { .. } => {}
                ViewerEvent::TokenRejected { .. } => {}
                ViewerEvent::Error(message) => panic!("le flux aurait dû rester actif : {message}"),
            }
        }
        viewer.stop();
        server.join().unwrap();
    }

    #[test]
    fn viewer_falls_back_to_protocol_v1_with_old_host() {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let jpeg = sample_jpeg(20, 12);
        let server = thread::spawn(move || {
            use std::io::Read;
            // Hôte v4 : il refuse la version 5.
            let (mut first, _) = listener.accept().unwrap();
            first
                .set_read_timeout(Some(Duration::from_secs(3)))
                .unwrap();
            let mut hello = [0u8; 10];
            first.read_exact(&mut hello).unwrap();
            assert_eq!(
                u16::from_be_bytes([hello[4], hello[5]]),
                PROTOCOL_VERSION_CONTROL
            );
            drop(first);

            // Hôte v3 (sans jeton) : il refuse la version 4.
            let (mut rejected_v4, _) = listener.accept().unwrap();
            rejected_v4
                .set_read_timeout(Some(Duration::from_secs(3)))
                .unwrap();
            let mut hello = [0u8; 10];
            rejected_v4.read_exact(&mut hello).unwrap();
            assert_eq!(
                u16::from_be_bytes([hello[4], hello[5]]),
                PROTOCOL_VERSION_TRUST
            );
            drop(rejected_v4);

            // Hôte v2 (sans audio) : il refuse la version 3.
            let (mut second, _) = listener.accept().unwrap();
            second
                .set_read_timeout(Some(Duration::from_secs(3)))
                .unwrap();
            let mut hello = [0u8; 10];
            second.read_exact(&mut hello).unwrap();
            assert_eq!(
                u16::from_be_bytes([hello[4], hello[5]]),
                PROTOCOL_VERSION_AUDIO
            );
            drop(second);

            // Hôte v1 : il refuse la version 2.
            let (mut third, _) = listener.accept().unwrap();
            third
                .set_read_timeout(Some(Duration::from_secs(3)))
                .unwrap();
            let mut hello = [0u8; 10];
            third.read_exact(&mut hello).unwrap();
            assert_eq!(
                u16::from_be_bytes([hello[4], hello[5]]),
                PROTOCOL_VERSION_ACK
            );
            drop(third);

            let (fourth, _) = listener.accept().unwrap();
            fourth
                .set_read_timeout(Some(Duration::from_secs(3)))
                .unwrap();
            let mut reader = BufReader::new(fourth.try_clone().unwrap());
            let (version, code) = read_client_hello(&mut reader).unwrap();
            assert_eq!(version, PROTOCOL_VERSION);
            assert_eq!(code, 135_790);
            let mut writer = BufWriter::new(fourth.try_clone().unwrap());
            write_server_hello(&mut writer, STATUS_OK, "Ancien hôte").unwrap();
            write_frame(
                &mut writer,
                FrameHeader {
                    width: 20,
                    height: 12,
                    seq: 1,
                    payload_len: jpeg.len() as u32,
                },
                &jpeg,
            )
            .unwrap();
            writer.flush().unwrap();
            thread::sleep(Duration::from_millis(150));
        });

        let mut viewer = connect_viewer(addr, 135_790, || {});
        let frame = wait_for_frame(&viewer, Duration::from_secs(5))
            .expect("le spectateur aurait dû basculer en version 1");
        assert_eq!((frame.width, frame.height), (20, 12));
        let event = viewer.events.recv_timeout(Duration::from_secs(2)).unwrap();
        match event {
            ViewerEvent::Connected {
                server_name,
                pairing,
            } => {
                assert_eq!(server_name, "Ancien hôte");
                assert!(pairing.is_none());
            }
            other => panic!("événement inattendu : {other:?}"),
        }
        viewer.stop();
        server.join().unwrap();
    }

    #[test]
    fn viewer_v3_receives_interleaved_audio_and_video() {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let jpeg = sample_jpeg(24, 16);
        let pcm = vec![0x42u8; AUDIO_PACKET_BYTES];
        let jpeg_for_server = jpeg.clone();
        let pcm_for_server = pcm.clone();
        let server = thread::spawn(move || {
            let (first, _) = listener.accept().unwrap();
            let mut first_reader = BufReader::new(first.try_clone().unwrap());
            let first_hello = read_client_hello_info(&mut first_reader).unwrap();
            assert_eq!(first_hello.version, PROTOCOL_VERSION_CONTROL);
            drop(first_reader);
            drop(first);

            let (rejected_v4, _) = listener.accept().unwrap();
            let mut v4_reader = BufReader::new(rejected_v4.try_clone().unwrap());
            let v4_hello = read_client_hello_info(&mut v4_reader).unwrap();
            assert_eq!(v4_hello.version, PROTOCOL_VERSION_TRUST);
            drop(v4_reader);
            drop(rejected_v4);

            let (stream, _) = listener.accept().unwrap();
            let mut reader = BufReader::new(stream.try_clone().unwrap());
            let (version, code) = read_client_hello(&mut reader).unwrap();
            assert_eq!(version, PROTOCOL_VERSION_AUDIO);
            assert_eq!(code, 246_801);
            let mut writer = BufWriter::new(stream);
            write_server_hello(&mut writer, STATUS_OK, "Hôte audio").unwrap();
            write_audio_packet(&mut writer, 1, &pcm_for_server).unwrap();
            write_frame(
                &mut writer,
                FrameHeader {
                    width: 24,
                    height: 16,
                    seq: 1,
                    payload_len: jpeg_for_server.len() as u32,
                },
                &jpeg_for_server,
            )
            .unwrap();
            writer.flush().unwrap();
            thread::sleep(Duration::from_millis(300));
        });

        let mut viewer = connect_viewer(addr, 246_801, || {});
        let frame = wait_for_frame(&viewer, Duration::from_secs(5))
            .expect("la trame vidéo aurait dû arriver malgré l'audio");
        assert_eq!((frame.width, frame.height), (24, 16));
        let deadline = Instant::now() + Duration::from_secs(2);
        while Instant::now() < deadline && viewer.audio_packets() == 0 {
            thread::sleep(Duration::from_millis(10));
        }
        assert_eq!(viewer.audio_packets(), 1);
        while let Ok(event) = viewer.events.try_recv() {
            if let ViewerEvent::Error(message) = event {
                panic!("erreur inattendue : {message}");
            }
        }
        viewer.stop();
        server.join().unwrap();
    }

    #[test]
    fn viewer_reports_revoked_token() {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let server = thread::spawn(move || {
            let (stream, _) = listener.accept().unwrap();
            let mut reader = BufReader::new(stream.try_clone().unwrap());
            let hello = read_client_hello_info(&mut reader).unwrap();
            assert_eq!(hello.version, PROTOCOL_VERSION_CONTROL);
            assert_eq!(hello.token.as_deref(), Some("ancien-jeton"));
            let mut writer = BufWriter::new(stream);
            write_server_hello_v5(
                &mut writer,
                STATUS_BAD_TOKEN,
                "Hôte",
                "host-test",
                "",
                false,
            )
            .unwrap();
        });
        let viewer = connect_viewer_with_auth(
            addr,
            ViewerAuth::Token {
                host_id: "host-test".to_string(),
                token: "ancien-jeton".to_string(),
            },
            "Portable test",
            || {},
        );
        let mut rejected = None;
        let mut error = None;
        let deadline = Instant::now() + Duration::from_secs(5);
        while Instant::now() < deadline && (rejected.is_none() || error.is_none()) {
            match viewer.events.try_recv() {
                Ok(ViewerEvent::TokenRejected { host_id }) => rejected = Some(host_id),
                Ok(ViewerEvent::Error(message)) => error = Some(message),
                Ok(_) => {}
                Err(_) => thread::sleep(Duration::from_millis(10)),
            }
        }
        assert_eq!(rejected.as_deref(), Some("host-test"));
        assert!(error.unwrap().contains("plus autorisé"));
        server.join().unwrap();
    }

    #[test]
    fn viewer_reports_wrong_code() {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let server = thread::spawn(move || {
            let (stream, _) = listener.accept().unwrap();
            let mut reader = BufReader::new(stream.try_clone().unwrap());
            let _ = read_client_hello_info(&mut reader).unwrap();
            let mut writer = BufWriter::new(stream);
            write_server_hello_v5(
                &mut writer,
                STATUS_BAD_CODE,
                "Serveur",
                "host-test",
                "",
                false,
            )
            .unwrap();
        });
        let viewer = connect_viewer(addr, 1, || {});
        let event = viewer.events.recv_timeout(Duration::from_secs(5)).unwrap();
        match event {
            ViewerEvent::Error(message) => assert!(message.contains("Code de sécurité incorrect")),
            other => panic!("événement inattendu : {other:?}"),
        }
        server.join().unwrap();
    }

    #[test]
    fn viewer_v5_negotiates_control_and_updates_state() {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let jpeg = sample_jpeg(32, 24);
        let jpeg_for_server = jpeg.clone();
        let server = thread::spawn(move || {
            let (stream, _) = listener.accept().unwrap();
            stream
                .set_read_timeout(Some(Duration::from_secs(4)))
                .unwrap();
            let mut reader = BufReader::new(stream.try_clone().unwrap());
            let hello = read_client_hello_info(&mut reader).unwrap();
            assert_eq!(hello.version, PROTOCOL_VERSION_CONTROL);
            assert_eq!(hello.code, 424_242);
            let mut writer = BufWriter::new(stream.try_clone().unwrap());
            write_server_hello_v5(
                &mut writer,
                STATUS_OK,
                "Serveur contrôle",
                "host-test",
                "token-test",
                true,
            )
            .unwrap();
            write_control_state(
                &mut writer,
                ControlState {
                    allowed: true,
                    active: false,
                },
            )
            .unwrap();
            write_frame(
                &mut writer,
                FrameHeader {
                    width: 32,
                    height: 24,
                    seq: 1,
                    payload_len: jpeg_for_server.len() as u32,
                },
                &jpeg_for_server,
            )
            .unwrap();
            writer.flush().unwrap();

            // Le premier message client v5 est l'accusé encadré (9 octets).
            assert_eq!(
                read_client_message(&mut reader).unwrap(),
                ClientMessage::Ack(1)
            );
            assert_eq!(
                read_client_message(&mut reader).unwrap(),
                ClientMessage::Control(ControlEvent::PointerMove { x: 1234, y: 56_789 })
            );
            assert_eq!(
                read_client_message(&mut reader).unwrap(),
                ClientMessage::Control(ControlEvent::Key {
                    key: ControlKey::A,
                    pressed: true,
                })
            );
            assert_eq!(
                read_client_message(&mut reader).unwrap(),
                ClientMessage::Control(ControlEvent::Key {
                    key: ControlKey::A,
                    pressed: false,
                })
            );
            // Signale ensuite que le contrôle est actif.
            write_control_state(
                &mut writer,
                ControlState {
                    allowed: true,
                    active: true,
                },
            )
            .unwrap();
            writer.flush().unwrap();
            thread::sleep(Duration::from_millis(250));
        });

        let mut viewer = connect_viewer(addr, 424_242, || {});
        let mut connected = false;
        let mut frame = None;
        let deadline = Instant::now() + Duration::from_secs(4);
        while Instant::now() < deadline && (!connected || frame.is_none()) {
            while let Ok(event) = viewer.events.try_recv() {
                match event {
                    ViewerEvent::Connected {
                        server_name,
                        pairing,
                    } => {
                        assert_eq!(server_name, "Serveur contrôle");
                        assert_eq!(pairing.unwrap().token, "token-test");
                        connected = true;
                    }
                    ViewerEvent::Error(message) => panic!("erreur inattendue : {message}"),
                    ViewerEvent::TokenRejected { .. } => panic!("jeton rejeté"),
                }
            }
            if frame.is_none() {
                frame = viewer.take_frame();
            }
            if !connected || frame.is_none() {
                thread::sleep(Duration::from_millis(5));
            }
        }
        assert!(connected && frame.is_some());
        assert!(viewer.control_supported());
        assert!(viewer.control_allowed());
        assert!(!viewer.control_active());
        assert!(viewer.send_control(ControlEvent::PointerMove { x: 1234, y: 56_789 }));
        assert!(viewer.send_control(ControlEvent::Key {
            key: ControlKey::A,
            pressed: true,
        }));
        assert!(viewer.send_control(ControlEvent::Key {
            key: ControlKey::A,
            pressed: false,
        }));

        let deadline = Instant::now() + Duration::from_secs(3);
        while Instant::now() < deadline && !viewer.control_active() {
            thread::sleep(Duration::from_millis(5));
        }
        assert!(viewer.control_active(), "état actif du contrôle attendu");
        viewer.stop();
        server.join().unwrap();
    }

    #[test]
    fn viewer_v5_control_disabled_by_host_blocks_send_control() {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let jpeg = sample_jpeg(16, 16);
        let server = thread::spawn(move || {
            let (stream, _) = listener.accept().unwrap();
            stream
                .set_read_timeout(Some(Duration::from_secs(3)))
                .unwrap();
            let mut reader = BufReader::new(stream.try_clone().unwrap());
            let _ = read_client_hello_info(&mut reader).unwrap();
            let mut writer = BufWriter::new(stream.try_clone().unwrap());
            write_server_hello_v5(
                &mut writer,
                STATUS_OK,
                "Hôte sans contrôle",
                "host-test",
                "token",
                false,
            )
            .unwrap();
            write_control_state(
                &mut writer,
                ControlState {
                    allowed: false,
                    active: false,
                },
            )
            .unwrap();
            write_frame(
                &mut writer,
                FrameHeader {
                    width: 16,
                    height: 16,
                    seq: 1,
                    payload_len: jpeg.len() as u32,
                },
                &jpeg,
            )
            .unwrap();
            writer.flush().unwrap();
            assert_eq!(
                read_client_message(&mut reader).unwrap(),
                ClientMessage::Ack(1)
            );
            thread::sleep(Duration::from_millis(150));
        });
        let mut viewer = connect_viewer(addr, 123_456, || {});
        let frame =
            wait_for_frame(&viewer, Duration::from_secs(4)).expect("la trame aurait dû arriver");
        assert_eq!((frame.width, frame.height), (16, 16));
        assert!(viewer.control_supported());
        assert!(!viewer.control_allowed());
        assert!(!viewer.control_active());
        assert!(!viewer.send_control(ControlEvent::PointerMove { x: 1, y: 2 }));
        thread::sleep(Duration::from_millis(100));
        while let Ok(event) = viewer.events.try_recv() {
            if let ViewerEvent::Error(message) = event {
                panic!("erreur inattendue : {message}");
            }
        }
        viewer.stop();
        server.join().unwrap();
    }

    #[test]
    fn viewer_token_falls_back_from_v5_to_v4() {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let jpeg = sample_jpeg(20, 12);
        let jpeg_for_server = jpeg.clone();
        let server = thread::spawn(move || {
            // Premier essai : demande v5 avec le jeton. Un hôte 1.4.4 sans
            // contrôle (ou plus ancien) ferme ou refuse la v5.
            let (first, _) = listener.accept().unwrap();
            let mut first_reader = BufReader::new(first.try_clone().unwrap());
            let first_hello = read_client_hello_info(&mut first_reader).unwrap();
            assert_eq!(first_hello.version, PROTOCOL_VERSION_CONTROL);
            assert_eq!(first_hello.token.as_deref(), Some("jeton-ok"));
            drop(first_reader);
            drop(first);

            // Second essai : la v4 avec le même jeton est acceptée.
            let (stream, _) = listener.accept().unwrap();
            stream
                .set_read_timeout(Some(Duration::from_secs(3)))
                .unwrap();
            let mut reader = BufReader::new(stream.try_clone().unwrap());
            let hello = read_client_hello_info(&mut reader).unwrap();
            assert_eq!(hello.version, PROTOCOL_VERSION_TRUST);
            assert_eq!(hello.token.as_deref(), Some("jeton-ok"));
            let mut writer = BufWriter::new(stream.try_clone().unwrap());
            write_server_hello_v4(&mut writer, STATUS_OK, "Hôte v4", "host-test", "jeton-ok")
                .unwrap();
            write_frame(
                &mut writer,
                FrameHeader {
                    width: 20,
                    height: 12,
                    seq: 1,
                    payload_len: jpeg_for_server.len() as u32,
                },
                &jpeg_for_server,
            )
            .unwrap();
            writer.flush().unwrap();
            thread::sleep(Duration::from_millis(200));
        });

        let mut viewer = connect_viewer_with_auth(
            addr,
            ViewerAuth::Token {
                host_id: "host-test".to_string(),
                token: "jeton-ok".to_string(),
            },
            "Portable test",
            || {},
        );
        let frame = wait_for_frame(&viewer, Duration::from_secs(4))
            .expect("la trame v4 aurait dû arriver après repli");
        assert_eq!((frame.width, frame.height), (20, 12));
        let event = viewer.events.recv_timeout(Duration::from_secs(2)).unwrap();
        match event {
            ViewerEvent::Connected {
                server_name,
                pairing,
            } => {
                assert_eq!(server_name, "Hôte v4");
                let pairing = pairing.expect("appairage v4 attendu");
                assert_eq!(pairing.host_id, "host-test");
                assert_eq!(pairing.token, "jeton-ok");
            }
            other => panic!("événement inattendu : {other:?}"),
        }
        assert!(!viewer.control_supported());
        assert!(!viewer.control_allowed());
        assert!(!viewer.send_control(ControlEvent::Wheel { dx: 0, dy: 120 }));
        viewer.stop();
        server.join().unwrap();
    }

    #[test]
    fn viewer_control_flood_never_blocks_frame_reception() {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let jpeg = sample_jpeg(16, 16);
        let jpeg_for_server = jpeg.clone();
        let server = thread::spawn(move || {
            let (stream, _) = listener.accept().unwrap();
            let mut reader = BufReader::new(stream.try_clone().unwrap());
            let hello = read_client_hello_info(&mut reader).unwrap();
            assert_eq!(hello.version, PROTOCOL_VERSION_CONTROL);
            let mut writer = BufWriter::new(stream.try_clone().unwrap());
            write_server_hello_v5(
                &mut writer,
                STATUS_OK,
                "Serveur saturé",
                "host-test",
                "token",
                true,
            )
            .unwrap();
            write_control_state(
                &mut writer,
                ControlState {
                    allowed: true,
                    active: false,
                },
            )
            .unwrap();
            write_frame(
                &mut writer,
                FrameHeader {
                    width: 16,
                    height: 16,
                    seq: 1,
                    payload_len: jpeg_for_server.len() as u32,
                },
                &jpeg_for_server,
            )
            .unwrap();
            writer.flush().unwrap();
            // Ne lit pas le flux client pendant que celui-ci envoie une
            // rafale d'entrées de contrôle : le tube d'écriture se remplit.
            thread::sleep(Duration::from_millis(450));
            write_frame(
                &mut writer,
                FrameHeader {
                    width: 16,
                    height: 16,
                    seq: 2,
                    payload_len: jpeg_for_server.len() as u32,
                },
                &jpeg_for_server,
            )
            .unwrap();
            writer.flush().unwrap();
            thread::sleep(Duration::from_millis(200));
        });

        let mut viewer = connect_viewer(addr, 111_111, || {});
        let first =
            wait_for_frame(&viewer, Duration::from_secs(4)).expect("première trame attendue");
        assert_eq!(first.width, 16);
        let deadline = Instant::now() + Duration::from_secs(2);
        while Instant::now() < deadline && !viewer.control_allowed() {
            thread::sleep(Duration::from_millis(5));
        }
        assert!(viewer.control_allowed());

        let started = Instant::now();
        for i in 0..40_000u32 {
            assert!(viewer.send_control(ControlEvent::PointerMove {
                x: (i % 65_536) as u16,
                y: (i / 65_536) as u16,
            }));
        }
        let enqueue = started.elapsed();
        assert!(
            enqueue < Duration::from_millis(500),
            "l'envoi de contrôle a bloqué l'appelant : {enqueue:?}"
        );

        let deadline = Instant::now() + Duration::from_secs(3);
        let mut second = None;
        while Instant::now() < deadline && second.is_none() {
            second = viewer.take_frame();
            if second.is_none() {
                thread::sleep(Duration::from_millis(5));
            }
        }
        let second = second.expect("la trame suivante aurait dû arriver malgré la rafale");
        assert_eq!(second.width, 16);
        assert!(
            started.elapsed() < Duration::from_secs(2),
            "réception vidéo retardée par la rafale de contrôle"
        );
        viewer.stop();
        server.join().unwrap();
    }
}
