use super::{
    METHOD_FOLD, METHOD_FOLD_INBOX, ParentStartupDriver, SessionMailbox, SessionMap, ShellState,
    dispatch_lifecycle, dispatch_routed, dispose_session_record, handle_chunk_ready,
    handle_tools_settled, is_realm_child_config,
};
use crate::outbound::Outbound;
use dougong_abi::HostExports;
use dougong_abi::STATUS_CAPACITY;
use dougong_abi::STATUS_FAILED;
use dougong_abi::STATUS_OK;
use dougong_abi::write_out;
use std::collections::HashMap;
use std::sync::Arc;
use std::sync::Mutex;

/// The dylib artifact's plugin name.
pub const PLUGIN_NAME: &str = "fr-agent-loop";

/// Event id the descriptor's listen map binds to `llm/chunk-ready`.
pub const EV_CHUNK_READY: u32 = 1;

/// The provider stream notification event name (Q84-B2).
pub const EVENT_CHUNK_READY: &str = "llm/chunk-ready";

/// Event id the descriptor's listen map binds to `tools/settled`.
pub const EV_TOOLS_SETTLED: u32 = 2;

/// The tool settle notification event name (the Q84-B2 pattern applied to
/// the tools fabric; the tools service emits it from its dispatch worker).
pub const EVENT_TOOLS_SETTLED: &str = "tools/settled";

/// The descriptor the loader consumes: provides the `agent` service,
/// injects the seven consumed services, listens for the provider stream
/// and tool settle notifications. The version is sourced from crate
/// metadata so it cannot drift from the artifact.
pub(super) const DESCRIPTOR: &[u8] = concat!(
    "{\"name\":\"fr-agent-loop\",\"version\":\"",
    env!("CARGO_PKG_VERSION"),
    "\",\"provide\":[\"agent\"],\"inject\":[\"llm\",\"tools\",\"system-prompt\",",
    "\"session-persistence\",\"session-projections\",\"skills\",\"agentPresets\"],\"listen\":{\"llm/chunk-ready\":1,\"tools/settled\":2}}"
)
.as_bytes();

/// Broadcasts shutdown to every session mailbox, then joins every loop
/// thread. The broadcast happens before the joins so a parked driver
/// observes the flag and exits instead of keeping the join waiting; a
/// driver that panicked is already loud, so its join result is dropped
/// rather than re-panicking through teardown.
///
/// # Panics
///
/// Panics if either lock is poisoned (a holder panicked).
pub(super) fn shutdown_and_join(
    map: &SessionMap,
    drivers: &Mutex<HashMap<String, std::thread::JoinHandle<()>>>,
) {
    let mailboxes: Vec<Arc<SessionMailbox>> = map
        .sessions
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .values()
        .cloned()
        .collect();
    for mailbox in &mailboxes {
        mailbox.request_shutdown();
    }
    let drained: Vec<(String, std::thread::JoinHandle<()>)> = drivers
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .drain()
        .collect();
    let mut session_ids: Vec<String> = Vec::with_capacity(drained.len());
    for (session_id, driver) in drained {
        let _joined = driver.join();
        session_ids.push(session_id);
    }
    // Teardown runs the same disposal tail per session as the dispose arm:
    // the drivers are joined, so the store entries can retire and their
    // write leases release. A failure has no live consumer left; the
    // plugin's own warn face is the only sink.
    for session_id in &session_ids {
        if let Err(error) = dispose_session_record(map.outbound, session_id) {
            eprintln!("fr: agent-loop: teardown: {error}");
        }
    }
}

pub(super) unsafe extern "C" fn plugin_name(out: *mut u8, cap: usize, len: *mut usize) -> i32 {
    // SAFETY: the host guarantees a `cap`-sized out-buffer and a writable
    // `len` slot (export-table contract).
    if unsafe { write_out(PLUGIN_NAME.as_bytes(), out, cap, len) } {
        STATUS_OK
    } else {
        STATUS_CAPACITY
    }
}

pub(super) unsafe extern "C" fn descriptor(out: *mut u8, cap: usize, len: *mut usize) -> i32 {
    // SAFETY: same host buffer contract as `plugin_name`.
    if unsafe { write_out(DESCRIPTOR, out, cap, len) } {
        STATUS_OK
    } else {
        STATUS_CAPACITY
    }
}

