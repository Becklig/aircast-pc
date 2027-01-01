//! Contrôle à distance : événements d'entrée, conversion des coordonnées
//! normalisées et injection souris/clavier sur l'hôte.
//!
//! Sous Windows, l'injection passe par `SetCursorPos` et `SendInput`.
//! Sous Linux X11, elle utilise l'extension XTEST (`x11rb`). Le contrôle
//! n'est pas disponible sous Wayland natif : l'application l'indique
//! explicitement dans l'interface et l'hôte ne l'annonce pas aux spectateurs.

use crate::capture::CaptureBounds;

/// Unité de molette transmise sur le réseau : 120 correspond à un cran,
/// comme `WHEEL_DELTA` sous Windows.
pub const WHEEL_DETENT: i16 = 120;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum MouseButton {
    Left,
    Right,
    Middle,
    Back,
    Forward,
}

impl MouseButton {
    pub fn code(self) -> u8 {
        match self {
            MouseButton::Left => 1,
            MouseButton::Right => 2,
            MouseButton::Middle => 3,
            MouseButton::Back => 4,
            MouseButton::Forward => 5,
        }
    }

    pub fn from_code(code: u8) -> Option<Self> {
        Some(match code {
            1 => MouseButton::Left,
            2 => MouseButton::Right,
            3 => MouseButton::Middle,
            4 => MouseButton::Back,
            5 => MouseButton::Forward,
            _ => return None,
        })
    }
}

/// Touches du clavier prises en charge par le contrôle à distance.
///
/// Les valeurs sont stables sur le fil (protocole v5) et indépendantes des
/// codes virtuels Windows ou des keycodes X11.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[repr(u16)]
pub enum ControlKey {
    A = 1,
    B = 2,
    C = 3,
    D = 4,
    E = 5,
    F = 6,
    G = 7,
    H = 8,
    I = 9,
    J = 10,
    K = 11,
    L = 12,
    M = 13,
    N = 14,
    O = 15,
    P = 16,
    Q = 17,
    R = 18,
    S = 19,
    T = 20,
    U = 21,
    V = 22,
    W = 23,
    X = 24,
    Y = 25,
    Z = 26,
    Digit0 = 30,
    Digit1 = 31,
    Digit2 = 32,
    Digit3 = 33,
    Digit4 = 34,
    Digit5 = 35,
    Digit6 = 36,
    Digit7 = 37,
    Digit8 = 38,
    Digit9 = 39,
    Enter = 40,
    Escape = 41,
    Backspace = 42,
    Tab = 43,
    Space = 44,
    Delete = 45,
    Insert = 46,
    Home = 47,
    End = 48,
    PageUp = 49,
    PageDown = 50,
    ArrowUp = 51,
    ArrowDown = 52,
    ArrowLeft = 53,
    ArrowRight = 54,
    F1 = 60,
    F2 = 61,
    F3 = 62,
    F4 = 63,
    F5 = 64,
    F6 = 65,
    F7 = 66,
    F8 = 67,
    F9 = 68,
    F10 = 69,
    F11 = 70,
    F12 = 71,
    Minus = 80,
    Equal = 81,
    OpenBracket = 82,
    CloseBracket = 83,
    Backslash = 84,
    Semicolon = 85,
    Quote = 86,
    Backtick = 87,
    Comma = 88,
    Period = 89,
    Slash = 90,
    CapsLock = 91,
    NumLock = 92,
    ScrollLock = 93,
    PrintScreen = 94,
    Pause = 95,
    Menu = 96,
    ShiftLeft = 100,
    ShiftRight = 101,
    ControlLeft = 102,
    ControlRight = 103,
    AltLeft = 104,
    AltRight = 105,
    SuperLeft = 106,
    SuperRight = 107,
}

impl ControlKey {
    pub fn code(self) -> u16 {
        self as u16
    }

