//! Vérification des mises à jour sur GitHub et installation.
//!
//! La vérification et le téléchargement passent par `curl` (présent sur
//! Windows 10/11 et sur la plupart des distributions Linux), avec repli sur
//! `wget` sous Linux et sur PowerShell sous Windows. Aucune dépendance HTTP
//! n'est ainsi ajoutée au binaire.

use serde_json::Value;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};
use std::sync::mpsc::{self, Receiver};
use std::thread;

pub const CURRENT_VERSION: &str = env!("CARGO_PKG_VERSION");
pub const RELEASES_URL: &str = "https://github.com/Becklig/aircast-pc/releases/latest";
const API_LATEST: &str = "https://api.github.com/repos/Becklig/aircast-pc/releases/latest";
const USER_AGENT: &str = concat!("AirCast-PC/", env!("CARGO_PKG_VERSION"));

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReleaseAsset {
    pub name: String,
    pub url: String,
}

#[derive(Debug, Clone)]
pub struct ReleaseInfo {
    /// Version sans le préfixe `v` (par exemple `1.1.0`).
    pub version: String,
    pub notes: String,
    pub html_url: String,
    pub assets: Vec<ReleaseAsset>,
}

#[derive(Debug, Clone)]
pub enum CheckOutcome {
    UpToDate { latest: String },
    Available(ReleaseInfo),
}

/// Type d'installation détecté sur la machine de l'utilisateur.
#[allow(dead_code)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum InstallTarget {
    /// Installateur Windows : mise à jour silencieuse puis relance.
    WindowsSetup,
    /// Exécutable portable Windows : remplacement du fichier puis relance.
    WindowsPortable,
    /// AppImage en cours d'exécution : remplacement du fichier puis relance.
    AppImageSelf,
    /// Paquet Linux (deb, rpm ou AppImage téléchargée) : installation manuelle.
    LinuxDownload { kind: LinuxPackageKind },
}

#[allow(dead_code)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LinuxPackageKind {
    Deb,
    Rpm,
    AppImage,
}

#[derive(Debug)]
pub struct DownloadedUpdate {
    pub target: InstallTarget,
    pub path: PathBuf,
}

#[derive(Debug)]
pub enum InstallOutcome {
    /// AirCast PC va se fermer, installer la mise à jour et redémarrer.
    Restarting,
    /// Le fichier est téléchargé ; l'utilisateur doit l'installer lui-même.
    Manual { instructions: String },
}

/// Messages envoyés au thread de l'interface par les tâches de mise à jour.
#[derive(Debug)]
pub enum UpdateMsg {
    Checked {
        generation: u64,
        result: Result<CheckOutcome, String>,
    },
    Downloaded {
        generation: u64,
        release: ReleaseInfo,
        result: Result<DownloadedUpdate, String>,
    },
}

/// Lance la vérification de mise à jour dans un thread dédié.
pub fn spawn_check(generation: u64) -> Receiver<UpdateMsg> {
    let (sender, receiver) = mpsc::channel();
    thread::spawn(move || {
        let result = check_latest(CURRENT_VERSION);
        let _ = sender.send(UpdateMsg::Checked { generation, result });
    });
    receiver
}

/// Télécharge le fichier correspondant à `release` dans un thread dédié.
pub fn spawn_download(generation: u64, release: ReleaseInfo) -> Receiver<UpdateMsg> {
    let (sender, receiver) = mpsc::channel();
    thread::spawn(move || {
        let result = (|| -> Result<DownloadedUpdate, String> {
            let (target, asset) = select_asset(&release)?;
            let destination = download_destination(&release, &asset, &target)?;
            download_file(&asset.url, &destination)?;
            Ok(DownloadedUpdate {
                target,
                path: destination,
            })
        })();
        let _ = sender.send(UpdateMsg::Downloaded {
            generation,
            release,
            result,
        });
    });
    receiver
}

