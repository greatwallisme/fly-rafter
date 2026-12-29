use super::{
    HostLink, METHOD_COMPACT_NOW, METHOD_DESCRIBE, SERVICE_NAME, ShellState, SpillArm, now_ms,
    on_event, on_next, serve_compact_now, serve_spill_endpoint, signed_cutoff,
};
use crate::config::resolve_config;
use crate::spill::SaveTextSpill;
use crate::spill_cleanup::gather_sweep_roots;
use crate::spill_cleanup::sweep_spill_roots;
use dougong_abi::ABI_VERSION;
use dougong_abi::PluginExports;
use dougong_abi::STATUS_CAPACITY;
use dougong_abi::STATUS_FAILED;
use dougong_abi::STATUS_OK;
use dougong_abi::write_out;

/// The dylib artifact's plugin name.
pub const PLUGIN_NAME: &str = "fr-compaction";

/// The descriptor the loader consumes: provides the `'compaction'` and
/// `'spill-store'` services (the fr-sandbox two-service precedent), injects
/// the consumed services (plus the `tools` face the spill endpoints
/// register into; the attachments and fs reads stay soft — the dsh
/// `ctx.get` absence arms), and listens for the four automatic-compaction
/// events. The version is sourced from crate metadata so it cannot drift
/// from the artifact.
pub(super) const DESCRIPTOR: &[u8] = concat!(
    "{\"name\":\"fr-compaction\",\"version\":\"",
    env!("CARGO_PKG_VERSION"),
    "\",\"provide\":[\"compaction\",\"spill-store\"],\"inject\":[\"llm\",",
    "\"token-meter\",\"session-persistence\",\"agent\",\"tools\"],",
    "\"listen\":{\"agent/pre-step\":1,\"agent/status\":2,\"session/event-assistant\":3,",
    "\"agent/request-finish\":4,\"session/disposed\":5}}"
)
.as_bytes();

/// Serves one `'compaction'` service method invocation (the pure JSON
/// face so the shell surface stays testable).
///
/// # Errors
///
/// Returns the failure text the host surfaces as `STATUS_FAILED`.
pub fn dispatch(method: u32, payload: &[u8], state: &mut ShellState) -> Result<Vec<u8>, String> {
    match method {
        METHOD_DESCRIBE => Ok(serde_json::to_vec(&serde_json::json!({
            "name": PLUGIN_NAME,
            "service": SERVICE_NAME,
            "abiVersion": ABI_VERSION,
        }))
        .unwrap_or_default()),
        METHOD_COMPACT_NOW => serve_compact_now(state, payload),
        fr_wire::services::compaction::METHOD_SPILL_POST_EXECUTE => {
            serve_spill_endpoint(state, payload, SpillArm::PostExecute)
        }
        fr_wire::services::compaction::METHOD_SPILL_DISPATCH_LOG => {
            serve_spill_endpoint(state, payload, SpillArm::DispatchLog)
        }
        fr_wire::services::spill_store::METHOD_SAVE_TEXT => {
            let save: SaveTextSpill = serde_json::from_slice(payload)
                .map_err(|error| format!("save-text payload is invalid: {error}"))?;
            let reference = crate::spill::SpillStore::save_text(&state.spill, &save)?;
            serde_json::to_vec(&reference)
                .map_err(|error| format!("save-text reply encode failed: {error}"))
        }
        _ => {
            let _ = payload;
            Err(format!("unknown compaction method {method}"))
        }
    }
}

/// One informational compaction log line (the dsh `ctx.logger.info`).
pub(super) fn log_info(_state: &ShellState, message: &str) {
    eprintln!("{message}");
}

/// One compaction warning (the dsh `ctx.logger.warn`).
pub(super) fn log_warn(_state: &ShellState, message: &str) {
    eprintln!("{message}");
}

/// The relay-side warning sink (no shell borrow crosses the thread).
pub(super) fn log_warn_global(message: &str) {
    eprintln!("{message}");
}

