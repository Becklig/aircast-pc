//! Découverte automatique des hôtes AirCast sur le réseau local.
//!
//! L'hôte écoute les requêtes UDP sur `DISCOVERY_PORT` et répond avec son nom
//! et son port TCP. Le spectateur diffuse une requête à intervalle régulier et
//! collecte les réponses. Le protocole est volontairement simple et sans état :
//! la découverte est facultative, la saisie manuelle de l'adresse reste
//! toujours possible (et reste le seul moyen de joindre un hôte 1.1.0).

use serde_json::Value;
use std::collections::HashMap;
use std::net::{IpAddr, Ipv4Addr, SocketAddr, UdpSocket};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

/// Port UDP dédié à la découverte (le flux vidéo utilise TCP sur 47800).
pub const DISCOVERY_PORT: u16 = 47801;

const QUERY: &[u8] = b"AIRC-DISCOVER-1";
const RESPONSE_PREFIX: &[u8] = b"AIRC-HOST-1\n";
const QUERY_INTERVAL: Duration = Duration::from_millis(1500);
const HOST_TIMEOUT: Duration = Duration::from_secs(5);

/// Hôte découvert sur le réseau local.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DiscoveredHost {
    pub name: String,
    pub ip: Ipv4Addr,
    pub port: u16,
    /// Identifiant stable de l'hôte (absent pour les versions antérieures à 1.4.4).
    pub host_id: Option<String>,
}

impl DiscoveredHost {
    pub fn address(&self) -> String {
        format!("{}:{}", self.ip, self.port)
    }
}

fn truncate_name(name: &str, max_chars: usize) -> String {
    let trimmed = name.trim();
    if trimmed.chars().count() <= max_chars {
        trimmed.to_string()
    } else {
        trimmed.chars().take(max_chars).collect()
    }
}

/// Construit une réponse d'hôte (préfixe magique + JSON).
#[cfg_attr(not(test), allow(dead_code))]
pub fn encode_advertisement(name: &str, port: u16) -> Vec<u8> {
    encode_advertisement_with_id(name, port, None)
}

/// Construit une réponse d'hôte en incluant son identifiant stable s'il existe.
pub fn encode_advertisement_with_id(name: &str, port: u16, host_id: Option<&str>) -> Vec<u8> {
    let mut value = serde_json::json!({
        "name": truncate_name(name, 48),
        "port": port,
    });
    if let Some(host_id) = host_id.map(str::trim).filter(|id| !id.is_empty()) {
        if host_id.len() <= 64 && host_id.bytes().all(|b| b.is_ascii_graphic()) {
            value["id"] = serde_json::Value::String(host_id.to_string());
        }
    }
    let json = value.to_string();
    let mut packet = Vec::with_capacity(RESPONSE_PREFIX.len() + json.len());
    packet.extend_from_slice(RESPONSE_PREFIX);
    packet.extend_from_slice(json.as_bytes());
    packet
}

/// Décode une réponse d'hôte ; l'adresse IP provient de l'expéditeur UDP.
pub fn decode_advertisement(data: &[u8], from: Ipv4Addr) -> Option<DiscoveredHost> {
    let json = data.strip_prefix(RESPONSE_PREFIX)?;
    let value: serde_json::Value = serde_json::from_slice(json).ok()?;
    let name = value.get("name")?.as_str()?;
    let port = value.get("port")?.as_u64()?;
    if port == 0 || port > u16::MAX as u64 {
        return None;
    }
    let name = truncate_name(name, 48);
    let name = if name.is_empty() {
        "PC AirCast".to_string()
    } else {
        name
    };
    let host_id = value
        .get("id")
        .and_then(Value::as_str)
        .filter(|id| id.len() <= 64 && id.bytes().all(|b| b.is_ascii_graphic()))
        .map(str::to_string);
    Some(DiscoveredHost {
        name,
        ip: from,
        port: port as u16,
        host_id,
    })
}

fn is_query(data: &[u8]) -> bool {
    data == QUERY
}

/// Démarre le répondeur UDP de l'hôte. Renvoie `None` si le port de découverte
/// est indisponible : le partage fonctionne alors sans découverte automatique.
pub fn spawn_responder(
    tcp_port: u16,
    device_name: String,
    host_id: String,
    stop: Arc<AtomicBool>,
) -> Option<JoinHandle<()>> {
    let socket = UdpSocket::bind(("0.0.0.0", DISCOVERY_PORT)).ok()?;
    spawn_responder_on(socket, tcp_port, device_name, host_id, stop)
}