/// Compare la version installée à la dernière version publiée sur GitHub.
pub fn check_latest(current: &str) -> Result<CheckOutcome, String> {
    let body = http_get(API_LATEST)?;
    let release = parse_release(&body)?;
    let current_version =
        parse_version(current).ok_or_else(|| "version actuelle illisible".to_string())?;
    let latest_version =
        parse_version(&release.version).ok_or_else(|| "version publiée illisible".to_string())?;
    if latest_version > current_version {
        Ok(CheckOutcome::Available(release))
    } else {
        Ok(CheckOutcome::UpToDate {
            latest: release.version,
        })
    }
}

/// Analyse une version simple (`1.2.3`, avec ou sans `v`).
pub fn parse_version(text: &str) -> Option<(u64, u64, u64)> {
    let trimmed = text.trim();
    let trimmed = trimmed.strip_prefix(['v', 'V']).unwrap_or(trimmed);
    let core = trimmed.split(['-', '+']).next()?;
    if core.is_empty() {
        return None;
    }
    let mut parts = core.split('.');
    let major = parts.next()?.parse().ok()?;
    let minor = parts.next().unwrap_or("0").parse().ok()?;
    let patch = parts.next().unwrap_or("0").parse().ok()?;
    Some((major, minor, patch))
}

/// Extrait les informations utiles de la réponse JSON de l'API GitHub.
pub fn parse_release(json: &str) -> Result<ReleaseInfo, String> {
    let value: Value =
        serde_json::from_str(json).map_err(|e| format!("Réponse de GitHub illisible : {e}"))?;
    let Some(tag) = value.get("tag_name").and_then(Value::as_str) else {
        let message = value
            .get("message")
            .and_then(Value::as_str)
            .unwrap_or("réponse inattendue");
        return Err(format!("GitHub : {message}"));
    };
    let version = tag.trim().trim_start_matches(['v', 'V']).to_string();
    let notes = value
        .get("body")
        .and_then(Value::as_str)
        .unwrap_or("")
        .trim()
        .to_string();
    let html_url = value
        .get("html_url")
        .and_then(Value::as_str)
        .unwrap_or(RELEASES_URL)
        .to_string();
    let assets = value
        .get("assets")
        .and_then(Value::as_array)
        .map(|list| {
            list.iter()
                .filter_map(|asset| {
                    let name = asset.get("name")?.as_str()?.to_string();
                    let url = asset.get("browser_download_url")?.as_str()?.to_string();
                    Some(ReleaseAsset { name, url })
                })
                .collect()
        })
        .unwrap_or_default();
    Ok(ReleaseInfo {
        version,
        notes,
        html_url,
        assets,
    })
}

fn find_asset(release: &ReleaseInfo, suffix: &str) -> Result<ReleaseAsset, String> {
    release
        .assets
        .iter()
        .find(|asset| asset.name.ends_with(suffix))
        .cloned()
        .ok_or_else(|| {
            format!(
                "Le fichier « {suffix} » est introuvable dans la version {}.",
                release.version
            )
        })
}

/// Choisit le fichier à télécharger selon la plateforme et le mode
/// d'installation détecté.
pub fn select_asset(release: &ReleaseInfo) -> Result<(InstallTarget, ReleaseAsset), String> {
    #[cfg(windows)]
    {
        if is_installed_windows() {
            Ok((
                InstallTarget::WindowsSetup,
                find_asset(release, "-Windows-x64-Setup.exe")?,
            ))
        } else {
            Ok((
                InstallTarget::WindowsPortable,
                find_asset(release, "-Windows-x64-portable.exe")?,
            ))
        }
    }
    #[cfg(not(windows))]
    {
        if appimage_path().is_some() {
            return Ok((
                InstallTarget::AppImageSelf,
                find_asset(release, "-Linux-x86_64.AppImage")?,
            ));
        }
        let kind = detect_linux_package();
        let suffix = match kind {
            LinuxPackageKind::Deb => "_amd64.deb",
            LinuxPackageKind::Rpm => ".x86_64.rpm",
            LinuxPackageKind::AppImage => "-Linux-x86_64.AppImage",
        };
        Ok((
            InstallTarget::LinuxDownload { kind },
            find_asset(release, suffix)?,
        ))
    }
}

