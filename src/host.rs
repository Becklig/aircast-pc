//! Serveur de partage : écoute TCP, authentifie les spectateurs et leur
//! envoie la dernière image encodée.

use crate::audio::{self, AudioCaptureHandle, AudioStatus};
use crate::capture::{self, CaptureConfig, CaptureStatus};
use crate::control::{self, ControlEvent, InputSink};
use crate::discovery;
use crate::protocol::{
    self, codes_equal, tokens_equal, write_audio_packet, write_control_state, write_frame,
    write_server_hello, write_server_hello_v4, write_server_hello_v5, ClientMessage, ControlState,
    FrameHeader, AUDIO_HEADER_LEN, PORT_RANGE, PROTOCOL_VERSION_ACK, PROTOCOL_VERSION_AUDIO,
    PROTOCOL_VERSION_CONTROL, PROTOCOL_VERSION_TRUST, STATUS_BAD_CODE, STATUS_BAD_TOKEN, STATUS_OK,
};
use crate::settings::{self, TrustedDevice};
use std::collections::{HashSet, VecDeque};
use std::io::{BufReader, BufWriter, Read};
use std::net::{SocketAddr, TcpListener, TcpStream};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc::{self, RecvTimeoutError, Sender};
use std::sync::{Arc, Condvar, Mutex};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

/// Mesures du contrôle à distance d'un partage.
#[derive(Default)]
pub struct ControlMetrics {
    /// Date (ms depuis l'époque Unix) du dernier événement reçu d'un spectateur.
    last_event_ms: AtomicU64,
    injected: AtomicU64,
    rejected: AtomicU64,
}

impl ControlMetrics {
    fn mark_event(&self) {
        self.last_event_ms.store(unix_millis(), Ordering::Relaxed);
    }

    fn is_active(&self) -> bool {
        let last = self.last_event_ms.load(Ordering::Relaxed);
        last > 0 && unix_millis().saturating_sub(last) < CONTROL_ACTIVE_WINDOW_MS
    }
}

const CONTROL_ACTIVE_WINDOW_MS: u64 = 1500;

fn unix_millis() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_millis() as u64)
        .unwrap_or(0)
}

struct ControlRuntime {
    sink: Arc<dyn InputSink>,
    bounds: Arc<Mutex<CaptureStatus>>,
    metrics: Arc<ControlMetrics>,
}

#[derive(Clone)]
pub struct HostConfig {
    pub port: u16,
    pub code: u32,
    pub device_name: String,
    pub capture: CaptureConfig,
    /// Partager l'audio du système avec les spectateurs du protocole v3.
    pub share_audio: bool,
    /// Identifiant stable de cet hôte (retourné aux spectateurs en v4).
    pub host_id: String,
    /// Liste partagée avec l'interface des appareils déjà autorisés.
    pub trusted_devices: Arc<Mutex<Vec<TrustedDevice>>>,
    /// Enregistrer les nouveaux appairages dans le fichier de configuration.
    pub persist_trust: bool,
    /// Autoriser le contrôle à distance (souris et clavier, protocole v5).
    pub remote_control: bool,
    /// Backend d'injection personnalisé (tests). `None` = plateforme réelle.
    pub input_sink: Option<Arc<dyn InputSink>>,
}

#[derive(Clone)]
struct HostAuth {
    code: u32,
    device_name: String,
    host_id: String,
    trusted_devices: Arc<Mutex<Vec<TrustedDevice>>>,
    persist_trust: bool,
    control: Option<Arc<ControlRuntime>>,
    control_metrics: Arc<ControlMetrics>,
}

/// Nombre maximal de paquets audio conservés pour les spectateurs
/// (environ 100 ms : 5 paquets de 20 ms). Au-delà, les plus anciens sont
/// abandonnés pour que la latence ne s'accumule jamais.
const MAX_AUDIO_QUEUE: usize = 5;

#[derive(Debug, Clone)]
pub struct StreamFrame {
    pub width: u32,
    pub height: u32,
    pub seq: u64,
    pub jpeg: Arc<Vec<u8>>,
}

struct Shared {
    latest: Option<Arc<StreamFrame>>,
    viewers: u32,
    audio: VecDeque<(u64, Arc<Vec<u8>>)>,
    next_audio_seq: u64,
}

struct Hub {
    shared: Mutex<Shared>,
    changed: Condvar,
    bytes_sent: AtomicU64,
    frames_sent: AtomicU64,
    audio_bytes_sent: AtomicU64,
    audio_packets_sent: AtomicU64,
}

impl Hub {
    fn publish(&self, frame: Arc<StreamFrame>) {
        let mut guard = self.shared.lock().unwrap_or_else(|e| e.into_inner());
        guard.latest = Some(frame);
        drop(guard);
        self.changed.notify_all();
    }

    fn publish_audio(&self, pcm: Vec<u8>) {
        if pcm.is_empty() {
            return;
        }
        let mut guard = self.shared.lock().unwrap_or_else(|e| e.into_inner());
        guard.next_audio_seq = guard.next_audio_seq.wrapping_add(1);
        let seq = guard.next_audio_seq;
        if guard.viewers == 0 {
            // Personne n'écoute : on ne constitue pas d'historique qui serait
            // rejoué en retard au prochain spectateur.
            guard.audio.clear();
        } else {
            if guard.audio.len() >= MAX_AUDIO_QUEUE {
                guard.audio.pop_front();
            }
            guard.audio.push_back((seq, Arc::new(pcm)));
        }
        drop(guard);
        self.changed.notify_all();
    }
}

struct ViewerGuard<'a> {
    hub: &'a Hub,
    audio_start_seq: u64,
}

impl<'a> ViewerGuard<'a> {
    fn new(hub: &'a Hub) -> Self {
        let mut guard = hub.shared.lock().unwrap_or_else(|e| e.into_inner());
        guard.viewers = guard.viewers.saturating_add(1);
        let audio_start_seq = guard.next_audio_seq;
        Self {
            hub,
            audio_start_seq,
        }
    }

    fn audio_start_seq(&self) -> u64 {
        self.audio_start_seq
    }
}

impl Drop for ViewerGuard<'_> {
    fn drop(&mut self) {
        let mut guard = self.hub.shared.lock().unwrap_or_else(|e| e.into_inner());
        guard.viewers = guard.viewers.saturating_sub(1);
        if guard.viewers == 0 {
            guard.audio.clear();
        }
    }
}

pub struct HostHandle {
    port: u16,
    code: u32,
    hub: Arc<Hub>,
    stop: Arc<AtomicBool>,
    capture_status: Arc<Mutex<CaptureStatus>>,
    capture_thread: Option<JoinHandle<()>>,
    audio_capture: Option<AudioCaptureHandle>,
    listener_thread: Option<JoinHandle<()>>,
    discovery_thread: Option<JoinHandle<()>>,
    remote_control_allowed: bool,
    remote_control_reason: Option<String>,
    control_metrics: Arc<ControlMetrics>,
}

impl HostHandle {
    pub fn port(&self) -> u16 {
        self.port
    }

    pub fn code(&self) -> u32 {
        self.code
    }

    pub fn viewers(&self) -> u32 {
        self.hub
            .shared
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .viewers
    }

    pub fn capture_status(&self) -> CaptureStatus {
        self.capture_status
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
    }

    pub fn frames_sent(&self) -> u64 {
        self.hub.frames_sent.load(Ordering::Relaxed)
    }

    pub fn bytes_sent(&self) -> u64 {
        self.hub.bytes_sent.load(Ordering::Relaxed)
    }

    pub fn audio_status(&self) -> AudioStatus {
        self.audio_capture
            .as_ref()
            .map(AudioCaptureHandle::status)
            .unwrap_or(AudioStatus::Disabled)
    }

    /// Indique si ce partage autorise le contrôle à distance et si le système
    /// permet effectivement l'injection d'entrées.
    pub fn remote_control_allowed(&self) -> bool {
        self.remote_control_allowed
    }

    /// Raison pour laquelle le contrôle est indisponible, si l'hôte l'a demandé
    /// mais que la plateforme ne le permet pas (Wayland natif, XTEST absent...).
    pub fn remote_control_reason(&self) -> Option<String> {
        self.remote_control_reason.clone()
    }

    /// `true` si un spectateur a envoyé une entrée récemment.
    pub fn remote_control_active(&self) -> bool {
        self.control_metrics.is_active()
    }

    #[cfg(test)]
    pub fn control_events_injected(&self) -> u64 {
        self.control_metrics.injected.load(Ordering::Relaxed)
    }

    #[cfg(test)]
    pub fn control_events_rejected(&self) -> u64 {
        self.control_metrics.rejected.load(Ordering::Relaxed)
    }

    #[cfg(test)]
    pub fn set_capture_bounds_for_test(&self, bounds: crate::capture::CaptureBounds) {
        self.capture_status
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .bounds = Some(bounds);
    }

