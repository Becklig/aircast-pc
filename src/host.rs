//! Serveur de partage : écoute TCP, authentifie les spectateurs et leur
//! envoie la dernière image encodée.

use crate::capture::{self, CaptureConfig, CaptureStatus};
use crate::discovery;
use crate::protocol::{
    self, codes_equal, write_frame, write_server_hello, FrameHeader, PORT_RANGE,
    PROTOCOL_VERSION_ACK, STATUS_BAD_CODE, STATUS_OK,
};
use std::io::{BufReader, BufWriter, Read};
use std::net::{SocketAddr, TcpListener, TcpStream};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

#[derive(Debug, Clone)]
pub struct HostConfig {
    pub port: u16,
    pub code: u32,
    pub device_name: String,
    pub capture: CaptureConfig,
}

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
}

struct Hub {
    shared: Mutex<Shared>,
    changed: Condvar,
    bytes_sent: AtomicU64,
    frames_sent: AtomicU64,
}

impl Hub {
    fn publish(&self, frame: Arc<StreamFrame>) {
        let mut guard = self.shared.lock().unwrap_or_else(|e| e.into_inner());
        guard.latest = Some(frame);
        drop(guard);
        self.changed.notify_all();
    }
}

struct ViewerGuard<'a> {
    hub: &'a Hub,
}

impl<'a> ViewerGuard<'a> {
    fn new(hub: &'a Hub) -> Self {
        let mut guard = hub.shared.lock().unwrap_or_else(|e| e.into_inner());
        guard.viewers = guard.viewers.saturating_add(1);
        Self { hub }
    }
}

impl Drop for ViewerGuard<'_> {
    fn drop(&mut self) {
        let mut guard = self.hub.shared.lock().unwrap_or_else(|e| e.into_inner());
        guard.viewers = guard.viewers.saturating_sub(1);
    }
}

pub struct HostHandle {
    port: u16,
    code: u32,
    hub: Arc<Hub>,
    stop: Arc<AtomicBool>,
    capture_status: Arc<Mutex<CaptureStatus>>,
    capture_thread: Option<JoinHandle<()>>,
    listener_thread: Option<JoinHandle<()>>,
    discovery_thread: Option<JoinHandle<()>>,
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

    /// Arrête le partage et libère le port. Bloque au plus quelques centaines
    /// de millisecondes.
    pub fn stop(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
        self.hub.changed.notify_all();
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
        }),
        changed: Condvar::new(),
        bytes_sent: AtomicU64::new(0),
        frames_sent: AtomicU64::new(0),
    });
    let stop = Arc::new(AtomicBool::new(false));
    let capture_status = Arc::new(Mutex::new(CaptureStatus::default()));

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

    // Répond aux recherches automatiques des spectateurs du réseau local.
    let discovery_thread = if with_capture {
        discovery::spawn_responder(
            bound_port,
            config.device_name.clone(),
            stop.clone(),
        )
    } else {
        None
    };

    let hub_for_listener = hub.clone();
    let stop_for_listener = stop.clone();
    let code = config.code;
    let device_name = config.device_name.clone();
    let listener_thread = thread::Builder::new()
        .name("aircast-host".to_string())
        .spawn(move || {
            while !stop_for_listener.load(Ordering::Relaxed) {
                match listener.accept() {
                    Ok((stream, _addr)) => {
                        let hub = hub_for_listener.clone();
                        let stop = stop_for_listener.clone();
                        let name = device_name.clone();
                        let _ = thread::Builder::new()
                            .name("aircast-client".to_string())
                            .spawn(move || handle_client(stream, code, &name, hub, stop));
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
        listener_thread: Some(listener_thread),
        discovery_thread,
    })
}

fn handle_client(
    stream: TcpStream,
    code: u32,
    device_name: &str,
    hub: Arc<Hub>,
    stop: Arc<AtomicBool>,
) {
    let _ = stream.set_nodelay(true);
    let _ = serve_client(stream, code, device_name, &hub, &stop);
}

fn serve_client(
    stream: TcpStream,
    code: u32,
    device_name: &str,
    hub: &Hub,
    stop: &AtomicBool,
) -> std::io::Result<()> {
    // Les délais sont posés explicitement sur chaque descripteur : sous
    // Windows, un clone de socket peut ne pas hériter des délais de l'original.
    stream.set_write_timeout(Some(Duration::from_secs(8)))?;
    let reader_stream = stream.try_clone()?;
    reader_stream.set_read_timeout(Some(Duration::from_secs(5)))?;
    let mut reader = BufReader::new(reader_stream);
    let mut writer = BufWriter::new(stream);

    let (version, client_code) = protocol::read_client_hello(&mut reader)?;
    if !codes_equal(client_code, code) {
        // Petit délai pour ralentir les tentatives de devinette du code.
        thread::sleep(Duration::from_millis(350));
        write_server_hello(&mut writer, STATUS_BAD_CODE, device_name)?;
        return Ok(());
    }
    write_server_hello(&mut writer, STATUS_OK, device_name)?;

    let _viewer = ViewerGuard::new(hub);
    if version >= PROTOCOL_VERSION_ACK {
        // Version 2 : lecture des accusés de réception avec un délai court
        // pour pouvoir s'arrêter proprement.
        reader.get_ref().set_read_timeout(Some(Duration::from_millis(200)))?;
        serve_client_acked(&mut reader, &mut writer, hub, stop)
    } else {
        serve_client_continuous(&mut writer, hub, stop)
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::protocol::{
        read_frame_header, read_frame_payload, read_server_hello, write_ack,
        write_client_hello, write_client_hello_version, PROTOCOL_VERSION_ACK,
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
            ViewerEvent::Connected { server_name } => assert_eq!(server_name, "PC de test"),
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
}