/// Emplacement où télécharger le fichier de mise à jour.
pub fn download_destination(
    _release: &ReleaseInfo,
    asset: &ReleaseAsset,
    target: &InstallTarget,
) -> Result<PathBuf, String> {
    let dir = match target {
        InstallTarget::WindowsSetup
        | InstallTarget::WindowsPortable
        | InstallTarget::AppImageSelf => std::env::temp_dir().join("aircast-pc-update"),
        InstallTarget::LinuxDownload { .. } => linux_download_dir(),
    };
    std::fs::create_dir_all(&dir)
        .map_err(|e| format!("Impossible de créer {} : {e}", dir.display()))?;
    Ok(dir.join(&asset.name))
}

#[cfg_attr(windows, allow(dead_code))]
fn linux_download_dir() -> PathBuf {
    if let Ok(home) = std::env::var("HOME") {
        let home = PathBuf::from(home);
        for name in ["Téléchargements", "Downloads"] {
            let candidate = home.join(name);
            if candidate.is_dir() {
                return candidate;
            }
        }
        if home.is_dir() {
            return home;
        }
    }
    std::env::temp_dir()
}

/// Chemin de l'AppImage en cours d'exécution, si l'application tourne depuis
/// une AppImage.
#[cfg_attr(windows, allow(dead_code))]
pub fn appimage_path() -> Option<PathBuf> {
    std::env::var_os("APPIMAGE")
        .map(PathBuf::from)
        .filter(|path| path.is_file())
}

/// Détecte la famille de distribution Linux pour choisir le paquet adapté.
#[cfg_attr(windows, allow(dead_code))]
fn detect_linux_package() -> LinuxPackageKind {
    let content = std::fs::read_to_string("/etc/os-release").unwrap_or_default();
    let mut words: Vec<String> = Vec::new();
    for line in content.lines() {
        if let Some((key, value)) = line.split_once('=') {
            if key == "ID" || key == "ID_LIKE" {
                words.extend(
                    value
                        .trim_matches('"')
                        .split_whitespace()
                        .map(|word| word.to_ascii_lowercase()),
                );
            }
        }
    }
    for word in &words {
        if matches!(word.as_str(), "debian" | "ubuntu") {
            return LinuxPackageKind::Deb;
        }
        if matches!(
            word.as_str(),
            "rhel"
                | "fedora"
                | "centos"
                | "suse"
                | "opensuse"
                | "opensuse-leap"
                | "opensuse-tumbleweed"
        ) {
            return LinuxPackageKind::Rpm;
        }
    }
    LinuxPackageKind::AppImage
}

#[cfg(windows)]
fn is_installed_windows() -> bool {
    let Ok(exe) = std::env::current_exe() else {
        return false;
    };
    let Some(dir) = exe.parent() else {
        return false;
    };
    std::fs::read_dir(dir)
        .map(|entries| {
            entries.flatten().any(|entry| {
                entry
                    .file_name()
                    .to_string_lossy()
                    .eq_ignore_ascii_case("uninstall.exe")
            })
        })
        .unwrap_or(false)
}

fn hidden_command(program: &str) -> Command {
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        let mut cmd = Command::new(program);
        cmd.creation_flags(CREATE_NO_WINDOW);
        cmd
    }
    #[cfg(not(windows))]
    {
        Command::new(program)
    }
}

fn command_error(tool: &str, output: &Output) -> String {
    let stderr = String::from_utf8_lossy(&output.stderr);
    let message = stderr.trim();
    if message.is_empty() {
        format!("{tool} a échoué ({})", output.status)
    } else {
        format!("{tool} : {message}")
    }
}

