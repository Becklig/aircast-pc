//! Réglages persistants et démarrage automatique de l'application.

use serde_json::{json, Value};
use std::path::PathBuf;

/// Réglages sauvegardés dans le fichier de configuration de l'utilisateur.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Settings {
    pub fps: u32,
    pub quality: u8,
    pub max_width: u32,
    pub show_cursor: bool,
    pub share_audio: bool,
    pub port: u16,
    pub check_updates_on_start: bool,
    /// Identifiant du thème de l'interface (voir `theme::THEMES`).
    pub theme: String,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            fps: 30,
            quality: 70,
            max_width: 1280,
            show_cursor: false,
            share_audio: false,
            port: crate::protocol::DEFAULT_PORT,
            check_updates_on_start: true,
            theme: crate::theme::DEFAULT_THEME_ID.to_string(),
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
            "port": self.port,
            "check_updates_on_start": self.check_updates_on_start,
            "theme": self.theme,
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
        Self {
            fps,
            quality,
            max_width,
            show_cursor,
            share_audio,
            port,
            check_updates_on_start,
            theme,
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

/// Indique si AirCast PC est configuré pour démarrer avec la session.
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
                "[Desktop Entry]\nType=Application\nName=AirCast PC\nComment=Partage d'écran local\nExec={}\nTerminal=false\nX-GNOME-Autostart-enabled=true\n",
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
            port: 50000,
            check_updates_on_start: false,
            theme: "dracula".to_string(),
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
        assert_eq!(legacy.theme, "nordic");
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
