use super::{
    DriveEnd, Faces, ModelSelection, Observer, RunOutcome, RunnerDeps, Sinks, agent_settled,
    children_progressing, create_driver, decode_read, encode, goal_armed, observe, project_event,
    read_total, require, resolve_agent, summarize,
};
use crate::adopt::assert_adoptable;
use crate::help_text_v4::HEADLESS_HELP_V4;
use crate::json_stream::JsonProjection;
use crate::json_stream::JsonSink;
use crate::json_stream::bound_json_line;
use crate::reasoning::ReasoningStream;
use crate::startup::StartupOutcome;
use crate::startup::StartupValues;
use crate::startup::parse;
use fr_agent_loop::phase::AgentStatus;
use fr_wire::event::TurnEndReason;
use fr_wire::event::TurnEndReasonKind;
use fr_wire::services::session_persistence as persistence;
use fr_wire::services::{agent, approval, permission_presets, sandbox_policy};
use std::io::Write as _;
use std::sync::atomic::AtomicBool;
use std::sync::atomic::Ordering;

/// The exit request event (the 退出轨 ruling; the host's watcher listens
/// for exactly this name — the fr crate owns the listening side, so the
/// name is pinned here and in the host's own face pin).
pub const EXIT_EVENT: &str = "headless/exit";

/// The settle loop's re-probe interval when its fence probes are false but
/// no bus event is due. The probes are cross-plugin reads; re-running them
/// in a tight loop pegs a core forever (the positive `idle` gate can stay
/// false across a status vocabulary change or a malformed reply), so a
/// false gate parks for this interval and re-probes.
pub(super) const SETTLE_BACKOFF: std::time::Duration = std::time::Duration::from_millis(25);

/// The total budget one settlement-probe read retries a non-teardown
/// failure before the run reports it. The probe rides a live bus where the
/// loop itself is still being woken by events, so a transient busy reply
/// there is a hiccup, not a run failure; a persistent refusal still fails
/// the run once the budget runs out.
pub(super) const SETTLE_PROBE_BUDGET: std::time::Duration = std::time::Duration::from_secs(2);

/// How long the settle loop waits on an armed active goal whose driver has
/// produced no bus event before treating the composition as driver-less.
pub(super) const GOAL_SETTLE_BUDGET: std::time::Duration = std::time::Duration::from_secs(2);

/// Requests the process exit through the exit event (the plugin-to-host
/// push face). A failed emit means the bus is already gone (the host is
/// tearing down or dead), so direct exit is the fail-closed fallback —
/// never a silent hang. When the process still runs (the bus died while
/// the host is alive, e.g. an unrelated slot's teardown broadcast), the
/// fallback asks the OS to flush stdout first: the JSON contract's last
/// `final` frame must reach the consumer before the process leaves
/// (foundation.md item 9 — the spec line "插件不直接退出进程" governs the
/// normal path; this arm only runs when the host exit channel is gone).
pub(super) fn request_exit(deps: &RunnerDeps, code: u32) {
    let payload = serde_json::json!({ "code": code }).to_string();
    if deps.outbound.emit(EXIT_EVENT, payload.as_bytes()).is_err() {
        // Best-effort flush of the output faces before the raw exit: the
        // accumulated stdout (the final frame) must not be lost to the
        // exit. Errors are swallowed because there is no channel left to
        // report them through. A sticky stdout failure escalates the code
        // here too — the failed-emit arm is the exit owner when the bus is
        // gone, and "final 写失败必须影响退出码" holds on both exit paths
        // (gate finding incomplete-fix-exit-mapping).
        let _ = std::io::stdout().lock().flush();
        let escalated = stdout_failed_flag().load(Ordering::Acquire);
        if escalated {
            eprintln!(
                "fr: stdout write failed (the consumer closed the pipe); \
                 the run's final output was not delivered — exiting 74"
            );
            std::process::exit(74);
        }
        std::process::exit(code.cast_signed());
    }
}

