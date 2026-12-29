use super::{
    BuiltinState, HostLink, ProjectionCells, ProjectionChanges, ProjectionState,
    SessionEventHeaderMirror, SessionEventMirror, WireSessionQuery, serve_goal, serve_plan_mode,
    serve_user_questions,
};
use dougong_abi::ABI_VERSION;
use dougong_abi::HostExports;
use dougong_abi::PluginExports;
use dougong_abi::STATUS_CAPACITY;
use dougong_abi::STATUS_FAILED;
use dougong_abi::STATUS_OK;
use dougong_abi::write_out;
use serde_json::Value;
use serde_json::json;
use std::ffi::c_void;

/// The plugin name the host registers the artifact under.
pub const PLUGIN_NAME: &str = "fr-tools-builtin";

/// The `'session-projection-cache'` selectors consumed by this plugin. The
/// owner crate holds the wire face; these values are pinned by test to its
/// constants (fr-wire's frozen roster intentionally excludes this seam).
pub(super) const PROJECTION_CACHE_SERVICE_NAME: &str = "session-projection-cache";
pub(super) const PROJECTION_CACHE_METHOD_WRITE: u32 = 3;
pub(super) const PROJECTION_CACHE_METHOD_SEED: u32 = 5;

/// The kernel-event ids the descriptor's listen map binds (the
/// fr-agent-loop `EV_CHUNK_READY` judgment: the map value rides the
/// `on_event` dispatch).
pub const EV_JOB_SETTLED: u32 = 1;

/// The claimed-event id (the wake-budget reset leg).
pub const EV_INBOX_CLAIMED: u32 = 2;

/// The session-mirror event id (the 3A push-ruling leg: the four
/// projection cells fold the mirrored event and push on change).
pub const EV_SESSION_EVENT: u32 = 3;

/// The session-created event id (the per-session cell reset and default
/// push leg, REQ-FR-SESSION-23).
pub const EV_SESSION_CREATED: u32 = 4;

/// The session-disposed event id (the per-session projection-cell
/// reclamation edge, REQ-FR-SESSION-23).
pub const EV_SESSION_DISPOSED: u32 = 6;

/// The kernel event names this artifact listens for (the fr-shell owner
/// crate keeps the same words; the string stays verbatim).
pub const EVENT_JOB_SETTLED: &str = "job/settled";

/// The claimed event (the fr-agent-loop owner crate's word).
pub const EVENT_INBOX_CLAIMED: &str = "agent/inbox/claimed";

/// The session-mirror event (the shared protocol table's word; the
/// host pump re-emits the fr-session mirror lane under this name).
pub const EVENT_SESSION_EVENT: &str = fr_wire::services::events::EVENT_SESSION;

/// The created event (the shared protocol table's word; the host pump
/// re-emits the fr-session mirror lane under this name).
pub const EVENT_SESSION_CREATED: &str = fr_wire::services::events::EVENT_SESSION_CREATED;

/// The disposed event (the per-session projection-cell reclamation edge;
/// the host pump re-emits it under the dsh `session/disposed` word).
pub const EVENT_SESSION_DISPOSED: &str = "session/disposed";

/// The agent-created event (the plan-mode exit-tool offer edge).
pub const EVENT_AGENT_CREATED: &str = fr_wire::services::events::EVENT_AGENT_CREATED;

/// The static descriptor: one provided service, fourteen injected
/// seams (the terminals band rides the baked-gated terminal family)
/// (the search tools' subprocess face rides the injection), and the
/// three listened events — the spill listeners register at activation
/// instead (the descriptor `listen` map stays a dylib event face, not a
/// tools-pipeline registration).
pub(super) const DESCRIPTOR: &str = "{\"name\":\"fr-tools-builtin\",\"provide\":[\"builtin-tools\",\"fs\",\"user-questions\",\"plan-mode\",\"goals\",\"session-query\",\"skills\"],\"inject\":[\"tools\",\"shell\",\"jobs\",\"sandbox-policy\",\"approval\",\"session-persistence\",\"system-prompt\",\"subprocess\",\"attachments\",\"llm\",\"session-projections\",\"session-projection-cache\",\"storage-domain\",\"terminals\",\"working-directory\"],\"listen\":{\"job/settled\":1,\"agent/inbox/claimed\":2,\"session/event-projection\":3,\"session/created\":4,\"session/disposed\":6}}";

/// One activation-sequence step: one require, `None` on any refusal
/// (the fail-closed decline).
pub(super) fn step(link: &HostLink, service: &str, method: u32, payload: &[u8]) -> Option<()> {
    let payload = normalize_register_payload(service, method, payload)?;
    link.require(service, method, &payload).ok().map(|_| ())
}

pub(super) unsafe extern "C" fn plugin_name(out: *mut u8, cap: usize, len: *mut usize) -> i32 {
    // SAFETY: the host guarantees a `cap`-sized out-buffer and a
    // writable `len` slot (export-table contract).
    if unsafe { write_out(PLUGIN_NAME.as_bytes(), out, cap, len) } {
        STATUS_OK
    } else {
        STATUS_CAPACITY
    }
}

pub(super) unsafe extern "C" fn descriptor(out: *mut u8, cap: usize, len: *mut usize) -> i32 {
    // SAFETY: same host buffer contract as `plugin_name`.
    if unsafe { write_out(DESCRIPTOR.as_bytes(), out, cap, len) } {
        STATUS_OK
    } else {
        STATUS_CAPACITY
    }
}

