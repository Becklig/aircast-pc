//! Client spectateur : se connecte au partageur, s'authentifie et reçoit les
//! trames JPEG.

use crate::protocol::{
    read_frame_header, read_frame_payload, read_server_hello, write_client_hello, DEFAULT_PORT,
    STATUS_BAD_CODE, STATUS_OK,
};
use std::io::{BufReader, BufWriter, ErrorKind};
use std::net::{Shutdown, SocketAddr, TcpStream, ToSocketAddrs};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver};
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};
use std::time::Duration;

const CONNECT_TIMEOUT: Duration = Duration::from_secs(5);
const HANDSHAKE_TIMEOUT: Duration = Duration::from_secs(5);

#[derive(Debug, Clone)]
pub struct ReceivedFrame {
    pub width: u32,
    pub height: u32,
    pub jpeg: Vec<u8>,
}

#[derive(Debug)]
pub enum ViewerEvent {
    Connected { server_name: String },
    Frame(ReceivedFrame),
    Error(String),
}

pub struct ViewerHandle {
    stop: Arc<AtomicBool>,
    stream: Arc<Mutex<Option<TcpStream>>>,
    pub events: Receiver<ViewerEvent>,
    thread: Option<JoinHandle<()>>,
}

impl ViewerHandle {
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
        "Connexion impossible (le PC est-il allumé, sur le même réseau, avec le partage lancé ?) : {last_error}"
    ))
}

/// Lance la connexion et la réception des trames dans un thread dédié.
///
/// `wake` est appelé à chaque événement pour réveiller l'interface.
pub fn connect_viewer<W>(address: SocketAddr, code: u32, wake: W) -> ViewerHandle
where
    W: Fn() + Send + 'static,
{
    let stop = Arc::new(AtomicBool::new(false));
    let stream_slot: Arc<Mutex<Option<TcpStream>>> = Arc::new(Mutex::new(None));
    let (sender, receiver) = mpsc::channel();

    let stop_thread = stop.clone();
    let stream_thread = stream_slot.clone();
    let thread = thread::Builder::new()
        .name("aircast-viewer".to_string())
        .spawn(move || {
            let emit = |event: ViewerEvent| {
                wake();
                let _ = sender.send(event);
            };
            let result = run_viewer(address, code, &stop_thread, &stream_thread, &emit);
            if let Err(message) = result {
                if !stop_thread.load(Ordering::Relaxed) {
                    emit(ViewerEvent::Error(message));
                }
            }
        })
        .expect("impossible de démarrer le thread spectateur");

    ViewerHandle {
        stop,
        stream: stream_slot,
        events: receiver,
        thread: Some(thread),
    }
}

