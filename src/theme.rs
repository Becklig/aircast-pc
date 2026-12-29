//! Palettes de couleurs de l'interface (10 thèmes sélectionnables).

use eframe::egui::Color32;
use std::cell::Cell;

/// Palette complète d'un thème. Toutes les couleurs sont opaques.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Theme {
    pub id: &'static str,
    pub name: &'static str,
    pub subtitle: &'static str,
    /// Thème clair : ajuste les visuels egui (fenêtres, curseurs, menus).
    pub light: bool,
    pub bg: Color32,
    pub sidebar_bg: Color32,
    pub header_bg: Color32,
    pub card: Color32,
    pub card_soft: Color32,
    pub field_bg: Color32,
    pub border: Color32,
    pub border_soft: Color32,
    pub text: Color32,
    pub muted: Color32,
    pub accent: Color32,
    pub accent_text: Color32,
    pub accent_soft: Color32,
    pub selected_bg: Color32,
    pub hover_bg: Color32,
    pub success: Color32,
    pub danger: Color32,
    pub danger_bg: Color32,
    pub danger_border: Color32,
    pub danger_text: Color32,
    pub warning: Color32,
}

const fn rgb(r: u8, g: u8, b: u8) -> Color32 {
    Color32::from_rgb(r, g, b)
}

