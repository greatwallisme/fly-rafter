use super::{
    Ask, AuxWorkerGuard, BusEvent, COMMAND_CAPACITY, COMPLETION_CAPACITY, CommandReply,
    CompletionGuard, CompletionReply, ExitOutput, HistoryImport, HostLink, KEY_CAPACITY, UiCore,
    UiEvent, WorkerReport, WorkerRequest, adopt_session, apply_tui_mode, apply_worker_reply,
    attach_path, attach_terminal, begin_job_follow, clear_session, completion_hints,
    completion_items, copy_text, create_session_with_preset, create_terminal, cycle_preset,
    dispatch_terminal_send, effort_picker, execute_command, export_session, fetch_disabled_modules,
    fold_bus_pop, fork_picker, fork_session, frame_spacing, host_preset_lister, interrupt_subagent,
    interrupt_turn, model_picker, open_files_picker, open_session_preview, open_subagent_preview,
    open_terminal, paste_clipboard_image, persist_tui_setting, poll_terminal, queue_notice,
    queue_picker, read_default_model, read_file_preview, read_git_branch, refresh_subagent_tree,
    rename_session, rename_session_for, request_kill_job, resolve_default_agent_preset,
    restore_queue, restore_queue_item, resume_picker, resumed_notice, run_changes, run_config,
    run_external_editor, run_files_command, run_key, run_terminal, schedule_notice,
    schedule_picker, select_agent_preset, select_model, send_subagent_message, set_session_archive,
    set_session_pin, show_changes_diff, show_config_namespace, show_mcp, show_plugins,
    spawn_aux_worker, spawn_history_import, status_notice, store_credential, submit_prompt,
    submit_prompt_mode, suspend_terminal, switch_session, sync_terminal_resize, tree_picker,
    trim_allocator, writeln_console, writeln_stderr,
};
use crate::bus::BoundedQueue;
use crate::details::LocalEffect;
use crate::details::ModelChoice;
use crate::details::settle_command_line_with_presets;
use crate::env;
use crate::env::ColorMode;
use crate::env::Mode;
use crate::env::TermContext;
use crate::env::TerminalGuard;
use crate::keys::KeyAction;
use crate::keys::handle_paste;
use crate::model::InfoPanel;
use crate::model::Level;
use crate::model::QueueMode;
use crate::model::WorkflowOverlay;
use crate::picker::PickerKind;
use crate::theme::Palette;
use crate::theme::Theme;
use crate::ui;
use serde_json::Value;
use serde_json::json;
use std::io::IsTerminal as _;
use std::io::Write as _;
use std::sync::Arc;
use std::sync::atomic::AtomicBool;
use std::sync::atomic::Ordering;
use std::time::Duration;
use tokio::sync::mpsc::Receiver;
use tokio::sync::mpsc::Sender;
use tokio::sync::mpsc::channel;
use tokio::sync::mpsc::error::TrySendError;

/// The terminal redraw ticker (PRD 18.2: 100ms).
pub(super) const TICK: Duration = Duration::from_millis(100);

/// The idle double-Ctrl+C window (PRD 18.2: three seconds).
pub(super) const EXIT_WINDOW_MS: i64 = 3000;

/// One parsed CLI invocation.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(super) struct Args {
    pub(super) task: Option<String>,
    pub(super) session_id: Option<String>,
    pub(super) help: bool,
}

/// Parses the app argv snapshot.
#[expect(
    clippy::similar_names,
    reason = "argv/args are the conventional CLI terms"
)]
pub(super) fn parse_args(argv: &[String]) -> Result<Args, String> {
    let mut args = Args::default();
    let mut index = 0;
    while index < argv.len() {
        match argv[index].as_str() {
            "--help" | "-h" => args.help = true,
            "--session-id" => {
                index += 1;
                let value = argv.get(index).ok_or_else(|| {
                    "error: option '--session-id <id>' argument missing".to_owned()
                })?;
                if value.trim().is_empty() {
                    return Err("error: --session-id needs a non-empty id".to_owned());
                }
                args.session_id = Some(value.clone());
            }
            flag if flag.starts_with("--session-id=") => {
                let value = flag
                    .strip_prefix("--session-id=")
                    .unwrap_or_default()
                    .to_owned();
                if value.trim().is_empty() {
                    return Err("error: --session-id needs a non-empty id".to_owned());
                }
                args.session_id = Some(value);
            }
            flag if flag.starts_with('-') => {
                return Err(format!("error: unknown option {flag}"));
            }
            task => {
                if args.task.is_some() {
                    return Err("error: tui accepts at most one task argument".to_owned());
                }
                args.task = Some(task.to_owned());
            }
        }
        index += 1;
    }
    Ok(args)
}

/// The TUI usage text.
pub(super) const USAGE: &str = "Usage: fr tui [TASK] [--session-id <id>] [--help]";

