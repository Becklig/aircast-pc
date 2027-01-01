//! Réglages persistants et démarrage automatique de l'application.

use serde_json::{json, Value};
use std::path::PathBuf;
use std::time::{SystemTime, UNIX_EPOCH};

/// Appareil déjà autorisé à se connecter au partage de cet ordinateur.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TrustedDevice {
    /// Jeton secret remis au spectateur lors de sa première connexion par code.
    pub token: String,
    /// Nom de l'appareil spectateur (nom système au moment de l'appairage).
    pub name: String,
    /// Date d'ajout (secondes depuis l'époque Unix).
    pub added_at: u64,
}

/// Hôte dont ce PC conserve le jeton pour se reconnecter sans code.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RememberedHost {
    pub host_id: String,
    pub name: String,
    pub address: String,
    pub token: String,
}

pub const MAX_TRUSTED_DEVICES: usize = 64;
pub const MAX_REMEMBERED_HOSTS: usize = 32;
pub const MAX_DEVICE_NAME_CHARS: usize = 48;
const MAX_TOKEN_STORAGE_BYTES: usize = 128;
const MAX_HOST_ID_STORAGE_BYTES: usize = 64;

/// Réglages sauvegardés dans le fichier de configuration de l'utilisateur.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Settings {
    pub fps: u32,
    pub quality: u8,
    pub max_width: u32,
    pub show_cursor: bool,
    pub share_audio: bool,
    /// Autoriser le contrôle à distance (souris et clavier) quand ce PC partage.
    pub remote_control: bool,
    pub port: u16,
    pub check_updates_on_start: bool,
    /// Identifiant du thème de l'interface (voir `theme::THEMES`).
    pub theme: String,
    /// Nom personnalisé de l'appareil hôte (vide = nom du système).
    pub device_name: String,
    /// Identifiant stable de cet appareil en tant qu'hôte.
    pub host_id: String,
    /// Appareils autorisés à rejoindre les partages sans ressaisir le code.
    pub trusted_devices: Vec<TrustedDevice>,
    /// Hôtes mémorisés par ce PC pour se connecter sans code.
    pub remembered_hosts: Vec<RememberedHost>,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            fps: 30,
            quality: 70,
            max_width: 1280,
            show_cursor: false,
            share_audio: false,
            remote_control: false,
            port: crate::protocol::DEFAULT_PORT,
            check_updates_on_start: true,
            theme: crate::theme::DEFAULT_THEME_ID.to_string(),
            device_name: String::new(),
            host_id: String::new(),
            trusted_devices: Vec::new(),
            remembered_hosts: Vec::new(),
        }
    }
}

const MAX_WIDTHS: [u32; 5] = [960, 1280, 1600, 1920, 0];

impl Settings {
    pub fn to_json(&self) -> String {
        json!({
            "fps": self.fps,
            "quality": self.quality,
            "max_width": self.max_width,
            "show_cursor": self.show_cursor,
            "share_audio": self.share_audio,
            "remote_control": self.remote_control,
            "port": self.port,
            "check_updates_on_start": self.check_updates_on_start,
            "theme": self.theme,
            "device_name": self.device_name,
            "host_id": self.host_id,
            "trusted_devices": self
                .trusted_devices
                .iter()
                .map(|device| {
                    json!({
                        "token": device.token,
                        "name": device.name,
                        "added_at": device.added_at,
                    })
                })
                .collect::<Vec<_>>(),
            "remembered_hosts": self
                .remembered_hosts
                .iter()
                .map(|host| {
                    json!({
                        "host_id": host.host_id,
                        "name": host.name,
                        "address": host.address,
                        "token": host.token,
                    })
                })
                .collect::<Vec<_>>(),
        })
        .to_string()
    }

