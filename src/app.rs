//! Interface graphique (egui / eframe) d'AirCast.

use crate::audio::AudioStatus;
use crate::capture::{self, CaptureConfig, CaptureState, CaptureStatus, MonitorInfo, WindowInfo};
use crate::control::{ControlEvent, ControlKey, MouseButton, WHEEL_DETENT};
use crate::discovery::{self, DiscoveredHost, DiscoveryHandle};
use crate::host::{start_host, HostConfig, HostHandle};
use crate::net;
use crate::protocol::{display_code, parse_code, random_code};
use crate::settings::{self, RememberedHost, Settings, TrustedDevice};
use crate::theme::{self, Theme};
use crate::update::{self, CheckOutcome, InstallOutcome, ReleaseInfo, UpdateMsg};
use crate::viewer::{
    connect_viewer_with_auth, resolve_address, ViewerAuth, ViewerEvent, ViewerHandle,
};
use eframe::egui::{
    self, Align, Color32, CornerRadius, FontId, Frame, Layout, Margin, RichText, Stroke, Vec2,
};
use std::collections::HashSet;
use std::path::PathBuf;
use std::sync::{mpsc::Receiver, Arc, Mutex};
use std::time::{Duration, Instant};

fn th() -> Theme {
    theme::active()
}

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
    Settings,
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
    audio_status: AudioStatus,
    control_allowed: bool,
    control_reason: Option<String>,
    control_active: bool,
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
    share_audio: bool,
    remote_control: bool,
    port: u16,
    code: u32,
    host: Option<HostHandle>,
    host_error: Option<String>,
    // Autorisation du pare-feu Windows (hôte)
    firewall_rx: Option<Receiver<Result<(), String>>>,
    firewall_requesting: bool,
    firewall_ok: bool,
    firewall_error: Option<String>,
    // Configuration du spectateur et découverte locale
    discovery: Option<DiscoveryHandle>,
    discovered_hosts: Vec<DiscoveredHost>,
    address: String,
    viewer_code: String,
    viewer: Option<ViewerHandle>,
    viewer_status: ViewerStatus,
    /// Adresse canonique de la connexion spectateur en cours.
    viewer_target: Option<String>,
    texture: Option<egui::TextureHandle>,
    texture_size: [usize; 2],
    logo_texture: Option<egui::TextureHandle>,
    fullscreen: bool,
    /// Le spectateur a activé l'envoi de la souris et du clavier à l'hôte.
    control_engaged: bool,
    control_keys_down: HashSet<ControlKey>,
    control_buttons_down: HashSet<MouseButton>,
    control_wheel_accum: Vec2,
    /// Zone d'affichage réelle de la vidéo au dernier rendu (pour normaliser
    /// les coordonnées du pointeur).
    control_video_rect: Option<egui::Rect>,
    /// Zones de l'interface superposées à la vidéo (boutons de plein écran)
    /// dont les clics ne doivent pas être transmis à l'hôte.
    control_exclusions: Vec<egui::Rect>,
    focus_code: bool,
    // Statistiques de réception
    rx_window_start: Instant,
    rx_window_frames: u64,
    rx_window_bytes: u64,
    rx_fps: f32,
    rx_kbps: f32,
    rx_last_res: Option<(u32, u32)>,
    rx_audio_packets: u64,
    rx_audio_error: Option<String>,
    // Retour visuel des boutons « Copier »
    copied_at: Option<(Instant, String)>,
    // Réglages généraux
    check_updates_on_start: bool,
    autostart_enabled: bool,
    autostart_error: Option<String>,
    settings_saved_at: Option<Instant>,
    settings_error: Option<String>,
    theme_id: String,
    /// Nom personnalisé de l'appareil hôte (vide = nom système).
    device_name: String,
    /// Identifiant stable de cet appareil en tant qu'hôte.
    host_id: String,
    /// Liste des appareils autorisés, partagée avec le serveur de partage.
    trusted_devices: Arc<Mutex<Vec<TrustedDevice>>>,
    /// Hôtes mémorisés par ce PC pour se reconnecter sans code.
    remembered_hosts: Vec<RememberedHost>,
    // Mises à jour
    update_state: UpdateState,
    update_rx: Option<Receiver<UpdateMsg>>,
    update_generation: u64,
    update_checked_at: Option<Instant>,
    show_update_dialog: bool,
    ctx_handle: egui::Context,
}

impl AirCastApp {
    pub fn new(cc: &eframe::CreationContext<'_>) -> Self {
        let ctx = cc.egui_ctx.clone();
        let loaded = if cfg!(test) {
            Settings::default()
        } else {
            Settings::load()
        };
        theme::set_active(theme::by_id(&loaded.theme));
        setup_fonts(&ctx);
        setup_style(&ctx);
        let logo_texture = load_logo_texture(&ctx);
        let mut app = Self {
            tab: Tab::Share,
            monitors: Vec::new(),
            monitor_error: None,
            selected_monitor: None,
            windows: Vec::new(),
            window_error: None,
            selected_window: None,
            share_window: false,
            fps: loaded.fps,
            quality: loaded.quality,
            max_width: loaded.max_width,
            show_cursor: loaded.show_cursor,
            share_audio: loaded.share_audio,
            remote_control: loaded.remote_control,
            port: loaded.port,
            code: random_code(),
            host: None,
            host_error: None,
            firewall_rx: None,
            firewall_requesting: false,
            firewall_ok: false,
            firewall_error: None,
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
            viewer_target: None,
            texture: None,
            texture_size: [0, 0],
            logo_texture,
            fullscreen: false,
            control_engaged: false,
            control_keys_down: HashSet::new(),
            control_buttons_down: HashSet::new(),
            control_wheel_accum: Vec2::ZERO,
            control_video_rect: None,
            control_exclusions: Vec::new(),
            focus_code: false,
            rx_window_start: Instant::now(),
            rx_window_frames: 0,
            rx_window_bytes: 0,
            rx_fps: 0.0,
            rx_kbps: 0.0,
            rx_last_res: None,
            rx_audio_packets: 0,
            rx_audio_error: None,
            copied_at: None,
            check_updates_on_start: loaded.check_updates_on_start,
            autostart_enabled: if cfg!(test) {
                false
            } else {
                settings::autostart_enabled()
            },
            autostart_error: None,
            settings_saved_at: None,
            settings_error: None,
            theme_id: loaded.theme.clone(),
            device_name: loaded.device_name.clone(),
            host_id: if loaded.host_id.is_empty() {
                crate::protocol::random_host_id()
            } else {
                loaded.host_id.clone()
            },
            trusted_devices: Arc::new(Mutex::new(loaded.trusted_devices.clone())),
            remembered_hosts: loaded.remembered_hosts.clone(),
            update_state: UpdateState::Idle,
            update_rx: None,
            update_generation: 0,
            update_checked_at: None,
            show_update_dialog: false,
            ctx_handle: ctx,
        };
        app.refresh_monitors();
        app.refresh_windows();
        // Persiste immédiatement l'identifiant d'hôte généré au premier
        // lancement pour que les appareils mémorisés restent reconnus.
        if !cfg!(test) && loaded.host_id.is_empty() {
            let _ = app.current_settings().save();
        }
        // Vérification silencieuse au démarrage : le bandeau signale une
        // éventuelle nouvelle version sans interrompre l'utilisateur.
        if !cfg!(test) && app.check_updates_on_start {
            app.start_update_check();
        }
        app
    }

    fn current_settings(&self) -> Settings {
        Settings {
            fps: self.fps,
            quality: self.quality,
            max_width: self.max_width,
            show_cursor: self.show_cursor,
            share_audio: self.share_audio,
            remote_control: self.remote_control,
            port: self.port,
            check_updates_on_start: self.check_updates_on_start,
            theme: self.theme_id.clone(),
            device_name: settings::sanitize_device_name(&self.device_name),
            host_id: self.host_id.clone(),
            trusted_devices: self
                .trusted_devices
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .clone(),
            remembered_hosts: self.remembered_hosts.clone(),
        }
    }

    fn save_settings(&mut self) -> bool {
        match self.current_settings().save() {
            Ok(()) => {
                self.settings_error = None;
                self.settings_saved_at = Some(Instant::now());
                true
            }
            Err(message) => {
                self.settings_error = Some(message);
                false
            }
        }
    }

    fn reset_settings(&mut self) {
        let defaults = Settings::default();
        self.fps = defaults.fps;
        self.quality = defaults.quality;
        self.max_width = defaults.max_width;
        self.show_cursor = defaults.show_cursor;
        self.share_audio = defaults.share_audio;
        self.remote_control = defaults.remote_control;
        self.port = defaults.port;
        self.check_updates_on_start = defaults.check_updates_on_start;
        self.theme_id = defaults.theme.clone();
        self.device_name = defaults.device_name;
        theme::set_active(theme::by_id(&self.theme_id));
        setup_style(&self.ctx_handle);
        self.ctx_handle.request_repaint();
        self.settings_saved_at = None;
        self.settings_error = None;
    }