/// Runs the UI thread: session setup, terminal guard, and the select loop.
#[expect(
    clippy::similar_names,
    reason = "argv/args are the conventional CLI terms"
)]
#[expect(
    clippy::too_many_lines,
    reason = "the entry setup is one ordered boot sequence (args, session, terminal, loop)"
)]
#[expect(
    clippy::too_many_arguments,
    reason = "the UI thread receives the boot facts, channels and resolved TUI flags"
)]
pub(super) fn run_ui(
    link: HostLink,
    facts: &Value,
    bus: &BoundedQueue<BusEvent>,
    mut ask_rx: Receiver<Ask>,
    stop: &Arc<AtomicBool>,
    show_reasoning: bool,
    theme: Theme,
    alternate_screen: bool,
    exit_output: ExitOutput,
    editor_padding_x: u16,
    output_pad: u16,
    show_hardware_cursor: bool,
    autocomplete_max_visible: u16,
    terminal_scrollback: usize,
    keybindings: crate::keymap::Bindings,
    interaction_timeout_ms: u64,
) {
    let mut theme = theme;
    let argv: Vec<String> = facts
        .pointer("/app/argv")
        .and_then(Value::as_array)
        .map(|items| {
            items
                .iter()
                .filter_map(Value::as_str)
                .map(str::to_owned)
                .collect()
        })
        .unwrap_or_default();
    // Terminal ownership: the host captures the original stderr before
    // plugin activation and redirects fd 2 onto the diagnostics log, so
    // boot-time writers and inherited child stderr already land there. A
    // direct plugin run (no host capture) falls back to capturing here and
    // redirecting at takeover.
    let (mut notice, host_owned, host_log) = match crate::diagnostics::adopt_host_capture() {
        Some(capture) => (capture.handle, true, capture.diagnostics),
        None => match crate::diagnostics::dup_stderr_handle() {
            Ok(handle) => (handle, false, None),
            Err(error) => {
                let _ = writeln_stderr(&format!("fr: cannot capture the tty: {error}"));
                let _ = link.emit("tui/exit", json!({ "code": 1 }).to_string().as_bytes());
                return;
            }
        },
    };
    let (control_render, mut probe_render, render) =
        match (notice.try_clone(), notice.try_clone(), notice.try_clone()) {
            (Ok(control), Ok(probe), Ok(render)) => (control, probe, render),
            (Err(error), _, _) | (_, Err(error), _) | (_, _, Err(error)) => {
                writeln_console(&mut notice, &format!("fr: cannot capture the tty: {error}"));
                let _ = link.emit("tui/exit", json!({ "code": 1 }).to_string().as_bytes());
                return;
            }
        };
    let args = match parse_args(&argv) {
        Ok(args) => args,
        Err(message) => {
            writeln_console(&mut notice, &format!("fr: {message}"));
            writeln_console(&mut notice, USAGE);
            let _ = link.emit("tui/exit", json!({ "code": 1 }).to_string().as_bytes());
            return;
        }
    };
    if args.help {
        let mut stdout = std::io::stdout().lock();
        let _ = writeln!(stdout, "{USAGE}");
        let _ = link.emit("tui/exit", json!({ "code": 0 }).to_string().as_bytes());
        return;
    }
    let context = TermContext::detect_with_target_tty(notice.is_terminal());
    if context.mode() != Mode::Tui {
        writeln_console(&mut notice, "fr: tui requires an interactive terminal");
        let _ = link.emit("tui/exit", json!({ "code": 1 }).to_string().as_bytes());
        return;
    }
    let diagnostics = if host_owned {
        host_log
    } else {
        crate::diagnostics::redirect_diagnostics_to_log()
    };
    // The default model selection (the dsh `agentDefaultModel.currentSelection`
    // read): the TUI injects the face, so the create/resume arms carry the
    // route the composition pinned. A refused read leaves the route absent and
    // the driver reports its own `has no provider/model` diagnostic.
    let selection = read_default_model(&link);
    let provider = selection.get("provider").and_then(Value::as_str);
    let model_name = selection.get("model").and_then(Value::as_str);
    let effort = selection
        .get("reasoningEffort")
        .and_then(Value::as_str)
        .map(str::to_owned);
    let cwd = std::env::current_dir()
        .map(|path| path.display().to_string())
        .unwrap_or_default();
    let (session_id, boot_agent_preset): (String, Option<String>) =
        if let Some(id) = &args.session_id {
            match adopt_session(&link, id, &cwd, provider, model_name, effort.as_deref()) {
                Ok(preset) => (id.clone(), preset),
                Err(message) => {
                    writeln_console(&mut notice, &format!("fr: {message}"));
                    let _ = link.emit("tui/exit", json!({ "code": 1 }).to_string().as_bytes());
                    return;
                }
            }
        } else {
            let id = format!("session-{}", uuid::Uuid::new_v4());
            // The default Agent preset (the dsh `composeAgent(undefined)`
            // arm): every fresh session runs the registry default unless
            // the deployment composes none. A resolve refusal is a stderr
            // diagnostic; the session still starts plain native.
            let agent_preset = resolve_default_agent_preset(&link);
            if agent_preset.is_none() {
                let _ = writeln_stderr(
                    "fr: tui: no agent preset resolved; creating the session plain native",
                );
            }
            if let Err(message) = create_session_with_preset(
                &link,
                &id,
                &cwd,
                provider,
                model_name,
                effort.as_deref(),
                agent_preset.as_deref(),
            ) {
                writeln_console(&mut notice, &format!("fr: {message}"));
                let _ = link.emit("tui/exit", json!({ "code": 1 }).to_string().as_bytes());
                return;
            }
            // The next frame's footer names the preset; the projection
            // catches up on the first session event, but the boot frame
            // must not wait for one.
            (id, agent_preset)
        };
    // Multi-thread: the sanctioned host shape (kernel fibers must not run
    // on a current-thread runtime's only thread — the runtime_starvation
    // contract refuses those drives outright).
    let runtime = match tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
    {
        Ok(runtime) => runtime,
        Err(error) => {
            writeln_console(
                &mut notice,
                &format!("fr: cannot build the tui runtime: {error}"),
            );
            let _ = link.emit("tui/exit", json!({ "code": 1 }).to_string().as_bytes());
            return;
        }
    };
    let color = context.color_mode();
    let mut guard = match TerminalGuard::enter(
        env::CrosstermControl::new(control_render),
        context.use_alternate_screen() && alternate_screen,
        context.use_bracketed_paste(),
        false,
        alternate_screen,
    ) {
        Ok(guard) => guard,
        Err(error) => {
            writeln_console(
                &mut notice,
                &format!("fr: cannot enter the terminal modes: {error}"),
            );
            let _ = link.emit("tui/exit", json!({ "code": 1 }).to_string().as_bytes());
            return;
        }
    };
    // The auto theme consults the terminal's own OSC 4/10/11/2031 colours
    // before the first palette is built; explicit light/dark skip the probe.
    if theme == Theme::Auto && env::keyboard_probe_applicable(context.stdin_tty, context.stdout_tty)
    {
        let colors = env::probe_terminal_colors(&mut probe_render);
        if let Some(resolved) = env::theme_from_colors(&colors) {
            theme = resolved;
        }
    }
    let palette = theme.palette();
    // The kitty CSI-u probe runs in raw mode before the crossterm reader
    // starts; a failed negotiation keeps the legacy key encoding.
    let keyboard_enhanced = env::keyboard_probe_applicable(context.stdin_tty, context.stdout_tty)
        && runtime.block_on(env::probe_keyboard_enhancement(&mut probe_render));
    if keyboard_enhanced {
        let _ignored = guard.enable_keyboard_enhancement();
    }
    let startup_warning =
        env::tmux_extended_keys_warning(context.in_tmux, keyboard_enhanced).map(str::to_owned);
    let backend = ratatui::backend::CrosstermBackend::new(render);
    let mut terminal = match open_terminal(backend) {
        Ok(terminal) => terminal,
        Err(error) => {
            writeln_console(
                &mut notice,
                &format!("fr: cannot create the terminal: {error}"),
            );
            let _ = link.emit("tui/exit", json!({ "code": 1 }).to_string().as_bytes());
            return;
        }
    };
    let (key_tx, mut key_rx) = channel::<UiEvent>(KEY_CAPACITY);
    let poll_stop = Arc::clone(stop);
    let poller = match std::thread::Builder::new()
        .name("fr-tui:poll".to_owned())
        .spawn(move || poll_keys(&key_tx, &poll_stop))
    {
        Ok(poller) => poller,
        Err(error) => {
            writeln_console(
                &mut notice,
                &format!("fr: cannot spawn the key reader: {error}"),
            );
            let _ = link.emit("tui/exit", json!({ "code": 1 }).to_string().as_bytes());
            return;
        }
    };
    let result = runtime.block_on(ui_loop(
        link,
        &args,
        session_id,
        cwd,
        model_name.map(str::to_owned),
        provider.map(str::to_owned),
        effort,
        show_reasoning,
        boot_agent_preset,
        bus,
        &mut ask_rx,
        &mut key_rx,
        &mut terminal,
        &mut guard,
        Arc::clone(stop),
        palette,
        theme,
        color,
        host_preset_lister(link),
        exit_output,
        keybindings,
        alternate_screen,
        editor_padding_x,
        output_pad,
        show_hardware_cursor,
        autocomplete_max_visible,
        terminal_scrollback,
        startup_warning,
        interaction_timeout_ms,
    ));
    stop.store(true, Ordering::SeqCst);
    let _ = poller.join();
    {
        let writer = terminal.backend_mut().writer_mut();
        let _ = writer.write_all(env::progress_sequence(false).as_bytes());
        let _ = writer.flush();
    }
    let _ = guard.restore();
    let (result_code, transcript) = match result {
        Ok((code, transcript)) => (Ok(code), transcript),
        Err(message) => (Err(message), String::new()),
    };
    if !transcript.is_empty() {
        use std::io::Write as _;
        let writer = terminal.backend_mut().writer_mut();
        let _ = writer.write_all(transcript.as_bytes());
        let _ = writer.flush();
    }
    // Surface the diagnostics log when it captured anything, so the
    // rerouted warnings stay discoverable after the session.
    if let Some(path) = &diagnostics {
        let size = std::fs::metadata(path).map_or(0, |meta| meta.len());
        if size > 0 {
            writeln_console(
                &mut notice,
                &format!("fr: tui diagnostics: {}", path.display()),
            );
        }
    }
    let code = match result_code {
        Ok(code) => code,
        Err(message) => {
            let _ = writeln_stderr(&format!("fr: tui: {message}"));
            1
        }
    };
    let _ = link.emit("tui/exit", json!({ "code": code }).to_string().as_bytes());
}

/// Forces a full repaint after the screen buffer changed underneath ratatui
/// (the `/config` `tui-mode` alternate-screen switch).
///
/// `apply_tui_mode` clears the screen through the raw writer, leaving
/// ratatui's previous buffer pointing at the old screen's cells and the
/// existing frame buffer out of sync with the freshly cleared screen. The
/// clear through `Terminal` resets that diff base so the next draw emits the
/// whole frame instead of only the cells that changed since the old mode.
pub(super) fn refresh_after_mode_switch<B: ratatui::backend::Backend>(
    terminal: &mut ratatui::Terminal<B>,
) -> Result<(), String> {
    terminal
        .clear()
        .map_err(|error| format!("TUI mode switched, but refreshing the terminal failed: {error}"))
}