    pub fn from_json(text: &str) -> Self {
        let defaults = Self::default();
        let Ok(value) = serde_json::from_str::<Value>(text) else {
            return defaults;
        };
        let fps = value
            .get("fps")
            .and_then(Value::as_u64)
            .map(|v| (v as u32).clamp(5, 60))
            .unwrap_or(defaults.fps);
        let quality = value
            .get("quality")
            .and_then(Value::as_u64)
            .map(|v| (v as u8).clamp(30, 90))
            .unwrap_or(defaults.quality);
        let max_width = value
            .get("max_width")
            .and_then(Value::as_u64)
            .map(|v| v as u32)
            .filter(|v| MAX_WIDTHS.contains(v))
            .unwrap_or(defaults.max_width);
        let port = value
            .get("port")
            .and_then(Value::as_u64)
            .map(|v| v as u16)
            .filter(|v| *v >= 1024)
            .unwrap_or(defaults.port);
        let show_cursor = value
            .get("show_cursor")
            .and_then(Value::as_bool)
            .unwrap_or(defaults.show_cursor);
        let share_audio = value
            .get("share_audio")
            .and_then(Value::as_bool)
            .unwrap_or(defaults.share_audio);
        let remote_control = value
            .get("remote_control")
            .and_then(Value::as_bool)
            .unwrap_or(defaults.remote_control);
        let check_updates_on_start = value
            .get("check_updates_on_start")
            .and_then(Value::as_bool)
            .unwrap_or(defaults.check_updates_on_start);
        let theme = value
            .get("theme")
            .and_then(Value::as_str)
            .filter(|id| crate::theme::is_valid_id(id))
            .map(str::to_string)
            .unwrap_or(defaults.theme);
        let device_name = value
            .get("device_name")
            .and_then(Value::as_str)
            .map(sanitize_device_name)
            .unwrap_or(defaults.device_name);
        let host_id = value
            .get("host_id")
            .and_then(Value::as_str)
            .filter(|id| is_valid_stored_id(id, MAX_HOST_ID_STORAGE_BYTES))
            .map(str::to_string)
            .unwrap_or(defaults.host_id);
        let trusted_devices = parse_trusted_devices(value.get("trusted_devices"));
        let remembered_hosts = parse_remembered_hosts(value.get("remembered_hosts"));
        Self {
            fps,
            quality,
            max_width,
            show_cursor,
            share_audio,
            remote_control,
            port,
            check_updates_on_start,
            theme,
            device_name,
            host_id,
            trusted_devices,
            remembered_hosts,
        }
    }

    pub fn load() -> Self {
        let Some(path) = config_path() else {
            return Self::default();
        };
        std::fs::read_to_string(path)
            .map(|text| Self::from_json(&text))
            .unwrap_or_default()
    }

    pub fn save(&self) -> Result<(), String> {
        let path =
            config_path().ok_or_else(|| "Dossier de configuration introuvable.".to_string())?;
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)
                .map_err(|e| format!("Impossible de créer {} : {e}", parent.display()))?;
        }
        std::fs::write(&path, self.to_json())
            .map_err(|e| format!("Impossible d'écrire {} : {e}", path.display()))
    }
}

/// Nettoie un nom d'appareil personnalisé (48 caractères au maximum).
pub fn sanitize_device_name(name: &str) -> String {
    name.trim()
        .chars()
        .filter(|ch| !ch.is_control())
        .take(MAX_DEVICE_NAME_CHARS)
        .collect()
}

fn is_valid_stored_id(id: &str, max_len: usize) -> bool {
    !id.is_empty() && id.len() <= max_len && id.bytes().all(|b| b.is_ascii_graphic())
}