fn spawn_responder_on(
    socket: UdpSocket,
    tcp_port: u16,
    device_name: String,
    host_id: String,
    stop: Arc<AtomicBool>,
) -> Option<JoinHandle<()>> {
    let _ = socket.set_read_timeout(Some(Duration::from_millis(200)));
    let advertisement = encode_advertisement_with_id(
        &device_name,
        tcp_port,
        if host_id.trim().is_empty() {
            None
        } else {
            Some(host_id.as_str())
        },
    );
    thread::Builder::new()
        .name("aircast-discovery-responder".to_string())
        .spawn(move || {
            let mut buffer = [0u8; 512];
            while !stop.load(Ordering::Relaxed) {
                match socket.recv_from(&mut buffer) {
                    Ok((len, source)) => {
                        if is_query(&buffer[..len]) {
                            let _ = socket.send_to(&advertisement, source);
                        }
                    }
                    Err(error)
                        if matches!(
                            error.kind(),
                            std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut
                        ) => {}
                    Err(_) => thread::sleep(Duration::from_millis(50)),
                }
            }
        })
        .ok()
}

struct HostEntry {
    host: DiscoveredHost,
    seen: Instant,
}

pub struct DiscoveryHandle {
    stop: Arc<AtomicBool>,
    hosts: Arc<Mutex<HashMap<SocketAddr, HostEntry>>>,
    thread: Option<JoinHandle<()>>,
}

impl DiscoveryHandle {
    /// Renvoie les hôtes encore actifs, triés par nom puis adresse.
    pub fn snapshot(&self) -> Vec<DiscoveredHost> {
        let now = Instant::now();
        let mut guard = self.hosts.lock().unwrap_or_else(|e| e.into_inner());
        guard.retain(|_, entry| now.duration_since(entry.seen) <= HOST_TIMEOUT);
        let mut hosts: Vec<DiscoveredHost> =
            guard.values().map(|entry| entry.host.clone()).collect();
        hosts.sort_by(|a, b| {
            a.name
                .to_lowercase()
                .cmp(&b.name.to_lowercase())
                .then_with(|| a.ip.cmp(&b.ip))
                .then_with(|| a.port.cmp(&b.port))
        });
        hosts.dedup_by(|a, b| a.ip == b.ip && a.port == b.port && a.name == b.name);
        hosts
    }

    pub fn stop(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
        if let Some(handle) = self.thread.take() {
            let _ = handle.join();
        }
    }
}

impl Drop for DiscoveryHandle {
    fn drop(&mut self) {
        self.stop();
    }
}

fn broadcast_targets(port: u16) -> Vec<SocketAddr> {
    let mut targets: Vec<SocketAddr> = Vec::new();
    let mut push = |addr: SocketAddr| {
        if !targets.contains(&addr) {
            targets.push(addr);
        }
    };
    push(SocketAddr::new(IpAddr::V4(Ipv4Addr::BROADCAST), port));
    if let Ok(interfaces) = if_addrs::get_if_addrs() {
        for iface in interfaces {
            if iface.is_loopback() {
                continue;
            }
            if let if_addrs::IfAddr::V4(v4) = iface.addr {
                if v4.ip.is_loopback() || v4.ip.is_unspecified() {
                    continue;
                }
                if let Some(broadcast) = v4.broadcast {
                    push(SocketAddr::new(IpAddr::V4(broadcast), port));
                }
            }
        }
    }
    targets
}

/// Démarre l'écoute des annonces d'hôtes sur le réseau local.
pub fn start_discovery() -> DiscoveryHandle {
    start_discovery_on(DISCOVERY_PORT)
}

