//! Interface graphique (egui / eframe) d'AirCast PC.

use crate::capture::{
    self, CaptureConfig, CaptureState, CaptureStatus, MonitorInfo, WindowInfo,
};
use crate::discovery::{self, DiscoveredHost, DiscoveryHandle};
use crate::host::{start_host, HostConfig, HostHandle};
use crate::net;
use crate::protocol::{self, display_code, format_code, parse_code, random_code};
use crate::update::{self, CheckOutcome, InstallOutcome, ReleaseInfo, UpdateMsg};
use crate::viewer::{connect_viewer, resolve_address, ViewerEvent, ViewerHandle};
use eframe::egui::{
    self, Align, Color32, CornerRadius, FontId, Frame, Layout, Margin, RichText, Stroke, Vec2,
};
use std::path::PathBuf;
use std::sync::mpsc::Receiver;
use std::time::{Duration, Instant};

const BG: Color32 = Color32::from_rgb(10, 14, 26);
const HEADER_BG: Color32 = Color32::from_rgb(13, 19, 35);
const CARD: Color32 = Color32::from_rgb(19, 26, 44);
const CARD_SOFT: Color32 = Color32::from_rgb(28, 37, 60);
const FIELD_BG: Color32 = Color32::from_rgb(11, 17, 32);
const BORDER: Color32 = Color32::from_rgb(42, 54, 82);
const TEXT: Color32 = Color32::from_rgb(233, 238, 248);
const MUTED: Color32 = Color32::from_rgb(147, 160, 184);
const ACCENT: Color32 = Color32::from_rgb(79, 140, 255);
const ACCENT_SOFT: Color32 = Color32::from_rgb(34, 52, 92);
const SUCCESS: Color32 = Color32::from_rgb(56, 211, 159);
const DANGER: Color32 = Color32::from_rgb(255, 107, 107);
const DANGER_BG: Color32 = Color32::from_rgb(52, 24, 34);
const DANGER_BORDER: Color32 = Color32::from_rgb(130, 58, 70);
const WARNING: Color32 = Color32::from_rgb(255, 180, 84);

const MAX_WIDTH_OPTIONS: [(u32, &str); 5] = [
    (960, "960 px — léger"),
    (1280, "1280 px — recommandé"),
    (1600, "1600 px — net"),
    (1920, "1920 px — très net"),
    (0, "Original"),
];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Tab {
    Share,
    Watch,
}

#[derive(Debug, Clone, PartialEq)]
enum ViewerStatus {
    Idle,
    Connecting,
    Streaming { server_name: String },
    Failed(String),
}

#[derive(Debug)]
enum UpdateState {
    Idle,
    Checking,
    UpToDate {
        latest: String,
    },
    Available(ReleaseInfo),
    Downloading {
        release: ReleaseInfo,
    },
    DownloadedManual {
        version: String,
        instructions: String,
        path: PathBuf,
    },
    Restarting {
        version: String,
    },
    Failed {
        message: String,
    },
}

struct HostViewInfo {
    port: u16,
    code: u32,
    viewers: u32,
    status: CaptureStatus,
    frames_sent: u64,
    bytes_sent: u64,
}

pub struct AirCastApp {
    tab: Tab,
    // Configuration du partage
    monitors: Vec<MonitorInfo>,
    monitor_error: Option<String>,
    selected_monitor: Option<u32>,
    windows: Vec<WindowInfo>,
    window_error: Option<String>,
    selected_window: Option<u32>,
    /// `true` : partager une application (fenêtre) au lieu de l'écran.
    share_window: bool,
    fps: u32,
    quality: u8,
    max_width: u32,
    show_cursor: bool,
    port: u16,
    code: u32,
    host: Option<HostHandle>,
    host_error: Option<String>,
    // Configuration du spectateur et découverte locale
    discovery: Option<DiscoveryHandle>,
    discovered_hosts: Vec<DiscoveredHost>,
    address: String,
    viewer_code: String,
    viewer: Option<ViewerHandle>,
    viewer_status: ViewerStatus,
    texture: Option<egui::TextureHandle>,
    texture_size: [usize; 2],
    fullscreen: bool,
    // Statistiques de réception
    rx_window_start: Instant,
    rx_window_frames: u64,
    rx_window_bytes: u64,
    rx_fps: f32,
    rx_kbps: f32,
    rx_last_res: Option<(u32, u32)>,
    // Retour visuel des boutons « Copier »
    copied_at: Option<(Instant, String)>,
    // Mises à jour
    update_state: UpdateState,
    update_rx: Option<Receiver<UpdateMsg>>,
    update_generation: u64,
    show_update_dialog: bool,
    ctx_handle: egui::Context,
}

impl AirCastApp {
    pub fn new(cc: &eframe::CreationContext<'_>) -> Self {
        let ctx = cc.egui_ctx.clone();
        setup_style(&ctx);

        let mut app = Self {
            tab: Tab::Share,
            monitors: Vec::new(),
            monitor_error: None,
            selected_monitor: None,
            windows: Vec::new(),
            window_error: None,
            selected_window: None,
            share_window: false,
            fps: 30,
            quality: 70,
            max_width: 1280,
            show_cursor: false,
            port: protocol::DEFAULT_PORT,
            code: random_code(),
            host: None,
            host_error: None,
            discovery: if cfg!(test) {
                None
            } else {
                Some(discovery::start_discovery())
            },
            discovered_hosts: Vec::new(),
            address: String::new(),
            viewer_code: String::new(),
            viewer: None,
            viewer_status: ViewerStatus::Idle,
            texture: None,
            texture_size: [0, 0],
            fullscreen: false,
            rx_window_start: Instant::now(),
            rx_window_frames: 0,
            rx_window_bytes: 0,
            rx_fps: 0.0,
            rx_kbps: 0.0,
            rx_last_res: None,
            copied_at: None,
            update_state: UpdateState::Idle,
            update_rx: None,
            update_generation: 0,
            show_update_dialog: false,
            ctx_handle: ctx,
        };
        app.refresh_monitors();
        app.refresh_windows();
        // Vérification silencieuse au démarrage : le bouton du bandeau
        // signale une éventuelle nouvelle version sans interrompre l'utilisateur.
        if !cfg!(test) {
            app.start_update_check();
        }
        app
    }

    fn refresh_monitors(&mut self) {
        match capture::list_monitors() {
            Ok(list) => {
                self.monitors = list;
                self.monitor_error = None;
                if self
                    .monitors
                    .iter()
                    .any(|m| Some(m.id) == self.selected_monitor)
                {
                    return;
                }
                self.selected_monitor = self
                    .monitors
                    .iter()
                    .find(|m| m.primary)
                    .or_else(|| self.monitors.first())
                    .map(|m| m.id);
            }
            Err(error) => {
                self.monitors.clear();
                self.selected_monitor = None;
                self.monitor_error = Some(error);
            }
        }
    }

    fn refresh_windows(&mut self) {
        match capture::list_windows() {
            Ok(list) => {
                self.windows = list;
                self.window_error = None;
                if self
                    .windows
                    .iter()
                    .any(|w| Some(w.id) == self.selected_window)
                {
                    return;
                }
                self.selected_window = self.windows.first().map(|w| w.id);
            }
            Err(error) => {
                self.windows.clear();
                self.selected_window = None;
                self.window_error = Some(error);
            }
        }
    }

    fn start_host(&mut self) {
        self.host_error = None;
        let window_id = if self.share_window {
            match self.selected_window {
                Some(id) => Some(id),
                None => {
                    self.host_error = Some(
                        "Choisissez une fenêtre à partager dans la liste.".to_string(),
                    );
                    return;
                }
            }
        } else {
            None
        };
        let config = HostConfig {
            port: self.port,
            code: self.code,
            device_name: net::device_name(),
            capture: CaptureConfig {
                monitor_id: if window_id.is_some() {
                    None
                } else {
                    self.selected_monitor
                },
                window_id,
                fps: self.fps,
                quality: self.quality,
                max_width: self.max_width,
                show_cursor: self.show_cursor,
            },
        };
        match start_host(config) {
            Ok(host) => self.host = Some(host),
            Err(error) => self.host_error = Some(error),
        }
    }

