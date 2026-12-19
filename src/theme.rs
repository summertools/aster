//! Colour themes for the terminal UI.
//!
//! Terminals without truecolor support (for example macOS Terminal.app on
//! Catalina) receive a carefully chosen 256-colour palette. `NO_COLOR` switches
//! to a monochrome theme that relies on modifiers instead of colour.

use ratatui::style::Color;

use crate::config::ColorMode;

#[derive(Clone, Debug)]
pub struct Theme {
    pub minimal: bool,
    pub truecolor: bool,
    pub bg: Color,
    pub panel: Color,
    pub panel_alt: Color,
    pub border: Color,
    pub border_focus: Color,
    pub fg: Color,
    pub muted: Color,
    pub dim: Color,
    pub accent: Color,
    pub accent2: Color,
    pub user: Color,
    pub success: Color,
    pub warn: Color,
    pub error: Color,
    pub code_fg: Color,
    pub code_bg: Color,
    pub diff_add: Color,
    pub diff_del: Color,
    pub selection_bg: Color,
    pub selection_fg: Color,
    pub input_bg: Color,
}

impl Theme {
    /// Choose a palette from configuration and environment.
    pub fn detect(mode: ColorMode) -> Self {
        if std::env::var_os("NO_COLOR").is_some() {
            return Self::minimal();
        }
        let truecolor = match mode {
            ColorMode::On => true,
            ColorMode::Off => false,
            ColorMode::Auto => detect_truecolor(),
        };
        if truecolor {
            Self::truecolor()
        } else {
            Self::indexed256()
        }
    }

    pub fn minimal() -> Self {
        Self {
            minimal: true,
            truecolor: false,
            bg: Color::Reset,
            panel: Color::Reset,
            panel_alt: Color::Reset,
            border: Color::Reset,
            border_focus: Color::Reset,
            fg: Color::Reset,
            muted: Color::Reset,
            dim: Color::Reset,
            accent: Color::Reset,
            accent2: Color::Reset,
            user: Color::Reset,
            success: Color::Reset,
            warn: Color::Reset,
            error: Color::Reset,
            code_fg: Color::Reset,
            code_bg: Color::Reset,
            diff_add: Color::Reset,
            diff_del: Color::Reset,
            selection_bg: Color::Reset,
            selection_fg: Color::Reset,
            input_bg: Color::Reset,
        }
    }

    /// Truecolor palette (dark, calm, high contrast).
    pub fn truecolor() -> Self {
        Self {
            minimal: false,
            truecolor: true,
            bg: Color::Rgb(13, 17, 23),
            panel: Color::Rgb(19, 25, 34),
            panel_alt: Color::Rgb(25, 33, 45),
            border: Color::Rgb(45, 57, 75),
            border_focus: Color::Rgb(125, 211, 252),
            fg: Color::Rgb(216, 222, 233),
            muted: Color::Rgb(129, 143, 164),
            dim: Color::Rgb(90, 103, 122),
            accent: Color::Rgb(125, 211, 252),
            accent2: Color::Rgb(196, 181, 253),
            user: Color::Rgb(147, 197, 253),
            success: Color::Rgb(134, 239, 172),
            warn: Color::Rgb(252, 211, 77),
            error: Color::Rgb(252, 165, 165),
            code_fg: Color::Rgb(226, 232, 240),
            code_bg: Color::Rgb(22, 29, 41),
            diff_add: Color::Rgb(134, 239, 172),
            diff_del: Color::Rgb(252, 165, 165),
            selection_bg: Color::Rgb(38, 56, 78),
            selection_fg: Color::Rgb(240, 246, 252),
            input_bg: Color::Rgb(17, 23, 32),
        }
    }

    /// 256-colour fallback that works in macOS Terminal.app and other classic
    /// terminals.
    pub fn indexed256() -> Self {
        Self {
            minimal: false,
            truecolor: false,
            bg: Color::Indexed(234),
            panel: Color::Indexed(235),
            panel_alt: Color::Indexed(236),
            border: Color::Indexed(239),
            border_focus: Color::Indexed(117),
            fg: Color::Indexed(252),
            muted: Color::Indexed(245),
            dim: Color::Indexed(241),
            accent: Color::Indexed(117),
            accent2: Color::Indexed(183),
            user: Color::Indexed(111),
            success: Color::Indexed(114),
            warn: Color::Indexed(221),
            error: Color::Indexed(210),
            code_fg: Color::Indexed(253),
            code_bg: Color::Indexed(236),
            diff_add: Color::Indexed(114),
            diff_del: Color::Indexed(210),
            selection_bg: Color::Indexed(24),
            selection_fg: Color::Indexed(255),
            input_bg: Color::Indexed(235),
        }
    }
}

fn detect_truecolor() -> bool {
    if let Ok(colorterm) = std::env::var("COLORTERM") {
        let lower = colorterm.to_ascii_lowercase();
        if lower.contains("truecolor") || lower.contains("24bit") {
            return true;
        }
    }
    // TERM_PROGRAM is only a hint; known modern terminals advertise truecolor
    // via COLORTERM, so this deliberately stays conservative.
    matches!(
        std::env::var("TERM").unwrap_or_default().as_str(),
        "xterm-kitty" | "xterm-ghostty" | "wezterm" | "alacritty"
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn palettes_have_distinct_key_colours() {
        let tc = Theme::truecolor();
        assert_ne!(tc.bg, tc.fg);
        assert_ne!(tc.accent, tc.error);
        let idx = Theme::indexed256();
        assert!(matches!(idx.bg, Color::Indexed(_)));
        assert!(!idx.minimal);
        assert!(Theme::minimal().minimal);
    }
}