    pub fn from_code(code: u16) -> Option<Self> {
        Some(match code {
            1 => Self::A,
            2 => Self::B,
            3 => Self::C,
            4 => Self::D,
            5 => Self::E,
            6 => Self::F,
            7 => Self::G,
            8 => Self::H,
            9 => Self::I,
            10 => Self::J,
            11 => Self::K,
            12 => Self::L,
            13 => Self::M,
            14 => Self::N,
            15 => Self::O,
            16 => Self::P,
            17 => Self::Q,
            18 => Self::R,
            19 => Self::S,
            20 => Self::T,
            21 => Self::U,
            22 => Self::V,
            23 => Self::W,
            24 => Self::X,
            25 => Self::Y,
            26 => Self::Z,
            30 => Self::Digit0,
            31 => Self::Digit1,
            32 => Self::Digit2,
            33 => Self::Digit3,
            34 => Self::Digit4,
            35 => Self::Digit5,
            36 => Self::Digit6,
            37 => Self::Digit7,
            38 => Self::Digit8,
            39 => Self::Digit9,
            40 => Self::Enter,
            41 => Self::Escape,
            42 => Self::Backspace,
            43 => Self::Tab,
            44 => Self::Space,
            45 => Self::Delete,
            46 => Self::Insert,
            47 => Self::Home,
            48 => Self::End,
            49 => Self::PageUp,
            50 => Self::PageDown,
            51 => Self::ArrowUp,
            52 => Self::ArrowDown,
            53 => Self::ArrowLeft,
            54 => Self::ArrowRight,
            60 => Self::F1,
            61 => Self::F2,
            62 => Self::F3,
            63 => Self::F4,
            64 => Self::F5,
            65 => Self::F6,
            66 => Self::F7,
            67 => Self::F8,
            68 => Self::F9,
            69 => Self::F10,
            70 => Self::F11,
            71 => Self::F12,
            80 => Self::Minus,
            81 => Self::Equal,
            82 => Self::OpenBracket,
            83 => Self::CloseBracket,
            84 => Self::Backslash,
            85 => Self::Semicolon,
            86 => Self::Quote,
            87 => Self::Backtick,
            88 => Self::Comma,
            89 => Self::Period,
            90 => Self::Slash,
            91 => Self::CapsLock,
            92 => Self::NumLock,
            93 => Self::ScrollLock,
            94 => Self::PrintScreen,
            95 => Self::Pause,
            96 => Self::Menu,
            100 => Self::ShiftLeft,
            101 => Self::ShiftRight,
            102 => Self::ControlLeft,
            103 => Self::ControlRight,
            104 => Self::AltLeft,
            105 => Self::AltRight,
            106 => Self::SuperLeft,
            107 => Self::SuperRight,
            _ => return None,
        })
    }
}

impl ControlKey {
    /// Indique s'il s'agit d'une touche modificatrice (Maj, Ctrl, Alt, Super).
    pub fn is_modifier(self) -> bool {
        matches!(
            self,
            ControlKey::ShiftLeft
                | ControlKey::ShiftRight
                | ControlKey::ControlLeft
                | ControlKey::ControlRight
                | ControlKey::AltLeft
                | ControlKey::AltRight
                | ControlKey::SuperLeft
                | ControlKey::SuperRight
        )
    }
}

/// Traduit une touche egui (touche logique, indépendante du clavier) vers le
/// code de touche stable du protocole v5.
pub fn control_key_from_egui(key: eframe::egui::Key) -> Option<ControlKey> {
    use eframe::egui::Key as K;
    use ControlKey as C;
    Some(match key {
        K::A => C::A,
        K::B => C::B,
        K::C => C::C,
        K::D => C::D,
        K::E => C::E,
        K::F => C::F,
        K::G => C::G,
        K::H => C::H,
        K::I => C::I,
        K::J => C::J,
        K::K => C::K,
        K::L => C::L,
        K::M => C::M,
        K::N => C::N,
        K::O => C::O,
        K::P => C::P,
        K::Q => C::Q,
        K::R => C::R,
        K::S => C::S,
        K::T => C::T,
        K::U => C::U,
        K::V => C::V,
        K::W => C::W,
        K::X => C::X,
        K::Y => C::Y,
        K::Z => C::Z,
        K::Num0 => C::Digit0,
        K::Num1 => C::Digit1,
        K::Num2 => C::Digit2,
        K::Num3 => C::Digit3,
        K::Num4 => C::Digit4,
        K::Num5 => C::Digit5,
        K::Num6 => C::Digit6,
        K::Num7 => C::Digit7,
        K::Num8 => C::Digit8,
        K::Num9 => C::Digit9,
        K::Enter => C::Enter,
        K::Escape => C::Escape,
        K::Backspace => C::Backspace,
        K::Tab => C::Tab,
        K::Space => C::Space,
        K::Delete => C::Delete,
        K::Insert => C::Insert,
        K::Home => C::Home,
        K::End => C::End,
        K::PageUp => C::PageUp,
        K::PageDown => C::PageDown,
        K::ArrowUp => C::ArrowUp,
        K::ArrowDown => C::ArrowDown,
        K::ArrowLeft => C::ArrowLeft,
        K::ArrowRight => C::ArrowRight,
        K::F1 => C::F1,
        K::F2 => C::F2,
        K::F3 => C::F3,
        K::F4 => C::F4,
        K::F5 => C::F5,
        K::F6 => C::F6,
        K::F7 => C::F7,
        K::F8 => C::F8,
        K::F9 => C::F9,
        K::F10 => C::F10,
        K::F11 => C::F11,
        K::F12 => C::F12,
        K::Minus => C::Minus,
        K::Equals | K::Plus => C::Equal,
        K::OpenBracket | K::OpenCurlyBracket => C::OpenBracket,
        K::CloseBracket | K::CloseCurlyBracket => C::CloseBracket,
        K::Backslash | K::Pipe | K::IntlBackslash => C::Backslash,
        K::Semicolon | K::Colon => C::Semicolon,
        K::Quote => C::Quote,
        K::Backtick => C::Backtick,
        K::Comma => C::Comma,
        K::Period => C::Period,
        K::Slash | K::Questionmark => C::Slash,
        K::Exclamationmark => C::Digit1,
        K::Copy => C::C,
        K::Cut => C::X,
        K::Paste => C::V,
        K::CapsLock => C::CapsLock,
        K::NumLock => C::NumLock,
        K::ScrollLock => C::ScrollLock,
        K::PrintScreen => C::PrintScreen,
        K::Pause => C::Pause,
        K::Menu => C::Menu,
        K::ShiftLeft => C::ShiftLeft,
        K::ShiftRight => C::ShiftRight,
        K::ControlLeft => C::ControlLeft,
        K::ControlRight => C::ControlRight,
        K::AltLeft => C::AltLeft,
        K::AltRight => C::AltRight,
        K::SuperLeft => C::SuperLeft,
        K::SuperRight => C::SuperRight,
        _ => return None,
    })
}

