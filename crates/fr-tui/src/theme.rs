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
    /// Dimmed metadata.
    pub dim: Color,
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
            dim: Color::DarkGray,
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