    fn stop_host(&mut self) {
        self.host = None;
        self.host_error = None;
    }

    fn reset_rx_stats(&mut self) {
        self.rx_window_start = Instant::now();
        self.rx_window_frames = 0;
        self.rx_window_bytes = 0;
        self.rx_fps = 0.0;
        self.rx_kbps = 0.0;
        self.rx_last_res = None;
    }

    fn start_viewer(&mut self) {
        let Some(code) = parse_code(&self.viewer_code) else {
            self.viewer_status = ViewerStatus::Failed(
                "Saisissez le code de sécurité à 6 chiffres affiché sur le PC qui partage."
                    .to_string(),
            );
            return;
        };
        let address = match resolve_address(&self.address) {
            Ok(address) => address,
            Err(error) => {
                self.viewer_status = ViewerStatus::Failed(error);
                return;
            }
        };
        self.viewer = None;
        self.texture = None;
        self.texture_size = [0, 0];
        self.viewer_status = ViewerStatus::Connecting;
        self.reset_rx_stats();
        let ctx = self.ctx_handle.clone();
        self.viewer = Some(connect_viewer(address, code, move || ctx.request_repaint()));
    }

    fn disconnect_viewer(&mut self) {
        self.viewer = None;
        self.viewer_status = ViewerStatus::Idle;
        self.texture = None;
        self.texture_size = [0, 0];
        self.reset_rx_stats();
        let ctx = self.ctx_handle.clone();
        self.set_fullscreen(&ctx, false);
    }

    fn set_fullscreen(&mut self, ctx: &egui::Context, on: bool) {
        if self.fullscreen == on {
            return;
        }
        self.fullscreen = on;
        ctx.send_viewport_cmd(egui::ViewportCommand::Fullscreen(on));
    }

    fn poll_viewer(&mut self, ctx: &egui::Context) {
        let mut events = Vec::new();
        let mut latest_frame = None;
        if let Some(viewer) = &self.viewer {
            while let Ok(event) = viewer.events.try_recv() {
                events.push(event);
            }
            // Une seule trame est conservée par le spectateur : on affiche
            // toujours la plus récente et on saute les images intermédiaires.
            latest_frame = viewer.take_frame();
        }
        let mut error: Option<String> = None;
        for event in events {
            match event {
                ViewerEvent::Connected { server_name } => {
                    self.viewer_status = ViewerStatus::Streaming { server_name };
                    self.rx_window_start = Instant::now();
                    self.rx_window_frames = 0;
                    self.rx_window_bytes = 0;
                    self.rx_fps = 0.0;
                    self.rx_kbps = 0.0;
                }
                ViewerEvent::Error(message) => error = Some(message),
            }
        }

        if let Some(message) = error {
            if self.viewer_status != ViewerStatus::Idle {
                self.viewer = None;
                self.texture = None;
                self.texture_size = [0, 0];
                self.viewer_status = ViewerStatus::Failed(message);
                self.set_fullscreen(ctx, false);
            }
            return;
        }

        if let Some(frame) = latest_frame {
            self.rx_window_frames += 1;
            self.rx_window_bytes += frame.jpeg_len as u64;
            self.rx_last_res = Some((frame.width, frame.height));
            let size = [frame.width as usize, frame.height as usize];
            let color = egui::ColorImage::from_rgb(size, &frame.rgb);
            let same_size = self.texture_size == size;
            match &mut self.texture {
                Some(texture) if same_size => {
                    texture.set(color, egui::TextureOptions::LINEAR);
                }
                _ => {
                    self.texture =
                        Some(ctx.load_texture("viewer-frame", color, egui::TextureOptions::LINEAR));
                    self.texture_size = size;
                }
            }
        }

        let elapsed = self.rx_window_start.elapsed();
        if elapsed >= Duration::from_secs(1) {
            let secs = elapsed.as_secs_f32();
            self.rx_fps = self.rx_window_frames as f32 / secs;
            self.rx_kbps = self.rx_window_bytes as f32 * 8.0 / 1000.0 / secs;
            self.rx_window_start = Instant::now();
            self.rx_window_frames = 0;
            self.rx_window_bytes = 0;
        }
    }

    fn start_update_check(&mut self) {
        self.update_generation = self.update_generation.wrapping_add(1);
        self.update_state = UpdateState::Checking;
        self.update_rx = Some(update::spawn_check(self.update_generation));
    }

    fn start_update_download(&mut self, release: ReleaseInfo) {
        self.update_generation = self.update_generation.wrapping_add(1);
        self.update_state = UpdateState::Downloading {
            release: release.clone(),
        };
        self.update_rx = Some(update::spawn_download(self.update_generation, release));
    }

    fn poll_update(&mut self, ctx: &egui::Context) {
        let mut messages = Vec::new();
        if let Some(receiver) = &self.update_rx {
            while let Ok(message) = receiver.try_recv() {
                messages.push(message);
            }
        }
        let mut finished = false;
        for message in messages {
            match message {
                UpdateMsg::Checked { generation, result } => {
                    if generation != self.update_generation {
                        continue;
                    }
                    finished = true;
                    self.update_state = match result {
                        Ok(CheckOutcome::UpToDate { latest }) => UpdateState::UpToDate { latest },
                        Ok(CheckOutcome::Available(release)) => UpdateState::Available(release),
                        Err(message) => UpdateState::Failed { message },
                    };
                }
                UpdateMsg::Downloaded {
                    generation,
                    release,
                    result,
                } => {
                    if generation != self.update_generation {
                        continue;
                    }
                    finished = true;
                    match result {
                        Ok(downloaded) => {
                            match update::install(&downloaded.target, &downloaded.path, &release) {
                                Ok(InstallOutcome::Restarting) => {
                                    self.update_state = UpdateState::Restarting {
                                        version: release.version.clone(),
                                    };
                                    ctx.send_viewport_cmd(egui::ViewportCommand::Close);
                                }
                                Ok(InstallOutcome::Manual { instructions }) => {
                                    self.update_state = UpdateState::DownloadedManual {
                                        version: release.version,
                                        instructions,
                                        path: downloaded.path,
                                    };
                                }
                                Err(message) => {
                                    self.update_state = UpdateState::Failed { message };
                                }
                            }
                        }
                        Err(message) => {
                            self.update_state = UpdateState::Failed { message };
                        }
                    }
                }
            }
        }
        if finished {
            self.update_rx = None;
        }
    }

    fn update_button(&mut self, ui: &mut egui::Ui) {
        let available_version = match &self.update_state {
            UpdateState::Available(release) => Some(release.version.clone()),
            _ => None,
        };
        let checking = matches!(self.update_state, UpdateState::Checking);
        let (label, fill, stroke, color) = match &available_version {
            Some(version) => (
                format!("Mise à jour {version}"),
                ACCENT,
                Stroke::NONE,
                Color32::WHITE,
            ),
            None if checking => (
                "Vérification…".to_string(),
                Color32::TRANSPARENT,
                Stroke::new(1.0, BORDER),
                MUTED,
            ),
            None => (
                "Mises à jour".to_string(),
                Color32::TRANSPARENT,
                Stroke::new(1.0, BORDER),
                MUTED,
            ),
        };
        let button = egui::Button::new(RichText::new(label).size(13.0).strong().color(color))
            .fill(fill)
            .stroke(stroke)
            .corner_radius(CornerRadius::same(10))
            .min_size(Vec2::new(0.0, 34.0));
        if ui.add(button).clicked() {
            self.show_update_dialog = true;
            if matches!(
                self.update_state,
                UpdateState::Idle | UpdateState::Failed { .. }
            ) {
                self.start_update_check();
            }
        }
    }

