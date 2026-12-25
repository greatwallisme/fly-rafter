use super::ui_loop::refresh_after_mode_switch;
use super::ui_loop_context::{KeyHandlerContext, LocalEffectContext};
use super::{
    CommandReply, UiEvent, WorkerRequest, apply_tui_mode, attach_path, attach_terminal,
    begin_job_follow, copy_text, create_terminal, cycle_preset, delete_session, dismiss_ide_pill,
    dispatch_terminal_send, effort_picker, execute_command, fork_session, interrupt_subagent,
    interrupt_turn, open_files_picker, open_session_preview, open_subagent_preview, open_url,
    paste_clipboard_image, persist_tui_setting, queue_notice, read_file_preview,
    rename_session_for, request_kill_job, request_remove_jobs, restore_queue, restore_queue_item,
    resumed_notice, run_external_editor, schedule_notice, select_agent_preset, select_model,
    send_subagent_message, show_changes_diff, show_config_namespace, store_credential,
    submit_prompt, submit_prompt_mode, suspend_terminal, switch_session, writeln_stderr,
};
use crate::details::ModelChoice;
use crate::details::settle_command_line_with_presets;
use crate::keys::KeyAction;
use crate::keys::handle_paste;
use crate::model::Level;
use crate::model::QueueMode;
use crate::picker::PickerKind;

/// What one key event asks the select loop to do after handling it.
pub(super) enum KeyOutcome {
    /// Keep the loop running.
    Continue,
    /// Exit with the requested status code.
    Exit(u32),
}

fn open_url_notice(model: &mut crate::model::Model, url: &str, now_ms: i64) {
    let (message, level, flash) = match open_url(url) {
        Ok(()) => (
            "Opened link in the system browser.".to_owned(),
            Level::Info,
            "Opened link".to_owned(),
        ),
        Err(message) => (message.clone(), Level::Error, message),
    };
    if let Some(view) = model.terminal.as_mut() {
        view.set_flash(flash, now_ms);
    }
    model.notice(message, level);
}

const fn view_priority_clear(model: &crate::model::Model) -> bool {
    model.plan_preview.is_none()
        && model.question.is_none()
        && model.approval.is_none()
        && model.secret_prompt.is_none()
}

fn notice_level(level: Option<&str>) -> Level {
    match level {
        Some("error") => Level::Error,
        Some("warn") => Level::Warn,
        _ => Level::Info,
    }
}

fn apply_view_reply(
    core: &mut super::UiCore,
    reply: &fr_wire::services::tui_view::ViewReply,
    next_frame: &mut tokio::time::Instant,
    dirty: &mut bool,
) {
    if let Some(notice) = &reply.notice {
        core.model
            .notice(notice.text.clone(), notice_level(notice.level.as_deref()));
    }
    if reply.close || reply.redraw {
        core.view_frame_due = true;
        *next_frame = tokio::time::Instant::now();
        *dirty = true;
    }
}

