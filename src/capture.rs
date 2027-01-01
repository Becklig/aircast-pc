//! Capture d'écran ou de fenêtre (via xcap) et encodage JPEG des trames.

use crate::cursor::CursorOverlay;
use fast_image_resize::images::{Image, ImageRef};
use fast_image_resize::{FilterType as ResizeFilter, PixelType, ResizeAlg, ResizeOptions, Resizer};
use jpeg_encoder::{ColorType, Encoder as JpegEncoder};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};
use xcap::{Monitor, Window};

/// Infos d'un écran, copiables et affichables dans l'interface.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MonitorInfo {
    pub id: u32,
    pub name: String,
    pub width: u32,
    pub height: u32,
    pub primary: bool,
}

/// Infos d'une fenêtre partageable (application).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WindowInfo {
    pub id: u32,
    pub title: String,
    pub app_name: String,
    pub width: u32,
    pub height: u32,
}

impl WindowInfo {
    pub fn label(&self) -> String {
        let title = self.title.trim();
        let app = self.app_name.trim();
        let text = if !title.is_empty() && !app.is_empty() && !title.eq_ignore_ascii_case(app) {
            format!("{title} — {app}")
        } else if !title.is_empty() {
            title.to_string()
        } else if !app.is_empty() {
            app.to_string()
        } else {
            format!("Fenêtre {}", self.id)
        };
        truncate_chars(&text, 64)
    }
}

fn truncate_chars(text: &str, max_chars: usize) -> String {
    if text.chars().count() <= max_chars {
        text.to_string()
    } else {
        let mut result: String = text.chars().take(max_chars.saturating_sub(1)).collect();
        result.push('…');
        result
    }
}

#[derive(Debug, Clone)]
pub struct CaptureConfig {
    /// Identifiant xcap de l'écran à partager (`None` = écran principal).
    pub monitor_id: Option<u32>,
    /// Si renseigné, partage cette fenêtre au lieu de l'écran.
    pub window_id: Option<u32>,
    pub fps: u32,
    pub quality: u8,
    /// Largeur maximale d'envoi (0 = résolution d'origine).
    pub max_width: u32,
    /// Incruster le curseur de la souris dans les images.
    pub show_cursor: bool,
}

#[derive(Debug, Clone, PartialEq)]
pub enum CaptureState {
    Starting,
    Running { width: u32, height: u32 },
    Error(String),
    Stopped,
}

/// Zone capturée en coordonnées écran (coin supérieur gauche, dimensions).
/// Sert à convertir les coordonnées normalisées du contrôle à distance.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CaptureBounds {
    pub x: i32,
    pub y: i32,
    pub width: u32,
    pub height: u32,
}

impl CaptureBounds {
    /// Convertit une position normalisée (0..=65535) en pixels écran.
    pub fn map_normalized(&self, nx: u16, ny: u16) -> (i32, i32) {
        (
            map_axis(nx, self.x, self.width),
            map_axis(ny, self.y, self.height),
        )
    }
}

fn map_axis(normalized: u16, start: i32, len: u32) -> i32 {
    if len <= 1 {
        return start;
    }
    let offset = (normalized as i64 * (len as i64 - 1) + 32_767) / 65_535;
    start.saturating_add(offset as i32)
}

#[derive(Debug, Clone)]
pub struct CaptureStatus {
    pub state: CaptureState,
    pub fps: f32,
    pub kbps: f32,
    pub frames: u64,
    /// Dernière zone capturée connue (origine et taille source).
    pub bounds: Option<CaptureBounds>,
}

