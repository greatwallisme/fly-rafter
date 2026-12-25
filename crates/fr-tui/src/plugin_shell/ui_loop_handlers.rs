use super::ui_loop_context::{CoalesceContext, TickContext};
use super::{
    Ask, BusEvent, CommandReply, CompletionReply, ContextPressureReply, HistoryImport, HostLink,
    InFlightGuard, UiCore, WorkerReport, WorkerRequest, apply_worker_reply, completion_hints,
    completion_items, fold_bus_pop, frame_spacing, open_subagent_preview, poll_terminal,
    refresh_subagent_tree, submit_prompt, sync_terminal_resize, take_open_url_failures,
    trim_allocator, writeln_stderr,
};
use crate::bus::Pop;
use crate::env::ColorMode;
use crate::model::Level;
use crate::theme::Palette;
use crate::ui;
use std::io::Write as _;
use std::sync::Arc;
use std::sync::atomic::AtomicBool;
use std::sync::atomic::Ordering;
use std::time::Duration;
use tokio::sync::mpsc::Sender;

/// Folds one bus pop into the UI core and marks the frame dirty.
pub(super) fn handle_bus_pop(
    link: &HostLink,
    core: &mut UiCore,
    pop: Pop<BusEvent>,
    deferred: &mut Vec<Ask>,
    dirty: &mut bool,
) {
    fold_bus_pop(link, core, pop, deferred);
    *dirty = true;
}

/// Applies one ask-lane request, deferring it when its tool card has not landed.
pub(super) fn handle_ask(core: &mut UiCore, ask: Ask, deferred: &mut Vec<Ask>, dirty: &mut bool) {
    if let Some(pending) = core.try_apply_ask(ask) {
        deferred.push(pending);
    }
    *dirty = true;
}

/// Applies one command-service reply and submits an unknown `/name` as text.
pub(super) fn handle_command_reply(
    link: &HostLink,
    core: &mut UiCore,
    reply: CommandReply,
    dirty: &mut bool,
) {
    // An unknown `/name` is plain text (the dsh enter decision
    // table): send it so the pre-step gesture can claim it. A
    // refused send keeps the draft visible.
    if let Some(line) = core.apply_command_reply(reply)
        && let Err(message) = submit_prompt(link, &mut core.model, &line, true)
    {
        core.model.notice(message, Level::Error);
    }
    *dirty = true;
}

/// Applies one completion-worker reply.
pub(super) fn handle_completion_reply(core: &mut UiCore, reply: CompletionReply, dirty: &mut bool) {
    let now = i64::try_from(
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |duration| duration.as_millis()),
    )
    .unwrap_or(0);
    core.apply_completion_reply(reply, now);
    *dirty = true;
}

/// Imports one history batch when it belongs to the current cwd.
pub(super) fn handle_history_batch(core: &mut UiCore, batch: &HistoryImport, dirty: &mut bool) {
    if core.model.cwd == batch.cwd {
        crate::history::import_prompts(&mut core.model, &batch.session, &batch.prompts);
        *dirty = true;
    }
}

/// Applies one aux-worker reply when it belongs to the current session.
pub(super) fn handle_worker_report(
    core: &mut UiCore,
    report: WorkerReport,
    session_id: &str,
    dirty: &mut bool,
) {
    if report.session == session_id {
        apply_worker_reply(&mut core.model, report.reply);
        *dirty = true;
    }
}

/// Applies one background context-pressure sample when it still belongs to
/// the current session.
pub fn handle_context_pressure_reply(
    core: &mut UiCore,
    reply: &ContextPressureReply,
    dirty: &mut bool,
) {
    if reply.session == core.model.session_id {
        crate::context_pressure::apply_context_pressure(&mut core.model, reply.update);
        *dirty = true;
    }
}