#[cfg(windows)]
fn ps_quote(value: &str) -> String {
    format!("'{}'", value.replace('\'', "''"))
}

#[cfg(not(windows))]
fn shell_quote(value: &str) -> String {
    format!("'{}'", value.replace('\'', "'\\''"))
}

#[allow(unused_assignments)]
fn http_get(url: &str) -> Result<String, String> {
    let mut last;
    match hidden_command("curl")
        .args([
            "-fsSL",
            "--connect-timeout",
            "10",
            "--max-time",
            "25",
            "-A",
            USER_AGENT,
            "-H",
            "Accept: application/vnd.github+json",
            url,
        ])
        .stdin(Stdio::null())
        .output()
    {
        Ok(output) if output.status.success() => {
            return String::from_utf8(output.stdout)
                .map_err(|_| "Réponse de GitHub illisible (UTF-8)".to_string());
        }
        Ok(output) => last = command_error("curl", &output),
        Err(error) => last = format!("curl indisponible ({error})"),
    }

    #[cfg(not(windows))]
    match hidden_command("wget")
        .args([
            "-q",
            "-O",
            "-",
            "--timeout=20",
            "--tries=1",
            "-U",
            USER_AGENT,
            url,
        ])
        .stdin(Stdio::null())
        .output()
    {
        Ok(output) if output.status.success() => {
            return Ok(String::from_utf8_lossy(&output.stdout).into_owned());
        }
        Ok(output) => last = command_error("wget", &output),
        Err(error) => last = format!("wget indisponible ({error})"),
    }

    #[cfg(windows)]
    {
        let script = format!(
            "$ProgressPreference='SilentlyContinue'; [Console]::OutputEncoding=[Text.Encoding]::UTF8; [Net.ServicePointManager]::SecurityProtocol=[Net.SecurityProtocolType]::Tls12; (Invoke-WebRequest -UseBasicParsing -Uri {} -Headers @{{ 'User-Agent'={}; 'Accept'='application/vnd.github+json' }}).Content",
            ps_quote(url),
            ps_quote(USER_AGENT)
        );
        let mut cmd = hidden_command("powershell");
        cmd.args([
            "-NoProfile",
            "-NonInteractive",
            "-ExecutionPolicy",
            "Bypass",
            "-Command",
            &script,
        ])
        .stdin(Stdio::null());
        match cmd.output() {
            Ok(output) if output.status.success() => {
                let text = String::from_utf8_lossy(&output.stdout);
                return Ok(text.trim_start_matches('\u{feff}').to_string());
            }
            Ok(output) => last = command_error("powershell", &output),
            Err(error) => last = format!("PowerShell indisponible ({error})"),
        }
    }

    Err(format!("Impossible de contacter GitHub : {last}"))
}