pub(super) unsafe extern "C" fn setup(
    host: *const HostExports,
    config: *const u8,
    config_len: usize,
) -> *mut c_void {
    let config_bytes: &[u8] = if config.is_null() {
        b"null"
    } else {
        // SAFETY: the activation contract keeps `config` readable
        // for this call; absent config arrives as null.
        unsafe { fr_host_link::read_host_slice(config, config_len) }
    };
    let Ok(config_value) = serde_json::from_slice::<serde_json::Value>(config_bytes) else {
        return std::ptr::null_mut();
    };
    if !host.is_null()
        && let Err(error) = fr_schema::validate_plugin_config("fr-tools-builtin", &config_value)
    {
        eprintln!("fr-tools-builtin: setup refused: {error}");
        return std::ptr::null_mut();
    }
    let web_config = match crate::web_config::WebConfig::parse(&config_value) {
        Ok(config) => config,
        Err(error) => {
            eprintln!("fr-tools-builtin: setup refused: {error}");
            return std::ptr::null_mut();
        }
    };
    let terminal_config = match crate::terminal_tools::TerminalConfig::parse(&config_value) {
        Ok(config) => config,
        Err(error) => {
            eprintln!("fr-tools-builtin: setup refused: {error}");
            return std::ptr::null_mut();
        }
    };
    let persistent_config = match crate::persistent::PersistentConfig::parse(&config_value) {
        Ok(config) => config,
        Err(error) => {
            eprintln!("fr-tools-builtin: setup refused: {error}");
            return std::ptr::null_mut();
        }
    };
    let fs_backend = match config_value.get("fs-backend") {
        None | Some(serde_json::Value::Null) => "local",
        Some(serde_json::Value::String(word)) if word == "local" || word == "ssh" => word.as_str(),
        Some(other) => {
            eprintln!("fr-tools-builtin: setup refused: invalid fs-backend {other}");
            return std::ptr::null_mut();
        }
    };
    let ask_config = match crate::ask_config::AskConfig::parse(&config_value) {
        Ok(config) => config,
        Err(error) => {
            eprintln!("fr-tools-builtin: setup refused: {error}");
            return std::ptr::null_mut();
        }
    };
    let reminder_config = match crate::todo_reminder::ReminderConfig::parse(&config_value) {
        Ok(config) => config,
        Err(error) => {
            eprintln!("fr-tools-builtin: setup refused: {error}");
            return std::ptr::null_mut();
        }
    };
    let inline_output_bytes = match config_value.get("inline-output-bytes") {
        None | Some(serde_json::Value::Null) => crate::job_tools::BAKED_INLINE_OUTPUT_BYTES,
        Some(value) => {
            let Some(bytes) = value.as_u64().and_then(|bytes| usize::try_from(bytes).ok()) else {
                eprintln!("fr-tools-builtin: setup refused: invalid inline-output-bytes {value}");
                return std::ptr::null_mut();
            };
            bytes
        }
    };
    let observation_enabled = match config_value.get("fs-observation-policy") {
        None | Some(serde_json::Value::Null) => false,
        Some(serde_json::Value::Bool(flag)) => *flag,
        Some(other) => {
            eprintln!("fr-tools-builtin: setup refused: invalid fs-observation-policy {other}");
            return std::ptr::null_mut();
        }
    };
    let link = if host.is_null() {
        None
    } else {
        // SAFETY: the vtable contract guarantees validity for this call;
        // copying by value is the sanctioned pattern (dylib-plugin.md).
        Some(HostLink::new(unsafe { *host }))
    };
    let Some(state) = BuiltinState::try_new_with_configs_and_backend(
        link,
        &web_config,
        &terminal_config,
        &persistent_config,
        fs_backend,
        observation_enabled,
        &ask_config,
        &reminder_config,
        inline_output_bytes,
    ) else {
        // Decline activation (null handle): a half-wired tools fabric
        // must not exist.
        return std::ptr::null_mut();
    };
    Box::into_raw(Box::new(state)).cast::<c_void>()
}

pub(super) unsafe extern "C" fn call(
    handle: *mut c_void,
    method: u32,
    in_data: *const u8,
    in_len: usize,
    out: *mut u8,
    cap: usize,
    out_len: *mut usize,
) -> i32 {
    if handle.is_null() {
        return STATUS_FAILED;
    }
    // The host contract delivers `in_data` valid for `in_len` readable
    // bytes; an empty payload arrives as null/0.
    let payload: &[u8] = if in_len == 0 || in_data.is_null() {
        &[]
    } else {
        // SAFETY: `in_len` is nonzero and `in_data` non-null here, valid
        // for `in_len` readable bytes per the host contract.
        unsafe { fr_host_link::read_host_slice(in_data, in_len) }
    };
    // SAFETY: the handle was produced by `setup` and is valid until the
    // matching `teardown`; the host serializes calls per the
    // export-table contract.
    let state = unsafe { &*(handle.cast::<BuiltinState>()) };
    // The fs domain and the tool bands ride the same export table (the
    // per-artifact method-space judgment; the fr-shell three-band
    // precedent).
    let reply = if (fr_wire::services::fs::METHOD_DESCRIBE..=fr_wire::services::fs::METHOD_MKDIR)
        .contains(&method)
    {
        state
            .fs()
            .serve(crate::service::PLUGIN_NAME, method, payload)
    } else if (crate::service::METHOD_READ_EXECUTE
        ..=crate::service::METHOD_APPLY_PATCH_PRESENTATION_META)
        .contains(&method)
    {
        let deps = crate::fs_tools::FsToolDeps {
            fs: state.fs(),
            gate: state.gate(),
            seams: state.tools().seams(),
            advertised: state.fs().sandbox_mode().is_some(),
        };
        crate::fs_tools::serve(&deps, method, payload)
    } else if (crate::service::METHOD_READ_IMAGE_EXECUTE
        ..=crate::service::METHOD_READ_IMAGE_PRESENTATION_META)
        .contains(&method)
    {
        let deps = crate::fs_read_image::ImageToolDeps {
            fs: state.fs(),
            gate: state.gate(),
            seams: state.tools().seams(),
        };
        crate::fs_read_image::serve(&deps, method, payload)
    } else if (crate::service::METHOD_GLOB_EXECUTE..=crate::service::METHOD_SEARCH_CAPS)
        .contains(&method)
    {
        let deps = crate::search_tools::SearchToolDeps {
            seams: state.tools().seams(),
            pending: &state.pending,
            caps: &state.search_caps,
        };
        crate::search_tools::serve(&deps, method, payload)
    } else if (crate::service::METHOD_STR_REPLACE_EDITOR_EXECUTE
        ..=crate::service::METHOD_STR_REPLACE_EDITOR_PRESENT_CALL)
        .contains(&method)
    {
        let deps = crate::fs_tools::FsToolDeps {
            fs: state.fs(),
            gate: state.gate(),
            seams: state.tools().seams(),
            advertised: state.fs().sandbox_mode().is_some(),
        };
        crate::sre_tools::serve(&deps, method, payload)
    } else if (fr_wire::services::skills::METHOD_PRE_STEP..=fr_wire::services::skills::METHOD_LIST)
        .contains(&method)
    {
        // The `'skills'` service's own selector band: the pre-step
        // transform over the wire session reads (the dsh `agent/pre-step`
        // listeners' service carrier) plus the invocation-neutral catalog
        // the TUI `/` menu lists (the per-artifact method-space judgment).
        // Both methods live on this artifact's export table, so the band
        // must cover all of it — a gap here silently refuses the selector
        // with the artifact-wide "unknown method" fallback.
        let reads = WireSessionQuery { link: state.link };
        let deps = crate::skill_tools::SkillServiceDeps {
            runtime: state.tools().skills(),
            seams: state.tools().seams(),
            reads: &reads,
        };
        crate::skill_tools::serve(&deps, method, payload)
    } else if (fr_wire::services::user_questions::METHOD_ASK
        ..=fr_wire::services::user_questions::METHOD_UNREGISTER_ANSWERER)
        .contains(&method)
    {
        serve_user_questions(state, method, payload)
    } else if (fr_wire::services::plan_mode::METHOD_GET
        ..=fr_wire::services::plan_mode::METHOD_PRE_STEP_BOUNDARY)
        .contains(&method)
    {
        serve_plan_mode(state, method, payload)
    } else if (fr_wire::services::goals::METHOD_DESCRIBE
        ..=fr_wire::services::goals::METHOD_COMPLETE)
        .contains(&method)
    {
        serve_goal(state, method, payload)
    } else {
        state.tools().serve(method, payload)
    };
    let reply = match reply {
        Ok(reply) => reply,
        Err(text) => {
            let body = json!({ "error": text }).to_string();
            // SAFETY: host buffer contract.
            let _ = unsafe { write_out(body.as_bytes(), out, cap, out_len) };
            return STATUS_FAILED;
        }
    };
    // SAFETY: host buffer contract.
    if unsafe { write_out(&reply, out, cap, out_len) } {
        STATUS_OK
    } else {
        STATUS_CAPACITY
    }
}