    fn apply_theme(&mut self, theme: Theme) {
        if self.theme_id == theme.id {
            return;
        }
        self.theme_id = theme.id.to_string();
        theme::set_active(theme);
        setup_style(&self.ctx_handle);
        self.ctx_handle.request_repaint();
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
                    self.host_error =
                        Some("Choisissez une fenêtre à partager dans la liste.".to_string());
                    return;
                }
            }
        } else {
            None
        };
        let config = HostConfig {
            port: self.port,
            code: self.code,
            device_name: net::resolve_device_name(&self.device_name),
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
            share_audio: self.share_audio,
            host_id: self.host_id.clone(),
            remote_control: self.remote_control,
            input_sink: None,
            trusted_devices: self.trusted_devices.clone(),
            persist_trust: !cfg!(test),
        };
        match start_host(config) {
            Ok(host) => {
                self.host = Some(host);
                self.start_firewall_setup();
            }
            Err(error) => self.host_error = Some(error),
        }
    }

    fn start_firewall_setup(&mut self) {
        if !cfg!(windows) || cfg!(test) || self.firewall_requesting || self.firewall_ok {
            return;
        }
        let (sender, receiver) = std::sync::mpsc::channel();
        self.firewall_requesting = true;
        self.firewall_error = None;
        self.firewall_rx = Some(receiver);
        let ctx = self.ctx_handle.clone();
        let spawned = std::thread::Builder::new()
            .name("aircast-firewall".to_string())
            .spawn(move || {
                let result = crate::firewall::ensure_host_rules();
                let _ = sender.send(result);
                ctx.request_repaint();
            });
        if spawned.is_err() {
            self.firewall_rx = None;
            self.firewall_requesting = false;
            self.firewall_error = Some(
                "Impossible de démarrer la demande d'autorisation du pare-feu Windows.".to_string(),
            );
        }
    }

    fn poll_firewall(&mut self) {
        let result = self
            .firewall_rx
            .as_ref()
            .and_then(|receiver| receiver.try_recv().ok());
        if let Some(result) = result {
            self.firewall_rx = None;
            self.firewall_requesting = false;
            match result {
                Ok(()) => {
                    self.firewall_ok = true;
                    self.firewall_error = None;
                }
                Err(message) => {
                    self.firewall_ok = false;
                    self.firewall_error = Some(message);
                }
            }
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
        self.rx_audio_packets = 0;
        self.rx_audio_error = None;
    }

    fn start_viewer(&mut self) {
        let Some(code) = parse_code(&self.viewer_code) else {
            self.viewer_status = ViewerStatus::Failed(
                "Saisissez le code de sécurité à 6 chiffres affiché sur le PC qui partage."
                    .to_string(),
            );
            return;
        };
        self.begin_viewer(ViewerAuth::Code(code));
    }

    fn start_remembered_viewer(&mut self, remembered: &RememberedHost) {
        if self.address.trim().is_empty() {
            self.address = remembered.address.clone();
        }
        self.begin_viewer(ViewerAuth::Token {
            host_id: remembered.host_id.clone(),
            token: remembered.token.clone(),
        });
    }

    fn begin_viewer(&mut self, auth: ViewerAuth) {
        let address = match resolve_address(&self.address) {
            Ok(address) => address,
            Err(error) => {
                self.viewer_status = ViewerStatus::Failed(error);
                return;
            }
        };
        self.disengage_control();
        self.reset_control_state();
        self.viewer = None;
        self.texture = None;
        self.texture_size = [0, 0];
        self.viewer_status = ViewerStatus::Connecting;
        self.viewer_target = Some(address.to_string());
        self.reset_rx_stats();
        let ctx = self.ctx_handle.clone();
        let client_name = net::device_name();
        self.viewer = Some(connect_viewer_with_auth(
            address,
            auth,
            &client_name,
            move || ctx.request_repaint(),
        ));
    }

    fn remembered_for_discovered(&self, host: &DiscoveredHost) -> Option<RememberedHost> {
        if let Some(host_id) = &host.host_id {
            if let Some(found) = self
                .remembered_hosts
                .iter()
                .find(|remembered| remembered.host_id == *host_id)
            {
                return Some(found.clone());
            }
        }
        let address = host.address();
        self.remembered_hosts
            .iter()
            .find(|remembered| remembered.address == address)
            .cloned()
    }

    fn remembered_for_input(&self, input: &str) -> Option<RememberedHost> {
        let trimmed = input.trim();
        if trimmed.is_empty() {
            return None;
        }
        if let Some(host) = self
            .discovered_hosts
            .iter()
            .find(|host| host.address() == trimmed)
        {
            if let Some(found) = self.remembered_for_discovered(host) {
                return Some(found);
            }
        }
        if let Ok(address) = resolve_address(trimmed) {
            let canonical = address.to_string();
            if let Some(found) = self
                .remembered_hosts
                .iter()
                .find(|remembered| remembered.address == canonical || remembered.address == trimmed)
            {
                return Some(found.clone());
            }
            if let Some(host) = self
                .discovered_hosts
                .iter()
                .find(|host| host.address() == canonical)
            {
                return self.remembered_for_discovered(host);
            }
        }
        self.remembered_hosts
            .iter()
            .find(|remembered| remembered.address == trimmed)
            .cloned()
    }

    fn persist_settings_background(&mut self) {
        if cfg!(test) {
            return;
        }
        if let Err(message) = self.current_settings().save() {
            self.settings_error = Some(message);
        }
    }

    fn remember_host(&mut self, pairing: crate::viewer::ViewerPairing, address: Option<String>) {
        if pairing.host_id.is_empty() || pairing.token.is_empty() {
            return;
        }
        let name = if pairing.host_name.trim().is_empty() {
            "PC AirCast".to_string()
        } else {
            settings::sanitize_device_name(&pairing.host_name)
        };
        if let Some(existing) = self
            .remembered_hosts
            .iter_mut()
            .find(|host| host.host_id == pairing.host_id)
        {
            existing.name = name;
            if let Some(address) = address.filter(|value| !value.is_empty()) {
                existing.address = address;
            }
            existing.token = pairing.token;
        } else {
            self.remembered_hosts.insert(
                0,
                RememberedHost {
                    host_id: pairing.host_id,
                    name,
                    address: address.unwrap_or_default(),
                    token: pairing.token,
                },
            );
            self.remembered_hosts
                .truncate(settings::MAX_REMEMBERED_HOSTS);
        }
        self.persist_settings_background();
    }

    fn persist_trust_list(&mut self) {
        let devices = self
            .trusted_devices
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone();
        if !cfg!(test) {
            match settings::persist_trust(&self.host_id, &devices) {
                Ok(()) => {
                    self.settings_error = None;
                    self.settings_saved_at = Some(Instant::now());
                }
                Err(message) => self.settings_error = Some(message),
            }
        }
    }

    fn disconnect_viewer(&mut self) {
        self.disengage_control();
        self.reset_control_state();
        self.viewer = None;
        self.viewer_status = ViewerStatus::Idle;
        self.texture = None;
        self.texture_size = [0, 0];
        self.viewer_target = None;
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

    /// Oublie toutes les touches et boutons suivis localement (sans envoi).
    fn reset_control_state(&mut self) {
        self.control_engaged = false;
        self.control_keys_down.clear();
        self.control_buttons_down.clear();
        self.control_wheel_accum = Vec2::ZERO;
        self.control_video_rect = None;
        self.control_exclusions.clear();
    }

    /// Relâche les touches et boutons encore enfoncés puis quitte le mode
    /// de contrôle à distance.
    fn disengage_control(&mut self) {
        if !self.control_engaged
            && self.control_keys_down.is_empty()
            && self.control_buttons_down.is_empty()
        {
            return;
        }
        let mut releases = Vec::new();
        for button in self.control_buttons_down.drain() {
            releases.push(ControlEvent::MouseButton {
                button,
                pressed: false,
            });
        }
        for key in self.control_keys_down.drain() {
            releases.push(ControlEvent::Key {
                key,
                pressed: false,
            });
        }
        if let Some(viewer) = &self.viewer {
            for event in releases {
                viewer.send_control(event);
            }
        }
        self.control_engaged = false;
        self.control_wheel_accum = Vec2::ZERO;
    }

    fn toggle_control(&mut self) {
        if self.control_engaged {
            self.disengage_control();
        } else if self
            .viewer
            .as_ref()
            .is_some_and(|viewer| viewer.control_allowed())
        {
            self.control_engaged = true;
        }
    }

    /// Envoie au spectateur les événements d'entrée capturés par egui lorsque
    /// le contrôle à distance est activé. Les événements clavier et ceux
    /// situés dans la zone vidéo sont consommés pour ne pas piloter l'interface
    /// locale ; les boutons de l'interface restent utilisables.
    fn capture_control_events(&mut self, ctx: &egui::Context) {
        if !self.control_engaged {
            return;
        }
        let allowed = self
            .viewer
            .as_ref()
            .is_some_and(|viewer| viewer.control_allowed());
        if !allowed {
            self.disengage_control();
            return;
        }
        let Some(video_rect) = self.control_video_rect else {
            return;
        };
        if video_rect.width() <= 0.0 || video_rect.height() <= 0.0 {
            return;
        }
        let exclusions = self.control_exclusions.clone();
        let events = ctx.input_mut(|input| std::mem::take(&mut input.events));
        let mut keep = Vec::with_capacity(events.len());
        let mut outgoing: Vec<ControlEvent> = Vec::new();
        let mut pointer_pos = ctx.input(|input| input.pointer.hover_pos());
        let over_video = |pos: egui::Pos2| {
            video_rect.contains(pos) && !exclusions.iter().any(|excluded| excluded.contains(pos))
        };
        for event in events {
            match event {
                egui::Event::Key {
                    key,
                    physical_key,
                    pressed,
                    repeat,
                    modifiers,
                } => {
                    let mapped = crate::control::control_key_from_egui(key)
                        .or_else(|| physical_key.and_then(crate::control::control_key_from_egui));
                    if let Some(control_key) = mapped {
                        if pressed {
                            if self.control_keys_down.contains(&control_key) {
                                if repeat && !control_key.is_modifier() {
                                    outgoing.push(ControlEvent::Key {
                                        key: control_key,
                                        pressed: false,
                                    });
                                    outgoing.push(ControlEvent::Key {
                                        key: control_key,
                                        pressed: true,
                                    });
                                }
                            } else {
                                self.control_keys_down.insert(control_key);
                                outgoing.push(ControlEvent::Key {
                                    key: control_key,
                                    pressed: true,
                                });
                            }
                        } else if self.control_keys_down.remove(&control_key) {
                            outgoing.push(ControlEvent::Key {
                                key: control_key,
                                pressed: false,
                            });
                        }
                    }
                    // Toujours consommé : le clavier pilote le PC hôte.
                    let _ = modifiers;
                }
                egui::Event::Text(_)
                | egui::Event::Copy
                | egui::Event::Cut
                | egui::Event::Paste(_)
                | egui::Event::PasteImage(_)
                | egui::Event::MiddleClickPaste { .. } => {}
                egui::Event::PointerMoved(pos) => {
                    pointer_pos = Some(pos);
                    if !self.control_buttons_down.is_empty() {
                        if let Some((x, y)) = normalize_pointer(pos, video_rect) {
                            outgoing.push(ControlEvent::PointerMove { x, y });
                        }
                    } else if over_video(pos) {
                        if let Some((x, y)) = normalize_pointer(pos, video_rect) {
                            outgoing.push(ControlEvent::PointerMove { x, y });
                        }
                    } else {
                        keep.push(egui::Event::PointerMoved(pos));
                    }
                }
                egui::Event::PointerButton {
                    pos,
                    button,
                    pressed,
                    modifiers,
                } => {
                    let mouse_button = match button {
                        egui::PointerButton::Primary => MouseButton::Left,
                        egui::PointerButton::Secondary => MouseButton::Right,
                        egui::PointerButton::Middle => MouseButton::Middle,
                        egui::PointerButton::Extra1 => MouseButton::Back,
                        egui::PointerButton::Extra2 => MouseButton::Forward,
                    };
                    if pressed && over_video(pos) {
                        if let Some((x, y)) = normalize_pointer(pos, video_rect) {
                            outgoing.push(ControlEvent::PointerMove { x, y });
                        }
                        self.control_buttons_down.insert(mouse_button);
                        outgoing.push(ControlEvent::MouseButton {
                            button: mouse_button,
                            pressed: true,
                        });
                    } else if !pressed && self.control_buttons_down.remove(&mouse_button) {
                        if let Some((x, y)) = normalize_pointer(pos, video_rect) {
                            outgoing.push(ControlEvent::PointerMove { x, y });
                        }
                        outgoing.push(ControlEvent::MouseButton {
                            button: mouse_button,
                            pressed: false,
                        });
                    } else {
                        keep.push(egui::Event::PointerButton {
                            pos,
                            button,
                            pressed,
                            modifiers,
                        });
                    }
                }
                egui::Event::MouseWheel {
                    unit,
                    delta,
                    phase,
                    source,
                    modifiers,
                } => {
                    let pos = pointer_pos.or_else(|| ctx.input(|input| input.pointer.hover_pos()));
                    if pos.is_some_and(over_video) {
                        let (dx, dy) = wheel_detents(unit, delta, &mut self.control_wheel_accum);
                        if dx != 0 || dy != 0 {
                            outgoing.push(ControlEvent::Wheel { dx, dy });
                        }
                    } else {
                        keep.push(egui::Event::MouseWheel {
                            unit,
                            delta,
                            phase,
                            source,
                            modifiers,
                        });
                    }
                }
                egui::Event::WindowFocused(false) => {
                    // Perte de focus : relâche tout pour éviter les touches bloquées.
                    for button in self.control_buttons_down.drain() {
                        outgoing.push(ControlEvent::MouseButton {
                            button,
                            pressed: false,
                        });
                    }
                    for key in self.control_keys_down.drain() {
                        outgoing.push(ControlEvent::Key {
                            key,
                            pressed: false,
                        });
                    }
                    keep.push(egui::Event::WindowFocused(false));
                }
                other => keep.push(other),
            }
        }
        ctx.input_mut(|input| {
            input.events = keep;
            if self.control_engaged {
                input.smooth_scroll_delta = Vec2::ZERO;
            }
        });
        if let Some(viewer) = &self.viewer {
            for event in outgoing {
                viewer.send_control(event);
            }
        }
    }

    fn video_display_rect(&self, area: egui::Rect) -> Option<egui::Rect> {
        let _texture = self.texture.as_ref()?;
        let (tex_w, tex_h) = (self.texture_size[0] as f32, self.texture_size[1] as f32);
        if tex_w <= 0.0 || tex_h <= 0.0 || area.width() <= 0.0 || area.height() <= 0.0 {
            return None;
        }
        let scale = (area.width() / tex_w).min(area.height() / tex_h);
        if !scale.is_finite() || scale <= 0.0 {
            return None;
        }
        Some(egui::Rect::from_center_size(
            area.center(),
            Vec2::new(tex_w * scale, tex_h * scale),
        ))
    }

    fn poll_viewer(&mut self, ctx: &egui::Context) {
        let mut events = Vec::new();
        let mut latest_frame = None;
        let mut audio_packets = None;
        let mut audio_error = None;
        let mut control_allowed = false;
        if let Some(viewer) = &self.viewer {
            while let Ok(event) = viewer.events.try_recv() {
                events.push(event);
            }
            // Une seule trame est conservée par le spectateur : on affiche
            // toujours la plus récente et on saute les images intermédiaires.
            latest_frame = viewer.take_frame();
            audio_packets = Some(viewer.audio_packets());
            audio_error = viewer.audio_error();
            control_allowed = viewer.control_allowed();
        }
        if let Some(packets) = audio_packets {
            self.rx_audio_packets = packets;
            self.rx_audio_error = audio_error;
        }
        let mut error: Option<String> = None;
        let mut pairing: Option<crate::viewer::ViewerPairing> = None;
        let mut rejected_host: Option<String> = None;
        for event in events {
            match event {
                ViewerEvent::Connected {
                    server_name,
                    pairing: connected_pairing,
                } => {
                    if connected_pairing.is_some() {
                        pairing = connected_pairing;
                    }
                    self.reset_control_state();
                    self.viewer_status = ViewerStatus::Streaming { server_name };
                    self.rx_window_start = Instant::now();
                    self.rx_window_frames = 0;
                    self.rx_window_bytes = 0;
                    self.rx_fps = 0.0;
                    self.rx_kbps = 0.0;
                }
                ViewerEvent::TokenRejected { host_id } => {
                    rejected_host = Some(host_id);
                }
                ViewerEvent::Error(message) => error = Some(message),
            }
        }
        if let Some(host_id) = rejected_host {
            self.remembered_hosts
                .retain(|remembered| remembered.host_id != host_id);
            if self.remembered_hosts.is_empty() {
                self.settings_saved_at = None;
            }
            self.persist_settings_background();
        }
        if let Some(pairing) = pairing {
            let address = self.viewer_target.clone();
            self.remember_host(pairing, address);
        }

        if let Some(message) = error {
            if self.viewer_status != ViewerStatus::Idle {
                self.disengage_control();
                self.reset_control_state();
                self.viewer = None;
                self.texture = None;
                self.texture_size = [0, 0];
                self.viewer_status = ViewerStatus::Failed(message);
                self.set_fullscreen(ctx, false);
            }
            return;
        }
        if self.control_engaged && !control_allowed {
            self.disengage_control();
            self.reset_control_state();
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
                    self.update_checked_at = Some(Instant::now());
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

    fn show_update_dialog(&mut self, ctx: &egui::Context) {
        let mut open = self.show_update_dialog;
        egui::Window::new("Mise à jour")
            .open(&mut open)
            .collapsible(false)
            .resizable(false)
            .anchor(egui::Align2::RIGHT_TOP, [-24.0, 70.0])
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
                RichText::new(format!("AirCast {}", update::CURRENT_VERSION))
                    .size(18.0)
                    .strong()
                    .family(bold_family()),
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
                            .color(th().muted),
                    );
                });
            }
            UpdateState::UpToDate { latest } => {
                ui.label(
                    RichText::new(format!("Vous utilisez la dernière version ({latest})."))
                        .size(14.0)
                        .color(th().success),
                );
                ui.add_space(6.0);
                ui.label(
                    RichText::new("AirCast vérifie les mises à jour auprès de GitHub.")
                        .size(12.5)
                        .color(th().muted),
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
                        .family(bold_family())
                        .color(th().success),
                );
                if !release.notes.is_empty() {
                    ui.add_space(8.0);
                    Frame::new()
                        .fill(th().field_bg)
                        .stroke(Stroke::new(1.0, th().border))
                        .corner_radius(CornerRadius::same(10))
                        .inner_margin(Margin::same(12))
                        .show(ui, |ui| {
                            ui.set_width(ui.available_width());
                            egui::ScrollArea::vertical()
                                .max_height(190.0)
                                .show(ui, |ui| {
                                    ui.label(
                                        RichText::new(&release.notes).size(12.5).color(th().text),
                                    );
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
                            .color(th().muted),
                    );
                });
                ui.add_space(8.0);
                ui.label(
                    RichText::new(
                        "La mise à jour sera installée automatiquement dès la fin du téléchargement.",
                    )
                    .size(12.5)
                    .color(th().muted),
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
                        .family(bold_family())
                        .color(th().success),
                );
                ui.add_space(4.0);
                ui.label(
                    RichText::new(path.display().to_string())
                        .font(FontId::monospace(11.5))
                        .color(th().muted),
                );
                ui.add_space(8.0);
                Frame::new()
                    .fill(th().field_bg)
                    .stroke(Stroke::new(1.0, th().border))
                    .corner_radius(CornerRadius::same(10))
                    .inner_margin(Margin::same(12))
                    .show(ui, |ui| {
                        ui.set_width(ui.available_width());
                        ui.label(RichText::new(instructions).size(12.5).color(th().text));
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
                        .color(th().muted),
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

    fn show_update_badge(&mut self, ui: &mut egui::Ui) {
        let version = match &self.update_state {
            UpdateState::Available(release) => Some(release.version.clone()),
            _ => None,
        };
        if let Some(version) = version {
            let label = format!("Mise à jour {version}");
            if painted_button(
                ui,
                &label,
                Some(Icon::Download),
                th().accent,
                Stroke::NONE,
                th().accent_text,
                Vec2::new(148.0, 32.0),
                12.5,
            )
            .clicked()
            {
                self.show_update_dialog = true;
            }
        }
    }

    fn show_header(&mut self, ui: &mut egui::Ui) {
        egui::Panel::top("header")
            .frame(
                Frame::new()
                    .fill(th().header_bg)
                    .inner_margin(Margin::symmetric(18, 10))
                    .stroke(Stroke::new(1.0, th().border_soft)),
            )
            .show(ui, |ui| {
                ui.horizontal(|ui| {
                    let (rect, _) = ui.allocate_exact_size(Vec2::splat(34.0), egui::Sense::hover());
                    draw_logo(ui.painter(), rect, self.logo_texture.as_ref());
                    ui.add_space(4.0);
                    ui.vertical(|ui| {
                        ui.add_space(1.0);
                        ui.label(
                            RichText::new("AirCast")
                                .size(18.5)
                                .strong()
                                .family(bold_family())
                                .color(th().text),
                        );
                        ui.label(
                            RichText::new("Partage d'écran local")
                                .size(11.0)
                                .color(th().muted),
                        );
                    });
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        let (rect, _) =
                            ui.allocate_exact_size(Vec2::splat(24.0), egui::Sense::hover());
                        draw_icon(
                            ui.painter(),
                            Icon::Wifi,
                            rect.center(),
                            18.0,
                            if self.host.is_some() {
                                th().success
                            } else {
                                th().muted
                            },
                        );
                        ui.add_space(4.0);
                        self.show_update_badge(ui);
                    });
                });
            });
    }

    fn show_sidebar(&mut self, ui: &mut egui::Ui) {
        egui::Panel::left("sidebar")
            .exact_size(150.0)
            .resizable(false)
            .frame(
                Frame::new()
                    .fill(th().sidebar_bg)
                    .inner_margin(Margin::symmetric(10, 14))
                    .stroke(Stroke::new(1.0, th().border_soft)),
            )
            .show(ui, |ui| {
                ui.add_space(2.0);
                self.sidebar_item(ui, Tab::Share, "Partager", Icon::Monitor);
                ui.add_space(6.0);
                self.sidebar_item(ui, Tab::Watch, "Regarder", Icon::MonitorPlay);
                ui.add_space(6.0);
                self.sidebar_item(ui, Tab::Settings, "Réglages", Icon::Gear);
                ui.with_layout(Layout::bottom_up(Align::Center), |ui| {
                    ui.label(
                        RichText::new(format!("v{}", update::CURRENT_VERSION))
                            .size(11.0)
                            .color(th().muted),
                    );
                });
            });
    }

    fn sidebar_item(&mut self, ui: &mut egui::Ui, tab: Tab, label: &str, icon: Icon) {
        let selected = self.tab == tab;
        let size = Vec2::new(ui.available_width(), 64.0);
        let (rect, response) = ui.allocate_exact_size(size, egui::Sense::click());
        let hovered = response.hovered();
        let bg = if selected {
            th().selected_bg
        } else if hovered {
            th().hover_bg
        } else {
            Color32::TRANSPARENT
        };
        let painter = ui.painter();
        if bg != Color32::TRANSPARENT {
            painter.rect_filled(rect, CornerRadius::same(10), bg);
        }
        let icon_color = if selected { th().accent } else { th().muted };
        draw_icon(
            painter,
            icon,
            egui::pos2(rect.center().x, rect.top() + 22.0),
            19.0,
            icon_color,
        );
        painter.text(
            egui::pos2(rect.center().x, rect.top() + 47.0),
            egui::Align2::CENTER_CENTER,
            label,
            FontId::proportional(11.5),
            if selected { th().text } else { th().muted },
        );
        if response.clicked() && !selected {
            self.switch_tab(tab);
        }
    }

    fn switch_tab(&mut self, tab: Tab) {
        self.tab = tab;
        if tab != Tab::Watch && self.fullscreen {
            let ctx = self.ctx_handle.clone();
            self.set_fullscreen(&ctx, false);
        }
    }

    fn show_share(&mut self, ui: &mut egui::Ui) {
        page_heading(ui, "PARTAGER MON ÉCRAN", "Diffuser votre écran", None);
        let sharing = self.host.is_some();
        let total_width = ui.available_width();
        let gap = 16.0;
        let left_width = ((total_width - gap) * 0.46).max(300.0);
        let right_width = (total_width - gap - left_width).max(300.0);

        ui.horizontal_top(|ui| {
            ui.vertical(|ui| {
                ui.set_width(left_width);
                self.share_code_card(ui, sharing);
            });
            ui.add_space(gap);
            ui.vertical(|ui| {
                ui.set_width(right_width);
                self.share_settings_card(ui, sharing);
            });
        });
    }

    fn share_code_card(&mut self, ui: &mut egui::Ui, sharing: bool) {
        let host_view = self.host.as_ref().map(|host| HostViewInfo {
            port: host.port(),
            code: host.code(),
            viewers: host.viewers(),
            status: host.capture_status(),
            frames_sent: host.frames_sent(),
            bytes_sent: host.bytes_sent(),
            audio_status: host.audio_status(),
            control_allowed: host.remote_control_allowed(),
            control_reason: host.remote_control_reason(),
            control_active: host.remote_control_active(),
        });
        let port = host_view
            .as_ref()
            .map(|host| host.port)
            .unwrap_or(self.port);
        let code = host_view
            .as_ref()
            .map(|host| host.code)
            .unwrap_or(self.code);
        let addresses = net::local_ipv4_addresses();
        let primary_address = addresses
            .first()
            .map(|ip| format!("{ip}:{port}"))
            .unwrap_or_else(|| format!("127.0.0.1:{port}"));

        card(ui, |ui| {
            card_title(ui, "Code de sécurité & Adresse");
            ui.add_space(10.0);

            Frame::new()
                .fill(th().field_bg)
                .stroke(Stroke::new(1.0, th().border))
                .corner_radius(CornerRadius::same(10))
                .inner_margin(Margin::symmetric(14, 12))
                .show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    ui.vertical_centered(|ui| {
                        ui.label(
                            RichText::new("CODE DE SÉCURITÉ")
                                .size(11.0)
                                .strong()
                                .family(bold_family())
                                .color(th().muted)
                                .extra_letter_spacing(1.4),
                        );
                        ui.add_space(2.0);
                        ui.label(
                            RichText::new(display_code(code))
                                .font(FontId::monospace(36.0))
                                .strong()
                                .family(bold_mono_family())
                                .color(th().text),
                        );
                        ui.add_space(6.0);
                        ui.add_enabled_ui(!sharing, |ui| {
                            if painted_button(
                                ui,
                                "Régénérer",
                                Some(Icon::Refresh),
                                th().card_soft,
                                Stroke::new(1.0, th().border),
                                th().text,
                                Vec2::new(126.0, 28.0),
                                12.5,
                            )
                            .clicked()
                            {
                                self.code = random_code();
                            }
                        });
                    });
                });

            ui.add_space(10.0);
            ui.label(
                RichText::new("ADRESSE DE CE PC :")
                    .size(11.0)
                    .strong()
                    .family(bold_family())
                    .color(th().muted)
                    .extra_letter_spacing(1.0),
            );
            ui.add_space(1.0);
            ui.label(
                RichText::new(&primary_address)
                    .font(FontId::monospace(15.5))
                    .strong()
                    .family(bold_mono_family())
                    .color(th().text),
            );
            if addresses.len() > 1 {
                ui.label(
                    RichText::new(format!("Autre adresse : {}:{}", addresses[1], port))
                        .size(11.5)
                        .color(th().muted),
                );
            }
            ui.add_space(4.0);
            ui.label(
                RichText::new(format!(
                    "Nom affiché aux spectateurs : {}",
                    net::resolve_device_name(&self.device_name)
                ))
                .size(11.5)
                .color(th().muted),
            );
            ui.add_space(6.0);
            if painted_button(
                ui,
                "Copier",
                Some(Icon::Copy),
                th().card_soft,
                Stroke::new(1.0, th().border),
                th().text,
                Vec2::new(ui.available_width(), 32.0),
                13.0,
            )
            .clicked()
            {
                ui.ctx().copy_text(primary_address.clone());
                self.copied_at = Some((Instant::now(), primary_address.clone()));
            }

            ui.add_space(12.0);
            match &host_view {
                Some(info) => {
                    let (state_label, state_color) = match &info.status.state {
                        CaptureState::Starting => ("Démarrage…", th().warning),
                        CaptureState::Running { .. } => ("En diffusion", th().success),
                        CaptureState::Error(_) => ("Capture impossible", th().danger),
                        CaptureState::Stopped => ("Arrêté", th().muted),
                    };
                    ui.horizontal(|ui| {
                        status_pill(ui, state_label, state_color);
                        ui.label(
                            RichText::new(match info.viewers {
                                0 => "En attente de connexion…".to_string(),
                                1 => "1 spectateur connecté".to_string(),
                                n => format!("{n} spectateurs connectés"),
                            })
                            .size(12.5)
                            .color(if info.viewers > 0 {
                                th().text
                            } else {
                                th().muted
                            }),
                        );
                    });
                    match &info.status.state {
                        CaptureState::Running { width, height } => {
                            ui.label(
                                RichText::new(format!(
                                    "Envoi : {:.1} images/s · {:.0} kb/s · {}×{}",
                                    info.status.fps, info.status.kbps, width, height
                                ))
                                .size(12.5)
                                .color(th().muted),
                            );
                            ui.label(
                                RichText::new(format!(
                                    "Depuis le démarrage : {} images · {:.1} Mo envoyés",
                                    info.frames_sent,
                                    info.bytes_sent as f64 / 1_048_576.0
                                ))
                                .size(11.5)
                                .color(th().muted),
                            );
                        }
                        CaptureState::Starting => {
                            ui.horizontal(|ui| {
                                ui.spinner();
                                ui.label(
                                    RichText::new("Initialisation de la capture…")
                                        .size(12.5)
                                        .color(th().muted),
                                );
                            });
                        }
                        CaptureState::Error(message) => {
                            ui.add_space(4.0);
                            error_banner(ui, message);
                            ui.label(
                                RichText::new(
                                    "Arrêtez le partage puis relancez-le après avoir résolu le problème.",
                                )
                                .size(11.5)
                                .color(th().muted),
                            );
                        }
                        CaptureState::Stopped => {}
                    }
                    ui.add_space(8.0);
                    let (audio_label, audio_color, audio_detail) = match &info.audio_status {
                        AudioStatus::Disabled => ("Audio du système : désactivé", th().muted, None),
                        AudioStatus::Starting => {
                            ("Audio du système : démarrage…", th().warning, None)
                        }
                        AudioStatus::Active => ("Audio du système : partagé", th().success, None),
                        AudioStatus::Unavailable(message) | AudioStatus::Error(message) => (
                            "Audio du système : indisponible",
                            th().warning,
                            Some(message.clone()),
                        ),
                    };
                    ui.horizontal(|ui| {
                        let (dot, _) =
                            ui.allocate_exact_size(Vec2::splat(8.0), egui::Sense::hover());
                        ui.painter().circle_filled(dot.center(), 3.0, audio_color);
                        ui.label(RichText::new(audio_label).size(12.5).color(audio_color));
                    });
                    if let Some(detail) = audio_detail {
                        ui.label(RichText::new(detail).size(11.0).color(th().muted));
                    }
                    if info.control_allowed {
                        ui.add_space(4.0);
                        ui.horizontal(|ui| {
                            let (dot, _) =
                                ui.allocate_exact_size(Vec2::splat(8.0), egui::Sense::hover());
                            ui.painter().circle_filled(
                                dot.center(),
                                3.0,
                                if info.control_active {
                                    th().warning
                                } else {
                                    th().muted
                                },
                            );
                            ui.label(
                                RichText::new(if info.control_active {
                                    "Contrôle à distance actif (souris et clavier)"
                                } else {
                                    "Contrôle à distance autorisé (souris et clavier)"
                                })
                                .size(12.5)
                                .color(if info.control_active {
                                    th().warning
                                } else {
                                    th().text
                                }),
                            );
                        });
                    } else if let Some(reason) = &info.control_reason {
                        ui.add_space(4.0);
                        ui.label(
                            RichText::new(format!("Contrôle à distance indisponible : {reason}"))
                                .size(11.5)
                                .color(th().warning),
                        );
                    }
                    #[cfg(windows)]
                    {
                        if self.firewall_requesting {
                            ui.add_space(6.0);
                            ui.horizontal(|ui| {
                                ui.spinner();
                                ui.label(
                                    RichText::new(
                                        "Pare-feu Windows : demande d'autorisation en cours…",
                                    )
                                    .size(11.5)
                                    .color(th().muted),
                                );
                            });
                        } else if let Some(message) = &self.firewall_error {
                            ui.add_space(6.0);
                            error_banner(ui, message);
                            ui.add_space(4.0);
                            if painted_button(
                                ui,
                                "Autoriser dans le pare-feu Windows",
                                Some(Icon::Check),
                                th().card_soft,
                                Stroke::new(1.0, th().border),
                                th().text,
                                Vec2::new(ui.available_width(), 30.0),
                                12.5,
                            )
                            .clicked()
                            {
                                self.start_firewall_setup();
                            }
                        } else if self.firewall_ok {
                            ui.add_space(6.0);
                            ui.label(
                                RichText::new("Pare-feu Windows : autorisé pour le réseau local")
                                    .size(11.5)
                                    .color(th().success),
                            );
                        }
                    }
                    ui.add_space(10.0);
                    if painted_button(
                        ui,
                        "Arrêter le partage",
                        Some(Icon::Stop),
                        th().danger_bg,
                        Stroke::new(1.0, th().danger_border),
                        th().danger_text,
                        Vec2::new(ui.available_width(), 42.0),
                        15.0,
                    )
                    .clicked()
                    {
                        self.stop_host();
                    }
                }
                None => {
                    if painted_button(
                        ui,
                        "Démarrer le partage",
                        Some(Icon::Play),
                        th().accent,
                        Stroke::NONE,
                        th().accent_text,
                        Vec2::new(ui.available_width(), 44.0),
                        15.0,
                    )
                    .clicked()
                    {
                        self.start_host();
                    }
                    ui.add_space(8.0);
                    ui.vertical_centered(|ui| {
                        ui.label(
                            RichText::new("Prêt à diffuser — En attente de connexion…")
                                .size(11.5)
                                .color(th().muted),
                        );
                    });
                    if let Some(error) = &self.host_error {
                        ui.add_space(8.0);
                        error_banner(ui, error);
                    }
                }
            }
        });
    }

    fn share_settings_card(&mut self, ui: &mut egui::Ui, sharing: bool) {
        card(ui, |ui| {
            card_title(ui, "Écran & Résolution");
            ui.add_space(8.0);
            ui.add_enabled_ui(!sharing, |ui| {
                let source_label = field_label(ui, "Source :");
                let source_combo = egui::ComboBox::from_id_salt("share-source")
                    .width(ui.available_width())
                    .selected_text(
                        RichText::new(if self.share_window {
                            "Application (fenêtre)"
                        } else {
                            "Écran complet"
                        })
                        .size(13.0),
                    )
                    .show_ui(ui, |ui| {
                        ui.selectable_value(&mut self.share_window, false, "Écran complet");
                        ui.selectable_value(
                            &mut self.share_window,
                            true,
                            "Application (fenêtre)",
                        );
                    });
                source_combo.response.labelled_by(source_label.id);
                ui.add_space(6.0);

                if self.share_window {
                    let window_label = field_label(ui, "Fenêtre à partager :");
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
                    let window_combo = egui::ComboBox::from_id_salt("window-select")
                        .width(ui.available_width())
                        .selected_text(RichText::new(selected_label).size(13.0))
                        .show_ui(ui, |ui| {
                            for window in &self.windows {
                                ui.selectable_value(
                                    &mut self.selected_window,
                                    Some(window.id),
                                    window.label(),
                                );
                            }
                        });
                    window_combo.response.labelled_by(window_label.id);
                    ui.add_space(4.0);
                    if painted_button(
                        ui,
                        "Actualiser",
                        Some(Icon::Refresh),
                        th().card_soft,
                        Stroke::new(1.0, th().border),
                        th().text,
                        Vec2::new(ui.available_width(), 30.0),
                        12.5,
                    )
                    .clicked()
                    {
                        self.refresh_windows();
                    }
                    if let Some(error) = &self.window_error {
                        ui.add_space(4.0);
                        ui.label(RichText::new(error).size(12.0).color(th().danger));
                    } else if self.windows.is_empty() {
                        ui.add_space(4.0);
                        ui.label(
                            RichText::new(
                                "Aucune fenêtre partageable détectée. Sous Linux Wayland, la capture de fenêtres dépend du compositeur (KDE Plasma la prend en charge).",
                            )
                            .size(11.5)
                            .color(th().muted),
                        );
                    }
                } else {
                    let monitor_label = field_label(ui, "Écran à partager :");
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
                    let monitor_combo = egui::ComboBox::from_id_salt("monitor-select")
                        .width(ui.available_width())
                        .selected_text(RichText::new(selected_label).size(13.0))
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
                    monitor_combo.response.labelled_by(monitor_label.id);
                    ui.add_space(4.0);
                    if painted_button(
                        ui,
                        "Actualiser",
                        Some(Icon::Refresh),
                        th().card_soft,
                        Stroke::new(1.0, th().border),
                        th().text,
                        Vec2::new(ui.available_width(), 30.0),
                        12.5,
                    )
                    .clicked()
                    {
                        self.refresh_monitors();
                    }
                    if let Some(error) = &self.monitor_error {
                        ui.add_space(4.0);
                        ui.label(RichText::new(error).size(12.0).color(th().danger));
                    }
                }

                ui.add_space(8.0);
                let resolution_label = field_label(ui, "Résolution max :");
                let resolution_combo = egui::ComboBox::from_id_salt("max-width-select")
                    .width(ui.available_width())
                    .selected_text(RichText::new(max_width_label(self.max_width)).size(13.0))
                    .show_ui(ui, |ui| {
                        for (value, label) in MAX_WIDTH_OPTIONS {
                            ui.selectable_value(&mut self.max_width, value, label);
                        }
                    });
                resolution_combo.response.labelled_by(resolution_label.id);

                ui.add_space(8.0);
                let mut fps = self.fps.clamp(5, 60);
                let fps_label = format!("{fps} i/s");
                slider_row(ui, "Fluidité :", &mut fps, 5..=60, fps_label);
                self.fps = fps;
                ui.add_space(4.0);
                let mut quality = self.quality.clamp(30, 90) as u32;
                let quality_label = format!("{quality} %");
                slider_row(ui, "Qualité d'image :", &mut quality, 30..=90, quality_label);
                self.quality = quality as u8;

                ui.add_space(6.0);
                painted_checkbox(
                    ui,
                    &mut self.show_cursor,
                    "Afficher le curseur de la souris",
                );
                ui.add_space(2.0);
                painted_checkbox(
                    ui,
                    &mut self.share_audio,
                    "Partager l'audio du système",
                );
                ui.label(
                    RichText::new(
                        "Envoie le son de votre PC aux spectateurs récents (AirCast 1.4+).",
                    )
                    .size(11.0)
                    .color(th().muted),
                );
                ui.add_space(4.0);
                painted_checkbox(
                    ui,
                    &mut self.remote_control,
                    "Autoriser le contrôle à distance (souris et clavier)",
                );
                ui.label(
                    RichText::new(
                        "Permet aux spectateurs récents (AirCast 1.4.4+) de piloter la souris et le clavier de ce PC pendant le partage.",
                    )
                    .size(11.0)
                    .color(th().muted),
                );
                if let Some(limitation) = crate::control::platform_limitation() {
                    ui.label(
                        RichText::new(limitation)
                            .size(11.0)
                            .color(th().warning),
                    );
                }
                ui.add_space(2.0);
                ui.horizontal(|ui| {
                    let port_label = ui.label(RichText::new("Port TCP").size(12.5).color(th().muted));
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        ui.add(
                            egui::DragValue::new(&mut self.port)
                                .range(1024..=65535)
                                .speed(1.0),
                        )
                        .labelled_by(port_label.id);
                    });
                });
            });
            ui.add_space(8.0);
            ui.label(
                RichText::new(
                    "Sous Linux Wayland, le système peut demander l'autorisation de partager l'écran ou la fenêtre au démarrage.",
                )
                .size(11.5)
                .color(th().muted),
            );
        });
    }

    fn show_watch(&mut self, ui: &mut egui::Ui) {
        if matches!(self.viewer_status, ViewerStatus::Streaming { .. }) {
            self.show_streaming(ui);
            return;
        }

        let card_width = ui.available_width().min(640.0);
        let side_space = ((ui.available_width() - card_width) * 0.5).max(0.0);
        ui.horizontal_top(|ui| {
            ui.add_space(side_space);
            ui.vertical(|ui| {
                ui.set_width(card_width);
                page_heading(
                    ui,
                    "REGARDER UN ÉCRAN",
                    "Rejoindre un partage",
                    Some("Choisissez un PC détecté sur le réseau local ou saisissez l'adresse et le code de sécurité."),
                );

                card(ui, |ui| {
                    card_title(ui, "PC détectés sur le réseau local");
                    ui.add_space(8.0);
                    if self.discovered_hosts.is_empty() {
                        Frame::new()
                            .fill(th().field_bg)
                            .stroke(Stroke::new(1.0, th().border))
                            .corner_radius(CornerRadius::same(9))
                            .inner_margin(Margin::symmetric(12, 12))
                            .show(ui, |ui| {
                                ui.set_width(ui.available_width());
                                ui.horizontal(|ui| {
                                    ui.spinner();
                                    ui.vertical(|ui| {
                                        ui.label(
                                            RichText::new("Recherche de PC en cours…")
                                                .size(13.0)
                                                .color(th().text),
                                        );
                                        ui.label(
                                            RichText::new(
                                                "Recherche automatique sur le réseau local…",
                                            )
                                            .size(11.5)
                                            .color(th().muted),
                                        );
                                    });
                                });
                            });
                    } else {
                        let hosts = self.discovered_hosts.clone();
                        egui::ScrollArea::vertical()
                            .max_height(152.0)
                            .show(ui, |ui| {
                                for (index, host) in hosts.iter().enumerate() {
                                    if index > 0 {
                                        ui.add_space(5.0);
                                    }
                                    let address = host.address();
                                    let remembered = self.remembered_for_discovered(host);
                                    let selected = self.address.trim() == address;
                                    Frame::new()
                                        .fill(if selected { th().accent_soft } else { th().field_bg })
                                        .stroke(Stroke::new(
                                            1.0,
                                            if selected { th().accent } else { th().border },
                                        ))
                                        .corner_radius(CornerRadius::same(9))
                                        .inner_margin(Margin::symmetric(12, 7))
                                        .show(ui, |ui| {
                                            ui.set_width(ui.available_width());
                                            ui.horizontal(|ui| {
                                                ui.vertical(|ui| {
                                                    ui.spacing_mut().item_spacing.y = 1.0;
                                                    ui.label(
                                                        RichText::new(&host.name)
                                                            .size(14.0)
                                                            .strong().family(bold_family())
                                                            .color(th().text),
                                                    );
                                                    ui.label(
                                                        RichText::new(&address)
                                                            .font(FontId::monospace(11.5))
                                                            .color(th().muted),
                                                    );
                                                    ui.horizontal(|ui| {
                                                        ui.spacing_mut().item_spacing.x = 5.0;
                                                        let (dot, _) = ui.allocate_exact_size(
                                                            Vec2::splat(8.0),
                                                            egui::Sense::hover(),
                                                        );
                                                        ui.painter().circle_filled(
                                                            dot.center(),
                                                            3.0,
                                                            th().success,
                                                        );
                                                        ui.label(
                                                            RichText::new(if remembered.is_some() {
                                                                "Appareil mémorisé — connexion sans code"
                                                            } else {
                                                                "Prêt à connecter"
                                                            })
                                                                .size(11.5)
                                                                .color(th().success),
                                                        );
                                                    });
                                                });
                                                ui.with_layout(
                                                    Layout::right_to_left(Align::Center),
                                                    |ui| {
                                                        if painted_button(
                                                            ui,
                                                            "Rejoindre",
                                                            None,
                                                            th().accent,
                                                            Stroke::NONE,
                                                            th().accent_text,
                                                            Vec2::new(88.0, 32.0),
                                                            13.0,
                                                        )
                                                        .clicked()
                                                        {
                                                            self.address = address.clone();
                                                            if let Some(remembered) = &remembered {
                                                                self.start_remembered_viewer(
                                                                    remembered,
                                                                );
                                                            } else if parse_code(&self.viewer_code)
                                                                .is_some()
                                                            {
                                                                self.start_viewer();
                                                            } else {
                                                                self.focus_code = true;
                                                            }
                                                        }
                                                    },
                                                );
                                            });
                                        });
                                }
                            });
                    }
                });

                ui.add_space(12.0);
                card(ui, |ui| {
                    card_title(ui, "Connexion manuelle");
                    ui.add_space(8.0);
                    if let ViewerStatus::Failed(message) = &self.viewer_status {
                        error_banner(ui, message);
                        ui.add_space(10.0);
                    }

                    if let Some(remembered) = self.remembered_for_input(&self.address) {
                        Frame::new()
                            .fill(th().accent_soft)
                            .stroke(Stroke::new(1.0, th().accent))
                            .corner_radius(CornerRadius::same(9))
                            .inner_margin(Margin::symmetric(12, 9))
                            .show(ui, |ui| {
                                ui.set_width(ui.available_width());
                                ui.label(
                                    RichText::new(format!(
                                        "Appareil mémorisé : {}",
                                        if remembered.name.is_empty() {
                                            "PC AirCast"
                                        } else {
                                            remembered.name.as_str()
                                        }
                                    ))
                                    .size(13.5)
                                    .strong()
                                    .family(bold_family())
                                    .color(th().text),
                                );
                                ui.label(
                                    RichText::new(
                                        "Cet appareil a déjà été autorisé : vous pouvez le rejoindre sans ressaisir le code.",
                                    )
                                    .size(11.5)
                                    .color(th().muted),
                                );
                                ui.add_space(6.0);
                                ui.horizontal(|ui| {
                                    if painted_button(
                                        ui,
                                        "Rejoindre sans code",
                                        Some(Icon::Play),
                                        th().accent,
                                        Stroke::NONE,
                                        th().accent_text,
                                        Vec2::new(184.0, 32.0),
                                        12.5,
                                    )
                                    .clicked()
                                    {
                                        self.start_remembered_viewer(&remembered);
                                    }
                                    if small_button(ui, "Oublier cet appareil") {
                                        self.remembered_hosts.retain(|host| {
                                            host.host_id != remembered.host_id
                                        });
                                        self.persist_settings_background();
                                    }
                                });
                            });
                        ui.add_space(8.0);
                        ui.label(
                            RichText::new("Ou saisissez le code de sécurité ci-dessous pour réassocier cet appareil.")
                                .size(11.5)
                                .color(th().muted),
                        );
                        ui.add_space(6.0);
                    }

                    let address_label = field_label(ui, "Adresse du partageur :");
                    let mut copy_address = false;
                    let address_response = ui
                        .horizontal(|ui| {
                            let response = ui
                                .add(
                                    egui::TextEdit::singleline(&mut self.address)
                                        .hint_text("192.168.1.20:47800")
                                        .font(FontId::monospace(14.0))
                                        .desired_width((ui.available_width() - 42.0).max(80.0))
                                        .margin(Margin::symmetric(10, 8)),
                                )
                                .labelled_by(address_label.id);
                            if painted_icon_button(ui, Icon::Copy, 32.0, "Copier l'adresse") {
                                copy_address = true;
                            }
                            response
                        })
                        .inner;
                    if copy_address {
                        let address = self.address.trim().to_string();
                        if !address.is_empty() {
                            ui.ctx().copy_text(address.clone());
                            self.copied_at = Some((Instant::now(), address));
                        }
                    }
                    ui.add_space(8.0);
                    let code_label = field_label(ui, "Code de sécurité (6 chiffres) :");
                    let mut code_text = self.viewer_code.clone();
                    let code_response = ui
                        .add(
                            egui::TextEdit::singleline(&mut code_text)
                                .hint_text("000000")
                                .font(FontId::monospace(18.0))
                                .desired_width(f32::INFINITY)
                                .margin(Margin::symmetric(10, 8)),
                        )
                        .labelled_by(code_label.id);
                    if code_response.changed() {
                        self.viewer_code = code_text
                            .chars()
                            .filter(|c| c.is_ascii_digit())
                            .take(6)
                            .collect();
                    }
                    if self.focus_code {
                        code_response.request_focus();
                        self.focus_code = false;
                    }

                    let connecting = matches!(self.viewer_status, ViewerStatus::Connecting);
                    let enter_pressed = ui.input(|i| i.key_pressed(egui::Key::Enter))
                        && (address_response.has_focus()
                            || code_response.has_focus()
                            || address_response.lost_focus()
                            || code_response.lost_focus());

                    ui.add_space(12.0);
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
                        ui.add_space(8.0);
                        ui.horizontal(|ui| {
                            ui.spinner();
                            ui.label(
                                RichText::new("Connexion au partageur…")
                                    .size(12.5)
                                    .color(th().muted),
                            );
                            if small_button(ui, "Annuler") {
                                self.disconnect_viewer();
                            }
                        });
                    }
                    ui.add_space(8.0);
                    ui.label(
                        RichText::new("Le port 47800 est utilisé par défaut ; il peut être omis dans l'adresse.")
                            .size(11.5)
                            .color(th().muted),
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
        let (control_supported, control_allowed, control_active) = self
            .viewer
            .as_ref()
            .map(|viewer| {
                (
                    viewer.control_supported(),
                    viewer.control_allowed(),
                    viewer.control_active(),
                )
            })
            .unwrap_or((false, false, false));

        ui.horizontal(|ui| {
            status_pill(ui, "En direct", th().success);
            if !server_name.is_empty() {
                ui.label(
                    RichText::new(format!("depuis {server_name}"))
                        .size(14.0)
                        .strong()
                        .family(bold_family()),
                );
            }
            if let Some((width, height)) = self.rx_last_res {
                ui.label(
                    RichText::new(format!("{width}×{height}"))
                        .size(13.0)
                        .color(th().muted),
                );
            }
            ui.label(
                RichText::new(format!("{:.1} i/s · {:.0} kb/s", self.rx_fps, self.rx_kbps))
                    .size(13.0)
                    .color(th().muted),
            );
            if self.rx_audio_packets > 0 {
                ui.label(RichText::new("Audio actif").size(12.5).color(th().success));
            }
            if let Some(error) = &self.rx_audio_error {
                ui.label(
                    RichText::new("Audio indisponible")
                        .size(12.5)
                        .color(th().warning),
                )
                .on_hover_text(error);
            }
            if control_supported {
                if control_allowed {
                    if self.control_engaged || control_active {
                        status_pill(ui, "Contrôle actif", th().warning);
                    }
                } else {
                    ui.label(
                        RichText::new("Contrôle à distance désactivé par l'hôte")
                            .size(11.5)
                            .color(th().muted),
                    );
                }
            }
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if danger_button_small(ui, "Déconnecter") {
                    self.disconnect_viewer();
                }
                if secondary_button(ui, "Plein écran (F11)") {
                    let ctx = self.ctx_handle.clone();
                    self.set_fullscreen(&ctx, true);
                }
                if control_supported && control_allowed {
                    let label = if self.control_engaged {
                        "Reprendre la main"
                    } else {
                        "Activer le contrôle"
                    };
                    if secondary_button(ui, label) {
                        self.toggle_control();
                    }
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
        let paint_area = rect.shrink(6.0);
        if self.texture.is_some() {
            self.paint_video(&painter, paint_area);
        } else {
            painter.text(
                rect.center(),
                egui::Align2::CENTER_CENTER,
                "En attente de l'image…",
                FontId::proportional(16.0),
                th().muted,
            );
        }
        self.control_video_rect = self.video_display_rect(paint_area);
        self.control_exclusions.clear();
        if !self.control_engaged && response.double_clicked() {
            let ctx = self.ctx_handle.clone();
            self.set_fullscreen(&ctx, true);
        }
    }

    fn show_settings(&mut self, ui: &mut egui::Ui) {
        ui.spacing_mut().item_spacing.y = 4.0;
        page_heading(
            ui,
            "RÉGLAGES",
            "Options & Raccourcis",
            Some(
                "Personnalisez le comportement général de l'application et gérez les mises à jour.",
            ),
        );

        card(ui, |ui| {
            card_title(ui, "Nom de l'appareil");
            ui.add_space(2.0);
            ui.label(
                RichText::new(
                    "Ce nom est affiché aux spectateurs dans la liste des PC détectés et pendant la diffusion.",
                )
                .size(11.5)
                .color(th().muted),
            );
            ui.add_space(6.0);
            let name_label = field_label(ui, "Nom personnalisé :");
            let mut name = self.device_name.clone();
            let response = ui
                .add(
                    egui::TextEdit::singleline(&mut name)
                        .hint_text(net::device_name())
                        .desired_width(f32::INFINITY)
                        .margin(Margin::symmetric(10, 8)),
                )
                .labelled_by(name_label.id);
            if response.changed() {
                self.device_name = name
                    .chars()
                    .filter(|ch| !ch.is_control())
                    .take(settings::MAX_DEVICE_NAME_CHARS)
                    .collect();
            }
            ui.add_space(4.0);
            ui.label(
                RichText::new(format!(
                    "Nom utilisé actuellement : {} (laissez vide pour utiliser le nom du système)",
                    net::resolve_device_name(&self.device_name)
                ))
                .size(11.0)
                .color(th().muted),
            );
        });

        ui.add_space(9.0);
        card(ui, |ui| {
            card_title(ui, "Thème de l'interface");
            ui.add_space(2.0);
            ui.label(
                RichText::new("Choisissez la palette de couleurs de l'application.")
                    .size(11.5)
                    .color(th().muted),
            );
            ui.add_space(8.0);
            let gap = 8.0;
            let width = ((ui.available_width() - gap) / 2.0).max(160.0);
            for pair in theme::THEMES.chunks(2) {
                ui.horizontal(|ui| {
                    for item in pair {
                        let selected = self.theme_id == item.id;
                        if theme_option(ui, *item, selected, width) {
                            self.apply_theme(*item);
                        }
                    }
                });
                ui.add_space(6.0);
            }
        });

        ui.add_space(9.0);
        card(ui, |ui| {
            card_title(ui, "Options de l'application");
            ui.add_space(5.0);
            painted_checkbox(
                ui,
                &mut self.show_cursor,
                "Afficher le curseur de la souris lors du partage",
            );
            painted_checkbox(
                ui,
                &mut self.share_audio,
                "Partager l'audio du système lors du partage",
            );
            ui.label(
                RichText::new(
                    "Le son est transmis aux spectateurs équipés d'AirCast 1.4 ou plus récent.",
                )
                .size(11.0)
                .color(th().muted),
            );
            let mut autostart = self.autostart_enabled;
            if painted_checkbox(
                ui,
                &mut autostart,
                "Lancer AirCast au démarrage de la session",
            )
            .changed()
            {
                match settings::set_autostart(autostart) {
                    Ok(()) => {
                        self.autostart_enabled = autostart;
                        self.autostart_error = None;
                    }
                    Err(message) => {
                        self.autostart_error = Some(message);
                    }
                }
            }
            if let Some(message) = &self.autostart_error {
                ui.add_space(4.0);
                error_banner(ui, message);
            }
            painted_checkbox(
                ui,
                &mut self.check_updates_on_start,
                "Vérifier les mises à jour au démarrage",
            );

            ui.add_space(5.0);
            ui.separator();
            ui.add_space(5.0);
            ui.label(
                RichText::new("Raccourcis clavier")
                    .size(13.0)
                    .strong()
                    .family(bold_family())
                    .color(th().text),
            );
            ui.add_space(1.0);
            shortcut_row(ui, "Démarrer / Arrêter le partage", "Ctrl + Maj + S");
            shortcut_row(ui, "Réduire l'application", "Ctrl + H");
            shortcut_row(ui, "Plein écran de la visionneuse", "F11");
        });

        ui.add_space(9.0);
        card(ui, |ui| {
            card_title(ui, "Appareils mémorisés");
            ui.label(
                RichText::new(
                    "Les appareils déjà admis peuvent se reconnecter sans ressaisir le code de sécurité. Retirez un appareil pour révoquer son accès.",
                )
                .size(11.5)
                .color(th().muted),
            );
            ui.add_space(8.0);
            section_title(ui, "AUTORISÉS À REJOINDRE CE PC");
            let devices = self
                .trusted_devices
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .clone();
            if devices.is_empty() {
                ui.label(
                    RichText::new(
                        "Aucun appareil autorisé. Un spectateur est mémorisé après sa première connexion avec le code.",
                    )
                    .size(11.5)
                    .color(th().muted),
                );
            } else {
                for device in &devices {
                    ui.horizontal(|ui| {
                        ui.label(
                            RichText::new(if device.name.is_empty() {
                                "Appareil sans nom"
                            } else {
                                device.name.as_str()
                            })
                            .size(12.5)
                            .color(th().text),
                        );
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            if small_button(ui, "Retirer") {
                                self.trusted_devices
                                    .lock()
                                    .unwrap_or_else(|e| e.into_inner())
                                    .retain(|known| known.token != device.token);
                                self.persist_trust_list();
                            }
                        });
                    });
                }
            }
            ui.add_space(8.0);
            ui.separator();
            ui.add_space(6.0);
            section_title(ui, "REJOIGNABLES SANS CODE DEPUIS CE PC");
            if self.remembered_hosts.is_empty() {
                ui.label(
                    RichText::new(
                        "Aucun hôte mémorisé. Connectez-vous une première fois avec le code : l'hôte sera mémorisé.",
                    )
                    .size(11.5)
                    .color(th().muted),
                );
            } else {
                let hosts = self.remembered_hosts.clone();
                for host in &hosts {
                    ui.horizontal(|ui| {
                        ui.vertical(|ui| {
                            ui.spacing_mut().item_spacing.y = 1.0;
                            ui.label(
                                RichText::new(if host.name.is_empty() {
                                    "PC AirCast"
                                } else {
                                    host.name.as_str()
                                })
                                .size(12.5)
                                .color(th().text),
                            );
                            ui.label(
                                RichText::new(if host.address.is_empty() {
                                    "Adresse inconnue"
                                } else {
                                    host.address.as_str()
                                })
                                .font(FontId::monospace(10.5))
                                .color(th().muted),
                            );
                        });
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            if small_button(ui, "Oublier") {
                                self.remembered_hosts
                                    .retain(|known| known.host_id != host.host_id);
                                self.persist_settings_background();
                            }
                        });
                    });
                }
            }
        });

        ui.add_space(9.0);
        card(ui, |ui| {
            card_title(ui, "Mise à jour & Système");
            ui.add_space(5.0);
            ui.horizontal(|ui| {
                ui.label(
                    RichText::new("Version installée : ")
                        .size(13.0)
                        .color(th().muted),
                );
                ui.label(
                    RichText::new(format!("v{}", update::CURRENT_VERSION))
                        .size(13.0)
                        .strong()
                        .family(bold_family())
                        .color(th().text),
                );
                match &self.update_state {
                    UpdateState::UpToDate { .. } => {
                        ui.label(RichText::new("(à jour)").size(12.5).color(th().success));
                    }
                    UpdateState::Available(release) => {
                        ui.label(
                            RichText::new(format!("(version {} disponible)", release.version))
                                .size(12.5)
                                .color(th().warning),
                        );
                    }
                    UpdateState::Checking => {
                        ui.label(
                            RichText::new("(vérification…)")
                                .size(12.5)
                                .color(th().muted),
                        );
                    }
                    UpdateState::Failed { .. } => {
                        ui.label(
                            RichText::new("(vérification impossible)")
                                .size(12.5)
                                .color(th().danger),
                        );
                    }
                    _ => {}
                }
            });
            if let UpdateState::Failed { message } = &self.update_state {
                ui.add_space(4.0);
                ui.label(RichText::new(message).size(11.5).color(th().danger));
            }
            ui.add_space(5.0);
            let update_available = matches!(self.update_state, UpdateState::Available(_));
            let button_label = match &self.update_state {
                UpdateState::Available(release) => {
                    format!("Installer la version {}", release.version)
                }
                _ => "Rechercher des mises à jour".to_string(),
            };
            if painted_button(
                ui,
                &button_label,
                Some(Icon::Download),
                if update_available {
                    th().accent
                } else {
                    th().card_soft
                },
                if update_available {
                    Stroke::NONE
                } else {
                    Stroke::new(1.0, th().border)
                },
                if update_available {
                    th().accent_text
                } else {
                    th().text
                },
                Vec2::new(248.0, 34.0),
                13.0,
            )
            .clicked()
            {
                self.show_update_dialog = true;
                if !matches!(self.update_state, UpdateState::Available(_)) {
                    self.start_update_check();
                }
            }
            ui.add_space(4.0);
            let mut info = format!("Système : {}", system_label());
            if let Some(at) = self.update_checked_at {
                info.push_str(&format!(" · Vérifié {}", elapsed_label(at.elapsed())));
            }
            ui.label(RichText::new(info).size(11.5).color(th().muted));
        });

        ui.add_space(8.0);
        ui.horizontal(|ui| {
            if painted_button(
                ui,
                "Réinitialiser par défaut",
                None,
                th().card_soft,
                Stroke::new(1.0, th().border),
                th().text,
                Vec2::new(196.0, 38.0),
                13.0,
            )
            .clicked()
            {
                self.reset_settings();
            }
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if painted_button(
                    ui,
                    "Enregistrer",
                    Some(Icon::Check),
                    th().accent,
                    Stroke::NONE,
                    th().accent_text,
                    Vec2::new(134.0, 38.0),
                    13.5,
                )
                .clicked()
                {
                    self.save_settings();
                }
                if self
                    .settings_saved_at
                    .is_some_and(|at| at.elapsed() < Duration::from_secs(2))
                {
                    ui.label(RichText::new("Enregistré").size(12.5).color(th().success));
                }
            });
        });
        if let Some(message) = &self.settings_error {
            ui.add_space(6.0);
            error_banner(ui, message);
        }
    }

    fn show_fullscreen(&mut self, ui: &mut egui::Ui) {
        let (control_supported, control_allowed) = self
            .viewer
            .as_ref()
            .map(|viewer| (viewer.control_supported(), viewer.control_allowed()))
            .unwrap_or((false, false));
        let mut panel_rect = egui::Rect::NOTHING;
        let mut exclusions = Vec::new();
        let mut exit_fullscreen = false;
        let mut toggle_control = false;
        egui::CentralPanel::default()
            .frame(
                Frame::new()
                    .fill(Color32::from_rgb(2, 4, 8))
                    .inner_margin(Margin::same(0)),
            )
            .show(ui, |ui| {
                let rect = ui.max_rect();
                panel_rect = rect;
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
                        th().muted,
                    );
                }

                let button_size = Vec2::new(190.0, 36.0);
                let exit_rect = egui::Rect::from_min_size(
                    egui::pos2(rect.right() - button_size.x - 18.0, rect.top() + 18.0),
                    button_size,
                );
                let exit_button = egui::Button::new(
                    RichText::new("Quitter le plein écran")
                        .size(13.0)
                        .color(Color32::WHITE),
                )
                .fill(Color32::from_rgba_unmultiplied(20, 26, 42, 210))
                .stroke(Stroke::new(1.0, th().border))
                .corner_radius(CornerRadius::same(9));
                if ui.put(exit_rect, exit_button).clicked() {
                    exit_fullscreen = true;
                }
                exclusions.push(exit_rect);
                if control_supported && control_allowed {
                    let control_rect = egui::Rect::from_min_size(
                        egui::pos2(
                            rect.right() - button_size.x - 18.0,
                            rect.top() + 18.0 + button_size.y + 8.0,
                        ),
                        button_size,
                    );
                    let label = if self.control_engaged {
                        "Reprendre la main"
                    } else {
                        "Activer le contrôle"
                    };
                    let control_button =
                        egui::Button::new(RichText::new(label).size(13.0).color(Color32::WHITE))
                            .fill(if self.control_engaged {
                                Color32::from_rgba_unmultiplied(120, 74, 20, 220)
                            } else {
                                Color32::from_rgba_unmultiplied(20, 26, 42, 210)
                            })
                            .stroke(Stroke::new(1.0, th().border))
                            .corner_radius(CornerRadius::same(9));
                    if ui.put(control_rect, control_button).clicked() {
                        toggle_control = true;
                    }
                    exclusions.push(control_rect);
                }

                let stats_rect = egui::Rect::from_min_size(
                    egui::pos2(rect.left() + 18.0, rect.top() + 18.0),
                    Vec2::new(360.0, 26.0),
                );
                let stats_text = format!(
                    "{:.1} i/s · {:.0} kb/s{}{}{}",
                    self.rx_fps,
                    self.rx_kbps,
                    self.rx_last_res
                        .map(|(w, h)| format!(" · {w}×{h}"))
                        .unwrap_or_default(),
                    if self.rx_audio_packets > 0 {
                        " · Audio"
                    } else {
                        ""
                    },
                    if self.control_engaged {
                        " · Contrôle actif"
                    } else {
                        ""
                    }
                );
                painter.text(
                    stats_rect.left_center(),
                    egui::Align2::LEFT_CENTER,
                    stats_text,
                    FontId::monospace(12.5),
                    Color32::from_rgba_unmultiplied(233, 238, 248, 190),
                );
            });
        self.control_video_rect = if self.texture.is_some() {
            self.video_display_rect(panel_rect)
        } else {
            None
        };
        self.control_exclusions = exclusions;
        if exit_fullscreen {
            let ctx = self.ctx_handle.clone();
            self.set_fullscreen(&ctx, false);
        }
        if toggle_control {
            self.toggle_control();
        }
    }

    fn paint_video(&self, painter: &egui::Painter, area: egui::Rect) {
        let Some(texture) = &self.texture else { return };
        let Some(image_rect) = self.video_display_rect(area) else {
            return;
        };
        let uv = egui::Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(1.0, 1.0));
        painter.image(texture.id(), image_rect, uv, Color32::WHITE);
    }
}

