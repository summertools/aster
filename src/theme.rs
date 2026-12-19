//! Built-in colour themes for the terminal UI.
//!
//! Every theme is defined once as RGB and rendered either as truecolor or as a
//! converted 256-colour palette for classic terminals such as macOS
//! Terminal.app. The default is **One Atom Dark**. `NO_COLOR` switches to a
//! modifier-based monochrome variant while keeping the selected theme id.

use ratatui::style::Color;

use crate::config::ColorMode;

pub const DEFAULT_THEME_ID: &str = "one-atom-dark";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Rgb(u8, u8, u8);

const fn rgb(r: u8, g: u8, b: u8) -> Rgb {
    Rgb(r, g, b)
}

#[derive(Clone, Copy)]
struct Palette {
    bg: Rgb,
    panel: Rgb,
    panel_alt: Rgb,
    border: Rgb,
    border_focus: Rgb,
    fg: Rgb,
    muted: Rgb,
    dim: Rgb,
    accent: Rgb,
    accent2: Rgb,
    user: Rgb,
    success: Rgb,
    warn: Rgb,
    error: Rgb,
    code_fg: Rgb,
    code_bg: Rgb,
    diff_add: Rgb,
    diff_del: Rgb,
    selection_bg: Rgb,
    selection_fg: Rgb,
    input_bg: Rgb,
}

/// Metadata and RGB palette for one built-in theme.
pub struct ThemeSpec {
    pub id: &'static str,
    pub name: &'static str,
    pub description: &'static str,
    pub dark: bool,
    palette: Palette,
}