// The listened events: the settlement handler runs the notice machine's
// judge-and-enqueue fast path (no require, no blocking — the AGENT-LOOP
// spec invariant); the claimed handler resets the wake budget; the
// session-mirror handlers fold the four projection cells and push on
// change (one blocking require pair — the 3A push ruling); the
// `session/created` handler seeds a new session's cells from the
// checkpoint cache. Those write `{}` and answer OK.
pub(super) unsafe extern "C" fn on_event(
    handle: *mut c_void,
    event: u32,
    _mode: u32,
    in_data: *const u8,
    in_len: usize,
    _next_available: u32,
    out: *mut u8,
    cap: usize,
    out_len: *mut usize,
) -> i32 {
    if handle.is_null() {
        return STATUS_FAILED;
    }
    // SAFETY: live handle per the export-table contract.
    let state = unsafe { &*(handle.cast::<BuiltinState>()) };
    // Same empty-payload shape as `call` (null/0 pairs).
    let payload: &[u8] = if in_len == 0 || in_data.is_null() {
        &[]
    } else {
        // SAFETY: `in_len` is nonzero and `in_data` non-null here, valid
        // for `in_len` readable bytes per the host contract.
        unsafe { fr_host_link::read_host_slice(in_data, in_len) }
    };
    let outcome = match event {
        EV_JOB_SETTLED => handle_job_settled(state, payload),
        EV_INBOX_CLAIMED => handle_inbox_claimed(state, payload),
        EV_SESSION_EVENT => handle_session_event(
            &state.link,
            &state.projections,
            &state.plans,
            state.tools().notices(),
            payload,
        ),
        EV_SESSION_CREATED => handle_session_created(&state.link, &state.projections, payload),
        EV_SESSION_DISPOSED => {
            let disposed = handle_session_disposed(&state.projections, payload);
            if disposed.is_ok()
                && let Ok(value) = serde_json::from_slice::<Value>(payload)
                && let Some(session_id) = value.get("sessionId").and_then(Value::as_str)
            {
                state.tools().todo_reminders().forget_session(session_id);
            }
            disposed
        }
        _ => Err(format!("unknown event id {event}")),
    };
    match outcome {
        Ok(()) => {
            // Echo the input payload: a serial dispatch hands each listener's
            // reply to the next listener, so the chain keeps the original
            // payload for later listeners (e.g. the hooks SessionStart
            // bridge); a non-null reply would bail the chain.
            let reply: &[u8] = if payload.is_empty() { b"null" } else { payload };
            // SAFETY: host buffer contract.
            if unsafe { write_out(reply, out, cap, out_len) } {
                STATUS_OK
            } else {
                STATUS_CAPACITY
            }
        }
        Err(message) => {
            let body = json!({ "error": message }).to_string();
            // SAFETY: host buffer contract.
            let _ = unsafe { write_out(body.as_bytes(), out, cap, out_len) };
            STATUS_FAILED
        }
    }
}

pub(super) const unsafe extern "C" fn on_next(
    _handle: *mut c_void,
    _event: u32,
    _chain_status: i32,
    _data: *const u8,
    _len: usize,
    _out: *mut u8,
    _cap: usize,
    _out_len: *mut usize,
) -> i32 {
    // No listener on this artifact defers; the kernel never delivers a
    // continuation here.
    STATUS_FAILED
}

pub(super) unsafe extern "C" fn teardown(handle: *mut c_void) {
    if handle.is_null() {
        return;
    }
    // SAFETY: the handle was produced by `setup` and torn down exactly
    // once; the notice worker joins before the state drops (the sender
    // drops first, so the worker's recv unwinds and the join waits for
    // the in-flight delivery to contain).
    let mut state = unsafe { Box::from_raw(handle.cast::<BuiltinState>()) };
    drop(state.tasks.take());
    // Close the shared-arc sender copy too: the worker holds an arc of the
    // notice state, so only an explicit close lets its `recv` return before
    // this join (the 2026-11-04 in-process shutdown hang).
    state.tools().notices().close_tasks();
    if let Some(worker) = state.worker.take() {
        let _ignored = worker.join();
    }
    // The persistent shells close before the vtable goes dark (the
    // dsh shell-cleanup effect; best-effort — a dead terminals band
    // cannot block the teardown).
    if let Some(terminals) = state.tools.seams().terminals() {
        state.tools.persistent_shells().dispose(terminals);
    }
    drop(state);
}

/// Handles one `job/settled` notification: the notice machine's
/// judge-and-enqueue fast path (no require, no blocking — the
/// AGENT-LOOP spec invariant). The dsh skip arms ride in order: a
/// model-requested kill (`killedByModel.delete`), a released wait
/// (`awaited`), a teardown settlement, and an unowned job.
pub(super) fn handle_job_settled(state: &BuiltinState, payload: &[u8]) -> Result<(), String> {
    let event: Value = serde_json::from_slice(payload)
        .map_err(|error| format!("{EVENT_JOB_SETTLED} payload is invalid: {error}"))?;
    if event.get("type").and_then(Value::as_str) != Some("settled") {
        return Ok(());
    }
    let job = event.get("job").cloned().unwrap_or(Value::Null);
    let Some(id) = job.get("id").and_then(Value::as_str) else {
        return Ok(());
    };
    let delivered = state.tools().notices().consumes_model_kill(id)
        || event
            .get("awaited")
            .and_then(Value::as_bool)
            .unwrap_or(false);
    if delivered
        || event.get("cause").and_then(Value::as_str) == Some("teardown")
        || job.get("owner").and_then(Value::as_str).is_none()
    {
        return Ok(());
    }
    let Some(session_id) = job.get("owner").and_then(Value::as_str) else {
        return Ok(());
    };
    state
        .tools()
        .notices()
        .enqueue(crate::job_notice::NoticeTask {
            session_id: session_id.to_owned(),
            job,
        });
    Ok(())
}

/// Handles one `agent/inbox/claimed` notification: the wake-budget
/// reset when the claimed message carries a user source (the dsh
/// claimed filter; a no-op while no budget is configured — the dsh
/// listener would not even register).
pub(super) fn handle_inbox_claimed(state: &BuiltinState, payload: &[u8]) -> Result<(), String> {
    let event: Value = serde_json::from_slice(payload)
        .map_err(|error| format!("{EVENT_INBOX_CLAIMED} payload is invalid: {error}"))?;
    let Some(session_id) = event.get("sessionId").and_then(Value::as_str) else {
        return Ok(());
    };
    let is_user = matches!(
        event.pointer("/message/source/kind").cloned().unwrap_or(Value::Null),
        Value::String(kind) if kind == "user"
    );
    if is_user {
        state.tools().notices().reset_wake_budget(session_id);
    }
    Ok(())
}