// ABI v3 hands the outbound `HostExports` vtable here. Unlike the
// fr-session and provider shells, this plugin consumes outbound calls, so
// the vtable is copied by value and retained for the activation's
// lifetime; every thread holding a copy (or an `Outbound` built from it)
// is joined before `teardown` returns (v3 thread discipline).
pub(super) unsafe extern "C" fn setup(
    host: *const HostExports,
    config: *const u8,
    config_len: usize,
) -> *mut std::os::raw::c_void {
    let mut startup_agents: Vec<crate::configured_agents::ConfiguredAgent> = Vec::new();
    let mut realm_child = false;
    if !host.is_null() {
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
        if fr_schema::validate_plugin_config("fr-agent-loop", &config_value).is_err() {
            return std::ptr::null_mut();
        }
        realm_child = is_realm_child_config(&config_value);
        // The configured-agents startup table (dsh agent-loop
        // index.ts:365-372: launcher identities applied, then the
        // identity constraints validated — all before any registration
        // below, so a rejected constructor leaves nothing behind).
        let Ok(table) = crate::configured_agents::parse(&config_value) else {
            return std::ptr::null_mut();
        };
        startup_agents = match table.launcher_identities {
            Some(identities) => {
                crate::configured_agents::apply_launcher_identities(table.agents, &identities)
            }
            None => table.agents,
        };
        if let Err(error) = crate::configured_agents::validate(&startup_agents) {
            eprintln!("fr-agent-loop: {error}");
            return std::ptr::null_mut();
        }
    }
    if host.is_null() {
        // Without the vtable the loop threads cannot reach any consumed
        // service: fail the activation loudly instead of half-alive.
        return std::ptr::null_mut();
    }
    // SAFETY: the host exports pointer is valid for the duration of
    // `setup`; the vtable is copied by value (v3 contract).
    let host = unsafe { *host };
    let outbound = Outbound::new(host);
    // The D31 grants that close the skills declaration cycle: this
    // activation now declares `skills` (provided by fr-tools-builtin), so
    // the two consumers that used to declare `agent` in reverse —
    // fr-tools-builtin (completion notices) and fr-working-directory
    // (agent inject) — receive the capability through this grant instead.
    // The targets are committed by the inject chain (skills →
    // tools-builtin → working-directory), so the timing holds.
    for target in ["builtin-tools", "working-directory", "approval"] {
        if let Err(error) = outbound.grant(target, fr_wire::services::agent::SERVICE_NAME) {
            eprintln!("fr-agent-loop: grant {target} <- agent failed: {error:?}");
            return std::ptr::null_mut();
        }
    }
    // The projection registrations (the 2026-11-12 assembly-gap fix; dsh
    // agent-loop/index.ts:378-380 registers the same pair at activation).
    // The relay cold-folds through this activation's fold endpoints, so
    // the fold-call grant rides the committed inject — session-projections
    // resolves before setup runs (the presets grant is the precedent).
    if let Err(error) = outbound.grant(
        fr_wire::services::session_projections::SERVICE_NAME,
        fr_wire::services::agent::SERVICE_NAME,
    ) {
        eprintln!("fr-agent-loop: grant session-projections <- agent failed: {error:?}");
        return std::ptr::null_mut();
    }
    if !realm_child {
        for registration in crate::fold_endpoint::registrations(
            METHOD_FOLD,
            METHOD_FOLD_INBOX,
            crate::model_selection::METHOD_FOLD_MODEL_SELECTION,
        ) {
            let Ok(bytes) = serde_json::to_vec(&registration) else {
                return std::ptr::null_mut();
            };
            if let Err(error) = outbound.require(
                fr_wire::services::session_projections::SERVICE_NAME,
                fr_wire::services::session_projections::METHOD_REGISTER,
                &bytes,
            ) {
                eprintln!("fr-agent-loop: projection register failed: {error:?}");
                return std::ptr::null_mut();
            }
        }
        // Declare the loop's durable extension events to the process-wide
        // vocabulary aggregate. Parent and realm children share one global
        // session service, so only the root activation needs this
        // idempotent ensure; a child skips the cross-plugin require (see
        // REALM_CHILD_CONFIG).
        let declare = serde_json::json!({
            "types": ["agent/inbox/spliced", fr_wire::event::event_type::MODEL_SELECTION],
        });
        if let Ok(bytes) = serde_json::to_vec(&declare)
            && let Err(_error) = outbound.require(
                fr_wire::services::session_persistence::SERVICE_NAME,
                fr_wire::services::session_persistence::METHOD_DECLARE_EVENT_TYPES_ENSURE,
                &bytes,
            )
        {
            return std::ptr::null_mut();
        }
    }
    let state = Box::new(ShellState::new(outbound));
    if !startup_agents.is_empty() {
        // The configured-agents startup thread (the 36e Q2a ruling; dsh
        // runs the same arms as constructor-tracked startup tasks). The
        // child activations receive no config (the kernel activates
        // realm children with `None`), so only the root activation ever
        // spawns this thread.
        let shared = Arc::clone(&state.shared);
        let handle = std::thread::spawn(move || {
            let driver = ParentStartupDriver {
                outbound,
                shared: &shared,
            };
            crate::configured_agents::run_startup(&startup_agents, &driver);
        });
        *state
            .startup_thread
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = Some(handle);
    }
    Box::into_raw(state).cast::<std::os::raw::c_void>()
}