/// All built-in themes in picker order.
pub const THEMES: &[ThemeSpec] = &[
    ThemeSpec {
        id: "one-atom-dark",
        name: "One Atom Dark",
        description: "The classic Atom One Dark palette · calm blue and green accents",
        dark: true,
        palette: Palette {
            bg: rgb(40, 44, 52),
            panel: rgb(33, 37, 43),
            panel_alt: rgb(44, 49, 58),
            border: rgb(62, 68, 81),
            border_focus: rgb(97, 175, 239),
            fg: rgb(171, 178, 191),
            muted: rgb(140, 148, 162),
            dim: rgb(92, 99, 112),
            accent: rgb(97, 175, 239),
            accent2: rgb(198, 120, 221),
            user: rgb(86, 182, 194),
            success: rgb(152, 195, 121),
            warn: rgb(229, 192, 123),
            error: rgb(224, 108, 117),
            code_fg: rgb(171, 178, 191),
            code_bg: rgb(33, 37, 43),
            diff_add: rgb(152, 195, 121),
            diff_del: rgb(224, 108, 117),
            selection_bg: rgb(62, 68, 81),
            selection_fg: rgb(255, 255, 255),
            input_bg: rgb(33, 37, 43),
        },
    },
    ThemeSpec {
        id: "one-light",
        name: "One Light",
        description: "Atom One Light · crisp and bright for daylight terminals",
        dark: false,
        palette: Palette {
            bg: rgb(250, 250, 250),
            panel: rgb(240, 240, 241),
            panel_alt: rgb(229, 229, 230),
            border: rgb(208, 208, 213),
            border_focus: rgb(64, 120, 242),
            fg: rgb(56, 58, 66),
            muted: rgb(105, 108, 119),
            dim: rgb(160, 161, 167),
            accent: rgb(64, 120, 242),
            accent2: rgb(166, 38, 164),
            user: rgb(1, 132, 188),
            success: rgb(80, 161, 79),
            warn: rgb(193, 132, 1),
            error: rgb(228, 86, 73),
            code_fg: rgb(56, 58, 66),
            code_bg: rgb(234, 234, 235),
            diff_add: rgb(80, 161, 79),
            diff_del: rgb(228, 86, 73),
            selection_bg: rgb(207, 224, 251),
            selection_fg: rgb(31, 35, 40),
            input_bg: rgb(240, 240, 241),
        },
    },
    ThemeSpec {
        id: "github-dark",
        name: "GitHub Dark",
        description: "GitHub's dark canvas · high contrast blue accents",
        dark: true,
        palette: Palette {
            bg: rgb(13, 17, 23),
            panel: rgb(22, 27, 34),
            panel_alt: rgb(33, 38, 45),
            border: rgb(48, 54, 61),
            border_focus: rgb(88, 166, 255),
            fg: rgb(201, 209, 217),
            muted: rgb(139, 148, 158),
            dim: rgb(110, 118, 129),
            accent: rgb(88, 166, 255),
            accent2: rgb(188, 140, 255),
            user: rgb(121, 192, 255),
            success: rgb(63, 185, 80),
            warn: rgb(210, 153, 34),
            error: rgb(248, 81, 73),
            code_fg: rgb(201, 209, 217),
            code_bg: rgb(22, 27, 34),
            diff_add: rgb(63, 185, 80),
            diff_del: rgb(248, 81, 73),
            selection_bg: rgb(38, 79, 120),
            selection_fg: rgb(255, 255, 255),
            input_bg: rgb(22, 27, 34),
        },
    },
    ThemeSpec {
        id: "github-light",
        name: "GitHub Light",
        description: "GitHub's light canvas · clean and readable",
        dark: false,
        palette: Palette {
            bg: rgb(255, 255, 255),
            panel: rgb(246, 248, 250),
            panel_alt: rgb(234, 238, 242),
            border: rgb(208, 215, 222),
            border_focus: rgb(9, 105, 218),
            fg: rgb(31, 35, 40),
            muted: rgb(101, 109, 118),
            dim: rgb(140, 149, 159),
            accent: rgb(9, 105, 218),
            accent2: rgb(130, 80, 223),
            user: rgb(5, 80, 174),
            success: rgb(26, 127, 55),
            warn: rgb(154, 103, 0),
            error: rgb(207, 34, 46),
            code_fg: rgb(31, 35, 40),
            code_bg: rgb(246, 248, 250),
            diff_add: rgb(26, 127, 55),
            diff_del: rgb(207, 34, 46),
            selection_bg: rgb(182, 227, 255),
            selection_fg: rgb(31, 35, 40),
            input_bg: rgb(246, 248, 250),
        },
    },
    ThemeSpec {
        id: "catppuccin-mocha",
        name: "Catppuccin Mocha",
        description: "Pastel soothness · soft mauve and lavender",
        dark: true,
        palette: Palette {
            bg: rgb(30, 30, 46),
            panel: rgb(24, 24, 37),
            panel_alt: rgb(49, 50, 68),
            border: rgb(69, 71, 90),
            border_focus: rgb(137, 180, 250),
            fg: rgb(205, 214, 244),
            muted: rgb(166, 173, 200),
            dim: rgb(108, 112, 134),
            accent: rgb(137, 180, 250),
            accent2: rgb(203, 166, 247),
            user: rgb(137, 220, 235),
            success: rgb(166, 227, 161),
            warn: rgb(249, 226, 175),
            error: rgb(243, 139, 168),
            code_fg: rgb(205, 214, 244),
            code_bg: rgb(24, 24, 37),
            diff_add: rgb(166, 227, 161),
            diff_del: rgb(243, 139, 168),
            selection_bg: rgb(69, 71, 90),
            selection_fg: rgb(255, 255, 255),
            input_bg: rgb(24, 24, 37),
        },
    },
    ThemeSpec {
        id: "tokyo-night",
        name: "Tokyo Night",
        description: "Deep indigo night · electric blue and violet",
        dark: true,
        palette: Palette {
            bg: rgb(26, 27, 38),
            panel: rgb(22, 22, 30),
            panel_alt: rgb(36, 40, 59),
            border: rgb(59, 66, 97),
            border_focus: rgb(122, 162, 247),
            fg: rgb(192, 202, 245),
            muted: rgb(154, 165, 206),
            dim: rgb(86, 95, 137),
            accent: rgb(122, 162, 247),
            accent2: rgb(187, 154, 247),
            user: rgb(125, 207, 255),
            success: rgb(158, 206, 106),
            warn: rgb(224, 175, 104),
            error: rgb(247, 118, 142),
            code_fg: rgb(192, 202, 245),
            code_bg: rgb(22, 22, 30),
            diff_add: rgb(158, 206, 106),
            diff_del: rgb(247, 118, 142),
            selection_bg: rgb(40, 52, 87),
            selection_fg: rgb(255, 255, 255),
            input_bg: rgb(22, 22, 30),
        },
    },
    ThemeSpec {
        id: "dracula",
        name: "Dracula",
        description: "Vivid purple and pink on charcoal",
        dark: true,
        palette: Palette {
            bg: rgb(40, 42, 54),
            panel: rgb(33, 34, 44),
            panel_alt: rgb(52, 55, 70),
            border: rgb(68, 71, 90),
            border_focus: rgb(189, 147, 249),
            fg: rgb(248, 248, 242),
            muted: rgb(184, 185, 196),
            dim: rgb(98, 114, 164),
            accent: rgb(189, 147, 249),
            accent2: rgb(255, 121, 198),
            user: rgb(139, 233, 253),
            success: rgb(80, 250, 123),
            warn: rgb(241, 250, 140),
            error: rgb(255, 85, 85),
            code_fg: rgb(248, 248, 242),
            code_bg: rgb(33, 34, 44),
            diff_add: rgb(80, 250, 123),
            diff_del: rgb(255, 85, 85),
            selection_bg: rgb(68, 71, 90),
            selection_fg: rgb(255, 255, 255),
            input_bg: rgb(33, 34, 44),
        },
    },
    ThemeSpec {
        id: "nord",
        name: "Nord",
        description: "Arctic, north-bluish calm with muted frost accents",
        dark: true,
        palette: Palette {
            bg: rgb(46, 52, 64),
            panel: rgb(39, 44, 54),
            panel_alt: rgb(59, 66, 82),
            border: rgb(76, 86, 106),
            border_focus: rgb(136, 192, 208),
            fg: rgb(216, 222, 233),
            muted: rgb(174, 184, 200),
            dim: rgb(97, 110, 136),
            accent: rgb(136, 192, 208),
            accent2: rgb(180, 142, 173),
            user: rgb(129, 161, 193),
            success: rgb(163, 190, 140),
            warn: rgb(235, 203, 139),
            error: rgb(191, 97, 106),
            code_fg: rgb(229, 233, 240),
            code_bg: rgb(39, 44, 54),
            diff_add: rgb(163, 190, 140),
            diff_del: rgb(191, 97, 106),
            selection_bg: rgb(67, 76, 94),
            selection_fg: rgb(236, 239, 244),
            input_bg: rgb(39, 44, 54),
        },
    },
    ThemeSpec {
        id: "gruvbox-dark",
        name: "Gruvbox Dark",
        description: "Warm retro earth tones · easy on the eyes",
        dark: true,
        palette: Palette {
            bg: rgb(40, 40, 40),
            panel: rgb(29, 32, 33),
            panel_alt: rgb(60, 56, 54),
            border: rgb(80, 73, 69),
            border_focus: rgb(131, 165, 152),
            fg: rgb(235, 219, 178),
            muted: rgb(189, 174, 147),
            dim: rgb(146, 131, 116),
            accent: rgb(131, 165, 152),
            accent2: rgb(211, 134, 155),
            user: rgb(142, 192, 124),
            success: rgb(184, 187, 38),
            warn: rgb(250, 189, 47),
            error: rgb(251, 73, 52),
            code_fg: rgb(235, 219, 178),
            code_bg: rgb(29, 32, 33),
            diff_add: rgb(184, 187, 38),
            diff_del: rgb(251, 73, 52),
            selection_bg: rgb(80, 73, 69),
            selection_fg: rgb(251, 241, 199),
            input_bg: rgb(29, 32, 33),
        },
    },
    ThemeSpec {
        id: "rose-pine",
        name: "Rosé Pine",
        description: "Muted rose, gold, and iris on deep pine",
        dark: true,
        palette: Palette {
            bg: rgb(25, 23, 36),
            panel: rgb(31, 29, 46),
            panel_alt: rgb(38, 35, 58),
            border: rgb(64, 61, 82),
            border_focus: rgb(156, 207, 216),
            fg: rgb(224, 222, 244),
            muted: rgb(166, 162, 192),
            dim: rgb(110, 106, 134),
            accent: rgb(156, 207, 216),
            accent2: rgb(196, 167, 231),
            user: rgb(235, 188, 186),
            success: rgb(149, 177, 172),
            warn: rgb(246, 193, 119),
            error: rgb(235, 111, 146),
            code_fg: rgb(224, 222, 244),
            code_bg: rgb(31, 29, 46),
            diff_add: rgb(149, 177, 172),
            diff_del: rgb(235, 111, 146),
            selection_bg: rgb(64, 61, 82),
            selection_fg: rgb(255, 255, 255),
            input_bg: rgb(31, 29, 46),
        },
    },
    ThemeSpec {
        id: "monokai",
        name: "Monokai",
        description: "High-energy classic · lime, pink, and cyan",
        dark: true,
        palette: Palette {
            bg: rgb(39, 40, 34),
            panel: rgb(30, 31, 28),
            panel_alt: rgb(52, 53, 47),
            border: rgb(73, 72, 62),
            border_focus: rgb(102, 217, 239),
            fg: rgb(248, 248, 242),
            muted: rgb(181, 181, 168),
            dim: rgb(117, 113, 94),
            accent: rgb(102, 217, 239),
            accent2: rgb(174, 129, 255),
            user: rgb(166, 226, 46),
            success: rgb(166, 226, 46),
            warn: rgb(230, 219, 116),
            error: rgb(249, 38, 114),
            code_fg: rgb(248, 248, 242),
            code_bg: rgb(30, 31, 28),
            diff_add: rgb(166, 226, 46),
            diff_del: rgb(249, 38, 114),
            selection_bg: rgb(73, 72, 62),
            selection_fg: rgb(255, 255, 255),
            input_bg: rgb(30, 31, 28),
        },
    },
];