/// Whether any of this activation's four projection folds consumes an event
/// of this type (todo/goal/user-questions/plan mode).
pub(super) fn projection_relevant_event(kind: &str) -> bool {
    matches!(
        kind,
        crate::todo::CHANGE_EVENT
            | fr_wire::event::event_type::TURN_START
            | crate::goal::CHANGE_EVENT
            | fr_wire::event::event_type::USER_MESSAGE
            | fr_wire::event::event_type::REQUEST_HEADER
            | fr_wire::event::event_type::TOOL_CALL
            | fr_wire::event::event_type::TOOL_RESULT
            | "tool/ptc-dispatch"
            | "command/run"
            | "command/done"
            | "plan/mode"
            | crate::side_conversations::FORKED_RECORD
    )
}

/// Resolves the pending completion notice when its `tool-jobs` user message
/// is logged (the dsh `session/event` listener's cleanup arm).
fn resolve_logged_job_notice(
    notices: &crate::job_notice::NoticeState,
    session_id: &str,
    kind: &str,
    payload: &[u8],
) {
    if kind != fr_wire::event::event_type::USER_MESSAGE {
        return;
    }
    let Ok(value) = serde_json::from_slice::<Value>(payload) else {
        return;
    };
    if value
        .pointer("/event/data/source/kind")
        .and_then(Value::as_str)
        != Some("tool-jobs")
    {
        return;
    }
    if let Some(message_id) = value.pointer("/event/data/id").and_then(Value::as_str) {
        notices.resolve_logged_notice(session_id, message_id);
    }
}

/// Handles one `session/event` mirror crossing (the 3A push ruling,
/// REQ-FR-SESSION-23): when the event names a different session than the
/// active cell set, the set is reseeded from the cache checkpoint outside
/// the lock (the seed requires cross-plugin calls; holding the cell lock
/// across them would rebuild the ring the 3A ruling cut). The mirrored
/// event then folds and, when any cell changed, the full four-key state
/// pushes through the registry's `update` face.
///
/// # Errors
///
/// The payload decode, the cell-lock poisoning, or the push require
/// refusal text.
pub(super) fn handle_session_event(
    link: &HostLink,
    state: &std::sync::Mutex<ProjectionState>,
    plans: &crate::plan_controller::PlanController,
    notices: &crate::job_notice::NoticeState,
    payload: &[u8],
) -> Result<(), String> {
    let header: SessionEventHeaderMirror = serde_json::from_slice(payload)
        .map_err(|error| format!("{EVENT_SESSION_EVENT} payload is invalid: {error}"))?;
    let kind = header.event.kind.as_deref().unwrap_or_default();
    resolve_logged_job_notice(notices, &header.session_id, kind, payload);
    let needs_seed = {
        let mut guard = state
            .lock()
            .map_err(|_poisoned| "projection cells lock poisoned".to_owned())?;
        guard.cells_for(&header.session_id).is_none()
    };
    let seeded = if needs_seed {
        seed_cells(link, &header.session_id)
    } else {
        None
    };
    // The seed-adoption and fold run under the lock; the cross-plugin pushes
    // run AFTER it is dropped (a synchronously require'd listener chain must
    // never re-enter a held std::sync::Mutex, and the four-key IPC round
    // trips must not serialize every other session's folds).
    let push: Option<(
        ProjectionCells,
        i64,
        Option<Value>,
        Option<ProjectionChanges>,
    )> = {
        let mut guard = state
            .lock()
            .map_err(|_poisoned| "projection cells lock poisoned".to_owned())?;
        let seeded_rows = if guard.cells_for(&header.session_id).is_none() {
            // The first event of this session under this activation: adopt
            // the seeded checkpoint (or an empty set) as its cell entry (the
            // per-session map keeps alternating sessions from re-seeding —
            // session.md item 11).
            if let Some((cells, rows)) = seeded {
                guard.insert_cells(header.session_id.clone(), cells);
                Some(rows)
            } else {
                guard.insert_cells(
                    header.session_id.clone(),
                    ProjectionCells {
                        side_conversations: crate::side_conversations::State::new(
                            &header.session_id,
                        ),
                        ..ProjectionCells::default()
                    },
                );
                None
            }
        } else {
            None
        };
        let Some(cells) = guard.cells_for(&header.session_id) else {
            return Err("projection cells missing after insert".to_owned());
        };
        let outcome = if let Some(rows) = seeded_rows {
            Some((cells.clone(), -1, Some(rows), None))
        } else if projection_relevant_event(kind) {
            let mirror: SessionEventMirror = serde_json::from_slice(payload)
                .map_err(|error| format!("{EVENT_SESSION_EVENT} payload is invalid: {error}"))?;
            let changes = cells.apply(&mirror.event);
            changes.any().then(|| {
                let seq = mirror
                    .event
                    .get("seq")
                    .and_then(Value::as_i64)
                    .unwrap_or(-1);
                (cells.clone(), seq, None, Some(changes))
            })
        } else {
            None
        };
        // The lock ends HERE: the clone the push reads is already ours, and
        // the cross-plugin require must run lock-free (a synchronously
        // require'd listener chain must never re-enter a held std::sync::
        // Mutex). The explicit drop makes that boundary structural for the
        // clippy significant-drop lint and future readers.
        drop(guard);
        outcome
    };
    if let Some((cells, seq, rows, changes)) = push {
        push_projection_states_for(
            link,
            &cells,
            &header.session_id,
            seq,
            rows.as_ref(),
            changes,
        )
        .ok_or_else(|| "projection state push failed".to_owned())?;
    }
    // A blank Session's preset change moves its live Agent into this
    // service's scope without a creation event (dsh `agent-preset/selected`
    // listener): offer the exit tool again.
    if kind == "agent-preset/selected" {
        plans.offer_exit_for(&header.session_id);
    }
    let is_turn_end = kind == fr_wire::event::event_type::TURN_END;
    // The turn/end checkpoint runs after this registrant's fold: the cache
    // reads the pushed cells, so the producer orders the write instead of
    // racing the cache's own listener on the same event.
    if is_turn_end {
        let payload = serde_json::to_vec(&json!({ "id": header.session_id })).unwrap_or_default();
        let _ = link.require(
            PROJECTION_CACHE_SERVICE_NAME,
            PROJECTION_CACHE_METHOD_WRITE,
            &payload,
        );
    }
    Ok(())
}