/// The process-wide sticky stdout-failure flag (the shared `Arc` the
/// process-face sink holds and `request_exit`'s fallback consults).
pub(super) fn stdout_failed_flag() -> &'static AtomicBool {
    static FLAG: AtomicBool = AtomicBool::new(false);
    &FLAG
}

/// Runs one startup row to completion: the runner-level task resolution,
/// the session resolution, the run interval, and the output faces.
/// Returns the process exit code, or the failure message the dsh `fail`
/// twin reports.
#[expect(
    clippy::too_many_lines,
    reason = "the body is the dsh run() flow one arm per face; splitting it would hide the dsh order"
)]
pub(super) fn run_values<O: JsonSink + Clone, E: JsonSink>(
    deps: &RunnerDeps,
    values: &StartupValues,
    selection: &ModelSelection,
    read_stdin: impl FnOnce() -> Result<String, String>,
    io: &mut Faces<O, E>,
) -> Result<DriveEnd, String> {
    let Faces { out, err } = io;
    // The answer face for the default mode: cloned before the projection
    // can consume the stdout face, so both faces reach the same stream
    // (the capture sinks share the buffer; the stdio unit is stateless).
    let mut answer_face = out.clone();
    // A cordis-style overlay could set the row directly and bypass the
    // CLI trim check, so the same public setting must fail here rather
    // than become a blank identity.
    if values
        .session_id
        .as_ref()
        .is_some_and(|session_id| session_id.trim().is_empty())
    {
        return Err("headless-runner: sessionId must not be blank".to_owned());
    }
    preflight_permission_flags(deps, values)?;
    let task = match values.task.as_deref() {
        // The bare `-` defers to stdin (the dsh run face); None is the
        // omitted argument.
        Some("-") | None => read_stdin()?,
        Some(task) => task.to_owned(),
    };
    if task.trim().is_empty() {
        return Err("a task is required, for example: fr headless \"run the tests\"".to_owned());
    }
    let cwd = match std::env::current_dir() {
        Ok(dir) => dir.to_string_lossy().into_owned(),
        Err(error) => return Err(format!("working directory resolve failed: {error}")),
    };
    let session_id = values
        .session_id
        .clone()
        .unwrap_or_else(|| format!("session-{}", uuid::Uuid::new_v4()));
    match &values.session_id {
        None => create_driver(deps, &session_id, &cwd, selection)?,
        Some(requested) => {
            if requested != &session_id {
                return Err("session identity resolution diverged".to_owned());
            }
            resolve_agent(deps, requested, selection, &cwd)?;
        }
    }
    // The first `whenIdle`: a fresh or resumed driver starts idle, so
    // this returns immediately (the dsh pre-followup await).
    let mut observer = Observer::default();
    let mut sinks = Sinks {
        projection: None,
        reasoning: None,
    };
    if !observer.wait_turn_cycle(deps, &session_id, false, &mut sinks, err) {
        return Ok(DriveEnd::Shutdown);
    }
    if values.session_id.is_some() {
        // The resume-time check read a snapshot; an overlay could still
        // have appended a preset selection between it and the interval
        // this run now owns, so re-read the log before submitting the
        // task (the dsh order).
        let recheck = observe(deps, &session_id)?;
        assert_adoptable(&recheck.header, &recheck.events, &session_id, &cwd)?;
    }
    apply_permission_flags(deps, values, &session_id)?;
    let first_seq = read_total(deps, &session_id)?;
    // The JSON projection advances in log order from the run's first seq;
    // default mode projects nothing live (the final answer comes from the
    // summary).
    observer.next_seq = values.json.then_some(first_seq);
    if values.json {
        sinks.projection = Some(JsonProjection::new(out, &session_id, &cwd));
    } else {
        sinks.reasoning = Some(ReasoningStream::new());
    }
    // The run interval, with the reasoning stop as its twin finally.
    let activity: Result<Option<DriveEnd>, String> = (|| {
        let message = serde_json::json!({
            "sessionId": session_id,
            "message": {
                "role": "user",
                "id": uuid::Uuid::new_v4().to_string(),
                "content": [{ "type": "text", "text": task }],
                "source": { "kind": "user" },
            },
        });
        let payload = encode(&message, "followup")?;
        require(deps, agent::SERVICE_NAME, agent::METHOD_FOLLOWUP, &payload)?;
        let mut first = true;
        // The fence probes' positive-capability latches: once a probe
        // service answered anything, its transient errors hold the wait
        // instead of reading as "settled" (the closing-message race).
        let mut agent_query_present = false;
        let mut children_probe_present = false;
        let mut goal_wait_started: Option<std::time::Instant> = None;
        let mut goal_probe_present = false;
        loop {
            if !observer.wait_turn_cycle(deps, &session_id, first, &mut sinks, err) {
                return Ok(Some(DriveEnd::Shutdown));
            }
            first = false;
            // Child settlement can wake the parent before the child wait
            // observes it (dsh `subagents?.waitForChildren`): the loop
            // leaves only when no descendant is progressing and the
            // parent stayed idle with an unchanged seq.
            let Some(idle_seq) = read_total_or_shutdown(deps, &session_id)? else {
                return Ok(Some(DriveEnd::Shutdown));
            };
            let unchanged = if !children_progressing(deps, &session_id, &mut children_probe_present)
                && observer.status == Some(AgentStatus::Idle)
                && agent_settled(deps, &session_id, &mut agent_query_present)
            {
                let Some(total) = read_total_or_shutdown(deps, &session_id)? else {
                    return Ok(Some(DriveEnd::Shutdown));
                };
                total == idle_seq
            } else {
                // The probes said "not settled" but no bus event is due:
                // park briefly so a persistent false gate re-probes at the
                // backoff rate instead of spinning the thread. A delivery
                // is absorbed (never dropped), a closed bus returns `None`
                // (the teardown quiet return).
                match deps.bus.pop_wait_timeout(SETTLE_BACKOFF) {
                    Some(event) => observer.absorb(event, &session_id, &mut sinks, err),
                    None if deps.bus.is_closed() => return Ok(Some(DriveEnd::Shutdown)),
                    None => {}
                }
                false
            };
            if unchanged {
                // An armed active goal is pending work: the goal-round
                // driver reacts to the idle edge on its own worker thread,
                // so the runner parks briefly and re-probes instead of
                // declaring the run complete before that round is queued
                // (dsh's synchronous listener ordering has no such gap).
                // Bounded so a composition without the driver still ends.
                if goal_armed(deps, &session_id, &mut goal_probe_present) {
                    if goal_wait_started.is_none() {
                        goal_wait_started = Some(std::time::Instant::now());
                    }
                    if goal_wait_started.is_some_and(|start| start.elapsed() >= GOAL_SETTLE_BUDGET)
                    {
                        err.write(
                            "fr: headless: the session goal is still armed after waiting for \
                             its continuation; ending the run without completing the goal\n",
                        );
                        break;
                    }
                    match deps.bus.pop_wait_timeout(SETTLE_BACKOFF) {
                        Some(event) => {
                            observer.absorb(event, &session_id, &mut sinks, err);
                            goal_wait_started = None;
                            continue;
                        }
                        None if deps.bus.is_closed() => {
                            return Ok(Some(DriveEnd::Shutdown));
                        }
                        None => continue,
                    }
                }
                break;
            }
            goal_wait_started = None;
        }
        Ok(None)
    })();
    // The inner finally: terminate an unterminated reasoning line.
    if let Some(reasoning) = sinks.reasoning.as_mut() {
        reasoning.close(err);
    }
    if activity? == Some(DriveEnd::Shutdown) {
        return Ok(DriveEnd::Shutdown);
    }
    let collected = flush_and_collect(deps, &mut observer, &mut sinks, err, &session_id, first_seq);
    let result = match collected {
        Ok(None) => Ok(DriveEnd::Shutdown),
        Ok(Some(outcome)) => {
            // Take the projection out so the answer write and the
            // terminal frame share the stdout face without overlapping
            // borrows; the json arm disposes before the drop.
            let projection = sinks.projection.take();
            if values.json {
                let Some(mut projection) = projection else {
                    return Err("the json projection is not installed".to_owned());
                };
                projection.finish(&outcome.text);
                projection.dispose();
            } else {
                JsonSink::write(&mut answer_face, &(outcome.text.clone() + "\n"));
            }
            if let Some(TurnEndReason::Known(TurnEndReasonKind::Error { error })) = &outcome.reason
            {
                JsonSink::write(err, &format!("fr: {}: {}\n", error.code, error.message));
            }
            let code = match &outcome.reason {
                Some(TurnEndReason::Known(TurnEndReasonKind::Completed)) => 0,
                _ => 1,
            };
            Ok(DriveEnd::Code(code))
        }
        Err(message) => Err(message),
    };
    // The outer finally (the throw paths): the projection stops observing.
    if let Some(mut projection) = sinks.projection.take() {
        projection.dispose();
    }
    result
}

