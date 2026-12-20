// Rust guideline compliant 2026-11-09
//! The TUI palette and tool-family colors (PRD 18.2: four semantic colors
//! plus bold/italic/underline, the shadow-tui palette names, and the tool
//! family mapping by wire name).

use ratatui::style::Color;

/// The semantic palette.
#[derive(Debug, Clone, Copy)]
pub struct Palette {
    /// Headers, selected rows, informational notices.
    pub accent: Color,
    /// Warnings.
    pub warn: Color,
    /// Errors and removed lines.
    pub error: Color,
    /// Added lines.
    pub add: Color,
    /// Removed lines.
    pub remove: Color,
    /// The user block and selected-row background.
    pub user_bg: Color,
    /// Success marks.
    pub ok: Color,
    /// Secondary metadata. A readable mid gray, not `DarkGray`: the latter
    /// renders as near-black on the common dark terminal profiles, which
    /// made the whole secondary surface (tool cards, context cards, hints)
    /// hard to read.
    pub dim: Color,
    /// The status line under the input box: brighter than `dim` so the
    /// route/mode/counter row reads at a glance.
    pub footer: Color,
    /// The bash tool family.
    pub tool_bash: Color,
    /// The read/grep/glob family.
    pub tool_read: Color,
    /// The edit/write family.
    pub tool_edit: Color,
    /// Tool card background while queued/running.
    pub tool_pending_bg: Color,
    /// Tool card background after success.
    pub tool_success_bg: Color,
    /// Tool card background after failure.
    pub tool_error_bg: Color,
}

impl Default for Palette {
    fn default() -> Self {
        Self {
            accent: Color::Cyan,
            warn: Color::Yellow,
            error: Color::Red,
            add: Color::Green,
            remove: Color::Red,
            user_bg: Color::Rgb(0x2b, 0x2f, 0x38),
            ok: Color::Green,
            // A mid gray with clear contrast on both dark and light
            // backgrounds; `DarkGray` was nearly invisible on dark themes.
            dim: Color::Rgb(0x9a, 0xa3, 0xb0),
            // The status row sits one step brighter than secondary text.
            footer: Color::Rgb(0xc0, 0xc8, 0xd4),
            tool_bash: Color::Rgb(0xd7, 0x87, 0x00),
            tool_read: Color::Rgb(0x5f, 0x87, 0xd7),
            tool_edit: Color::Rgb(0xd7, 0x5f, 0x87),
            tool_pending_bg: Color::Rgb(0x25, 0x2b, 0x36),
            tool_success_bg: Color::Rgb(0x1c, 0x2e, 0x22),
            tool_error_bg: Color::Rgb(0x35, 0x1f, 0x24),
        }
    }
}

impl Palette {
    /// A light-terminal palette with dark semantic colors and a pale user
    /// block background.
    #[must_use]
    pub const fn light() -> Self {
        Self {
            accent: Color::Rgb(0x1d, 0x4e, 0xd8),
            warn: Color::Rgb(0x9a, 0x5b, 0x00),
            error: Color::Rgb(0xb0, 0x00, 0x20),
            add: Color::Rgb(0x0a, 0x6b, 0x2e),
            remove: Color::Rgb(0xb0, 0x00, 0x20),
            user_bg: Color::Rgb(0xe8, 0xec, 0xf2),
            ok: Color::Rgb(0x0a, 0x6b, 0x2e),
            dim: Color::Rgb(0x5a, 0x62, 0x70),
            footer: Color::Rgb(0x30, 0x38, 0x44),
            tool_bash: Color::Rgb(0x9a, 0x5b, 0x00),
            tool_read: Color::Rgb(0x1d, 0x4e, 0xd8),
            tool_edit: Color::Rgb(0xa0, 0x2a, 0x6a),
            tool_pending_bg: Color::Rgb(0xee, 0xf1, 0xf6),
            tool_success_bg: Color::Rgb(0xe6, 0xf4, 0xea),
            tool_error_bg: Color::Rgb(0xfb, 0xe9, 0xeb),
        }
    }
}

/// The terminal theme selection.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Theme {
    /// Dark terminal background (the original palette).
    Dark,
    /// Light terminal background.
    Light,
    /// Pick from the terminal's reported background (`COLORFGBG`), falling
    /// back to dark when the terminal reports nothing.
    #[default]
    Auto,
}