/// Handles one `session/created` mirror crossing (REQ-FR-SESSION-23): the
/// new session's checkpoint rows seed the activation's single cell set
/// (outside the lock), and the seeded or empty state pushes under the new
/// session id.
///
/// # Errors
///
/// The payload decode, the cell-lock poisoning, or the push require
/// refusal text.
pub(super) fn handle_session_created(
    link: &HostLink,
    state: &std::sync::Mutex<ProjectionState>,
    payload: &[u8],
) -> Result<(), String> {
    #[derive(serde::Deserialize)]
    #[serde(rename_all = "camelCase")]
    struct CreatedMirror {
        session_id: String,
    }
    let mirror: CreatedMirror = serde_json::from_slice(payload)
        .map_err(|error| format!("{EVENT_SESSION_CREATED} payload is invalid: {error}"))?;
    let seeded = seed_cells(link, &mirror.session_id);
    let (cells, rows) = seeded.unwrap_or_else(|| {
        (
            ProjectionCells {
                side_conversations: crate::side_conversations::State::new(&mirror.session_id),
                ..ProjectionCells::default()
            },
            Value::Null,
        )
    });
    // The push requires outside the cell lock (the state-mutex must not
    // straddle a host require; clippy's significant-drop guard).
    push_projection_states(
        link,
        &cells,
        &mirror.session_id,
        -1,
        (!rows.is_null()).then_some(&rows),
    )
    .ok_or_else(|| "projection state push failed".to_owned())?;
    // The seeded or empty set is adopted only when this session has no live
    // cell set yet. Since the per-key push containment above, a refused push
    // no longer aborts this crossing, so an unconditional insert here would
    // overwrite a set an event handler has already folded (losing its
    // advanced state and watermark) with the staler checkpoint rows.
    let mut guard = state
        .lock()
        .map_err(|_poisoned| "projection cells lock poisoned".to_owned())?;
    if guard.cells_for(&mirror.session_id).is_none() {
        guard.insert_cells(mirror.session_id, cells);
    }
    drop(guard);
    Ok(())
}

/// Pulls one session's checkpoint rows through the cache and decodes the
/// four cells (the seed-pull face, REQ-FR-SESSION-23). The call sits
/// outside the cell lock; a failure costs a longer replay, never a wrong
/// pushed cell.
pub(super) fn seed_cells(link: &HostLink, id: &str) -> Option<(ProjectionCells, Value)> {
    // Seeding only needs the session header and inherited cut; the log
    // events themselves are never inspected here.
    let read = serde_json::to_vec(&json!({
        "id": id,
        "includeEvents": false,
        "includeSurface": false,
    }))
    .ok()?;
    let read = link
        .require(
            fr_wire::services::session_persistence::SERVICE_NAME,
            fr_wire::services::session_persistence::METHOD_SESSION_READ,
            &read,
        )
        .ok()?;
    let read: Value = serde_json::from_slice(&read).ok()?;
    let header = read.get("header").cloned()?;
    let inherited = read
        .get("inheritedEventCount")
        .and_then(Value::as_u64)
        .unwrap_or(0);
    let payload = serde_json::to_vec(&json!({
        "id": id,
        "header": header,
        "inheritedEventCount": inherited,
    }))
    .ok()?;
    let seed = link
        .require(
            PROJECTION_CACHE_SERVICE_NAME,
            PROJECTION_CACHE_METHOD_SEED,
            &payload,
        )
        .ok()?;
    let seed: Value = serde_json::from_slice(&seed).ok()?;
    let rows = seed.get("rows").cloned()?;
    let value_of = |key: &str| {
        rows.get(key)
            .and_then(|row| row.get("val"))
            .cloned()
            .unwrap_or(Value::Null)
    };
    // The seed rows carry the unit's INTERNAL fold state (the dsh
    // `ProjectionCheckpoint` contract — `val: structuredClone(cell.state)`):
    // the checkpoint persisted the host keys, so the hydrate restores the
    // full fold directly (the seen/rejection ledger and the plan
    // bookkeeping survive restarts).
    let goal = crate::goal::GoalProjectionState::from_value(&value_of(crate::goal::PROJECTION_KEY))
        .unwrap_or_default();
    let questions =
        serde_json::from_value(value_of(crate::user_questions::PROJECTION_KEY)).unwrap_or_default();
    let plan =
        serde_json::from_value(value_of(crate::plan_mode::PROJECTION_KEY)).unwrap_or_default();
    let side_conversations =
        serde_json::from_value(value_of(crate::side_conversations::PROJECTION_KEY))
            .unwrap_or_else(|_| crate::side_conversations::State::new(id));
    Some((
        ProjectionCells {
            todos: value_of(crate::todo::PROJECTION_KEY),
            goal,
            questions,
            plan,
            side_conversations,
        },
        rows,
    ))
}

/// Handles one `session/disposed` crossing: the disposed session's cell
/// set leaves the activation's table, so a long-lived process does not
/// accumulate one set per session ever seen (the dsh per-session lifetime
/// ownership: the cell dies with the Session object).
///
/// A disposed id that later returns is a re-created session, and its first
/// event re-seeds from the checkpoint (`handle_session_event`'s seed leg) —
/// the natural fold for a fresh incarnation.
///
/// # Errors
///
/// The payload decode or the cell-lock poisoning.
pub(super) fn handle_session_disposed(
    state: &std::sync::Mutex<ProjectionState>,
    payload: &[u8],
) -> Result<(), String> {
    #[derive(serde::Deserialize)]
    #[serde(rename_all = "camelCase")]
    struct DisposedMirror {
        session_id: String,
    }
    let mirror: DisposedMirror = serde_json::from_slice(payload)
        .map_err(|error| format!("{EVENT_SESSION_DISPOSED} payload is invalid: {error}"))?;
    state
        .lock()
        .map_err(|_poisoned| "projection cells lock poisoned".to_owned())?
        .forget_session(&mirror.session_id);
    Ok(())
}

/// Export table for the fr-tools-builtin dylib artifact.
#[cfg(feature = "plugin")]
#[unsafe(no_mangle)]
pub static DOUGONG_PLUGIN_EXPORTS: PluginExports = PluginExports {
    abi_version: ABI_VERSION,
    name: plugin_name,
    descriptor,
    setup,
    call,
    on_event,
    on_next,
    teardown,
};

/// Normalizes one registration payload onto the standard JSON Schema
/// dialect before it crosses the wire (the 2026-11-04 first-co-load
/// ruling: the crate's authoring dialect carries `required: true` inside
/// property definitions — compact for pinned tables — while the tools
/// registry validates the standard object-level `required` array form
/// the dsh catalog emits; the boundary conversion is the single point
/// where the two dialects meet).
pub(super) fn normalize_register_payload(
    service: &str,
    method: u32,
    payload: &[u8],
) -> Option<Vec<u8>> {
    if service != fr_wire::services::tools::SERVICE_NAME
        || method != fr_wire::services::tools::METHOD_REGISTER
    {
        return Some(payload.to_vec());
    }
    let mut value: serde_json::Value = serde_json::from_slice(payload).ok()?;
    crate::schema::standardize_required(&mut value);
    serde_json::to_vec(&value).ok()
}

/// The escalation modes the registration advertises, resolved from the
/// mounted shell's default mode (dsh: `undefined` mode advertises
/// nothing).
pub(super) fn escalation_modes_from(mode: Option<&str>) -> Vec<&'static str> {
    match mode {
        Some(_) => crate::service::ESCALATION_MODES.to_vec(),
        None => Vec::new(),
    }
}

/// Declares the durable change vocabulary through the idempotent
/// re-activation face (the `ensure` arm skips known names, so a retry
/// after a failed activation never fails on a duplicate). The artifact
/// owns `working-directory/change` and `todo/write` (the goal/schedule
/// change events join with their batches).
pub(super) fn declare_change_event(link: &HostLink) -> Option<()> {
    step(
        link,
        fr_wire::services::session_persistence::SERVICE_NAME,
        fr_wire::services::session_persistence::METHOD_DECLARE_EVENT_TYPES_ENSURE,
        serde_json::to_vec(&json!({
            "types": [
                crate::todo::CHANGE_EVENT,
                crate::goal::CHANGE_EVENT,
                crate::plan_mode::CHANGE_EVENT,
                crate::present_tool::PRESENTED_EVENT,
            ]
        }))
        .ok()?
        .as_slice(),
    )
}

