// Rust guideline compliant 2026-11-09
//! The C-ABI dylib shell for `fr-commands`: the `commands` service over
//! the dynamic channel, the activation-time event declaration, and the
//! registration-change notifications.

use dougong_abi::{
    ABI_VERSION, HostExports, PluginExports, STATUS_CAPACITY, STATUS_FAILED, STATUS_OK, write_out,
};
use serde_json::{Value, json};

use crate::execute::Executor;
use crate::types::CommandHost;

/// The provided service name.
pub const SERVICE_NAME: &str = "commands";

/// The dylib artifact's plugin name.
pub const PLUGIN_NAME: &str = "fr-commands";

/// The descriptor: the `commands` service provided, the seven consumed
/// seams injected, no listened events.
const DESCRIPTOR: &[u8] = concat!(
    "{\"name\":\"fr-commands\",\"version\":\"",
    env!("CARGO_PKG_VERSION"),
    "\",\"provide\":[\"commands\"],\"inject\":[\"agent\",\"session-persistence\",\
     \"attachments\",\"permission-presets\",\"compaction\",\"plan-mode\",\"goals\"],\
     \"listen\":{}}"
)
.as_bytes();

/// One copied host vtable (the require + emit arms).
#[derive(Clone, Copy)]
struct HostLink {
    host: HostExports,
}

impl std::fmt::Debug for HostLink {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("HostLink").finish_non_exhaustive()
    }
}

// SAFETY: the vtable contract allows require/emit from any plugin
// thread; the copy stays valid until this activation's `teardown`.
unsafe impl Send for HostLink {}
// SAFETY: see `Send` — every call goes through the same serialized host
// entry point.
unsafe impl Sync for HostLink {}

impl HostLink {
    /// Wraps one copied vtable.
    const fn new(host: HostExports) -> Self {
        Self { host }
    }

    /// Performs one synchronous cross-plugin call; a failed status
    /// returns the plugin's raw failure body.
    fn require(&self, service: &str, method: u32, payload: &[u8]) -> Result<Vec<u8>, String> {
        let mut cap = fr_wire::outbound::INITIAL_REPLY_CAPACITY;
        loop {
            let mut buf = vec![0_u8; cap];
            let mut len = 0_usize;
            // SAFETY: buffers are caller-owned per the export-table
            // contract.
            let status = unsafe {
                (self.host.require)(
                    self.host.host_handle,
                    service.as_ptr(),
                    service.len(),
                    method,
                    payload.as_ptr(),
                    payload.len(),
                    buf.as_mut_ptr(),
                    buf.len(),
                    &raw mut len,
                )
            };
            if status == dougong_abi::STATUS_CAPACITY {
                if cap >= fr_wire::outbound::MAX_REPLY_CAPACITY {
                    return Err(format!(
                        "reply still exceeds {} bytes",
                        fr_wire::outbound::MAX_REPLY_CAPACITY
                    ));
                }
                cap = cap.saturating_mul(2);
                continue;
            }
            buf.truncate(len);
            if status == STATUS_OK {
                return Ok(buf);
            }
            return Err(String::from_utf8_lossy(&buf).into_owned());
        }
    }

    /// Publishes one kernel event.
    fn emit(&self, event: &str, payload: &str) {
        // SAFETY: the vtable contract guarantees validity for this call;
        // byte-string arguments are read-only for the call's duration.
        let _status = unsafe {
            (self.host.emit)(
                self.host.host_handle,
                event.as_ptr(),
                event.len(),
                payload.as_ptr(),
                payload.len(),
            )
        };
    }
}

impl CommandHost for HostLink {
    fn append(&self, session: &str, event_type: &str, data: Value) -> Result<(), String> {
        let bytes = serde_json::to_vec(&json!({
            "id": session,
            "type": event_type,
            "data": data,
        }))
        .map_err(|error| format!("command append encode failed: {error}"))?;
        self.require(
            fr_wire::services::session_persistence::SERVICE_NAME,
            fr_wire::services::session_persistence::METHOD_SESSION_APPEND,
            &bytes,
        )
        .map(|_| ())
    }

    fn require(&self, service: &str, method: u32, payload: &[u8]) -> Result<Vec<u8>, String> {
        Self::require(self, service, method, payload)
    }

    fn emit(&self, event: &str, payload: &Value) {
        Self::emit(self, event, &payload.to_string());
    }
}

/// The shell state: the copied vtable and the command executor.
struct ShellState {
    link: HostLink,
    executor: Executor,
}

impl std::fmt::Debug for ShellState {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ShellState").finish_non_exhaustive()
    }
}

/// Declares the interaction event vocabulary (the idempotent ensure arm:
/// a re-activation in a shared process-wide vocabulary stays quiet).
///
/// # Errors
///
/// The persistence refusal text.
fn declare_events(link: &HostLink) -> Result<(), String> {
    let types = [
        "command/run",
        "command/done",
        crate::builtins::FEEDBACK_EVENT,
    ];
    let payload = serde_json::to_vec(&json!({ "types": types }))
        .map_err(|error| format!("event declaration encode failed: {error}"))?;
    link.require(
        fr_wire::services::session_persistence::SERVICE_NAME,
        fr_wire::services::session_persistence::METHOD_DECLARE_EVENT_TYPES_ENSURE,
        &payload,
    )
    .map(|_| ())
}