/// Canonical theme id for a user-provided id or display name.
pub fn canonical_theme_id(input: &str) -> Option<&'static str> {
    let trimmed = input.trim();
    if trimmed.is_empty() {
        return None;
    }
    let lower = trimmed.to_ascii_lowercase();
    let compact: String = lower
        .chars()
        .filter(|ch| ch.is_ascii_alphanumeric())
        .collect();
    THEMES.iter().find_map(|spec| {
        let compact_id: String = spec
            .id
            .chars()
            .filter(|ch| ch.is_ascii_alphanumeric())
            .collect();
        let compact_name: String = spec
            .name
            .chars()
            .filter(|ch| ch.is_ascii_alphanumeric())
            .collect::<String>()
            .to_ascii_lowercase();
        (spec.id.eq_ignore_ascii_case(&lower) || compact_id == compact || compact_name == compact)
            .then_some(spec.id)
    })
}

pub fn theme_spec(id: &str) -> &'static ThemeSpec {
    let canonical = canonical_theme_id(id).unwrap_or(DEFAULT_THEME_ID);
    THEMES
        .iter()
        .find(|spec| spec.id == canonical)
        .unwrap_or(&THEMES[0])
}

/// Description for a theme id, used by status output and tests.
pub fn theme_description(id: &str) -> &'static str {
    theme_spec(id).description
}

