//! Capture d'écran (via xcap) et encodage JPEG des trames.

use image::codecs::jpeg::JpegEncoder;
use image::imageops::FilterType;
use image::RgbaImage;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};
use xcap::Monitor;

/// Infos d'un écran, copiables et affichables dans l'interface.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MonitorInfo {
    pub id: u32,
    pub name: String,
    pub width: u32,
    pub height: u32,
    pub primary: bool,
}

#[derive(Debug, Clone)]
pub struct CaptureConfig {
    /// Identifiant xcap de l'écran à partager (`None` = écran principal).
    pub monitor_id: Option<u32>,
    pub fps: u32,
    pub quality: u8,
    /// Largeur maximale d'envoi (0 = résolution d'origine).
    pub max_width: u32,
}

#[derive(Debug, Clone, PartialEq)]
pub enum CaptureState {
    Starting,
    Running { width: u32, height: u32 },
    Error(String),
    Stopped,
}

#[derive(Debug, Clone)]
pub struct CaptureStatus {
    pub state: CaptureState,
    pub fps: f32,
    pub kbps: f32,
    pub frames: u64,
}

impl Default for CaptureStatus {
    fn default() -> Self {
        Self {
            state: CaptureState::Starting,
            fps: 0.0,
            kbps: 0.0,
            frames: 0,
        }
    }
}

/// Liste les écrans disponibles.
pub fn list_monitors() -> Result<Vec<MonitorInfo>, String> {
    let monitors =
        Monitor::all().map_err(|e| format!("Impossible de détecter les écrans : {e}"))?;
    let mut infos = Vec::new();
    for (index, monitor) in monitors.iter().enumerate() {
        let Ok(width) = monitor.width() else { continue };
        let Ok(height) = monitor.height() else {
            continue;
        };
        let name = monitor
            .friendly_name()
            .or_else(|_| monitor.name())
            .unwrap_or_else(|_| format!("Écran {}", index + 1));
        infos.push(MonitorInfo {
            id: monitor.id().unwrap_or(index as u32),
            name,
            width,
            height,
            primary: monitor.is_primary().unwrap_or(index == 0),
        });
    }
    if infos.is_empty() {
        return Err("Aucun écran détecté.".to_string());
    }
    if !infos.iter().any(|m| m.primary) {
        infos[0].primary = true;
    }
    Ok(infos)
}

fn monitor_label(info: &MonitorInfo) -> String {
    format!("{} — {}×{}", info.name, info.width, info.height)
}

impl MonitorInfo {
    pub fn label(&self) -> String {
        monitor_label(self)
    }
}

/// Encode une image RGBA en JPEG, en la redimensionnant si elle dépasse
/// `max_width`. Renvoie `(jpeg, largeur, hauteur)`.
pub fn encode_rgba_jpeg(
    raw: Vec<u8>,
    src_width: u32,
    src_height: u32,
    max_width: u32,
    quality: u8,
) -> Result<(Vec<u8>, u32, u32), String> {
    if src_width == 0 || src_height == 0 {
        return Err("dimensions d'image invalides".to_string());
    }
    let expected = src_width as usize * src_height as usize * 4;
    if raw.len() != expected {
        return Err("trame RGBA invalide".to_string());
    }
    let image = RgbaImage::from_raw(src_width, src_height, raw)
        .ok_or_else(|| "trame RGBA invalide".to_string())?;
    let image = if max_width > 0 && src_width > max_width {
        let new_height = ((src_height as f64) * (max_width as f64) / (src_width as f64))
            .round()
            .max(1.0) as u32;
        image::imageops::resize(&image, max_width, new_height.max(1), FilterType::Triangle)
    } else {
        image
    };
    let (width, height) = image.dimensions();
    let mut jpeg = Vec::with_capacity((width as usize * height as usize) / 8);
    let mut encoder = JpegEncoder::new_with_quality(&mut jpeg, quality.clamp(20, 95));
    // `encode_image` lit directement les canaux RGB d'une image RGBA (l'alpha
    // est ignoré), ce qui évite une conversion intermédiaire coûteuse.
    encoder
        .encode_image(&image)
        .map_err(|e| format!("Erreur d'encodage JPEG : {e}"))?;
    Ok((jpeg, width, height))
}