/// The dsh missing-service errors for the optional flag providers.
const PERMISSION_PRESETS_REQUIRED: &str =
    "headless --permission-mode requires the permissionPresets service";
const APPROVAL_REQUIRED: &str = "headless --approval-policy requires the approval service";

/// Validates the permission options before the task is read (the dsh
/// headless runner order): `--permission-mode` resolves through the
/// permission-presets service, so an unknown preset fails before stdin is
/// consumed or an Agent is created; `--add-dir` checks that the
/// `sandbox-policy` row's configured `additional_writable_roots` contains
/// every requested directory (the dsh overlay check; the configured roots
/// are process-wide, so subagent child sessions inherit them). The three
/// provider services are optional descriptor capabilities (ABI v11), so a
/// missing provider surfaces here as the dsh runtime error instead of
/// blocking plugin activation.
fn preflight_permission_flags(deps: &RunnerDeps, values: &StartupValues) -> Result<(), String> {
    if let Some(name) = &values.permission_mode {
        let payload = encode(&serde_json::json!({ "name": name }), "permission resolve")?;
        match require(
            deps,
            permission_presets::SERVICE_NAME,
            permission_presets::METHOD_RESOLVE,
            &payload,
        ) {
            Ok(_) => {}
            Err(error) if fr_wire::outbound::is_inactive_dependency(&error) => {
                return Err(PERMISSION_PRESETS_REQUIRED.to_owned());
            }
            Err(error) => return Err(error),
        }
    }
    if values.approval_policy.is_some() {
        // Presence probe only: dsh checks `ctx.get('approval') === undefined`,
        // so any non-inactive answer (including application errors) means the
        // service exists and execution continues to the later override read.
        if let Err(error) = require(
            deps,
            approval::SERVICE_NAME,
            approval::METHOD_DESCRIBE,
            b"{}",
        ) && fr_wire::outbound::is_inactive_dependency(&error)
        {
            return Err(APPROVAL_REQUIRED.to_owned());
        }
    }
    if let Some(roots) = &values.additional_writable_roots
        && !roots.is_empty()
    {
        ensure_configured_writable_roots(deps, roots)?;
    }
    Ok(())
}