/// Registers the three kernel teardown deliveries that release this
/// activation's cross-plugin registrations (the failed-setup effect
/// rollback delivers the same records, so registration residue is
/// kernel-reversed rather than compensated by hand).
pub(super) fn watch_release_targets(link: &HostLink) -> Option<()> {
    for (service, method) in [
        (
            fr_wire::services::system_prompt::SERVICE_NAME,
            fr_wire::services::system_prompt::METHOD_RELEASE_BY_OWNER,
        ),
        (
            fr_wire::services::session_projections::SERVICE_NAME,
            fr_wire::services::session_projections::METHOD_RELEASE_BY_OWNER,
        ),
        (
            fr_wire::services::tools::SERVICE_NAME,
            fr_wire::services::tools::METHOD_RELEASE_BY_OWNER,
        ),
    ] {
        link.watch(service, method).ok()?;
    }
    Some(())
}

/// Reads the mounted shell's default mode (the escalation
/// advertisement and the pwsh description appendix gate).
pub(super) fn read_default_mode(link: &HostLink) -> Option<Vec<&'static str>> {
    let mode_reply = link
        .require(
            fr_wire::services::shell::SERVICE_NAME,
            fr_wire::services::shell::METHOD_SANDBOX_MODE,
            b"{\"shell\": \"bash\"}",
        )
        .ok()?;
    let mode: Value = serde_json::from_slice(&mode_reply).ok()?;
    let mode_word = mode.get("mode").and_then(Value::as_str);
    Some(escalation_modes_from(mode_word))
}

/// The environment lookup for the provider option resolution (the dsh
/// `process.env` read; the credential layer resolves once at activation
/// because the fr provider options are construction-time data — the
/// per-operation env re-read is the one seam-route deviation, recorded
/// in the module notes).
pub(super) fn web_env(name: &str) -> Option<String> {
    fr_config::process::var(name).ok()
}

/// The web runtime over the row config's provider sections: each
/// provider resolver applies its own defaults and environment fallbacks
/// to its section, exactly as the dsh plugin config did.
pub(super) fn build_web_runtime(
    config: &crate::web_config::WebConfig,
) -> Option<crate::web_seam::WebRuntime> {
    let env = |name: &str| web_env(name);
    let mut runtime = crate::web_seam::WebRuntime::new();
    let official: std::sync::Arc<dyn crate::web_seam::WebSearchProvider> =
        std::sync::Arc::new(crate::web_search_deepseek::DeepSeekSearchProvider::new(
            crate::web_search_deepseek::resolve_options(&config.search_deepseek, &env),
        ));
    runtime.register_search_provider(official).ok()?;
    let api_search: std::sync::Arc<dyn crate::web_seam::WebSearchProvider> =
        std::sync::Arc::new(crate::web_deepseek_api::DeepSeekSearchApiProvider::new(
            crate::web_deepseek_api::resolve_search_options(&config.deepseek_api, &env),
        ));
    runtime.register_search_provider(api_search).ok()?;
    let api_fetch: std::sync::Arc<dyn crate::web_seam::WebFetchProvider> =
        std::sync::Arc::new(crate::web_deepseek_api::DeepSeekFetchApiProvider::new(
            crate::web_deepseek_api::resolve_fetch_options(&config.deepseek_api, &env),
        ));
    runtime.register_fetch_provider(api_fetch).ok()?;
    let http = crate::web_fetch_http::HttpFetchProvider::new(
        crate::web_fetch_http::resolve_limits(&config.fetch_http).ok()?,
    );
    runtime
        .register_fetch_provider(std::sync::Arc::new(http))
        .ok()?;
    let exa: std::sync::Arc<dyn crate::web_seam::WebSearchProvider> =
        std::sync::Arc::new(crate::web_search_exa::ExaSearchProvider::new(
            crate::web_search_exa::resolve_options(&config.search_exa, &env),
        ));
    runtime.register_search_provider(exa).ok()?;
    let perplexity: std::sync::Arc<dyn crate::web_seam::WebSearchProvider> =
        std::sync::Arc::new(crate::web_search_perplexity::PerplexitySearchProvider::new(
            crate::web_search_perplexity::resolve_options(&config.search_perplexity, &env),
        ));
    runtime.register_search_provider(perplexity).ok()?;
    Some(runtime)
}

/// The eight prompt sections (dsh `ctx.systemPrompt.section`): the names,
/// the dsh orders, and the script-extracted verbatim texts (the catalog
/// generator; the PRD 22 rule — the texts live in the dsh tool sources,
/// not the catalog). The write text composes with the source's
/// conditional (the edit tail rides while edit registers, which the M1
/// composition always does); the grep text composes the same way (the
/// read tail); the goal text composes over the extracted threshold
/// template. The `str_replace_editor` registers no section (the dsh
/// source injects no systemPrompt; the Q16b-4A ruling).
#[cfg(test)]
pub fn prompt_sections() -> Vec<(String, f64, String, Option<&'static str>)> {
    let default = crate::web_config::WebConfig::default();
    prompt_sections_for(&default)
}

/// The section table over one resolved web configuration's tool gates.
pub fn prompt_sections_for(
    config: &crate::web_config::WebConfig,
) -> Vec<(String, f64, String, Option<&'static str>)> {
    prompt_sections_with(SectionGates {
        terminals: true,
        web: WebSection::from_flags(config.search, config.fetch),
    })
}

/// The web pair's section mounts (the dsh `tool:web_search` row rides
/// both arms with a variant text; the `tool:web_fetch` row rides the
/// fetch-enabled arm).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WebSection {
    /// Neither web row.
    None,
    /// The search row only (the fallback search text).
    SearchOnly,
    /// The fetch row only (the search tool is disabled).
    FetchOnly,
    /// Both rows (the fetch-variant search text plus the fetch row).
    Both,
}

/// The baked section gates (the parameterized table's mounts: the
/// pty/web rows gate while the base ten always ride).
#[derive(Clone, Copy, Debug)]
pub struct SectionGates {
    /// The terminal-family mount (the pty row).
    pub terminals: bool,
    /// The web pair's mount.
    pub web: WebSection,
}