/// Télécharge un fichier depuis `url` vers `dest`, puis vérifie qu'il semble
/// valide (taille minimale et pas de page HTML d'erreur).
pub fn download_file(url: &str, dest: &Path) -> Result<(), String> {
    if let Some(parent) = dest.parent() {
        std::fs::create_dir_all(parent)
            .map_err(|e| format!("Impossible de créer {} : {e}", parent.display()))?;
    }
    let _ = std::fs::remove_file(dest);
    let dest_str = dest.to_string_lossy().to_string();
    let mut last = String::new();
    let mut ok = false;

    match hidden_command("curl")
        .args([
            "-fsSL",
            "--retry",
            "2",
            "--retry-delay",
            "1",
            "--connect-timeout",
            "15",
            "--max-time",
            "600",
            "-A",
            USER_AGENT,
            "-o",
            &dest_str,
            url,
        ])
        .stdin(Stdio::null())
        .output()
    {
        Ok(output) if output.status.success() => ok = true,
        Ok(output) => last = command_error("curl", &output),
        Err(error) => last = format!("curl indisponible ({error})"),
    }

    #[cfg(not(windows))]
    if !ok {
        match hidden_command("wget")
            .args([
                "-q",
                "-O",
                &dest_str,
                "--timeout=30",
                "--tries=2",
                "-U",
                USER_AGENT,
                url,
            ])
            .stdin(Stdio::null())
            .output()
        {
            Ok(output) if output.status.success() => ok = true,
            Ok(output) => last = command_error("wget", &output),
            Err(error) => last = format!("wget indisponible ({error})"),
        }
    }

    #[cfg(windows)]
    if !ok {
        let script = format!(
            "$ProgressPreference='SilentlyContinue'; [Net.ServicePointManager]::SecurityProtocol=[Net.SecurityProtocolType]::Tls12; Invoke-WebRequest -UseBasicParsing -Uri {} -OutFile {} -Headers @{{ 'User-Agent'={} }}",
            ps_quote(url),
            ps_quote(&dest_str),
            ps_quote(USER_AGENT)
        );
        let mut cmd = hidden_command("powershell");
        cmd.args([
            "-NoProfile",
            "-NonInteractive",
            "-ExecutionPolicy",
            "Bypass",
            "-Command",
            &script,
        ])
        .stdin(Stdio::null());
        match cmd.output() {
            Ok(output) if output.status.success() => ok = true,
            Ok(output) => last = command_error("powershell", &output),
            Err(error) => last = format!("PowerShell indisponible ({error})"),
        }
    }
    if !ok {
        let _ = std::fs::remove_file(dest);
        return Err(format!("Téléchargement impossible : {last}"));
    }
    verify_download(dest)
}

fn verify_download(dest: &Path) -> Result<(), String> {
    let metadata =
        std::fs::metadata(dest).map_err(|e| format!("Fichier téléchargé introuvable : {e}"))?;
    if metadata.len() < 10_000 {
        let _ = std::fs::remove_file(dest);
        return Err("Le fichier téléchargé est vide ou incomplet.".to_string());
    }
    let mut file =
        std::fs::File::open(dest).map_err(|e| format!("Fichier téléchargé illisible : {e}"))?;
    let mut head = [0u8; 64];
    let read = file.read(&mut head).unwrap_or(0);
    let text = String::from_utf8_lossy(&head[..read])
        .trim_start()
        .to_ascii_lowercase();
    if text.starts_with("<!doctype html") || text.starts_with("<html") {
        let _ = std::fs::remove_file(dest);
        return Err("Le serveur a renvoyé une page web au lieu du fichier.".to_string());
    }
    Ok(())
}

/// Ouvre une URL dans le navigateur par défaut.
pub fn open_url(url: &str) {
    #[cfg(windows)]
    {
        let _ = hidden_command("cmd")
            .args(["/C", "start", "", url])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn();
    }
    #[cfg(not(windows))]
    {
        let _ = Command::new("xdg-open")
            .arg(url)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn();
    }
}

/// Ouvre le dossier contenant `path` dans le gestionnaire de fichiers.
pub fn open_folder(path: &Path) {
    let folder = if path.is_dir() {
        path.to_path_buf()
    } else {
        path.parent()
            .map(Path::to_path_buf)
            .unwrap_or_else(|| path.to_path_buf())
    };
    #[cfg(windows)]
    {
        let _ = hidden_command("explorer").arg(&folder).spawn();
    }
    #[cfg(not(windows))]
    {
        let _ = Command::new("xdg-open")
            .arg(&folder)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn();
    }
}