    fn show_update_dialog(&mut self, ctx: &egui::Context) {
        let mut open = self.show_update_dialog;
        egui::Window::new("Mise à jour")
            .open(&mut open)
            .collapsible(false)
            .resizable(false)
            .anchor(egui::Align2::RIGHT_TOP, [-24.0, 72.0])
            .default_width(460.0)
            .show(ctx, |ui| {
                self.update_dialog_contents(ui);
            });
        self.show_update_dialog = open;
    }

    fn update_dialog_contents(&mut self, ui: &mut egui::Ui) {
        ui.set_width(440.0);
        section_title(ui, "MISES À JOUR");
        ui.add_space(2.0);
        ui.horizontal(|ui| {
            ui.label(
                RichText::new(format!("AirCast PC {}", update::CURRENT_VERSION))
                    .size(18.0)
                    .strong(),
            );
        });
        ui.add_space(8.0);

        let mut request_check = false;
        let mut request_download: Option<ReleaseInfo> = None;
        let mut open_url: Option<String> = None;
        let mut open_folder: Option<PathBuf> = None;
        let mut close_dialog = false;

        match &self.update_state {
            UpdateState::Idle | UpdateState::Checking => {
                ui.horizontal(|ui| {
                    ui.spinner();
                    ui.label(
                        RichText::new("Recherche d'une nouvelle version sur GitHub…")
                            .size(13.5)
                            .color(MUTED),
                    );
                });
            }
            UpdateState::UpToDate { latest } => {
                ui.label(
                    RichText::new(format!("Vous utilisez la dernière version ({latest})."))
                        .size(14.0)
                        .color(SUCCESS),
                );
                ui.add_space(6.0);
                ui.label(
                    RichText::new("AirCast PC vérifie les mises à jour auprès de GitHub.")
                        .size(12.5)
                        .color(MUTED),
                );
                ui.add_space(12.0);
                ui.horizontal(|ui| {
                    if secondary_button(ui, "Vérifier à nouveau") {
                        request_check = true;
                    }
                    if secondary_button(ui, "Fermer") {
                        close_dialog = true;
                    }
                });
            }
            UpdateState::Available(release) => {
                ui.label(
                    RichText::new(format!("La version {} est disponible.", release.version))
                        .size(15.5)
                        .strong()
                        .color(SUCCESS),
                );
                if !release.notes.is_empty() {
                    ui.add_space(8.0);
                    Frame::new()
                        .fill(FIELD_BG)
                        .stroke(Stroke::new(1.0, BORDER))
                        .corner_radius(CornerRadius::same(10))
                        .inner_margin(Margin::same(12))
                        .show(ui, |ui| {
                            ui.set_width(ui.available_width());
                            egui::ScrollArea::vertical()
                                .max_height(190.0)
                                .show(ui, |ui| {
                                    ui.label(RichText::new(&release.notes).size(12.5).color(TEXT));
                                });
                        });
                }
                ui.add_space(12.0);
                if primary_button(
                    ui,
                    &format!("Télécharger et installer la version {}", release.version),
                    true,
                ) {
                    request_download = Some(release.clone());
                }
                ui.add_space(6.0);
                ui.horizontal(|ui| {
                    if secondary_button(ui, "Voir sur GitHub") {
                        open_url = Some(release.html_url.clone());
                    }
                    if secondary_button(ui, "Plus tard") {
                        close_dialog = true;
                    }
                });
            }
            UpdateState::Downloading { release } => {
                ui.horizontal(|ui| {
                    ui.spinner();
                    ui.label(
                        RichText::new(format!("Téléchargement de la version {}…", release.version))
                            .size(13.5)
                            .color(MUTED),
                    );
                });
                ui.add_space(8.0);
                ui.label(
                    RichText::new(
                        "La mise à jour sera installée automatiquement dès la fin du téléchargement.",
                    )
                    .size(12.5)
                    .color(MUTED),
                );
            }
            UpdateState::DownloadedManual {
                version,
                instructions,
                path,
            } => {
                ui.label(
                    RichText::new(format!("La version {version} a été téléchargée."))
                        .size(15.0)
                        .strong()
                        .color(SUCCESS),
                );
                ui.add_space(4.0);
                ui.label(
                    RichText::new(path.display().to_string())
                        .font(FontId::monospace(11.5))
                        .color(MUTED),
                );
                ui.add_space(8.0);
                Frame::new()
                    .fill(FIELD_BG)
                    .stroke(Stroke::new(1.0, BORDER))
                    .corner_radius(CornerRadius::same(10))
                    .inner_margin(Margin::same(12))
                    .show(ui, |ui| {
                        ui.set_width(ui.available_width());
                        ui.label(RichText::new(instructions).size(12.5).color(TEXT));
                    });
                ui.add_space(12.0);
                ui.horizontal(|ui| {
                    if secondary_button(ui, "Ouvrir le dossier") {
                        open_folder = Some(path.clone());
                    }
                    if secondary_button(ui, "Fermer") {
                        close_dialog = true;
                    }
                });
            }
            UpdateState::Restarting { version } => {
                ui.horizontal(|ui| {
                    ui.spinner();
                    ui.label(
                        RichText::new(format!(
                            "Installation de la version {version} et redémarrage…"
                        ))
                        .size(13.5)
                        .color(MUTED),
                    );
                });
            }
            UpdateState::Failed { message } => {
                error_banner(ui, message);
                ui.add_space(10.0);
                ui.horizontal(|ui| {
                    if secondary_button(ui, "Réessayer") {
                        request_check = true;
                    }
                    if secondary_button(ui, "Voir les versions sur GitHub") {
                        open_url = Some(update::RELEASES_URL.to_string());
                    }
                });
            }
        }

        if let Some(url) = open_url {
            update::open_url(&url);
        }
        if let Some(path) = open_folder {
            update::open_folder(&path);
        }
        if request_check {
            self.start_update_check();
        }
        if let Some(release) = request_download {
            self.start_update_download(release);
        }
        if close_dialog {
            self.show_update_dialog = false;
        }
    }

    fn copy_button(&mut self, ui: &mut egui::Ui, value: &str, label: &str) {
        let copied = self
            .copied_at
            .as_ref()
            .is_some_and(|(_, copied_value)| copied_value == value);
        let text = if copied { "Copié !" } else { label };
        let button = egui::Button::new(RichText::new(text).size(12.5).color(if copied {
            SUCCESS
        } else {
            TEXT
        }))
        .fill(CARD_SOFT)
        .stroke(Stroke::new(1.0, BORDER))
        .corner_radius(CornerRadius::same(8))
        .min_size(Vec2::new(72.0, 28.0));
        if ui.add(button).clicked() {
            ui.ctx().copy_text(value.to_string());
            self.copied_at = Some((Instant::now(), value.to_string()));
        }
    }