pub const THEMES: [Theme; 10] = [
    // 01. Nordic Dark (Bleu Polaire) — thème par défaut
    Theme {
        id: "nordic",
        name: "Nordic Dark",
        subtitle: "Bleu Polaire",
        light: false,
        bg: rgb(14, 21, 31),
        sidebar_bg: rgb(17, 25, 36),
        header_bg: rgb(20, 28, 39),
        card: rgb(22, 31, 43),
        card_soft: rgb(30, 41, 57),
        field_bg: rgb(16, 23, 34),
        border: rgb(38, 52, 70),
        border_soft: rgb(30, 41, 56),
        text: rgb(233, 238, 247),
        muted: rgb(140, 155, 177),
        accent: rgb(65, 121, 230),
        accent_text: rgb(255, 255, 255),
        accent_soft: rgb(32, 51, 86),
        selected_bg: rgb(30, 45, 68),
        hover_bg: rgb(24, 34, 49),
        success: rgb(62, 207, 142),
        danger: rgb(255, 107, 107),
        danger_bg: rgb(52, 24, 34),
        danger_border: rgb(130, 58, 70),
        danger_text: rgb(255, 176, 176),
        warning: rgb(255, 180, 84),
    },
    // 02. Amethyst Night (Violet & Néon)
    Theme {
        id: "amethyst",
        name: "Amethyst Night",
        subtitle: "Violet & Néon",
        light: false,
        bg: rgb(20, 15, 34),
        sidebar_bg: rgb(24, 17, 40),
        header_bg: rgb(28, 20, 46),
        card: rgb(29, 22, 48),
        card_soft: rgb(47, 34, 74),
        field_bg: rgb(17, 12, 29),
        border: rgb(66, 48, 98),
        border_soft: rgb(45, 33, 70),
        text: rgb(240, 234, 255),
        muted: rgb(166, 148, 197),
        accent: rgb(166, 107, 255),
        accent_text: rgb(22, 12, 38),
        accent_soft: rgb(60, 38, 104),
        selected_bg: rgb(54, 36, 92),
        hover_bg: rgb(37, 27, 60),
        success: rgb(88, 220, 170),
        danger: rgb(255, 110, 150),
        danger_bg: rgb(58, 25, 48),
        danger_border: rgb(140, 60, 100),
        danger_text: rgb(255, 184, 206),
        warning: rgb(255, 190, 100),
    },
    // 03. Crisp Light (Clair Épuré)
    Theme {
        id: "crisp",
        name: "Crisp Light",
        subtitle: "Clair Épuré",
        light: true,
        bg: rgb(244, 246, 250),
        sidebar_bg: rgb(250, 251, 253),
        header_bg: rgb(255, 255, 255),
        card: rgb(255, 255, 255),
        card_soft: rgb(238, 241, 246),
        field_bg: rgb(246, 248, 251),
        border: rgb(211, 218, 228),
        border_soft: rgb(227, 232, 239),
        text: rgb(24, 32, 48),
        muted: rgb(103, 115, 133),
        accent: rgb(47, 95, 208),
        accent_text: rgb(255, 255, 255),
        accent_soft: rgb(222, 232, 252),
        selected_bg: rgb(227, 235, 250),
        hover_bg: rgb(241, 244, 249),
        success: rgb(24, 158, 102),
        danger: rgb(214, 58, 66),
        danger_bg: rgb(253, 232, 234),
        danger_border: rgb(234, 158, 163),
        danger_text: rgb(160, 32, 40),
        warning: rgb(185, 118, 20),
    },
    // 04. Cyber Teal (Cyan & Pétrole)
    Theme {
        id: "cyber",
        name: "Cyber Teal",
        subtitle: "Cyan & Pétrole",
        light: false,
        bg: rgb(8, 25, 32),
        sidebar_bg: rgb(11, 31, 39),
        header_bg: rgb(14, 37, 45),
        card: rgb(13, 38, 46),
        card_soft: rgb(20, 55, 64),
        field_bg: rgb(7, 22, 29),
        border: rgb(29, 77, 88),
        border_soft: rgb(24, 61, 71),
        text: rgb(222, 248, 247),
        muted: rgb(124, 171, 176),
        accent: rgb(43, 212, 214),
        accent_text: rgb(5, 24, 28),
        accent_soft: rgb(15, 72, 80),
        selected_bg: rgb(18, 66, 76),
        hover_bg: rgb(15, 46, 55),
        success: rgb(66, 224, 164),
        danger: rgb(255, 107, 120),
        danger_bg: rgb(55, 22, 32),
        danger_border: rgb(132, 58, 74),
        danger_text: rgb(255, 178, 186),
        warning: rgb(255, 190, 96),
    },
    // 05. Carbon & Amber (Noir & Orange Électrique)
    Theme {
        id: "carbon",
        name: "Carbon & Amber",
        subtitle: "Noir & Orange Électrique",
        light: false,
        bg: rgb(16, 16, 18),
        sidebar_bg: rgb(20, 20, 22),
        header_bg: rgb(23, 23, 25),
        card: rgb(27, 27, 30),
        card_soft: rgb(38, 38, 42),
        field_bg: rgb(14, 14, 16),
        border: rgb(58, 56, 54),
        border_soft: rgb(40, 39, 38),
        text: rgb(243, 239, 233),
        muted: rgb(163, 156, 147),
        accent: rgb(255, 138, 32),
        accent_text: rgb(28, 14, 2),
        accent_soft: rgb(74, 46, 22),
        selected_bg: rgb(59, 43, 28),
        hover_bg: rgb(31, 29, 28),
        success: rgb(104, 207, 132),
        danger: rgb(255, 99, 99),
        danger_bg: rgb(54, 24, 24),
        danger_border: rgb(128, 58, 52),
        danger_text: rgb(255, 178, 174),
        warning: rgb(255, 190, 84),
    },
    // 06. Forest Moss (Vert Émeraude & Sauge)
    Theme {
        id: "forest",
        name: "Forest Moss",
        subtitle: "Vert Émeraude & Sauge",
        light: false,
        bg: rgb(14, 27, 23),
        sidebar_bg: rgb(18, 33, 28),
        header_bg: rgb(21, 38, 32),
        card: rgb(20, 38, 32),
        card_soft: rgb(28, 52, 43),
        field_bg: rgb(12, 24, 20),
        border: rgb(43, 78, 64),
        border_soft: rgb(32, 59, 48),
        text: rgb(228, 241, 230),
        muted: rgb(142, 171, 152),
        accent: rgb(52, 199, 123),
        accent_text: rgb(7, 25, 16),
        accent_soft: rgb(25, 74, 54),
        selected_bg: rgb(26, 67, 50),
        hover_bg: rgb(24, 44, 37),
        success: rgb(88, 214, 144),
        danger: rgb(255, 110, 110),
        danger_bg: rgb(55, 24, 26),
        danger_border: rgb(130, 60, 62),
        danger_text: rgb(255, 180, 180),
        warning: rgb(255, 190, 100),
    },
    // 07. Warm Cream & Navy (Sable & Indigo)
    Theme {
        id: "warm",
        name: "Warm Cream & Navy",
        subtitle: "Sable & Indigo",
        light: true,
        bg: rgb(246, 242, 234),
        sidebar_bg: rgb(250, 247, 241),
        header_bg: rgb(252, 249, 243),
        card: rgb(255, 252, 246),
        card_soft: rgb(240, 235, 225),
        field_bg: rgb(249, 245, 238),
        border: rgb(218, 208, 192),
        border_soft: rgb(232, 224, 211),
        text: rgb(28, 38, 60),
        muted: rgb(112, 108, 103),
        accent: rgb(38, 57, 96),
        accent_text: rgb(255, 251, 243),
        accent_soft: rgb(222, 226, 238),
        selected_bg: rgb(226, 229, 238),
        hover_bg: rgb(243, 239, 231),
        success: rgb(26, 146, 101),
        danger: rgb(196, 65, 65),
        danger_bg: rgb(250, 232, 229),
        danger_border: rgb(225, 168, 162),
        danger_text: rgb(144, 38, 38),
        warning: rgb(166, 112, 26),
    },
    // 08. Solarized Dark (Bleu Abysse & Turquoise)
    Theme {
        id: "solarized",
        name: "Solarized Dark",
        subtitle: "Bleu Abysse & Turquoise",
        light: false,
        bg: rgb(7, 40, 52),
        sidebar_bg: rgb(9, 47, 59),
        header_bg: rgb(11, 53, 65),
        card: rgb(11, 54, 66),
        card_soft: rgb(19, 71, 84),
        field_bg: rgb(6, 35, 46),
        border: rgb(30, 91, 105),
        border_soft: rgb(21, 72, 86),
        text: rgb(226, 247, 245),
        muted: rgb(137, 183, 187),
        accent: rgb(45, 204, 180),
        accent_text: rgb(4, 30, 28),
        accent_soft: rgb(17, 79, 78),
        selected_bg: rgb(17, 75, 78),
        hover_bg: rgb(14, 63, 76),
        success: rgb(72, 214, 155),
        danger: rgb(255, 112, 122),
        danger_bg: rgb(58, 24, 34),
        danger_border: rgb(135, 60, 74),
        danger_text: rgb(255, 180, 188),
        warning: rgb(255, 196, 100),
    },
    // 09. Dracula / Retro Cyber (Mauve & Rose)
    Theme {
        id: "dracula",
        name: "Dracula / Retro Cyber",
        subtitle: "Mauve & Rose",
        light: false,
        bg: rgb(24, 22, 36),
        sidebar_bg: rgb(28, 26, 42),
        header_bg: rgb(32, 30, 48),
        card: rgb(34, 32, 50),
        card_soft: rgb(48, 45, 69),
        field_bg: rgb(20, 18, 31),
        border: rgb(66, 61, 92),
        border_soft: rgb(47, 43, 68),
        text: rgb(245, 238, 255),
        muted: rgb(170, 160, 194),
        accent: rgb(255, 121, 198),
        accent_text: rgb(35, 12, 28),
        accent_soft: rgb(82, 39, 70),
        selected_bg: rgb(64, 40, 66),
        hover_bg: rgb(41, 38, 59),
        success: rgb(80, 250, 168),
        danger: rgb(255, 85, 117),
        danger_bg: rgb(62, 22, 40),
        danger_border: rgb(142, 54, 86),
        danger_text: rgb(255, 174, 192),
        warning: rgb(255, 184, 108),
    },
    // 10. Monochrome Stealth (Gris Acier & Blanc)
    Theme {
        id: "monochrome",
        name: "Monochrome Stealth",
        subtitle: "Gris Acier & Blanc",
        light: false,
        bg: rgb(15, 16, 18),
        sidebar_bg: rgb(20, 21, 23),
        header_bg: rgb(23, 24, 26),
        card: rgb(25, 26, 29),
        card_soft: rgb(38, 40, 44),
        field_bg: rgb(13, 14, 16),
        border: rgb(62, 65, 70),
        border_soft: rgb(42, 44, 48),
        text: rgb(241, 243, 245),
        muted: rgb(158, 163, 170),
        accent: rgb(235, 238, 242),
        accent_text: rgb(18, 20, 23),
        accent_soft: rgb(55, 58, 63),
        selected_bg: rgb(48, 51, 56),
        hover_bg: rgb(30, 32, 36),
        success: rgb(182, 214, 190),
        danger: rgb(255, 120, 120),
        danger_bg: rgb(50, 26, 28),
        danger_border: rgb(120, 62, 66),
        danger_text: rgb(255, 180, 180),
        warning: rgb(238, 206, 140),
    },
];