/// The parameterized section table (the gates drive the `tool:pty`
/// row: the dsh section call lives inside the tool-terminal apply, so
/// the unmounted compositions register nothing).
pub fn prompt_sections_with(
    gates: SectionGates,
) -> Vec<(String, f64, String, Option<&'static str>)> {
    let SectionGates { terminals, web } = gates;
    let web_search = matches!(web, WebSection::SearchOnly | WebSection::Both);
    let web_fetch = matches!(web, WebSection::FetchOnly | WebSection::Both);
    let mut sections = vec![
        (
            "tool:bash".to_owned(),
            1000.0,
            crate::catalog_gen::BASH_SECTION_TEXT.to_owned(),
            Some("bash"),
        ),
        (
            "tool:pwsh".to_owned(),
            1010.0,
            crate::catalog_gen::PWSH_SECTION_TEXT.to_owned(),
            Some("pwsh"),
        ),
        (
            "tool:goal".to_owned(),
            2400.0,
            crate::schema::goal_section_text(crate::goal_tools::BAKED_BLOCKED_AFTER),
            Some("create_goal"),
        ),
        (
            "tool:jobs".to_owned(),
            1600.0,
            crate::catalog_gen::JOBS_SECTION_TEXT.to_owned(),
            Some("job_output"),
        ),
        (
            "tool:session-query".to_owned(),
            crate::session_query_tools::SECTION_ORDER,
            crate::catalog_gen::SESSION_QUERY_SECTION_TEXT.to_owned(),
            Some("session_search"),
        ),
    ];
    if web_search {
        sections.push((
            "tool:web_search".to_owned(),
            2000.0,
            crate::web_tools::web_search_section_text(web_fetch),
            Some("web_search"),
        ));
    }
    if web_fetch {
        sections.push((
            "tool:web_fetch".to_owned(),
            2100.0,
            crate::catalog_gen::WEB_FETCH_SECTION_TEXT.to_owned(),
            Some("web_fetch"),
        ));
    }
    if terminals {
        sections.push((
            "tool:pty".to_owned(),
            1700.0,
            crate::catalog_gen::PTY_SECTION_TEXT.to_owned(),
            // The presets that do not mount terminal tools mask
            // `terminal_open` through the managed allow table; gating the
            // guidance on it keeps those sessions guidance-free.
            Some("terminal_open"),
        ));
    }
    sections
}

/// Registers the dynamic `plan:policy` and `plan:status` sections (the dsh
/// `ctx.systemPrompt.section` text fns over the wire textProvider
/// endpoints; the deployment guidance renders only while plan mode is
/// entered or pending for the assembling session).
pub(super) fn register_plan_policy_section(link: &HostLink) -> Option<()> {
    step(
        link,
        fr_wire::services::system_prompt::SERVICE_NAME,
        fr_wire::services::system_prompt::METHOD_REGISTER_SECTION,
        serde_json::to_vec(&json!({
            "name": crate::plan_mode::POLICY_SECTION,
            "order": 500.0,
            "retirement": crate::plan_mode::POLICY_SECTION_RETIREMENT,
            "text": {
                "textProvider": {
                    "service": crate::service::SERVICE_NAME,
                    "method": crate::service::METHOD_PLAN_POLICY_SECTION,
                },
            },
        }))
        .ok()?
        .as_slice(),
    )?;
    step(
        link,
        fr_wire::services::system_prompt::SERVICE_NAME,
        fr_wire::services::system_prompt::METHOD_REGISTER_SECTION,
        serde_json::to_vec(&json!({
            "name": crate::plan_mode::STATUS_SECTION,
            "order": 501.0,
            "retirement": crate::plan_mode::STATUS_SECTION_RETIREMENT,
            "replacement": "",
            "text": {
                "textProvider": {
                    "service": crate::service::SERVICE_NAME,
                    "method": crate::service::METHOD_PLAN_STATUS_SECTION,
                },
            },
        }))
        .ok()?
        .as_slice(),
    )
}

/// Registers the dynamic `sidechat:policy` section (dsh
/// `registerSidechatPrompt`: order = `PLAN_POLICY` order + 2, retirement,
/// and the per-assembly text/replacement providers).
pub(super) fn register_sidechat_policy_section(link: &HostLink) -> Option<()> {
    step(
        link,
        fr_wire::services::system_prompt::SERVICE_NAME,
        fr_wire::services::system_prompt::METHOD_REGISTER_SECTION,
        serde_json::to_vec(&json!({
            "name": crate::service::SIDECHAT_SECTION_NAME,
            "order": 502.0,
            "retirement": crate::service::RETIREMENT_TEXT,
            "replacement": {
                "textProvider": {
                    "service": crate::service::SERVICE_NAME,
                    "method": crate::service::METHOD_SIDECHAT_REPLACEMENT_SECTION,
                },
            },
            "text": {
                "textProvider": {
                    "service": crate::service::SERVICE_NAME,
                    "method": crate::service::METHOD_SIDECHAT_POLICY_SECTION,
                },
            },
        }))
        .ok()?
        .as_slice(),
    )
}

/// Registers the two prompt sections (dsh `ctx.systemPrompt.section`).
pub(super) fn register_sections(
    link: &HostLink,
    web_config: &crate::web_config::WebConfig,
) -> Option<()> {
    for (name, order, text, requires_tool) in prompt_sections_for(web_config) {
        let mut body = serde_json::json!({
            "name": name,
            "order": order,
            "text": text,
        });
        // The tool-guidance gate: the section renders only for sessions
        // whose preset allows the tool (dsh mounts the tool plugin, hence
        // its section, per preset).
        if let Some(tool) = requires_tool {
            body["requiresTool"] = serde_json::Value::String(tool.to_owned());
        }
        step(
            link,
            fr_wire::services::system_prompt::SERVICE_NAME,
            fr_wire::services::system_prompt::METHOD_REGISTER_SECTION,
            serde_json::to_vec(&body).ok()?.as_slice(),
        )?;
    }
    Some(())
}

/// Registers the five self-held projections — the `todos` projection
/// (stateVersion 2), the `goal` projection (stateVersion 6), the timed
/// `userQuestions` projection (stateVersion 2), the `plan` projection
/// (stateVersion 3), and `sideConversations` — plus the host-only
/// `todoReminder` fold unit, then pushes each self-held cell's initial
/// (empty-log) state through the registry's `update` face. The 3A
/// push ruling: the registration carries no fold endpoint, so the
/// registry's state-of answers the pushed cell with no fold relay (the
/// prompt-assembly ring stays cut). (The `workingDirectory` projection
/// registers in its owner plugin since 18d.)
pub(super) fn register_projection(link: &HostLink) -> Option<()> {
    for (key, version, view) in [
        (
            crate::todo::PROJECTION_KEY,
            crate::todo::STATE_VERSION,
            crate::service::METHOD_TODOS_VIEW,
        ),
        (
            crate::goal::PROJECTION_KEY,
            crate::goal::STATE_VERSION,
            crate::service::METHOD_GOAL_VIEW,
        ),
        (
            crate::user_questions::PROJECTION_KEY,
            crate::user_questions::STATE_VERSION,
            crate::service::METHOD_USER_QUESTIONS_VIEW,
        ),
        (
            crate::plan_mode::PROJECTION_KEY,
            crate::plan_mode::STATE_VERSION,
            crate::service::METHOD_PLAN_VIEW,
        ),
        (
            crate::side_conversations::PROJECTION_KEY,
            crate::side_conversations::STATE_VERSION,
            crate::service::METHOD_SIDE_CONVERSATIONS_VIEW,
        ),
    ] {
        step(
            link,
            fr_wire::services::session_projections::SERVICE_NAME,
            fr_wire::services::session_projections::METHOD_REGISTER,
            serde_json::to_vec(&json!({
                "key": key,
                "stateVersion": version,
                "view": { "service": crate::service::SERVICE_NAME, "method": view },
            }))
            .ok()?
            .as_slice(),
        )?;
    }
    // The host-only `todoReminder` unit (dsh `stateVersion: 1`, no wire
    // view): a fold unit whose fold endpoint lives on this activation's
    // service face.
    step(
        link,
        fr_wire::services::session_projections::SERVICE_NAME,
        fr_wire::services::session_projections::METHOD_REGISTER,
        serde_json::to_vec(&json!({
            "key": crate::todo_reminder::PROJECTION_KEY,
            "stateVersion": crate::todo_reminder::STATE_VERSION,
            "fold": {
                "service": crate::service::SERVICE_NAME,
                "method": crate::service::METHOD_TODO_REMINDER_FOLD,
            },
            "eventTypes": [
                crate::todo::CHANGE_EVENT,
                fr_wire::event::event_type::USER_MESSAGE,
                fr_wire::event::event_type::ASSISTANT_MESSAGE,
            ],
            "dataFields": {
                crate::todo::CHANGE_EVENT: ["todos"],
                fr_wire::event::event_type::USER_MESSAGE: ["source"],
                fr_wire::event::event_type::ASSISTANT_MESSAGE: [],
            },
        }))
        .ok()?
        .as_slice(),
    )?;
    Some(())
}