impl Theme {
    /// Parses the config spelling; unknown values keep the default.
    #[must_use]
    pub fn parse(value: Option<&str>) -> Self {
        match value {
            Some("light") => Self::Light,
            Some("dark") => Self::Dark,
            Some("auto") | None => Self::Auto,
            Some(_) => Self::default(),
        }
    }

    /// The canonical config spelling of this theme.
    #[must_use]
    pub const fn spelling(self) -> &'static str {
        match self {
            Self::Dark => "dark",
            Self::Light => "light",
            Self::Auto => "auto",
        }
    }

    /// Resolves the palette for this theme at startup.
    #[must_use]
    pub fn palette(self) -> Palette {
        match self {
            Self::Dark => Palette::default(),
            Self::Light => Palette::light(),
            Self::Auto => {
                if terminal_reports_light_background() {
                    Palette::light()
                } else {
                    Palette::default()
                }
            }
        }
    }
}

/// The composer border colour for a reasoning-effort level (the pi
/// `getThinkingBorderColor` mapping realized with the fr palette).
#[must_use]
pub fn thinking_border_color(level: Option<&str>, palette: &Palette) -> Color {
    match level.map(str::to_ascii_lowercase).as_deref() {
        Some("low") => palette.tool_read,
        Some("medium") => palette.accent,
        Some("high") => palette.tool_edit,
        Some("xhigh" | "max") => palette.warn,
        _ => palette.dim,
    }
}

/// Whether the terminal's `COLORFGBG` advertises a light background
/// (standard white index 7 or bright white 15).
fn terminal_reports_light_background() -> bool {
    fr_config::process::var("COLORFGBG")
        .ok()
        .and_then(|value| {
            value
                .rsplit(';')
                .next()
                .and_then(|background| background.trim().parse::<u16>().ok())
        })
        .is_some_and(|background| matches!(background, 7 | 15))
}

/// The color for one tool name (the shadow family mapping).
#[must_use]
pub fn tool_color(palette: &Palette, name: &str) -> Color {
    match name {
        "bash" | "pwsh" => palette.tool_bash,
        "read" | "grep" | "glob" | "read_image" => palette.tool_read,
        "edit" | "write" | "str_replace_editor" => palette.tool_edit,
        _ => palette.accent,
    }
}

#[cfg(test)]
mod tests {
    use super::Palette;
    use ratatui::style::Color;

    /// The secondary and status colors must stay readable.
    ///
    /// `Color::DarkGray` renders as near-black on the common dark terminal
    /// profiles, which made every secondary surface (tool cards, context
    /// cards, the status row) hard to read. The palette now carries explicit
    /// RGB grays; this pins them above the ANSI black/gray floor.
    #[test]
    fn secondary_and_status_colors_stay_readable() {
        let palette = Palette::default();
        for (name, color) in [("dim", palette.dim), ("footer", palette.footer)] {
            let Color::Rgb(r, g, b) = color else {
                panic!("{name} must be an explicit RGB gray, got {color:?}");
            };
            let luma = (u32::from(r) * 299 + u32::from(g) * 587 + u32::from(b) * 114) / 1000;
            assert!(
                luma >= 120,
                "{name} ({r},{g},{b}) is too dark to read (luma {luma})"
            );
        }
    }

    /// The status row must out-read the secondary text.
    #[test]
    fn the_status_row_is_brighter_than_secondary_text() {
        let palette = Palette::default();
        let luma = |color: Color| {
            let Color::Rgb(r, g, b) = color else {
                return 0;
            };
            (u32::from(r) * 299 + u32::from(g) * 587 + u32::from(b) * 114) / 1000
        };
        assert!(
            luma(palette.footer) > luma(palette.dim),
            "the status row must stand out from secondary text"
        );
    }
    #[test]
    fn themes_parse_and_light_palette_is_readable() {
        use super::Theme;
        assert_eq!(Theme::parse(Some("light")), Theme::Light);
        assert_eq!(Theme::parse(Some("dark")), Theme::Dark);
        assert_eq!(Theme::parse(Some("auto")), Theme::Auto);
        assert_eq!(Theme::parse(Some("bogus")), Theme::Auto);
        assert_eq!(Theme::Light.palette().user_bg, Palette::light().user_bg);
        let light = Palette::light();
        let Color::Rgb(r, g, b) = light.dim else {
            panic!("light dim must be RGB");
        };
        let luma = (u32::from(r) * 299 + u32::from(g) * 587 + u32::from(b) * 114) / 1000;
        assert!(
            luma < 140,
            "light theme secondary text stays dark enough: {luma}"
        );
    }
}