impl Drop for AirCastApp {
    fn drop(&mut self) {
        if let Some(mut discovery) = self.discovery.take() {
            discovery.stop();
        }
        if !cfg!(test) {
            let _ = self.current_settings().save();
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
        self.poll_firewall();
        self.poll_viewer(&ctx);
        self.poll_update(&ctx);

        let streaming = matches!(self.viewer_status, ViewerStatus::Streaming { .. });
        let fullscreen_view = self.fullscreen && streaming;
        let escape_pressed = ctx.input(|i| i.key_pressed(egui::Key::Escape));
        let f11_pressed = ctx.input(|i| i.key_pressed(egui::Key::F11));
        if streaming && self.control_engaged {
            // En contrôle à distance, Échap libère la souris/clavier et F11
            // bascule le plein écran local sans être envoyé au PC hôte.
            if escape_pressed {
                self.disengage_control();
                consume_key_events(&ctx, egui::Key::Escape);
            }
            if f11_pressed {
                let on = !self.fullscreen;
                self.set_fullscreen(&ctx, on);
                consume_key_events(&ctx, egui::Key::F11);
            }
        } else if self.fullscreen && streaming {
            if escape_pressed {
                self.disconnect_viewer();
            } else if f11_pressed {
                self.set_fullscreen(&ctx, false);
            }
        } else if streaming && f11_pressed {
            self.set_fullscreen(&ctx, true);
        }

        let toggle_shortcut = egui::KeyboardShortcut::new(
            egui::Modifiers::CTRL.plus(egui::Modifiers::SHIFT),
            egui::Key::S,
        );
        if !fullscreen_view
            && !self.control_engaged
            && ctx.input_mut(|i| i.consume_shortcut(&toggle_shortcut))
        {
            if self.host.is_some() {
                self.stop_host();
            } else {
                self.tab = Tab::Share;
                self.start_host();
            }
        }
        let hide_shortcut = egui::KeyboardShortcut::new(egui::Modifiers::CTRL, egui::Key::H);
        if !self.control_engaged && ctx.input_mut(|i| i.consume_shortcut(&hide_shortcut)) {
            ctx.send_viewport_cmd(egui::ViewportCommand::Minimized(true));
        }
        if streaming && self.control_engaged {
            self.capture_control_events(&ctx);
        }

        if fullscreen_view {
            self.show_fullscreen(ui);
        } else {
            self.show_header(ui);
            self.show_sidebar(ui);
            egui::CentralPanel::default()
                .frame(
                    Frame::new()
                        .fill(th().bg)
                        .inner_margin(Margin::symmetric(20, 14)),
                )
                .show(ui, |ui| {
                    egui::ScrollArea::vertical()
                        .auto_shrink([false, false])
                        .show(ui, |ui| match self.tab {
                            Tab::Share => self.show_share(ui),
                            Tab::Watch => self.show_watch(ui),
                            Tab::Settings => self.show_settings(ui),
                        });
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
        if self.tab == Tab::Settings {
            ctx.request_repaint_after(Duration::from_millis(500));
        }
        if let Some((at, _)) = &self.copied_at {
            if at.elapsed() > Duration::from_millis(1600) {
                self.copied_at = None;
            } else {
                ctx.request_repaint_after(Duration::from_millis(100));
            }
        }
        if let Some(at) = self.settings_saved_at {
            if at.elapsed() > Duration::from_secs(2) {
                self.settings_saved_at = None;
            } else {
                ctx.request_repaint_after(Duration::from_millis(100));
            }
        }
    }
}

fn bold_family() -> egui::FontFamily {
    egui::FontFamily::Name("bold".into())
}

fn bold_mono_family() -> egui::FontFamily {
    egui::FontFamily::Name("mono-bold".into())
}

fn setup_fonts(ctx: &egui::Context) {
    let mut fonts = egui::FontDefinitions::default();
    fonts.font_data.remove("Ubuntu-Light");
    fonts.font_data.remove("Hack");
    fonts.font_data.insert(
        "PublicSans".to_owned(),
        Arc::new(egui::FontData::from_static(include_bytes!(
            "../assets/fonts/PublicSans-Regular.ttf"
        ))),
    );
    fonts.font_data.insert(
        "PublicSansBold".to_owned(),
        Arc::new(egui::FontData::from_static(include_bytes!(
            "../assets/fonts/PublicSans-Bold.ttf"
        ))),
    );
    fonts.font_data.insert(
        "JetBrainsMono".to_owned(),
        Arc::new(egui::FontData::from_static(include_bytes!(
            "../assets/fonts/JetBrainsMono-Regular.ttf"
        ))),
    );
    fonts.font_data.insert(
        "JetBrainsMonoBold".to_owned(),
        Arc::new(egui::FontData::from_static(include_bytes!(
            "../assets/fonts/JetBrainsMono-Bold.ttf"
        ))),
    );
    fonts.families.insert(
        egui::FontFamily::Proportional,
        vec![
            "PublicSans".to_owned(),
            "JetBrainsMono".to_owned(),
            "egui-icons".to_owned(),
        ],
    );
    fonts.families.insert(
        egui::FontFamily::Monospace,
        vec![
            "JetBrainsMono".to_owned(),
            "PublicSans".to_owned(),
            "egui-icons".to_owned(),
        ],
    );
    fonts.families.insert(
        bold_family(),
        vec![
            "PublicSansBold".to_owned(),
            "PublicSans".to_owned(),
            "JetBrainsMono".to_owned(),
            "egui-icons".to_owned(),
        ],
    );
    fonts.families.insert(
        bold_mono_family(),
        vec![
            "JetBrainsMonoBold".to_owned(),
            "JetBrainsMono".to_owned(),
            "PublicSans".to_owned(),
            "egui-icons".to_owned(),
        ],
    );
    ctx.set_fonts(fonts);
}

fn load_logo_texture(ctx: &egui::Context) -> Option<egui::TextureHandle> {
    let bytes = include_bytes!("../assets/icon.png");
    let image = image::load_from_memory(bytes).ok()?.to_rgba8();
    let size = [image.width() as usize, image.height() as usize];
    let color = egui::ColorImage::from_rgba_unmultiplied(size, image.as_raw());
    Some(ctx.load_texture("aircast-logo", color, egui::TextureOptions::LINEAR))
}

fn setup_style(ctx: &egui::Context) {
    let palette = th();
    let mut visuals = if palette.light {
        egui::Visuals::light()
    } else {
        egui::Visuals::dark()
    };
    visuals.panel_fill = palette.bg;
    visuals.window_fill = palette.card;
    visuals.extreme_bg_color = palette.field_bg;
    visuals.faint_bg_color = palette.card_soft;
    visuals.override_text_color = Some(palette.text);
    visuals.window_corner_radius = CornerRadius::same(14);
    visuals.window_stroke = Stroke::new(1.0, palette.border);
    visuals.hyperlink_color = palette.accent;
    visuals.warn_fg_color = palette.warning;
    visuals.error_fg_color = palette.danger;
    visuals.widgets.noninteractive.bg_fill = palette.card;
    visuals.widgets.noninteractive.weak_bg_fill = palette.card;
    visuals.widgets.noninteractive.bg_stroke = Stroke::new(1.0, palette.border);
    visuals.widgets.noninteractive.fg_stroke = Stroke::new(1.0, palette.text);
    visuals.widgets.noninteractive.corner_radius = CornerRadius::same(8);
    visuals.widgets.inactive.bg_fill = palette.card_soft;
    visuals.widgets.inactive.weak_bg_fill = palette.card_soft;
    visuals.widgets.inactive.bg_stroke = Stroke::new(1.0, palette.border);
    visuals.widgets.inactive.fg_stroke = Stroke::new(1.0, palette.text);
    visuals.widgets.inactive.corner_radius = CornerRadius::same(8);
    visuals.widgets.hovered.bg_fill = palette.selected_bg;
    visuals.widgets.hovered.weak_bg_fill = palette.selected_bg;
    visuals.widgets.hovered.bg_stroke = Stroke::new(1.0, palette.accent);
    visuals.widgets.hovered.fg_stroke = Stroke::new(1.0, palette.text);
    visuals.widgets.hovered.corner_radius = CornerRadius::same(8);
    visuals.widgets.active.bg_fill = palette.accent;
    visuals.widgets.active.weak_bg_fill = palette.accent;
    visuals.widgets.active.bg_stroke = Stroke::new(1.0, palette.accent);
    visuals.widgets.active.fg_stroke = Stroke::new(1.0, palette.accent_text);
    visuals.widgets.active.corner_radius = CornerRadius::same(8);
    visuals.widgets.open.bg_fill = palette.card_soft;
    visuals.widgets.open.weak_bg_fill = palette.card_soft;
    visuals.selection.bg_fill = palette.accent;
    visuals.selection.stroke = Stroke::new(1.0, palette.accent_text);
    if palette.light {
        ctx.set_theme(egui::ThemePreference::Light);
    } else {
        ctx.set_theme(egui::ThemePreference::Dark);
    }
    ctx.set_visuals_of(egui::Theme::Light, visuals.clone());
    ctx.set_visuals_of(egui::Theme::Dark, visuals);
    ctx.all_styles_mut(|style| {
        style.spacing.item_spacing = Vec2::new(8.0, 5.0);
        style.spacing.button_padding = Vec2::new(12.0, 6.0);
        style.spacing.interact_size.y = 28.0;
        style.spacing.scroll.bar_width = 6.0;
    });
}

fn theme_option(ui: &mut egui::Ui, item: Theme, selected: bool, width: f32) -> bool {
    let enabled = ui.is_enabled();
    let sense = if enabled {
        egui::Sense::click()
    } else {
        egui::Sense::hover()
    };
    let (rect, response) = ui.allocate_exact_size(Vec2::new(width, 44.0), sense);
    let hovered = enabled && response.hovered();
    let painter = ui.painter();
    let fill = if selected {
        th().selected_bg
    } else if hovered {
        th().hover_bg
    } else {
        th().field_bg
    };
    painter.rect_filled(rect, CornerRadius::same(9), fill);
    let border = if selected {
        Stroke::new(1.8, th().accent)
    } else if hovered {
        Stroke::new(1.0, th().border)
    } else {
        Stroke::new(1.0, th().border_soft)
    };
    painter.rect_stroke(
        rect,
        CornerRadius::same(9),
        border,
        egui::StrokeKind::Inside,
    );

    for (index, color) in [item.bg, item.card, item.accent].into_iter().enumerate() {
        let swatch = egui::Rect::from_center_size(
            egui::pos2(rect.left() + 14.0 + index as f32 * 15.0, rect.top() + 15.0),
            Vec2::splat(12.0),
        );
        painter.rect_filled(swatch, CornerRadius::same(3), color);
        painter.rect_stroke(
            swatch,
            CornerRadius::same(3),
            Stroke::new(1.0, th().border),
            egui::StrokeKind::Inside,
        );
    }
    let text_x = rect.left() + 59.0;
    painter.text(
        egui::pos2(text_x, rect.top() + 13.0),
        egui::Align2::LEFT_CENTER,
        item.name,
        FontId::proportional(12.5),
        th().text,
    );
    painter.text(
        egui::pos2(text_x, rect.top() + 30.0),
        egui::Align2::LEFT_CENTER,
        item.subtitle,
        FontId::proportional(10.5),
        th().muted,
    );
    if selected {
        draw_icon(
            painter,
            Icon::Check,
            egui::pos2(rect.right() - 16.0, rect.center().y),
            13.0,
            th().accent,
        );
    }
    let label = format!("{} — {}", item.name, item.subtitle);
    response.widget_info(|| {
        egui::WidgetInfo::selected(egui::Role::RadioButton, enabled, selected, label.clone())
    });
    enabled && response.clicked()
}

fn max_width_label(max_width: u32) -> &'static str {
    MAX_WIDTH_OPTIONS
        .iter()
        .find(|(value, _)| *value == max_width)
        .map(|(_, label)| *label)
        .unwrap_or("1280 px — recommandé")
}

fn system_label() -> String {
    #[cfg(target_os = "linux")]
    {
        let session = std::env::var("XDG_SESSION_TYPE").unwrap_or_default();
        let wayland = std::env::var_os("WAYLAND_DISPLAY").is_some()
            || session.eq_ignore_ascii_case("wayland");
        if wayland {
            "Linux (Wayland)".to_string()
        } else {
            "Linux (X11)".to_string()
        }
    }
    #[cfg(target_os = "windows")]
    {
        "Windows".to_string()
    }
    #[cfg(not(any(target_os = "linux", target_os = "windows")))]
    {
        std::env::consts::OS.to_string()
    }
}

fn elapsed_label(elapsed: Duration) -> String {
    let secs = elapsed.as_secs();
    if secs < 5 {
        "à l'instant".to_string()
    } else if secs < 60 {
        format!("il y a {secs} s")
    } else {
        format!("il y a {} min", secs / 60)
    }
}

fn section_title(ui: &mut egui::Ui, text: &str) {
    ui.label(
        RichText::new(text)
            .size(11.0)
            .strong()
            .family(bold_family())
            .color(th().muted)
            .extra_letter_spacing(1.1),
    );
}

fn page_heading(ui: &mut egui::Ui, kicker: &str, title: &str, subtitle: Option<&str>) {
    section_title(ui, kicker);
    ui.add_space(1.0);
    ui.label(
        RichText::new(title)
            .size(24.0)
            .strong()
            .family(bold_family())
            .color(th().text),
    );
    if let Some(subtitle) = subtitle {
        ui.add_space(1.0);
        ui.label(RichText::new(subtitle).size(12.5).color(th().muted));
    }
    ui.add_space(10.0);
}

fn card_title(ui: &mut egui::Ui, text: &str) {
    ui.label(
        RichText::new(text)
            .size(15.0)
            .strong()
            .family(bold_family())
            .color(th().text),
    );
}

fn field_label(ui: &mut egui::Ui, text: &str) -> egui::Response {
    ui.label(RichText::new(text).size(12.0).color(th().muted))
}

fn slider_row(
    ui: &mut egui::Ui,
    label: &str,
    value: &mut u32,
    range: std::ops::RangeInclusive<u32>,
    value_label: String,
) {
    let label_response = ui
        .horizontal(|ui| {
            let response = ui.label(RichText::new(label).size(12.0).color(th().muted));
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                ui.label(
                    RichText::new(value_label)
                        .size(12.0)
                        .strong()
                        .family(bold_family())
                        .color(th().text),
                );
            });
            response
        })
        .inner;
    ui.spacing_mut().slider_width = (ui.available_width() - 10.0).max(60.0);
    ui.add(
        egui::Slider::new(value, range)
            .show_value(false)
            .trailing_fill(true),
    )
    .labelled_by(label_response.id);
}

fn card(ui: &mut egui::Ui, add_contents: impl FnOnce(&mut egui::Ui)) {
    Frame::new()
        .fill(th().card)
        .stroke(Stroke::new(1.0, th().border_soft))
        .corner_radius(CornerRadius::same(12))
        .inner_margin(Margin::same(15))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            add_contents(ui);
        });
}