/// The main UI loop.
#[expect(
    clippy::too_many_arguments,
    reason = "the loop threads the entry facts, the channels, and the render settings"
)]
#[expect(
    clippy::too_many_lines,
    reason = "the select loop is the entry state machine"
)]
#[expect(
    clippy::similar_names,
    reason = "session/session_id name the service field and the model field"
)]
pub(super) async fn ui_loop(
    link: HostLink,
    args: &Args,
    mut session_id: String,
    cwd: String,
    mut model_name: Option<String>,
    mut provider: Option<String>,
    mut effort: Option<String>,
    show_reasoning: bool,
    boot_agent_preset: Option<String>,
    bus: &BoundedQueue<BusEvent>,
    ask_rx: &mut Receiver<Ask>,
    key_rx: &mut Receiver<UiEvent>,
    terminal: &mut ratatui::Terminal<ratatui::backend::CrosstermBackend<std::fs::File>>,
    guard: &mut TerminalGuard<env::CrosstermControl>,
    stop: Arc<AtomicBool>,
    palette: Palette,
    theme: Theme,
    color: ColorMode,
    presets: crate::details::PresetLister,
    exit_transcript: ExitOutput,
    keybindings: crate::keymap::Bindings,
    mut alternate_screen: bool,
    editor_padding_x: u16,
    output_pad: u16,
    show_hardware_cursor: bool,
    autocomplete_max_visible: u16,
    terminal_scrollback: usize,
    startup_warning: Option<String>,
    interaction_timeout_ms: u64,
) -> Result<(u32, String), String> {
    let mut palette = palette;
    // `/clear` needs the route after the first view is built, so the initial
    // view takes clones and the loop keeps the originals.
    let mut core = UiCore::new(&session_id, &cwd, model_name.clone(), provider.clone());
    core.model.theme = theme;
    core.model.show_reasoning = show_reasoning;
    core.model.git_branch = read_git_branch(&cwd);
    core.model.keybindings = keybindings;
    core.model.editor_padding_x = editor_padding_x;
    core.model.output_pad = output_pad;
    core.model.show_hardware_cursor = show_hardware_cursor;
    core.model.autocomplete_max_visible = autocomplete_max_visible;
    core.model.terminal_scrollback = terminal_scrollback;
    core.model.interaction_timeout_ms = interaction_timeout_ms;
    core.model.tui_mode = if alternate_screen {
        "fullscreen".to_owned()
    } else {
        "regular".to_owned()
    };
    core.model.reasoning_effort = effort.clone();
    {
        let writer = terminal.backend_mut().writer_mut();
        let _ = writer.write_all(crate::env::OSC133_IDLE.as_bytes());
        let _ = writer.write_all(crate::env::progress_sequence(false).as_bytes());
        let _ = writer.flush();
    }
    if let Some(warning) = startup_warning {
        core.model.notice(warning, Level::Warn);
    }
    let mut last_running_phase = core.model.running;
    let mut last_progress_active = core.model.running || core.model.compacting;
    // The fresh-session preset resolved before the loop: the boot footer
    // names it rather than waiting for the first session event. An adopted
    // session re-reads its own projection through the backfill below.
    core.model.agent_preset = boot_agent_preset;
    // The patch view is snapshotted once for this process: there is no HMR,
    // so later profile edits apply only after restart and must not make the
    // running TUI advertise or hide commands ahead of the loaded assembly.
    let disabled_modules = Arc::new(fetch_disabled_modules(&link));
    // The adopted-session boot backfill runs before the task submission and
    // the first live consumption, so the timeline carries the persisted
    // transcript when the first frame renders (PRD 18.2 会话恢复显示).
    crate::history::attach(&mut core.model);
    crate::backfill::boot_backfill(&link, &mut core.model, args.session_id.as_deref())?;
    crate::backfill::resolve_route_info(&link, &mut core.model);
    crate::backfill::resolve_context_pressure(&link, &mut core.model);
    core.model.git_branch = read_git_branch(&core.model.cwd);
    let worker_stop = Arc::new(AtomicBool::new(false));
    let (worker_reply_tx, mut worker_rx) = channel::<WorkerReport>(256);
    let (worker_tx, worker_thread) = spawn_aux_worker(
        link,
        session_id.clone(),
        Arc::clone(&worker_stop),
        worker_reply_tx,
    )?;
    let mut worker_guard = AuxWorkerGuard {
        stop: worker_stop,
        handles: vec![worker_thread],
    };
    let (history_tx, mut history_rx) = channel::<HistoryImport>(64);
    let history_handle = spawn_history_import(
        link,
        core.model.cwd.clone(),
        session_id.clone(),
        Arc::clone(&worker_guard.stop),
        history_tx,
    );
    worker_guard.push_handle(history_handle);
    let mut worker_session = session_id.clone();
    let mut last_changes_seq: Option<u64> = None;
    let mut active_follow: Option<String> = None;
    let _ = worker_tx.try_send(WorkerRequest::SetSession(session_id.clone()));
    let (cmd_tx, mut cmd_rx) = channel::<CommandReply>(COMMAND_CAPACITY);
    let (completion_tx, mut completion_rx) = channel::<CompletionReply>(COMPLETION_CAPACITY);
    // At most one completion universe computes at a time. A query needs a
    // synchronous `require` that can park on a busy instance lock, so
    // unbounded per-keystroke spawns would pile up blocked threads; the
    // single-in-flight guard coalesces a burst — the newest query wins once
    // the parked one returns (its result is dropped by the stale guard).
    let completion_in_flight = Arc::new(AtomicBool::new(false));
    let mut exit_code = 0_u32;
    let mut ticker = tokio::time::interval(TICK);
    let mut next_frame = tokio::time::Instant::now();
    // The dirty flag: frames paint only when something visible changed
    // (a bus event, a key, an ask, a command reply, or a tick that
    // advances a running clock or keeps the completion menu alive). An
    // idle TUI parks on the select instead of repainting at the ticker
    // rate (the shadow contract-176 discipline).
    let mut dirty = true;
    // The last 500ms clock bucket a running turn painted, so the ticker
    // redraws only when the visible clock actually advances (bug.md R8b).
    let mut last_clock_bucket: Option<i64> = None;
    // Allocator trim cadence: once when a turn settles, then every 30s of
    // idle so freed turn pages do not stay resident.
    let mut was_running = false;
    let mut last_trim = std::time::Instant::now();
    let mut last_preview_refresh = std::time::Instant::now();
    let mut last_subagent_refresh = std::time::Instant::now()
        .checked_sub(std::time::Duration::from_secs(1))
        .unwrap_or_else(std::time::Instant::now);
    let mut last_subagent_refresh_error: Option<String> = None;
    // Approval asks whose tool card has not been folded yet (the ask lane
    // can beat the session-event lane; retried after every bus event).
    let mut deferred: Vec<Ask> = Vec::new();
    if let Some(task) = &args.task
        && !task.trim().is_empty()
    {
        submit_prompt(&link, &mut core.model, task, false)?;
    }
    let now_ms = || {
        i64::try_from(
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map_or(0, |duration| duration.as_millis()),
        )
        .unwrap_or(0)
    };
    loop {
        if stop.load(Ordering::SeqCst) {
            exit_code = 0;
            break;
        }
        tokio::select! {
            pop = bus.recv() => {
                fold_bus_pop(&link, &mut core, pop, &mut deferred);
                dirty = true;
            }
            Some(ask) = ask_rx.recv() => {
                if let Some(pending) = core.try_apply_ask(ask) {
                    deferred.push(pending);
                }
                dirty = true;
            }
            Some(event) = key_rx.recv() => {
                dirty = true;
                let key = match event {
                    UiEvent::Paste(text) => {
                        // Input paints immediately (DrawNow); streaming
                        // events stay on the 100ms tick cadence.
                        next_frame = tokio::time::Instant::now();
                        let now = now_ms();
                        if let KeyAction::TerminalSend(data) =
                            handle_paste(&mut core.model, &text, now)
                        {
                            dispatch_terminal_send(&link, &mut core.model, &data);
                        }
                        None
                    }
                    UiEvent::Mouse(mouse) => {
                        next_frame = tokio::time::Instant::now();
                        match crate::mouse::handle_mouse_outcome(&mut core.model, mouse) {
                            crate::mouse::MouseOutcome::Key(key) => Some(key),
                            crate::mouse::MouseOutcome::Action(KeyAction::TerminalSend(data)) => {
                                dispatch_terminal_send(&link, &mut core.model, &data);
                                None
                            }
                            crate::mouse::MouseOutcome::Action(
                                KeyAction::CopySelection(text),
                            ) => {
                                let copied = copy_text(
                                    terminal.backend_mut().writer_mut(),
                                    &text,
                                );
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
                                dirty = true;
                                None
                            }
                            crate::mouse::MouseOutcome::Action(_)
                            | crate::mouse::MouseOutcome::None => None,
                        }
                    }
                    UiEvent::Resize => {
                        next_frame = tokio::time::Instant::now();
                        None
                    }
                    UiEvent::Key(key) => Some(key),
                };
                if let Some(key) = key {
                    next_frame = tokio::time::Instant::now();
                    let action = core.apply_key(key, now_ms());
                    match action {
                            KeyAction::None
                            | KeyAction::ArmExit
                            | KeyAction::AnswerApproval(_)
                            | KeyAction::AnswerQuestion(_)
                            | KeyAction::CancelQuestion => {}
                            KeyAction::SecretSubmit { reference, value } => {
                                let notice = store_credential(&link, &reference, &value);
                                core.model.notice(
                                    notice.0,
                                    if notice.1 { Level::Info } else { Level::Error },
                                );
                            }
                            KeyAction::TerminalSend(data) => {
                                dispatch_terminal_send(&link, &mut core.model, &data);
                            }
                            KeyAction::EditExternal(text) => {
                                match run_external_editor(
                                    terminal.backend_mut().writer_mut(),
                                    &text,
                                    alternate_screen,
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
                                // The editor scribbled over the shared terminal
                                // buffer; reset the diff base so the next frame
                                // repaints every cell instead of only changed ones.
                                if let Err(message) = refresh_after_mode_switch(terminal) {
                                    core.model.notice(message, Level::Error);
                                }
                                dirty = true;
                            }
                            KeyAction::PasteClipboardImage => {
                                match paste_clipboard_image(&link, &mut core.model) {
                                    Ok(path) => core.model.notice(
                                        format!("Clipboard image attached as @{}.", path.display()),
                                        Level::Info,
                                    ),
                                    Err(message) => core.model.notice(message, Level::Error),
                                }
                                dirty = true;
                            }
                            KeyAction::CopyText(text) => {
                                let notice = match copy_text(
                                    terminal.backend_mut().writer_mut(),
                                    &text,
                                ) {
                                    Ok(()) => (
                                        "Copied the last assistant message.".to_owned(),
                                        Level::Info,
                                    ),
                                    Err(message) => (message, Level::Error),
                                };
                                core.model.notice(notice.0, notice.1);
                                dirty = true;
                            }
                            KeyAction::CopySelection(text) => {
                                let copied = copy_text(
                                    terminal.backend_mut().writer_mut(),
                                    &text,
                                );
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
                                dirty = true;
                            }
                            KeyAction::CopyPreview(text) => {
                                let notice = match copy_text(
                                    terminal.backend_mut().writer_mut(),
                                    &text,
                                ) {
                                    Ok(()) => ("Copied preview.".to_owned(), Level::Info),
                                    Err(message) => (message, Level::Error),
                                };
                                core.model.notice(notice.0, notice.1);
                                dirty = true;
                            }
                            KeyAction::CopyPicker(text) => {
                                let notice = match copy_text(
                                    terminal.backend_mut().writer_mut(),
                                    &text,
                                ) {
                                    Ok(()) => ("Copied picker value.".to_owned(), Level::Info),
                                    Err(message) => (message, Level::Error),
                                };
                                core.model.notice(notice.0, notice.1);
                                dirty = true;
                            }
                            KeyAction::RenameSession { target, title } => {
                                match rename_session_for(
                                    &link,
                                    &mut core.model,
                                    &target,
                                    &title,
                                ) {
                                    Ok(accepted) => {
                                        if let Some(picker) =
                                            core.model.picker.as_mut()
                                        {
                                            picker.rename_value(&target, &accepted);
                                        }
                                        core.model.notice(
                                            format!("Renamed session to \"{accepted}\"."),
                                            Level::Info,
                                        );
                                    }
                                    Err(message) => {
                                        core.model.notice(message, Level::Error);
                                    }
                                }
                                dirty = true;
                            }
                            KeyAction::SettingChanged { key, value } => {
                                if key == "theme" {
                                    palette = core.model.theme.palette();
                                }
                                if key == "tui-mode" {
                                    let mode = value
                                        .as_str()
                                        .unwrap_or("fullscreen")
                                        .to_owned();
                                    if let Err(message) = apply_tui_mode(
                                        &link,
                                        &mut core.model,
                                        &mode,
                                        &mut alternate_screen,
                                        terminal.backend_mut().writer_mut(),
                                        Some(guard),
                                    ) {
                                        core.model.notice(message, Level::Error);
                                    } else if let Err(message) =
                                        refresh_after_mode_switch(terminal)
                                    {
                                        core.model.notice(message, Level::Error);
                                    }
                                } else {
                                    if let Err(message) =
                                        persist_tui_setting(&link, &key, &value)
                                    {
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
                                dirty = true;
                            }
                            KeyAction::Suspend => {
                                suspend_terminal(
                                    terminal.backend_mut().writer_mut(),
                                    alternate_screen,
                                );
                                let _ = terminal.clear();
                                dirty = true;
                            }
                            KeyAction::Submit(text) => {
                                submit_prompt(&link, &mut core.model, &text, true)?;
                            }
                            KeyAction::FollowUp(text) => {
                                submit_prompt_mode(
                                    &link,
                                    &mut core.model,
                                    &text,
                                    true,
                                    QueueMode::FollowUp,
                                )?;
                            }
                            KeyAction::RestoreQueue => {
                                let (message, level, _keep_inbox) =
                                    restore_queue(&link, &mut core.model);
                                core.model.notice(message, level);
                                dirty = true;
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
                                            if tx
                                                .try_send(CommandReply { line: input, reply })
                                                .is_err()
                                            {
                                                let _ = writeln_stderr(
                                                    "fr: tui: the command reply lane is full; dropping one result",
                                                );
                                            }
                                        });
                                    },
                                    Some(&presets),
                                );
                                match effect {
                                    Some(LocalEffect::Exit(code)) => {
                                        exit_code = code;
                                        break;
                                    }
                                    Some(LocalEffect::Export) => {
                                        let notice = export_session(&link, &core.model);
                                        core.model.notice(
                                            notice.0,
                                            if notice.1 { Level::Info } else { Level::Error },
                                        );
                                        dirty = true;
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
                                            &mut session_id,
                                        ) {
                                            Ok(()) => {
                                                core.abandon_session_interactions(&mut deferred);
                                                dirty = true;
                                            }
                                            Err(message) => {
                                                core.model.notice(message, Level::Error);
                                                dirty = true;
                                            }
                                        }
                                    }
                                    Some(LocalEffect::Preset(preset)) if !preset.is_empty() => {
                                        // A bare `/preset` (empty id) is
                                        // answered by the local pass with its
                                        // roster notice, so it never reaches
                                        // this guard; only a named id selects.
                                        match select_agent_preset(&link, &session_id, &preset) {
                                            Ok(committed) => {
                                                core.model.agent_preset =
                                                    Some(committed.clone());
                                                core.model.notice(
                                                    format!("Agent preset: {committed}"),
                                                    Level::Info,
                                                );
                                            }
                                            Err(message) => {
                                                core.model.notice(message, Level::Error);
                                            }
                                        }
                                        dirty = true;
                                    }
                                    Some(LocalEffect::Model(None)) => {
                                        match model_picker(&link, &core.model) {
                                            Ok(picker) => core.model.open_picker(picker),
                                            Err(message) => {
                                                core.model.notice(message, Level::Error);
                                            }
                                        }
                                        dirty = true;
                                    }
                                    Some(LocalEffect::Model(Some(choice))) => {
                                        let running = core.model.running;
                                        match select_model(
                                            &link,
                                            &mut core.model,
                                            &choice,
                                            running,
                                        ) {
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
                                        dirty = true;
                                    }
                                    Some(LocalEffect::Status) => {
                                        let text = status_notice(&link, &core.model);
                                        core.model.notice(text, Level::Info);
                                        dirty = true;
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
                                                        format!(
                                                            "No stored sessions in {} are resumable.",
                                                            core.model.cwd
                                                        ),
                                                        Level::Info,
                                                    );
                                                }
                                                Ok(picker) => core.model.open_picker(picker),
                                                Err(message) => {
                                                    core.model.notice(message, Level::Error);
                                                }
                                            }
                                        }
                                        dirty = true;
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
                                                session_id = target;
                                                core.abandon_session_interactions(&mut deferred);
                                                core.model.notice(resumed_notice(&core.model), Level::Info);
                                            }
                                            Err(message) => {
                                                core.model.notice(message, Level::Error);
                                            }
                                        }
                                        dirty = true;
                                    }
                                    Some(LocalEffect::Rename(None)) => {
                                        let text = core.model.title.as_ref().map_or_else(
                                            || "This session has no title yet. Use /rename <title>.".to_owned(),
                                            |title| format!(
                                                "Session title: {title}\nUse /rename <title> to change it."
                                            ),
                                        );
                                        core.model.notice(text, Level::Info);
                                        dirty = true;
                                    }
                                    Some(LocalEffect::Rename(Some(title))) => {
                                        match rename_session(&link, &mut core.model, &title) {
                                            Ok(title) => core.model.notice(
                                                format!("Session title: {title}"),
                                                Level::Info,
                                            ),
                                            Err(message) => {
                                                core.model.notice(message, Level::Error);
                                            }
                                        }
                                        dirty = true;
                                    }
                                    Some(LocalEffect::Fork(None)) => {
                                        match fork_picker(&link, &core.model) {
                                            Ok(picker) => core.model.open_picker(picker),
                                            Err(message) => {
                                                core.model.notice(message, Level::Error);
                                            }
                                        }
                                        dirty = true;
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
                                                core.abandon_session_interactions(&mut deferred);
                                                core.model.notice(
                                                    format!("Forked to session {child}."),
                                                    Level::Info,
                                                );
                                            }
                                            Err(message) => {
                                                core.model.notice(message, Level::Error);
                                            }
                                        }
                                        dirty = true;
                                    }
                                    Some(LocalEffect::Schedule(args)) => {
                                        let picker_kind = match args.as_slice() {
                                            [verb] if verb == "delete" => {
                                                Some(PickerKind::ScheduleDelete)
                                            }
                                            [verb] if verb == "history" => {
                                                Some(PickerKind::ScheduleHistory)
                                            }
                                            _ => None,
                                        };
                                        if let Some(kind) = picker_kind {
                                            match schedule_picker(&link, &core.model, kind) {
                                                Ok(picker) if picker.rows.is_empty() => {
                                                    core.model.notice(
                                                        "No active reminders for this session.",
                                                        Level::Info,
                                                    );
                                                }
                                                Ok(picker) => core.model.open_picker(picker),
                                                Err(message) => {
                                                    core.model.notice(message, Level::Error);
                                                }
                                            }
                                        } else {
                                            let (text, ok) =
                                                schedule_notice(&link, &core.model, &args);
                                            core.model.notice(
                                                text,
                                                if ok { Level::Info } else { Level::Error },
                                            );
                                        }
                                        let _ = worker_tx
                                            .try_send(WorkerRequest::RefreshSchedule);
                                        dirty = true;
                                    }
                                    Some(LocalEffect::Queue(args)) => {
                                        let picker_kind = match args.as_slice() {
                                            [verb] if verb == "drop" => {
                                                Some(PickerKind::QueueDrop)
                                            }
                                            [verb] if verb == "steer" => {
                                                Some(PickerKind::QueueSteer)
                                            }
                                            [verb] if verb == "edit" => {
                                                Some(PickerKind::QueueEdit)
                                            }
                                            _ => None,
                                        };
                                        if let Some(kind) = picker_kind {
                                            let pending = core
                                                .model
                                                .queue
                                                .iter()
                                                .any(|queued| !queued.claimed);
                                            if pending {
                                                core.model
                                                    .open_picker(queue_picker(&core.model, kind));
                                            } else {
                                                core.model.notice(
                                                    "No pending queue items.",
                                                    Level::Info,
                                                );
                                            }
                                        } else {
                                            let (text, ok) =
                                                queue_notice(&link, &mut core.model, &args);
                                            core.model.notice(
                                                text,
                                                if ok { Level::Info } else { Level::Error },
                                            );
                                        }
                                        dirty = true;
                                    }
                                    Some(LocalEffect::Attach(path)) => {
                                        if path.is_empty() {
                                            if let Err(message) = open_files_picker(
                                                &link,
                                                &mut core.model,
                                                ".",
                                                PickerKind::Attach,
                                            ) {
                                                core.model.notice(message, Level::Error);
                                            }
                                        } else {
                                            let text = attach_path(&mut core.model, &path);
                                            core.model.notice(
                                                text.0,
                                                if text.1 {
                                                    Level::Info
                                                } else {
                                                    Level::Error
                                                },
                                            );
                                        }
                                        dirty = true;
                                    }
                                    Some(LocalEffect::Pin(pinned)) => {
                                        match set_session_pin(&link, &core.model.session_id, pinned) {
                                            Ok(()) => core.model.notice(
                                                if pinned { "Session pinned." } else { "Session unpinned." },
                                                Level::Info,
                                            ),
                                            Err(message) => {
                                                core.model.notice(message, Level::Error);
                                            }
                                        }
                                        dirty = true;
                                    }
                                    Some(LocalEffect::Archive(archived)) => {
                                        match set_session_archive(
                                            &link,
                                            &core.model.session_id,
                                            archived,
                                        ) {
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
                                        dirty = true;
                                    }
                                    Some(LocalEffect::Files(args)) => {
                                        if args.is_empty() {
                                            if let Err(message) = open_files_picker(
                                                &link,
                                                &mut core.model,
                                                ".",
                                                PickerKind::Files,
                                            ) {
                                                core.model.notice(message, Level::Error);
                                            }
                                        } else {
                                            match run_files_command(
                                                &link,
                                                &mut core.model,
                                                &args,
                                            ) {
                                                Ok(Some(notice)) => core
                                                    .model
                                                    .notice(notice, Level::Info),
                                                Ok(None) => {}
                                                Err(message) => core
                                                    .model
                                                    .notice(message, Level::Error),
                                            }
                                        }
                                        dirty = true;
                                    }
                                    Some(LocalEffect::Jobs(args)) => match args.as_slice() {
                                        [] => {
                                            if !core.model.job_panel {
                                                core.model.job_panel_pending_open = true;
                                            }
                                            if worker_tx
                                                .try_send(WorkerRequest::RefreshJobs)
                                                .is_err()
                                            {
                                                core.model.job_panel_pending_open = false;
                                                core.model.notice(
                                                    "Jobs refresh failed: the background worker queue is full."
                                                        .to_owned(),
                                                    Level::Error,
                                                );
                                            }
                                        }
                                        [verb, id] if verb == "show" => {
                                            begin_job_follow(
                                                &mut core.model,
                                                &worker_tx,
                                                id,
                                            );
                                        }
                                        [verb, id] if verb == "kill" => {
                                            request_kill_job(
                                                &mut core.model,
                                                &worker_tx,
                                                id,
                                            );
                                        }
                                        [verb] if verb == "kill" || verb == "show" => {
                                            core.model.notice(
                                                format!("/jobs {verb} needs a job id."),
                                                Level::Error,
                                            );
                                        }
                                        _ => core.model.notice(
                                            "/jobs takes [kill|show] <id> only.",
                                            Level::Error,
                                        ),
                                    },
                                    Some(LocalEffect::Terminal(args)) => {
                                        match run_terminal(&link, &mut core.model, &args) {
                                            Ok(()) => {}
                                            Err(message) => core
                                                .model
                                                .notice(message, Level::Error),
                                        }
                                        let _ = worker_tx
                                            .try_send(WorkerRequest::RefreshTerminals);
                                        dirty = true;
                                    }
                                    Some(LocalEffect::Plugins) => {
                                        match show_plugins(&link, &mut core.model) {
                                            Ok(()) => {}
                                            Err(message) => core
                                                .model
                                                .notice(message, Level::Error),
                                        }
                                        dirty = true;
                                    }
                                    Some(LocalEffect::Mcp) => {
                                        match show_mcp(&link, &mut core.model) {
                                            Ok(()) => {}
                                            Err(message) => core
                                                .model
                                                .notice(message, Level::Error),
                                        }
                                        dirty = true;
                                    }
                                    Some(LocalEffect::Config(args)) => {
                                        match run_config(&link, &mut core.model, &args) {
                                            Ok(()) => {}
                                            Err(message) => core
                                                .model
                                                .notice(message, Level::Error),
                                        }
                                        dirty = true;
                                    }
                                    Some(LocalEffect::Key(args)) => {
                                        match run_key(&link, &mut core.model, &args) {
                                            Ok(()) => {}
                                            Err(message) => core
                                                .model
                                                .notice(message, Level::Error),
                                        }
                                        dirty = true;
                                    }
                                    Some(LocalEffect::Changes(args)) => {
                                        match run_changes(&link, &mut core.model, &args) {
                                            Ok(()) => {}
                                            Err(message) => core
                                                .model
                                                .notice(message, Level::Error),
                                        }
                                        dirty = true;
                                    }
                                    Some(LocalEffect::Workflows) => {
                                        core.model.preview_search = None;
                                        core.model.workflow_overlay =
                                            Some(WorkflowOverlay {
                                                selected: 0,
                                                detail: None,
                                            });
                                        dirty = true;
                                    }
                                    Some(LocalEffect::PlanShow) => {
                                        match core.model.latest_plan() {
                                            Some(preview) => {
                                                core.model.preview_search = None;
                                                core.model.plan_preview = Some(preview);
                                            }
                                            None => core.model.notice(
                                                "No submitted plan is in this session.",
                                                Level::Info,
                                            ),
                                        }
                                        dirty = true;
                                    }
                                    Some(LocalEffect::Hotkeys) => {
                                        core.model.preview_search = None;
                                        core.model.info_panel = Some(InfoPanel {
                                            title: "Hotkeys".to_owned(),
                                            lines: crate::keymap::hotkey_lines(
                                                &core.model.keybindings,
                                            ),
                                            scroll: 0,
                                        });
                                        dirty = true;
                                    }
                                    Some(LocalEffect::Settings) => {
                                        core.model.settings = Some(
                                            crate::model::SettingsOverlay::default(),
                                        );
                                        core.model.invalidate_completion();
                                        dirty = true;
                                    }
                                    Some(LocalEffect::Theme(choice)) => {
                                        let choice = choice.unwrap_or_else(|| "menu".to_owned());
                                        if choice == "menu" {
                                            let index = crate::model::THEME_CHOICES
                                                .iter()
                                                .position(|name| {
                                                    *name == core.model.theme.spelling()
                                                })
                                                .unwrap_or(0);
                                            core.model.settings = Some(
                                                crate::model::SettingsOverlay {
                                                    theme_menu: Some(index),
                                                    ..crate::model::SettingsOverlay::default()
                                                },
                                            );
                                            core.model.invalidate_completion();
                                        } else {
                                            let normalized = if choice == "system" {
                                                "auto"
                                            } else {
                                                choice.as_str()
                                            };
                                            let value = json!(normalized);
                                            if let Some(applied) =
                                                core.model.apply_setting("theme", &value)
                                            {
                                                palette = core.model.theme.palette();
                                                if let Err(message) =
                                                    persist_tui_setting(&link, "theme", &applied)
                                                {
                                                    core.model.notice(
                                                        format!(
                                                            "Theme applied for this session, but saving failed: {message}"
                                                        ),
                                                        Level::Warn,
                                                    );
                                                } else {
                                                    core.model.notice(
                                                        format!(
                                                            "Theme: {}",
                                                            core.model.theme.spelling()
                                                        ),
                                                        Level::Info,
                                                    );
                                                }
                                            }
                                        }
                                        dirty = true;
                                    }
                                    Some(LocalEffect::Tree) => {
                                        match tree_picker(&link, &core.model) {
                                            Ok(picker) => {
                                                if picker.rows.is_empty() {
                                                    core.model.notice(
                                                        "No stored sessions in this folder.",
                                                        Level::Info,
                                                    );
                                                } else {
                                                    core.model.open_picker(picker);
                                                }
                                            }
                                            Err(message) => {
                                                core.model.notice(message, Level::Error);
                                            }
                                        }
                                        dirty = true;
                                    }
                                    Some(LocalEffect::TuiMode(choice)) => {
                                        match choice {
                                            None => core.model.notice(
                                                format!(
                                                    "TUI mode: {}",
                                                    core.model.tui_mode
                                                ),
                                                Level::Info,
                                            ),
                                            Some(mode) => {
                                                let alternate = &mut alternate_screen;
                                                if let Err(message) = apply_tui_mode(
                                                    &link,
                                                    &mut core.model,
                                                    &mode,
                                                    alternate,
                                                    terminal.backend_mut().writer_mut(),
                                                    Some(guard),
                                                ) {
                                                    core.model.notice(message, Level::Error);
                                                } else if let Err(message) =
                                                    refresh_after_mode_switch(terminal)
                                                {
                                                    core.model.notice(message, Level::Error);
                                                }
                                            }
                                        }
                                        dirty = true;
                                    }
                                    Some(LocalEffect::Preset(_)) | None => {}
                                }
                            }
                            KeyAction::Interrupt => {
                                if let Some((message, level)) =
                                    interrupt_turn(&link, &mut core.model, &session_id)
                                {
                                    core.model.notice(message, level);
                                    dirty = true;
                                }
                            }
                            KeyAction::Exit(code) => {
                                exit_code = code;
                                break;
                            }
                            KeyAction::CyclePreset => {
                                // The footer's mode segment is the single
                                // display face; a transcript notice would
                                // fake a conversation event.
                                cycle_preset(&link, &mut core.model, &session_id);
                                dirty = true;
                            }
                            KeyAction::SubagentOpen(target) => {
                                match open_subagent_preview(&link, &mut core.model, &target) {
                                    Ok(()) => {}
                                    Err(message) => {
                                        core.model.notice(message, Level::Error);
                                    }
                                }
                                dirty = true;
                            }
                            KeyAction::SubagentInterrupt(target) => {
                                match interrupt_subagent(&link, &core.model, &target) {
                                    Ok(()) => core.model.notice(
                                        format!("Subagent {target} interrupted."),
                                        Level::Info,
                                    ),
                                    Err(message) => {
                                        core.model.notice(
                                            format!("Subagent interrupt failed: {message}"),
                                            Level::Error,
                                        );
                                    }
                                }
                                dirty = true;
                            }
                            KeyAction::SubagentSend { target, text } => {
                                match send_subagent_message(&link, &core.model, &target, &text) {
                                    Ok(()) => core.model.notice(
                                        format!("Message queued for {target}."),
                                        Level::Info,
                                    ),
                                    Err(message) => {
                                        // Keep the draft so the operator can retry.
                                        core.model.subagent_prompt =
                                            Some(crate::model::SubagentPrompt {
                                                target: target.clone(),
                                                text: text.clone(),
                                            });
                                        core.model.subagent_prompt_caret = Some(text.len());
                                        core.model.notice(
                                            format!("Subagent message failed: {message}"),
                                            Level::Error,
                                        );
                                    }
                                }
                                dirty = true;
                            }
                            KeyAction::JobShow(id) => {
                                begin_job_follow(&mut core.model, &worker_tx, &id);
                                dirty = true;
                            }
                            KeyAction::JobKill(id) => {
                                request_kill_job(&mut core.model, &worker_tx, &id);
                                dirty = true;
                            }
                            KeyAction::PickerPreview(choice) => {
                                if choice.kind == PickerKind::Resume
                                    && let Err(message) = open_session_preview(
                                        &link,
                                        &mut core.model,
                                        &choice.value,
                                    )
                                {
                                    let title = choice.value.chars().take(8).collect::<String>();
                                    core.model.subagent_preview =
                                        Some(crate::model::SubagentPreview {
                                            heading: "Session".to_owned(),
                                            id: choice.value.clone(),
                                            title,
                                            lines: vec![format!(
                                                "preview unavailable: {message}"
                                            )],
                                            scroll: 0,
                                        });
                                }
                                dirty = true;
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
                                                    core.abandon_session_interactions(
                                                        &mut deferred,
                                                    );
                                                    core.model.notice(
                                                        resumed_notice(&core.model),
                                                        Level::Info,
                                                    );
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
                                                    core.abandon_session_interactions(
                                                        &mut deferred,
                                                    );
                                                    core.model.notice(
                                                        format!("Forked to session {child}."),
                                                        Level::Info,
                                                    );
                                                }
                                                Err(message) => {
                                                    core.model.notice(message, Level::Error);
                                                }
                                            }
                                        } else {
                                            core.model.notice(
                                                format!(
                                                    "Invalid fork point \"{}\".",
                                                    choice.value
                                                ),
                                                Level::Error,
                                            );
                                        }
                                    }
                                    PickerKind::Model => {
                                        if let Some((route_provider, route_model)) =
                                            choice.value.split_once('/')
                                        {
                                            let route_provider = route_provider.to_owned();
                                            let route_model = route_model.to_owned();
                                            let running = core.model.running;
                                            match effort_picker(
                                                &link,
                                                &core.model,
                                                &route_provider,
                                                &route_model,
                                            ) {
                                                Ok(Some(picker)) => {
                                                    core.model.open_picker(picker);
                                                }
                                                Ok(None) => {
                                                    let selection = ModelChoice {
                                                        provider: route_provider,
                                                        model: route_model,
                                                        reasoning_effort: None,
                                                    };
                                                    match select_model(
                                                        &link,
                                                        &mut core.model,
                                                        &selection,
                                                        running,
                                                    ) {
                                                        Ok(notice) => {
                                                            provider.clone_from(
                                                                &core.model.provider,
                                                            );
                                                            model_name.clone_from(
                                                                &core.model.model,
                                                            );
                                                            effort.clone_from(
                                                                &core.model.reasoning_effort,
                                                            );
                                                            core.model
                                                                .notice(notice, Level::Info);
                                                        }
                                                        Err(message) => {
                                                            core.model
                                                                .notice(message, Level::Error);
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
                                                        format!(
                                                            "Reasoning metadata unavailable: {message}"
                                                        ),
                                                        Level::Warn,
                                                    );
                                                    let selection = ModelChoice {
                                                        provider: route_provider,
                                                        model: route_model,
                                                        reasoning_effort: None,
                                                    };
                                                    match select_model(
                                                        &link,
                                                        &mut core.model,
                                                        &selection,
                                                        running,
                                                    ) {
                                                        Ok(notice) => {
                                                            provider.clone_from(
                                                                &core.model.provider,
                                                            );
                                                            model_name.clone_from(
                                                                &core.model.model,
                                                            );
                                                            effort.clone_from(
                                                                &core.model.reasoning_effort,
                                                            );
                                                            core.model
                                                                .notice(notice, Level::Info);
                                                        }
                                                        Err(message) => {
                                                            core.model
                                                                .notice(message, Level::Error);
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
                                        if let Some((route_provider, route_model)) = choice.target
                                        {
                                            let running = core.model.running;
                                            let selection = ModelChoice {
                                                provider: route_provider,
                                                model: route_model,
                                                reasoning_effort: Some(choice.value),
                                            };
                                            match select_model(
                                                &link,
                                                &mut core.model,
                                                &selection,
                                                running,
                                            ) {
                                                Ok(notice) => {
                                                    provider.clone_from(&core.model.provider);
                                                    model_name.clone_from(&core.model.model);
                                                    effort.clone_from(
                                                        &core.model.reasoning_effort,
                                                    );
                                                    core.model.notice(notice, Level::Info);
                                                }
                                                Err(message) => {
                                                    core.model.notice(message, Level::Error);
                                                }
                                            }
                                        } else {
                                            core.model.notice(
                                                "The effort picker lost its pending route.",
                                                Level::Error,
                                            );
                                        }
                                    }
                                    PickerKind::Preset => {
                                        match select_agent_preset(
                                            &link,
                                            &session_id,
                                            &choice.value,
                                        ) {
                                            Ok(committed) => {
                                                core.model.agent_preset =
                                                    Some(committed.clone());
                                                core.model.notice(
                                                    format!("Agent preset: {committed}"),
                                                    Level::Info,
                                                );
                                            }
                                            Err(message) => {
                                                core.model.notice(message, Level::Error);
                                            }
                                        }
                                    }
                                    PickerKind::ScheduleDelete => {
                                        let args =
                                            vec!["delete".to_owned(), choice.value.clone()];
                                        let (text, ok) =
                                            schedule_notice(&link, &core.model, &args);
                                        core.model.notice(
                                            text,
                                            if ok { Level::Info } else { Level::Error },
                                        );
                                        if ok {
                                            let _ = worker_tx
                                                .try_send(WorkerRequest::RefreshSchedule);
                                        }
                                    }
                                    PickerKind::ScheduleHistory => {
                                        let args =
                                            vec!["history".to_owned(), choice.value.clone()];
                                        let (text, ok) =
                                            schedule_notice(&link, &core.model, &args);
                                        core.model.notice(
                                            text,
                                            if ok { Level::Info } else { Level::Error },
                                        );
                                    }
                                    PickerKind::QueueEdit => {
                                        match restore_queue_item(
                                            &link,
                                            &mut core.model,
                                            &choice.value,
                                        ) {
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
                                            let verb = if choice.kind
                                                == PickerKind::QueueDrop
                                            {
                                                "drop"
                                            } else {
                                                "steer"
                                            };
                                            let args = vec![
                                                verb.to_owned(),
                                                (position + 1).to_string(),
                                            ];
                                            let (text, ok) = queue_notice(
                                                &link,
                                                &mut core.model,
                                                &args,
                                            );
                                            core.model.notice(
                                                text,
                                                if ok { Level::Info } else { Level::Error },
                                            );
                                        } else {
                                            core.model.notice(
                                                "That queued prompt is no longer pending.",
                                                Level::Warn,
                                            );
                                        }
                                    }
                                    PickerKind::Files => {
                                        if let Some(path) = choice.value.strip_prefix("d:") {
                                            if let Err(message) = open_files_picker(
                                                &link,
                                                &mut core.model,
                                                path,
                                                PickerKind::Files,
                                            ) {
                                                core.model.notice(message, Level::Error);
                                            }
                                        } else if let Some(path) =
                                            choice.value.strip_prefix("f:")
                                        {
                                            if let Err(message) = read_file_preview(
                                                &link,
                                                &mut core.model,
                                                path,
                                            ) {
                                                core.model.notice(message, Level::Error);
                                            }
                                        } else {
                                            core.model.notice(
                                                format!(
                                                    "Unknown file-picker entry \"{}\".",
                                                    choice.value
                                                ),
                                                Level::Error,
                                            );
                                        }
                                    }
                                    PickerKind::Attach => {
                                        if let Some(path) = choice.value.strip_prefix("d:") {
                                            if let Err(message) = open_files_picker(
                                                &link,
                                                &mut core.model,
                                                path,
                                                PickerKind::Attach,
                                            ) {
                                                core.model.notice(message, Level::Error);
                                            }
                                        } else if let Some(path) =
                                            choice.value.strip_prefix("f:")
                                        {
                                            let text = attach_path(&mut core.model, path);
                                            core.model.notice(
                                                text.0,
                                                if text.1 {
                                                    Level::Info
                                                } else {
                                                    Level::Error
                                                },
                                            );
                                        } else {
                                            core.model.notice(
                                                format!(
                                                    "Unknown file-picker entry \"{}\".",
                                                    choice.value
                                                ),
                                                Level::Error,
                                            );
                                        }
                                    }
                                    PickerKind::Config => {
                                        if let Err(message) = show_config_namespace(
                                            &link,
                                            &mut core.model,
                                            &choice.value,
                                        ) {
                                            core.model.notice(message, Level::Error);
                                        }
                                    }
                                    PickerKind::Changes => {
                                        if let Err(message) = show_changes_diff(
                                            &link,
                                            &mut core.model,
                                            &choice.value,
                                        ) {
                                            core.model.notice(message, Level::Error);
                                        }
                                    }
                                    PickerKind::Terminal => {
                                        if let Err(message) = attach_terminal(
                                            &link,
                                            &mut core.model,
                                            &choice.value,
                                        ) {
                                            core.model.notice(message, Level::Error);
                                        }
                                    }
                                    PickerKind::Shell => {
                                        if let Err(message) = create_terminal(
                                            &link,
                                            &mut core.model,
                                            Some(&choice.value),
                                        ) {
                                            core.model.notice(message, Level::Error);
                                        }
                                    }
                                }
                                dirty = true;
                            }
                        }
                    }
            }
            Some(reply) = cmd_rx.recv() => {
                // An unknown `/name` is plain text (the dsh enter decision
                // table): send it so the pre-step gesture can claim it. A
                // refused send keeps the draft visible.
                if let Some(line) = core.apply_command_reply(reply)
                    && let Err(message) = submit_prompt(&link, &mut core.model, &line, true)
                {
                    core.model.notice(message, Level::Error);
                }
                dirty = true;
            }
            Some(reply) = completion_rx.recv() => {
                core.apply_completion_reply(reply, now_ms());
                dirty = true;
            }
            Some(batch) = history_rx.recv() => {
                if core.model.cwd == batch.cwd {
                    crate::history::import_prompts(
                        &mut core.model,
                        &batch.session,
                        &batch.prompts,
                    );
                    dirty = true;
                }
            }
            Some(report) = worker_rx.recv() => {
                if report.session == session_id {
                    apply_worker_reply(&mut core.model, report.reply);
                    dirty = true;
                }
            }
            _ = ticker.tick() => {
                let now = now_ms();
                let blocks_changed = core.tick(now);
                core.model.refresh_completion(now);
                // Poll only when nothing computes: `poll_completion` consumes
                // the debounce, so polling during an in-flight run would burn
                // the newest query's timer with no spawn. Leaving the due
                // timer armed lets the next tick after the parked run returns
                // pick up the newest query.
                if !completion_in_flight.load(Ordering::SeqCst)
                    && let Some(query) = core.model.poll_completion(now)
                {
                    // The completion universe needs a synchronous `require`
                    // into the commands/skills services. That call parks on a
                    // plugin instance lock while a command runs inside that
                    // instance (`/compact`'s handler nests the compaction
                    // service call), so computing it here froze the whole TUI
                    // until the command finished. The blocking worker computes
                    // it and the reply lane folds the result back. Only one
                    // runs at a time (see `completion_in_flight`).
                    completion_in_flight.store(true, Ordering::SeqCst);
                    let tx = completion_tx.clone();
                    let session = session_id.clone();
                    let query_cwd = core.model.cwd.clone();
                    let in_flight = Arc::clone(&completion_in_flight);
                    let mut hints = completion_hints(&core.model);
                    hints.disabled_modules = Some(Arc::clone(&disabled_modules));
                    tokio::task::spawn_blocking(move || {
                        let _clear = CompletionGuard(move || {
                            in_flight.store(false, Ordering::SeqCst);
                        });
                        let (items, diagnostic) =
                            completion_items(&link, &session, &query_cwd, &query, &hints);
                        if tx
                            .try_send(CompletionReply {
                                query,
                                items,
                                diagnostic,
                            })
                            .is_err()
                        {
                            let _ = writeln_stderr(
                                "fr: tui: the completion reply lane is full; dropping one result",
                            );
                        }
                    });
                }
                if core
                    .model
                    .terminal
                    .as_mut()
                    .is_some_and(|view| view.expire_flash(now))
                {
                    dirty = true;
                }
                // A tick that mutates settled blocks (the Queued->Running
                // tool-card flip) must repaint immediately; it is a discrete
                // lifecycle change, not a periodic clock advance, so it must
                // not wait for the 500ms bucket (bug.md R8b).
                if core
                    .model
                    .terminal
                    .as_ref()
                    .is_some_and(|view| !view.closed)
                {
                    match poll_terminal(&link, &mut core.model) {
                        Ok(true) => dirty = true,
                        Ok(false) => {}
                        Err(message) => {
                            core.model.notice(message, Level::Error);
                            core.model.terminal = None;
                            dirty = true;
                        }
                    }
                    sync_terminal_resize(&link, &mut core.model);
                }
                let tree_wanted = core.model.subagent_panel
                    || !core.model.running_delegations().is_empty();
                if tree_wanted
                    && last_subagent_refresh.elapsed() >= std::time::Duration::from_millis(500)
                {
                    last_subagent_refresh = std::time::Instant::now();
                    match refresh_subagent_tree(&link, &mut core.model) {
                        Ok(true) => {
                            dirty = true;
                            last_subagent_refresh_error = None;
                        }
                        Ok(false) => last_subagent_refresh_error = None,
                        Err(message) => {
                            if last_subagent_refresh_error.as_deref() != Some(message.as_str()) {
                                core.model.notice(
                                    format!("Subagent refresh failed: {message}"),
                                    Level::Error,
                                );
                                last_subagent_refresh_error = Some(message);
                                dirty = true;
                            }
                        }
                    }
                }
                if last_preview_refresh.elapsed() >= std::time::Duration::from_millis(500)
                    && let Some(target) = core
                        .model
                        .subagent_preview
                        .as_ref()
                        .filter(|preview| preview.heading == "Subagent")
                        .map(|preview| preview.id.clone())
                {
                    last_preview_refresh = std::time::Instant::now();
                    if open_subagent_preview(&link, &mut core.model, &target).is_ok() {
                        dirty = true;
                    }
                }
                if blocks_changed {
                    dirty = true;
                }
                // Running turns advance visible clocks (the 500ms tool-duration
                // bucket and the tok/s readout); an open completion menu stays
                // repaintable. The clock redraw is quantized to the 500ms phase
                // so a running-but-static turn paints at 2fps instead of the
                // 10fps ticker rate (bug.md R8b); stream growth arrives on the
                // bus lane and is not gated here.
                // Trim on a short fixed cadence, running or idle: the turn
                // churn otherwise leaves ~10–15MB of free spans resident.
                // Measured on a two-file turn: steady RSS 95MB -> ~83MB with
                // the same CPU budget (one syscall per interval, and freed
                // pages that are reused fault back from the zero page). Also
                // trim once at the running→settled edge; the previous
                // condition fired on every tick of a running turn, so a large
                // transcript paid a heap walk ten times a second.
                let running = core.model.running;
                if (was_running && !running)
                    || last_trim.elapsed() >= std::time::Duration::from_secs(2)
                {
                    trim_allocator();
                    last_trim = std::time::Instant::now();
                }
                was_running = running;
                if core.model.running
                    || core.model.compacting
                    || core.model.approval.is_some()
                    || core.model.completion.is_some()
                    || core.model.toast.is_some()
                    || core.model.active_job_count() > 0
                    || core.model.job_output.is_some()
                    || core.model.schedule_next_ms.is_some()
                {
                    let bucket = now_ms().div_euclid(500);
                    if core.model.completion.is_some() || last_clock_bucket != Some(bucket) {
                        last_clock_bucket = Some(bucket);
                        dirty = true;
                    }
                }
            }
            () = tokio::time::sleep_until(next_frame), if dirty => {}
            else => break,
        }
        // Coalesce the burst a select wake-up may have left queued: a
        // token stream costs one frame per budget, not one per chunk.
        while let Some(pop) = bus.try_pop() {
            let continue_folding = fold_bus_pop(&link, &mut core, pop, &mut deferred);
            dirty = true;
            if !continue_folding {
                break;
            }
        }
        while let Ok(ask) = ask_rx.try_recv() {
            if let Some(pending) = core.try_apply_ask(ask) {
                deferred.push(pending);
            }
            // An approval question is an interaction surface: paint it
            // immediately instead of waiting for the stream cadence.
            next_frame = tokio::time::Instant::now();
            dirty = true;
        }
        while let Ok(reply) = cmd_rx.try_recv() {
            next_frame = tokio::time::Instant::now();
            if let Some(line) = core.apply_command_reply(reply)
                && let Err(message) = submit_prompt(&link, &mut core.model, &line, true)
            {
                core.model.notice(message, Level::Error);
            }
            dirty = true;
        }
        while let Ok(report) = worker_rx.try_recv() {
            if report.session == session_id {
                apply_worker_reply(&mut core.model, report.reply);
                dirty = true;
            }
        }
        if worker_session != session_id
            && worker_tx
                .try_send(WorkerRequest::SetSession(session_id.clone()))
                .is_ok()
        {
            worker_session.clone_from(&session_id);
            last_changes_seq = None;
        }
        let worker_session_synced = worker_session == session_id;
        let current_follow = core
            .model
            .job_output
            .as_ref()
            .map(|preview| preview.id.clone());
        if active_follow != current_follow {
            if active_follow.is_some() && current_follow.is_none() {
                let _ = worker_tx.try_send(WorkerRequest::StopFollow);
            }
            active_follow = current_follow;
        }
        if worker_session_synced && core.schedule_refresh_pending {
            core.schedule_refresh_pending = false;
            let _ = worker_tx.try_send(WorkerRequest::RefreshSchedule);
        }
        if worker_session_synced {
            if core.changes_refresh_pending {
                core.changes_refresh_pending = false;
                if let Some(marker) = core.model.changes {
                    last_changes_seq = Some(marker.seq);
                    let _ = worker_tx.try_send(WorkerRequest::ChangesFor(marker.seq));
                } else {
                    last_changes_seq = None;
                }
            } else if let Some(marker) = core.model.changes {
                if last_changes_seq != Some(marker.seq) {
                    last_changes_seq = Some(marker.seq);
                    let _ = worker_tx.try_send(WorkerRequest::ChangesFor(marker.seq));
                }
            } else {
                last_changes_seq = None;
            }
        }
        if !dirty {
            continue;
        }
        // The frame budget: the sleep arm above wakes the loop when the
        // deadline passes; until then the events keep folding.
        if tokio::time::Instant::now() < next_frame {
            continue;
        }
        dirty = false;
        let draw_started = std::time::Instant::now();
        let drawn = (|| -> std::io::Result<()> {
            // The TUI renders to the stderr TTY handle (stdout stays data-only).
            // Bracket that same backend writer so the sync markers land on the
            // terminal and never contaminate the stdout stream.
            let running_phase = core.model.running;
            let progress_active = running_phase || core.model.compacting;
            let writer = terminal.backend_mut().writer_mut();
            writer.write_all(crate::sync_output::BEGIN)?;
            if running_phase != last_running_phase
                && let Some(sequence) =
                    crate::env::osc133_transition(last_running_phase, running_phase)
            {
                writer.write_all(sequence.as_bytes())?;
            }
            if progress_active != last_progress_active {
                writer.write_all(crate::env::progress_sequence(progress_active).as_bytes())?;
            }
            writer.flush()?;
            last_running_phase = running_phase;
            last_progress_active = progress_active;
            let draw_result = terminal
                .draw(|frame| ui::draw(frame, &mut core.model, &palette, color, now_ms()))
                .map(|_| ());
            // The frame positions the hardware cursor at the focused caret for
            // IME anchoring; keep it hidden when the visual is the fake block.
            let hide_result = if core.model.show_hardware_cursor {
                Ok(())
            } else {
                terminal.hide_cursor()
            };
            let writer = terminal.backend_mut().writer_mut();
            let end_result = writer
                .write_all(crate::sync_output::END)
                .and_then(|()| writer.flush());
            end_result?;
            draw_result?;
            hide_result
        })();
        drawn.map_err(|error| format!("draw failed: {error}"))?;
        // Keep the renderer's duty cycle bounded when a frame is expensive
        // (a huge uninterrupted markdown block, a wide terminal). Normal
        // frames stay at the 33ms budget; a frame costing N ms is followed
        // by at least 10N ms of quiet (<=10% duty), so the UI thread cannot
        // pin a core while the token stream is saturating the parser.
        let spacing = frame_spacing(draw_started.elapsed());
        next_frame = tokio::time::Instant::now() + spacing;
    }
    core.settle();
    worker_guard.stop_and_join();
    {
        let writer = terminal.backend_mut().writer_mut();
        let _ = writer.write_all(crate::env::progress_sequence(false).as_bytes());
        if last_running_phase {
            let _ = writer.write_all(crate::env::OSC133_READY.as_bytes());
        }
        let _ = writer.flush();
    }
    let transcript = match exit_transcript {
        ExitOutput::Transcript => core.model.plain_transcript(),
        ExitOutput::ResumeHint => {
            format!("\nResume this session with: fr tui --session-id {session_id}\n")
        }
        ExitOutput::None => String::new(),
    };
    Ok((exit_code, transcript))
}

/// Maps one crossterm event to the UI loop's event, or `None` for events the
/// TUI does not consume.
pub(super) fn map_poll_event(event: crossterm::event::Event) -> Option<UiEvent> {
    match event {
        crossterm::event::Event::Key(key) => Some(UiEvent::Key(key)),
        crossterm::event::Event::Paste(text) => Some(UiEvent::Paste(text)),
        crossterm::event::Event::Mouse(mouse) => Some(UiEvent::Mouse(mouse)),
        crossterm::event::Event::Resize(_, _) => Some(UiEvent::Resize),
        _ => None,
    }
}

/// The polling thread: crossterm events into the key channel.
pub(super) fn poll_keys(tx: &Sender<UiEvent>, stop: &Arc<AtomicBool>) {
    // A full lane drops the newest synthetic event instead of blocking the
    // terminal poller; a closed lane means the UI loop is gone.
    let send = |event: UiEvent| !matches!(tx.try_send(event), Err(TrySendError::Closed(_)));
    while !stop.load(Ordering::SeqCst) {
        if matches!(crossterm::event::poll(TICK), Ok(true))
            && let Ok(event) = crossterm::event::read()
            && let Some(event) = map_poll_event(event)
            && !send(event)
        {
            return;
        }
    }
}