    fn show_header(&mut self, ui: &mut egui::Ui) {
        egui::Panel::top("header")
            .frame(
                Frame::new()
                    .fill(HEADER_BG)
                    .inner_margin(Margin::symmetric(24, 12))
                    .stroke(Stroke::new(1.0, Color32::from_rgb(26, 36, 60))),
            )
            .show(ui, |ui| {
                ui.horizontal(|ui| {
                    let (rect, _) = ui.allocate_exact_size(Vec2::splat(38.0), egui::Sense::hover());
                    draw_logo(ui.painter(), rect);
                    ui.add_space(4.0);
                    ui.vertical(|ui| {
                        ui.add_space(1.0);
                        ui.label(RichText::new("AirCast PC").size(21.0).strong().color(TEXT));
                        ui.label(
                            RichText::new("Partage d'écran sur le réseau local")
                                .size(12.0)
                                .color(MUTED),
                        );
                    });
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        self.tab_button(ui, Tab::Watch, "Regarder un écran");
                        self.tab_button(ui, Tab::Share, "Partager mon écran");
                        ui.add_space(2.0);
                        self.update_button(ui);
                    });
                });
            });
    }

    fn tab_button(&mut self, ui: &mut egui::Ui, tab: Tab, label: &str) {
        let selected = self.tab == tab;
        let button =
            egui::Button::new(RichText::new(label).size(14.5).strong().color(if selected {
                Color32::WHITE
            } else {
                MUTED
            }))
            .fill(if selected {
                ACCENT
            } else {
                Color32::TRANSPARENT
            })
            .stroke(if selected {
                Stroke::NONE
            } else {
                Stroke::new(1.0, BORDER)
            })
            .corner_radius(CornerRadius::same(10))
            .min_size(Vec2::new(172.0, 38.0));
        if ui.add(button).clicked() && !selected {
            self.tab = tab;
            if tab != Tab::Watch && self.fullscreen {
                let ctx = self.ctx_handle.clone();
                self.set_fullscreen(&ctx, false);
            }
        }
    }

    fn show_share(&mut self, ui: &mut egui::Ui) {
        let sharing = self.host.is_some();
        let total_width = ui.available_width();
        let gap = 16.0;
        let left_width = ((total_width - gap) * 0.53).max(320.0);
        let right_width = (total_width - gap - left_width).max(300.0);

        ui.horizontal_top(|ui| {
            ui.vertical(|ui| {
                ui.set_width(left_width);
                self.share_settings_card(ui, sharing);
            });
            ui.add_space(gap);
            ui.vertical(|ui| {
                ui.set_width(right_width);
                self.share_connection_card(ui, sharing);
            });
        });
    }

    fn share_settings_card(&mut self, ui: &mut egui::Ui, sharing: bool) {
        card(ui, |ui| {
            section_title(ui, "MON ÉCRAN");
            ui.add_space(2.0);
            ui.add_enabled_ui(!sharing, |ui| {
                ui.horizontal(|ui| {
                    let label = ui.add_sized([138.0, 24.0], egui::Label::new("Source"));
                    let source_label = if self.share_window {
                        "Application (fenêtre)"
                    } else {
                        "Écran complet"
                    };
                    let combo = egui::ComboBox::from_id_salt("share-source")
                        .selected_text(source_label)
                        .show_ui(ui, |ui| {
                            ui.selectable_value(
                                &mut self.share_window,
                                false,
                                "Écran complet",
                            );
                            ui.selectable_value(
                                &mut self.share_window,
                                true,
                                "Application (fenêtre)",
                            );
                        });
                    combo.response.labelled_by(label.id);
                });
            });

            let target_label = if self.share_window {
                "Fenêtre à partager"
            } else {
                "Écran à partager"
            };
            let target_label_id = ui
                .horizontal(|ui| {
                    let label = ui.label(RichText::new(target_label).size(13.5).color(MUTED));
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if small_button(ui, "Actualiser") && !sharing {
                            if self.share_window {
                                self.refresh_windows();
                            } else {
                                self.refresh_monitors();
                            }
                        }
                    });
                    label.id
                })
                .inner;

            ui.add_enabled_ui(!sharing, |ui| {
                if self.share_window {
                    let selected_label = self
                        .windows
                        .iter()
                        .find(|w| Some(w.id) == self.selected_window)
                        .map(|w| w.label())
                        .unwrap_or_else(|| {
                            if self.windows.is_empty() {
                                "Aucune fenêtre détectée".to_string()
                            } else {
                                "Choisissez une fenêtre".to_string()
                            }
                        });
                    let combo = egui::ComboBox::from_id_salt("window-select")
                        .width(ui.available_width())
                        .selected_text(selected_label)
                        .show_ui(ui, |ui| {
                            for window in &self.windows {
                                ui.selectable_value(
                                    &mut self.selected_window,
                                    Some(window.id),
                                    window.label(),
                                );
                            }
                        });
                    combo.response.labelled_by(target_label_id);
                } else {
                    let selected_label = self
                        .monitors
                        .iter()
                        .find(|m| Some(m.id) == self.selected_monitor)
                        .map(|m| {
                            if m.primary {
                                format!("{} (principal)", m.label())
                            } else {
                                m.label()
                            }
                        })
                        .unwrap_or_else(|| "Aucun écran détecté".to_string());
                    let combo = egui::ComboBox::from_id_salt("monitor-select")
                        .width(ui.available_width())
                        .selected_text(selected_label)
                        .show_ui(ui, |ui| {
                            for monitor in &self.monitors {
                                let label = if monitor.primary {
                                    format!("{} (principal)", monitor.label())
                                } else {
                                    monitor.label()
                                };
                                ui.selectable_value(
                                    &mut self.selected_monitor,
                                    Some(monitor.id),
                                    label,
                                );
                            }
                        });
                    combo.response.labelled_by(target_label_id);
                }
            });
            if self.share_window {
                if let Some(error) = &self.window_error {
                    ui.add_space(4.0);
                    ui.label(RichText::new(error).size(12.5).color(DANGER));
                } else if self.windows.is_empty() {
                    ui.add_space(4.0);
                    ui.label(
                        RichText::new(
                            "Aucune fenêtre partageable détectée. Sous Linux Wayland, la capture de fenêtres dépend du compositeur (KDE Plasma la prend en charge).",
                        )
                        .size(12.0)
                        .color(MUTED),
                    );
                }
            } else if let Some(error) = &self.monitor_error {
                ui.add_space(4.0);
                ui.label(RichText::new(error).size(12.5).color(DANGER));
            }

            ui.add_space(8.0);
            ui.separator();
            ui.add_space(8.0);
            ui.label(RichText::new("Réglages de diffusion").size(14.0).strong());
            ui.add_space(2.0);

            ui.add_enabled_ui(!sharing, |ui| {
                ui.horizontal(|ui| {
                    let label = ui.add_sized([138.0, 24.0], egui::Label::new("Fluidité"));
                    ui.spacing_mut().slider_width = (ui.available_width() - 92.0).max(90.0);
                    ui.add(
                        egui::Slider::new(&mut self.fps, 5..=60)
                            .text("i/s")
                            .trailing_fill(true),
                    )
                    .labelled_by(label.id);
                });
                ui.horizontal(|ui| {
                    let label = ui.add_sized([138.0, 24.0], egui::Label::new("Qualité d'image"));
                    ui.spacing_mut().slider_width = (ui.available_width() - 66.0).max(90.0);
                    ui.add(
                        egui::Slider::new(&mut self.quality, 30..=90)
                            .text("%")
                            .trailing_fill(true),
                    )
                    .labelled_by(label.id);
                });
                ui.horizontal(|ui| {
                    let label = ui.add_sized([138.0, 24.0], egui::Label::new("Résolution max"));
                    let combo = egui::ComboBox::from_id_salt("max-width-select")
                        .selected_text(max_width_label(self.max_width))
                        .show_ui(ui, |ui| {
                            for (value, label) in MAX_WIDTH_OPTIONS {
                                ui.selectable_value(&mut self.max_width, value, label);
                            }
                        });
                    combo.response.labelled_by(label.id);
                });
                ui.checkbox(
                    &mut self.show_cursor,
                    RichText::new("Afficher le curseur de la souris").size(13.5),
                );
                ui.horizontal(|ui| {
                    let label = ui.add_sized([138.0, 24.0], egui::Label::new("Port TCP"));
                    ui.add(
                        egui::DragValue::new(&mut self.port)
                            .range(1024..=65535)
                            .speed(1.0),
                    )
                    .labelled_by(label.id);
                });
            });

            ui.add_space(6.0);
            ui.label(
                RichText::new(
                    "Les réglages sont modifiables lorsque le partage est arrêté. Sous Linux Wayland, le système peut demander l'autorisation de partager l'écran ou la fenêtre au démarrage.",
                )
                .size(12.0)
                .color(MUTED),
            );
        });
    }

    fn share_connection_card(&mut self, ui: &mut egui::Ui, _sharing: bool) {
        let host_view = self.host.as_ref().map(|host| HostViewInfo {
            port: host.port(),
            code: host.code(),
            viewers: host.viewers(),
            status: host.capture_status(),
            frames_sent: host.frames_sent(),
            bytes_sent: host.bytes_sent(),
        });

        card(ui, |ui| {
            let Some(info) = &host_view else {
                section_title(ui, "CONNEXION");
                ui.add_space(6.0);
                ui.label(RichText::new("Prêt à partager ?").size(23.0).strong());
                ui.label(
                    RichText::new(
                        "Démarrez le partage, puis saisissez l'adresse et le code ci-dessous dans l'onglet « Regarder un écran » de l'autre PC.",
                    )
                    .size(13.5)
                    .color(MUTED),
                );
                ui.add_space(12.0);
                code_box(ui, self.code);
                ui.add_space(6.0);
                ui.horizontal(|ui| {
                    ui.label(RichText::new("Code de sécurité").size(12.5).color(MUTED));
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if small_button(ui, "Régénérer") {
                            self.code = random_code();
                        }
                    });
                });
                ui.add_space(10.0);
                ui.label(RichText::new("Adresse de ce PC").size(13.0).color(MUTED));
                for ip in net::local_ipv4_addresses().iter().take(2) {
                    ui.label(
                        RichText::new(format!("{ip}:{}", self.port))
                            .font(FontId::monospace(16.0))
                            .strong(),
                    );
                }
                if let Some(error) = &self.host_error {
                    ui.add_space(10.0);
                    error_banner(ui, error);
                }
                ui.add_space(14.0);
                if primary_button(ui, "Démarrer le partage", true) {
                    self.start_host();
                }
                return;
            };

            let (state_label, state_color) = match &info.status.state {
                CaptureState::Starting => ("Démarrage…", WARNING),
                CaptureState::Running { .. } => ("En diffusion", SUCCESS),
                CaptureState::Error(_) => ("Capture impossible", DANGER),
                CaptureState::Stopped => ("Arrêté", MUTED),
            };
            ui.horizontal(|ui| {
                section_title(ui, "CONNEXION");
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    status_pill(ui, state_label, state_color);
                });
            });
            ui.add_space(10.0);
            code_box(ui, info.code);
            ui.add_space(6.0);
            ui.horizontal(|ui| {
                ui.label(
                    RichText::new("Code de sécurité à saisir sur l'autre PC")
                        .size(12.5)
                        .color(MUTED),
                );
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    self.copy_button(ui, &format_code(info.code), "Copier");
                });
            });

            ui.add_space(12.0);
            ui.label(
                RichText::new("Adresse à saisir sur l'autre PC")
                    .size(13.0)
                    .color(MUTED),
            );
            let addresses = net::local_ipv4_addresses();
            for (index, ip) in addresses.iter().enumerate() {
                let address = format!("{ip}:{}", info.port);
                ui.horizontal(|ui| {
                    ui.label(
                        RichText::new(&address)
                            .font(FontId::monospace(if index == 0 { 16.5 } else { 14.5 }))
                            .strong(),
                    );
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        self.copy_button(ui, &address, "Copier");
                    });
                });
            }

            ui.add_space(10.0);
            ui.separator();
            ui.add_space(8.0);

            let viewer_color = if info.viewers > 0 { SUCCESS } else { MUTED };
            ui.horizontal(|ui| {
                let (dot_rect, _) = ui.allocate_exact_size(Vec2::splat(10.0), egui::Sense::hover());
                ui.painter()
                    .circle_filled(dot_rect.center(), 4.0, viewer_color);
                ui.label(
                    RichText::new(match info.viewers {
                        0 => "Aucun spectateur connecté".to_string(),
                        1 => "1 spectateur connecté".to_string(),
                        n => format!("{n} spectateurs connectés"),
                    })
                    .size(13.5)
                    .color(if info.viewers > 0 { TEXT } else { MUTED }),
                );
            });

            match &info.status.state {
                CaptureState::Running { width, height } => {
                    ui.label(
                        RichText::new(format!(
                            "Envoi : {:.1} images/s · {:.0} kb/s · {}×{}",
                            info.status.fps, info.status.kbps, width, height
                        ))
                        .size(13.0)
                        .color(MUTED),
                    );
                    ui.label(
                        RichText::new(format!(
                            "Depuis le démarrage : {} images · {:.1} Mo envoyés",
                            info.frames_sent,
                            info.bytes_sent as f64 / 1_048_576.0
                        ))
                        .size(12.0)
                        .color(MUTED),
                    );
                }
                CaptureState::Starting => {
                    ui.horizontal(|ui| {
                        ui.spinner();
                        ui.label(
                            RichText::new("Initialisation de la capture…")
                                .size(13.0)
                                .color(MUTED),
                        );
                    });
                }
                CaptureState::Error(message) => {
                    ui.add_space(4.0);
                    error_banner(ui, message);
                    ui.add_space(4.0);
                    ui.label(
                        RichText::new(
                            "Arrêtez le partage puis relancez-le après avoir résolu le problème.",
                        )
                        .size(12.0)
                        .color(MUTED),
                    );
                }
                CaptureState::Stopped => {}
            }

            ui.add_space(12.0);
            if danger_button(ui, "Arrêter le partage") {
                self.stop_host();
            }
        });
    }

    fn show_watch(&mut self, ui: &mut egui::Ui) {
        if matches!(self.viewer_status, ViewerStatus::Streaming { .. }) {
            self.show_streaming(ui);
            return;
        }

        let card_width = ui.available_width().min(540.0);
        let side_space = ((ui.available_width() - card_width) * 0.5).max(0.0);
        ui.add_space(6.0);
        ui.horizontal_top(|ui| {
            ui.add_space(side_space);
            ui.vertical(|ui| {
                ui.set_width(card_width);
                card(ui, |ui| {
                    section_title(ui, "REGARDER UN ÉCRAN");
                    ui.add_space(2.0);
                    ui.label(RichText::new("Rejoindre un partage").size(23.0).strong());
                    ui.label(
                        RichText::new(
                            "Choisissez un PC détecté sur le réseau local, ou saisissez son adresse, puis entrez le code de sécurité affiché sur ce PC.",
                        )
                        .size(13.5)
                        .color(MUTED),
                    );
                    ui.add_space(12.0);

                    if let ViewerStatus::Failed(message) = &self.viewer_status {
                        error_banner(ui, message);
                        ui.add_space(12.0);
                    }

                    ui.label(
                        RichText::new("PC détectés sur le réseau local")
                            .size(13.0)
                            .color(MUTED),
                    );
                    ui.add_space(4.0);
                    if self.discovered_hosts.is_empty() {
                        Frame::new()
                            .fill(FIELD_BG)
                            .stroke(Stroke::new(1.0, BORDER))
                            .corner_radius(CornerRadius::same(9))
                            .inner_margin(Margin::symmetric(12, 10))
                            .show(ui, |ui| {
                                ui.set_width(ui.available_width());
                                ui.horizontal(|ui| {
                                    ui.spinner();
                                    ui.label(
                                        RichText::new(
                                            "Recherche automatique des PC qui partagent leur écran…",
                                        )
                                        .size(12.5)
                                        .color(MUTED),
                                    );
                                });
                            });
                    } else {
                        for host in &self.discovered_hosts {
                            let address = host.address();
                            let selected = self.address.trim() == address;
                            let button = egui::Button::new(
                                RichText::new(format!("{}  —  {}", host.name, address))
                                    .size(13.5)
                                    .strong()
                                    .color(if selected {
                                        Color32::WHITE
                                    } else {
                                        TEXT
                                    }),
                            )
                            .fill(if selected { ACCENT_SOFT } else { FIELD_BG })
                            .stroke(Stroke::new(
                                1.0,
                                if selected { ACCENT } else { BORDER },
                            ))
                            .corner_radius(CornerRadius::same(9))
                            .min_size(Vec2::new(ui.available_width(), 36.0));
                            if ui.add(button).clicked() {
                                self.address = address;
                            }
                        }
                    }
                    ui.add_space(12.0);

                    let address_label =
                        ui.label(RichText::new("Adresse du partageur").size(13.0).color(MUTED));
                    let address_response = ui
                        .add(
                            egui::TextEdit::singleline(&mut self.address)
                                .hint_text("192.168.1.20:47800")
                                .font(FontId::monospace(17.0))
                                .desired_width(f32::INFINITY)
                                .margin(Margin::symmetric(12, 10)),
                        )
                        .labelled_by(address_label.id);
                    ui.add_space(10.0);
                    let code_label = ui.label(
                        RichText::new("Code de sécurité (6 chiffres)")
                            .size(13.0)
                            .color(MUTED),
                    );
                    let mut code_text = self.viewer_code.clone();
                    let code_response = ui
                        .add(
                            egui::TextEdit::singleline(&mut code_text)
                                .hint_text("000000")
                                .font(FontId::monospace(22.0))
                                .desired_width(f32::INFINITY)
                                .margin(Margin::symmetric(12, 10)),
                        )
                        .labelled_by(code_label.id);
                    if code_response.changed() {
                        self.viewer_code = code_text
                            .chars()
                            .filter(|c| c.is_ascii_digit())
                            .take(6)
                            .collect();
                    }

                    let connecting = matches!(self.viewer_status, ViewerStatus::Connecting);
                    let enter_pressed = ui.input(|i| i.key_pressed(egui::Key::Enter))
                        && (address_response.has_focus()
                            || code_response.has_focus()
                            || address_response.lost_focus()
                            || code_response.lost_focus());

                    ui.add_space(14.0);
                    let clicked = primary_button(
                        ui,
                        if connecting {
                            "Connexion en cours…"
                        } else {
                            "Se connecter"
                        },
                        !connecting,
                    );
                    if !connecting && (clicked || enter_pressed) {
                        self.start_viewer();
                    }

                    if connecting {
                        ui.add_space(10.0);
                        ui.horizontal(|ui| {
                            ui.spinner();
                            ui.label(
                                RichText::new("Connexion au partageur…")
                                    .size(13.0)
                                    .color(MUTED),
                            );
                            if small_button(ui, "Annuler") {
                                self.disconnect_viewer();
                            }
                        });
                    }

                    ui.add_space(8.0);
                    ui.label(
                        RichText::new(
                            "Le port 47800 est utilisé par défaut ; il peut être omis dans l'adresse.",
                        )
                        .size(12.0)
                        .color(MUTED),
                    );
                });
            });
        });
    }

    fn show_streaming(&mut self, ui: &mut egui::Ui) {
        let server_name = match &self.viewer_status {
            ViewerStatus::Streaming { server_name } => server_name.clone(),
            _ => String::new(),
        };

        ui.horizontal(|ui| {
            status_pill(ui, "En direct", SUCCESS);
            if !server_name.is_empty() {
                ui.label(
                    RichText::new(format!("depuis {server_name}"))
                        .size(14.0)
                        .strong(),
                );
            }
            if let Some((width, height)) = self.rx_last_res {
                ui.label(
                    RichText::new(format!("{width}×{height}"))
                        .size(13.0)
                        .color(MUTED),
                );
            }
            ui.label(
                RichText::new(format!("{:.1} i/s · {:.0} kb/s", self.rx_fps, self.rx_kbps))
                    .size(13.0)
                    .color(MUTED),
            );
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if danger_button_small(ui, "Déconnecter") {
                    self.disconnect_viewer();
                }
                if secondary_button(ui, "Plein écran (F11)") {
                    let ctx = self.ctx_handle.clone();
                    self.set_fullscreen(&ctx, true);
                }
            });
        });

        if !matches!(self.viewer_status, ViewerStatus::Streaming { .. }) {
            return;
        }

        ui.add_space(8.0);
        let available = ui.available_size();
        let (rect, response) = ui.allocate_exact_size(available, egui::Sense::click());
        let painter = ui.painter_at(rect);
        painter.rect_filled(rect, CornerRadius::same(14), Color32::from_rgb(4, 7, 13));
        if self.texture.is_some() {
            self.paint_video(&painter, rect.shrink(6.0));
        } else {
            painter.text(
                rect.center(),
                egui::Align2::CENTER_CENTER,
                "En attente de l'image…",
                FontId::proportional(16.0),
                MUTED,
            );
        }
        if response.double_clicked() {
            let ctx = self.ctx_handle.clone();
            self.set_fullscreen(&ctx, true);
        }
    }

    fn show_fullscreen(&mut self, ui: &mut egui::Ui) {
        egui::CentralPanel::default()
            .frame(
                Frame::new()
                    .fill(Color32::from_rgb(2, 4, 8))
                    .inner_margin(Margin::same(0)),
            )
            .show(ui, |ui| {
                let rect = ui.max_rect();
                let painter = ui.painter_at(rect);
                painter.rect_filled(rect, CornerRadius::same(0), Color32::from_rgb(2, 4, 8));
                if self.texture.is_some() {
                    self.paint_video(&painter, rect);
                } else {
                    painter.text(
                        rect.center(),
                        egui::Align2::CENTER_CENTER,
                        "En attente de l'image…",
                        FontId::proportional(18.0),
                        MUTED,
                    );
                }

                let button_size = Vec2::new(190.0, 36.0);
                let button_rect = egui::Rect::from_min_size(
                    egui::pos2(rect.right() - button_size.x - 18.0, rect.top() + 18.0),
                    button_size,
                );
                let button = egui::Button::new(
                    RichText::new("Quitter le plein écran")
                        .size(13.0)
                        .color(Color32::WHITE),
                )
                .fill(Color32::from_rgba_unmultiplied(20, 26, 42, 210))
                .stroke(Stroke::new(1.0, BORDER))
                .corner_radius(CornerRadius::same(9));
                if ui.put(button_rect, button).clicked() {
                    let ctx = self.ctx_handle.clone();
                    self.set_fullscreen(&ctx, false);
                }

                let stats_rect = egui::Rect::from_min_size(
                    egui::pos2(rect.left() + 18.0, rect.top() + 18.0),
                    Vec2::new(250.0, 26.0),
                );
                let stats_text = format!(
                    "{:.1} i/s · {:.0} kb/s{}",
                    self.rx_fps,
                    self.rx_kbps,
                    self.rx_last_res
                        .map(|(w, h)| format!(" · {w}×{h}"))
                        .unwrap_or_default()
                );
                painter.text(
                    stats_rect.left_center(),
                    egui::Align2::LEFT_CENTER,
                    stats_text,
                    FontId::monospace(12.5),
                    Color32::from_rgba_unmultiplied(233, 238, 248, 190),
                );
            });
    }

    fn paint_video(&self, painter: &egui::Painter, area: egui::Rect) {
        let Some(texture) = &self.texture else { return };
        let (tex_w, tex_h) = (self.texture_size[0] as f32, self.texture_size[1] as f32);
        if tex_w <= 0.0 || tex_h <= 0.0 || area.width() <= 0.0 || area.height() <= 0.0 {
            return;
        }
        let scale = (area.width() / tex_w).min(area.height() / tex_h);
        let size = Vec2::new(tex_w * scale, tex_h * scale);
        let image_rect = egui::Rect::from_center_size(area.center(), size);
        let uv = egui::Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(1.0, 1.0));
        painter.image(texture.id(), image_rect, uv, Color32::WHITE);
    }
}