fn consume_key_events(ctx: &egui::Context, key: egui::Key) {
    ctx.input_mut(|input| {
        input.events.retain(|event| {
            !matches!(
                event,
                egui::Event::Key {
                    key: event_key,
                    pressed: true,
                    ..
                } if *event_key == key
            )
        });
    });
}

/// Convertit une position écran en coordonnées normalisées 0..=65535 dans
/// la zone d'affichage de la vidéo (bordures comprises : la valeur est bornée).
fn normalize_pointer(pos: egui::Pos2, rect: egui::Rect) -> Option<(u16, u16)> {
    if rect.width() <= 0.0 || rect.height() <= 0.0 {
        return None;
    }
    let nx = ((pos.x - rect.left()) / rect.width()).clamp(0.0, 1.0);
    let ny = ((pos.y - rect.top()) / rect.height()).clamp(0.0, 1.0);
    Some((
        (nx * 65_535.0).round() as u16,
        (ny * 65_535.0).round() as u16,
    ))
}

/// Convertit un déplacement de molette egui en crans de 120 unités.
fn wheel_detents(unit: egui::MouseWheelUnit, delta: Vec2, accum: &mut Vec2) -> (i16, i16) {
    let factor = match unit {
        egui::MouseWheelUnit::Line => 1.0,
        egui::MouseWheelUnit::Point => 1.0 / 40.0,
        egui::MouseWheelUnit::Page => 3.0,
    };
    accum.x += delta.x * factor;
    accum.y += delta.y * factor;
    // Troncature vers zéro : le reliquat garde toujours le même signe et ne
    // provoque pas de cran inverse parasite sur l'axe transversal.
    let steps_x = accum.x.trunc();
    let steps_y = accum.y.trunc();
    if steps_x != 0.0 {
        accum.x -= steps_x;
    }
    if steps_y != 0.0 {
        accum.y -= steps_y;
    }
    (
        steps_x.clamp(-20.0, 20.0) as i16 * WHEEL_DETENT,
        steps_y.clamp(-20.0, 20.0) as i16 * WHEEL_DETENT,
    )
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
                ui.label(
                    RichText::new(label)
                        .size(12.5)
                        .strong()
                        .family(bold_family())
                        .color(color),
                );
            });
        });
}

