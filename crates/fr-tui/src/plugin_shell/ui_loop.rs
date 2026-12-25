use super::{
    Ask, AuxWorkerGuard, BusEvent, COMMAND_CAPACITY, COMPLETION_CAPACITY,
    CONTEXT_PRESSURE_CAPACITY, CommandReply, CompletionReply, ContextPressureReply, ExitOutput,
    HistoryImport, HostLink, KEY_CAPACITY, UiCore, UiEvent, WorkerReport, WorkerRequest,
    adopt_session, create_session_with_preset, fetch_disabled_modules, host_preset_lister,
    open_terminal, read_default_model, read_git_branch, refresh_ide_state,
    resolve_default_agent_preset, spawn_aux_worker, spawn_history_import, submit_prompt,
    writeln_console, writeln_stderr,
};
use crate::bus::BoundedQueue;
use crate::env;
use crate::env::ColorMode;
use crate::env::Mode;
use crate::env::TermContext;
use crate::env::TerminalGuard;
use crate::model::Level;
use crate::theme::Theme;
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

use super::ui_loop_context as context;
use super::ui_loop_handlers as handlers;
use super::ui_loop_key_handlers as key_handlers;

#[cfg(test)]
pub(super) use super::ui_loop_handlers::{handle_context_pressure_reply, request_context_pressure};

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