/// Outil de diagnostic : capture l'écran principal et l'enregistre en PNG.
pub fn probe_screenshot(path: &str) -> Result<String, String> {
    let monitors =
        Monitor::all().map_err(|e| format!("Impossible de détecter les écrans : {e}"))?;
    let monitor = monitors
        .iter()
        .find(|m| m.is_primary().unwrap_or(false))
        .or_else(|| monitors.first())
        .ok_or_else(|| "Aucun écran détecté.".to_string())?;
    let image = monitor
        .capture_image()
        .map_err(|e| format!("Échec de la capture : {e}"))?;
    image
        .save(path)
        .map_err(|e| format!("Impossible d'enregistrer {path} : {e}"))?;
    Ok(format!("{}×{}", image.width(), image.height()))
}

fn set_status(
    status: &Mutex<CaptureStatus>,
    state: CaptureState,
    fps: f32,
    kbps: f32,
    frames: u64,
) {
    let mut guard = status.lock().unwrap_or_else(|e| e.into_inner());
    guard.state = state;
    guard.fps = fps;
    guard.kbps = kbps;
    guard.frames = frames;
}

/// Démarre la boucle de capture dans un thread dédié.
///
/// `on_frame(seq, largeur, hauteur, jpeg)` est appelé pour chaque nouvelle
/// image encodée. Le thread s'arrête quand `stop` passe à `true`.
pub fn spawn_capture<F>(
    config: CaptureConfig,
    stop: Arc<AtomicBool>,
    status: Arc<Mutex<CaptureStatus>>,
    on_frame: F,
) -> JoinHandle<()>
where
    F: Fn(u64, u32, u32, Vec<u8>) + Send + 'static,
{
    thread::Builder::new()
        .name("aircast-capture".to_string())
        .spawn(move || {
            set_status(&status, CaptureState::Starting, 0.0, 0.0, 0);
            if let Err(error) = capture_loop(&config, &stop, &status, &on_frame) {
                if stop.load(Ordering::Relaxed) {
                    let frames = status.lock().unwrap_or_else(|e| e.into_inner()).frames;
                    set_status(&status, CaptureState::Stopped, 0.0, 0.0, frames);
                } else {
                    let frames = status.lock().unwrap_or_else(|e| e.into_inner()).frames;
                    set_status(&status, CaptureState::Error(error), 0.0, 0.0, frames);
                }
            }
        })
        .expect("impossible de démarrer le thread de capture")
}

