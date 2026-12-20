// Rust guideline compliant 2026-11-28
//! The C-ABI dylib plugin shell (PRD 4.5): the descriptor, the activation
//! config capture, and the service dispatch.
//!
//! The plugin provides `agent-default-model` and injects nothing: the
//! selection comes from the row config the loader hands `setup`, and the
//! service only answers reads, so the activation has no dependency edge and
//! therefore activates in every entry bundle (the dsh base row's reach).
//!
//! The activation declines fail-closed when the row config does not parse
//! (the fr-llm-retry judgment): an unreadable selection must not exist, since
//! every entry point would then create Agents with no route.

use dougong_abi::{
    ABI_VERSION, HostExports, PluginExports, STATUS_CAPACITY, STATUS_FAILED, STATUS_OK, write_out,
};
use serde_json::{Value, json};

use crate::core::{Selection, parse};
use crate::wire::{METHOD_CURRENT_SELECTION, METHOD_DESCRIBE, PLUGIN_NAME, SERVICE_NAME};

/// The descriptor the loader consumes: provides `agent-default-model`,
/// injects nothing, listens to nothing.
const DESCRIPTOR: &[u8] = concat!(
    "{\"name\":\"fr-agent-default-model\",\"version\":\"",
    env!("CARGO_PKG_VERSION"),
    "\",\"provide\":[\"agent-default-model\"],\"inject\":[],\"listen\":{}}"
)
.as_bytes();

/// The shell state: the resolved selection the row pinned.
#[derive(Debug)]
pub struct ShellState {
    selection: Selection,
}

impl ShellState {
    /// The shell over one resolved selection.
    #[must_use]
    pub const fn new(selection: Selection) -> Self {
        Self { selection }
    }

    /// Builds the shell from one activation config document (the loader's
    /// verbatim row config; empty or `null` yields the rail defaults).
    ///
    /// # Errors
    ///
    /// The config refusal text the activation reports.
    pub fn from_config(config: &[u8]) -> Result<Self, String> {
        let document: Value = if config.is_empty() {
            Value::Null
        } else {
            serde_json::from_slice(config)
                .map_err(|error| format!("{PLUGIN_NAME}: activation config is not JSON: {error}"))?
        };
        Ok(Self::new(parse(&document)?))
    }

    /// Serves one method invocation.
    ///
    /// # Errors
    ///
    /// An unknown method (the host surfaces it as the `{"error": <text>}`
    /// `STATUS_FAILED` detail).
    pub fn serve(&self, method: u32) -> Result<Value, String> {
        match method {
            METHOD_DESCRIBE => Ok(json!({
                "name": PLUGIN_NAME,
                "service": SERVICE_NAME,
                "abiVersion": ABI_VERSION,
            })),
            METHOD_CURRENT_SELECTION => Ok(self.selection.to_wire()),
            other => Err(format!("unknown {PLUGIN_NAME} method {other}")),
        }
    }
}

/// Writes the plugin display name into the host out-buffer.
unsafe extern "C" fn plugin_name(out: *mut u8, cap: usize, len: *mut usize) -> i32 {
    // SAFETY: the host guarantees a `cap`-sized out-buffer and a writable
    // `len` slot (export-table contract).
    if unsafe { write_out(PLUGIN_NAME.as_bytes(), out, cap, len) } {
        STATUS_OK
    } else {
        STATUS_CAPACITY
    }
}

/// Writes the plugin descriptor (name, version, provide, inject, listen).
unsafe extern "C" fn descriptor(out: *mut u8, cap: usize, len: *mut usize) -> i32 {
    // SAFETY: same host buffer contract as `plugin_name`.
    if unsafe { write_out(DESCRIPTOR, out, cap, len) } {
        STATUS_OK
    } else {
        STATUS_CAPACITY
    }
}

/// Allocates the plugin state from the activation config document.
///
/// Returns a null handle (a declined activation) when the config does not
/// parse; the ABI carries no refusal text, so the reason goes to stderr.
unsafe extern "C" fn setup(
    _host: *const HostExports,
    config: *const u8,
    config_len: usize,
) -> *mut std::os::raw::c_void {
    let bytes: &[u8] = if config_len == 0 || config.is_null() {
        &[]
    } else {
        // SAFETY: the vtable contract guarantees `config` is valid for
        // `config_len` readable bytes for this call.
        unsafe { fr_host_link::read_host_slice(config, config_len) }
    };
    match ShellState::from_config(bytes) {
        Ok(state) => Box::into_raw(Box::new(state)).cast::<std::ffi::c_void>(),
        Err(error) => {
            // A declined activation: the ABI has no refusal-text channel for
            // `setup`, so the reason goes to stderr (the dougong finding
            // "setup returned null" carries no detail).
            report_setup_failure(&error);
            std::ptr::null_mut()
        }
    }
}