/// Installe la mise à jour téléchargée. Pour les cibles automatiques, un
/// petit script attend la fermeture d'AirCast PC, installe la nouvelle
/// version puis la relance : l'appelant doit ensuite quitter le processus.
pub fn install(
    target: &InstallTarget,
    downloaded: &Path,
    _release: &ReleaseInfo,
) -> Result<InstallOutcome, String> {
    match target {
        InstallTarget::WindowsSetup => {
            #[cfg(windows)]
            {
                let exe = std::env::current_exe().map_err(|e| e.to_string())?;
                let script = format!(
                    "$p = Start-Process -FilePath {setup} -ArgumentList '/S' -Wait -PassThru; if ($p.ExitCode -eq 0) {{ Start-Sleep -Milliseconds 400; Start-Process -FilePath {exe} }} else {{ Start-Process -FilePath {setup} }}",
                    setup = ps_quote(&downloaded.to_string_lossy()),
                    exe = ps_quote(&exe.to_string_lossy())
                );
                spawn_windows_helper(&script)?;
                Ok(InstallOutcome::Restarting)
            }
            #[cfg(not(windows))]
            {
                Err("Installation Windows impossible sur cette plateforme.".to_string())
            }
        }
        InstallTarget::WindowsPortable => {
            #[cfg(windows)]
            {
                let exe = std::env::current_exe().map_err(|e| e.to_string())?;
                let script = format!(
                    "$ok = $false; try {{ Copy-Item -LiteralPath {new} -Destination {exe} -Force -ErrorAction Stop; $ok = $true }} catch {{}}; if ($ok) {{ Start-Process -FilePath {exe} }} else {{ Start-Process -FilePath {new} }}",
                    new = ps_quote(&downloaded.to_string_lossy()),
                    exe = ps_quote(&exe.to_string_lossy())
                );
                spawn_windows_helper(&script)?;
                Ok(InstallOutcome::Restarting)
            }
            #[cfg(not(windows))]
            {
                Err("Installation Windows impossible sur cette plateforme.".to_string())
            }
        }
        InstallTarget::AppImageSelf => {
            #[cfg(not(windows))]
            {
                use std::os::unix::fs::PermissionsExt;
                std::fs::set_permissions(downloaded, std::fs::Permissions::from_mode(0o755))
                    .map_err(|e| format!("Impossible de rendre le fichier exécutable : {e}"))?;
                let target_path = appimage_path().ok_or_else(|| {
                    "Chemin de l'AppImage en cours d'exécution introuvable.".to_string()
                })?;
                let new_q = shell_quote(&downloaded.to_string_lossy());
                let target_q = shell_quote(&target_path.to_string_lossy());
                let pid = std::process::id();
                let script = format!(
                    "while kill -0 {pid} 2>/dev/null; do sleep 0.2; done; if mv -f {new_q} {target_q} 2>/dev/null; then chmod +x {target_q}; nohup {target_q} >/dev/null 2>&1 & else chmod +x {new_q}; nohup {new_q} >/dev/null 2>&1 & fi"
                );
                Command::new("sh")
                    .arg("-c")
                    .arg(script)
                    .stdin(Stdio::null())
                    .stdout(Stdio::null())
                    .stderr(Stdio::null())
                    .spawn()
                    .map_err(|e| format!("Impossible de lancer la mise à jour : {e}"))?;
                Ok(InstallOutcome::Restarting)
            }
            #[cfg(windows)]
            {
                Err("Mise à jour AppImage impossible sous Windows.".to_string())
            }
        }
        InstallTarget::LinuxDownload { kind } => Ok(InstallOutcome::Manual {
            instructions: manual_instructions(*kind, downloaded),
        }),
    }
}

#[cfg(windows)]
fn spawn_windows_helper(action: &str) -> Result<(), String> {
    let pid = std::process::id();
    let script = format!(
        "$ErrorActionPreference='SilentlyContinue'; $p = Get-Process -Id {pid} -ErrorAction SilentlyContinue; if ($p) {{ $p.WaitForExit() }}; {action}"
    );
    let mut cmd = hidden_command("powershell");
    cmd.args([
        "-NoProfile",
        "-NonInteractive",
        "-ExecutionPolicy",
        "Bypass",
        "-WindowStyle",
        "Hidden",
        "-Command",
        &script,
    ])
    .stdin(Stdio::null())
    .stdout(Stdio::null())
    .stderr(Stdio::null());
    cmd.spawn()
        .map(|_| ())
        .map_err(|e| format!("Impossible de lancer l'installation : {e}"))
}