unsafe extern "C" fn plugin_name(out: *mut u8, cap: usize, len: *mut usize) -> i32 {
    // SAFETY: the host guarantees a `cap`-sized out-buffer and a writable
    // `len` slot (export-table contract).
    if unsafe { write_out(PLUGIN_NAME.as_bytes(), out, cap, len) } {
        STATUS_OK
    } else {
        STATUS_CAPACITY
    }
}

unsafe extern "C" fn descriptor(out: *mut u8, cap: usize, len: *mut usize) -> i32 {
    // SAFETY: same host buffer contract as `plugin_name`.
    if unsafe { write_out(DESCRIPTOR, out, cap, len) } {
        STATUS_OK
    } else {
        STATUS_CAPACITY
    }
}

unsafe extern "C" fn setup(
    host: *const HostExports,
    config: *const u8,
    config_len: usize,
) -> *mut std::os::raw::c_void {
    if host.is_null() {
        return std::ptr::null_mut();
    }
    let Some(web_commands) = read_web_commands(config, config_len) else {
        return std::ptr::null_mut();
    };
    // SAFETY: the host exports pointer is valid for the duration of
    // `setup`; the vtable is copied by value (v3 contract).
    let host = unsafe { *host };
    let link = HostLink::new(host);
    if declare_events(&link).is_err() {
        return std::ptr::null_mut();
    }
    let mut executor = Executor::new(true);
    // One registration-change notification per built-in (the dsh
    // `commands/change` broadcast; the payload is empty).
    let on_change = || {
        link.emit(fr_wire::services::events::EVENT_COMMANDS_CHANGE, "{}");
    };
    let registered = if web_commands {
        crate::builtins::register_builtins_with_web(executor.registry_mut(), on_change)
    } else {
        crate::builtins::register_builtins_with(executor.registry_mut(), on_change)
    };
    if registered.is_err() {
        return std::ptr::null_mut();
    }
    Box::into_raw(Box::new(ShellState { link, executor })).cast::<std::os::raw::c_void>()
}

/// Reads the `web-commands` switch (absent config means the column is off,
/// matching the TUI bundle where dsh mounts no `session-log-export`).
///
/// `None` (a refused read) declines activation: a config carrying the key
/// with a non-boolean value is a deployment error, not a silent default.
fn read_web_commands(config: *const u8, config_len: usize) -> Option<bool> {
    let bytes: &[u8] = if config.is_null() {
        b"null"
    } else {
        // SAFETY: the activation contract keeps `config` readable for this
        // call; absent config arrives as null (the fr-ptc judgment).
        unsafe { std::slice::from_raw_parts(config, config_len) }
    };
    let Ok(value) = serde_json::from_slice::<Value>(bytes) else {
        return None;
    };
    // The crate declares no fr-schema row (the config catalog records the
    // `absent` dump status), so the one switch is read directly here.
    match value.get("web-commands") {
        None => Some(false),
        Some(Value::Bool(flag)) => Some(*flag),
        Some(_) => None,
    }
}

unsafe extern "C" fn call(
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
    // SAFETY: the handle was produced by `setup` and stays alive until
    // `teardown` reclaims it (export-table contract).
    let state = unsafe { &*(handle.cast::<ShellState>()) };
    let payload: &[u8] = if in_len == 0 || in_data.is_null() {
        &[]
    } else {
        // SAFETY: `in_len` is nonzero and `in_data` non-null per the host
        // contract.
        unsafe { std::slice::from_raw_parts(in_data, in_len) }
    };
    let reply = match crate::service::serve(&state.executor, &state.link, method, payload) {
        Ok(reply) => reply,
        Err(message) => {
            let body = json!({ "error": message }).to_string();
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

const unsafe extern "C" fn on_event(
    _handle: *mut std::os::raw::c_void,
    _event: u32,
    _mode: u32,
    _in_data: *const u8,
    _in_len: usize,
    _next_available: u32,
    _out: *mut u8,
    _cap: usize,
    _out_len: *mut usize,
) -> i32 {
    STATUS_FAILED
}

const unsafe extern "C" fn on_next(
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

unsafe extern "C" fn teardown(handle: *mut std::os::raw::c_void) {
    if handle.is_null() {
        return;
    }
    // SAFETY: the handle was produced by `setup` and torn down exactly
    // once; no plugin-owned threads exist.
    drop(unsafe { Box::from_raw(handle.cast::<ShellState>()) });
}

/// Export table for the fr-commands dylib artifact.
#[cfg(feature = "plugin-export")]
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

#[cfg(test)]
mod tests {
    use super::DESCRIPTOR;
    use serde_json::Value;

    #[test]
    fn descriptor_declares_the_commands_face() {
        let parsed: Value = serde_json::from_slice(DESCRIPTOR).expect("descriptor json");
        assert_eq!(parsed["name"], serde_json::json!("fr-commands"));
        assert_eq!(parsed["provide"], serde_json::json!(["commands"]));
        assert_eq!(
            parsed["inject"],
            serde_json::json!([
                "agent",
                "session-persistence",
                "attachments",
                "permission-presets",
                "compaction",
                "plan-mode",
                "goals"
            ])
        );
        assert_eq!(parsed["listen"], serde_json::json!({}));
    }
}