/// Événement d'entrée envoyé par le spectateur (coordonnées normalisées
/// 0..=65535 pour la souris).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ControlEvent {
    PointerMove { x: u16, y: u16 },
    MouseButton { button: MouseButton, pressed: bool },
    Wheel { dx: i16, dy: i16 },
    Key { key: ControlKey, pressed: bool },
}

/// Événement prêt à être injecté sur l'hôte (coordonnées écran absolues).
#[cfg_attr(not(test), allow(dead_code))]
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum InjectedEvent {
    PointerMove { x: i32, y: i32 },
    MouseButton { button: MouseButton, pressed: bool },
    Wheel { dx: i16, dy: i16 },
    Key { key: ControlKey, pressed: bool },
}

/// Backend d'injection système. Les tests fournissent un backend qui
/// enregistre les événements sans toucher à la session réelle.
pub trait InputSink: Send + Sync {
    fn pointer_move(&self, x: i32, y: i32);
    fn mouse_button(&self, button: MouseButton, pressed: bool);
    fn wheel(&self, dx: i16, dy: i16);
    fn key(&self, key: ControlKey, pressed: bool);

    fn available(&self) -> bool {
        true
    }

    fn unavailable_reason(&self) -> Option<String> {
        None
    }
}

/// Convertit un événement réseau en événement injectable, en utilisant la
/// zone capturée courante pour replacer le pointeur au bon endroit.
pub fn apply_control_event(
    sink: &dyn InputSink,
    event: ControlEvent,
    bounds: Option<CaptureBounds>,
) {
    match event {
        ControlEvent::PointerMove { x, y } => {
            if let Some(bounds) = bounds {
                let (sx, sy) = bounds.map_normalized(x, y);
                sink.pointer_move(sx, sy);
            }
        }
        ControlEvent::MouseButton { button, pressed } => sink.mouse_button(button, pressed),
        ControlEvent::Wheel { dx, dy } => sink.wheel(dx, dy),
        ControlEvent::Key { key, pressed } => sink.key(key, pressed),
    }
}

/// Limitation connue de la plateforme avant même de tenter une connexion.
pub fn platform_limitation() -> Option<String> {
    #[cfg(target_os = "windows")]
    {
        None
    }
    #[cfg(all(target_os = "linux", not(target_env = "ohos")))]
    {
        let wayland = std::env::var_os("WAYLAND_DISPLAY").is_some()
            || std::env::var("XDG_SESSION_TYPE")
                .map(|value| value.eq_ignore_ascii_case("wayland"))
                .unwrap_or(false);
        if wayland {
            return Some(
                "Contrôle à distance indisponible sous Wayland natif : utilisez une session X11."
                    .to_string(),
            );
        }
        if std::env::var_os("DISPLAY").is_none() {
            return Some("Aucun affichage X11 détecté (DISPLAY absent).".to_string());
        }
        None
    }
    #[cfg(not(any(
        target_os = "windows",
        all(target_os = "linux", not(target_env = "ohos"))
    )))]
    {
        Some("Contrôle à distance non pris en charge sur ce système.".to_string())
    }
}