/// Runs the one-shot startup sweep (the dsh `runCleanup`): discover the
/// prior default roots plus the active root, sweep at the age cutoff.
/// Best-effort — every filesystem failure lands in the warn sink.
pub(super) fn run_startup_sweep(root: &std::path::Path, days: u64) {
    const MS_PER_DAY: u64 = 24 * 60 * 60 * 1000;
    let cutoff = now_ms().saturating_sub(days.saturating_mul(MS_PER_DAY));
    let warn = |message: &str| log_warn_global(message);
    let roots = gather_sweep_roots(root, &std::env::temp_dir(), &warn);
    sweep_spill_roots(&roots, signed_cutoff(cutoff), &warn);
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

/// Declares the compaction plugin's durable event types at activation (the
/// dsh `SessionEventMap` merge declares `compaction/start|summary|end|prune`).
/// The session read-path vocabulary gate refuses a stored log carrying an
/// undeclared required event type, so a compaction write that is never
/// declared makes the whole session unreadable (D21). The idempotent ENSURE
/// face tolerates a redundant re-activation declare.
///
/// # Errors
///
/// The declaration transport refusal (the caller aborts activation).
pub(super) fn declare_events(link: &HostLink) -> Result<(), String> {
    let types = [
        crate::types::event_type::START,
        crate::types::event_type::SUMMARY,
        crate::types::event_type::END,
        crate::types::event_type::PRUNE,
    ];
    let payload = serde_json::to_vec(&serde_json::json!({ "types": types }))
        .map_err(|error| format!("event declaration encode failed: {error}"))?;
    link.require(
        fr_wire::services::session_persistence::SERVICE_NAME,
        fr_wire::services::session_persistence::METHOD_DECLARE_EVENT_TYPES_ENSURE,
        &payload,
    )
    .map(|_| ())
}

pub(super) unsafe extern "C" fn setup(
    host: *const dougong_abi::HostExports,
    config: *const u8,
    config_len: usize,
) -> *mut std::os::raw::c_void {
    if host.is_null() {
        // Without the vtable the listeners cannot reach any consumed
        // service: fail the activation loudly instead of half-alive.
        return std::ptr::null_mut();
    }
    let config_bytes: &[u8] = if config.is_null() {
        b"null"
    } else {
        // SAFETY: the activation contract keeps `config` readable for
        // this call; absent config arrives as null (the fr-ptc judgment).
        unsafe { fr_host_link::read_host_slice(config, config_len) }
    };
    let Ok(config_value) = serde_json::from_slice::<serde_json::Value>(config_bytes) else {
        return std::ptr::null_mut();
    };
    if fr_schema::validate_plugin_config("fr-compaction", &config_value).is_err() {
        return std::ptr::null_mut();
    }
    let Ok(resolved) = resolve_config(&config_value) else {
        // A row the resolver refuses declines activation fail-closed.
        return std::ptr::null_mut();
    };
    // SAFETY: the host exports pointer is valid for the duration of
    // `setup`; the vtable is copied by value (v3 contract).
    let exports = unsafe { *host };
    let link = HostLink::new(exports);
    if let Err(error) = declare_events(&link) {
        // A session log carrying a compaction event must read back (D21):
        // refuse activation rather than write an undeclared event type. The
        // dougong ABI reports only "setup returned null", so the refusal
        // reason goes to stderr here.
        eprintln!("fr-compaction: activation refused: event-type declaration failed: {error}");
        return std::ptr::null_mut();
    }
    let mut state = ShellState::assembled(link, resolved);
    if let Err(error) = state.grant_spill_store() {
        eprintln!("fr-compaction: activation refused: spill-store grant failed: {error}");
        state.join_threads();
        return std::ptr::null_mut();
    }
    if let Err(error) = state.register_spill_endpoints() {
        eprintln!(
            "fr-compaction: spill endpoint registration failed: {error}; continuing without tools spill listeners"
        );
    }
    Box::into_raw(Box::new(state)).cast::<std::os::raw::c_void>()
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
    let payload: &[u8] = if in_len == 0 || in_data.is_null() {
        &[]
    } else {
        // SAFETY: `in_len` is nonzero and `in_data` non-null here, valid
        // for `in_len` readable bytes per the host contract.
        unsafe { fr_host_link::read_host_slice(in_data, in_len) }
    };
    let reply = match dispatch(method, payload, state) {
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

pub(super) unsafe extern "C" fn teardown(handle: *mut std::os::raw::c_void) {
    if handle.is_null() {
        return;
    }
    // SAFETY: the handle was produced by `setup` and torn down exactly once.
    let mut state = unsafe { Box::from_raw(handle.cast::<ShellState>()) };
    state.join_threads();
}

/// Export table for the fr-compaction dylib artifact; the host resolves
/// this symbol by name at load time.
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