/// Serves one provided-service method invocation.
unsafe extern "C" fn call(
    handle: *mut std::os::raw::c_void,
    method: u32,
    _in_data: *const u8,
    _in_len: usize,
    out: *mut u8,
    cap: usize,
    out_len: *mut usize,
) -> i32 {
    if handle.is_null() {
        return STATUS_FAILED;
    }
    // SAFETY: the handle was produced by `setup` and is valid until the
    // matching `teardown`; the host serializes calls per the export-table
    // contract.
    let state = unsafe { &*(handle.cast::<ShellState>()) };
    let reply = match state
        .serve(method)
        .and_then(|value| serde_json::to_vec(&value).map_err(|error| error.to_string()))
    {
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

/// No listeners are declared; the host never routes events here.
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
    // No listeners are declared; the host never routes events here.
    STATUS_FAILED
}

/// No waterfall participation; the host never routes continuations here.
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
    // No waterfall participation; the host never routes continuations here.
    STATUS_FAILED
}

/// Releases the plugin state; called exactly once per live handle.
unsafe extern "C" fn teardown(handle: *mut std::os::raw::c_void) {
    if handle.is_null() {
        return;
    }
    // SAFETY: the handle was produced by `setup` and torn down exactly once.
    drop(unsafe { Box::from_raw(handle.cast::<ShellState>()) });
}

/// Export table for the fr-agent-default-model dylib artifact; the host
/// resolves this symbol by name at load time.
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

/// Prints one single-line activation failure (the stderr face every plugin
/// shell shares; the boot diagnostics surface it in the activation report).
fn report_setup_failure(message: &str) {
    use std::io::Write as _;
    let _ = writeln!(
        std::io::stderr(),
        "{PLUGIN_NAME}: activation failed: {message}"
    );
}

#[cfg(test)]
mod tests {
    use super::{DESCRIPTOR, ShellState};
    use crate::core::{DEFAULT_MODEL, DEFAULT_PROVIDER};
    use crate::wire::{METHOD_CURRENT_SELECTION, METHOD_DESCRIBE, PLUGIN_NAME, SERVICE_NAME};
    use serde_json::Value;

    #[test]
    fn describe_reports_the_shell_metadata() {
        let state = ShellState::from_config(b"").expect("defaults");
        let value = state.serve(METHOD_DESCRIBE).expect("describe");
        assert_eq!(value["name"], PLUGIN_NAME);
        assert_eq!(value["service"], SERVICE_NAME);
        assert_eq!(value["abiVersion"], dougong_abi::ABI_VERSION);
    }

    #[test]
    fn descriptor_declares_no_dependency_edge() {
        let parsed: Value = serde_json::from_slice(DESCRIPTOR).expect("json");
        assert_eq!(parsed["name"], PLUGIN_NAME);
        assert_eq!(parsed["provide"], serde_json::json!([SERVICE_NAME]));
        assert_eq!(
            parsed["inject"],
            serde_json::json!([]),
            "the service carries no dependency edge so it activates in every bundle"
        );
        assert_eq!(parsed["listen"], serde_json::json!({}));
    }

    #[test]
    fn the_default_config_answers_the_rail_pair() {
        let state = ShellState::from_config(b"").expect("defaults");
        let value = state.serve(METHOD_CURRENT_SELECTION).expect("selection");
        assert_eq!(value["provider"], DEFAULT_PROVIDER);
        assert_eq!(value["model"], DEFAULT_MODEL);
        assert!(value.get("reasoningEffort").is_none());
    }

    #[test]
    fn the_row_config_answers_its_own_selection() {
        let state = ShellState::from_config(
            br#"{"provider":"openai","model":"gpt-5","reasoning-effort":"max"}"#,
        )
        .expect("declared config");
        let value = state.serve(METHOD_CURRENT_SELECTION).expect("selection");
        assert_eq!(value["provider"], "openai");
        assert_eq!(value["model"], "gpt-5");
        assert_eq!(value["reasoningEffort"], "max");
    }

    #[test]
    fn a_malformed_config_declines_activation() {
        let error = ShellState::from_config(br#"{"provider": 1}"#)
            .expect_err("non-string provider must refuse");
        assert!(error.contains("provider must be a string"), "{error}");
        let error = ShellState::from_config(b"not json").expect_err("bad JSON must refuse");
        assert!(error.contains("activation config is not JSON"), "{error}");
    }

    #[test]
    fn an_unknown_method_fails_closed() {
        let state = ShellState::from_config(b"").expect("defaults");
        let error = state.serve(42).expect_err("unknown method");
        assert!(
            error.contains("unknown fr-agent-default-model method 42"),
            "{error}"
        );
    }
}