/// Handles one key/paste/mouse/resize event from the key lane.
#[expect(
    clippy::too_many_lines,
    reason = "the key action table is the dsh TUI's single dispatch surface"
)]
pub(super) fn handle_key_event(
    ctx: KeyHandlerContext<'_>,
    event: UiEvent,
) -> Result<KeyOutcome, String> {
    let KeyHandlerContext {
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
        presets,
        cmd_tx,
        worker_tx,
        deferred,
        next_frame,
        dirty,
    } = ctx;
    let now_ms = || {
        i64::try_from(
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map_or(0, |duration| duration.as_millis()),
        )
        .unwrap_or(0)
    };
    *dirty = true;
    let key = match event {
        UiEvent::Paste(text) => {
            if view_priority_clear(&core.model) && crate::tui_view::is_active(&core.model.tui_view)
            {
                *dirty = true;
                return Ok(KeyOutcome::Continue);
            }
            // Input paints immediately (DrawNow); streaming
            // events stay on the 100ms tick cadence.
            *next_frame = tokio::time::Instant::now();
            let now = now_ms();
            if let KeyAction::TerminalSend(data) = handle_paste(&mut core.model, &text, now) {
                dispatch_terminal_send(&link, &mut core.model, &data);
            }
            None
        }
        UiEvent::Mouse(mouse) => {
            if view_priority_clear(&core.model) && crate::tui_view::is_active(&core.model.tui_view)
            {
                let wire = crate::tui_view::wire_mouse(&mouse);
                match crate::tui_view::dispatch_mouse(&core.model.tui_view, &link, &wire) {
                    Ok(Some(reply)) => {
                        apply_view_reply(core, &reply, next_frame, dirty);
                        if reply.consumed {
                            return Ok(KeyOutcome::Continue);
                        }
                    }
                    Ok(None) => {}
                    Err(message) => {
                        crate::tui_view::abort_active(&core.model.tui_view);
                        core.model.notice(
                            format!("View mouse failed: {message}; closed the view."),
                            Level::Error,
                        );
                        *next_frame = tokio::time::Instant::now();
                        *dirty = true;
                        return Ok(KeyOutcome::Continue);
                    }
                }
            }
            *next_frame = tokio::time::Instant::now();
            match crate::mouse::handle_mouse_outcome(&mut core.model, mouse) {
                crate::mouse::MouseOutcome::Key(key) => Some(key),
                crate::mouse::MouseOutcome::Action(KeyAction::TerminalSend(data)) => {
                    dispatch_terminal_send(&link, &mut core.model, &data);
                    None
                }
                crate::mouse::MouseOutcome::Action(KeyAction::OpenUrl(url)) => {
                    open_url_notice(&mut core.model, &url, now_ms());
                    *dirty = true;
                    None
                }
                crate::mouse::MouseOutcome::Action(KeyAction::CopySelection(text)) => {
                    let copied = copy_text(terminal.backend_mut().writer_mut(), &text);
                    let message = match copied {
                        Ok(()) => "Copied selection.".to_owned(),
                        Err(ref message) => message.clone(),
                    };
                    let level = if copied.is_ok() {
                        Level::Info
                    } else {
                        Level::Error
                    };
                    if let Some(view) = core.model.terminal.as_mut() {
                        let flash = if copied.is_ok() {
                            format!("Copied {} chars", text.chars().count())
                        } else {
                            message.clone()
                        };
                        view.set_flash(flash, now_ms());
                    }
                    core.model.notice(message, level);
                    *dirty = true;
                    None
                }
                crate::mouse::MouseOutcome::Action(_) | crate::mouse::MouseOutcome::None => None,
            }
        }
        UiEvent::Resize => {
            *next_frame = tokio::time::Instant::now();
            None
        }
        UiEvent::Key(key) => Some(key),
    };
    if let Some(key) = key {
        if key.kind == crossterm::event::KeyEventKind::Release {
            return Ok(KeyOutcome::Continue);
        }
        if view_priority_clear(&core.model) && crate::tui_view::is_active(&core.model.tui_view) {
            let wire = crate::tui_view::wire_key(&key);
            match crate::tui_view::dispatch_key(&core.model.tui_view, &link, &wire) {
                Ok(Some(reply)) => {
                    apply_view_reply(core, &reply, next_frame, dirty);
                    if reply.consumed {
                        return Ok(KeyOutcome::Continue);
                    }
                }
                Ok(None) => {}
                Err(message) => {
                    crate::tui_view::abort_active(&core.model.tui_view);
                    core.model.notice(
                        format!("View key failed: {message}; closed the view."),
                        Level::Error,
                    );
                    *next_frame = tokio::time::Instant::now();
                    *dirty = true;
                    return Ok(KeyOutcome::Continue);
                }
            }
        }
        *next_frame = tokio::time::Instant::now();
        let action = core.apply_key(key, now_ms());
        match action {
            KeyAction::None
            | KeyAction::ArmExit
            | KeyAction::AnswerApproval(_)
            | KeyAction::AnswerQuestion(_)
            | KeyAction::CancelQuestion => {}
            KeyAction::SecretSubmit { reference, value } => {
                let notice = store_credential(&link, &reference, &value);
                core.model
                    .notice(notice.0, if notice.1 { Level::Info } else { Level::Error });
            }
            KeyAction::TerminalSend(data) => {
                dispatch_terminal_send(&link, &mut core.model, &data);
            }
            KeyAction::EditExternal(text) => {
                match run_external_editor(
                    terminal.backend_mut().writer_mut(),
                    &text,
                    *alternate_screen,
                ) {
                    Ok(edited) => {
                        core.model.input = edited;
                        core.model.caret = core.model.input.len();
                        core.model.pastes.clear();
                        core.model.paste_counter = 0;
                        core.model.preferred_visual_col = None;
                        core.model.invalidate_completion();
                    }
                    Err(message) => {
                        core.model.notice(message, Level::Error);
                    }
                }
                core.model.force_program_status_repaint = true;
                // The editor scribbled over the shared terminal
                // buffer; reset the diff base so the next frame
                // repaints every cell instead of only changed ones.
                if let Err(message) = refresh_after_mode_switch(terminal) {
                    core.model.notice(message, Level::Error);
                }
                *dirty = true;
            }
            KeyAction::PasteClipboardImage => {
                match paste_clipboard_image(&link, &mut core.model) {
                    Ok(path) => core.model.notice(
                        format!("Clipboard image attached as @{}.", path.display()),
                        Level::Info,
                    ),
                    Err(message) => core.model.notice(message, Level::Error),
                }
                *dirty = true;
            }
            KeyAction::CopyText(text) => {
                let notice = match copy_text(terminal.backend_mut().writer_mut(), &text) {
                    Ok(()) => ("Copied the last assistant message.".to_owned(), Level::Info),
                    Err(message) => (message, Level::Error),
                };
                core.model.notice(notice.0, notice.1);
                *dirty = true;
            }
            KeyAction::CopySelection(text) => {
                let copied = copy_text(terminal.backend_mut().writer_mut(), &text);
                let message = match copied {
                    Ok(()) => "Copied selection.".to_owned(),
                    Err(ref message) => message.clone(),
                };
                let level = if copied.is_ok() {
                    Level::Info
                } else {
                    Level::Error
                };
                if let Some(view) = core.model.terminal.as_mut() {
                    let flash = if copied.is_ok() {
                        format!("Copied {} chars", text.chars().count())
                    } else {
                        message.clone()
                    };
                    view.set_flash(flash, now_ms());
                }
                core.model.notice(message, level);
                *dirty = true;
            }
            KeyAction::OpenUrl(url) => {
                open_url_notice(&mut core.model, &url, now_ms());
                *dirty = true;
            }
            KeyAction::CopyPreview(text) => {
                let notice = match copy_text(terminal.backend_mut().writer_mut(), &text) {
                    Ok(()) => ("Copied preview.".to_owned(), Level::Info),
                    Err(message) => (message, Level::Error),
                };
                core.model.notice(notice.0, notice.1);
                *dirty = true;
            }
            KeyAction::CopyPicker(text) => {
                let notice = match copy_text(terminal.backend_mut().writer_mut(), &text) {
                    Ok(()) => ("Copied picker value.".to_owned(), Level::Info),
                    Err(message) => (message, Level::Error),
                };
                core.model.notice(notice.0, notice.1);
                *dirty = true;
            }
            KeyAction::DeleteSession(target) => {
                let label = core
                    .model
                    .picker
                    .as_ref()
                    .and_then(|picker| {
                        picker
                            .rows
                            .iter()
                            .find(|row| row.value == target)
                            .map(|row| row.label.clone())
                    })
                    .unwrap_or_else(|| target.clone());
                match delete_session(&link, &mut core.model, &target) {
                    Ok((title, true)) => core
                        .model
                        .notice(format!("Deleted stored session \"{title}\"."), Level::Info),
                    Ok((title, false)) => core.model.notice(
                        format!(
                            "Stored session \"{title}\" was already gone; removed from the picker."
                        ),
                        Level::Info,
                    ),
                    Err(message) => core.model.notice(
                        format!("Delete session \"{label}\" failed: {message}"),
                        Level::Error,
                    ),
                }
                *dirty = true;
            }
            KeyAction::RenameSession { target, title } => {
                match rename_session_for(&link, &mut core.model, &target, &title) {
                    Ok(accepted) => {
                        if let Some(picker) = core.model.picker.as_mut() {
                            picker.rename_value(&target, &accepted);
                        }
                        core.model
                            .notice(format!("Renamed session to \"{accepted}\"."), Level::Info);
                    }
                    Err(message) => {
                        core.model.notice(message, Level::Error);
                    }
                }
                *dirty = true;
            }
            KeyAction::SettingChanged { key, value } => {
                if key == "theme" {
                    *palette = core.model.theme.palette();
                }
                if key == "tui-mode" {
                    let mode = value.as_str().unwrap_or("fullscreen").to_owned();
                    if let Err(message) = apply_tui_mode(
                        &link,
                        &mut core.model,
                        &mode,
                        alternate_screen,
                        terminal.backend_mut().writer_mut(),
                        Some(guard),
                    ) {
                        core.model.notice(message, Level::Error);
                    } else if let Err(message) = refresh_after_mode_switch(terminal) {
                        core.model.notice(message, Level::Error);
                    }
                } else {
                    if let Err(message) = persist_tui_setting(&link, &key, &value) {
                        core.model.notice(
                            format!(
                                "Setting applied for this session, but saving failed: {message}"
                            ),
                            Level::Warn,
                        );
                    }
                    let shown = value
                        .as_str()
                        .map_or_else(|| value.to_string(), str::to_owned);
                    core.model.set_toast(format!("{key}: {shown}"), now_ms());
                }
                *dirty = true;
            }
            KeyAction::Suspend => {
                suspend_terminal(terminal.backend_mut().writer_mut(), *alternate_screen);
                let _ = terminal.clear();
                core.model.force_program_status_repaint = true;
                *dirty = true;
            }
            KeyAction::Submit(text) => {
                submit_prompt(&link, &mut core.model, &text, true)?;
            }
            KeyAction::FollowUp(text) => {
                submit_prompt_mode(&link, &mut core.model, &text, true, QueueMode::FollowUp)?;
            }
            KeyAction::DismissIdePill => {
                if let Err(message) = dismiss_ide_pill(&link, &mut core.model) {
                    core.model.notice(message, Level::Error);
                }
                *dirty = true;
            }
            KeyAction::RestoreQueue => {
                let (message, level, _keep_inbox) = restore_queue(&link, &mut core.model);
                core.model.notice(message, level);
                *dirty = true;
            }
            KeyAction::Command(line) => {
                // Local commands settle on the UI thread; only
                // a non-local line reaches the commands service
                // (PRD 19.2 item 52). `/clear` and `/exit` ask
                // the loop itself to act, so their effect rides
                // out of the settle call.
                let (_, effect) = settle_command_line_with_presets(
                    &mut core.model,
                    &line,
                    |input| {
                        let tx = cmd_tx.clone();
                        let session = session_id.clone();
                        let input = input.to_owned();
                        tokio::task::spawn_blocking(move || {
                            let reply = execute_command(&link, &session, &input);
                            if tx.try_send(CommandReply { line: input, reply }).is_err() {
                                let _ = writeln_stderr(
                                    "fr: tui: the command reply lane is full; dropping one result",
                                );
                            }
                        });
                    },
                    Some(presets),
                );
                if let Some(code) = super::ui_loop_local_effect_handlers::handle_local_effect(
                    LocalEffectContext {
                        link,
                        core: &mut *core,
                        terminal: &mut *terminal,
                        guard: &mut *guard,
                        alternate_screen: &mut *alternate_screen,
                        palette: &mut *palette,
                        provider: &mut *provider,
                        model_name: &mut *model_name,
                        effort: &mut *effort,
                        session_id: &mut *session_id,
                        worker_tx,
                        deferred: &mut *deferred,
                        dirty: &mut *dirty,
                    },
                    effect,
                ) {
                    return Ok(KeyOutcome::Exit(code));
                }
            }
            KeyAction::Interrupt => {
                if let Some((message, level)) =
                    interrupt_turn(&link, &mut core.model, session_id.as_str())
                {
                    core.model.notice(message, level);
                    *dirty = true;
                }
            }
            KeyAction::Exit(code) => {
                return Ok(KeyOutcome::Exit(code));
            }
            KeyAction::CyclePreset => {
                // The footer's mode segment is the single
                // display face; a transcript notice would
                // fake a conversation event.
                cycle_preset(&link, &mut core.model, session_id.as_str());
                *dirty = true;
            }
            KeyAction::SubagentOpen(target) => {
                match open_subagent_preview(&link, &mut core.model, &target) {
                    Ok(()) => {}
                    Err(message) => {
                        core.model.notice(message, Level::Error);
                    }
                }
                *dirty = true;
            }
            KeyAction::SubagentInterrupt(target) => {
                match interrupt_subagent(&link, &core.model, &target) {
                    Ok(()) => core
                        .model
                        .notice(format!("Subagent {target} interrupted."), Level::Info),
                    Err(message) => {
                        core.model.notice(
                            format!("Subagent interrupt failed: {message}"),
                            Level::Error,
                        );
                    }
                }
                *dirty = true;
            }
            KeyAction::SubagentSend { target, text, mode } => {
                let sent_at = now_ms();
                match send_subagent_message(&link, &core.model, &target, &text, mode) {
                    Ok(message_id) => {
                        core.model.record_subagent_delivery(
                            &target,
                            mode,
                            Some(message_id),
                            None,
                            sent_at,
                        );
                        let verb = match mode {
                            QueueMode::Steer => "Message sent to",
                            QueueMode::FollowUp => "Follow-up queued for",
                        };
                        core.model.notice(format!("{verb} {target}."), Level::Info);
                    }
                    Err(message) => {
                        core.model.record_subagent_delivery(
                            &target,
                            mode,
                            None,
                            Some(message.clone()),
                            sent_at,
                        );
                        // Keep the draft so the operator can retry.
                        core.model.subagent_prompt = Some(crate::model::SubagentPrompt {
                            target: target.clone(),
                            text: text.clone(),
                        });
                        core.model.subagent_prompt_caret = Some(text.len());
                        core.model
                            .notice(format!("Subagent message failed: {message}"), Level::Error);
                    }
                }
                *dirty = true;
            }
            KeyAction::JobShow(id) => {
                begin_job_follow(&mut core.model, worker_tx, &id);
                *dirty = true;
            }
            KeyAction::JobKill(id) => {
                request_kill_job(&mut core.model, worker_tx, &id);
                *dirty = true;
            }
            KeyAction::JobRemove(id) => {
                request_remove_jobs(&mut core.model, worker_tx, vec![id]);
                *dirty = true;
            }
            KeyAction::PickerPreview(choice) => {
                if matches!(choice.kind, PickerKind::Resume | PickerKind::Tree)
                    && let Err(message) =
                        open_session_preview(&link, &mut core.model, &choice.value)
                {
                    let title = choice.value.chars().take(8).collect::<String>();
                    core.model.subagent_preview = Some(crate::model::SubagentPreview {
                        heading: "Session".to_owned(),
                        id: choice.value.clone(),
                        title,
                        lines: vec![format!("preview unavailable: {message}")],
                        scroll: 0,
                        follow_tail: false,
                    });
                }
                *dirty = true;
            }
            KeyAction::PickerConfirm(choice) => {
                match choice.kind {
                    PickerKind::Resume | PickerKind::Tree => {
                        if core.model.running {
                            core.model.notice(
                                "Cannot switch sessions while a turn is running; cancel it first.",
                                Level::Warn,
                            );
                        } else {
                            let current_cwd = core.model.cwd.clone();
                            match switch_session(
                                &link,
                                &mut core.model,
                                &choice.value,
                                &current_cwd,
                                provider.as_deref(),
                                model_name.as_deref(),
                                effort.as_deref(),
                            ) {
                                Ok(()) => {
                                    session_id.clone_from(&choice.value);
                                    core.abandon_session_interactions(deferred);
                                    core.ide_refresh_pending = true;
                                    core.model.notice(resumed_notice(&core.model), Level::Info);
                                }
                                Err(message) => {
                                    core.model.notice(message, Level::Error);
                                }
                            }
                        }
                    }
                    PickerKind::Fork => {
                        let boundary = match choice.value.as_str() {
                            "end" => Some(None),
                            other => other.parse::<u64>().ok().map(Some),
                        };
                        if let Some(boundary) = boundary {
                            let current_cwd = core.model.cwd.clone();
                            match fork_session(
                                &link,
                                &mut core.model,
                                boundary,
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
                        } else {
                            core.model.notice(
                                format!("Invalid fork point \"{}\".", choice.value),
                                Level::Error,
                            );
                        }
                    }
                    PickerKind::Model => {
                        if let Some((route_provider, route_model)) = choice.value.split_once('/') {
                            let route_provider = route_provider.to_owned();
                            let route_model = route_model.to_owned();
                            let running = core.model.running;
                            match effort_picker(&link, &core.model, &route_provider, &route_model) {
                                Ok(Some(picker)) => {
                                    core.model.open_picker(picker);
                                }
                                Ok(None) => {
                                    let selection = ModelChoice {
                                        provider: route_provider,
                                        model: route_model,
                                        reasoning_effort: None,
                                    };
                                    match select_model(&link, &mut core.model, &selection, running)
                                    {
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
                                }
                                Err(message) => {
                                    // The route came from the
                                    // catalog, so it is still
                                    // selectable; only the
                                    // effort metadata is
                                    // unknown.
                                    core.model.notice(
                                        format!("Reasoning metadata unavailable: {message}"),
                                        Level::Warn,
                                    );
                                    let selection = ModelChoice {
                                        provider: route_provider,
                                        model: route_model,
                                        reasoning_effort: None,
                                    };
                                    match select_model(&link, &mut core.model, &selection, running)
                                    {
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
                                }
                            }
                        } else {
                            core.model.notice(
                                format!(
                                    "Model route \"{}\" is not spelled <provider>/<model>.",
                                    choice.value
                                ),
                                Level::Error,
                            );
                        }
                    }
                    PickerKind::Effort => {
                        if let Some((route_provider, route_model)) = choice.target {
                            let running = core.model.running;
                            let selection = ModelChoice {
                                provider: route_provider,
                                model: route_model,
                                reasoning_effort: Some(choice.value),
                            };
                            match select_model(&link, &mut core.model, &selection, running) {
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
                        } else {
                            core.model
                                .notice("The effort picker lost its pending route.", Level::Error);
                        }
                    }
                    PickerKind::Preset => {
                        match select_agent_preset(&link, session_id.as_str(), &choice.value) {
                            Ok(committed) => {
                                core.model.agent_preset = Some(committed.clone());
                                core.model
                                    .notice(format!("Agent preset: {committed}"), Level::Info);
                            }
                            Err(message) => {
                                core.model.notice(message, Level::Error);
                            }
                        }
                    }
                    PickerKind::ScheduleDelete => {
                        let args = vec!["delete".to_owned(), choice.value.clone()];
                        let (text, ok) = schedule_notice(&link, &core.model, &args);
                        core.model
                            .notice(text, if ok { Level::Info } else { Level::Error });
                        if ok {
                            let _ = worker_tx.try_send(WorkerRequest::RefreshSchedule);
                        }
                    }
                    PickerKind::ScheduleHistory => {
                        let args = vec!["history".to_owned(), choice.value.clone()];
                        let (text, ok) = schedule_notice(&link, &core.model, &args);
                        core.model
                            .notice(text, if ok { Level::Info } else { Level::Error });
                    }
                    PickerKind::QueueEdit => {
                        match restore_queue_item(&link, &mut core.model, &choice.value) {
                            Ok(message) => {
                                core.model.notice(message, Level::Info);
                            }
                            Err(message) => {
                                core.model.notice(message, Level::Warn);
                            }
                        }
                    }
                    PickerKind::QueueDrop | PickerKind::QueueSteer => {
                        if let Some(position) = core
                            .model
                            .queue
                            .iter()
                            .position(|queued| queued.id == choice.value)
                        {
                            let verb = if choice.kind == PickerKind::QueueDrop {
                                "drop"
                            } else {
                                "steer"
                            };
                            let args = vec![verb.to_owned(), (position + 1).to_string()];
                            let (text, ok) = queue_notice(&link, &mut core.model, &args);
                            core.model
                                .notice(text, if ok { Level::Info } else { Level::Error });
                        } else {
                            core.model
                                .notice("That queued prompt is no longer pending.", Level::Warn);
                        }
                    }
                    PickerKind::Files => {
                        if let Some(path) = choice.value.strip_prefix("d:") {
                            if let Err(message) =
                                open_files_picker(&link, &mut core.model, path, PickerKind::Files)
                            {
                                core.model.notice(message, Level::Error);
                            }
                        } else if let Some(path) = choice.value.strip_prefix("f:") {
                            if let Err(message) = read_file_preview(&link, &mut core.model, path) {
                                core.model.notice(message, Level::Error);
                            }
                        } else {
                            core.model.notice(
                                format!("Unknown file-picker entry \"{}\".", choice.value),
                                Level::Error,
                            );
                        }
                    }
                    PickerKind::Attach => {
                        if let Some(path) = choice.value.strip_prefix("d:") {
                            if let Err(message) =
                                open_files_picker(&link, &mut core.model, path, PickerKind::Attach)
                            {
                                core.model.notice(message, Level::Error);
                            }
                        } else if let Some(path) = choice.value.strip_prefix("f:") {
                            let text = attach_path(&mut core.model, path);
                            core.model
                                .notice(text.0, if text.1 { Level::Info } else { Level::Error });
                        } else {
                            core.model.notice(
                                format!("Unknown file-picker entry \"{}\".", choice.value),
                                Level::Error,
                            );
                        }
                    }
                    PickerKind::Config => {
                        if let Err(message) =
                            show_config_namespace(&link, &mut core.model, &choice.value)
                        {
                            core.model.notice(message, Level::Error);
                        }
                    }
                    PickerKind::Changes => {
                        if let Err(message) =
                            show_changes_diff(&link, &mut core.model, &choice.value)
                        {
                            core.model.notice(message, Level::Error);
                        }
                    }
                    PickerKind::Terminal => {
                        if let Err(message) = attach_terminal(&link, &mut core.model, &choice.value)
                        {
                            core.model.notice(message, Level::Error);
                        }
                    }
                    PickerKind::Shell => {
                        if let Err(message) =
                            create_terminal(&link, &mut core.model, Some(&choice.value))
                        {
                            core.model.notice(message, Level::Error);
                        }
                    }
                }
                *dirty = true;
            }
        }
    }
    Ok(KeyOutcome::Continue)
}