fn capture_loop<F>(
    config: &CaptureConfig,
    stop: &AtomicBool,
    status: &Mutex<CaptureStatus>,
    on_frame: &F,
) -> Result<(), String>
where
    F: Fn(u64, u32, u32, Vec<u8>),
{
    let monitors =
        Monitor::all().map_err(|e| format!("Impossible de détecter les écrans : {e}"))?;
    let monitor = config
        .monitor_id
        .and_then(|id| monitors.iter().find(|m| m.id().ok() == Some(id)).cloned())
        .or_else(|| {
            monitors
                .iter()
                .find(|m| m.is_primary().unwrap_or(false))
                .cloned()
        })
        .or_else(|| monitors.first().cloned())
        .ok_or_else(|| "Aucun écran détecté.".to_string())?;

    let (recorder, frames) = monitor
        .video_recorder()
        .map_err(|e| format!("Capture vidéo indisponible : {e}"))?;
    recorder
        .start()
        .map_err(|e| format!("Impossible de démarrer la capture : {e}"))?;

    let fps = config.fps.clamp(1, 30);
    let min_interval = Duration::from_secs_f64(1.0 / fps as f64);
    let mut last_encode: Option<Instant> = None;
    let mut last_hash: Option<u64> = None;
    let mut seq: u64 = 0;
    let mut window_start = Instant::now();
    let mut window_frames: u64 = 0;
    let mut window_bytes: u64 = 0;
    let mut total_frames: u64 = 0;

    let result: Result<(), String> = (|| {
        loop {
            if stop.load(Ordering::Relaxed) {
                break Ok(());
            }
            let frame = match frames.recv_timeout(Duration::from_millis(150)) {
                Ok(frame) => frame,
                Err(std::sync::mpsc::RecvTimeoutError::Timeout) => continue,
                Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => {
                    if stop.load(Ordering::Relaxed) {
                        break Ok(());
                    }
                    break Err("La capture vidéo s'est interrompue.".to_string());
                }
            };

            if let Some(previous) = last_encode {
                if previous.elapsed() < min_interval {
                    continue;
                }
            }
            if frame.width == 0 || frame.height == 0 {
                continue;
            }
            // Les trames HDR n'exposent pas de tampon RGBA exploitable ici.
            let expected = frame.width as usize * frame.height as usize * 4;
            if frame.raw.len() != expected {
                continue;
            }

            // Écran statique : on ne renvoie pas d'image identique.
            let hash = xxhash_rust::xxh3::xxh3_64(&frame.raw);
            if last_hash == Some(hash) {
                continue;
            }

            let encode_started = Instant::now();
            let (jpeg, width, height) = encode_rgba_jpeg(
                frame.raw,
                frame.width,
                frame.height,
                config.max_width,
                config.quality,
            )?;
            last_encode = Some(encode_started);
            last_hash = Some(hash);
            seq += 1;
            total_frames += 1;

            let len = jpeg.len() as u64;
            window_frames += 1;
            window_bytes += len;
            on_frame(seq, width, height, jpeg);

            let elapsed = window_start.elapsed();
            if elapsed >= Duration::from_secs(1) {
                let secs = elapsed.as_secs_f32();
                let fps_now = window_frames as f32 / secs;
                let kbps = window_bytes as f32 * 8.0 / 1000.0 / secs;
                set_status(
                    status,
                    CaptureState::Running { width, height },
                    fps_now,
                    kbps,
                    total_frames,
                );
                window_start = Instant::now();
                window_frames = 0;
                window_bytes = 0;
            } else if total_frames == 1 {
                set_status(
                    status,
                    CaptureState::Running { width, height },
                    0.0,
                    0.0,
                    total_frames,
                );
            }
        }
    })();

    let _ = recorder.stop();
    result
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_rgba(width: u32, height: u32) -> Vec<u8> {
        let mut data = Vec::with_capacity((width * height * 4) as usize);
        for y in 0..height {
            for x in 0..width {
                data.extend_from_slice(&[
                    (x * 255 / width.max(1)) as u8,
                    (y * 255 / height.max(1)) as u8,
                    128,
                    255,
                ]);
            }
        }
        data
    }

    #[test]
    fn encodes_jpeg_at_original_size() {
        let raw = sample_rgba(64, 48);
        let (jpeg, w, h) = encode_rgba_jpeg(raw, 64, 48, 0, 70).unwrap();
        assert_eq!((w, h), (64, 48));
        assert!(jpeg.starts_with(&[0xFF, 0xD8]));
        assert!(jpeg.ends_with(&[0xFF, 0xD9]));
        let decoded = image::load_from_memory_with_format(&jpeg, image::ImageFormat::Jpeg).unwrap();
        assert_eq!((decoded.width(), decoded.height()), (64, 48));
    }

    #[test]
    fn downscales_to_max_width_keeping_aspect_ratio() {
        let raw = sample_rgba(200, 100);
        let (jpeg, w, h) = encode_rgba_jpeg(raw, 200, 100, 100, 60).unwrap();
        assert_eq!((w, h), (100, 50));
        let decoded = image::load_from_memory_with_format(&jpeg, image::ImageFormat::Jpeg).unwrap();
        assert_eq!((decoded.width(), decoded.height()), (100, 50));
    }

    #[test]
    fn rejects_invalid_input() {
        assert!(encode_rgba_jpeg(vec![0; 10], 4, 4, 0, 70).is_err());
        assert!(encode_rgba_jpeg(vec![], 0, 0, 0, 70).is_err());
    }

    #[test]
    fn monitor_label_contains_resolution() {
        let info = MonitorInfo {
            id: 1,
            name: "HDMI-1".into(),
            width: 1920,
            height: 1080,
            primary: true,
        };
        assert_eq!(info.label(), "HDMI-1 — 1920×1080");
    }
}