fn run_viewer<F>(
    address: SocketAddr,
    code: u32,
    stop: &AtomicBool,
    stream_slot: &Mutex<Option<TcpStream>>,
    emit: &F,
) -> Result<(), String>
where
    F: Fn(ViewerEvent),
{
    let stream = connect_first(&[address])?;
    if stop.load(Ordering::Relaxed) {
        return Ok(());
    }
    let _ = stream.set_nodelay(true);
    let _ = stream.set_read_timeout(Some(HANDSHAKE_TIMEOUT));
    let _ = stream.set_write_timeout(Some(HANDSHAKE_TIMEOUT));
    *stream_slot.lock().unwrap_or_else(|e| e.into_inner()) =
        Some(stream.try_clone().map_err(|e| e.to_string())?);

    let reader_stream = stream.try_clone().map_err(|e| e.to_string())?;
    let mut reader = BufReader::new(reader_stream);
    let mut writer = BufWriter::new(stream.try_clone().map_err(|e| e.to_string())?);

    write_client_hello(&mut writer, code)
        .map_err(|e| format!("Impossible d'envoyer la demande de connexion : {e}"))?;
    let (status, server_name) = read_server_hello(&mut reader)
        .map_err(|e| format!("Réponse du partageur invalide : {e}"))?;
    match status {
        STATUS_OK => {}
        STATUS_BAD_CODE => return Err("Code de sécurité incorrect.".to_string()),
        _ => return Err("Le partageur a refusé la connexion.".to_string()),
    }

    let _ = stream.set_read_timeout(None);
    emit(ViewerEvent::Connected { server_name });

    loop {
        if stop.load(Ordering::Relaxed) {
            return Ok(());
        }
        let header = match read_frame_header(&mut reader) {
            Ok(header) => header,
            Err(error) if is_disconnect(&error) => {
                if !stop.load(Ordering::Relaxed) {
                    return Err("Le partageur a mis fin au partage.".to_string());
                }
                return Ok(());
            }
            Err(error) => return Err(format!("Flux vidéo interrompu : {error}")),
        };
        let payload = read_frame_payload(&mut reader, header.payload_len as usize)
            .map_err(|e| format!("Flux vidéo interrompu : {e}"))?;
        if stop.load(Ordering::Relaxed) {
            return Ok(());
        }
        emit(ViewerEvent::Frame(ReceivedFrame {
            width: header.width,
            height: header.height,
            jpeg: payload,
        }));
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

/// Décode une trame JPEG reçue en image RGBA.
pub fn decode_jpeg(jpeg: &[u8]) -> Result<Vec<u8>, String> {
    let image = image::load_from_memory_with_format(jpeg, image::ImageFormat::Jpeg)
        .map_err(|e| format!("Image reçue illisible : {e}"))?;
    Ok(image.to_rgba8().into_raw())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::protocol::*;
    use std::io::Write;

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
        let (jpeg, _, _) = crate::capture::encode_rgba_jpeg(raw, 8, 8, 0, 80).unwrap();
        let decoded = decode_jpeg(&jpeg).unwrap();
        assert_eq!(decoded.len(), 8 * 8 * 4);
        assert!(decode_jpeg(b"pas un jpeg").is_err());
    }

    #[test]
    fn viewer_receives_frame_from_fake_server() {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let server = thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            let mut reader = BufReader::new(stream.try_clone().unwrap());
            let (_v, code) = read_client_hello(&mut reader).unwrap();
            assert_eq!(code, 424_242);
            let mut writer = BufWriter::new(stream.try_clone().unwrap());
            write_server_hello(&mut writer, STATUS_OK, "Serveur test").unwrap();
            let payload = vec![1u8, 2, 3, 4, 5];
            write_frame(
                &mut writer,
                FrameHeader {
                    width: 320,
                    height: 240,
                    seq: 7,
                    payload_len: payload.len() as u32,
                },
                &payload,
            )
            .unwrap();
            writer.flush().unwrap();
            // Garde la connexion ouverte un court instant.
            thread::sleep(Duration::from_millis(100));
            let _ = stream.write_all(&[]);
        });

        let mut viewer = connect_viewer(addr, 424_242, || {});
        let mut got_frame = false;
        let mut connected = false;
        let deadline = std::time::Instant::now() + Duration::from_secs(5);
        while std::time::Instant::now() < deadline && !got_frame {
            match viewer.events.recv_timeout(Duration::from_millis(200)) {
                Ok(ViewerEvent::Connected { server_name }) => {
                    assert_eq!(server_name, "Serveur test");
                    connected = true;
                }
                Ok(ViewerEvent::Frame(frame)) => {
                    assert_eq!((frame.width, frame.height), (320, 240));
                    assert_eq!(frame.jpeg, vec![1, 2, 3, 4, 5]);
                    got_frame = true;
                }
                Ok(ViewerEvent::Error(message)) => panic!("erreur inattendue : {message}"),
                Err(_) => {}
            }
        }
        assert!(connected, "le spectateur aurait dû être connecté");
        assert!(got_frame, "le spectateur aurait dû recevoir une trame");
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