    #[cfg(test)]
    pub fn audio_packets_sent(&self) -> u64 {
        self.hub.audio_packets_sent.load(Ordering::Relaxed)
    }

    #[cfg(test)]
    pub fn audio_bytes_sent(&self) -> u64 {
        self.hub.audio_bytes_sent.load(Ordering::Relaxed)
    }

    /// Arrête le partage et libère le port. Bloque au plus quelques centaines
    /// de millisecondes.
    pub fn stop(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
        self.hub.changed.notify_all();
        if let Some(mut audio) = self.audio_capture.take() {
            audio.stop();
        }
        if let Some(handle) = self.discovery_thread.take() {
            let _ = handle.join();
        }
        if let Some(handle) = self.listener_thread.take() {
            let _ = handle.join();
        }
        if let Some(handle) = self.capture_thread.take() {
            let _ = handle.join();
        }
    }
}

impl Drop for HostHandle {
    fn drop(&mut self) {
        self.stop();
    }
}

fn bind_listener(preferred_port: u16) -> Result<(TcpListener, u16), String> {
    let mut last_error = String::new();
    for offset in 0..PORT_RANGE {
        let Some(port) = preferred_port.checked_add(offset) else {
            break;
        };
        let addr = SocketAddr::from(([0, 0, 0, 0], port));
        match TcpListener::bind(addr) {
            Ok(listener) => {
                if let Err(error) = listener.set_nonblocking(true) {
                    last_error = error.to_string();
                    continue;
                }
                let bound_port = listener
                    .local_addr()
                    .map(|addr| addr.port())
                    .unwrap_or(port);
                return Ok((listener, bound_port));
            }
            Err(error) => last_error = error.to_string(),
        }
    }
    Err(format!(
        "Impossible d'ouvrir un port entre {preferred_port} et {} : {last_error}",
        preferred_port.saturating_add(PORT_RANGE - 1)
    ))
}

/// Démarre le serveur de partage. Renvoie une erreur lisible si le port est
/// occupé ou si la capture ne peut pas démarrer.
pub fn start_host(mut config: HostConfig) -> Result<HostHandle, String> {
    if config.port == 0 {
        config.port = protocol::DEFAULT_PORT;
    }
    start_host_inner(config, true)
}

fn start_host_inner(config: HostConfig, with_capture: bool) -> Result<HostHandle, String> {
    let (listener, bound_port) = bind_listener(config.port)?;
    let hub = Arc::new(Hub {
        shared: Mutex::new(Shared {
            latest: None,
            viewers: 0,
            audio: VecDeque::new(),
            next_audio_seq: 0,
        }),
        changed: Condvar::new(),
        bytes_sent: AtomicU64::new(0),
        frames_sent: AtomicU64::new(0),
        audio_bytes_sent: AtomicU64::new(0),
        audio_packets_sent: AtomicU64::new(0),
    });
    let stop = Arc::new(AtomicBool::new(false));
    let capture_status = Arc::new(Mutex::new(CaptureStatus::default()));
    let share_audio = config.share_audio;
    let control_metrics = Arc::new(ControlMetrics::default());
    // Le contrôle à distance n'est annoncé que si l'hôte l'a demandé et que
    // l'injection d'entrées est réellement disponible sur cette plateforme.
    let (control_runtime, remote_control_allowed, remote_control_reason) = if config.remote_control
    {
        let sink = config
            .input_sink
            .clone()
            .unwrap_or_else(control::create_platform_sink);
        if sink.available() {
            (
                Some(Arc::new(ControlRuntime {
                    sink,
                    bounds: capture_status.clone(),
                    metrics: control_metrics.clone(),
                })),
                true,
                None,
            )
        } else {
            (
                None,
                false,
                Some(
                    sink.unavailable_reason()
                        .unwrap_or_else(|| "Contrôle à distance indisponible.".to_string()),
                ),
            )
        }
    } else {
        (None, false, None)
    };

    let capture_thread = if with_capture {
        let hub_for_capture = hub.clone();
        Some(capture::spawn_capture(
            config.capture,
            stop.clone(),
            capture_status.clone(),
            move |seq, width, height, jpeg| {
                hub_for_capture.publish(Arc::new(StreamFrame {
                    width,
                    height,
                    seq,
                    jpeg: Arc::new(jpeg),
                }));
            },
        ))
    } else {
        None
    };

    let audio_capture = if with_capture && share_audio {
        let hub_for_audio = hub.clone();
        Some(audio::spawn_capture(move |packet| {
            hub_for_audio.publish_audio(packet);
        }))
    } else {
        None
    };

    // Répond aux recherches automatiques des spectateurs du réseau local.
    let host_id = if config.host_id.trim().is_empty() {
        protocol::random_host_id()
    } else {
        config.host_id.trim().to_string()
    };
    let discovery_thread = if with_capture {
        discovery::spawn_responder(
            bound_port,
            config.device_name.clone(),
            host_id.clone(),
            stop.clone(),
        )
    } else {
        None
    };

    let hub_for_listener = hub.clone();
    let stop_for_listener = stop.clone();
    let code = config.code;
    let device_name = config.device_name.clone();
    let auth = HostAuth {
        code,
        device_name,
        host_id,
        trusted_devices: config.trusted_devices.clone(),
        persist_trust: config.persist_trust,
        control: control_runtime,
        control_metrics: control_metrics.clone(),
    };
    let listener_thread = thread::Builder::new()
        .name("aircast-host".to_string())
        .spawn(move || {
            while !stop_for_listener.load(Ordering::Relaxed) {
                match listener.accept() {
                    Ok((stream, _addr)) => {
                        let hub = hub_for_listener.clone();
                        let stop = stop_for_listener.clone();
                        let auth = auth.clone();
                        let _ = thread::Builder::new()
                            .name("aircast-client".to_string())
                            .spawn(move || handle_client(stream, auth, hub, stop));
                    }
                    Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {
                        thread::sleep(Duration::from_millis(50));
                    }
                    Err(_) => thread::sleep(Duration::from_millis(100)),
                }
            }
        })
        .map_err(|e| format!("Impossible de démarrer le serveur : {e}"))?;

    Ok(HostHandle {
        port: bound_port,
        code,
        hub,
        stop,
        capture_status,
        capture_thread,
        audio_capture,
        listener_thread: Some(listener_thread),
        discovery_thread,
        remote_control_allowed,
        remote_control_reason,
        control_metrics,
    })
}

fn handle_client(stream: TcpStream, auth: HostAuth, hub: Arc<Hub>, stop: Arc<AtomicBool>) {
    // Sous Windows, un socket accepté par un écouteur non bloquant hérite du
    // mode non bloquant (contrairement à Linux). On force donc le mode
    // bloquant : sinon les lectures et écritures échouent avec WouldBlock et
    // le partage se referme aussitôt après la connexion du spectateur.
    if stream.set_nonblocking(false).is_err() {
        return;
    }
    let _ = stream.set_nodelay(true);
    let _ = serve_client(stream, &auth, hub, stop);
}

fn clean_client_name(name: &str) -> String {
    let cleaned: String = name
        .trim()
        .chars()
        .filter(|ch| !ch.is_control())
        .take(settings::MAX_DEVICE_NAME_CHARS)
        .collect();
    if cleaned.is_empty() {
        "Appareil sans nom".to_string()
    } else {
        cleaned
    }
}