fn parse_trusted_devices(value: Option<&Value>) -> Vec<TrustedDevice> {
    let mut devices: Vec<TrustedDevice> = Vec::new();
    let Some(list) = value.and_then(Value::as_array) else {
        return devices;
    };
    for item in list {
        let Some(token) = item
            .get("token")
            .and_then(Value::as_str)
            .filter(|token| is_valid_stored_id(token, MAX_TOKEN_STORAGE_BYTES))
        else {
            continue;
        };
        if devices.iter().any(|known| known.token == token) {
            continue;
        }
        let name = item
            .get("name")
            .and_then(Value::as_str)
            .map(sanitize_device_name)
            .unwrap_or_default();
        let added_at = item.get("added_at").and_then(Value::as_u64).unwrap_or(0);
        devices.push(TrustedDevice {
            token: token.to_string(),
            name,
            added_at,
        });
        if devices.len() >= MAX_TRUSTED_DEVICES {
            break;
        }
    }
    devices
}

fn parse_remembered_hosts(value: Option<&Value>) -> Vec<RememberedHost> {
    let mut hosts: Vec<RememberedHost> = Vec::new();
    let Some(list) = value.and_then(Value::as_array) else {
        return hosts;
    };
    for item in list {
        let Some(host_id) = item
            .get("host_id")
            .and_then(Value::as_str)
            .filter(|id| is_valid_stored_id(id, MAX_HOST_ID_STORAGE_BYTES))
        else {
            continue;
        };
        let Some(token) = item
            .get("token")
            .and_then(Value::as_str)
            .filter(|token| is_valid_stored_id(token, MAX_TOKEN_STORAGE_BYTES))
        else {
            continue;
        };
        if hosts.iter().any(|known| known.host_id == host_id) {
            continue;
        }
        let name = item
            .get("name")
            .and_then(Value::as_str)
            .map(sanitize_device_name)
            .unwrap_or_default();
        let address = item
            .get("address")
            .and_then(Value::as_str)
            .map(|address| address.trim().to_string())
            .unwrap_or_default();
        hosts.push(RememberedHost {
            host_id: host_id.to_string(),
            name,
            address,
            token: token.to_string(),
        });
        if hosts.len() >= MAX_REMEMBERED_HOSTS {
            break;
        }
    }
    hosts
}

/// Date actuelle en secondes depuis l'époque Unix.
pub fn unix_now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_secs())
        .unwrap_or(0)
}

/// Enregistre uniquement l'identifiant d'hôte et la liste des appareils de
/// confiance dans le fichier de configuration existant, sans écraser les
/// autres réglages en cours d'édition dans l'interface.
pub fn persist_trust(host_id: &str, trusted_devices: &[TrustedDevice]) -> Result<(), String> {
    let path = config_path().ok_or_else(|| "Dossier de configuration introuvable.".to_string())?;
    let mut settings = std::fs::read_to_string(&path)
        .map(|text| Settings::from_json(&text))
        .unwrap_or_else(|_| Settings::default());
    if is_valid_stored_id(host_id, MAX_HOST_ID_STORAGE_BYTES) {
        settings.host_id = host_id.to_string();
    }
    settings.trusted_devices = trusted_devices.to_vec();
    settings.save()
}

/// Emplacement du fichier de configuration.
pub fn config_path() -> Option<PathBuf> {
    #[cfg(windows)]
    {
        let base = std::env::var_os("APPDATA").map(PathBuf::from).or_else(|| {
            std::env::var_os("USERPROFILE")
                .map(|home| PathBuf::from(home).join("AppData").join("Roaming"))
        })?;
        Some(base.join("aircast-pc").join("settings.json"))
    }
    #[cfg(not(windows))]
    {
        let base = std::env::var_os("XDG_CONFIG_HOME")
            .map(PathBuf::from)
            .or_else(|| std::env::var_os("HOME").map(|home| PathBuf::from(home).join(".config")))?;
        Some(base.join("aircast-pc").join("settings.json"))
    }
}

#[cfg(all(unix, not(target_os = "macos")))]
fn autostart_file() -> Option<PathBuf> {
    let base = std::env::var_os("XDG_CONFIG_HOME")
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|home| PathBuf::from(home).join(".config")))?;
    Some(base.join("autostart").join("aircast-pc.desktop"))
}

