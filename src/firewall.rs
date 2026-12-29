//! Autorisation du pare-feu Windows pour le partage.
//!
//! Sous Windows, le pare-feu Defender bloque par défaut les connexions
//! entrantes vers un programme inconnu. Un spectateur peut donc se connecter
//! à un hôte Linux (aucune règle entrante n'est nécessaire côté Windows),
//! alors que l'inverse échoue tant qu'AirCast PC n'a pas été autorisé.
//!
//! Au démarrage du partage, on vérifie la présence des règles d'entrée TCP
//! (flux vidéo/audio) et UDP (découverte). Si elles manquent, une demande
//! d'élévation (UAC) ajoute les règles pour tous les profils réseau et retire
//! une éventuelle règle de blocage antérieure créée par Windows. Sous les
//! autres systèmes, ces fonctions ne font rien.

/// Vérifie et installe si nécessaire les règles de pare-feu de l'hôte.
/// Bloque pendant l'éventuelle invitation UAC ; à appeler hors du fil d'IU.
pub fn ensure_host_rules() -> Result<(), String> {
    #[cfg(windows)]
    {
        imp::ensure_host_rules()
    }
    #[cfg(not(windows))]
    {
        Ok(())
    }
}

#[cfg(windows)]
mod imp {
    use std::os::windows::process::CommandExt;
    use std::process::{Command, Stdio};
    use std::time::{Duration, Instant};

    use crate::discovery::DISCOVERY_PORT;
    use crate::protocol::{DEFAULT_PORT, PORT_RANGE};

    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    const RULE_TCP: &str = "AirCastPC";
    const RULE_UDP: &str = "AirCastPC-Discovery";

    fn netsh() -> std::path::PathBuf {
        let root = std::env::var_os("SystemRoot")
            .map(std::path::PathBuf::from)
            .unwrap_or_else(|| std::path::PathBuf::from(r"C:\Windows"));
        root.join("System32").join("netsh.exe")
    }

    fn rule_exists(name: &str) -> bool {
        let output = Command::new(netsh())
            .args([
                "advfirewall",
                "firewall",
                "show",
                "rule",
                &format!("name={name}"),
            ])
            .creation_flags(CREATE_NO_WINDOW)
            .stderr(Stdio::null())
            .output();
        match output {
            Ok(output) => {
                output.status.success() && String::from_utf8_lossy(&output.stdout).contains(name)
            }
            Err(_) => false,
        }
    }

    fn host_rules_present() -> bool {
        rule_exists(RULE_TCP) && rule_exists(RULE_UDP)
    }

    fn base64(data: &[u8]) -> String {
        const TABLE: &[u8; 64] =
            b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
        let mut output = String::with_capacity(data.len().div_ceil(3) * 4);
        for chunk in data.chunks(3) {
            let b0 = chunk[0] as u32;
            let b1 = chunk.get(1).copied().unwrap_or(0) as u32;
            let b2 = chunk.get(2).copied().unwrap_or(0) as u32;
            let triple = (b0 << 16) | (b1 << 8) | b2;
            output.push(TABLE[((triple >> 18) & 0x3F) as usize] as char);
            output.push(TABLE[((triple >> 12) & 0x3F) as usize] as char);
            if chunk.len() > 1 {
                output.push(TABLE[((triple >> 6) & 0x3F) as usize] as char);
            } else {
                output.push('=');
            }
            if chunk.len() > 2 {
                output.push(TABLE[(triple & 0x3F) as usize] as char);
            } else {
                output.push('=');
            }
        }
        output
    }

    fn encode_powershell(script: &str) -> String {
        let mut utf16 = Vec::with_capacity(script.len() * 2);
        for unit in script.encode_utf16() {
            utf16.extend_from_slice(&unit.to_le_bytes());
        }
        base64(&utf16)
    }

    fn setup_script(exe: &str) -> String {
        let escaped_exe = exe.replace('\'', "''");
        let tcp_range = format!("{DEFAULT_PORT}-{}", DEFAULT_PORT + PORT_RANGE - 1);
        format!(
            "$ErrorActionPreference = 'SilentlyContinue'\r\n\
             $exe = '{escaped_exe}'\r\n\
             $netsh = Join-Path $env:SystemRoot 'System32\\netsh.exe'\r\n\
             & $netsh advfirewall firewall delete rule name=all program=\"$exe\" | Out-Null\r\n\
             & $netsh advfirewall firewall add rule name={RULE_TCP} dir=in action=allow protocol=TCP localport={tcp_range} profile=any | Out-Null\r\n\
             if ($LASTEXITCODE -ne 0) {{ exit 1 }}\r\n\
             & $netsh advfirewall firewall add rule name={RULE_UDP} dir=in action=allow protocol=UDP localport={DISCOVERY_PORT} profile=any | Out-Null\r\n\
             if ($LASTEXITCODE -ne 0) {{ exit 1 }}\r\n\
             exit 0\r\n"
        )
    }

    pub fn ensure_host_rules() -> Result<(), String> {
        if host_rules_present() {
            return Ok(());
        }
        let exe = std::env::current_exe()
            .map_err(|e| format!("Impossible de localiser l'exécutable : {e}"))?;
        let script = setup_script(&exe.to_string_lossy());
        let encoded = encode_powershell(&script);
        let outer = format!(
            "try {{ $p = Start-Process -FilePath 'powershell.exe' -Verb RunAs -Wait -PassThru \
             -WindowStyle Hidden -ArgumentList '-NoProfile -NonInteractive -WindowStyle Hidden \
             -EncodedCommand {encoded}'; exit $p.ExitCode }} catch {{ exit 1 }}"
        );
        let status = Command::new("powershell.exe")
            .args([
                "-NoProfile",
                "-NonInteractive",
                "-WindowStyle",
                "Hidden",
                "-Command",
                &outer,
            ])
            .creation_flags(CREATE_NO_WINDOW)
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .map_err(|e| format!("Impossible de demander l'autorisation du pare-feu : {e}"))?;
        if !status.success() {
            return Err(
                "Autorisation du pare-feu Windows refusée ou annulée. Autorisez AirCast PC dans le pare-feu Windows (réseaux privés et publics), puis réessayez."
                    .to_string(),
            );
        }
        let deadline = Instant::now() + Duration::from_secs(3);
        while Instant::now() < deadline {
            if host_rules_present() {
                return Ok(());
            }
            std::thread::sleep(Duration::from_millis(100));
        }
        Err(
            "Le pare-feu Windows n'a pas pu être configuré automatiquement. Ajoutez une règle d'entrée TCP pour AirCast PC (ports 47800 à 47804) et UDP 47801, puis réessayez."
                .to_string(),
        )
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        #[test]
        fn base64_matches_known_values() {
            assert_eq!(base64(b""), "");
            assert_eq!(base64(b"f"), "Zg==");
            assert_eq!(base64(b"fo"), "Zm8=");
            assert_eq!(base64(b"foo"), "Zm9v");
            assert_eq!(base64(b"foobar"), "Zm9vYmFy");
        }
    }
}

#[cfg(all(test, not(windows)))]
mod tests {
    use super::*;

    #[test]
    fn firewall_check_is_noop_outside_windows() {
        assert!(ensure_host_rules().is_ok());
    }
}
