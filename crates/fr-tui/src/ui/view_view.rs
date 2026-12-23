// Rust guideline compliant 2026-12-23
//! Generic `tui-view` frame rendering into the ratatui buffer.

use super::{display_width, fg, truncate_to_width};
use crate::env::ColorMode;
use crate::model::Model;
use crate::theme::Palette;
use fr_wire::services::tui_view::Tone;
use ratatui::Frame;
use ratatui::layout::Rect;
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::Paragraph;

pub(super) const fn view_tone_color(
    tone: Tone,
    palette: &Palette,
) -> Option<ratatui::style::Color> {
    match tone {
        Tone::Default => None,
        Tone::Accent => Some(palette.accent),
        Tone::Warn => Some(palette.warn),
        Tone::Error => Some(palette.error),
        Tone::Ok => Some(palette.ok),
        Tone::Add => Some(palette.add),
        Tone::Remove => Some(palette.remove),
        Tone::Dim => Some(palette.dim),
        Tone::Footer => Some(palette.footer),
        Tone::UserBg => Some(palette.user_bg),
    }
}

/// Draws the generic `tui-view` cached frame full-screen.
pub(super) fn draw_tui_view(frame: &mut Frame, model: &Model, palette: &Palette, mode: ColorMode) {
    let Some(shared) = &model.tui_view else {
        return;
    };
    let Ok(guard) = shared.lock() else {
        return;
    };
    let Some(reply) = guard.cached_frame() else {
        return;
    };
    let area: Rect = frame.area();
    let width = usize::from(area.width);
    let mut lines = Vec::with_capacity(usize::from(area.height));
    for row in reply.lines.iter().take(usize::from(area.height)) {
        let mut spans = Vec::new();
        let mut used = 0_usize;
        for span in &row.spans {
            if used >= width {
                break;
            }
            let text = truncate_to_width(&span.text, width - used);
            if text.is_empty() {
                continue;
            }
            used += display_width(&text);
            let style = if let Some(tone) = span.fg
                && let Some(color) = view_tone_color(tone, palette)
            {
                fg(color, mode)
            } else {
                Style::new()
            };
            let mut style = if let Some(tone) = span.bg
                && let Some(color) = view_tone_color(tone, palette)
                && mode != ColorMode::None
            {
                style.bg(color)
            } else {
                style
            };
            let mut modifiers = Modifier::empty();
            if span.bold {
                modifiers |= Modifier::BOLD;
            }
            if span.underline {
                modifiers |= Modifier::UNDERLINED;
            }
            if span.dim {
                modifiers |= Modifier::DIM;
            }
            if !modifiers.is_empty() {
                style = style.add_modifier(modifiers);
            }
            spans.push(Span::styled(text, style));
        }
        lines.push(Line::from(spans));
    }
    crate::render::sanitize_styled_lines(&mut lines);
    frame.render_widget(Paragraph::new(lines), area);
}