/// Crée le backend d'injection adapté à la plateforme courante.
pub fn create_platform_sink() -> std::sync::Arc<dyn InputSink> {
    std::sync::Arc::new(platform::PlatformSink::new())
}

#[cfg(all(target_os = "linux", not(target_env = "ohos")))]
mod platform {
    use super::*;
    use std::collections::HashMap;
    use std::sync::Mutex;
    use x11rb::connection::{Connection, RequestConnection};
    use x11rb::protocol::xproto::{self, ConnectionExt as _};
    use x11rb::protocol::xtest;
    use x11rb::rust_connection::RustConnection;

    struct X11State {
        conn: RustConnection,
        root: xproto::Window,
        keysyms: HashMap<u32, u8>,
    }

    impl X11State {
        fn connect() -> Result<Self, String> {
            let (conn, screen_num) =
                x11rb::connect(None).map_err(|e| format!("Connexion X11 impossible : {e}"))?;
            if conn
                .extension_information(xtest::X11_EXTENSION_NAME)
                .ok()
                .flatten()
                .is_none()
            {
                return Err(
                    "L'extension XTEST de X11 est requise pour le contrôle à distance.".to_string(),
                );
            }
            let setup = conn.setup();
            let root = setup
                .roots
                .get(screen_num)
                .map(|screen| screen.root)
                .ok_or_else(|| "Écran X11 introuvable.".to_string())?;
            let min = setup.min_keycode;
            let max = setup.max_keycode;
            let count = max.saturating_sub(min).saturating_add(1);
            let reply = conn
                .get_keyboard_mapping(min, count)
                .map_err(|e| format!("Clavier X11 indisponible : {e}"))?
                .reply()
                .map_err(|e| format!("Clavier X11 indisponible : {e}"))?;
            let per_keycode = reply.keysyms_per_keycode.max(1) as usize;
            let mut keysyms = HashMap::new();
            for (index, keycode) in (min..=max).enumerate() {
                let start = index * per_keycode;
                if start >= reply.keysyms.len() {
                    break;
                }
                for &sym in reply
                    .keysyms
                    .iter()
                    .skip(start)
                    .take(per_keycode)
                    .filter(|sym| **sym != 0)
                {
                    keysyms.entry(sym).or_insert(keycode);
                }
            }
            Ok(Self {
                conn,
                root,
                keysyms,
            })
        }

        fn keycode(&self, key: ControlKey) -> Option<u8> {
            let sym = keysym_for(key)?;
            self.keysyms.get(&sym).copied()
        }

        fn fake(&self, type_: u8, detail: u8, root: xproto::Window, root_x: i16, root_y: i16) {
            if xtest::fake_input(&self.conn, type_, detail, 0, root, root_x, root_y, 0).is_ok() {
                let _ = self.conn.flush();
            }
        }
    }

    pub struct PlatformSink {
        state: Mutex<Option<X11State>>,
        reason: Option<String>,
    }

    impl PlatformSink {
        pub fn new() -> Self {
            if let Some(reason) = platform_limitation() {
                return Self {
                    state: Mutex::new(None),
                    reason: Some(reason),
                };
            }
            match X11State::connect() {
                Ok(state) => Self {
                    state: Mutex::new(Some(state)),
                    reason: None,
                },
                Err(reason) => Self {
                    state: Mutex::new(None),
                    reason: Some(reason),
                },
            }
        }

        fn with_state(&self, action: impl FnOnce(&X11State)) {
            let guard = self.state.lock().unwrap_or_else(|e| e.into_inner());
            if let Some(state) = guard.as_ref() {
                action(state);
            }
        }
    }

    impl InputSink for PlatformSink {
        fn pointer_move(&self, x: i32, y: i32) {
            let x = x.clamp(i16::MIN as i32, i16::MAX as i32) as i16;
            let y = y.clamp(i16::MIN as i32, i16::MAX as i32) as i16;
            self.with_state(|state| {
                state.fake(xproto::MOTION_NOTIFY_EVENT, 0, state.root, x, y);
            });
        }

        fn mouse_button(&self, button: MouseButton, pressed: bool) {
            let detail = match button {
                MouseButton::Left => 1,
                MouseButton::Middle => 2,
                MouseButton::Right => 3,
                MouseButton::Back => 8,
                MouseButton::Forward => 9,
            };
            let type_ = if pressed {
                xproto::BUTTON_PRESS_EVENT
            } else {
                xproto::BUTTON_RELEASE_EVENT
            };
            self.with_state(|state| state.fake(type_, detail, 0, 0, 0));
        }