/// The dsh overlay refusal when a requested `--add-dir` root is not in the
/// sandbox-policy row's configured `additionalWritableRoots`.
const ADD_DIR_CONFIG_MISSING: &str = "headless --add-dir requires the sandbox-policy row to include headlessStartup.additionalWritableRoots; check the profile overlays";

/// Verifies every requested `--add-dir` directory is present in the
/// deployment's configured writable roots (the dsh runner's direct check of
/// the resolved sandbox policy, before any model work).
fn ensure_configured_writable_roots(deps: &RunnerDeps, roots: &[String]) -> Result<(), String> {
    let reply = match require(
        deps,
        sandbox_policy::SERVICE_NAME,
        sandbox_policy::METHOD_RESOLVE,
        b"{}",
    ) {
        Ok(reply) => reply,
        Err(error) if fr_wire::outbound::is_inactive_dependency(&error) => {
            return Err(ADD_DIR_CONFIG_MISSING.to_owned());
        }
        Err(error) => return Err(error),
    };
    let policy: serde_json::Value = serde_json::from_slice(&reply)
        .map_err(|error| format!("sandbox-policy resolve reply decode: {error}"))?;
    let Some(object) = policy.as_object() else {
        return Err("sandbox-policy resolve reply must be a JSON object".to_owned());
    };
    let configured: Vec<&str> = match object.get("additional_writable_roots") {
        None | Some(serde_json::Value::Null) => Vec::new(),
        Some(serde_json::Value::Array(rows)) => {
            let mut roots = Vec::with_capacity(rows.len());
            for row in rows {
                let Some(root) = row.as_str() else {
                    return Err(
                        "sandbox-policy resolve reply additional_writable_roots must be an array of strings"
                            .to_owned(),
                    );
                };
                roots.push(root);
            }
            roots
        }
        Some(_) => {
            return Err(
                "sandbox-policy resolve reply additional_writable_roots must be an array of strings"
                    .to_owned(),
            );
        }
    };
    if roots
        .iter()
        .any(|root| !configured.iter().any(|candidate| candidate == root))
    {
        return Err(ADD_DIR_CONFIG_MISSING.to_owned());
    }
    Ok(())
}