impl Drop for AirCastApp {
    fn drop(&mut self) {
        if let Some(mut discovery) = self.discovery.take() {
            discovery.stop();
        }
    }
}

impl eframe::App for AirCastApp {
    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        let ctx = ui.ctx().clone();
        if let Some(discovery) = &self.discovery {
            let hosts = discovery.snapshot();
            if hosts != self.discovered_hosts {
                if self.address.trim().is_empty() && !hosts.is_empty() {
                    self.address = hosts[0].address();
                }
                self.discovered_hosts = hosts;
            }
        }
        self.poll_viewer(&ctx);
        self.poll_update(&ctx);

        if self.fullscreen && matches!(self.viewer_status, ViewerStatus::Streaming { .. }) {
            if ctx.input(|i| i.key_pressed(egui::Key::Escape)) {
                self.disconnect_viewer();
            } else if ctx.input(|i| i.key_pressed(egui::Key::F11)) {
                self.set_fullscreen(&ctx, false);
            }
        } else if matches!(self.viewer_status, ViewerStatus::Streaming { .. })
            && ctx.input(|i| i.key_pressed(egui::Key::F11))
        {
            self.set_fullscreen(&ctx, true);
        }

        let fullscreen_view =
            self.fullscreen && matches!(self.viewer_status, ViewerStatus::Streaming { .. });
        if fullscreen_view {
            self.show_fullscreen(ui);
        } else {
            self.show_header(ui);
            egui::CentralPanel::default()
                .frame(
                    Frame::new()
                        .fill(BG)
                        .inner_margin(Margin::symmetric(24, 20)),
                )
                .show(ui, |ui| match self.tab {
                    Tab::Share => self.show_share(ui),
                    Tab::Watch => self.show_watch(ui),
                });
        }

