//! Petites aides réseau : adresses IP locales et nom de machine.

use std::collections::HashSet;
use std::net::{IpAddr, Ipv4Addr, UdpSocket};

/// Renvoie les adresses IPv4 locales utilisables sur le réseau, la plus
/// probable (route par défaut) en premier.
pub fn local_ipv4_addresses() -> Vec<String> {
    let mut result: Vec<String> = Vec::new();
    let mut seen: HashSet<Ipv4Addr> = HashSet::new();

    // L'astuce du socket UDP : connect() ne génère aucun paquet mais choisit
    // l'interface qui serait utilisée pour sortir.
    if let Ok(sock) = UdpSocket::bind("0.0.0.0:0") {
        if sock.connect("8.8.8.8:80").is_ok() {
            if let Ok(addr) = sock.local_addr() {
                if let IpAddr::V4(v4) = addr.ip() {
                    if !v4.is_loopback() && !v4.is_unspecified() && seen.insert(v4) {
                        result.push(v4.to_string());
                    }
                }
            }
        }
    }

    if let Ok(interfaces) = if_addrs::get_if_addrs() {
        for iface in interfaces {
            if iface.is_loopback() {
                continue;
            }
            if let IpAddr::V4(v4) = iface.ip() {
                if !v4.is_loopback()
                    && !v4.is_link_local()
                    && !v4.is_unspecified()
                    && seen.insert(v4)
                {
                    result.push(v4.to_string());
                }
            }
        }
    }

    if result.is_empty() {
        result.push("127.0.0.1".to_string());
    }
    result
}

/// Nom effectif de l'appareil : nom personnalisé s'il est renseigné, sinon
/// nom du système. Toujours limité à 48 caractères pour la découverte et le
/// protocole.
pub fn resolve_device_name(custom: &str) -> String {
    let cleaned: String = custom
        .trim()
        .chars()
        .filter(|ch| !ch.is_control())
        .take(48)
        .collect();
    let cleaned = cleaned.trim();
    if cleaned.is_empty() {
        device_name()
    } else {
        cleaned.to_string()
    }
}

pub fn device_name() -> String {
    std::env::var("COMPUTERNAME")
        .or_else(|_| std::env::var("HOSTNAME"))
        .ok()
        .filter(|s| !s.trim().is_empty())
        .or_else(|| {
            std::fs::read_to_string("/etc/hostname")
                .ok()
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty())
        })
        .map(|name| truncate_name(&name, 48))
        .unwrap_or_else(|| "PC AirCast".to_string())
}

fn truncate_name(name: &str, max_chars: usize) -> String {
    let trimmed = name.trim();
    if trimmed.chars().count() <= max_chars {
        trimmed.to_string()
    } else {
        trimmed.chars().take(max_chars).collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn local_addresses_are_never_empty() {
        let addrs = local_ipv4_addresses();
        assert!(!addrs.is_empty());
        for addr in &addrs {
            assert!(
                addr.parse::<Ipv4Addr>().is_ok(),
                "adresse invalide : {addr}"
            );
        }
    }

    #[test]
    fn name_is_truncated() {
        assert_eq!(truncate_name("  salon  ", 10), "salon");
        assert_eq!(truncate_name("abcdefghijkl", 5), "abcde");
        assert!(!device_name().is_empty());
        assert_eq!(resolve_device_name("  Salon  "), "Salon");
        assert_eq!(resolve_device_name("   "), device_name());
    }
}