#[cfg(all(unix, not(target_os = "macos")))]
fn desktop_exec(path: &str) -> String {
    let escaped = path
        .replace('\\', "\\\\")
        .replace('"', "\\\"")
        .replace('`', "\\`")
        .replace('$', "\\$");
    format!("\"{escaped}\"")
}

/// Indique si AirCast est configuré pour démarrer avec la session.
pub fn autostart_enabled() -> bool {
    #[cfg(all(unix, not(target_os = "macos")))]
    {
        autostart_file().map(|path| path.is_file()).unwrap_or(false)
    }
    #[cfg(windows)]
    {
        std::process::Command::new("reg")
            .args(["query", AUTOSTART_KEY, "/v", AUTOSTART_VALUE])
            .output()
            .map(|output| output.status.success())
            .unwrap_or(false)
    }
    #[cfg(not(any(windows, all(unix, not(target_os = "macos")))))]
    {
        false
    }
}

/// Active ou désactive le démarrage automatique avec la session.
pub fn set_autostart(enabled: bool) -> Result<(), String> {
    #[cfg(all(unix, not(target_os = "macos")))]
    {
        let path = autostart_file()
            .ok_or_else(|| "Dossier de démarrage automatique introuvable.".to_string())?;
        if enabled {
            let exe = std::env::current_exe()
                .map_err(|e| format!("Chemin de l'application introuvable : {e}"))?;
            let content = format!(
                "[Desktop Entry]\nType=Application\nName=AirCast\nComment=Partage d'écran local\nExec={}\nTerminal=false\nX-GNOME-Autostart-enabled=true\n",
                desktop_exec(&exe.to_string_lossy())
            );
            if let Some(parent) = path.parent() {
                std::fs::create_dir_all(parent)
                    .map_err(|e| format!("Impossible de créer {} : {e}", parent.display()))?;
            }
            std::fs::write(&path, content)
                .map_err(|e| format!("Impossible d'écrire {} : {e}", path.display()))?;
        } else if path.exists() {
            std::fs::remove_file(&path)
                .map_err(|e| format!("Impossible de supprimer {} : {e}", path.display()))?;
        }
        Ok(())
    }
    #[cfg(windows)]
    {
        if enabled {
            let exe = std::env::current_exe()
                .map_err(|e| format!("Chemin de l'application introuvable : {e}"))?;
            let value = format!("\"{}\"", exe.display());
            run_reg(&[
                "add",
                AUTOSTART_KEY,
                "/v",
                AUTOSTART_VALUE,
                "/t",
                "REG_SZ",
                "/d",
                &value,
                "/f",
            ])
        } else if autostart_enabled() {
            run_reg(&["delete", AUTOSTART_KEY, "/v", AUTOSTART_VALUE, "/f"])
        } else {
            Ok(())
        }
    }
    #[cfg(not(any(windows, all(unix, not(target_os = "macos")))))]
    {
        let _ = enabled;
        Err("Démarrage automatique non pris en charge sur ce système.".to_string())
    }
}

#[cfg(windows)]
const AUTOSTART_KEY: &str = "HKCU\\Software\\Microsoft\\Windows\\CurrentVersion\\Run";
#[cfg(windows)]
const AUTOSTART_VALUE: &str = "AirCastPC";