        fn wheel(&self, dx: i16, dy: i16) {
            let vertical =
                (dy.unsigned_abs() as usize + WHEEL_DETENT as usize - 1) / WHEEL_DETENT as usize;
            let horizontal =
                (dx.unsigned_abs() as usize + WHEEL_DETENT as usize - 1) / WHEEL_DETENT as usize;
            let clicks = vertical.min(20) + horizontal.min(20);
            if clicks == 0 {
                return;
            }
            self.with_state(|state| {
                for _ in 0..vertical.min(20) {
                    let button = if dy > 0 { 4 } else { 5 };
                    state.fake(xproto::BUTTON_PRESS_EVENT, button, 0, 0, 0);
                    state.fake(xproto::BUTTON_RELEASE_EVENT, button, 0, 0, 0);
                }
                for _ in 0..horizontal.min(20) {
                    let button = if dx > 0 { 7 } else { 6 };
                    state.fake(xproto::BUTTON_PRESS_EVENT, button, 0, 0, 0);
                    state.fake(xproto::BUTTON_RELEASE_EVENT, button, 0, 0, 0);
                }
            });
        }

        fn key(&self, key: ControlKey, pressed: bool) {
            let type_ = if pressed {
                xproto::KEY_PRESS_EVENT
            } else {
                xproto::KEY_RELEASE_EVENT
            };
            self.with_state(|state| {
                if let Some(keycode) = state.keycode(key) {
                    state.fake(type_, keycode, 0, 0, 0);
                }
            });
        }

        fn available(&self) -> bool {
            self.state
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .is_some()
        }

        fn unavailable_reason(&self) -> Option<String> {
            self.reason.clone()
        }
    }

    fn keysym_for(key: ControlKey) -> Option<u32> {
        use ControlKey::*;
        let value = match key {
            A => b'a' as u32,
            B => b'b' as u32,
            C => b'c' as u32,
            D => b'd' as u32,
            E => b'e' as u32,
            F => b'f' as u32,
            G => b'g' as u32,
            H => b'h' as u32,
            I => b'i' as u32,
            J => b'j' as u32,
            K => b'k' as u32,
            L => b'l' as u32,
            M => b'm' as u32,
            N => b'n' as u32,
            O => b'o' as u32,
            P => b'p' as u32,
            Q => b'q' as u32,
            R => b'r' as u32,
            S => b's' as u32,
            T => b't' as u32,
            U => b'u' as u32,
            V => b'v' as u32,
            W => b'w' as u32,
            X => b'x' as u32,
            Y => b'y' as u32,
            Z => b'z' as u32,
            Digit0 => b'0' as u32,
            Digit1 => b'1' as u32,
            Digit2 => b'2' as u32,
            Digit3 => b'3' as u32,
            Digit4 => b'4' as u32,
            Digit5 => b'5' as u32,
            Digit6 => b'6' as u32,
            Digit7 => b'7' as u32,
            Digit8 => b'8' as u32,
            Digit9 => b'9' as u32,
            Enter => 0xff0d,
            Escape => 0xff1b,
            Backspace => 0xff08,
            Tab => 0xff09,
            Space => 0x20,
            Delete => 0xffff,
            Insert => 0xff63,
            Home => 0xff50,
            End => 0xff57,
            PageUp => 0xff55,
            PageDown => 0xff56,
            ArrowUp => 0xff52,
            ArrowDown => 0xff54,
            ArrowLeft => 0xff51,
            ArrowRight => 0xff53,
            F1 => 0xffbe,
            F2 => 0xffbf,
            F3 => 0xffc0,
            F4 => 0xffc1,
            F5 => 0xffc2,
            F6 => 0xffc3,
            F7 => 0xffc4,
            F8 => 0xffc5,
            F9 => 0xffc6,
            F10 => 0xffc7,
            F11 => 0xffc8,
            F12 => 0xffc9,
            Minus => b'-' as u32,
            Equal => b'=' as u32,
            OpenBracket => b'[' as u32,
            CloseBracket => b']' as u32,
            Backslash => b'\\' as u32,
            Semicolon => b';' as u32,
            Quote => b'\'' as u32,
            Backtick => b'`' as u32,
            Comma => b',' as u32,
            Period => b'.' as u32,
            Slash => b'/' as u32,
            CapsLock => 0xffe5,
            NumLock => 0xff7f,
            ScrollLock => 0xff14,
            PrintScreen => 0xff61,
            Pause => 0xff13,
            Menu => 0xff67,
            ShiftLeft => 0xffe1,
            ShiftRight => 0xffe2,
            ControlLeft => 0xffe3,
            ControlRight => 0xffe4,
            AltLeft => 0xffe9,
            AltRight => 0xffea,
            SuperLeft => 0xffeb,
            SuperRight => 0xffec,
        };
        Some(value)
    }
}