/// Applies the permission options after the Agent is created/adopted and
/// idle, before the run interval starts (the dsh order): `--permission-mode`
/// writes the durable preset through the permission-presets service, and
/// `--approval-policy` appends `approval/policy` without a user notice
/// only when the session override differs. `--add-dir` was already applied
/// at config compile time through the sandbox-policy row's
/// `additional-writable-roots` and validated in
/// [`preflight_permission_flags`].
fn apply_permission_flags(
    deps: &RunnerDeps,
    values: &StartupValues,
    session_id: &str,
) -> Result<(), String> {
    if let Some(name) = &values.permission_mode {
        let payload = encode(
            &serde_json::json!({ "session": session_id, "name": name }),
            "permission set",
        )?;
        if let Err(error) = require(
            deps,
            permission_presets::SERVICE_NAME,
            permission_presets::METHOD_SET,
            &payload,
        ) {
            if fr_wire::outbound::is_inactive_dependency(&error) {
                return Err(PERMISSION_PRESETS_REQUIRED.to_owned());
            }
            return Err(error);
        }
    }
    if let Some(policy) = &values.approval_policy {
        let payload = encode(
            &serde_json::json!({ "session_id": session_id }),
            "approval override",
        )?;
        let reply = match require(
            deps,
            approval::SERVICE_NAME,
            approval::METHOD_OVERRIDE_OF,
            &payload,
        ) {
            Ok(reply) => reply,
            Err(error) if fr_wire::outbound::is_inactive_dependency(&error) => {
                return Err(APPROVAL_REQUIRED.to_owned());
            }
            Err(error) => return Err(error),
        };
        let current = serde_json::from_slice::<serde_json::Value>(&reply)
            .map_err(|error| format!("approval override reply decode: {error}"))?
            .get("policy")
            .and_then(serde_json::Value::as_str)
            .map(str::to_owned);
        if current.as_deref() != Some(policy.as_str()) {
            let payload = encode(
                &serde_json::json!({
                    "id": session_id,
                    "type": "approval/policy",
                    "data": { "policy": policy },
                }),
                "approval policy append",
            )?;
            require(
                deps,
                persistence::SERVICE_NAME,
                persistence::METHOD_SESSION_APPEND,
                &payload,
            )?;
        }
    }
    Ok(())
}