fn start_discovery_on(port: u16) -> DiscoveryHandle {
    let stop = Arc::new(AtomicBool::new(false));
    let hosts: Arc<Mutex<HashMap<SocketAddr, HostEntry>>> = Arc::new(Mutex::new(HashMap::new()));
    let thread_stop = stop.clone();
    let thread_hosts = hosts.clone();
    let targets = broadcast_targets(port);

    let thread = thread::Builder::new()
        .name("aircast-discovery".to_string())
        .spawn(move || {
            let socket = match UdpSocket::bind(("0.0.0.0", 0)) {
                Ok(socket) => socket,
                Err(_) => return,
            };
            let _ = socket.set_broadcast(true);
            let _ = socket.set_read_timeout(Some(Duration::from_millis(120)));
            let mut last_send: Option<Instant> = None;
            let mut buffer = [0u8; 512];
            while !thread_stop.load(Ordering::Relaxed) {
                let should_send = last_send
                    .map(|at| at.elapsed() >= QUERY_INTERVAL)
                    .unwrap_or(true);
                if should_send {
                    for target in &targets {
                        let _ = socket.send_to(QUERY, target);
                    }
                    last_send = Some(Instant::now());
                }
                match socket.recv_from(&mut buffer) {
                    Ok((len, source)) => {
                        if let IpAddr::V4(ip) = source.ip() {
                            if let Some(host) = decode_advertisement(&buffer[..len], ip) {
                                let mut guard =
                                    thread_hosts.lock().unwrap_or_else(|e| e.into_inner());
                                guard.insert(
                                    SocketAddr::new(IpAddr::V4(ip), host.port),
                                    HostEntry {
                                        host,
                                        seen: Instant::now(),
                                    },
                                );
                            }
                        }
                    }
                    Err(error)
                        if matches!(
                            error.kind(),
                            std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut
                        ) => {}
                    Err(_) => thread::sleep(Duration::from_millis(50)),
                }
            }
        })
        .ok();

    DiscoveryHandle {
        stop,
        hosts,
        thread,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn advertisement_roundtrip() {
        let packet = encode_advertisement("PC Salon", 47802);
        let host = decode_advertisement(&packet, Ipv4Addr::new(192, 168, 1, 24)).unwrap();
        assert_eq!(host.name, "PC Salon");
        assert_eq!(host.port, 47802);
        assert_eq!(host.ip, Ipv4Addr::new(192, 168, 1, 24));
        assert_eq!(host.address(), "192.168.1.24:47802");
        assert_eq!(host.host_id, None);
    }

    #[test]
    fn advertisement_includes_host_id() {
        let packet = encode_advertisement_with_id("PC Salon", 47802, Some("host-abc"));
        let host = decode_advertisement(&packet, Ipv4Addr::LOCALHOST).unwrap();
        assert_eq!(host.host_id.as_deref(), Some("host-abc"));
    }

    #[test]
    fn rejects_invalid_advertisements() {
        assert!(decode_advertisement(b"n'importe quoi", Ipv4Addr::LOCALHOST).is_none());
        assert!(decode_advertisement(b"AIRC-HOST-1\n{", Ipv4Addr::LOCALHOST).is_none());
        assert!(decode_advertisement(
            b"AIRC-HOST-1\n{\"name\":\"x\",\"port\":0}",
            Ipv4Addr::LOCALHOST
        )
        .is_none());
    }

    #[test]
    fn responder_answers_a_local_query() {
        let responder_socket = UdpSocket::bind(("127.0.0.1", 0)).unwrap();
        let responder_addr = responder_socket.local_addr().unwrap();
        let stop = Arc::new(AtomicBool::new(false));
        let handle = spawn_responder_on(
            responder_socket,
            47800,
            "PC Test".to_string(),
            "host-test".to_string(),
            stop.clone(),
        )
        .unwrap();

        let client = UdpSocket::bind(("127.0.0.1", 0)).unwrap();
        client
            .set_read_timeout(Some(Duration::from_secs(2)))
            .unwrap();
        client.send_to(QUERY, responder_addr).unwrap();
        let mut buffer = [0u8; 512];
        let (len, _source) = client.recv_from(&mut buffer).unwrap();
        let host = decode_advertisement(&buffer[..len], Ipv4Addr::LOCALHOST).unwrap();
        assert_eq!(host.name, "PC Test");
        assert_eq!(host.port, 47800);
        assert_eq!(host.host_id.as_deref(), Some("host-test"));

        stop.store(true, Ordering::SeqCst);
        handle.join().unwrap();
    }

    #[test]
    fn discovery_port_differs_from_stream_ports() {
        assert_ne!(DISCOVERY_PORT, crate::protocol::DEFAULT_PORT);
        assert_eq!(DISCOVERY_PORT, 47801);
    }
}