#[derive(Clone, Debug)]
pub struct Theme {
    pub id: &'static str,
    pub display_name: &'static str,
    pub description: &'static str,
    pub dark: bool,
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

fn convert(rgb: Rgb, truecolor: bool) -> Color {
    if truecolor {
        Color::Rgb(rgb.0, rgb.1, rgb.2)
    } else {
        Color::Indexed(rgb_to_ansi256(rgb.0, rgb.1, rgb.2))
    }
}

impl ThemeSpec {
    /// Build a theme for the requested colour capability.
    pub fn build(&self, truecolor: bool) -> Theme {
        let p = self.palette;
        let c = |rgb: Rgb| convert(rgb, truecolor);
        Theme {
            id: self.id,
            display_name: self.name,
            description: self.description,
            dark: self.dark,
            minimal: false,
            truecolor,
            bg: c(p.bg),
            panel: c(p.panel),
            panel_alt: c(p.panel_alt),
            border: c(p.border),
            border_focus: c(p.border_focus),
            fg: c(p.fg),
            muted: c(p.muted),
            dim: c(p.dim),
            accent: c(p.accent),
            accent2: c(p.accent2),
            user: c(p.user),
            success: c(p.success),
            warn: c(p.warn),
            error: c(p.error),
            code_fg: c(p.code_fg),
            code_bg: c(p.code_bg),
            diff_add: c(p.diff_add),
            diff_del: c(p.diff_del),
            selection_bg: c(p.selection_bg),
            selection_fg: c(p.selection_fg),
            input_bg: c(p.input_bg),
        }
    }