/// Starts one background context-pressure measurement when an input event
/// marked it pending and no earlier measurement is still in flight.
///
/// The token-meter measurement performs synchronous cross-plugin requires
/// (session-persistence, llm, attachments) whose instance locks can be held
/// across a long tool or approval wait; measuring on the UI thread would
/// park it and stop it consuming `ask_rx`. The blocking read therefore runs
/// on a `spawn_blocking` worker and only the reply is folded on the UI
/// thread; changes that land while a measurement is in flight collapse into
/// one follow-up run.
pub fn request_context_pressure(
    link: &HostLink,
    core: &mut UiCore,
    pressure_in_flight: &Arc<AtomicBool>,
    pressure_tx: &Sender<ContextPressureReply>,
) {
    if !core.context_pressure_pending || pressure_in_flight.load(Ordering::SeqCst) {
        return;
    }
    let session = core.model.session_id.clone();
    core.context_pressure_pending = false;
    pressure_in_flight.store(true, Ordering::SeqCst);
    let link = *link;
    let tx = pressure_tx.clone();
    let in_flight = Arc::clone(pressure_in_flight);
    tokio::task::spawn_blocking(move || {
        let _clear = InFlightGuard(move || {
            in_flight.store(false, Ordering::SeqCst);
        });
        let update = crate::context_pressure::fetch_context_pressure_update(&link, &session);
        let reply = ContextPressureReply { session, update };
        if tx.blocking_send(reply).is_err() {
            let _ = writeln_stderr(
                "fr: tui: the context pressure reply lane is closed; dropping one result",
            );
        }
    });
}

