use super::ui_loop::refresh_after_mode_switch;
use super::ui_loop_context::LocalEffectContext;
use super::{
    WorkerRequest, apply_tui_mode, attach_path, begin_job_follow, clear_session, export_session,
    fork_picker, fork_session, model_picker, open_files_picker, persist_tui_setting, queue_notice,
    queue_picker, rename_session, request_kill_job, request_remove_jobs, resume_picker,
    resumed_notice, run_changes, run_config, run_files_command, run_key, run_terminal,
    schedule_notice, schedule_picker, select_agent_preset, select_model, set_session_archive,
    set_session_pin, show_mcp, show_plugins, status_notice, switch_session, tree_picker,
};
use crate::details::LocalEffect;
use crate::model::InfoPanel;
use crate::model::Level;
use crate::picker::PickerKind;
use serde_json::json;

/// Applies one loop-owned local command effect (the `/clear`, `/model`,
/// `/resume`, `/preset`, picker, and panel actions).
#[expect(
    clippy::too_many_lines,
    reason = "the local-effect table is the loop-owned command settlement surface"
)]
pub(super) fn handle_local_effect(
    ctx: LocalEffectContext<'_>,
    effect: Option<LocalEffect>,
) -> Option<u32> {
    let LocalEffectContext {
        link,
        core,
        terminal,
        guard,
        alternate_screen,
        palette,
        provider,
        model_name,
        effort,
        session_id,
        worker_tx,
        deferred,
        dirty,
    } = ctx;
    match effect {
        Some(LocalEffect::Exit(code)) => {
            return Some(code);
        }
        Some(LocalEffect::Export) => {
            let notice = export_session(&link, &core.model);
            core.model
                .notice(notice.0, if notice.1 { Level::Info } else { Level::Error });
            *dirty = true;
        }
        Some(LocalEffect::Clear) => {
            let current_cwd = core.model.cwd.clone();
            match clear_session(
                &link,
                &mut core.model,
                &current_cwd,
                provider.as_deref(),
                model_name.as_deref(),
                effort.as_deref(),
                session_id,
            ) {
                Ok(()) => {
                    core.abandon_session_interactions(deferred);
                    core.ide_refresh_pending = true;
                    *dirty = true;
                }
                Err(message) => {
                    core.model.notice(message, Level::Error);
                    *dirty = true;
                }
            }
        }
        Some(LocalEffect::Preset(preset)) if !preset.is_empty() => {
            // A bare `/preset` (empty id) is
            // answered by the local pass with its
            // roster notice, so it never reaches
            // this guard; only a named id selects.
            match select_agent_preset(&link, session_id.as_str(), &preset) {
                Ok(committed) => {
                    core.model.agent_preset = Some(committed.clone());
                    core.model
                        .notice(format!("Agent preset: {committed}"), Level::Info);
                }
                Err(message) => {
                    core.model.notice(message, Level::Error);
                }
            }
            *dirty = true;
        }
        Some(LocalEffect::Model(None)) => {
            match model_picker(&link, &core.model) {
                Ok(picker) => core.model.open_picker(picker),
                Err(message) => {
                    core.model.notice(message, Level::Error);
                }
            }
            *dirty = true;
        }
        Some(LocalEffect::Model(Some(choice))) => {
            let running = core.model.running;
            match select_model(&link, &mut core.model, &choice, running) {
                Ok(notice) => {
                    provider.clone_from(&core.model.provider);
                    model_name.clone_from(&core.model.model);
                    effort.clone_from(&core.model.reasoning_effort);
                    core.model.notice(notice, Level::Info);
                }
                Err(message) => {
                    core.model.notice(message, Level::Error);
                }
            }
            *dirty = true;
        }
        Some(LocalEffect::Status) => {
            let text = status_notice(&link, &core.model);
            core.model.notice(text, Level::Info);
            *dirty = true;
        }
        Some(LocalEffect::Resume(None)) => {
            if core.model.running {
                core.model.notice(
                    "Cannot switch sessions while a turn is running; cancel it first.",
                    Level::Warn,
                );
            } else {
                match resume_picker(&link, &core.model) {
                    Ok(picker) if picker.rows.is_empty() => {
                        core.model.notice(
                            format!("No stored sessions in {} are resumable.", core.model.cwd),
                            Level::Info,
                        );
                    }
                    Ok(picker) => core.model.open_picker(picker),
                    Err(message) => {
                        core.model.notice(message, Level::Error);
                    }
                }
            }
            *dirty = true;
        }
        Some(LocalEffect::Resume(Some(target))) => {
            let current_cwd = core.model.cwd.clone();
            match switch_session(
                &link,
                &mut core.model,
                &target,
                &current_cwd,
                provider.as_deref(),
                model_name.as_deref(),
                effort.as_deref(),
            ) {
                Ok(()) => {
                    *session_id = target;
                    core.abandon_session_interactions(deferred);
                    core.ide_refresh_pending = true;
                    core.model.notice(resumed_notice(&core.model), Level::Info);
                }
                Err(message) => {
                    core.model.notice(message, Level::Error);
                }
            }
            *dirty = true;
        }
        Some(LocalEffect::Rename(None)) => {
            let text = core.model.title.as_ref().map_or_else(
                || "This session has no title yet. Use /rename <title>.".to_owned(),
                |title| format!("Session title: {title}\nUse /rename <title> to change it."),
            );
            core.model.notice(text, Level::Info);
            *dirty = true;
        }
        Some(LocalEffect::Rename(Some(title))) => {
            match rename_session(&link, &mut core.model, &title) {
                Ok(title) => core
                    .model
                    .notice(format!("Session title: {title}"), Level::Info),
                Err(message) => {
                    core.model.notice(message, Level::Error);
                }
            }
            *dirty = true;
        }
        Some(LocalEffect::Fork(None)) => {
            match fork_picker(&link, &core.model) {
                Ok(picker) => core.model.open_picker(picker),
                Err(message) => {
                    core.model.notice(message, Level::Error);
                }
            }
            *dirty = true;
        }
        Some(LocalEffect::Fork(Some(boundary))) => {
            let current_cwd = core.model.cwd.clone();
            match fork_session(
                &link,
                &mut core.model,
                Some(boundary),
                &current_cwd,
                provider.as_deref(),
                model_name.as_deref(),
                effort.as_deref(),
            ) {
                Ok(child) => {
                    session_id.clone_from(&child);
                    core.abandon_session_interactions(deferred);
                    core.ide_refresh_pending = true;
                    core.model
                        .notice(format!("Forked to session {child}."), Level::Info);
                }
                Err(message) => {
                    core.model.notice(message, Level::Error);
                }
            }
            *dirty = true;
        }
        Some(LocalEffect::Schedule(args)) => {
            let picker_kind = match args.as_slice() {
                [verb] if verb == "delete" => Some(PickerKind::ScheduleDelete),
                [verb] if verb == "history" => Some(PickerKind::ScheduleHistory),
                _ => None,
            };
            if let Some(kind) = picker_kind {
                match schedule_picker(&link, &core.model, kind) {
                    Ok(picker) if picker.rows.is_empty() => {
                        core.model
                            .notice("No active reminders for this session.", Level::Info);
                    }
                    Ok(picker) => core.model.open_picker(picker),
                    Err(message) => {
                        core.model.notice(message, Level::Error);
                    }
                }
            } else {
                let (text, ok) = schedule_notice(&link, &core.model, &args);
                core.model
                    .notice(text, if ok { Level::Info } else { Level::Error });
            }
            let _ = worker_tx.try_send(WorkerRequest::RefreshSchedule);
            *dirty = true;
        }
        Some(LocalEffect::Queue(args)) => {
            let picker_kind = match args.as_slice() {
                [verb] if verb == "drop" => Some(PickerKind::QueueDrop),
                [verb] if verb == "steer" => Some(PickerKind::QueueSteer),
                [verb] if verb == "edit" => Some(PickerKind::QueueEdit),
                _ => None,
            };
            if let Some(kind) = picker_kind {
                let pending = core.model.queue.iter().any(|queued| !queued.claimed);
                if pending {
                    core.model.open_picker(queue_picker(&core.model, kind));
                } else {
                    core.model.notice("No pending queue items.", Level::Info);
                }
            } else {
                let (text, ok) = queue_notice(&link, &mut core.model, &args);
                core.model
                    .notice(text, if ok { Level::Info } else { Level::Error });
            }
            *dirty = true;
        }
        Some(LocalEffect::Attach(path)) => {
            if path.is_empty() {
                if let Err(message) =
                    open_files_picker(&link, &mut core.model, ".", PickerKind::Attach)
                {
                    core.model.notice(message, Level::Error);
                }
            } else {
                let text = attach_path(&mut core.model, &path);
                core.model
                    .notice(text.0, if text.1 { Level::Info } else { Level::Error });
            }
            *dirty = true;
        }
        Some(LocalEffect::Pin(pinned)) => {
            match set_session_pin(&link, &core.model.session_id, pinned) {
                Ok(()) => core.model.notice(
                    if pinned {
                        "Session pinned."
                    } else {
                        "Session unpinned."
                    },
                    Level::Info,
                ),
                Err(message) => {
                    core.model.notice(message, Level::Error);
                }
            }
            *dirty = true;
        }
        Some(LocalEffect::Archive(archived)) => {
            match set_session_archive(&link, &core.model.session_id, archived) {
                Ok(()) => core.model.notice(
                    if archived {
                        "Session archived."
                    } else {
                        "Session restored from the archive."
                    },
                    Level::Info,
                ),
                Err(message) => {
                    core.model.notice(message, Level::Error);
                }
            }
            *dirty = true;
        }
        Some(LocalEffect::Files(args)) => {
            if args.is_empty() {
                if let Err(message) =
                    open_files_picker(&link, &mut core.model, ".", PickerKind::Files)
                {
                    core.model.notice(message, Level::Error);
                }
            } else {
                match run_files_command(&link, &mut core.model, &args) {
                    Ok(Some(notice)) => core.model.notice(notice, Level::Info),
                    Ok(None) => {}
                    Err(message) => core.model.notice(message, Level::Error),
                }
            }
            *dirty = true;
        }
        Some(LocalEffect::Jobs(args)) => match args.as_slice() {
            [] => {
                if !core.model.job_panel {
                    core.model.job_panel_pending_open = true;
                }
                if worker_tx.try_send(WorkerRequest::RefreshJobs).is_err() {
                    core.model.job_panel_pending_open = false;
                    core.model.notice(
                        "Jobs refresh failed: the background worker queue is full.".to_owned(),
                        Level::Error,
                    );
                }
            }
            [verb, id] if verb == "show" => {
                begin_job_follow(&mut core.model, worker_tx, id);
            }
            [verb, id] if verb == "kill" => {
                request_kill_job(&mut core.model, worker_tx, id);
            }
            [verb, id] if verb == "remove" => {
                request_remove_jobs(&mut core.model, worker_tx, vec![id.clone()]);
            }
            [verb] if verb == "clear" => {
                let ids: Vec<String> = core
                    .model
                    .jobs
                    .iter()
                    .filter(|row| !row.is_live())
                    .map(|row| row.id.clone())
                    .collect();
                request_remove_jobs(&mut core.model, worker_tx, ids);
            }
            [verb] if verb == "kill" || verb == "show" || verb == "remove" => {
                core.model
                    .notice(format!("/jobs {verb} needs a job id."), Level::Error);
            }
            _ => core.model.notice(
                "/jobs takes [kill|show|remove] <id> or clear only.",
                Level::Error,
            ),
        },
        Some(LocalEffect::Terminal(args)) => {
            match run_terminal(&link, &mut core.model, &args) {
                Ok(()) => {}
                Err(message) => core.model.notice(message, Level::Error),
            }
            let _ = worker_tx.try_send(WorkerRequest::RefreshTerminals);
            *dirty = true;
        }
        Some(LocalEffect::Plugins) => {
            match show_plugins(&link, &mut core.model) {
                Ok(()) => {}
                Err(message) => core.model.notice(message, Level::Error),
            }
            *dirty = true;
        }
        Some(LocalEffect::Mcp) => {
            match show_mcp(&link, &mut core.model) {
                Ok(()) => {}
                Err(message) => core.model.notice(message, Level::Error),
            }
            *dirty = true;
        }
        Some(LocalEffect::Config(args)) => {
            match run_config(&link, &mut core.model, &args) {
                Ok(()) => {}
                Err(message) => core.model.notice(message, Level::Error),
            }
            *dirty = true;
        }
        Some(LocalEffect::Key(args)) => {
            match run_key(&link, &mut core.model, &args) {
                Ok(()) => {}
                Err(message) => core.model.notice(message, Level::Error),
            }
            *dirty = true;
        }
        Some(LocalEffect::Changes(args)) => {
            match run_changes(&link, &mut core.model, &args) {
                Ok(()) => {}
                Err(message) => core.model.notice(message, Level::Error),
            }
            *dirty = true;
        }
        Some(LocalEffect::PlanShow) => {
            match core.model.latest_plan() {
                Some(preview) => {
                    core.model.preview_search = None;
                    core.model.plan_preview = Some(preview);
                }
                None => core
                    .model
                    .notice("No submitted plan is in this session.", Level::Info),
            }
            *dirty = true;
        }
        Some(LocalEffect::Hotkeys) => {
            core.model.preview_search = None;
            core.model.info_panel = Some(InfoPanel {
                title: "Hotkeys".to_owned(),
                lines: crate::keymap::hotkey_lines(&core.model.keybindings),
                scroll: 0,
            });
            *dirty = true;
        }
        Some(LocalEffect::Settings) => {
            core.model.settings = Some(crate::model::SettingsOverlay::default());
            core.model.invalidate_completion();
            *dirty = true;
        }
        Some(LocalEffect::Theme(choice)) => {
            let choice = choice.unwrap_or_else(|| "menu".to_owned());
            if choice == "menu" {
                let index = crate::model::THEME_CHOICES
                    .iter()
                    .position(|name| *name == core.model.theme.spelling())
                    .unwrap_or(0);
                core.model.settings = Some(crate::model::SettingsOverlay {
                    theme_menu: Some(index),
                    ..crate::model::SettingsOverlay::default()
                });
                core.model.invalidate_completion();
            } else {
                let normalized = if choice == "system" {
                    "auto"
                } else {
                    choice.as_str()
                };
                let value = json!(normalized);
                if let Some(applied) = core.model.apply_setting("theme", &value) {
                    *palette = core.model.theme.palette();
                    if let Err(message) = persist_tui_setting(&link, "theme", &applied) {
                        core.model.notice(
                            format!("Theme applied for this session, but saving failed: {message}"),
                            Level::Warn,
                        );
                    } else {
                        core.model.notice(
                            format!("Theme: {}", core.model.theme.spelling()),
                            Level::Info,
                        );
                    }
                }
            }
            *dirty = true;
        }
        Some(LocalEffect::Tree) => {
            match tree_picker(&link, &core.model) {
                Ok(picker) => {
                    if picker.rows.is_empty() {
                        core.model
                            .notice("No stored sessions in this folder.", Level::Info);
                    } else {
                        core.model.open_picker(picker);
                    }
                }
                Err(message) => {
                    core.model.notice(message, Level::Error);
                }
            }
            *dirty = true;
        }
        Some(LocalEffect::TuiMode(choice)) => {
            match choice {
                None => core
                    .model
                    .notice(format!("TUI mode: {}", core.model.tui_mode), Level::Info),
                Some(mode) => {
                    let alternate = &mut *alternate_screen;
                    if let Err(message) = apply_tui_mode(
                        &link,
                        &mut core.model,
                        &mode,
                        alternate,
                        terminal.backend_mut().writer_mut(),
                        Some(guard),
                    ) {
                        core.model.notice(message, Level::Error);
                    } else if let Err(message) = refresh_after_mode_switch(terminal) {
                        core.model.notice(message, Level::Error);
                    }
                }
            }
            *dirty = true;
        }
        Some(LocalEffect::Preset(_)) | None => {}
    }
    None
}