        if self.show_update_dialog {
            self.show_update_dialog(&ctx);
        }

        if self.host.is_some() || self.viewer.is_some() {
            ctx.request_repaint_after(Duration::from_millis(50));
        }
        if self.update_rx.is_some() {
            ctx.request_repaint_after(Duration::from_millis(200));
        }
        if self.tab == Tab::Watch && self.discovery.is_some() {
            ctx.request_repaint_after(Duration::from_millis(400));
        }
        if let Some((at, _)) = &self.copied_at {
            if at.elapsed() > Duration::from_millis(1600) {
                self.copied_at = None;
            } else {
                ctx.request_repaint_after(Duration::from_millis(100));
            }
        }
    }
}

fn setup_style(ctx: &egui::Context) {
    let mut visuals = egui::Visuals::dark();
    visuals.panel_fill = BG;
    visuals.window_fill = CARD;
    visuals.extreme_bg_color = FIELD_BG;
    visuals.faint_bg_color = CARD_SOFT;
    visuals.override_text_color = Some(TEXT);
    visuals.window_corner_radius = CornerRadius::same(16);
    visuals.window_stroke = Stroke::new(1.0, BORDER);
    visuals.widgets.noninteractive.bg_fill = CARD;
    visuals.widgets.noninteractive.weak_bg_fill = CARD;
    visuals.widgets.noninteractive.bg_stroke = Stroke::new(1.0, BORDER);
    visuals.widgets.noninteractive.fg_stroke = Stroke::new(1.0, TEXT);
    visuals.widgets.noninteractive.corner_radius = CornerRadius::same(8);
    visuals.widgets.inactive.bg_fill = CARD_SOFT;
    visuals.widgets.inactive.weak_bg_fill = CARD_SOFT;
    visuals.widgets.inactive.bg_stroke = Stroke::new(1.0, BORDER);
    visuals.widgets.inactive.fg_stroke = Stroke::new(1.0, TEXT);
    visuals.widgets.inactive.corner_radius = CornerRadius::same(8);
    visuals.widgets.hovered.bg_fill = ACCENT_SOFT;
    visuals.widgets.hovered.weak_bg_fill = ACCENT_SOFT;
    visuals.widgets.hovered.bg_stroke = Stroke::new(1.0, ACCENT);
    visuals.widgets.hovered.fg_stroke = Stroke::new(1.0, Color32::WHITE);
    visuals.widgets.hovered.corner_radius = CornerRadius::same(8);
    visuals.widgets.active.bg_fill = ACCENT;
    visuals.widgets.active.weak_bg_fill = ACCENT;
    visuals.widgets.active.bg_stroke = Stroke::new(1.0, ACCENT);
    visuals.widgets.active.fg_stroke = Stroke::new(1.0, Color32::WHITE);
    visuals.widgets.active.corner_radius = CornerRadius::same(8);
    visuals.widgets.open.bg_fill = CARD_SOFT;
    visuals.widgets.open.weak_bg_fill = CARD_SOFT;
    visuals.selection.bg_fill = ACCENT;
    visuals.selection.stroke = Stroke::new(1.0, Color32::WHITE);
    ctx.set_theme(egui::ThemePreference::Dark);
    ctx.set_visuals_of(egui::Theme::Dark, visuals);
    ctx.all_styles_mut(|style| {
        style.spacing.item_spacing = Vec2::new(8.0, 8.0);
        style.spacing.button_padding = Vec2::new(12.0, 6.0);
        style.spacing.interact_size.y = 34.0;
        style.spacing.scroll.bar_width = 8.0;
    });
}