fn error_banner(ui: &mut egui::Ui, message: &str) {
    Frame::new()
        .fill(th().danger_bg)
        .stroke(Stroke::new(1.0, th().danger_border))
        .corner_radius(CornerRadius::same(9))
        .inner_margin(Margin::symmetric(12, 9))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.label(RichText::new(message).size(12.5).color(th().danger_text));
        });
}

fn shortcut_row(ui: &mut egui::Ui, label: &str, keys: &str) {
    ui.horizontal(|ui| {
        ui.label(RichText::new(label).size(12.5).color(th().muted));
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            Frame::new()
                .fill(th().field_bg)
                .stroke(Stroke::new(1.0, th().border))
                .corner_radius(CornerRadius::same(5))
                .inner_margin(Margin::symmetric(8, 3))
                .show(ui, |ui| {
                    ui.label(
                        RichText::new(keys)
                            .font(FontId::monospace(11.0))
                            .color(th().text),
                    );
                });
        });
    });
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Icon {
    Play,
    Stop,
    Refresh,
    Copy,
    Download,
    Check,
    Monitor,
    MonitorPlay,
    Gear,
    Wifi,
}

fn lighten(color: Color32) -> Color32 {
    Color32::from_rgb(
        color.r().saturating_add(22),
        color.g().saturating_add(22),
        color.b().saturating_add(22),
    )
}