/// How many projection-push refusals the activation reports before going
/// quiet (a persistently refused key must not flood the diagnostic sink).
pub(super) const MAX_PUSH_REFUSAL_REPORTS: usize = 3;

/// The process-wide push-refusal report counter.
pub(super) static PUSH_REFUSAL_REPORTS: std::sync::atomic::AtomicUsize =
    std::sync::atomic::AtomicUsize::new(0);

/// Pushes the full four-key state map through the registry's `update`
/// face (one require per key; the foldless registration's state face).
///
/// A per-key refusal is contained, not propagated. The push set is the
/// activation's own four keys, but the registry is a separate plugin: a
/// registration it dropped (an unloaded domain, a schema change between
/// builds) refuses that key while the rest stay live. Failing the whole
/// crossing there marked the durable session event lane as failed, which
/// is a much worse outcome than one stale cell — the next state-changing
/// event converges it and the operator gets the diagnostic below.
///
/// # Errors
///
/// Only a payload encode failure (unreachable: the payload is a plain JSON
/// object) answers `None`.
pub(super) fn push_projection_states(
    link: &HostLink,
    cells: &ProjectionCells,
    id: &str,
    seq: i64,
    seeded: Option<&Value>,
) -> Option<()> {
    push_projection_states_for(link, cells, id, seq, seeded, None)
}

/// Pushes the full four-key map for seeding, or only the changed keys for
/// one folded event (an event usually changes a single cell; sending the
/// other three as unchanged `update` frames is pure cross-plugin traffic).
pub(super) fn push_projection_states_for(
    link: &HostLink,
    cells: &ProjectionCells,
    id: &str,
    seq: i64,
    seeded: Option<&Value>,
    changes: Option<ProjectionChanges>,
) -> Option<()> {
    let views = cells.views();
    let mut batch = Vec::new();
    for (key, state) in cells.states() {
        if let Some(changes) = changes
            && !changes.includes(key)
        {
            continue;
        }
        let row_seq = seeded
            .and_then(|rows| rows.get(key))
            .and_then(|row| row.get("seq"))
            .and_then(Value::as_i64)
            .unwrap_or(seq);
        batch.push(json!({
            "key": key,
            "state": state,
            "view": views.get(key).cloned().unwrap_or(Value::Null),
            "seq": row_seq,
        }));
    }
    if batch.is_empty() {
        return Some(());
    }
    let payload = serde_json::to_vec(&json!({
        "id": id,
        "seq": seq,
        "changes": batch,
    }))
    .ok()?;
    if step(
        link,
        fr_wire::services::session_projections::SERVICE_NAME,
        fr_wire::services::session_projections::METHOD_UPDATE,
        &payload,
    )
    .is_none()
    {
        // Bounded: a persistently refused batch would otherwise print one
        // line per projected event (the same flood guard the connection's
        // undecodable-frame reports use).
        let seen = PUSH_REFUSAL_REPORTS.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        if seen < MAX_PUSH_REFUSAL_REPORTS {
            eprintln!(
                "fr: tools-builtin: projection update for session \"{id}\" was refused \
                 (the cells stay stale until the next state-changing event)"
            );
        }
    }
    Some(())
}

/// One registration-table row: the name, the composed facts, the five
/// endpoint selectors, the sibling-overlap flag, and the timeout.
pub(super) type RegistrationRow = (
    &'static str,
    String,
    Value,
    Value,
    bool,
    u32,
    u32,
    u32,
    u32,
    u32,
    Option<f64>,
    Option<u32>,
);

/// Registers the two finalize listeners (the dsh `finalizeContent` of
/// `job_output`/`job_kill`; the spill-listener registration shape over
/// the post-execute CPS face).
pub(super) fn register_finalize_listeners(link: &HostLink) -> Option<()> {
    for (method, tool_name) in [
        (crate::service::METHOD_JOB_OUTPUT_FINALIZE, "job_output"),
        (crate::service::METHOD_JOB_KILL_FINALIZE, "job_kill"),
    ] {
        step(
            link,
            fr_wire::services::tools::SERVICE_NAME,
            fr_wire::services::tools::METHOD_REGISTER_LISTENER,
            serde_json::to_vec(&json!({
                "stage": "post-execute",
                "tools": [tool_name],
                "endpoint": {
                    "service": crate::service::SERVICE_NAME,
                    "method": method,
                },
            }))
            .ok()?
            .as_slice(),
        )?;
    }
    // The six terminal tools share one finalizeContent (the dsh
    // shared const); the listener registers with the family.
    step(
        link,
        fr_wire::services::tools::SERVICE_NAME,
        fr_wire::services::tools::METHOD_REGISTER_LISTENER,
        serde_json::to_vec(&json!({
            "stage": "post-execute",
            "tools": crate::terminal_tools::TERMINAL_TOOL_NAMES,
            "endpoint": {
                "service": crate::service::SERVICE_NAME,
                "method": crate::service::METHOD_TERMINAL_FINALIZE,
            },
        }))
        .ok()?
        .as_slice(),
    )?;
    Some(())
}

/// Registers the two capped-result spill listeners (dsh
/// `ctx.on('tools/post-execute')` in the apply functions; the fr
/// tools-pipeline registration face).
pub(super) fn register_spill_listeners(link: &HostLink) -> Option<()> {
    for (method, tool_name) in [
        (crate::service::METHOD_GLOB_SPILL, "glob"),
        (crate::service::METHOD_GREP_SPILL, "grep"),
    ] {
        step(
            link,
            fr_wire::services::tools::SERVICE_NAME,
            fr_wire::services::tools::METHOD_REGISTER_LISTENER,
            serde_json::to_vec(&json!({
                "stage": "post-execute",
                "tools": [tool_name],
                "endpoint": {
                    "service": crate::service::SERVICE_NAME,
                    "method": method,
                },
            }))
            .ok()?
            .as_slice(),
        )?;
    }
    Some(())
}