#[cfg(windows)]
fn run_reg(args: &[&str]) -> Result<(), String> {
    use std::os::windows::process::CommandExt;
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    let output = std::process::Command::new("reg")
        .args(args)
        .creation_flags(CREATE_NO_WINDOW)
        .output()
        .map_err(|e| format!("Impossible de modifier le démarrage automatique : {e}"))?;
    if output.status.success() {
        Ok(())
    } else {
        Err("Impossible de modifier le démarrage automatique dans le registre.".to_string())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn settings_roundtrip_and_clamping() {
        let settings = Settings {
            fps: 60,
            quality: 85,
            max_width: 1920,
            show_cursor: true,
            share_audio: true,
            remote_control: true,
            port: 50000,
            check_updates_on_start: false,
            theme: "dracula".to_string(),
            device_name: "Salon".to_string(),
            host_id: "host-123456".to_string(),
            trusted_devices: vec![TrustedDevice {
                token: "token-abcdef".to_string(),
                name: "Portable Bureau".to_string(),
                added_at: 42,
            }],
            remembered_hosts: vec![RememberedHost {
                host_id: "remote-host".to_string(),
                name: "PC Salon".to_string(),
                address: "192.168.1.20:47800".to_string(),
                token: "remote-token".to_string(),
            }],
        };
        assert_eq!(Settings::from_json(&settings.to_json()), settings);

        let clamped = Settings::from_json(
            r#"{"fps":999,"quality":5,"max_width":1234,"port":80,"show_cursor":"oui","share_audio":true,"theme":"inconnu"}"#,
        );
        assert_eq!(clamped.fps, 60);
        assert_eq!(clamped.quality, 30);
        assert_eq!(clamped.max_width, 1280);
        assert_eq!(clamped.port, 47800);
        assert!(!clamped.show_cursor);
        assert!(clamped.share_audio);
        assert!(clamped.check_updates_on_start);
        assert_eq!(clamped.theme, "nordic");

        assert_eq!(Settings::from_json("not json"), Settings::default());
        // Un fichier de la version 1.3.0 (sans audio ni thème) reste lisible.
        let legacy = Settings::from_json(r#"{"fps":45,"quality":80,"max_width":1600}"#);
        assert_eq!(legacy.fps, 45);
        assert_eq!(legacy.quality, 80);
        assert_eq!(legacy.max_width, 1600);
        assert!(!legacy.share_audio);
        assert!(!legacy.remote_control);
        assert_eq!(legacy.theme, "nordic");
        assert!(legacy.device_name.is_empty());
        assert!(legacy.host_id.is_empty());
        assert!(legacy.trusted_devices.is_empty());
        assert!(legacy.remembered_hosts.is_empty());
    }

    #[test]
    fn settings_sanitize_device_name_and_trust_lists() {
        let parsed = Settings::from_json(
            r#"{
                "device_name": "  Salon\n  ",
                "host_id": "abc-123",
                "trusted_devices": [
                    {"token": "tok1", "name": "Téléphone", "added_at": 7},
                    {"token": "tok1", "name": "Doublon"},
                    {"token": "", "name": "Invalide"}
                ],
                "remembered_hosts": [
                    {"host_id": "h1", "name": "PC", "address": "10.0.0.2:47800", "token": "t1"},
                    {"host_id": "h1", "name": "Doublon", "address": "x", "token": "t2"},
                    {"host_id": "h2", "name": "Sans jeton", "address": "x", "token": ""}
                ]
            }"#,
        );
        assert_eq!(parsed.device_name, "Salon");
        assert_eq!(parsed.host_id, "abc-123");
        assert_eq!(parsed.trusted_devices.len(), 1);
        assert_eq!(parsed.trusted_devices[0].name, "Téléphone");
        assert_eq!(parsed.trusted_devices[0].added_at, 7);
        assert_eq!(parsed.remembered_hosts.len(), 1);
        assert_eq!(parsed.remembered_hosts[0].host_id, "h1");
        assert_eq!(parsed.remembered_hosts[0].token, "t1");

        let long = "é".repeat(80);
        assert_eq!(
            sanitize_device_name(&long).chars().count(),
            MAX_DEVICE_NAME_CHARS
        );
    }

    #[cfg(all(unix, not(target_os = "macos")))]
    #[test]
    fn desktop_exec_quotes_and_escapes() {
        assert_eq!(
            desktop_exec("/usr/bin/aircast-pc"),
            "\"/usr/bin/aircast-pc\""
        );
        assert_eq!(
            desktop_exec("/home/a b/$x/aircast-pc"),
            "\"/home/a b/\\$x/aircast-pc\""
        );
    }
}