fn max_width_label(max_width: u32) -> &'static str {
    MAX_WIDTH_OPTIONS
        .iter()
        .find(|(value, _)| *value == max_width)
        .map(|(_, label)| *label)
        .unwrap_or("1280 px — recommandé")
}

fn section_title(ui: &mut egui::Ui, text: &str) {
    ui.label(
        RichText::new(text)
            .size(11.5)
            .strong()
            .color(MUTED)
            .extra_letter_spacing(1.2),
    );
}

fn card(ui: &mut egui::Ui, add_contents: impl FnOnce(&mut egui::Ui)) {
    Frame::new()
        .fill(CARD)
        .stroke(Stroke::new(1.0, BORDER))
        .corner_radius(CornerRadius::same(16))
        .inner_margin(Margin::same(20))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            add_contents(ui);
        });
}

fn code_box(ui: &mut egui::Ui, code: u32) {
    Frame::new()
        .fill(FIELD_BG)
        .stroke(Stroke::new(1.0, Color32::from_rgb(52, 74, 128)))
        .corner_radius(CornerRadius::same(12))
        .inner_margin(Margin::symmetric(16, 12))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.vertical_centered(|ui| {
                ui.label(
                    RichText::new("CODE DE SÉCURITÉ")
                        .size(11.0)
                        .strong()
                        .color(MUTED)
                        .extra_letter_spacing(1.4),
                );
                ui.label(
                    RichText::new(display_code(code))
                        .font(FontId::monospace(38.0))
                        .strong()
                        .color(Color32::WHITE),
                );
            });
        });
}

fn status_pill(ui: &mut egui::Ui, label: &str, color: Color32) {
    Frame::new()
        .fill(Color32::from_rgba_unmultiplied(
            color.r(),
            color.g(),
            color.b(),
            26,
        ))
        .stroke(Stroke::new(
            1.0,
            Color32::from_rgba_unmultiplied(color.r(), color.g(), color.b(), 110),
        ))
        .corner_radius(CornerRadius::same(20))
        .inner_margin(Margin::symmetric(11, 5))
        .show(ui, |ui| {
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 6.0;
                let (dot_rect, _) = ui.allocate_exact_size(Vec2::splat(8.0), egui::Sense::hover());
                ui.painter().circle_filled(dot_rect.center(), 4.0, color);
                ui.label(RichText::new(label).size(12.5).strong().color(color));
            });
        });
}