/// Handles one ticker tick: completion, terminal, subagent, refresh, and
/// allocator cadence.
#[expect(
    clippy::too_many_lines,
    reason = "the tick arm owns the UI's periodic maintenance cadence"
)]
pub(super) fn handle_tick(ctx: TickContext<'_>) {
    let TickContext {
        link,
        core,
        session_id,
        disabled_modules,
        completion_in_flight,
        completion_tx,
        last_subagent_refresh_error,
        last_preview_refresh,
        was_running,
        last_trim,
        last_clock_bucket,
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
        let session = session_id.to_owned();
        let query_cwd = core.model.cwd.clone();
        let in_flight = Arc::clone(completion_in_flight);
        let mut hints = completion_hints(&core.model);
        hints.disabled_modules = Some(Arc::clone(disabled_modules));
        tokio::task::spawn_blocking(move || {
            let _clear = InFlightGuard(move || {
                in_flight.store(false, Ordering::SeqCst);
            });
            let (items, diagnostic) = completion_items(&link, &session, &query_cwd, &query, &hints);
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
        *dirty = true;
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
            Ok(true) => *dirty = true,
            Ok(false) => {}
            Err(message) => {
                core.model.notice(message, Level::Error);
                core.model.terminal = None;
                *dirty = true;
            }
        }
        sync_terminal_resize(&link, &mut core.model);
    }
    let tree_wanted = core.model.subagent_panel || !core.model.running_delegations().is_empty();
    // Child lifecycle, session/status edges and explicit subagent start/end
    // events mark the tree dirty; idle ticks do no catalog reads.
    if tree_wanted && core.subagent_tree_dirty {
        core.subagent_tree_dirty = false;
        match refresh_subagent_tree(&link, &mut core.model) {
            Ok(true) => {
                *dirty = true;
                *last_subagent_refresh_error = None;
            }
            Ok(false) => *last_subagent_refresh_error = None,
            Err(message) => {
                if last_subagent_refresh_error.as_deref() != Some(message.as_str()) {
                    core.model
                        .notice(format!("Subagent refresh failed: {message}"), Level::Error);
                    *last_subagent_refresh_error = Some(message);
                    *dirty = true;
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
        *last_preview_refresh = std::time::Instant::now();
        if open_subagent_preview(&link, &mut core.model, &target).is_ok() {
            *dirty = true;
        }
    }
    if blocks_changed {
        *dirty = true;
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
    if (*was_running && !running) || last_trim.elapsed() >= std::time::Duration::from_secs(2) {
        trim_allocator();
        *last_trim = std::time::Instant::now();
    }
    *was_running = running;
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
        if core.model.completion.is_some() || *last_clock_bucket != Some(bucket) {
            *last_clock_bucket = Some(bucket);
            *dirty = true;
        }
    }
}

/// The visible program-status key (state, blocked kind, message) tracked to
/// emit OSC 7501 transitions without repeated writes.
pub(super) type ProgramStatusKey = (
    crate::env::ProgramStatusState,
    Option<&'static str>,
    Option<String>,
);

/// Computes the OSC 7501 program status visible in the current model.
pub(super) fn desired_program_status(model: &crate::model::Model) -> ProgramStatusKey {
    use crate::env::ProgramStatusState;
    if let Some(question) = &model.question {
        let header = question
            .questions
            .get(question.page)
            .or_else(|| question.questions.first())
            .and_then(|view| view.header.as_deref())
            .and_then(|header| header.lines().next())
            .map(str::trim)
            .filter(|header| !header.is_empty());
        // Never report question bodies/user content to the terminal: only
        // the short dialog header, matching pi's dialog-title rule.
        return (
            ProgramStatusState::Blocked,
            Some("question"),
            Some(header.map_or_else(|| "Question".to_owned(), str::to_owned)),
        );
    }
    if let Some(approval) = &model.approval {
        return (
            ProgramStatusState::Blocked,
            Some("permission"),
            Some(format!("Approve {} ({})", approval.tool, approval.kind)),
        );
    }
    if model.secret_prompt.is_some() {
        return (
            ProgramStatusState::Blocked,
            Some("auth"),
            Some("Enter credential".to_owned()),
        );
    }
    if model.compacting {
        return (
            ProgramStatusState::Working,
            None,
            Some("Compacting".to_owned()),
        );
    }
    if model.running {
        return (
            ProgramStatusState::Working,
            None,
            Some("Working".to_owned()),
        );
    }
    match model.program_outcome {
        Some(ProgramStatusState::Done) => (ProgramStatusState::Done, None, None),
        Some(ProgramStatusState::Error) => (
            ProgramStatusState::Error,
            None,
            model
                .failure
                .as_deref()
                .and_then(|message| message.lines().next())
                .map(|line| line.chars().take(120).collect()),
        ),
        _ => (ProgramStatusState::Idle, None, None),
    }
}

/// Draws one frame under the sync-output bracket and returns the next frame
/// spacing.
#[expect(
    clippy::too_many_arguments,
    reason = "the frame renderer owns terminal, core, palette, color and transition trackers"
)]
pub(super) fn render_frame(
    terminal: &mut ratatui::Terminal<
        ratatui::backend::CrosstermBackend<std::io::BufWriter<std::fs::File>>,
    >,
    core: &mut UiCore,
    palette: &Palette,
    color: ColorMode,
    last_running_phase: &mut bool,
    last_progress_active: &mut bool,
    last_program_status: &mut Option<ProgramStatusKey>,
    program_status_supported: bool,
) -> Result<Duration, String> {
    let now_ms = || {
        i64::try_from(
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map_or(0, |duration| duration.as_millis()),
        )
        .unwrap_or(0)
    };
    let draw_started = std::time::Instant::now();
    let drawn = (|| -> std::io::Result<()> {
        // The TUI renders to the stderr TTY handle (stdout stays data-only).
        // Bracket that same backend writer so the sync markers land on the
        // terminal and never contaminate the stdout stream.
        let running_phase = core.model.running;
        let progress_active = running_phase || core.model.compacting;
        let writer = terminal.backend_mut().writer_mut();
        writer.write_all(crate::sync_output::BEGIN)?;
        if running_phase != *last_running_phase
            && let Some(sequence) =
                crate::env::osc133_transition(*last_running_phase, running_phase)
        {
            writer.write_all(sequence.as_bytes())?;
        }
        if progress_active != *last_progress_active {
            writer.write_all(crate::env::progress_sequence(progress_active).as_bytes())?;
        }
        if program_status_supported {
            let status = desired_program_status(&core.model);
            let repaint = core.model.force_program_status_repaint;
            if repaint || last_program_status.as_ref() != Some(&status) {
                let sequence =
                    crate::env::program_status_sequence(status.0, status.1, status.2.as_deref());
                writer.write_all(sequence.as_bytes())?;
                *last_program_status = Some(status);
            }
            core.model.force_program_status_repaint = false;
        }
        writer.flush()?;
        *last_running_phase = running_phase;
        *last_progress_active = progress_active;
        let draw_result = terminal
            .draw(|frame| ui::draw(frame, &mut core.model, palette, color, now_ms()))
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
    Ok(frame_spacing(draw_started.elapsed()))
}

/// Coalesces the burst a select wake-up left queued and syncs the aux-worker
/// session/follow/changes state.
pub(super) fn coalesce_after_select(ctx: CoalesceContext<'_>) {
    let CoalesceContext {
        link,
        core,
        bus,
        ask_rx,
        cmd_rx,
        worker_rx,
        pressure_rx,
        worker_tx,
        session_id,
        deferred,
        next_frame,
        worker_session,
        last_changes_seq,
        active_follow,
        dirty,
    } = ctx;
    // Coalesce the burst a select wake-up may have left queued: a
    // token stream costs one frame per budget, not one per chunk.
    while let Some(pop) = bus.try_pop() {
        let continue_folding = fold_bus_pop(link, core, pop, deferred);
        *dirty = true;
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
        *next_frame = tokio::time::Instant::now();
        *dirty = true;
    }
    while let Ok(reply) = cmd_rx.try_recv() {
        *next_frame = tokio::time::Instant::now();
        if let Some(line) = core.apply_command_reply(reply)
            && let Err(message) = submit_prompt(link, &mut core.model, &line, true)
        {
            core.model.notice(message, Level::Error);
        }
        *dirty = true;
    }
    while let Ok(report) = worker_rx.try_recv() {
        if report.session == session_id {
            apply_worker_reply(&mut core.model, report.reply);
            *dirty = true;
        }
    }
    while let Ok(reply) = pressure_rx.try_recv() {
        handle_context_pressure_reply(core, &reply, dirty);
    }
    for message in take_open_url_failures() {
        core.model.notice(message, Level::Error);
        *dirty = true;
    }
    if worker_session.as_str() != session_id
        && worker_tx
            .try_send(WorkerRequest::SetSession(session_id.to_owned()))
            .is_ok()
    {
        session_id.clone_into(worker_session);
        *last_changes_seq = None;
    }
    let worker_session_synced = worker_session.as_str() == session_id;
    let current_follow = core
        .model
        .job_output
        .as_ref()
        .map(|preview| preview.id.clone());
    if *active_follow != current_follow {
        if active_follow.is_some() && current_follow.is_none() {
            let _ = worker_tx.try_send(WorkerRequest::StopFollow);
        }
        *active_follow = current_follow;
    }
    if worker_session_synced && core.schedule_refresh_pending {
        core.schedule_refresh_pending = false;
        let _ = worker_tx.try_send(WorkerRequest::RefreshSchedule);
    }
    if worker_session_synced {
        if core.changes_refresh_pending {
            core.changes_refresh_pending = false;
            if let Some(marker) = core.model.changes {
                *last_changes_seq = Some(marker.seq);
                let _ = worker_tx.try_send(WorkerRequest::ChangesFor(marker.seq));
            } else {
                *last_changes_seq = None;
            }
        } else if let Some(marker) = core.model.changes {
            if *last_changes_seq != Some(marker.seq) {
                *last_changes_seq = Some(marker.seq);
                let _ = worker_tx.try_send(WorkerRequest::ChangesFor(marker.seq));
            }
        } else {
            *last_changes_seq = None;
        }
    }
}
