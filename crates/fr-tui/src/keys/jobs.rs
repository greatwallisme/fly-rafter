use super::{KeyAction, handle_preview_chrome_key};
use crate::model::Model;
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
        _ => KeyAction::None,
    }
}

/// Routes one key inside the modal `/workflows` overlay.
pub(super) fn handle_workflow_overlay_key(model: &mut Model, key: KeyEvent) -> KeyAction {
    if model
        .workflow_overlay
        .as_ref()
        .is_some_and(|overlay| overlay.detail.is_some())
    {
        let Some(overlay) = model.workflow_overlay.as_mut() else {
            return KeyAction::None;
        };
        let Some(detail) = overlay.detail.as_mut() else {
            return KeyAction::None;
        };
        let delta: i32 = match key.code {
            KeyCode::Esc | KeyCode::Char('q') => {
                overlay.detail = None;
                return KeyAction::None;
            }
            KeyCode::Up => -1,
            KeyCode::Down => 1,
            KeyCode::PageUp => -10,
            KeyCode::PageDown => 10,
            KeyCode::Home => -i32::from(u16::MAX),
            KeyCode::End => i32::from(u16::MAX),
            _ => return KeyAction::None,
        };
        let next = i32::from(detail.scroll).saturating_add(delta).max(0);
        detail.scroll = u16::try_from(next).unwrap_or(u16::MAX);
        return KeyAction::None;
    }
    let sorted = model.workflow_sorted_indices();
    let selected = model
        .workflow_overlay
        .as_ref()
        .map_or(0, |overlay| overlay.selected);
    match key.code {
        KeyCode::Esc | KeyCode::Char('q') => {
            model.workflow_overlay = None;
        }
        KeyCode::Up => {
            if let Some(overlay) = model.workflow_overlay.as_mut() {
                overlay.selected = overlay.selected.saturating_sub(1);
            }
        }
        KeyCode::Down => {
            if let Some(overlay) = model.workflow_overlay.as_mut()
                && !sorted.is_empty()
            {
                overlay.selected = (overlay.selected + 1).min(sorted.len() - 1);
            }
        }
        KeyCode::Enter => {
            let run_id = sorted
                .get(selected)
                .and_then(|index| model.workflows.get(*index))
                .map(|run| run.id.clone());
            if let Some(run_id) = run_id
                && let Some(overlay) = model.workflow_overlay.as_mut()
            {
                overlay.detail = Some(crate::model::WorkflowDetailView { run_id, scroll: 0 });
            }
        }
        _ => {}
    }
    KeyAction::None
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
            preview.scroll = preview.scroll.saturating_sub(1);
        }
        KeyCode::Down => {
            if !preview.follow_live {
                let max_scroll = if preview.max_scroll > 0 {
                    preview.max_scroll
                } else {
                    u16::try_from(preview.lines.len().saturating_sub(1)).unwrap_or(u16::MAX)
                };
                preview.scroll = preview.scroll.saturating_add(1).min(max_scroll);
            }
        }
        KeyCode::PageUp => {
            preview.follow_live = false;
            preview.scroll = preview.scroll.saturating_sub(10);
        }
        KeyCode::PageDown => {
            if !preview.follow_live {
                let max_scroll = if preview.max_scroll > 0 {
                    preview.max_scroll
                } else {
                    u16::try_from(preview.lines.len().saturating_sub(1)).unwrap_or(u16::MAX)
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