fn serve_client(
    stream: TcpStream,
    auth: &HostAuth,
    hub: Arc<Hub>,
    stop: Arc<AtomicBool>,
) -> std::io::Result<()> {
    // Les délais sont posés explicitement sur chaque descripteur : sous
    // Windows, un clone de socket peut ne pas hériter des délais de l'original.
    stream.set_write_timeout(Some(Duration::from_secs(8)))?;
    let reader_stream = stream.try_clone()?;
    reader_stream.set_read_timeout(Some(Duration::from_secs(5)))?;
    let mut reader = BufReader::new(reader_stream);
    let mut writer = BufWriter::new(stream);

    let hello = protocol::read_client_hello_info(&mut reader)?;
    let version = hello.version;
    if version >= PROTOCOL_VERSION_TRUST {
        let (status, token) = match hello.token.as_deref() {
            Some(token) => {
                let mut guard = auth
                    .trusted_devices
                    .lock()
                    .unwrap_or_else(|e| e.into_inner());
                let matched = guard
                    .iter()
                    .position(|device| tokens_equal(&device.token, token));
                match matched {
                    Some(index) => {
                        if guard[index].name.is_empty() || guard[index].name == "Appareil sans nom"
                        {
                            let name = clean_client_name(&hello.client_name);
                            if !name.is_empty() && guard[index].name != name {
                                guard[index].name = name;
                                if auth.persist_trust {
                                    let _ = settings::persist_trust(&auth.host_id, &guard);
                                }
                            }
                        }
                        (STATUS_OK, guard[index].token.clone())
                    }
                    None => (STATUS_BAD_TOKEN, String::new()),
                }
            }
            None => {
                if !codes_equal(hello.code, auth.code) {
                    (STATUS_BAD_CODE, String::new())
                } else {
                    let token = protocol::random_token();
                    let device = TrustedDevice {
                        token: token.clone(),
                        name: clean_client_name(&hello.client_name),
                        added_at: settings::unix_now(),
                    };
                    let mut guard = auth
                        .trusted_devices
                        .lock()
                        .unwrap_or_else(|e| e.into_inner());
                    if guard.len() >= settings::MAX_TRUSTED_DEVICES {
                        guard.remove(0);
                    }
                    guard.push(device);
                    if auth.persist_trust {
                        let _ = settings::persist_trust(&auth.host_id, &guard);
                    }
                    (STATUS_OK, token)
                }
            }
        };
        if status != STATUS_OK {
            // Petit délai pour ralentir les tentatives de devinette.
            thread::sleep(Duration::from_millis(350));
        }
        let control_allowed = status == STATUS_OK && auth.control.is_some();
        if version >= PROTOCOL_VERSION_CONTROL {
            write_server_hello_v5(
                &mut writer,
                status,
                &auth.device_name,
                &auth.host_id,
                if status == STATUS_OK { &token } else { "" },
                control_allowed,
            )?;
        } else {
            write_server_hello_v4(
                &mut writer,
                status,
                &auth.device_name,
                &auth.host_id,
                if status == STATUS_OK { &token } else { "" },
            )?;
        }
        if status != STATUS_OK {
            return Ok(());
        }
        if version >= PROTOCOL_VERSION_CONTROL {
            // État initial du contrôle : autorisé ou non, inactif.
            write_control_state(
                &mut writer,
                ControlState {
                    allowed: control_allowed,
                    active: false,
                },
            )?;
        }
    } else {
        let client_code = hello.code;
        if !codes_equal(client_code, auth.code) {
            // Petit délai pour ralentir les tentatives de devinette du code.
            thread::sleep(Duration::from_millis(350));
            write_server_hello(&mut writer, STATUS_BAD_CODE, &auth.device_name)?;
            return Ok(());
        }
        write_server_hello(&mut writer, STATUS_OK, &auth.device_name)?;
    }

    let viewer = ViewerGuard::new(&hub);
    if version >= PROTOCOL_VERSION_AUDIO {
        // Version 3 : accusés de réception et paquets audio entrelacés.
        // Chaque spectateur démarre sur le flux audio courant : l'historique
        // éventuel déjà en file ne lui est pas rejoué.
        reader
            .get_ref()
            .set_read_timeout(Some(Duration::from_millis(200)))?;
        if version >= PROTOCOL_VERSION_CONTROL {
            serve_client_stream(
                reader,
                writer,
                hub.clone(),
                stop,
                viewer.audio_start_seq(),
                ClientReadMode::FramedV5,
                auth.control.clone(),
                auth.control_metrics.clone(),
            )
        } else {
            serve_client_v3(reader, writer, hub.clone(), stop, viewer.audio_start_seq())
        }
    } else if version >= PROTOCOL_VERSION_ACK {
        // Version 2 : lecture des accusés de réception avec un délai court
        // pour pouvoir s'arrêter proprement.
        reader
            .get_ref()
            .set_read_timeout(Some(Duration::from_millis(200)))?;
        serve_client_acked(&mut reader, &mut writer, &hub, &stop)
    } else {
        serve_client_continuous(&mut writer, &hub, &stop)
    }
}

/// Attend la trame la plus récente dont la séquence dépasse `last_seq`.
/// Renvoie `None` quand le partage s'arrête.
fn wait_latest(hub: &Hub, stop: &AtomicBool, last_seq: u64) -> Option<Arc<StreamFrame>> {
    let mut guard = hub.shared.lock().unwrap_or_else(|e| e.into_inner());
    loop {
        if stop.load(Ordering::Relaxed) {
            return None;
        }
        if let Some(frame) = guard.latest.as_ref() {
            if frame.seq > last_seq {
                return Some(frame.clone());
            }
        }
        let (next, _timeout) = hub
            .changed
            .wait_timeout(guard, Duration::from_millis(150))
            .unwrap_or_else(|e| e.into_inner());
        guard = next;
    }
}

fn frame_is_valid(frame: &StreamFrame) -> bool {
    frame.jpeg.len() <= protocol::MAX_FRAME_BYTES
        && frame.jpeg.len() > 0
        && frame.width > 0
        && frame.height > 0
        && frame.width <= protocol::MAX_DIMENSION
        && frame.height <= protocol::MAX_DIMENSION
}

/// Ancien comportement (protocole v1) : envoi continu de chaque trame.
fn serve_client_continuous(
    writer: &mut BufWriter<TcpStream>,
    hub: &Hub,
    stop: &AtomicBool,
) -> std::io::Result<()> {
    let mut last_seq: u64 = 0;
    loop {
        let Some(frame) = wait_latest(hub, stop, last_seq) else {
            return Ok(());
        };
        last_seq = frame.seq;
        if !frame_is_valid(&frame) {
            continue;
        }
        let header = FrameHeader {
            width: frame.width,
            height: frame.height,
            seq: frame.seq,
            payload_len: frame.jpeg.len() as u32,
        };
        write_frame(writer, header, &frame.jpeg)?;
        hub.frames_sent.fetch_add(1, Ordering::Relaxed);
        hub.bytes_sent
            .fetch_add(frame.jpeg.len() as u64, Ordering::Relaxed);
    }
}

/// Protocole v2 : une seule trame en vol à la fois. Le spectateur acquitte
/// après décodage ; le partageur envoie alors la dernière image disponible et
/// saute les intermédiaires, ce qui borne la latence même si le réseau ou le
/// décodage ralentit.
fn serve_client_acked(
    reader: &mut BufReader<TcpStream>,
    writer: &mut BufWriter<TcpStream>,
    hub: &Hub,
    stop: &AtomicBool,
) -> std::io::Result<()> {
    const ACK_TIMEOUT: Duration = Duration::from_secs(10);
    let mut last_seq: u64 = 0;
    loop {
        let Some(frame) = wait_latest(hub, stop, last_seq) else {
            return Ok(());
        };
        last_seq = frame.seq;
        if !frame_is_valid(&frame) {
            continue;
        }
        let header = FrameHeader {
            width: frame.width,
            height: frame.height,
            seq: frame.seq,
            payload_len: frame.jpeg.len() as u32,
        };
        write_frame(writer, header, &frame.jpeg)?;
        hub.frames_sent.fetch_add(1, Ordering::Relaxed);
        hub.bytes_sent
            .fetch_add(frame.jpeg.len() as u64, Ordering::Relaxed);

        // Attend l'accusé de réception de cette trame (ou d'une plus récente).
        // Le tampon est conservé entre deux délais dépassés pour ne jamais
        // perdre un accusé arrivé en plusieurs morceaux.
        let deadline = Instant::now() + ACK_TIMEOUT;
        let mut acked = false;
        let mut ack_buf = [0u8; protocol::ACK_LEN];
        let mut ack_filled = 0;
        while !acked {
            if stop.load(Ordering::Relaxed) {
                return Ok(());
            }
            match reader.read(&mut ack_buf[ack_filled..]) {
                Ok(0) => return Ok(()),
                Ok(read) => {
                    ack_filled += read;
                    if ack_filled == ack_buf.len() {
                        let seq = u64::from_be_bytes(ack_buf);
                        ack_filled = 0;
                        if seq >= frame.seq {
                            acked = true;
                        }
                    }
                }
                Err(error)
                    if matches!(
                        error.kind(),
                        std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut
                    ) =>
                {
                    if Instant::now() >= deadline {
                        // Spectateur figé : on libère la connexion.
                        return Ok(());
                    }
                }
                Err(error) => return Err(error),
            }
        }
    }
}

/// Protocole v3 : comme la version 2 (une seule trame vidéo en vol, saut des
/// images intermédiaires), avec en plus les paquets audio PCM intercalés
/// pendant l'attente de l'accusé de réception vidéo.
fn serve_client_v3(
    reader: BufReader<TcpStream>,
    writer: BufWriter<TcpStream>,
    hub: Arc<Hub>,
    stop: Arc<AtomicBool>,
    audio_start_seq: u64,
) -> std::io::Result<()> {
    serve_client_stream(
        reader,
        writer,
        hub,
        stop,
        audio_start_seq,
        ClientReadMode::RawAck,
        None,
        Arc::new(ControlMetrics::default()),
    )
}

#[derive(Clone, Copy)]
enum ClientReadMode {
    RawAck,
    FramedV5,
}

struct ControlInput {
    tx: Option<Sender<ControlEvent>>,
    join: Option<JoinHandle<()>>,
}