impl Default for CaptureStatus {
    fn default() -> Self {
        Self {
            state: CaptureState::Starting,
            fps: 0.0,
            kbps: 0.0,
            frames: 0,
            bounds: None,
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

/// Liste les fenêtres partageables (applications ouvertes).
pub fn list_windows() -> Result<Vec<WindowInfo>, String> {
    let windows = Window::all().map_err(|e| format!("Impossible de lister les fenêtres : {e}"))?;
    let own_pid = std::process::id();
    let mut infos = Vec::new();
    for window in &windows {
        let width = window.width().unwrap_or(0);
        let height = window.height().unwrap_or(0);
        if width == 0 || height == 0 {
            continue;
        }
        if window.pid().ok() == Some(own_pid) {
            continue;
        }
        let title = window.title().unwrap_or_default();
        let app_name = window.app_name().unwrap_or_default();
        if title.trim().is_empty() && app_name.trim().is_empty() {
            continue;
        }
        let Ok(id) = window.id() else { continue };
        infos.push(WindowInfo {
            id,
            title,
            app_name,
            width,
            height,
        });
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
///
/// Le redimensionnement (SIMD, `fast_image_resize`) et l'encodage JPEG
/// (`jpeg-encoder`, AVX2 quand disponible) sont environ cinq fois plus rapides
/// que le pipeline générique d'`image`, ce qui permet d'atteindre la cadence
/// demandée sur un écran 1080p.
pub fn encode_rgba_jpeg(
    raw: &[u8],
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
    let (width, height) = if max_width > 0 && src_width > max_width {
        let new_height = ((src_height as f64) * (max_width as f64) / (src_width as f64))
            .round()
            .max(1.0) as u32;
        (max_width, new_height)
    } else {
        (src_width, src_height)
    };
    if width > u16::MAX as u32 || height > u16::MAX as u32 {
        return Err("dimensions d'image trop grandes".to_string());
    }

    let mut jpeg = Vec::with_capacity((width as usize * height as usize) / 5);
    let encoder = JpegEncoder::new(&mut jpeg, quality.clamp(20, 95));
    if (width, height) == (src_width, src_height) {
        encoder
            .encode(raw, width as u16, height as u16, ColorType::Rgba)
            .map_err(|e| format!("Erreur d'encodage JPEG : {e}"))?;
    } else {
        let src = ImageRef::new(src_width, src_height, raw, PixelType::U8x4)
            .map_err(|e| format!("Erreur de redimensionnement : {e}"))?;
        let mut dst = Image::new(width, height, PixelType::U8x4);
        let mut resizer = Resizer::new();
        let options = ResizeOptions::new()
            .resize_alg(ResizeAlg::Convolution(ResizeFilter::CatmullRom))
            .use_alpha(false);
        resizer
            .resize(&src, &mut dst, &options)
            .map_err(|e| format!("Erreur de redimensionnement : {e}"))?;
        encoder
            .encode(dst.buffer(), width as u16, height as u16, ColorType::Rgba)
            .map_err(|e| format!("Erreur d'encodage JPEG : {e}"))?;
    }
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

/// Facteur de tolérance sur l'intervalle minimal entre deux images.
///
/// Les horloges de capture (PipeWire, DXGI) livrent leurs images avec une
/// légère gigue autour de la cadence réelle. Sans tolérance, une image arrivée
/// 1 ms trop tôt était jetée, ce qui divisait la cadence par deux. On accepte
/// donc une image dès qu'elle est à 75 % de l'intervalle cible.
const FPS_GATE_TOLERANCE: f64 = 0.75;

struct FramePipeline<'a, F>
where
    F: Fn(u64, u32, u32, Vec<u8>),
{
    config: &'a CaptureConfig,
    status: &'a Mutex<CaptureStatus>,
    on_frame: &'a F,
    overlay: Option<CursorOverlay>,
    last_hash: Option<u64>,
    seq: u64,
    window_start: Instant,
    window_frames: u64,
    window_bytes: u64,
    total_frames: u64,
    running_size: Option<(u32, u32)>,
    last_bounds: Option<CaptureBounds>,
    first_announced: bool,
}

impl<'a, F> FramePipeline<'a, F>
where
    F: Fn(u64, u32, u32, Vec<u8>),
{
    fn new(config: &'a CaptureConfig, status: &'a Mutex<CaptureStatus>, on_frame: &'a F) -> Self {
        let overlay = if config.show_cursor {
            Some(CursorOverlay::new())
        } else {
            None
        };
        Self {
            config,
            status,
            on_frame,
            overlay,
            last_hash: None,
            seq: 0,
            window_start: Instant::now(),
            window_frames: 0,
            window_bytes: 0,
            total_frames: 0,
            running_size: None,
            last_bounds: None,
            first_announced: false,
        }
    }

    fn process(
        &mut self,
        raw: &mut [u8],
        width: u32,
        height: u32,
        origin: (i32, i32),
    ) -> Result<(), String> {
        if width == 0 || height == 0 {
            self.update_stats();
            return Ok(());
        }
        let expected = width as usize * height as usize * 4;
        if raw.len() != expected {
            self.update_stats();
            return Ok(());
        }
        let bounds = CaptureBounds {
            x: origin.0,
            y: origin.1,
            width,
            height,
        };
        if self.last_bounds != Some(bounds) {
            self.last_bounds = Some(bounds);
            let mut guard = self.status.lock().unwrap_or_else(|e| e.into_inner());
            guard.bounds = Some(bounds);
        }
        if let Some(overlay) = self.overlay.as_mut() {
            overlay.composite(raw, width, height, origin);
        }
        // Écran statique : on ne renvoie pas d'image identique.
        let hash = xxhash_rust::xxh3::xxh3_64(raw);
        if self.last_hash == Some(hash) {
            self.update_stats();
            return Ok(());
        }
        let (jpeg, out_width, out_height) = encode_rgba_jpeg(
            raw,
            width,
            height,
            self.config.max_width,
            self.config.quality,
        )?;
        self.last_hash = Some(hash);
        self.seq += 1;
        self.total_frames += 1;
        self.running_size = Some((out_width, out_height));

        let len = jpeg.len() as u64;
        self.window_frames += 1;
        self.window_bytes += len;
        (self.on_frame)(self.seq, out_width, out_height, jpeg);
        self.update_stats();
        Ok(())
    }

    /// Met à jour les statistiques (images/s, débit) au moins une fois par
    /// seconde, même si aucune nouvelle image n'a été produite.
    fn update_stats(&mut self) {
        let elapsed = self.window_start.elapsed();
        if elapsed >= Duration::from_secs(1) {
            let secs = elapsed.as_secs_f32();
            let fps_now = self.window_frames as f32 / secs;
            let kbps = self.window_bytes as f32 * 8.0 / 1000.0 / secs;
            if let Some((width, height)) = self.running_size {
                set_status(
                    self.status,
                    CaptureState::Running { width, height },
                    fps_now,
                    kbps,
                    self.total_frames,
                );
            }
            self.window_start = Instant::now();
            self.window_frames = 0;
            self.window_bytes = 0;
            self.first_announced = true;
        } else if self.total_frames > 0 && !self.first_announced {
            if let Some((width, height)) = self.running_size {
                set_status(
                    self.status,
                    CaptureState::Running { width, height },
                    0.0,
                    0.0,
                    self.total_frames,
                );
                self.first_announced = true;
            }
        }
    }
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
    let fps = config.fps.clamp(1, 60);
    if let Some(window_id) = config.window_id {
        window_capture_loop(window_id, fps, config, stop, status, on_frame)
    } else {
        screen_capture_loop(fps, config, stop, status, on_frame)
    }
}

fn screen_capture_loop<F>(
    fps: u32,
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
    let origin = (monitor.x().unwrap_or(0), monitor.y().unwrap_or(0));

    // Sous Windows et macOS, on plafonne la capture à la cadence demandée et
    // on réutilise les tampons de trames pour éviter d'en allouer un nouveau
    // (plusieurs Mo) à chaque image. Sous Linux, la cadence est plafonnée par
    // la temporisation ci-dessous et le curseur est demandé au compositeur.
    #[cfg(any(target_os = "windows", target_os = "macos"))]
    let pool = xcap::FrameBufferPool::new(3);
    #[cfg(any(target_os = "windows", target_os = "macos"))]
    let options = xcap::VideoRecorderOptions::default()
        .fps(fps)
        .captures_cursor(config.show_cursor)
        .channel_capacity(1)
        .buffer_pool(pool.clone());
    #[cfg(not(any(target_os = "windows", target_os = "macos")))]
    let options = xcap::VideoRecorderOptions::default()
        .fps(fps)
        .captures_cursor(config.show_cursor);

    let (recorder, frames) = monitor
        .video_recorder_with_options(options)
        .map_err(|e| format!("Capture vidéo indisponible : {e}"))?;
    recorder
        .start()
        .map_err(|e| format!("Impossible de démarrer la capture : {e}"))?;

    // Rend un tampon de trame au pool quand la plateforme en gère un.
    #[cfg(any(target_os = "windows", target_os = "macos"))]
    let recycle = |raw: Vec<u8>| pool.recycle(raw);
    #[cfg(not(any(target_os = "windows", target_os = "macos")))]
    let recycle = |_raw: Vec<u8>| {};

    let min_interval = Duration::from_secs_f64(1.0 / fps as f64);
    let accept_interval = min_interval.mul_f64(FPS_GATE_TOLERANCE);
    let mut last_accepted: Option<Instant> = None;
    let mut pipeline = FramePipeline::new(config, status, on_frame);

    let result: Result<(), String> = (|| loop {
        if stop.load(Ordering::Relaxed) {
            break Ok(());
        }
        let frame = match frames.recv_timeout(Duration::from_millis(150)) {
            Ok(frame) => frame,
            Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {
                pipeline.update_stats();
                continue;
            }
            Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => {
                if stop.load(Ordering::Relaxed) {
                    break Ok(());
                }
                break Err("La capture vidéo s'est interrompue.".to_string());
            }
        };

        let now = Instant::now();
        if let Some(previous) = last_accepted {
            if now.duration_since(previous) < accept_interval {
                recycle(frame.raw);
                continue;
            }
        }
        last_accepted = Some(now);

        let mut raw = frame.raw;
        if let Err(error) = pipeline.process(&mut raw, frame.width, frame.height, origin) {
            recycle(raw);
            return Err(error);
        }
        recycle(raw);
    })();

    let _ = recorder.stop();
    result
}

fn window_capture_loop<F>(
    window_id: u32,
    fps: u32,
    config: &CaptureConfig,
    stop: &AtomicBool,
    status: &Mutex<CaptureStatus>,
    on_frame: &F,
) -> Result<(), String>
where
    F: Fn(u64, u32, u32, Vec<u8>),
{
    // Les captures d'image Wayland (ext-image-copy-capture) composent le
    // curseur lorsque ce drapeau global est activé.
    xcap::set_image_capture_cursors(config.show_cursor);

    let result = (|| {
        let windows =
            Window::all().map_err(|e| format!("Impossible de lister les fenêtres : {e}"))?;
        let window = windows
            .into_iter()
            .find(|window| window.id().ok() == Some(window_id))
            .ok_or_else(|| {
                "La fenêtre sélectionnée n'est plus disponible. Choisissez une autre fenêtre."
                    .to_string()
            })?;

        let interval = Duration::from_secs_f64(1.0 / fps as f64);
        let mut pipeline = FramePipeline::new(config, status, on_frame);
        loop {
            if stop.load(Ordering::Relaxed) {
                break Ok(());
            }
            let cycle_start = Instant::now();
            let image = window.capture_image().map_err(|e| {
                format!(
                    "Capture de la fenêtre impossible : {e}. Sous Linux Wayland, le compositeur doit autoriser la capture de fenêtres ; partagez plutôt l'écran si le problème persiste."
                )
            })?;
            let (width, height) = image.dimensions();
            let mut raw = image.into_raw();
            let origin = (window.x().unwrap_or(0), window.y().unwrap_or(0));
            pipeline.process(&mut raw, width, height, origin)?;

            let elapsed = cycle_start.elapsed();
            if elapsed < interval {
                thread::sleep(interval - elapsed);
            }
        }
    })();

    xcap::set_image_capture_cursors(false);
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
        let (jpeg, w, h) = encode_rgba_jpeg(&raw, 64, 48, 0, 70).unwrap();
        assert_eq!((w, h), (64, 48));
        assert!(jpeg.starts_with(&[0xFF, 0xD8]));
        assert!(jpeg.ends_with(&[0xFF, 0xD9]));
        let decoded = image::load_from_memory_with_format(&jpeg, image::ImageFormat::Jpeg).unwrap();
        assert_eq!((decoded.width(), decoded.height()), (64, 48));
    }

    #[test]
    fn downscales_to_max_width_keeping_aspect_ratio() {
        let raw = sample_rgba(200, 100);
        let (jpeg, w, h) = encode_rgba_jpeg(&raw, 200, 100, 100, 60).unwrap();
        assert_eq!((w, h), (100, 50));
        let decoded = image::load_from_memory_with_format(&jpeg, image::ImageFormat::Jpeg).unwrap();
        assert_eq!((decoded.width(), decoded.height()), (100, 50));
    }

    #[test]
    fn rejects_invalid_input() {
        assert!(encode_rgba_jpeg(&[0; 10], 4, 4, 0, 70).is_err());
        assert!(encode_rgba_jpeg(&[], 0, 0, 0, 70).is_err());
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

    #[test]
    fn window_label_prefers_title_and_app() {
        let info = WindowInfo {
            id: 7,
            title: "Document".into(),
            app_name: "LibreOffice".into(),
            width: 800,
            height: 600,
        };
        assert_eq!(info.label(), "Document — LibreOffice");
        let same = WindowInfo {
            id: 8,
            title: "firefox".into(),
            app_name: "firefox".into(),
            width: 800,
            height: 600,
        };
        assert_eq!(same.label(), "firefox");
        let long = WindowInfo {
            id: 9,
            title: "x".repeat(100),
            app_name: String::new(),
            width: 800,
            height: 600,
        };
        assert!(long.label().chars().count() <= 64);
    }

    #[test]
    fn pipeline_skips_identical_frames_and_counts_new_ones() {
        let config = CaptureConfig {
            monitor_id: None,
            window_id: None,
            fps: 30,
            quality: 70,
            max_width: 0,
            show_cursor: false,
        };
        let status = Mutex::new(CaptureStatus::default());
        let frames = Mutex::new(Vec::<u64>::new());
        let on_frame = |seq: u64, _w: u32, _h: u32, _jpeg: Vec<u8>| {
            frames.lock().unwrap().push(seq);
        };
        let mut pipeline = FramePipeline::new(&config, &status, &on_frame);
        let mut first = sample_rgba(32, 24);
        pipeline.process(&mut first, 32, 24, (0, 0)).unwrap();
        pipeline.process(&mut first, 32, 24, (0, 0)).unwrap();
        let mut second = sample_rgba(32, 24);
        second[0] = second[0].wrapping_add(120);
        pipeline.process(&mut second, 32, 24, (0, 0)).unwrap();
        assert_eq!(*frames.lock().unwrap(), vec![1, 2]);
        // Le compteur de statut n'est rafraîchi qu'une fois par seconde.
        assert_eq!(status.lock().unwrap().frames, 1);
        // Une taille incohérente est ignorée sans erreur.
        let mut bad = vec![0u8; 10];
        pipeline.process(&mut bad, 32, 24, (0, 0)).unwrap();
    }

    #[test]
    fn bounds_map_normalized_coordinates_to_screen_pixels() {
        let bounds = CaptureBounds {
            x: -1920,
            y: 100,
            width: 1920,
            height: 1080,
        };
        assert_eq!(bounds.map_normalized(0, 0), (-1920, 100));
        assert_eq!(bounds.map_normalized(65_535, 65_535), (-1, 1179));
        assert_eq!(bounds.map_normalized(32_768, 32_768), (-960, 640));
        let single = CaptureBounds {
            x: 10,
            y: 20,
            width: 1,
            height: 0,
        };
        assert_eq!(single.map_normalized(65_535, 65_535), (10, 20));
    }

    #[test]
    fn pipeline_publishes_capture_bounds_even_for_unchanged_frames() {
        let config = CaptureConfig {
            monitor_id: None,
            window_id: None,
            fps: 30,
            quality: 70,
            max_width: 0,
            show_cursor: false,
        };
        let status = Mutex::new(CaptureStatus::default());
        let frames = Mutex::new(Vec::<u64>::new());
        let on_frame = |seq: u64, _w: u32, _h: u32, _jpeg: Vec<u8>| {
            frames.lock().unwrap().push(seq);
        };
        let mut pipeline = FramePipeline::new(&config, &status, &on_frame);
        let mut raw = sample_rgba(16, 8);
        pipeline.process(&mut raw, 16, 8, (100, 40)).unwrap();
        assert_eq!(
            status.lock().unwrap().bounds,
            Some(CaptureBounds {
                x: 100,
                y: 40,
                width: 16,
                height: 8
            })
        );
        // L'image ne change pas mais la fenêtre s'est déplacée : la zone est
        // mise à jour pour que le contrôle à distance reste aligné.
        pipeline.process(&mut raw, 16, 8, (250, 60)).unwrap();
        assert_eq!(
            status.lock().unwrap().bounds,
            Some(CaptureBounds {
                x: 250,
                y: 60,
                width: 16,
                height: 8
            })
        );
        assert_eq!(*frames.lock().unwrap(), vec![1]);
    }
}