pub const DEFAULT_THEME_ID: &str = "nordic";

thread_local! {
    static ACTIVE: Cell<Theme> = const { Cell::new(THEMES[0]) };
}

/// Thème actuellement appliqué (variable de thread, l'interface vit sur un seul thread).
pub fn active() -> Theme {
    ACTIVE.with(Cell::get)
}

pub fn set_active(theme: Theme) {
    ACTIVE.with(|cell| cell.set(theme));
}

pub fn by_id(id: &str) -> Theme {
    THEMES
        .iter()
        .copied()
        .find(|theme| theme.id == id)
        .unwrap_or(THEMES[0])
}

pub fn is_valid_id(id: &str) -> bool {
    THEMES.iter().any(|theme| theme.id == id)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn theme_ids_are_unique_and_lookup_works() {
        let mut ids: Vec<&str> = THEMES.iter().map(|theme| theme.id).collect();
        ids.sort_unstable();
        ids.dedup();
        assert_eq!(ids.len(), 10);
        assert_eq!(by_id("crisp").name, "Crisp Light");
        assert!(by_id("crisp").light);
        assert_eq!(by_id("inconnu").id, DEFAULT_THEME_ID);
        assert!(is_valid_id("dracula"));
        assert!(!is_valid_id(""));
    }
}
