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
        }
    }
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
}