#[cfg(target_os = "windows")]
mod platform {
    use super::*;
    use std::mem::size_of;
    use windows::Win32::UI::Input::KeyboardAndMouse::{
        MapVirtualKeyW, SendInput, INPUT, INPUT_0, INPUT_KEYBOARD, INPUT_MOUSE, KEYBDINPUT,
        KEYBD_EVENT_FLAGS, KEYEVENTF_EXTENDEDKEY, KEYEVENTF_KEYUP, MAPVK_VK_TO_VSC,
        MOUSEEVENTF_HWHEEL, MOUSEEVENTF_LEFTDOWN, MOUSEEVENTF_LEFTUP, MOUSEEVENTF_MIDDLEDOWN,
        MOUSEEVENTF_MIDDLEUP, MOUSEEVENTF_RIGHTDOWN, MOUSEEVENTF_RIGHTUP, MOUSEEVENTF_WHEEL,
        MOUSEEVENTF_XDOWN, MOUSEEVENTF_XUP, MOUSEINPUT, MOUSE_EVENT_FLAGS, VIRTUAL_KEY,
    };
    use windows::Win32::UI::WindowsAndMessaging::SetCursorPos;

    pub struct PlatformSink;

    impl PlatformSink {
        pub fn new() -> Self {
            Self
        }

        fn send_mouse(&self, flags: MOUSE_EVENT_FLAGS, dx: i32, dy: i32, data: u32) {
            let input = INPUT {
                r#type: INPUT_MOUSE,
                Anonymous: INPUT_0 {
                    mi: MOUSEINPUT {
                        dx,
                        dy,
                        mouseData: data,
                        dwFlags: flags,
                        time: 0,
                        dwExtraInfo: 0,
                    },
                },
            };
            unsafe {
                SendInput(&[input], size_of::<INPUT>() as i32);
            }
        }

        fn send_key(&self, vk: VIRTUAL_KEY, extended: bool, pressed: bool) {
            let scan = unsafe { MapVirtualKeyW(vk.0 as u32, MAPVK_VK_TO_VSC) } as u16;
            let mut flags = KEYBD_EVENT_FLAGS(0);
            if !pressed {
                flags |= KEYEVENTF_KEYUP;
            }
            if extended {
                flags |= KEYEVENTF_EXTENDEDKEY;
            }
            let input = INPUT {
                r#type: INPUT_KEYBOARD,
                Anonymous: INPUT_0 {
                    ki: KEYBDINPUT {
                        wVk: vk,
                        wScan: scan,
                        dwFlags: flags,
                        time: 0,
                        dwExtraInfo: 0,
                    },
                },
            };
            unsafe {
                SendInput(&[input], size_of::<INPUT>() as i32);
            }
        }
    }

    impl InputSink for PlatformSink {
        fn pointer_move(&self, x: i32, y: i32) {
            unsafe {
                let _ = SetCursorPos(x, y);
            }
        }

        fn mouse_button(&self, button: MouseButton, pressed: bool) {
            match button {
                MouseButton::Left => self.send_mouse(
                    if pressed {
                        MOUSEEVENTF_LEFTDOWN
                    } else {
                        MOUSEEVENTF_LEFTUP
                    },
                    0,
                    0,
                    0,
                ),
                MouseButton::Right => self.send_mouse(
                    if pressed {
                        MOUSEEVENTF_RIGHTDOWN
                    } else {
                        MOUSEEVENTF_RIGHTUP
                    },
                    0,
                    0,
                    0,
                ),
                MouseButton::Middle => self.send_mouse(
                    if pressed {
                        MOUSEEVENTF_MIDDLEDOWN
                    } else {
                        MOUSEEVENTF_MIDDLEUP
                    },
                    0,
                    0,
                    0,
                ),
                MouseButton::Back | MouseButton::Forward => {
                    let data = if button == MouseButton::Back { 1 } else { 2 };
                    self.send_mouse(
                        if pressed {
                            MOUSEEVENTF_XDOWN
                        } else {
                            MOUSEEVENTF_XUP
                        },
                        0,
                        0,
                        data,
                    );
                }
            }
        }

