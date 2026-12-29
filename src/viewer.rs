//! Client spectateur : se connecte au partageur, s'authentifie, reçoit et
//! décode les trames JPEG.

use crate::audio::AudioPlayer;
use crate::protocol::{
    read_audio_payload, read_frame_payload, read_packet_header, read_server_hello, write_ack,
    write_client_hello_version, PacketHeader, DEFAULT_PORT, PROTOCOL_VERSION, PROTOCOL_VERSION_ACK,
    PROTOCOL_VERSION_AUDIO, STATUS_BAD_CODE, STATUS_OK,
};
use std::io::{BufReader, BufWriter, ErrorKind};
use std::net::{Shutdown, SocketAddr, TcpStream, ToSocketAddrs};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc::{self, Receiver, Sender};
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

#[derive(Debug)]
pub enum ViewerEvent {
    Connected { server_name: String },
    Error(String),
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

    /// Demande l'arrêt de la réception. Le thread se termine rapidement.
    pub fn stop(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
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

/// Lance la connexion, la réception et le décodage des trames dans un thread
/// dédié.
///
/// `wake` est appelé à chaque événement pour réveiller l'interface ; les
/// images décodées sont récupérées avec [`ViewerHandle::take_frame`].
pub fn connect_viewer<W>(address: SocketAddr, code: u32, wake: W) -> ViewerHandle
where
    W: Fn() + Send + 'static,
{
    let stop = Arc::new(AtomicBool::new(false));
    let stream_slot: Arc<Mutex<Option<TcpStream>>> = Arc::new(Mutex::new(None));
    let latest_slot: Arc<Mutex<Option<ReceivedFrame>>> = Arc::new(Mutex::new(None));
    let audio_packets = Arc::new(AtomicU64::new(0));
    let audio_error: Arc<Mutex<Option<String>>> = Arc::new(Mutex::new(None));
    let (sender, receiver) = mpsc::channel();

    let stop_thread = stop.clone();
    let stream_thread = stream_slot.clone();
    let latest_thread = latest_slot.clone();
    let audio_packets_thread = audio_packets.clone();
    let audio_error_thread = audio_error.clone();
    let thread = thread::Builder::new()
        .name("aircast-viewer".to_string())
        .spawn(move || {
            let result = run_viewer(
                address,
                code,
                &stop_thread,
                &stream_thread,
                &latest_thread,
                &audio_packets_thread,
                &audio_error_thread,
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

fn run_viewer<W>(
    address: SocketAddr,
    code: u32,
    stop: &AtomicBool,
    stream_slot: &Mutex<Option<TcpStream>>,
    latest_slot: &Mutex<Option<ReceivedFrame>>,
    audio_packets: &AtomicU64,
    audio_error: &Mutex<Option<String>>,
    wake: &W,
    events: &Sender<ViewerEvent>,
) -> Result<(), String>
where
    W: Fn(),
{
    // Un spectateur récent demande d'abord le protocole v3 (accusés de
    // réception et audio). Un hôte plus ancien refuse les versions qu'il ne
    // connaît pas en fermant la connexion : on réessaie alors en version 2
    // puis en version 1.
    let mut version = PROTOCOL_VERSION_AUDIO;
    let (mut reader, mut writer, server_name) = loop {
        let stream = connect_first(&[address])?;
        if stop.load(Ordering::Relaxed) {
            return Ok(());
        }
        let _ = stream.set_nodelay(true);

        let reader_stream = stream.try_clone().map_err(|e| e.to_string())?;
        let writer_stream = stream.try_clone().map_err(|e| e.to_string())?;
        // Sous Windows, chaque descripteur obtenu par `try_clone` peut garder
        // son propre délai : on règle donc explicitement les délais sur les
        // deux descripteurs utilisés pendant la poignée de main.
        for handle in [&reader_stream, &writer_stream] {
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
        let mut writer = BufWriter::new(writer_stream);

        write_client_hello_version(&mut writer, version, code)
            .map_err(|e| format!("Impossible d'envoyer la demande de connexion : {e}"))?;
        match read_server_hello(&mut reader) {
            Ok((STATUS_OK, server_name)) => break (reader, writer, server_name),
            Ok((STATUS_BAD_CODE, _)) => {
                return Err("Code de sécurité incorrect.".to_string());
            }
            Ok((_status, _)) => {
                return Err("Le partageur a refusé la connexion.".to_string());
            }
            Err(error) => {
                let fallback = if version == PROTOCOL_VERSION_AUDIO {
                    Some(PROTOCOL_VERSION_ACK)
                } else if version == PROTOCOL_VERSION_ACK {
                    Some(PROTOCOL_VERSION)
                } else {
                    None
                };
                if let Some(next_version) = fallback {
                    if !stop.load(Ordering::Relaxed) && can_fallback_to_v1(&error) {
                        *stream_slot.lock().unwrap_or_else(|e| e.into_inner()) = None;
                        version = next_version;
                        continue;
                    }
                }
                return Err(format!("Réponse du partageur invalide : {error}"));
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
    writer
        .get_ref()
        .set_write_timeout(None)
        .map_err(|e| format!("Configuration du réseau impossible : {e}"))?;

    let _ = events.send(ViewerEvent::Connected { server_name });
    wake();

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
                let (rgb, width, height) =
                    decode_jpeg(&payload).map_err(|e| format!("Flux vidéo interrompu : {e}"))?;
                *latest_slot.lock().unwrap_or_else(|e| e.into_inner()) = Some(ReceivedFrame {
                    width,
                    height,
                    jpeg_len,
                    rgb,
                });
                if version >= PROTOCOL_VERSION_ACK {
                    // Accusé envoyé après le décodage : l'hôte ne prépare la trame
                    // suivante qu'une fois celle-ci réellement prête à l'affichage.
                    if let Err(error) = write_ack(&mut writer, header.seq) {
                        if stop.load(Ordering::Relaxed) {
                            return Ok(());
                        }
                        return Err(format!("Flux vidéo interrompu : {error}"));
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
        }
    }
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
            let (_v, code) = read_client_hello(&mut reader).unwrap();
            assert_eq!(code, 424_242);
            let mut writer = BufWriter::new(stream.try_clone().unwrap());
            write_server_hello(&mut writer, STATUS_OK, "Serveur test").unwrap();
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
                    ViewerEvent::Connected { server_name } => {
                        assert_eq!(server_name, "Serveur test");
                        connected = true;
                    }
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
            let _ = read_client_hello(&mut reader).unwrap();
            let mut writer = BufWriter::new(stream.try_clone().unwrap());
            write_server_hello(&mut writer, STATUS_OK, "Serveur muet").unwrap();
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
            // Hôte v2 (sans audio) : il refuse la version 3.
            let (mut first, _) = listener.accept().unwrap();
            first
                .set_read_timeout(Some(Duration::from_secs(3)))
                .unwrap();
            let mut hello = [0u8; 10];
            first.read_exact(&mut hello).unwrap();
            assert_eq!(
                u16::from_be_bytes([hello[4], hello[5]]),
                PROTOCOL_VERSION_AUDIO
            );
            drop(first);

            // Hôte v1 : il refuse la version 2.
            let (mut second, _) = listener.accept().unwrap();
            second
                .set_read_timeout(Some(Duration::from_secs(3)))
                .unwrap();
            let mut hello = [0u8; 10];
            second.read_exact(&mut hello).unwrap();
            assert_eq!(
                u16::from_be_bytes([hello[4], hello[5]]),
                PROTOCOL_VERSION_ACK
            );
            drop(second);

            let (third, _) = listener.accept().unwrap();
            third
                .set_read_timeout(Some(Duration::from_secs(3)))
                .unwrap();
            let mut reader = BufReader::new(third.try_clone().unwrap());
            let (version, code) = read_client_hello(&mut reader).unwrap();
            assert_eq!(version, PROTOCOL_VERSION);
            assert_eq!(code, 135_790);
            let mut writer = BufWriter::new(third.try_clone().unwrap());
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
            ViewerEvent::Connected { server_name } => assert_eq!(server_name, "Ancien hôte"),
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
    fn viewer_reports_wrong_code() {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let server = thread::spawn(move || {
            let (stream, _) = listener.accept().unwrap();
            let mut reader = BufReader::new(stream.try_clone().unwrap());
            let _ = read_client_hello(&mut reader).unwrap();
            let mut writer = BufWriter::new(stream);
            write_server_hello(&mut writer, STATUS_BAD_CODE, "Serveur").unwrap();
        });
        let viewer = connect_viewer(addr, 1, || {});
        let event = viewer.events.recv_timeout(Duration::from_secs(5)).unwrap();
        match event {
            ViewerEvent::Error(message) => assert!(message.contains("Code de sécurité incorrect")),
            other => panic!("événement inattendu : {other:?}"),
        }
        server.join().unwrap();
    }
}