/// A collection-step failure after the turn settled is the dsh quiet
/// return when the composition is tearing down; with the bus live it is a
/// real failure.
///
/// A quiet swallow must stay observable: the bus closes on ANY teardown
/// (including an unrelated slot's failure), so a genuine persistence
/// error — session not in the store, disk full, corrupt log — arriving in
/// that window would otherwise vanish with a host-mapped exit code and
/// the operator could not tell "clean shutdown" from "data loss"
/// (foundation.md item 10). The swallowed message goes to stderr as one
/// line; the exit path stays the host's.
pub(super) fn shutdown_or_error<E: JsonSink>(
    deps: &RunnerDeps,
    err: &mut E,
    message: String,
) -> Result<Option<RunOutcome>, String> {
    if is_teardown_failure(deps, &message) {
        // A benign teardown failure (provider gone / activation tearing
        // down — the routine Ctrl-C interrupt shape) stays silent: every
        // interrupted run would otherwise log a data-loss-shaped line
        // (gate finding error-reporting-noise). Any OTHER message swallowed
        // in the window — the real persistence failure item 10 targets —
        // leaves the stderr trace the operator needs.
        let benign = message.contains("provider_gone") || message.contains("tearing down");
        if !benign {
            err.write(&format!("fr: swallowed during teardown: {message}\n"));
        }
        Ok(None)
    } else {
        Err(message)
    }
}

/// One settlement-probe log read, routed like [`shutdown_or_error`]: a
/// require failure during teardown is the quiet shutdown rather than a
/// failed run. The settle loop used to propagate with `?`, so a require
/// that failed inside the exit window turned a supervisor's stop request
/// into `fr: <message>` plus exit 1 racing the host's mapped exit code.
///
/// A failure that is NOT teardown is retried at the settle backoff rate
/// until [`SETTLE_PROBE_BUDGET`] runs out. The probe is a cross-plugin
/// `require` issued from the settle loop, where the bus is demonstrably
/// live (the loop's own `pop_wait_timeout` keeps answering) — a single busy
/// or transiently failing reply there used to propagate, turning an already
/// completed turn into "run failed" and dropping the final frame. Only a
/// failure that persists past the budget is a real run failure.
pub(super) fn read_total_or_shutdown(
    deps: &RunnerDeps,
    session_id: &str,
) -> Result<Option<u64>, String> {
    let deadline = std::time::Instant::now() + SETTLE_PROBE_BUDGET;
    loop {
        match read_total(deps, session_id) {
            Ok(total) => return Ok(Some(total)),
            Err(message) if is_teardown_failure(deps, &message) => return Ok(None),
            Err(message) => {
                if std::time::Instant::now() >= deadline {
                    return Err(message);
                }
                // A delivery is absorbed (never dropped): the wakeup that
                // ends the backoff belongs to the observer, so this probe
                // takes a plain sleep and re-reads.
                let _outcome = fr_timeout::WaitToken::new().wait_for(SETTLE_BACKOFF);
            }
        }
    }
}

/// Whether a require failure happened inside the host's teardown window.
///
/// The bus's own closed flag is not enough: during retire the kernel
/// uninstalls consumed services (failing their requires with the
/// `provider_gone` wire pair, "activation is tearing down") before the
/// headless shell calls `bus.close()`, so a read failing in that interval
/// still reads as a live-bus error. Both signals count as teardown — the
/// closed bus, or the kernel's own teardown detail.
pub(super) fn is_teardown_failure(deps: &RunnerDeps, message: &str) -> bool {
    deps.bus.is_closed() || message.contains("provider_gone") || message.contains("tearing down")
}