        fn wheel(&self, dx: i16, dy: i16) {
            if dy != 0 {
                self.send_mouse(MOUSEEVENTF_WHEEL, 0, 0, dy as i32 as u32);
            }
            if dx != 0 {
                self.send_mouse(MOUSEEVENTF_HWHEEL, 0, 0, dx as i32 as u32);
            }
        }

        fn key(&self, key: ControlKey, pressed: bool) {
            let (vk, extended) = vk_for(key);
            self.send_key(vk, extended, pressed);
        }
    }

    fn vk_for(key: ControlKey) -> (VIRTUAL_KEY, bool) {
        use ControlKey::*;
        // Lettres A..Z : codes virtuels 0x41..0x5A.
        if (A as u16..=Z as u16).contains(&key.code()) {
            return (VIRTUAL_KEY(0x41 + (key.code() - A.code())), false);
        }
        // Chiffres 0..9 : codes virtuels 0x30..0x39.
        if (Digit0 as u16..=Digit9 as u16).contains(&key.code()) {
            return (VIRTUAL_KEY(0x30 + (key.code() - Digit0.code())), false);
        }
        let (code, extended) = match key {
            Enter => (0x0D, false),
            Escape => (0x1B, false),
            Backspace => (0x08, false),
            Tab => (0x09, false),
            Space => (0x20, false),
            Delete => (0x2E, true),
            Insert => (0x2D, true),
            Home => (0x24, true),
            End => (0x23, true),
            PageUp => (0x21, true),
            PageDown => (0x22, true),
            ArrowLeft => (0x25, true),
            ArrowUp => (0x26, true),
            ArrowRight => (0x27, true),
            ArrowDown => (0x28, true),
            F1 => (0x70, false),
            F2 => (0x71, false),
            F3 => (0x72, false),
            F4 => (0x73, false),
            F5 => (0x74, false),
            F6 => (0x75, false),
            F7 => (0x76, false),
            F8 => (0x77, false),
            F9 => (0x78, false),
            F10 => (0x79, false),
            F11 => (0x7A, false),
            F12 => (0x7B, false),
            Minus => (0xBD, false),
            Equal => (0xBB, false),
            OpenBracket => (0xDB, false),
            CloseBracket => (0xDD, false),
            Backslash => (0xDC, false),
            Semicolon => (0xBA, false),
            Quote => (0xDE, false),
            Backtick => (0xC0, false),
            Comma => (0xBC, false),
            Period => (0xBE, false),
            Slash => (0xBF, false),
            CapsLock => (0x14, false),
            NumLock => (0x90, true),
            ScrollLock => (0x91, false),
            PrintScreen => (0x2C, true),
            Pause => (0x13, false),
            Menu => (0x5D, true),
            ShiftLeft => (0xA0, false),
            ShiftRight => (0xA1, false),
            ControlLeft => (0xA2, false),
            ControlRight => (0xA3, true),
            AltLeft => (0xA4, false),
            AltRight => (0xA5, true),
            SuperLeft => (0x5B, true),
            SuperRight => (0x5C, true),
            _ => return (VIRTUAL_KEY(0), false),
        };
        (VIRTUAL_KEY(code), extended)
    }
}

#[cfg(not(any(
    target_os = "windows",
    all(target_os = "linux", not(target_env = "ohos"))
)))]
mod platform {
    use super::*;

    pub struct PlatformSink;

    impl PlatformSink {
        pub fn new() -> Self {
            Self
        }
    }