fn error_banner(ui: &mut egui::Ui, message: &str) {
    Frame::new()
        .fill(DANGER_BG)
        .stroke(Stroke::new(1.0, DANGER_BORDER))
        .corner_radius(CornerRadius::same(10))
        .inner_margin(Margin::symmetric(12, 10))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.label(
                RichText::new(message)
                    .size(13.0)
                    .color(Color32::from_rgb(255, 176, 176)),
            );
        });
}

fn primary_button(ui: &mut egui::Ui, label: &str, enabled: bool) -> bool {
    let width = ui.available_width();
    let button = egui::Button::new(RichText::new(label).size(15.5).strong().color(if enabled {
        Color32::WHITE
    } else {
        Color32::from_rgb(200, 210, 230)
    }))
    .fill(if enabled { ACCENT } else { ACCENT_SOFT })
    .stroke(Stroke::NONE)
    .corner_radius(CornerRadius::same(10))
    .min_size(Vec2::new(width, 44.0));
    ui.add_enabled(enabled, button).clicked()
}

fn danger_button(ui: &mut egui::Ui, label: &str) -> bool {
    let width = ui.available_width();
    let button = egui::Button::new(
        RichText::new(label)
            .size(15.0)
            .strong()
            .color(Color32::from_rgb(255, 190, 190)),
    )
    .fill(DANGER_BG)
    .stroke(Stroke::new(1.0, DANGER_BORDER))
    .corner_radius(CornerRadius::same(10))
    .min_size(Vec2::new(width, 42.0));
    ui.add(button).clicked()
}

fn danger_button_small(ui: &mut egui::Ui, label: &str) -> bool {
    let button = egui::Button::new(
        RichText::new(label)
            .size(13.0)
            .strong()
            .color(Color32::from_rgb(255, 190, 190)),
    )
    .fill(DANGER_BG)
    .stroke(Stroke::new(1.0, DANGER_BORDER))
    .corner_radius(CornerRadius::same(9))
    .min_size(Vec2::new(106.0, 34.0));
    ui.add(button).clicked()
}

fn secondary_button(ui: &mut egui::Ui, label: &str) -> bool {
    let button = egui::Button::new(RichText::new(label).size(13.0).strong().color(TEXT))
        .fill(CARD_SOFT)
        .stroke(Stroke::new(1.0, BORDER))
        .corner_radius(CornerRadius::same(9))
        .min_size(Vec2::new(158.0, 34.0));
    ui.add(button).clicked()
}

fn small_button(ui: &mut egui::Ui, label: &str) -> bool {
    let button = egui::Button::new(RichText::new(label).size(12.5).color(TEXT))
        .fill(CARD_SOFT)
        .stroke(Stroke::new(1.0, BORDER))
        .corner_radius(CornerRadius::same(8))
        .min_size(Vec2::new(0.0, 28.0));
    ui.add(button).clicked()
}

/// Petit logo dessiné à la main : carré arrondi et symbole de diffusion.
fn draw_logo(painter: &egui::Painter, rect: egui::Rect) {
    painter.rect_filled(rect, CornerRadius::same(11), ACCENT);
    let origin = egui::pos2(
        rect.left() + rect.width() * 0.28,
        rect.bottom() - rect.height() * 0.25,
    );
    painter.circle_filled(origin, rect.width() * 0.065, Color32::WHITE);
    for (radius, width) in [(0.30, 2.6), (0.50, 2.1), (0.70, 1.6)] {
        let mut points = Vec::new();
        for step in 0..=14 {
            let angle = -std::f32::consts::FRAC_PI_2 * (step as f32 / 14.0);
            points.push(egui::pos2(
                origin.x + angle.cos() * rect.width() * radius,
                origin.y + angle.sin() * rect.width() * radius,
            ));
        }
        painter.add(egui::Shape::line(
            points,
            Stroke::new(width, Color32::from_white_alpha(235)),
        ));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fake_screen(width: usize, height: usize) -> egui::ColorImage {
        let mut rgba = Vec::with_capacity(width * height * 4);
        for y in 0..height {
            for x in 0..width {
                let r = (x * 255 / width.max(1)) as u8;
                let g = (y * 255 / height.max(1)) as u8;
                let b = 190u8.saturating_sub(((x + y) / 4) as u8);
                rgba.extend_from_slice(&[r, g, b, 255]);
            }
        }
        egui::ColorImage::from_rgba_unmultiplied([width, height], &rgba)
    }

    /// Rend les principaux écrans de l'interface dans `AIRCAST_SCREENSHOT_DIR`
    /// (par défaut `target/ui-shots`). Ignoré par défaut car il nécessite un
    /// backend Vulkan, éventuellement logiciel (Mesa lavapipe).
    #[test]
    #[ignore = "rendu hors écran : nécessite Vulkan (ex. lavapipe)"]
    fn render_ui_screenshots() {
        let out_dir = std::path::PathBuf::from(
            std::env::var("AIRCAST_SCREENSHOT_DIR")
                .unwrap_or_else(|_| "target/ui-shots".to_string()),
        );
        std::fs::create_dir_all(&out_dir).unwrap();

        let mut harness = egui_kittest::Harness::builder()
            .with_size(egui::vec2(1000.0, 700.0))
            .build_eframe(|cc| AirCastApp::new(cc));

        harness.state_mut().show_cursor = true;
        harness.run();
        harness
            .render()
            .unwrap()
            .save(out_dir.join("01-partage.png"))
            .unwrap();

        {
            let app = harness.state_mut();
            app.tab = Tab::Watch;
            app.discovered_hosts = vec![
                DiscoveredHost {
                    name: "PC Salon".to_string(),
                    ip: "192.168.1.20".parse().unwrap(),
                    port: 47800,
                },
                DiscoveredHost {
                    name: "Portable-Bureau".to_string(),
                    ip: "192.168.1.31".parse().unwrap(),
                    port: 47800,
                },
            ];
            app.address = "192.168.1.20:47800".to_string();
        }
        harness.run();
        harness
            .render()
            .unwrap()
            .save(out_dir.join("02-regarder.png"))
            .unwrap();

        let texture = harness.ctx.load_texture(
            "test-frame",
            fake_screen(320, 180),
            egui::TextureOptions::LINEAR,
        );
        {
            let app = harness.state_mut();
            app.tab = Tab::Watch;
            app.viewer_status = ViewerStatus::Streaming {
                server_name: "PC Salon".to_string(),
            };
            app.rx_fps = 30.0;
            app.rx_kbps = 4800.0;
            app.rx_last_res = Some((1280, 720));
            app.texture = Some(texture);
            app.texture_size = [320, 180];
        }
        harness.run();
        harness
            .render()
            .unwrap()
            .save(out_dir.join("03-diffusion.png"))
            .unwrap();

        harness.state_mut().fullscreen = true;
        harness.run();
        harness
            .render()
            .unwrap()
            .save(out_dir.join("04-plein-ecran.png"))
            .unwrap();

        {
            let app = harness.state_mut();
            app.fullscreen = false;
            app.tab = Tab::Share;
            app.viewer_status = ViewerStatus::Idle;
            app.texture = None;
            app.texture_size = [0, 0];
            app.show_update_dialog = true;
            app.update_state = UpdateState::Available(ReleaseInfo {
                version: "1.3.0".to_string(),
                notes: "• Nouvelles options de partage et de découverte réseau.\n• Fluidité jusqu'à 60 images/s et latence réduite.\n• Installation simplifiée sous Windows et Linux.".to_string(),
                html_url: update::RELEASES_URL.to_string(),
                assets: Vec::new(),
            });
        }
        harness.run();
        harness
            .render()
            .unwrap()
            .save(out_dir.join("05-mise-a-jour.png"))
            .unwrap();
    }
}