fn darken(color: Color32) -> Color32 {
    Color32::from_rgb(
        color.r().saturating_sub(24),
        color.g().saturating_sub(24),
        color.b().saturating_sub(24),
    )
}

fn dim(color: Color32) -> Color32 {
    Color32::from_rgba_unmultiplied(
        color.r(),
        color.g(),
        color.b(),
        (color.a() as f32 * 0.55) as u8,
    )
}

fn painted_checkbox(ui: &mut egui::Ui, checked: &mut bool, label: &str) -> egui::Response {
    let enabled = ui.is_enabled();
    let sense = if enabled {
        egui::Sense::click()
    } else {
        egui::Sense::hover()
    };
    let (rect, mut response) = ui.allocate_exact_size(Vec2::new(ui.available_width(), 24.0), sense);
    let hovered = enabled && response.hovered();
    if enabled && response.clicked() {
        *checked = !*checked;
        response.mark_changed();
    }
    let box_rect = egui::Rect::from_min_size(
        egui::pos2(rect.left() + 1.0, rect.center().y - 8.0),
        Vec2::splat(16.0),
    );
    let painter = ui.painter();
    if *checked {
        let color = if enabled {
            if hovered {
                lighten(th().accent)
            } else {
                th().accent
            }
        } else {
            dim(th().accent)
        };
        painter.rect_filled(box_rect, CornerRadius::same(4), color);
        let center = box_rect.center();
        let stroke = Stroke::new(
            1.8,
            if enabled {
                th().accent_text
            } else {
                dim(th().accent_text)
            },
        );
        painter.add(egui::Shape::line(
            vec![
                egui::pos2(center.x - 3.6, center.y + 0.2),
                egui::pos2(center.x - 1.0, center.y + 2.8),
                egui::pos2(center.x + 4.0, center.y - 3.0),
            ],
            stroke,
        ));
    } else {
        painter.rect_filled(box_rect, CornerRadius::same(4), th().field_bg);
        painter.rect_stroke(
            box_rect,
            CornerRadius::same(4),
            Stroke::new(
                1.0,
                if !enabled {
                    dim(th().border)
                } else if hovered {
                    th().accent
                } else {
                    th().border
                },
            ),
            egui::StrokeKind::Inside,
        );
    }
    let text_color = if !enabled {
        dim(th().text)
    } else if hovered {
        th().text
    } else {
        th().text
    };
    painter.text(
        egui::pos2(rect.left() + 26.0, rect.center().y),
        egui::Align2::LEFT_CENTER,
        label,
        FontId::proportional(13.0),
        text_color,
    );
    response
        .widget_info(|| egui::WidgetInfo::selected(egui::Role::CheckBox, enabled, *checked, label));
    response
}