/// Worker count for the TUI multi-thread runtime: the host CPU count, with
/// the multi-thread contract's two-worker floor as the fallback.
fn tui_runtime_worker_threads() -> usize {
    const MIN_MULTI_THREAD_WORKERS: usize = 2;
    std::thread::available_parallelism()
        .map_or(MIN_MULTI_THREAD_WORKERS, std::num::NonZeroUsize::get)
}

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
    view_host: Arc<std::sync::Mutex<crate::tui_view::TuiViewHost>>,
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
        .worker_threads(tui_runtime_worker_threads())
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
    let mut color = context.color_mode();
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
    if color == ColorMode::TrueColor
        && env::keyboard_probe_applicable(context.stdin_tty, context.stdout_tty)
        && !env::probe_truecolor_support(&mut probe_render)
    {
        // A terminal (or a multiplexer forwarding it) that misparses 24-bit
        // SGR must receive 256-color indices instead.
        color = ColorMode::TwoFiftySix;
    }
    let palette = theme.palette();
    // The kitty CSI-u probe runs in raw mode before the crossterm reader
    // starts; a failed negotiation keeps the legacy key encoding.
    let protocols = if env::keyboard_probe_applicable(context.stdin_tty, context.stdout_tty) {
        runtime.block_on(env::probe_terminal_protocols(&mut probe_render))
    } else {
        env::TerminalProbe::default()
    };
    let keyboard_enhanced = protocols.keyboard_enhanced;
    if keyboard_enhanced {
        let _ignored = guard.enable_keyboard_enhancement();
    }
    let program_status_supported = protocols.program_status;
    let startup_warning =
        env::tmux_extended_keys_warning(context.in_tmux, keyboard_enhanced).map(str::to_owned);
    // Buffer the terminal writes: CrosstermBackend emits many small writes
    // per frame (style runs and cell updates). A 6-subagent soak measured
    // ~2 500 write syscalls/s on the UI thread with the raw handle; one
    // flush per frame keeps the same on-screen bytes with far fewer
    // syscalls. `draw` flushes the backend, and the direct writes below
    // keep their explicit flush.
    let backend = ratatui::backend::CrosstermBackend::new(std::io::BufWriter::new(render));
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
    let result = runtime.block_on(ui_loop(context::LoopContext {
        link,
        args: &args,
        session_id,
        cwd,
        model_name: model_name.map(str::to_owned),
        provider: provider.map(str::to_owned),
        effort,
        show_reasoning,
        boot_agent_preset,
        bus,
        ask_rx: &mut ask_rx,
        key_rx: &mut key_rx,
        terminal: &mut terminal,
        guard: &mut guard,
        stop: Arc::clone(stop),
        palette,
        theme,
        color,
        presets: host_preset_lister(link),
        exit_transcript: exit_output,
        keybindings,
        alternate_screen,
        editor_padding_x,
        output_pad,
        show_hardware_cursor,
        program_status_supported,
        autocomplete_max_visible,
        terminal_scrollback,
        startup_warning,
        interaction_timeout_ms,
        view_host,
    }));
    stop.store(true, Ordering::SeqCst);
    let _ = poller.join();
    {
        let writer = terminal.backend_mut().writer_mut();
        let _ = writer.write_all(env::progress_sequence(false).as_bytes());
        if program_status_supported {
            let clear = env::program_status_sequence(env::ProgramStatusState::Clear, None, None);
            let _ = writer.write_all(clear.as_bytes());
        }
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
    clippy::too_many_lines,
    reason = "the select loop wires initialization, event dispatch, coalescing, and cleanup"
)]
#[expect(
    clippy::similar_names,
    reason = "session/session_id name the service field and the model field"
)]
async fn ui_loop(ctx: context::LoopContext<'_>) -> Result<(u32, String), String> {
    let context::LoopContext {
        link,
        args,
        mut session_id,
        cwd,
        mut model_name,
        mut provider,
        mut effort,
        show_reasoning,
        boot_agent_preset,
        bus,
        ask_rx,
        key_rx,
        terminal,
        guard,
        stop,
        palette,
        theme,
        color,
        presets,
        exit_transcript,
        keybindings,
        mut alternate_screen,
        editor_padding_x,
        output_pad,
        show_hardware_cursor,
        autocomplete_max_visible,
        terminal_scrollback,
        startup_warning,
        interaction_timeout_ms,
        program_status_supported,
        view_host,
    } = ctx;
    let mut palette = palette;
    // `/clear` needs the route after the first view is built, so the initial
    // view takes clones and the loop keeps the originals.
    let mut core = UiCore::new(&session_id, &cwd, model_name.clone(), provider.clone());
    core.model.tui_view = Some(Arc::clone(&view_host));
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
    let mut last_program_status: Option<handlers::ProgramStatusKey> = None;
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
    // The boot pressure sample crosses the same cross-plugin measure chain
    // the live refresh does; let the loop dispatch it to the blocking worker
    // rather than parking the UI thread on an instance lock.
    core.context_pressure_pending = true;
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
    let (pressure_tx, mut pressure_rx) = channel::<ContextPressureReply>(CONTEXT_PRESSURE_CAPACITY);
    let pressure_in_flight = Arc::new(AtomicBool::new(false));
    // At most one completion universe computes at a time. A query needs a
    // synchronous `require` that can park on a busy instance lock, so
    // unbounded per-keystroke spawns would pile up blocked threads; the
    // single-in-flight guard coalesces a burst — the newest query wins once
    // the parked one returns (its result is dropped by the stale guard).
    let completion_in_flight = Arc::new(AtomicBool::new(false));
    let mut exit_code = 0_u32;
    let mut ticker = tokio::time::interval(TICK);
    let mut next_frame = tokio::time::Instant::now();
    let mut next_view_pull = std::time::Instant::now();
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
    let mut last_subagent_refresh_error: Option<String> = None;
    // Approval asks whose tool card has not been folded yet (the ask lane
    // can beat the session-event lane; retried after every bus event).
    let mut deferred: Vec<Ask> = Vec::new();
    if let Some(task) = &args.task
        && !task.trim().is_empty()
    {
        submit_prompt(&link, &mut core.model, task, false)?;
    }
    loop {
        if stop.load(Ordering::SeqCst) {
            exit_code = 0;
            break;
        }
        if crate::tui_view::close_if_session_mismatch(&core.model.tui_view, &link, &session_id) {
            dirty = true;
            next_frame = tokio::time::Instant::now();
        }
        if core.ide_refresh_pending {
            core.ide_refresh_pending = false;
            refresh_ide_state(&link, &mut core.model);
            dirty = true;
        }
        handlers::request_context_pressure(&link, &mut core, &pressure_in_flight, &pressure_tx);
        tokio::select! {
            pop = bus.recv() => {
                handlers::handle_bus_pop(&link, &mut core, pop, &mut deferred, &mut dirty);
            }
            Some(ask) = ask_rx.recv() => {
                handlers::handle_ask(&mut core, ask, &mut deferred, &mut dirty);
            }
            Some(event) = key_rx.recv() => {
                match key_handlers::handle_key_event(
                    context::KeyHandlerContext {
                        link,
                        core: &mut core,
                        terminal: &mut *terminal,
                        guard: &mut *guard,
                        alternate_screen: &mut alternate_screen,
                        palette: &mut palette,
                        provider: &mut provider,
                        model_name: &mut model_name,
                        effort: &mut effort,
                        session_id: &mut session_id,
                        presets: &presets,
                        cmd_tx: &cmd_tx,
                        worker_tx: &worker_tx,
                        deferred: &mut deferred,
                        next_frame: &mut next_frame,
                        dirty: &mut dirty,
                    },
                    event,
                )? {
                    key_handlers::KeyOutcome::Continue => {}
                    key_handlers::KeyOutcome::Exit(code) => {
                        exit_code = code;
                        break;
                    }
                }
            }
            Some(reply) = cmd_rx.recv() => {
                handlers::handle_command_reply(&link, &mut core, reply, &mut dirty);
            }
            Some(reply) = completion_rx.recv() => {
                handlers::handle_completion_reply(&mut core, reply, &mut dirty);
            }
            Some(batch) = history_rx.recv() => {
                handlers::handle_history_batch(&mut core, &batch, &mut dirty);
            }
            Some(report) = worker_rx.recv() => {
                handlers::handle_worker_report(&mut core, report, &session_id, &mut dirty);
            }
            Some(reply) = pressure_rx.recv() => {
                handlers::handle_context_pressure_reply(&mut core, &reply, &mut dirty);
            }
            _ = ticker.tick() => {
                handlers::handle_tick(context::TickContext {
                    link,
                    core: &mut core,
                    session_id: &session_id,
                    disabled_modules: &disabled_modules,
                    completion_in_flight: &completion_in_flight,
                    completion_tx: &completion_tx,
                    last_subagent_refresh_error: &mut last_subagent_refresh_error,
                    last_preview_refresh: &mut last_preview_refresh,
                    was_running: &mut was_running,
                    last_trim: &mut last_trim,
                    last_clock_bucket: &mut last_clock_bucket,
                    dirty: &mut dirty,
                });
            }
            () = tokio::time::sleep_until(next_frame), if dirty => {}
            else => break,
        }
        handlers::coalesce_after_select(context::CoalesceContext {
            link: &link,
            core: &mut core,
            bus,
            ask_rx,
            cmd_rx: &mut cmd_rx,
            worker_rx: &mut worker_rx,
            pressure_rx: &mut pressure_rx,
            worker_tx: &worker_tx,
            session_id: &session_id,
            deferred: &mut deferred,
            next_frame: &mut next_frame,
            worker_session: &mut worker_session,
            last_changes_seq: &mut last_changes_seq,
            active_follow: &mut active_follow,
            dirty: &mut dirty,
        });
        if crate::tui_view::is_active(&core.model.tui_view) {
            let now = std::time::Instant::now();
            if core.view_frame_due || now >= next_view_pull {
                core.view_frame_due = false;
                let size = terminal.size().unwrap_or(ratatui::layout::Size {
                    width: 80,
                    height: 24,
                });
                let now_ms = i64::try_from(
                    std::time::SystemTime::now()
                        .duration_since(std::time::UNIX_EPOCH)
                        .map_or(0, |duration| duration.as_millis()),
                )
                .unwrap_or(0);
                match crate::tui_view::pull_frame(
                    &core.model.tui_view,
                    &link,
                    size.width,
                    size.height,
                    now_ms,
                ) {
                    Ok(
                        crate::tui_view::FrameOutcome::Changed
                        | crate::tui_view::FrameOutcome::Inactive,
                    ) => {
                        dirty = true;
                    }
                    Ok(crate::tui_view::FrameOutcome::Unchanged) => {}
                    Err(message) => {
                        crate::tui_view::abort_active(&core.model.tui_view);
                        core.model.notice(
                            format!("View frame failed: {message}; closed the view."),
                            Level::Error,
                        );
                        dirty = true;
                    }
                }
                next_view_pull = now + crate::tui_view::FRAME_INTERVAL;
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
        let spacing = handlers::render_frame(
            terminal,
            &mut core,
            &palette,
            color,
            &mut last_running_phase,
            &mut last_progress_active,
            &mut last_program_status,
            program_status_supported,
        )?;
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