pub(super) unsafe extern "C" fn call(
    handle: *mut std::os::raw::c_void,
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
    // SAFETY: the host passes back a handle previously returned by `setup`
    // and not yet released via `teardown`.
    let state = unsafe { &mut *(handle.cast::<ShellState>()) };
    // The host contract delivers `in_data` valid for `in_len` readable
    // bytes; an empty payload arrives as null/0 and never dereferences the
    // pointer, which `from_raw_parts` requires non-null even for a
    // zero-length slice.
    let payload: &[u8] = if in_len == 0 || in_data.is_null() {
        &[]
    } else {
        // SAFETY: `in_len` is nonzero and `in_data` non-null here, valid
        // for `in_len` readable bytes per the host contract.
        unsafe { fr_host_link::read_host_slice(in_data, in_len) }
    };
    let reply = match dispatch_lifecycle(method, payload, state)
        .unwrap_or_else(|| dispatch_routed(method, payload, state))
    {
        Ok(reply) => reply,
        Err(message) => {
            let body = serde_json::json!({ "error": message }).to_string();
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

// The two listened events (`llm/chunk-ready`, `tools/settled` — both
// emit dispatch): raise the one-bit wake and return. No `require`, no
// blocking — the on-event fast-path invariant.
pub(super) unsafe extern "C" fn on_event(
    handle: *mut std::os::raw::c_void,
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
    let state = unsafe { &mut *(handle.cast::<ShellState>()) };
    // Same empty-payload shape as `call` (null/0 pairs).
    let payload: &[u8] = if in_len == 0 || in_data.is_null() {
        &[]
    } else {
        // SAFETY: `in_len` is nonzero and `in_data` non-null here, valid
        // for `in_len` readable bytes per the host contract.
        unsafe { fr_host_link::read_host_slice(in_data, in_len) }
    };
    let handled = match event {
        EV_CHUNK_READY => handle_chunk_ready(payload, &state.sessions),
        EV_TOOLS_SETTLED => handle_tools_settled(payload, &state.sessions),
        _ => return STATUS_FAILED,
    };
    match handled {
        Ok(()) => {
            // SAFETY: host buffer contract; an empty JSON object reply.
            if unsafe { write_out(b"{}", out, cap, out_len) } {
                STATUS_OK
            } else {
                STATUS_CAPACITY
            }
        }
        Err(message) => {
            let body = serde_json::json!({ "error": message }).to_string();
            // SAFETY: host buffer contract.
            let _ = unsafe { write_out(body.as_bytes(), out, cap, out_len) };
            STATUS_FAILED
        }
    }
}

// No waterfall listeners are declared, so the host never defers into
// `on_next`.
pub(super) const unsafe extern "C" fn on_next(
    _handle: *mut std::os::raw::c_void,
    _event: u32,
    _chain_status: i32,
    _data: *const u8,
    _len: usize,
    _out: *mut u8,
    _cap: usize,
    _out_len: *mut usize,
) -> i32 {
    STATUS_FAILED
}

pub(super) unsafe extern "C" fn teardown(handle: *mut std::os::raw::c_void) {
    if handle.is_null() {
        return;
    }
    // SAFETY: the handle was produced by `setup` and torn down exactly once.
    let state = unsafe { Box::from_raw(handle.cast::<ShellState>()) };
    // The startup gate stops first (late failure reports are suppressed,
    // drain waiters wake), then the startup thread joins before the state
    // (and with it the vtable) is released (the v3 UB discipline).
    state.shared.startup.stop();
    let startup = state
        .startup_thread
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .take();
    if let Some(handle) = startup {
        let _joined = handle.join();
    }
    shutdown_and_join(&state.sessions, &state.drivers);
    // The preset-mount threads join here (the vtable UB discipline): the
    // latch flips first so a mount still racing the attach window skips
    // instead of requiring into the freeing activation, then the handles
    // join bounded by their own require completion.
    state
        .mount_shutdown
        .store(true, std::sync::atomic::Ordering::Release);
    if let Ok(mut handles) = state.mount_handles.lock() {
        for handle in handles.drain(..) {
            let _joined = handle.join();
        }
    }
}
