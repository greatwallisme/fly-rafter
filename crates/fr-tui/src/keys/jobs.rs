use super::{KeyAction, handle_preview_chrome_key};
use crate::model::Model;
use crate::model::scroll_delta;
use crossterm::event::KeyCode;
use crossterm::event::KeyEvent;
use crossterm::event::KeyModifiers;

/// Routes one key inside the `/jobs` panel.
pub(super) fn handle_job_panel_key(model: &mut Model, key: KeyEvent) -> KeyAction {
    match key.code {
        KeyCode::Esc => {
            model.job_panel = false;
            KeyAction::None
        }
        KeyCode::Up => {
            model.job_selected = model.job_selected.saturating_sub(1);
            KeyAction::None
        }
        KeyCode::Down => {
            if !model.jobs.is_empty() {
                model.job_selected = (model.job_selected + 1).min(model.jobs.len() - 1);
            }
            KeyAction::None
        }
        KeyCode::Enter => model
            .jobs
            .get(model.job_selected)
            .map_or_else(|| KeyAction::None, |row| KeyAction::JobShow(row.id.clone())),
        KeyCode::Char('k' | 'x') => match model.jobs.get(model.job_selected) {
            Some(row) if row.is_live() => KeyAction::JobKill(row.id.clone()),
            Some(row) => {
                model.notice(
                    format!("Job {} already finished ({}).", row.id, row.status),
                    crate::model::Level::Info,
                );
                KeyAction::None
            }
            None => KeyAction::None,
        },
        KeyCode::Char('d') => match model.jobs.get(model.job_selected) {
            Some(row) if !row.is_live() => KeyAction::JobRemove(row.id.clone()),
            Some(row) => {
                model.notice(
                    format!(
                        "Job {} is still {}; kill it before removing.",
                        row.id, row.status
                    ),
                    crate::model::Level::Info,
                );
                KeyAction::None
            }
            None => KeyAction::None,
        },
        _ => KeyAction::None,
    }
}

/// Routes one key inside the read-only job-output preview.
pub(super) fn handle_job_output_key(model: &mut Model, key: KeyEvent) -> KeyAction {
    if let Some(action) = handle_preview_chrome_key(model, key) {
        return action;
    }
    let Some(preview) = model.job_output.as_mut() else {
        return KeyAction::None;
    };
    if key.code == KeyCode::End && key.modifiers.contains(KeyModifiers::CONTROL) {
        preview.follow_live = true;
        return KeyAction::None;
    }
    match key.code {
        KeyCode::Esc | KeyCode::Char('q') => {
            model.job_output = None;
            model.preview_search = None;
            return KeyAction::None;
        }
        KeyCode::Up => {
            preview.follow_live = false;
            preview.scroll = scroll_delta(preview.scroll, -1);
        }
        KeyCode::Down => {
            if !preview.follow_live {
                let max_scroll = if preview.max_scroll > 0 {
                    preview.max_scroll
                } else {
                    preview.lines.len().saturating_sub(1)
                };
                preview.scroll = preview.scroll.saturating_add(1).min(max_scroll);
            }
        }
        KeyCode::PageUp => {
            preview.follow_live = false;
            preview.scroll = scroll_delta(preview.scroll, -10);
        }
        KeyCode::PageDown => {
            if !preview.follow_live {
                let max_scroll = if preview.max_scroll > 0 {
                    preview.max_scroll
                } else {
                    preview.lines.len().saturating_sub(1)
                };
                preview.scroll = preview.scroll.saturating_add(10).min(max_scroll);
            }
        }
        KeyCode::Home => {
            preview.follow_live = false;
            preview.scroll = 0;
        }
        KeyCode::End => {
            preview.follow_live = true;
        }
        _ => return KeyAction::None,
    }
    KeyAction::None
}