    /// Four representative swatches for pickers: accent, accent2, success, warn.
    pub fn swatches(&self, truecolor: bool) -> [Color; 4] {
        [
            convert(self.palette.accent, truecolor),
            convert(self.palette.accent2, truecolor),
            convert(self.palette.success, truecolor),
            convert(self.palette.warn, truecolor),
        ]
    }
}

impl Theme {
    /// Resolve the configured theme with `NO_COLOR` and colour-mode handling.
    pub fn for_config(mode: ColorMode, theme_id: &str) -> Self {
        let spec = theme_spec(theme_id);
        if std::env::var_os("NO_COLOR").is_some() {
            return Self::minimal_for(spec);
        }
        let truecolor = match mode {
            ColorMode::On => true,
            ColorMode::Off => false,
            ColorMode::Auto => detect_truecolor(),
        };
        spec.build(truecolor)
    }

    /// Backwards-compatible helper using the default theme and auto colour.
    pub fn detect(mode: ColorMode) -> Self {
        Self::for_config(mode, DEFAULT_THEME_ID)
    }

    /// Default theme in monochrome mode.
    pub fn minimal_for(spec: &'static ThemeSpec) -> Self {
        Self {
            id: spec.id,
            display_name: spec.name,
            description: spec.description,
            dark: spec.dark,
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

    pub fn truecolor() -> Self {
        theme_spec(DEFAULT_THEME_ID).build(true)
    }

    pub fn indexed256() -> Self {
        theme_spec(DEFAULT_THEME_ID).build(false)
    }

    pub fn minimal() -> Self {
        Self::minimal_for(theme_spec(DEFAULT_THEME_ID))
    }
}

fn detect_truecolor() -> bool {
    if let Ok(colorterm) = std::env::var("COLORTERM") {
        let lower = colorterm.to_ascii_lowercase();
        if lower.contains("truecolor") || lower.contains("24bit") {
            return true;
        }
    }
    matches!(
        std::env::var("TERM").unwrap_or_default().as_str(),
        "xterm-kitty" | "xterm-ghostty" | "wezterm" | "alacritty"
    )
}

/// Convert an RGB colour to the nearest xterm 256-colour index.
pub fn rgb_to_ansi256(r: u8, g: u8, b: u8) -> u8 {
    const CUBE: [u8; 6] = [0, 95, 135, 175, 215, 255];
    fn nearest_cube(value: u8) -> usize {
        let mut best = 0usize;
        let mut best_dist = u32::MAX;
        for (index, candidate) in CUBE.iter().enumerate() {
            let dist = (i32::from(value) - i32::from(*candidate)).unsigned_abs();
            if dist < best_dist {
                best_dist = dist;
                best = index;
            }
        }
        best
    }
    fn dist(a: (u8, u8, u8), b: (u8, u8, u8)) -> u32 {
        let dr = i32::from(a.0) - i32::from(b.0);
        let dg = i32::from(a.1) - i32::from(b.1);
        let db = i32::from(a.2) - i32::from(b.2);
        (dr * dr + dg * dg + db * db) as u32
    }
    let ri = nearest_cube(r);
    let gi = nearest_cube(g);
    let bi = nearest_cube(b);
    let cube_rgb = (CUBE[ri], CUBE[gi], CUBE[bi]);
    let cube_index = 16 + 36 * ri as u8 + 6 * gi as u8 + bi as u8;
    let target = (r, g, b);
    let cube_dist = dist(target, cube_rgb);

    let mut best_gray = 0u8;
    let mut best_gray_dist = u32::MAX;
    for step in 0..24u8 {
        let value = 8 + step * 10;
        let gray_dist = dist(target, (value, value, value));
        if gray_dist < best_gray_dist {
            best_gray_dist = gray_dist;
            best_gray = step;
        }
    }
    if best_gray_dist < cube_dist {
        232 + best_gray
    } else {
        cube_index
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_theme_is_one_atom_dark_and_catalogue_is_rich() {
        assert!(THEMES.len() >= 8);
        assert_eq!(THEMES[0].id, "one-atom-dark");
        assert_eq!(THEMES[0].name, "One Atom Dark");
        assert_eq!(canonical_theme_id("One Atom Dark"), Some("one-atom-dark"));
        assert_eq!(canonical_theme_id("one_atom_dark"), Some("one-atom-dark"));
        assert_eq!(canonical_theme_id("Dracula"), Some("dracula"));
        assert_eq!(canonical_theme_id("nope"), None);
        let mut ids = std::collections::HashSet::new();
        for spec in THEMES {
            assert!(ids.insert(spec.id), "duplicate id {}", spec.id);
        }
    }

    #[test]
    fn every_theme_builds_in_both_colour_modes_with_distinct_colours() {
        for spec in THEMES {
            let tc = spec.build(true);
            assert_eq!(tc.id, spec.id);
            assert!(matches!(tc.bg, Color::Rgb(..)));
            assert_ne!(tc.bg, tc.fg);
            assert_ne!(tc.accent, tc.error);
            assert_ne!(tc.code_bg, tc.code_fg);
            let idx = spec.build(false);
            assert!(matches!(idx.bg, Color::Indexed(_)));
            assert!(matches!(idx.fg, Color::Indexed(_)));
            assert!(!idx.minimal);
            let swatches = spec.swatches(true);
            assert_eq!(swatches.len(), 4);
        }
    }

    #[test]
    fn default_theme_palette_matches_atom_one_dark() {
        let theme = Theme::truecolor();
        assert_eq!(theme.id, "one-atom-dark");
        assert_eq!(theme.bg, Color::Rgb(40, 44, 52));
        assert_eq!(theme.fg, Color::Rgb(171, 178, 191));
        assert_eq!(theme.accent, Color::Rgb(97, 175, 239));
        assert_eq!(theme.success, Color::Rgb(152, 195, 121));
        assert_eq!(theme.error, Color::Rgb(224, 108, 117));
    }

    #[test]
    fn ansi256_conversion_matches_known_anchors() {
        assert_eq!(rgb_to_ansi256(0, 0, 0), 16);
        assert_eq!(rgb_to_ansi256(255, 255, 255), 231);
        assert_eq!(rgb_to_ansi256(255, 0, 0), 196);
        assert_eq!(rgb_to_ansi256(0, 255, 0), 46);
        assert_eq!(rgb_to_ansi256(0, 0, 255), 21);
        assert_eq!(rgb_to_ansi256(128, 128, 128), 244);
        for value in [10, 40, 100, 180, 230] {
            let index = rgb_to_ansi256(value, value, value);
            assert!((16..=255).contains(&index));
        }
    }

    #[test]
    fn minimal_theme_keeps_metadata_and_resets_colours() {
        let minimal = Theme::minimal();
        assert!(minimal.minimal);
        assert_eq!(minimal.id, "one-atom-dark");
        assert_eq!(minimal.bg, Color::Reset);
        assert_eq!(minimal.error, Color::Reset);
    }
}
