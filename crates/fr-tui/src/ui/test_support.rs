use super::*;
use crate::env::ColorMode;
use crate::model::Model;
use crate::theme::Palette;
use crossterm::event::MouseEventKind;
use ratatui::backend::TestBackend;

pub(super) fn draw_terminal(
    model: &mut Model,
    width: u16,
    height: u16,
) -> ratatui::Terminal<TestBackend> {
    let backend = TestBackend::new(width, height);
    let mut terminal = ratatui::Terminal::new(backend).expect("terminal");
    terminal
        .draw(|frame| draw(frame, model, &Palette::default(), ColorMode::None, 0))
        .expect("draw");
    terminal
}

pub(super) fn frame_text(terminal: &ratatui::Terminal<TestBackend>) -> String {
    let buffer = terminal.backend().buffer();
    let mut text = String::new();
    for y in 0..buffer.area.height {
        for x in 0..buffer.area.width {
            text.push_str(buffer[(x, y)].symbol());
        }
        text.push('\n');
    }
    text
}

pub(super) fn row_text(terminal: &ratatui::Terminal<TestBackend>, y: u16) -> String {
    let buffer = terminal.backend().buffer();
    (0..buffer.area.width)
        .map(|x| buffer[(x, y)].symbol())
        .collect()
}

pub(super) fn mouse(kind: MouseEventKind, column: u16, row: u16) -> crossterm::event::MouseEvent {
    crossterm::event::MouseEvent {
        kind,
        column,
        row,
        modifiers: crossterm::event::KeyModifiers::NONE,
    }
}

pub(super) fn plain_key(code: crossterm::event::KeyCode) -> crossterm::event::KeyEvent {
    crossterm::event::KeyEvent::new(code, crossterm::event::KeyModifiers::NONE)
}

pub(super) fn test_tool_card(
    name: &str,
    arguments: &serde_json::Value,
    result: Option<&str>,
    error: Option<bool>,
) -> crate::model::ToolCard {
    crate::model::ToolCard {
        call_id: "call".to_owned(),
        name: name.to_owned(),
        arguments: arguments.to_string(),
        created_ms: 0,
        started_ms: Some(0),
        finished_ms: Some(5),
        error,
        result: result.map(str::to_owned),
        expanded: false,
    }
}