impl ControlInput {
    fn spawn(runtime: Arc<ControlRuntime>, stop: Arc<AtomicBool>) -> Self {
        let (tx, rx) = mpsc::channel::<ControlEvent>();
        let join = thread::Builder::new()
            .name("aircast-input".to_string())
            .spawn(move || {
                // Mémorise les touches et boutons encore enfoncés pour tout
                // relâcher à la déconnexion du spectateur (aucune touche
                // bloquée sur le PC hôte).
                let mut held_keys: HashSet<control::ControlKey> = HashSet::new();
                let mut held_buttons: HashSet<control::MouseButton> = HashSet::new();
                let inject = |event: ControlEvent| {
                    let bounds = runtime
                        .bounds
                        .lock()
                        .unwrap_or_else(|e| e.into_inner())
                        .bounds;
                    control::apply_control_event(runtime.sink.as_ref(), event, bounds);
                    runtime.metrics.injected.fetch_add(1, Ordering::Relaxed);
                };
                loop {
                    if stop.load(Ordering::Relaxed) {
                        break;
                    }
                    match rx.recv_timeout(Duration::from_millis(50)) {
                        Ok(event) => {
                            match event {
                                ControlEvent::Key { key, pressed } => {
                                    if pressed {
                                        held_keys.insert(key);
                                    } else {
                                        held_keys.remove(&key);
                                    }
                                }
                                ControlEvent::MouseButton { button, pressed } => {
                                    if pressed {
                                        held_buttons.insert(button);
                                    } else {
                                        held_buttons.remove(&button);
                                    }
                                }
                                _ => {}
                            }
                            inject(event);
                        }
                        Err(RecvTimeoutError::Timeout) => {}
                        Err(RecvTimeoutError::Disconnected) => break,
                    }
                }
                for button in held_buttons {
                    inject(ControlEvent::MouseButton {
                        button,
                        pressed: false,
                    });
                }
                for key in held_keys {
                    inject(ControlEvent::Key {
                        key,
                        pressed: false,
                    });
                }
            })
            .ok();
        Self { tx: Some(tx), join }
    }
}

fn read_raw_ack_stream(
    reader: &mut BufReader<TcpStream>,
    ack_seq: &AtomicU64,
    hub: &Hub,
    stop: &AtomicBool,
    done: &AtomicBool,
) {
    let mut ack_buf = [0u8; protocol::ACK_LEN];
    let mut filled = 0usize;
    loop {
        if stop.load(Ordering::Relaxed) || done.load(Ordering::Relaxed) {
            break;
        }
        match reader.read(&mut ack_buf[filled..]) {
            Ok(0) => break,
            Ok(read) => {
                filled += read;
                if filled == ack_buf.len() {
                    let seq = u64::from_be_bytes(ack_buf);
                    ack_seq.store(seq, Ordering::Relaxed);
                    filled = 0;
                    hub.changed.notify_all();
                }
            }
            Err(error)
                if matches!(
                    error.kind(),
                    std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut
                ) => {}
            Err(_) => break,
        }
    }
}

/// Lit les messages encadrés v5 (accusés typés et événements de contrôle).
/// Renvoie `false` en cas de violation du protocole (ou d'entrée refusée), ce
/// qui ferme la connexion du spectateur.
fn read_framed_stream(
    reader: &mut BufReader<TcpStream>,
    ack_seq: &AtomicU64,
    hub: &Hub,
    stop: &AtomicBool,
    done: &AtomicBool,
    control_tx: Option<&Sender<ControlEvent>>,
    metrics: &ControlMetrics,
) -> bool {
    let mut buf: Vec<u8> = Vec::with_capacity(1024);
    let mut chunk = [0u8; 512];
    loop {
        if stop.load(Ordering::Relaxed) || done.load(Ordering::Relaxed) {
            return true;
        }
        let read = match reader.read(&mut chunk) {
            Ok(0) => return true,
            Ok(read) => read,
            Err(error)
                if matches!(
                    error.kind(),
                    std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut
                ) =>
            {
                continue;
            }
            Err(_) => return true,
        };
        buf.extend_from_slice(&chunk[..read]);
        let mut offset = 0usize;
        while offset < buf.len() {
            match protocol::decode_client_message(&buf[offset..]) {
                Ok(Some((message, len))) => {
                    offset += len;
                    match message {
                        ClientMessage::Ack(seq) => {
                            ack_seq.store(seq, Ordering::Relaxed);
                            hub.changed.notify_all();
                        }
                        ClientMessage::Control(event) => match control_tx {
                            Some(tx) => {
                                metrics.mark_event();
                                // Envoi non bloquant : le thread d'injection
                                // traite l'entrée hors du chemin vidéo/ACK.
                                let _ = tx.send(event);
                            }
                            None => {
                                metrics.rejected.fetch_add(1, Ordering::Relaxed);
                                return false;
                            }
                        },
                    }
                }
                Ok(None) => break,
                Err(_) => return false,
            }
        }
        if offset > 0 {
            buf.drain(..offset);
        }
    }
}

