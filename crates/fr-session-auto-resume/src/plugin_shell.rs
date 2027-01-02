// Rust guideline compliant 2026-12-31
//! The C-ABI dylib shell for the session auto-resume plugin (dsh
//! `@deepseek-ai/dsh-session-auto-resume` Host half 1:1).
//!
//! `setup` validates the config, grants the projection relay and the Web API
//! access to the `sessionAutoResume` service, registers the host-only
//! `sessionAutoResumeTurn` projection unit, opens and validates the
//! `session_auto_resume` storage domain over the two-phase protocol, and
//! starts the [`crate::driver::Core`] threads. The `call` face serves the
//! projection fold endpoint, the watch stream open/poll pair, and `decide`.
//! `teardown` stops the core (joining every plugin-owned thread) and closes
//! the storage domain.

use std::ffi::c_void;
use std::sync::Arc;
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::time::Duration;

use dougong_abi::{
    ABI_VERSION, HostExports, STATUS_CAPACITY, STATUS_FAILED, STATUS_INACTIVE, STATUS_OK, write_out,
};
use fr_host_link::HostLink;
use fr_wire::services::{session_projections, storage_domain, web_api};
use serde_json::{Value, json};

use crate::domain::{
    CONFIG_PLUGIN_NAME, Config, DOMAIN_NAME, DOMAIN_VERSION, RUNNING_TABLE, RUNS_TABLE,
};
use crate::driver::Core;
use crate::outbound::{WireSeams, decode_config, decode_domain_snapshot};

/// The dylib artifact's plugin name.
pub const PLUGIN_NAME: &str = CONFIG_PLUGIN_NAME;

/// The provided service name (the dsh `ctx.sessionAutoResume` seam).
pub const SERVICE_NAME: &str = fr_wire::services::session_auto_resume::SERVICE_NAME;

/// Every service this artifact provides.
pub const PROVIDED_SERVICES: &[&str] = &[SERVICE_NAME];

/// Every service this artifact injects (descriptor static edges).
pub const INJECTED_SERVICES: &[&str] = &[
    "storage-domain",
    "session-projections",
    "session-persistence",
    "agent",
    "session-title",
];

/// The descriptor listen id for the targeted auto-resume event face.
const EVENT_SESSION_AUTO_RESUME: u32 = 1;

/// The `sessionAutoResume` service method selectors.
pub const METHOD_DESCRIBE: u32 = fr_wire::services::session_auto_resume::METHOD_DESCRIBE;
/// The projection fold endpoint selector.
pub const METHOD_FOLD: u32 = fr_wire::services::session_auto_resume::METHOD_FOLD;
/// The watch stream open selector.
pub const METHOD_WATCH_OPEN: u32 = fr_wire::services::session_auto_resume::METHOD_WATCH_OPEN;
/// The watch stream poll selector.
pub const METHOD_WATCH_POLL: u32 = fr_wire::services::session_auto_resume::METHOD_WATCH_POLL;
/// The decision unary selector.
pub const METHOD_DECIDE: u32 = fr_wire::services::session_auto_resume::METHOD_DECIDE;

/// The first `webApi` grant retry pause: the web bundle commits the API after
/// this optional row, so the grant lands once the API is committed.
const WEB_API_GRANT_INITIAL_INTERVAL: Duration = Duration::from_millis(10);
/// The `webApi` grant retry pause cap: the retry lane keeps polling for a
/// late-committed API without spinning and stops at teardown.
const WEB_API_GRANT_MAX_INTERVAL: Duration = Duration::from_millis(250);

/// The static descriptor the loader consumes.
fn descriptor_json() -> String {
    json!({
        "name": PLUGIN_NAME,
        "version": env!("CARGO_PKG_VERSION"),
        "provide": PROVIDED_SERVICES,
        "inject": INJECTED_SERVICES,
        "listen": {
            fr_wire::services::events::EVENT_SESSION_AUTO_RESUME: EVENT_SESSION_AUTO_RESUME,
        },
    })
    .to_string()
}

/// One activation's shell state.
pub struct ShellState {
    pub core: Core,
    link: Option<HostLink>,
    web_api_grant: WebApiGrant,
}

impl std::fmt::Debug for ShellState {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ShellState").finish_non_exhaustive()
    }
}