fn painted_button(
    ui: &mut egui::Ui,
    label: &str,
    icon: Option<Icon>,
    fill: Color32,
    stroke: Stroke,
    text_color: Color32,
    desired_size: Vec2,
    font_size: f32,
) -> egui::Response {
    let enabled = ui.is_enabled();
    let sense = if enabled {
        egui::Sense::click()
    } else {
        egui::Sense::hover()
    };
    let (rect, response) = ui.allocate_exact_size(desired_size, sense);
    let hovered = enabled && response.hovered();
    let pressed = enabled && response.is_pointer_button_down_on();
    let fill = if !enabled {
        if fill.a() == 0 {
            fill
        } else {
            dim(fill)
        }
    } else if pressed {
        darken(fill)
    } else if hovered {
        if fill.a() == 0 {
            th().card_soft
        } else {
            lighten(fill)
        }
    } else {
        fill
    };
    let fg = if enabled { text_color } else { dim(text_color) };
    let painter = ui.painter();
    if fill.a() > 0 {
        painter.rect_filled(rect, CornerRadius::same(8), fill);
    }
    if stroke != Stroke::NONE {
        let stroke = if enabled {
            stroke
        } else {
            Stroke::new(stroke.width, dim(stroke.color))
        };
        painter.rect_stroke(
            rect,
            CornerRadius::same(8),
            stroke,
            egui::StrokeKind::Inside,
        );
    }
    let galley = painter.layout_no_wrap(label.to_string(), FontId::proportional(font_size), fg);
    let icon_w = if icon.is_some() { 15.0 } else { 0.0 };
    let gap = if icon.is_some() { 7.0 } else { 0.0 };
    let total = icon_w + gap + galley.size().x;
    let start_x = rect.center().x - total / 2.0;
    if let Some(icon) = icon {
        draw_icon(
            painter,
            icon,
            egui::pos2(start_x + icon_w / 2.0, rect.center().y),
            14.0,
            fg,
        );
    }
    let text_pos = egui::pos2(
        start_x + icon_w + gap,
        rect.center().y - galley.size().y / 2.0,
    );
    painter.galley(text_pos, galley, fg);
    response
}