/// Protocoles v3/v4 (accusés bruts) et v5 (messages encadrés + contrôle à
/// distance) : une seule trame vidéo en vol, saut des images intermédiaires,
/// paquets audio intercalés et entrées de contrôle traitées hors du chemin
/// critique par un thread dédié.
#[allow(clippy::too_many_arguments)]
fn serve_client_stream(
    mut reader: BufReader<TcpStream>,
    mut writer: BufWriter<TcpStream>,
    hub: Arc<Hub>,
    stop: Arc<AtomicBool>,
    audio_start_seq: u64,
    mode: ClientReadMode,
    control: Option<Arc<ControlRuntime>>,
    metrics: Arc<ControlMetrics>,
) -> std::io::Result<()> {
    const ACK_TIMEOUT: Duration = Duration::from_secs(10);
    let ack_seq = Arc::new(AtomicU64::new(0));
    let done = Arc::new(AtomicBool::new(false));
    let control_input = control.map(|runtime| ControlInput::spawn(runtime, stop.clone()));
    let control_tx = control_input.as_ref().and_then(|input| input.tx.clone());
    let control_allowed = control_input.is_some();

    let ack_reader = ack_seq.clone();
    let done_reader = done.clone();
    let hub_reader = hub.clone();
    let stop_reader = stop.clone();
    let reader_metrics = metrics.clone();
    let reader_thread = thread::Builder::new()
        .name("aircast-client-ack".to_string())
        .spawn(move || {
            match mode {
                ClientReadMode::RawAck => {
                    read_raw_ack_stream(
                        &mut reader,
                        &ack_reader,
                        &hub_reader,
                        &stop_reader,
                        &done_reader,
                    );
                }
                ClientReadMode::FramedV5 => {
                    let clean = read_framed_stream(
                        &mut reader,
                        &ack_reader,
                        &hub_reader,
                        &stop_reader,
                        &done_reader,
                        control_tx.as_ref(),
                        &reader_metrics,
                    );
                    if !clean {
                        done_reader.store(true, Ordering::SeqCst);
                    }
                }
            }
            done_reader.store(true, Ordering::SeqCst);
            hub_reader.changed.notify_all();
        })?;

    let result = (|| -> std::io::Result<()> {
        let mut last_video_seq: u64 = 0;
        let mut last_audio_seq: u64 = audio_start_seq;
        let mut frame_in_flight: Option<(u64, Instant)> = None;
        let mut last_control_active = false;
        loop {
            if stop.load(Ordering::Relaxed) || done.load(Ordering::Relaxed) {
                return Ok(());
            }
            if control_allowed {
                let active = metrics.is_active();
                if active != last_control_active {
                    last_control_active = active;
                    write_control_state(
                        &mut writer,
                        ControlState {
                            allowed: true,
                            active,
                        },
                    )?;
                }
            }
            let ack = ack_seq.load(Ordering::Relaxed);
            if let Some((seq, since)) = frame_in_flight {
                if ack >= seq {
                    frame_in_flight = None;
                } else if since.elapsed() > ACK_TIMEOUT {
                    // Spectateur figé : on libère la connexion.
                    return Ok(());
                }
            }
            let (audio_batch, next_frame) = {
                let guard = hub.shared.lock().unwrap_or_else(|e| e.into_inner());
                let audio_batch: Vec<(u64, Arc<Vec<u8>>)> = guard
                    .audio
                    .iter()
                    .filter(|(seq, _)| *seq > last_audio_seq)
                    .map(|(seq, payload)| (*seq, payload.clone()))
                    .collect();
                let next_frame = if frame_in_flight.is_none() {
                    guard.latest.as_ref().and_then(|frame| {
                        if frame.seq > last_video_seq {
                            Some(frame.clone())
                        } else {
                            None
                        }
                    })
                } else {
                    None
                };
                (audio_batch, next_frame)
            };
            let mut wrote = false;
            for (seq, payload) in audio_batch {
                write_audio_packet(&mut writer, seq, &payload)?;
                last_audio_seq = seq;
                hub.audio_packets_sent.fetch_add(1, Ordering::Relaxed);
                hub.audio_bytes_sent
                    .fetch_add(payload.len() as u64, Ordering::Relaxed);
                hub.bytes_sent.fetch_add(
                    payload.len() as u64 + AUDIO_HEADER_LEN as u64,
                    Ordering::Relaxed,
                );
                wrote = true;
            }
            if let Some(frame) = next_frame {
                if frame.seq > last_video_seq {
                    last_video_seq = frame.seq;
                    if frame_is_valid(&frame) {
                        let header = FrameHeader {
                            width: frame.width,
                            height: frame.height,
                            seq: frame.seq,
                            payload_len: frame.jpeg.len() as u32,
                        };
                        write_frame(&mut writer, header, &frame.jpeg)?;
                        hub.frames_sent.fetch_add(1, Ordering::Relaxed);
                        hub.bytes_sent
                            .fetch_add(frame.jpeg.len() as u64, Ordering::Relaxed);
                        frame_in_flight = Some((frame.seq, Instant::now()));
                        wrote = true;
                    }
                }
            }
            if !wrote {
                let guard = hub.shared.lock().unwrap_or_else(|e| e.into_inner());
                let _ = hub
                    .changed
                    .wait_timeout(guard, Duration::from_millis(10))
                    .unwrap_or_else(|e| e.into_inner());
            }
        }
    })();
    done.store(true, Ordering::SeqCst);
    hub.changed.notify_all();
    let _ = reader_thread.join();
    if let Some(mut input) = control_input {
        input.tx.take();
        if let Some(join) = input.join.take() {
            let _ = join.join();
        }
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::protocol::{
        read_audio_payload, read_frame_header, read_frame_payload, read_packet_header,
        read_server_hello, read_server_hello_v4, read_server_hello_v5, write_ack, write_ack_v5,
        write_client_hello, write_client_hello_code_v4, write_client_hello_code_v5,
        write_client_hello_token_v4, write_client_hello_version, write_control_event, PacketHeader,
        AUDIO_PACKET_BYTES, PROTOCOL_VERSION_ACK, PROTOCOL_VERSION_AUDIO,
    };

    fn test_config(code: u32) -> HostConfig {
        HostConfig {
            port: 0,
            code,
            device_name: "PC de test".into(),
            capture: CaptureConfig {
                monitor_id: None,
                window_id: None,
                fps: 5,
                quality: 50,
                max_width: 640,
                show_cursor: false,
            },
            share_audio: false,
            host_id: "host-test".into(),
            trusted_devices: Arc::new(Mutex::new(Vec::new())),
            persist_trust: false,
            remote_control: false,
            input_sink: None,
        }
    }

    fn connect_and_hello(
        host: &HostHandle,
        code: u32,
    ) -> (std::io::BufReader<TcpStream>, u8, String) {
        let stream = TcpStream::connect(("127.0.0.1", host.port())).unwrap();
        stream
            .set_read_timeout(Some(Duration::from_secs(3)))
            .unwrap();
        let mut writer = stream.try_clone().unwrap();
        write_client_hello(&mut writer, code).unwrap();
        let mut reader = BufReader::new(stream);
        let (status, name) = read_server_hello(&mut reader).unwrap();
        (reader, status, name)
    }

    fn wait_for_viewers(host: &HostHandle, expected: u32) {
        let deadline = std::time::Instant::now() + Duration::from_secs(3);
        while std::time::Instant::now() < deadline {
            if host.viewers() == expected {
                return;
            }
            thread::sleep(Duration::from_millis(20));
        }
        panic!(
            "nombre de spectateurs attendu : {expected}, obtenu : {}",
            host.viewers()
        );
    }

    #[test]
    fn host_rejects_bad_code() {
        let mut host = start_host_inner(test_config(123_456), false).unwrap();
        let (_reader, status, name) = connect_and_hello(&host, 111_111);
        assert_eq!(status, STATUS_BAD_CODE);
        assert_eq!(name, "PC de test");
        assert_eq!(host.viewers(), 0);
        host.stop();
    }

    #[test]
    fn host_streams_published_frames_to_authorized_viewer() {
        let mut host = start_host_inner(test_config(654_321), false).unwrap();
        let (mut reader, status, _name) = connect_and_hello(&host, 654_321);
        assert_eq!(status, STATUS_OK);
        wait_for_viewers(&host, 1);

        let payload = vec![0xFF, 0xD8, 1, 2, 3, 4, 0xFF, 0xD9];
        host.hub.publish(Arc::new(StreamFrame {
            width: 640,
            height: 360,
            seq: 1,
            jpeg: Arc::new(payload.clone()),
        }));

        let header = read_frame_header(&mut reader).unwrap();
        assert_eq!((header.width, header.height, header.seq), (640, 360, 1));
        let received = read_frame_payload(&mut reader, header.payload_len as usize).unwrap();
        assert_eq!(received, payload);

        // Une trame déjà envoyée n'est pas renvoyée ; la suivante arrive.
        host.hub.publish(Arc::new(StreamFrame {
            width: 800,
            height: 450,
            seq: 2,
            jpeg: Arc::new(vec![9, 8, 7]),
        }));
        let header = read_frame_header(&mut reader).unwrap();
        assert_eq!((header.width, header.height, header.seq), (800, 450, 2));
        let received = read_frame_payload(&mut reader, header.payload_len as usize).unwrap();
        assert_eq!(received, vec![9, 8, 7]);
        // Les compteurs sont mis à jour juste après l'écriture sur la socket :
        // on attend qu'ils soient visibles.
        let expected_bytes = payload.len() as u64 + 3;
        let deadline = std::time::Instant::now() + Duration::from_secs(3);
        while std::time::Instant::now() < deadline
            && (host.frames_sent() != 2 || host.bytes_sent() != expected_bytes)
        {
            thread::sleep(Duration::from_millis(10));
        }
        assert_eq!(host.frames_sent(), 2);
        assert_eq!(host.bytes_sent(), expected_bytes);
        host.stop();
    }

    #[test]
    fn host_v2_waits_for_ack_and_skips_to_latest_frame() {
        let mut host = start_host_inner(test_config(246_810), false).unwrap();
        let stream = TcpStream::connect(("127.0.0.1", host.port())).unwrap();
        stream
            .set_read_timeout(Some(Duration::from_secs(3)))
            .unwrap();
        let mut writer = stream.try_clone().unwrap();
        write_client_hello_version(&mut writer, PROTOCOL_VERSION_ACK, 246_810).unwrap();
        let mut reader = BufReader::new(stream);
        let (status, _name) = read_server_hello(&mut reader).unwrap();
        assert_eq!(status, STATUS_OK);
        wait_for_viewers(&host, 1);

        let payload = |seq: u64| vec![0xFF, 0xD8, seq as u8, 0xFF, 0xD9];
        host.hub.publish(Arc::new(StreamFrame {
            width: 320,
            height: 180,
            seq: 1,
            jpeg: Arc::new(payload(1)),
        }));
        let header = read_frame_header(&mut reader).unwrap();
        assert_eq!(header.seq, 1);
        let received = read_frame_payload(&mut reader, header.payload_len as usize).unwrap();
        assert_eq!(received, payload(1));

        // Sans accusé de réception, la trame suivante n'est pas envoyée ;
        // plusieurs images publiées entre-temps sont sautées.
        host.hub.publish(Arc::new(StreamFrame {
            width: 320,
            height: 180,
            seq: 2,
            jpeg: Arc::new(payload(2)),
        }));
        host.hub.publish(Arc::new(StreamFrame {
            width: 320,
            height: 180,
            seq: 3,
            jpeg: Arc::new(payload(3)),
        }));
        thread::sleep(Duration::from_millis(120));
        assert_eq!(host.frames_sent(), 1);

        write_ack(&mut writer, 1).unwrap();
        let header = read_frame_header(&mut reader).unwrap();
        assert_eq!(header.seq, 3);
        let received = read_frame_payload(&mut reader, header.payload_len as usize).unwrap();
        assert_eq!(received, payload(3));
        let deadline = std::time::Instant::now() + Duration::from_secs(3);
        while std::time::Instant::now() < deadline && host.frames_sent() != 2 {
            thread::sleep(Duration::from_millis(10));
        }
        assert_eq!(host.frames_sent(), 2);
        host.stop();
    }

    #[test]
    fn host_v3_interleaves_audio_packets_while_waiting_for_ack() {
        let mut host = start_host_inner(test_config(333_333), false).unwrap();
        let stream = TcpStream::connect(("127.0.0.1", host.port())).unwrap();
        stream
            .set_read_timeout(Some(Duration::from_secs(3)))
            .unwrap();
        let mut writer = stream.try_clone().unwrap();
        write_client_hello_version(&mut writer, PROTOCOL_VERSION_AUDIO, 333_333).unwrap();
        let mut reader = BufReader::new(stream);
        let (status, _name) = read_server_hello(&mut reader).unwrap();
        assert_eq!(status, STATUS_OK);
        wait_for_viewers(&host, 1);

        let jpeg1 = vec![0xFF, 0xD8, 1, 0xFF, 0xD9];
        host.hub.publish(Arc::new(StreamFrame {
            width: 320,
            height: 180,
            seq: 1,
            jpeg: Arc::new(jpeg1.clone()),
        }));
        let PacketHeader::Video(video) = read_packet_header(&mut reader).unwrap() else {
            panic!("trame vidéo attendue");
        };
        assert_eq!(video.seq, 1);
        assert_eq!(
            read_frame_payload(&mut reader, video.payload_len as usize).unwrap(),
            jpeg1
        );

        // Sans accusé de réception vidéo, l'audio continue d'être envoyé.
        let pcm = vec![0x5Au8; AUDIO_PACKET_BYTES];
        host.hub.publish_audio(pcm.clone());
        let PacketHeader::Audio(audio) = read_packet_header(&mut reader).unwrap() else {
            panic!("paquet audio attendu pendant l'attente de l'accusé");
        };
        assert_eq!(audio.payload_len as usize, AUDIO_PACKET_BYTES);
        assert_eq!(
            read_audio_payload(&mut reader, audio.payload_len as usize).unwrap(),
            pcm
        );

        // L'accusé débloque la trame suivante.
        write_ack(&mut writer, 1).unwrap();
        let jpeg2 = vec![0xFF, 0xD8, 2, 0xFF, 0xD9];
        host.hub.publish(Arc::new(StreamFrame {
            width: 640,
            height: 360,
            seq: 2,
            jpeg: Arc::new(jpeg2.clone()),
        }));
        let PacketHeader::Video(video) = read_packet_header(&mut reader).unwrap() else {
            panic!("seconde trame vidéo attendue");
        };
        assert_eq!(video.seq, 2);
        assert_eq!(
            read_frame_payload(&mut reader, video.payload_len as usize).unwrap(),
            jpeg2
        );
        let deadline = std::time::Instant::now() + Duration::from_secs(3);
        while std::time::Instant::now() < deadline && host.audio_packets_sent() < 1 {
            thread::sleep(Duration::from_millis(10));
        }
        assert_eq!(host.audio_packets_sent(), 1);
        assert_eq!(host.audio_bytes_sent(), AUDIO_PACKET_BYTES as u64);
        host.stop();
    }

    #[test]
    fn host_waits_for_slow_client_hello() {
        let mut host = start_host_inner(test_config(654_322), false).unwrap();
        let stream = TcpStream::connect(("127.0.0.1", host.port())).unwrap();
        stream
            .set_read_timeout(Some(Duration::from_secs(3)))
            .unwrap();
        // Laisse le serveur accepter la connexion avant l'envoi du hello :
        // sous Windows, un socket accepté resté non bloquant échouerait aussitôt.
        thread::sleep(Duration::from_millis(150));
        let mut writer = stream.try_clone().unwrap();
        write_client_hello(&mut writer, 654_322).unwrap();
        let mut reader = BufReader::new(stream);
        let (status, name) = read_server_hello(&mut reader).unwrap();
        assert_eq!(status, STATUS_OK);
        assert_eq!(name, "PC de test");
        host.stop();
    }

    #[test]
    fn host_audio_queue_is_bounded_and_cleared_without_viewers() {
        let host = start_host_inner(test_config(555_001), false).unwrap();
        let viewer = ViewerGuard::new(&host.hub);
        for seq in 0..20u8 {
            host.hub.publish_audio(vec![seq; AUDIO_PACKET_BYTES]);
        }
        {
            let shared = host.hub.shared.lock().unwrap();
            assert_eq!(MAX_AUDIO_QUEUE, 5);
            assert_eq!(shared.audio.len(), MAX_AUDIO_QUEUE);
            let first_seq = shared.audio.front().unwrap().0;
            let last_seq = shared.audio.back().unwrap().0;
            assert_eq!(last_seq - first_seq + 1, MAX_AUDIO_QUEUE as u64);
            assert_eq!(shared.audio.front().unwrap().1[0], 15);
            assert_eq!(shared.audio.back().unwrap().1[0], 19);
        }
        drop(viewer);
        assert!(host.hub.shared.lock().unwrap().audio.is_empty());
        host.hub.publish_audio(vec![0xFF; AUDIO_PACKET_BYTES]);
        assert!(host.hub.shared.lock().unwrap().audio.is_empty());
    }

    #[test]
    fn host_v3_new_viewer_skips_audio_backlog() {
        let mut host = start_host_inner(test_config(555_002), false).unwrap();
        // Audio publié avant la connexion : ne doit pas être rejoué en retard.
        for _ in 0..MAX_AUDIO_QUEUE + 3 {
            host.hub.publish_audio(vec![0xAA; AUDIO_PACKET_BYTES]);
        }
        let stream = TcpStream::connect(("127.0.0.1", host.port())).unwrap();
        stream
            .set_read_timeout(Some(Duration::from_secs(3)))
            .unwrap();
        let mut writer = stream.try_clone().unwrap();
        write_client_hello_version(&mut writer, PROTOCOL_VERSION_AUDIO, 555_002).unwrap();
        let mut reader = BufReader::new(stream);
        let (status, _name) = read_server_hello(&mut reader).unwrap();
        assert_eq!(status, STATUS_OK);
        wait_for_viewers(&host, 1);

        let fresh = vec![0xBBu8; AUDIO_PACKET_BYTES];
        host.hub.publish_audio(fresh.clone());
        let PacketHeader::Audio(audio) = read_packet_header(&mut reader).unwrap() else {
            panic!("paquet audio frais attendu");
        };
        assert_eq!(audio.payload_len as usize, AUDIO_PACKET_BYTES);
        assert_eq!(
            read_audio_payload(&mut reader, audio.payload_len as usize).unwrap(),
            fresh
        );
        host.stop();
    }

    #[test]
    fn host_v2_viewer_never_receives_audio_packets() {
        let mut host = start_host_inner(test_config(444_444), false).unwrap();
        let stream = TcpStream::connect(("127.0.0.1", host.port())).unwrap();
        stream
            .set_read_timeout(Some(Duration::from_secs(3)))
            .unwrap();
        let mut writer = stream.try_clone().unwrap();
        write_client_hello_version(&mut writer, PROTOCOL_VERSION_ACK, 444_444).unwrap();
        let mut reader = BufReader::new(stream);
        let (status, _name) = read_server_hello(&mut reader).unwrap();
        assert_eq!(status, STATUS_OK);
        wait_for_viewers(&host, 1);

        host.hub.publish_audio(vec![0x77u8; AUDIO_PACKET_BYTES]);
        thread::sleep(Duration::from_millis(80));
        let jpeg = vec![0xFF, 0xD8, 9, 0xFF, 0xD9];
        host.hub.publish(Arc::new(StreamFrame {
            width: 160,
            height: 90,
            seq: 1,
            jpeg: Arc::new(jpeg.clone()),
        }));
        // Si un paquet audio était envoyé, read_frame_header échouerait sur le
        // type de paquet (2 au lieu de 1).
        let header = read_frame_header(&mut reader).unwrap();
        assert_eq!(header.seq, 1);
        assert_eq!(
            read_frame_payload(&mut reader, header.payload_len as usize).unwrap(),
            jpeg
        );
        host.stop();
    }

    #[test]
    fn end_to_end_host_and_viewer_exchange_frames() {
        use crate::viewer::{connect_viewer, decode_jpeg, ViewerEvent};

        let mut host = start_host_inner(test_config(987_654), false).unwrap();
        let address: SocketAddr = format!("127.0.0.1:{}", host.port()).parse().unwrap();
        let viewer = connect_viewer(address, 987_654, || {});

        let first = viewer
            .events
            .recv_timeout(Duration::from_secs(5))
            .expect("événement de connexion attendu");
        match first {
            ViewerEvent::Connected {
                server_name,
                pairing,
            } => {
                assert_eq!(server_name, "PC de test");
                let pairing = pairing.expect("appairage v4 attendu");
                assert_eq!(pairing.host_id, "host-test");
                assert!(!pairing.token.is_empty());
            }
            other => panic!("événement inattendu : {other:?}"),
        }
        wait_for_viewers(&host, 1);

        let raw = vec![120u8; 32 * 24 * 4];
        let (jpeg, width, height) = capture::encode_rgba_jpeg(&raw, 32, 24, 0, 75).unwrap();
        let (expected_rgb, _, _) = decode_jpeg(&jpeg).unwrap();
        host.hub.publish(Arc::new(StreamFrame {
            width,
            height,
            seq: 1,
            jpeg: Arc::new(jpeg.clone()),
        }));

        let deadline = std::time::Instant::now() + Duration::from_secs(5);
        let mut received = None;
        while std::time::Instant::now() < deadline && received.is_none() {
            received = viewer.take_frame();
            if received.is_none() {
                thread::sleep(Duration::from_millis(10));
            }
        }
        let frame = received.expect("trame attendue");
        assert_eq!((frame.width, frame.height), (width, height));
        assert_eq!(frame.jpeg_len, jpeg.len());
        assert_eq!(frame.rgb, expected_rgb);

        // La fermeture du partage est signalée au spectateur.
        host.stop();
        let deadline = std::time::Instant::now() + Duration::from_secs(3);
        let mut notified = false;
        while std::time::Instant::now() < deadline && !notified {
            match viewer.events.recv_timeout(Duration::from_millis(200)) {
                Ok(ViewerEvent::Error(message)) => {
                    assert!(message.contains("mis fin au partage"));
                    notified = true;
                }
                Ok(_) => {}
                Err(_) => {}
            }
        }
        assert!(
            notified,
            "le spectateur aurait dû être prévenu de la fin du partage"
        );
    }

    #[test]
    fn host_v4_pairs_with_code_then_accepts_remembered_token() {
        let config = test_config(123_456);
        let trusted = config.trusted_devices.clone();
        let mut host = start_host_inner(config, false).unwrap();
        let port = host.port();

        // Première connexion : code correct -> jeton remis et mémorisé.
        let stream = TcpStream::connect(("127.0.0.1", port)).unwrap();
        stream
            .set_read_timeout(Some(Duration::from_secs(3)))
            .unwrap();
        let mut writer = stream.try_clone().unwrap();
        write_client_hello_code_v4(&mut writer, 123_456, "Portable Salon").unwrap();
        let mut reader = BufReader::new(stream);
        let hello = read_server_hello_v4(&mut reader).unwrap();
        assert_eq!(hello.status, STATUS_OK);
        assert_eq!(hello.server_name, "PC de test");
        assert_eq!(hello.host_id, "host-test");
        assert!(!hello.token.is_empty());
        let token = hello.token.clone();
        {
            let devices = trusted.lock().unwrap();
            assert_eq!(devices.len(), 1);
            assert_eq!(devices[0].token, token);
            assert_eq!(devices[0].name, "Portable Salon");
        }
        drop(reader);
        host.stop();

        // Redémarrage de l'hôte avec la même liste : le jeton suffit, sans code.
        let mut config = test_config(999_999);
        let shared_trust = Arc::new(Mutex::new(trusted.lock().unwrap().clone()));
        config.trusted_devices = shared_trust.clone();
        let mut host = start_host_inner(config, false).unwrap();
        let stream = TcpStream::connect(("127.0.0.1", host.port())).unwrap();
        stream
            .set_read_timeout(Some(Duration::from_secs(3)))
            .unwrap();
        let mut writer = stream.try_clone().unwrap();
        write_client_hello_token_v4(&mut writer, &token, "Portable Salon").unwrap();
        let mut reader = BufReader::new(stream);
        let hello = read_server_hello_v4(&mut reader).unwrap();
        assert_eq!(hello.status, STATUS_OK);
        assert_eq!(hello.host_id, "host-test");
        assert_eq!(hello.token, token);
        wait_for_viewers(&host, 1);

        // Révocation côté hôte : le même jeton est refusé.
        shared_trust.lock().unwrap().clear();
        drop(writer);
        drop(reader);
        wait_for_viewers(&host, 0);
        let stream = TcpStream::connect(("127.0.0.1", host.port())).unwrap();
        stream
            .set_read_timeout(Some(Duration::from_secs(3)))
            .unwrap();
        let mut writer = stream.try_clone().unwrap();
        write_client_hello_token_v4(&mut writer, &token, "Portable Salon").unwrap();
        let mut reader = BufReader::new(stream);
        let hello = read_server_hello_v4(&mut reader).unwrap();
        assert_eq!(hello.status, STATUS_BAD_TOKEN);
        assert!(hello.token.is_empty());
        host.stop();
    }

    #[test]
    fn host_rejects_bad_code_in_v4() {
        let mut host = start_host_inner(test_config(123_456), false).unwrap();
        let stream = TcpStream::connect(("127.0.0.1", host.port())).unwrap();
        stream
            .set_read_timeout(Some(Duration::from_secs(3)))
            .unwrap();
        let mut writer = stream.try_clone().unwrap();
        write_client_hello_code_v4(&mut writer, 111_111, "Intrus").unwrap();
        let mut reader = BufReader::new(stream);
        let hello = read_server_hello_v4(&mut reader).unwrap();
        assert_eq!(hello.status, STATUS_BAD_CODE);
        assert_eq!(hello.host_id, "host-test");
        assert!(hello.token.is_empty());
        assert_eq!(host.viewers(), 0);
        host.stop();
    }

    #[test]
    fn host_frees_port_after_stop() {
        let host = start_host_inner(test_config(111_111), false).unwrap();
        let port = host.port();
        drop(host);
        let listener = TcpListener::bind(("0.0.0.0", port)).unwrap();
        assert_eq!(listener.local_addr().unwrap().port(), port);
    }

    #[test]
    fn bind_listener_falls_back_to_next_port() {
        let first = TcpListener::bind(("0.0.0.0", 0)).unwrap();
        let busy_port = first.local_addr().unwrap().port();
        if busy_port < 65535 - PORT_RANGE {
            let (_listener, port) = bind_listener(busy_port).unwrap();
            assert_ne!(port, busy_port);
            assert!(port > busy_port && port <= busy_port + PORT_RANGE);
        }
    }
    struct RecordingSink {
        events: Mutex<Vec<crate::control::InjectedEvent>>,
        delay: Duration,
    }

    impl RecordingSink {
        fn new(delay: Duration) -> Arc<Self> {
            Arc::new(Self {
                events: Mutex::new(Vec::new()),
                delay,
            })
        }

        fn snapshot(&self) -> Vec<crate::control::InjectedEvent> {
            self.events.lock().unwrap().clone()
        }

        fn push(&self, event: crate::control::InjectedEvent) {
            if !self.delay.is_zero() {
                thread::sleep(self.delay);
            }
            self.events.lock().unwrap().push(event);
        }
    }

    impl InputSink for RecordingSink {
        fn pointer_move(&self, x: i32, y: i32) {
            self.push(crate::control::InjectedEvent::PointerMove { x, y });
        }

        fn mouse_button(&self, button: crate::control::MouseButton, pressed: bool) {
            self.push(crate::control::InjectedEvent::MouseButton { button, pressed });
        }

        fn wheel(&self, dx: i16, dy: i16) {
            self.push(crate::control::InjectedEvent::Wheel { dx, dy });
        }

        fn key(&self, key: crate::control::ControlKey, pressed: bool) {
            self.push(crate::control::InjectedEvent::Key { key, pressed });
        }
    }

    fn connect_v5(
        host: &HostHandle,
        code: u32,
    ) -> (
        BufReader<TcpStream>,
        TcpStream,
        crate::protocol::ServerHelloV5,
        ControlState,
    ) {
        let stream = TcpStream::connect(("127.0.0.1", host.port())).unwrap();
        stream
            .set_read_timeout(Some(Duration::from_secs(4)))
            .unwrap();
        let mut writer = stream.try_clone().unwrap();
        write_client_hello_code_v5(&mut writer, code, "Portable test").unwrap();
        let mut reader = BufReader::new(stream);
        let hello = read_server_hello_v5(&mut reader).unwrap();
        let state = match read_packet_header(&mut reader).unwrap() {
            PacketHeader::ControlState(state) => state,
            other => panic!("état de contrôle attendu, reçu : {other:?}"),
        };
        (reader, writer, hello, state)
    }

    fn wait_for_control_injected(host: &HostHandle, expected: u64) {
        let deadline = std::time::Instant::now() + Duration::from_secs(5);
        while std::time::Instant::now() < deadline {
            if host.control_events_injected() >= expected {
                return;
            }
            thread::sleep(Duration::from_millis(5));
        }
        panic!(
            "événements injectés attendus : {expected}, obtenu : {}",
            host.control_events_injected()
        );
    }

    fn control_test_config(code: u32, allow: bool, sink: Arc<dyn InputSink>) -> HostConfig {
        let mut config = test_config(code);
        config.remote_control = allow;
        config.input_sink = Some(sink);
        config
    }

    #[test]
    fn host_v5_control_disabled_rejects_and_injects_nothing() {
        let sink = RecordingSink::new(Duration::ZERO);
        let config = control_test_config(310_001, false, sink.clone());
        let mut host = start_host_inner(config, false).unwrap();
        assert!(!host.remote_control_allowed());

        let (mut reader, mut writer, hello, state) = connect_v5(&host, 310_001);
        assert_eq!(hello.status, STATUS_OK);
        assert_eq!(hello.host_id, "host-test");
        assert!(!hello.control_allowed);
        assert!(!state.allowed);
        assert!(!state.active);
        wait_for_viewers(&host, 1);

        // Un événement de contrôle reçu alors que l'hôte l'a désactivé est
        // refusé : rien n'est injecté et la connexion est fermée.
        write_control_event(&mut writer, ControlEvent::PointerMove { x: 1000, y: 2000 }).unwrap();
        let deadline = std::time::Instant::now() + Duration::from_secs(3);
        while std::time::Instant::now() < deadline && host.control_events_rejected() == 0 {
            thread::sleep(Duration::from_millis(10));
        }
        assert_eq!(host.control_events_rejected(), 1);
        assert_eq!(host.control_events_injected(), 0);
        assert!(sink.snapshot().is_empty());
        assert!(!host.remote_control_active());
        wait_for_viewers(&host, 0);
        // La lecture suivante échoue ou renvoie EOF : la connexion est close.
        let mut byte = [0u8; 1];
        let _ = std::io::Read::read(&mut reader, &mut byte);
        host.stop();
    }

    #[test]
    fn host_v5_control_enabled_injects_events_with_capture_bounds() {
        use crate::control::{ControlKey, InjectedEvent, MouseButton};

        let sink = RecordingSink::new(Duration::ZERO);
        let config = control_test_config(310_002, true, sink.clone());
        let mut host = start_host_inner(config, false).unwrap();
        assert!(host.remote_control_allowed());
        host.set_capture_bounds_for_test(capture::CaptureBounds {
            x: 100,
            y: 50,
            width: 1000,
            height: 500,
        });

        let (mut reader, mut writer, hello, state) = connect_v5(&host, 310_002);
        assert_eq!(hello.status, STATUS_OK);
        assert!(hello.control_allowed);
        assert!(state.allowed);
        assert!(!state.active);
        wait_for_viewers(&host, 1);

        let events = [
            ControlEvent::PointerMove { x: 0, y: 65_535 },
            ControlEvent::PointerMove {
                x: 32_768,
                y: 32_768,
            },
            ControlEvent::MouseButton {
                button: MouseButton::Left,
                pressed: true,
            },
            ControlEvent::Wheel { dx: 0, dy: 120 },
            ControlEvent::Key {
                key: ControlKey::A,
                pressed: true,
            },
            ControlEvent::Key {
                key: ControlKey::A,
                pressed: false,
            },
            ControlEvent::MouseButton {
                button: MouseButton::Left,
                pressed: false,
            },
        ];
        for event in events {
            write_control_event(&mut writer, event).unwrap();
        }
        wait_for_control_injected(&host, 7);
        assert!(host.remote_control_active());
        assert_eq!(
            sink.snapshot(),
            vec![
                InjectedEvent::PointerMove { x: 100, y: 549 },
                InjectedEvent::PointerMove { x: 600, y: 300 },
                InjectedEvent::MouseButton {
                    button: MouseButton::Left,
                    pressed: true,
                },
                InjectedEvent::Wheel { dx: 0, dy: 120 },
                InjectedEvent::Key {
                    key: ControlKey::A,
                    pressed: true,
                },
                InjectedEvent::Key {
                    key: ControlKey::A,
                    pressed: false,
                },
                InjectedEvent::MouseButton {
                    button: MouseButton::Left,
                    pressed: false,
                },
            ]
        );

        // L'hôte signale au spectateur que le contrôle est actif.
        match read_packet_header(&mut reader).unwrap() {
            PacketHeader::ControlState(active) => {
                assert!(active.allowed);
                assert!(active.active);
            }
            other => panic!("état actif attendu, reçu : {other:?}"),
        }

        // Une touche encore enfoncée à la déconnexion est relâchée par l'hôte.
        write_control_event(
            &mut writer,
            ControlEvent::Key {
                key: ControlKey::B,
                pressed: true,
            },
        )
        .unwrap();
        wait_for_control_injected(&host, 8);
        drop(reader);
        drop(writer);
        wait_for_viewers(&host, 0);
        wait_for_control_injected(&host, 9);
        let all = sink.snapshot();
        assert_eq!(
            all.last(),
            Some(&InjectedEvent::Key {
                key: ControlKey::B,
                pressed: false,
            })
        );
        host.stop();
    }

    #[test]
    fn host_v5_control_state_reports_activity_then_idle() {
        let sink = RecordingSink::new(Duration::ZERO);
        let config = control_test_config(310_003, true, sink);
        let mut host = start_host_inner(config, false).unwrap();
        let (mut reader, mut writer, _hello, state) = connect_v5(&host, 310_003);
        assert!(state.allowed);
        assert!(!state.active);
        wait_for_viewers(&host, 1);

        write_control_event(&mut writer, ControlEvent::Wheel { dx: 0, dy: 120 }).unwrap();
        match read_packet_header(&mut reader).unwrap() {
            PacketHeader::ControlState(active) => {
                assert!(active.allowed);
                assert!(active.active);
            }
            other => panic!("état actif attendu, reçu : {other:?}"),
        }
        let active_at = std::time::Instant::now();

        // Sans nouvel événement, l'hôte repasse l'état à inactif après la
        // fenêtre d'activité (1,5 s).
        match read_packet_header(&mut reader).unwrap() {
            PacketHeader::ControlState(idle) => {
                assert!(idle.allowed);
                assert!(!idle.active);
            }
            other => panic!("état inactif attendu, reçu : {other:?}"),
        }
        let inactive_after = active_at.elapsed();
        assert!(
            inactive_after >= Duration::from_millis(1000),
            "état inactif trop précoce : {inactive_after:?}"
        );
        assert!(
            inactive_after < Duration::from_secs(4),
            "état inactif trop tardif : {inactive_after:?}"
        );
        host.stop();
    }

    #[test]
    fn host_v5_control_does_not_block_video_or_ack_under_burst() {
        let sink = RecordingSink::new(Duration::from_millis(25));
        let config = control_test_config(310_004, true, sink.clone());
        let mut host = start_host_inner(config, false).unwrap();
        host.set_capture_bounds_for_test(capture::CaptureBounds {
            x: 0,
            y: 0,
            width: 1920,
            height: 1080,
        });
        let (mut reader, mut writer, _hello, _state) = connect_v5(&host, 310_004);
        wait_for_viewers(&host, 1);

        let jpeg = vec![0xFF, 0xD8, 10, 20, 30, 0xFF, 0xD9];
        let publish_and_read = |host: &HostHandle, reader: &mut BufReader<TcpStream>, seq: u64| {
            host.hub.publish(Arc::new(StreamFrame {
                width: 32,
                height: 24,
                seq,
                jpeg: Arc::new(jpeg.clone()),
            }));
            loop {
                match read_packet_header(reader).unwrap() {
                    PacketHeader::Video(header) => {
                        assert_eq!(header.seq, seq);
                        let payload =
                            read_frame_payload(reader, header.payload_len as usize).unwrap();
                        assert_eq!(payload, jpeg);
                        return;
                    }
                    // Les changements d'état du contrôle peuvent s'intercaler.
                    PacketHeader::ControlState(_) => continue,
                    PacketHeader::Audio(header) => panic!("paquet audio inattendu : {header:?}"),
                }
            }
        };

        let mut current_seq = 1u64;
        publish_and_read(&host, &mut reader, current_seq);
        let mut total_events = 0u64;
        for _ in 0..3 {
            // Accusé v5 suivi d'une rafale de 30 entrées de contrôle :
            // l'injection lente (25 ms par événement) ne doit pas retarder
            // la trame suivante ni le traitement de l'accusé.
            write_ack_v5(&mut writer, current_seq).unwrap();
            for i in 0..30u16 {
                write_control_event(
                    &mut writer,
                    ControlEvent::PointerMove {
                        x: i * 100,
                        y: i * 100,
                    },
                )
                .unwrap();
                total_events += 1;
            }
            let next_seq = current_seq + 1;
            let started = std::time::Instant::now();
            publish_and_read(&host, &mut reader, next_seq);
            let latency = started.elapsed();
            assert!(
                latency < Duration::from_millis(500),
                "latence vidéo excessive sous rafale de contrôle : {latency:?}"
            );
            current_seq = next_seq;
        }
        write_ack_v5(&mut writer, current_seq).unwrap();
        wait_for_control_injected(&host, total_events);
        assert_eq!(sink.snapshot().len() as u64, total_events);
        // Un nouvel événement après la longue injection marque le contrôle
        // comme actif (la fenêtre d'activité se base sur la réception).
        write_control_event(&mut writer, ControlEvent::Wheel { dx: 0, dy: 120 }).unwrap();
        wait_for_control_injected(&host, total_events + 1);
        assert!(host.remote_control_active());
        assert_eq!(sink.snapshot().len() as u64, total_events + 1);
        host.stop();
    }
}