/// The background `webApi` grant lane: the Web API provider may commit long
/// after this plugin's setup returns (the web bundle mounts it later and a
/// loaded host can stretch activation past any fixed setup window), so an
/// uncommitted target keeps retrying with bounded backoff until the grant
/// lands or teardown stops the lane.
struct WebApiGrant {
    stop: Option<Sender<()>>,
    thread: Option<std::thread::JoinHandle<()>>,
}

impl WebApiGrant {
    const fn idle() -> Self {
        Self {
            stop: None,
            thread: None,
        }
    }

    fn start_retry(&mut self, link: HostLink) -> Result<(), String> {
        let (stop, stopped) = mpsc::channel::<()>();
        let thread = std::thread::Builder::new()
            .name("fr-session-auto-resume-web-grant".to_owned())
            .spawn(move || retry_web_api_grant(&link, &stopped))
            .map_err(|error| format!("webApi grant retry thread spawn failed: {error}"))?;
        self.stop = Some(stop);
        self.thread = Some(thread);
        Ok(())
    }

    fn stop_and_join(&mut self) {
        drop(self.stop.take());
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

impl Drop for WebApiGrant {
    fn drop(&mut self) {
        self.stop_and_join();
    }
}

fn report_setup_failure(message: &str) {
    use std::io::Write as _;
    let _ = writeln!(std::io::stderr(), "fr: {PLUGIN_NAME}: {message}");
}

/// Whether a refused grant only means the target provider is not committed
/// yet.
fn is_inactive_grant(error: &str) -> bool {
    error.contains(&format!("host status {STATUS_INACTIVE}"))
}

/// Attempts the `webApi` grant once. `Ok(true)` means granted, `Ok(false)`
/// means the Web API provider is not committed yet and the retry lane must
/// keep probing, and `Err` is a refusal no retry can fix.
fn try_grant_web_api(link: &HostLink) -> Result<bool, String> {
    match link.grant(web_api::SERVICE_NAME, SERVICE_NAME) {
        Ok(()) => Ok(true),
        Err(error) if is_inactive_grant(&error) => Ok(false),
        Err(error) => Err(format!("webApi grant failed: {error}")),
    }
}

/// Retries the `webApi` grant with bounded exponential backoff until it lands
/// or teardown closes the stop channel.
fn retry_web_api_grant(link: &HostLink, stop: &Receiver<()>) {
    let mut interval = WEB_API_GRANT_INITIAL_INTERVAL;
    loop {
        match stop.recv_timeout(interval) {
            Ok(()) | Err(RecvTimeoutError::Disconnected) => return,
            Err(RecvTimeoutError::Timeout) => {}
        }
        match try_grant_web_api(link) {
            Ok(true) => return,
            Ok(false) => {
                interval = interval.saturating_mul(2).min(WEB_API_GRANT_MAX_INTERVAL);
            }
            Err(error) => {
                report_setup_failure(&error);
                return;
            }
        }
    }
}

/// Wires one activation: grants, projection registration, the two-phase
/// domain open, and the core startup. When the Web API provider has not
/// committed yet, the grant lane retries in the background until it lands.
fn activate(link: HostLink, config: Config) -> Result<ShellState, String> {
    link.grant(session_projections::SERVICE_NAME, SERVICE_NAME)
        .map_err(|error| format!("projection relay grant failed: {error}"))?;
    let web_api_ready = try_grant_web_api(&link)?;
    let mut web_api_grant = WebApiGrant::idle();
    if !web_api_ready {
        web_api_grant.start_retry(link)?;
    }
    register_projection(&link)?;
    let loaded = open_domain(&link)?;
    let seams = Arc::new(WireSeams::new(link));
    let core = match Core::start(seams, config, &loaded) {
        Ok(core) => core,
        Err(error) => {
            let close = serde_json::to_vec(&json!({ "domain": DOMAIN_NAME }))
                .map_err(|encode| encode.to_string())?;
            let _ = link.require(
                storage_domain::SERVICE_NAME,
                storage_domain::METHOD_CLOSE,
                &close,
            );
            return Err(error);
        }
    };
    Ok(ShellState {
        core,
        link: Some(link),
        web_api_grant,
    })
}

fn register_projection(link: &HostLink) -> Result<(), String> {
    let registration = json!({
        "key": "sessionAutoResumeTurn",
        "stateVersion": 1,
        "fold": { "service": SERVICE_NAME, "method": METHOD_FOLD },
    });
    let bytes = serde_json::to_vec(&registration)
        .map_err(|error| format!("projection registration encode failed: {error}"))?;
    link.require(
        session_projections::SERVICE_NAME,
        session_projections::METHOD_REGISTER,
        &bytes,
    )
    .map(|_| ())
}

fn open_domain(link: &HostLink) -> Result<crate::driver::LoadedState, String> {
    let open = json!({
        "name": DOMAIN_NAME,
        "version": DOMAIN_VERSION,
        "tables": [RUNNING_TABLE, RUNS_TABLE],
        "hasGlobal": true,
    });
    let bytes =
        serde_json::to_vec(&open).map_err(|error| format!("domain open encode failed: {error}"))?;
    let reply = link.require(
        storage_domain::SERVICE_NAME,
        storage_domain::METHOD_OPEN,
        &bytes,
    )?;
    let snapshot: Value = serde_json::from_slice(&reply)
        .map_err(|error| format!("domain open snapshot decode failed: {error}"))?;
    match decode_domain_snapshot(&snapshot) {
        Ok(loaded) => {
            let commit = serde_json::to_vec(&json!({ "name": DOMAIN_NAME }))
                .map_err(|error| format!("domain commit encode failed: {error}"))?;
            link.require(
                storage_domain::SERVICE_NAME,
                storage_domain::METHOD_COMMIT,
                &commit,
            )?;
            Ok(loaded)
        }
        Err(error) => {
            let refuse = serde_json::to_vec(&json!({ "name": DOMAIN_NAME }))
                .map_err(|encode| encode.to_string())?;
            let _ = link.require(
                storage_domain::SERVICE_NAME,
                storage_domain::METHOD_REFUSE,
                &refuse,
            );
            Err(format!(
                "session_auto_resume domain validation refused: {error}"
            ))
        }
    }
}

pub unsafe extern "C" fn plugin_name(out: *mut u8, cap: usize, len: *mut usize) -> i32 {
    // SAFETY: host buffer contract.
    if unsafe { write_out(PLUGIN_NAME.as_bytes(), out, cap, len) } {
        STATUS_OK
    } else {
        STATUS_CAPACITY
    }
}

pub unsafe extern "C" fn descriptor(out: *mut u8, cap: usize, len: *mut usize) -> i32 {
    let text = descriptor_json();
    // SAFETY: host buffer contract.
    if unsafe { write_out(text.as_bytes(), out, cap, len) } {
        STATUS_OK
    } else {
        STATUS_CAPACITY
    }
}

pub unsafe extern "C" fn setup(
    host: *const HostExports,
    config: *const u8,
    config_len: usize,
) -> *mut c_void {
    if host.is_null() {
        report_setup_failure("activation declined (null host vtable)");
        return std::ptr::null_mut();
    }
    // SAFETY: the host vtable pointer is valid for this call; the copy stays
    // callable until teardown returns.
    let link = HostLink::new(unsafe { *host });
    let config_bytes: &[u8] = if config.is_null() || config_len == 0 {
        b"null"
    } else {
        // SAFETY: the activation contract keeps config readable for this call.
        unsafe { fr_host_link::read_host_slice(config, config_len) }
    };
    let config = match decode_config(config_bytes) {
        Ok(config) => config,
        Err(error) => {
            report_setup_failure(&error);
            return std::ptr::null_mut();
        }
    };
    match activate(link, config) {
        Ok(state) => Box::into_raw(Box::new(state)).cast::<c_void>(),
        Err(error) => {
            report_setup_failure(&error);
            std::ptr::null_mut()
        }
    }
}

/// Serves one inbound method invocation against the shell state.
pub fn serve(state: &ShellState, method: u32, payload: &[u8]) -> Result<Vec<u8>, String> {
    match method {
        METHOD_DESCRIBE => serde_json::to_vec(&json!({
            "name": PLUGIN_NAME,
            "service": SERVICE_NAME,
            "abiVersion": ABI_VERSION,
        }))
        .map_err(|error| format!("describe encode failed: {error}")),
        METHOD_FOLD => crate::driver::fold_turn_state_payload(payload),
        METHOD_WATCH_OPEN => state
            .core
            .watch_open()
            .and_then(|value| serde_json::to_vec(&value).map_err(|error| error.to_string())),
        METHOD_WATCH_POLL => {
            let request: Value = serde_json::from_slice(payload)
                .map_err(|error| format!("watch-poll payload must be JSON: {error}"))?;
            let cursor = request
                .get("cursor")
                .and_then(Value::as_u64)
                .ok_or_else(|| "watch-poll payload requires an integer cursor".to_owned())?;
            serde_json::to_vec(&state.core.watch_poll(cursor))
                .map_err(|error| format!("watch-poll reply encode failed: {error}"))
        }
        METHOD_DECIDE => {
            let request: Value = serde_json::from_slice(payload)
                .map_err(|error| format!("decide payload must be JSON: {error}"))?;
            state.core.decide(&request)?;
            serde_json::to_vec(&json!({}))
                .map_err(|error| format!("decide reply encode failed: {error}"))
        }
        other => Err(format!("unknown {PLUGIN_NAME} method {other}")),
    }
}

pub unsafe extern "C" fn call(
    handle: *mut c_void,
    method: u32,
    in_data: *const u8,
    in_len: usize,
    out: *mut u8,
    out_cap: usize,
    out_len: *mut usize,
) -> i32 {
    if handle.is_null() {
        return STATUS_FAILED;
    }
    let payload: &[u8] = if in_len == 0 || in_data.is_null() {
        &[]
    } else {
        // SAFETY: `in_len` is nonzero and `in_data` is non-null, valid for
        // `in_len` readable bytes per the host contract.
        unsafe { fr_host_link::read_host_slice(in_data, in_len) }
    };
    // SAFETY: the handle was produced by `setup` and is valid until the
    // matching `teardown`; the host serializes calls per the contract.
    let state = unsafe { &*(handle.cast::<ShellState>()) };
    match serve(state, method, payload) {
        Ok(reply) => {
            // SAFETY: host buffer contract.
            if unsafe { write_out(&reply, out, out_cap, out_len) } {
                STATUS_OK
            } else {
                STATUS_CAPACITY
            }
        }
        Err(text) => {
            let body = json!({ "error": text }).to_string();
            // SAFETY: host buffer contract.
            let _ = unsafe { write_out(body.as_bytes(), out, out_cap, out_len) };
            STATUS_FAILED
        }
    }
}

/// Runs one serial event listener crossing: parses the payload and feeds the
/// core's observer fast path (no cross-plugin call).
pub fn handle_event(state: &ShellState, event: u32, payload: &[u8]) {
    if event != EVENT_SESSION_AUTO_RESUME {
        return;
    }
    let Ok(value) = serde_json::from_slice::<Value>(payload) else {
        return;
    };
    state.core.observe(&value);
}

pub unsafe extern "C" fn on_event(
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
    let payload: &[u8] = if in_len == 0 || in_data.is_null() {
        &[]
    } else {
        // SAFETY: `in_len` is nonzero and `in_data` is non-null, valid for
        // `in_len` readable bytes per the host contract.
        unsafe { fr_host_link::read_host_slice(in_data, in_len) }
    };
    // SAFETY: the handle was produced by `setup` and is valid until teardown.
    let state = unsafe { &*(handle.cast::<ShellState>()) };
    handle_event(state, event, payload);
    // Serial chains hand each listener's return to the next: echo the payload.
    // SAFETY: host buffer contract.
    if unsafe { write_out(payload, out, cap, out_len) } {
        STATUS_OK
    } else {
        STATUS_CAPACITY
    }
}

pub const unsafe extern "C" fn on_next(
    _handle: *mut c_void,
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

pub unsafe extern "C" fn teardown(handle: *mut c_void) {
    if handle.is_null() {
        return;
    }
    // SAFETY: the handle was produced by `setup` and torn down exactly once.
    let mut state = unsafe { Box::from_raw(handle.cast::<ShellState>()) };
    // Stop the grant lane before any host vtable call would outlive teardown.
    state.web_api_grant.stop_and_join();
    state.core.shutdown();
    if let Some(link) = state.link
        && let Ok(payload) = serde_json::to_vec(&json!({ "domain": DOMAIN_NAME }))
        && let Err(error) = link.require(
            storage_domain::SERVICE_NAME,
            storage_domain::METHOD_CLOSE,
            &payload,
        )
    {
        use std::io::Write as _;
        let _ = writeln!(
            std::io::stderr(),
            "fr: {PLUGIN_NAME}: domain close failed: {error}"
        );
    }
    drop(state);
}

#[cfg(test)]
mod tests;