#[cfg_attr(windows, allow(dead_code))]
fn manual_instructions(kind: LinuxPackageKind, path: &Path) -> String {
    let file = path.display();
    match kind {
        LinuxPackageKind::Deb => format!(
            "Pour installer la mise à jour, ouvrez le fichier avec votre gestionnaire de logiciels ou exécutez :\n\nsudo apt install \"{file}\""
        ),
        LinuxPackageKind::Rpm => format!(
            "Pour installer la mise à jour, ouvrez le fichier avec votre gestionnaire de logiciels ou exécutez :\n\nsudo dnf install \"{file}\""
        ),
        LinuxPackageKind::AppImage => format!(
            "Rendez le fichier exécutable puis lancez-le :\n\nchmod +x \"{file}\"\n\"{file}\""
        ),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_versions() {
        assert_eq!(parse_version("v1.2.3"), Some((1, 2, 3)));
        assert_eq!(parse_version(" 1.0.0 "), Some((1, 0, 0)));
        assert_eq!(parse_version("2.1"), Some((2, 1, 0)));
        assert_eq!(parse_version("v2.1.0-rc1"), Some((2, 1, 0)));
        assert_eq!(parse_version(""), None);
        assert_eq!(parse_version("abc"), None);
        assert!(parse_version("1.2.3") > parse_version("1.0.0"));
    }

    #[test]
    fn parses_release_json() {
        let json = r#"{
            "tag_name": "v1.1.0",
            "name": "AirCast PC 1.1.0",
            "body": "Corrections et mises à jour",
            "html_url": "https://github.com/Becklig/aircast-pc/releases/tag/v1.1.0",
            "assets": [
                {"name": "AirCast-PC-1.1.0-Windows-x64-Setup.exe", "browser_download_url": "https://example.test/setup.exe"},
                {"name": "aircast-pc_1.1.0_amd64.deb", "browser_download_url": "https://example.test/app.deb"}
            ]
        }"#;
        let release = parse_release(json).unwrap();
        assert_eq!(release.version, "1.1.0");
        assert_eq!(release.notes, "Corrections et mises à jour");
        assert_eq!(release.assets.len(), 2);
        assert_eq!(
            find_asset(&release, "-Windows-x64-Setup.exe").unwrap().url,
            "https://example.test/setup.exe"
        );
        assert_eq!(
            find_asset(&release, "_amd64.deb").unwrap().name,
            "aircast-pc_1.1.0_amd64.deb"
        );
        assert!(find_asset(&release, ".x86_64.rpm").is_err());
    }

    #[test]
    fn reports_github_error_message() {
        let json = r#"{"message": "API rate limit exceeded"}"#;
        let error = parse_release(json).unwrap_err();
        assert!(error.contains("API rate limit exceeded"));
    }

    #[test]
    fn rejects_tiny_or_html_downloads() {
        let dir = std::env::temp_dir().join(format!("aircast-update-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let small = dir.join("small.bin");
        std::fs::write(&small, b"abc").unwrap();
        assert!(verify_download(&small).is_err());
        assert!(!small.exists());

        let html = dir.join("page.html");
        let mut content = b"<!DOCTYPE html><html>".to_vec();
        content.resize(20_000, b' ');
        std::fs::write(&html, content).unwrap();
        assert!(verify_download(&html).is_err());
        assert!(!html.exists());

        let good = dir.join("good.bin");
        std::fs::write(&good, vec![0x4du8; 20_000]).unwrap();
        assert!(verify_download(&good).is_ok());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