/// The post-quiescence collection face: durability, the ordered projection
/// replay, the uncured-failure throw, and the summary. The answer output
/// and the sink disposal stay with the caller (the dsh face order: finish,
/// then the error line, then the outer finally).
pub(super) fn flush_and_collect<O: JsonSink, E: JsonSink>(
    deps: &RunnerDeps,
    observer: &mut Observer,
    sinks: &mut Sinks<'_, O>,
    err: &mut E,
    session_id: &str,
    first_seq: u64,
) -> Result<Option<RunOutcome>, String> {
    let payload = encode(&serde_json::json!({ "id": session_id }), "flush")?;
    if let Err(message) = require(
        deps,
        persistence::SERVICE_NAME,
        persistence::METHOD_SESSION_FLUSH,
        &payload,
    ) {
        return shutdown_or_error(deps, err, message);
    }
    // The durable log is the authoritative completion source. The
    // session/event pump is advisory (order, duplication, and loss are all
    // tolerated), so the runner reads the run slice itself instead of
    // waiting for the pump. `from` keeps the read proportional to the run
    // (a full-log read can exceed the reply ceiling on long sessions); the
    // reply still carries the authoritative `total`.
    let payload = encode(
        &serde_json::json!({ "id": session_id, "from": first_seq }),
        "log read",
    )?;
    let reply = match require(
        deps,
        persistence::SERVICE_NAME,
        persistence::METHOD_SESSION_READ,
        &payload,
    ) {
        Ok(reply) => reply,
        Err(message) => return shutdown_or_error(deps, err, message),
    };
    let (events, total) = decode_read(&reply)?;
    // The log is ordered and authoritative: project every event the live
    // lane did not (filling mid-slice gaps), and apply the failure cure
    // regardless of the order the bus delivered the failure and terminal.
    for event in &events {
        let seq = event.seq.get();
        if event.event_type() == "turn/end"
            && let Some((_, at_offset)) = observer.failure
            && seq >= at_offset
        {
            observer.failure = None;
        }
        if let Some(next) = observer.next_seq
            && seq >= next
        {
            project_event(event, sinks);
            observer.next_seq = Some(seq.saturating_add(1));
        }
    }
    observer.pending.clear();
    // An uncured boundary failure ends the run with that failure (the
    // dsh `throw failure.error`; the fail face reports the message).
    if let Some((error, _)) = &observer.failure {
        return Err(error.message.clone());
    }
    summarize(&events, first_seq, total).map(Some)
}

/// The process face: parse the startup row, read stdin when asked, run,
/// and request the exit. This is the runner thread's body (the stdio
/// faces); tests drive the same shape with capture faces.
pub fn run<O: JsonSink + Clone, E: JsonSink>(
    argv: &[String],
    deps: &RunnerDeps,
    tty: bool,
    io: &mut Faces<O, E>,
    read_stdin: impl FnOnce() -> Result<String, String>,
) {
    let outcome = parse(argv, tty);
    match outcome {
        StartupOutcome::Help => {
            JsonSink::write(&mut io.out, HEADLESS_HELP_V4);
            request_exit(deps, 0);
        }
        StartupOutcome::Usage(usage) => {
            // The two faces diverge, exactly as dsh splits them
            // (`packages/bundle/headless/src/startup.ts:82-94`): the
            // `--json` event carries the message with commander's
            // `error: ` prefix stripped (it matches the runner's runtime
            // errors, which carry no prefix) and the JSON contract keeps
            // stderr to `fr:` diagnostics, so nothing is written there.
            // The plain mode keeps the prefixed line on stderr.
            if usage.json_requested {
                let line = bound_json_line(
                    &serde_json::json!({
                        "type": "error",
                        "message": usage.message.strip_prefix("error: ").unwrap_or(&usage.message),
                    }),
                    crate::json_stream::MAX_STRING_BYTES,
                    crate::json_stream::MAX_EVENT_BYTES,
                );
                JsonSink::write(&mut io.out, &format!("{line}\n"));
            } else {
                JsonSink::write(&mut io.err, &format!("{}\n", usage.message));
            }
            request_exit(deps, 1);
        }
        StartupOutcome::Values(values) => {
            let result = match ModelSelection::read(deps) {
                Ok(selection) => run_values(deps, &values, &selection, read_stdin, io),
                Err(message) => Err(message),
            };
            match result {
                // The composition tore down under the runner: the dsh
                // quiet return (no output faces, no exit request — the
                // teardown owns the process from here).
                Ok(DriveEnd::Shutdown) => {}
                Ok(DriveEnd::Code(code)) => request_exit(deps, code),
                Err(message) => {
                    if values.json {
                        let line = bound_json_line(
                            &serde_json::json!({ "type": "error", "message": message }),
                            crate::json_stream::MAX_STRING_BYTES,
                            crate::json_stream::MAX_EVENT_BYTES,
                        );
                        JsonSink::write(&mut io.out, &format!("{line}\n"));
                    }
                    JsonSink::write(&mut io.err, &format!("fr: {message}\n"));
                    request_exit(deps, 1);
                }
            }
        }
    }
}