fn painted_icon_button(ui: &mut egui::Ui, icon: Icon, size: f32, tooltip: &str) -> bool {
    let (rect, response) = ui.allocate_exact_size(Vec2::splat(size), egui::Sense::click());
    let painter = ui.painter();
    if response.hovered() {
        painter.rect_filled(rect, CornerRadius::same(8), th().card_soft);
    } else {
        painter.rect_filled(rect, CornerRadius::same(8), th().field_bg);
    }
    painter.rect_stroke(
        rect,
        CornerRadius::same(8),
        Stroke::new(
            1.0,
            if response.hovered() {
                th().accent
            } else {
                th().border
            },
        ),
        egui::StrokeKind::Inside,
    );
    draw_icon(painter, icon, rect.center(), 15.0, th().text);
    response.on_hover_text(tooltip).clicked()
}

fn primary_button(ui: &mut egui::Ui, label: &str, enabled: bool) -> bool {
    let width = ui.available_width();
    ui.add_enabled_ui(enabled, |ui| {
        painted_button(
            ui,
            label,
            None,
            th().accent,
            Stroke::NONE,
            th().accent_text,
            Vec2::new(width, 42.0),
            15.0,
        )
        .clicked()
    })
    .inner
}

fn danger_button_small(ui: &mut egui::Ui, label: &str) -> bool {
    painted_button(
        ui,
        label,
        None,
        th().danger_bg,
        Stroke::new(1.0, th().danger_border),
        th().danger_text,
        Vec2::new(106.0, 32.0),
        12.5,
    )
    .clicked()
}

fn secondary_button(ui: &mut egui::Ui, label: &str) -> bool {
    let width = painted_button_width(ui, label);
    painted_button(
        ui,
        label,
        None,
        th().card_soft,
        Stroke::new(1.0, th().border),
        th().text,
        Vec2::new(width, 32.0),
        12.5,
    )
    .clicked()
}

fn painted_button_width(ui: &egui::Ui, label: &str) -> f32 {
    let galley =
        ui.painter()
            .layout_no_wrap(label.to_string(), FontId::proportional(12.5), th().text);
    (galley.size().x + 28.0).max(158.0)
}

fn small_button(ui: &mut egui::Ui, label: &str) -> bool {
    let button = egui::Button::new(RichText::new(label).size(12.0).color(th().text))
        .fill(th().card_soft)
        .stroke(Stroke::new(1.0, th().border))
        .corner_radius(CornerRadius::same(8))
        .min_size(Vec2::new(0.0, 26.0));
    ui.add(button).clicked()
}

/// Logo de l'application dans l'en-tête (image du produit).
fn draw_logo(painter: &egui::Painter, rect: egui::Rect, texture: Option<&egui::TextureHandle>) {
    if let Some(texture) = texture {
        painter.image(
            texture.id(),
            rect,
            egui::Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(1.0, 1.0)),
            Color32::WHITE,
        );
    } else {
        painter.rect_filled(rect, CornerRadius::same(9), th().accent);
    }
}

fn draw_icon(painter: &egui::Painter, icon: Icon, center: egui::Pos2, size: f32, color: Color32) {
    let s = size;
    let stroke_w = (s * 0.11).clamp(1.3, 2.2);
    match icon {
        Icon::Play => {
            let points = vec![
                egui::pos2(center.x - s * 0.28, center.y - s * 0.38),
                egui::pos2(center.x + s * 0.40, center.y),
                egui::pos2(center.x - s * 0.28, center.y + s * 0.38),
            ];
            painter.add(egui::Shape::convex_polygon(points, color, Stroke::NONE));
        }
        Icon::Stop => {
            let rect = egui::Rect::from_center_size(center, Vec2::splat(s * 0.58));
            painter.rect_filled(rect, CornerRadius::same(3), color);
        }
        Icon::Copy => {
            let stroke = Stroke::new(stroke_w, color);
            let back = egui::Rect::from_min_max(
                egui::pos2(center.x - s * 0.42, center.y - s * 0.42),
                egui::pos2(center.x + s * 0.14, center.y + s * 0.20),
            );
            let front = egui::Rect::from_min_max(
                egui::pos2(center.x - s * 0.16, center.y - s * 0.16),
                egui::pos2(center.x + s * 0.42, center.y + s * 0.42),
            );
            painter.rect_stroke(
                back,
                CornerRadius::same(2),
                stroke,
                egui::StrokeKind::Inside,
            );
            painter.rect_stroke(
                front,
                CornerRadius::same(2),
                stroke,
                egui::StrokeKind::Inside,
            );
        }
        Icon::Refresh => {
            let radius = s * 0.34;
            let start = -0.5f32;
            let end = 5.3f32;
            let mut points = Vec::new();
            for step in 0..=18 {
                let angle = start + (end - start) * step as f32 / 18.0;
                points.push(egui::pos2(
                    center.x + angle.cos() * radius,
                    center.y + angle.sin() * radius,
                ));
            }
            let stroke = Stroke::new(stroke_w, color);
            painter.add(egui::Shape::line(points, stroke));
            let tip = egui::pos2(center.x + end.cos() * radius, center.y + end.sin() * radius);
            let tangent = Vec2::new(-end.sin(), end.cos());
            let normal = Vec2::new(tangent.y, -tangent.x);
            let back = tip - tangent * s * 0.22;
            painter.line_segment([tip, back + normal * s * 0.17], stroke);
            painter.line_segment([tip, back - normal * s * 0.17], stroke);
        }
        Icon::Download => {
            let stroke = Stroke::new(stroke_w, color);
            painter.line_segment(
                [
                    egui::pos2(center.x, center.y - s * 0.36),
                    egui::pos2(center.x, center.y + s * 0.16),
                ],
                stroke,
            );
            painter.line_segment(
                [
                    egui::pos2(center.x - s * 0.22, center.y - s * 0.04),
                    egui::pos2(center.x, center.y + s * 0.20),
                ],
                stroke,
            );
            painter.line_segment(
                [
                    egui::pos2(center.x + s * 0.22, center.y - s * 0.04),
                    egui::pos2(center.x, center.y + s * 0.20),
                ],
                stroke,
            );
            painter.line_segment(
                [
                    egui::pos2(center.x - s * 0.32, center.y + s * 0.36),
                    egui::pos2(center.x + s * 0.32, center.y + s * 0.36),
                ],
                stroke,
            );
        }
        Icon::Check => {
            painter.add(egui::Shape::line(
                vec![
                    egui::pos2(center.x - s * 0.32, center.y),
                    egui::pos2(center.x - s * 0.08, center.y + s * 0.24),
                    egui::pos2(center.x + s * 0.36, center.y - s * 0.26),
                ],
                Stroke::new(stroke_w, color),
            ));
        }
        Icon::Monitor | Icon::MonitorPlay => {
            let stroke = Stroke::new(stroke_w, color);
            let screen = egui::Rect::from_center_size(
                egui::pos2(center.x, center.y - s * 0.10),
                Vec2::new(s * 0.84, s * 0.60),
            );
            painter.rect_stroke(
                screen,
                CornerRadius::same(3),
                stroke,
                egui::StrokeKind::Inside,
            );
            painter.line_segment(
                [
                    egui::pos2(center.x, screen.bottom()),
                    egui::pos2(center.x, center.y + s * 0.30),
                ],
                stroke,
            );
            painter.line_segment(
                [
                    egui::pos2(center.x - s * 0.22, center.y + s * 0.30),
                    egui::pos2(center.x + s * 0.22, center.y + s * 0.30),
                ],
                stroke,
            );
            if matches!(icon, Icon::MonitorPlay) {
                let play_center = egui::pos2(screen.center().x + s * 0.02, screen.center().y);
                let r = s * 0.15;
                painter.add(egui::Shape::convex_polygon(
                    vec![
                        egui::pos2(play_center.x - r * 0.7, play_center.y - r),
                        egui::pos2(play_center.x + r * 0.9, play_center.y),
                        egui::pos2(play_center.x - r * 0.7, play_center.y + r),
                    ],
                    color,
                    Stroke::NONE,
                ));
            }
        }
        Icon::Gear => {
            let stroke = Stroke::new(stroke_w, color);
            let outer = s * 0.34;
            painter.circle_stroke(center, outer, stroke);
            painter.circle_stroke(center, s * 0.12, stroke);
            for tooth in 0..8 {
                let angle = tooth as f32 * std::f32::consts::TAU / 8.0;
                let inner = egui::pos2(
                    center.x + angle.cos() * outer,
                    center.y + angle.sin() * outer,
                );
                let outer_point = egui::pos2(
                    center.x + angle.cos() * (outer + s * 0.15),
                    center.y + angle.sin() * (outer + s * 0.15),
                );
                painter.line_segment([inner, outer_point], stroke);
            }
        }
        Icon::Wifi => {
            let base = egui::pos2(center.x, center.y + s * 0.34);
            painter.circle_filled(base, s * 0.085, color);
            for factor in [0.36, 0.60, 0.84] {
                let radius = s * factor;
                let mut points = Vec::new();
                for step in 0..=14 {
                    let angle = -std::f32::consts::FRAC_PI_2 + (step as f32 / 14.0 - 0.5) * 1.9;
                    points.push(egui::pos2(
                        base.x + angle.cos() * radius,
                        base.y + angle.sin() * radius,
                    ));
                }
                painter.add(egui::Shape::line(points, Stroke::new(stroke_w, color)));
            }
        }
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

        {
            let app = harness.state_mut();
            app.show_cursor = true;
            app.share_audio = true;
            app.fps = 30;
            app.quality = 70;
            app.max_width = 1280;
        }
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
                    host_id: Some("host-salon".to_string()),
                },
                DiscoveredHost {
                    name: "Portable-Bureau".to_string(),
                    ip: "192.168.1.31".parse().unwrap(),
                    port: 47800,
                    host_id: None,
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

        {
            let app = harness.state_mut();
            app.tab = Tab::Settings;
            app.autostart_enabled = true;
            app.check_updates_on_start = true;
            app.update_state = UpdateState::UpToDate {
                latest: update::CURRENT_VERSION.to_string(),
            };
            app.update_checked_at = Some(Instant::now());
        }
        harness.run();
        harness
            .render()
            .unwrap()
            .save(out_dir.join("03-reglages.png"))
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
            .save(out_dir.join("04-diffusion.png"))
            .unwrap();

        harness.state_mut().fullscreen = true;
        harness.run();
        harness
            .render()
            .unwrap()
            .save(out_dir.join("05-plein-ecran.png"))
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
                version: "1.5.0".to_string(),
                notes: "• Corrections de bugs et améliorations de stabilité.\n• Optimisation de la latence audio et vidéo.\n• Nouvelles traductions de l'interface.".to_string(),
                html_url: update::RELEASES_URL.to_string(),
                assets: Vec::new(),
            });
        }
        harness.run();
        harness
            .render()
            .unwrap()
            .save(out_dir.join("06-mise-a-jour.png"))
            .unwrap();

        {
            let app = harness.state_mut();
            app.show_update_dialog = false;
            app.tab = Tab::Share;
            app.share_audio = true;
            app.apply_theme(theme::by_id("crisp"));
        }
        harness.run();
        harness
            .render()
            .unwrap()
            .save(out_dir.join("07-theme-clair.png"))
            .unwrap();
    }

    #[test]
    fn normalize_pointer_maps_to_normalized_range() {
        let rect = egui::Rect::from_min_size(egui::pos2(100.0, 50.0), Vec2::new(400.0, 300.0));
        assert_eq!(normalize_pointer(rect.min, rect), Some((0, 0)));
        assert_eq!(
            normalize_pointer(rect.min + Vec2::new(200.0, 150.0), rect),
            Some((32_768, 32_768))
        );
        assert_eq!(normalize_pointer(rect.max, rect), Some((65_535, 65_535)));
        // Hors de la zone vidéo : borné aux extrémités.
        assert_eq!(
            normalize_pointer(rect.min - Vec2::new(50.0, 50.0), rect),
            Some((0, 0))
        );
        assert_eq!(
            normalize_pointer(rect.max + Vec2::new(50.0, 50.0), rect),
            Some((65_535, 65_535))
        );
        let empty = egui::Rect::from_min_size(egui::pos2(0.0, 0.0), Vec2::ZERO);
        assert_eq!(normalize_pointer(egui::pos2(0.0, 0.0), empty), None);
    }

    #[test]
    fn wheel_detents_converts_line_point_and_page_units() {
        use egui::MouseWheelUnit::{Line, Page, Point};

        let mut accum = Vec2::ZERO;
        assert_eq!(
            wheel_detents(Line, Vec2::new(0.0, 1.0), &mut accum),
            (0, 120)
        );
        assert_eq!(
            wheel_detents(Line, Vec2::new(1.0, -1.0), &mut accum),
            (120, -120)
        );
        assert_eq!(
            wheel_detents(Page, Vec2::new(0.0, 1.0), &mut accum),
            (0, 360)
        );
        // Le mode Point (pixels/trackpad) accumule avant de produire un cran
        // (40 px = un cran) sans produire de cran parasite sur l'autre axe.
        assert_eq!(
            wheel_detents(Point, Vec2::new(0.0, 20.0), &mut accum),
            (0, 0)
        );
        assert_eq!(
            wheel_detents(Point, Vec2::new(0.0, 20.0), &mut accum),
            (0, 120)
        );
        assert_eq!(
            wheel_detents(Point, Vec2::new(-40.0, 0.0), &mut accum),
            (-120, 0)
        );
    }
}