    impl InputSink for PlatformSink {
        fn pointer_move(&self, _x: i32, _y: i32) {}
        fn mouse_button(&self, _button: MouseButton, _pressed: bool) {}
        fn wheel(&self, _dx: i16, _dy: i16) {}
        fn key(&self, _key: ControlKey, _pressed: bool) {}
        fn available(&self) -> bool {
            false
        }
        fn unavailable_reason(&self) -> Option<String> {
            platform_limitation()
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Mutex;

    struct RecordingSink {
        events: Mutex<Vec<InjectedEvent>>,
    }

    impl InputSink for RecordingSink {
        fn pointer_move(&self, x: i32, y: i32) {
            self.events
                .lock()
                .unwrap()
                .push(InjectedEvent::PointerMove { x, y });
        }
        fn mouse_button(&self, button: MouseButton, pressed: bool) {
            self.events
                .lock()
                .unwrap()
                .push(InjectedEvent::MouseButton { button, pressed });
        }
        fn wheel(&self, dx: i16, dy: i16) {
            self.events
                .lock()
                .unwrap()
                .push(InjectedEvent::Wheel { dx, dy });
        }
        fn key(&self, key: ControlKey, pressed: bool) {
            self.events
                .lock()
                .unwrap()
                .push(InjectedEvent::Key { key, pressed });
        }
    }

    #[test]
    fn control_events_map_to_captured_screen_coordinates() {
        let sink = RecordingSink {
            events: Mutex::new(Vec::new()),
        };
        let bounds = CaptureBounds {
            x: 100,
            y: 50,
            width: 1000,
            height: 500,
        };
        apply_control_event(
            &sink,
            ControlEvent::PointerMove { x: 0, y: 65_535 },
            Some(bounds),
        );
        apply_control_event(
            &sink,
            ControlEvent::PointerMove {
                x: 32_768,
                y: 32_768,
            },
            Some(bounds),
        );
        // Sans zone capturée connue, le déplacement est ignoré mais les
        // autres événements restent injectables.
        apply_control_event(&sink, ControlEvent::PointerMove { x: 10, y: 10 }, None);
        apply_control_event(
            &sink,
            ControlEvent::MouseButton {
                button: MouseButton::Left,
                pressed: true,
            },
            None,
        );
        apply_control_event(&sink, ControlEvent::Wheel { dx: 0, dy: 120 }, None);
        apply_control_event(
            &sink,
            ControlEvent::Key {
                key: ControlKey::A,
                pressed: true,
            },
            None,
        );
        let events = sink.events.lock().unwrap();
        assert_eq!(
            *events,
            vec![
                InjectedEvent::PointerMove { x: 100, y: 549 },
                InjectedEvent::PointerMove { x: 600, y: 300 },
                InjectedEvent::MouseButton {
                    button: MouseButton::Left,
                    pressed: true,
                },
                InjectedEvent::Wheel { dx: 0, dy: 120 },
                InjectedEvent::Key {
                    key: ControlKey::A,
                    pressed: true,
                },
            ]
        );
    }

    #[test]
    fn key_codes_roundtrip_and_mouse_codes_are_stable() {
        for key in [
            ControlKey::A,
            ControlKey::Z,
            ControlKey::Digit0,
            ControlKey::Digit9,
            ControlKey::ArrowLeft,
            ControlKey::F12,
            ControlKey::ControlLeft,
            ControlKey::SuperRight,
        ] {
            assert_eq!(ControlKey::from_code(key.code()), Some(key));
        }
        assert_eq!(ControlKey::from_code(0), None);
        assert_eq!(ControlKey::from_code(999), None);
        for button in [
            MouseButton::Left,
            MouseButton::Right,
            MouseButton::Middle,
            MouseButton::Back,
            MouseButton::Forward,
        ] {
            assert_eq!(MouseButton::from_code(button.code()), Some(button));
        }
        assert_eq!(MouseButton::from_code(0), None);
    }
    #[test]
    fn egui_keys_map_to_stable_control_codes() {
        use eframe::egui::Key as K;
        assert_eq!(control_key_from_egui(K::A), Some(ControlKey::A));
        assert_eq!(control_key_from_egui(K::Z), Some(ControlKey::Z));
        assert_eq!(control_key_from_egui(K::Num7), Some(ControlKey::Digit7));
        assert_eq!(
            control_key_from_egui(K::ArrowLeft),
            Some(ControlKey::ArrowLeft)
        );
        assert_eq!(control_key_from_egui(K::F11), Some(ControlKey::F11));
        assert_eq!(control_key_from_egui(K::Equals), Some(ControlKey::Equal));
        assert_eq!(control_key_from_egui(K::Plus), Some(ControlKey::Equal));
        assert_eq!(
            control_key_from_egui(K::Questionmark),
            Some(ControlKey::Slash)
        );
        assert_eq!(
            control_key_from_egui(K::ControlLeft),
            Some(ControlKey::ControlLeft)
        );
        assert_eq!(
            control_key_from_egui(K::ShiftRight),
            Some(ControlKey::ShiftRight)
        );
        assert_eq!(control_key_from_egui(K::F13), None);
        assert_eq!(control_key_from_egui(K::BrowserBack), None);
    }

    #[test]
    fn modifier_keys_are_identified() {
        assert!(ControlKey::ShiftLeft.is_modifier());
        assert!(ControlKey::AltRight.is_modifier());
        assert!(ControlKey::SuperLeft.is_modifier());
        assert!(!ControlKey::A.is_modifier());
        assert!(ControlKey::ControlLeft.is_modifier());
        assert!(!ControlKey::Escape.is_modifier());
    }
}
