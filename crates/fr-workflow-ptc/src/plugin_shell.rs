// Rust guideline compliant 2026-12-18
//! The C-ABI dylib shell for the workflow engine plugin.

use std::ffi::c_void;
use std::sync::Arc;

use dougong_abi::{HostExports, STATUS_CAPACITY, STATUS_FAILED, STATUS_OK, write_out};
use fr_wire::services::{jobs, ptc_runtime, session_persistence, workflow as workflow_wire};
use serde_json::{Value, json};

use crate::config::RowConfig;
use crate::engine::{Engine, ResolvedConfig};
use crate::outbound::Outbound;

/// The plugin name (the loader row and schema key).
pub const PLUGIN_NAME: &str = "fr-workflow-ptc";

/// The static descriptor the loader consumes.
const DESCRIPTOR: &str = concat!(
    "{\"name\":\"fr-workflow-ptc\",\"version\":\"",
    env!("CARGO_PKG_VERSION"),
    "\",\"provide\":[\"workflowEngine\"],\"inject\":[",
    "\"subagents\",\"ptcRuntime\",\"sandbox-policy\",\"working-directory\",",
    "\"session-persistence\",\"jobs\"],\"listen\":{}}"
);

/// Services that invoke the engine through the dynamic channel: the PTC
/// runtime for guest bindings and the jobs service for background-job kills.
const GRANT_TARGETS: [&str; 2] = [ptc_runtime::SERVICE_NAME, jobs::SERVICE_NAME];

/// The state the host setup handle points at.
struct ShellState {
    engine: Arc<Engine>,
}

/// Writes the plugin name.
///
/// # Safety
///
/// The caller upholds the dougong out-buffer contract.
pub(crate) unsafe extern "C" fn name(out: *mut u8, cap: usize, len: *mut usize) -> i32 {
    // SAFETY: host buffer contract.
    if unsafe { write_out(PLUGIN_NAME.as_bytes(), out, cap, len) } {
        STATUS_OK
    } else {
        STATUS_CAPACITY
    }
}

/// Writes the static descriptor.
///
/// # Safety
///
/// The caller upholds the dougong out-buffer contract.
pub(crate) unsafe extern "C" fn descriptor(out: *mut u8, cap: usize, len: *mut usize) -> i32 {
    // SAFETY: host buffer contract.
    if unsafe { write_out(DESCRIPTOR.as_bytes(), out, cap, len) } {
        STATUS_OK
    } else {
        STATUS_CAPACITY
    }
}

/// The activation entry: validates config, checks the PTC runtime language,
/// declares the durable record vocabulary, and builds the engine.
///
/// # Safety
///
/// The host passes a valid vtable pointer and a readable config range.
pub(crate) unsafe extern "C" fn setup(
    host: *const HostExports,
    config: *const u8,
    config_len: usize,
) -> *mut c_void {
    if host.is_null() {
        return std::ptr::null_mut();
    }
    let config_bytes: &[u8] = if config.is_null() {
        b"null"
    } else {
        // SAFETY: the activation contract keeps config readable for this call.
        unsafe { fr_host_link::read_host_slice(config, config_len) }
    };
    let Ok(config_value) = serde_json::from_slice::<Value>(config_bytes) else {
        eprintln!("fr: {PLUGIN_NAME}: activation refused: config is not JSON");
        return std::ptr::null_mut();
    };
    if let Err(error) = fr_schema::validate_plugin_config(PLUGIN_NAME, &config_value) {
        eprintln!("fr: {PLUGIN_NAME}: activation refused: config schema: {error}");
        return std::ptr::null_mut();
    }
    let row = match RowConfig::parse(config_bytes) {
        Ok(row) => row,
        Err(error) => {
            eprintln!("fr: {PLUGIN_NAME}: activation refused: {error}");
            return std::ptr::null_mut();
        }
    };
    // SAFETY: the host exports pointer is valid for setup; the vtable is
    // copied by value.
    let exports = unsafe { *host };
    let outbound = Outbound::new(exports);
    match outbound.require_json(
        ptc_runtime::SERVICE_NAME,
        ptc_runtime::METHOD_DESCRIBE,
        &json!({}),
    ) {
        Ok(reply) if reply.get("language").and_then(Value::as_str) == Some("typescript") => {}
        Ok(_) => {
            eprintln!(
                "fr: {PLUGIN_NAME}: activation refused: workflow-ptc requires the Node TypeScript PTC runtime"
            );
            return std::ptr::null_mut();
        }
        Err(error) => {
            eprintln!("fr: {PLUGIN_NAME}: activation refused: ptcRuntime: {error}");
            return std::ptr::null_mut();
        }
    }
    if let Err(error) = outbound.require_json(
        session_persistence::SERVICE_NAME,
        session_persistence::METHOD_DECLARE_EVENT_TYPES_ENSURE,
        &json!({ "types": fr_wire::services::workflow::RECORD_TYPES }),
    ) {
        eprintln!("fr: {PLUGIN_NAME}: activation refused: declare event types: {error}");
        return std::ptr::null_mut();
    }
    for target in GRANT_TARGETS {
        if let Err(error) = outbound.grant(target, workflow_wire::SERVICE_NAME) {
            eprintln!(
                "fr: {PLUGIN_NAME}: activation refused: grant workflowEngine to {target}: {error}"
            );
            return std::ptr::null_mut();
        }
    }
    let engine = Arc::new(Engine::new(ResolvedConfig::from(row), outbound));
    Box::into_raw(Box::new(ShellState { engine })).cast::<c_void>()
}

/// Serves one provided-service method.
///
/// # Safety
///
/// The handle and buffers follow the dougong export contract.
pub(crate) unsafe extern "C" fn call(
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
    let payload: &[u8] = if in_len == 0 || in_data.is_null() {
        &[]
    } else {
        // SAFETY: in_len is nonzero and in_data is valid for in_len bytes.
        unsafe { fr_host_link::read_host_slice(in_data, in_len) }
    };
    // SAFETY: handle came from setup and is live until teardown.
    let state = unsafe { &*handle.cast::<ShellState>() };
    match state.engine.serve(method, payload) {
        Ok(reply) => {
            // SAFETY: host buffer contract.
            if unsafe { write_out(&reply, out, cap, out_len) } {
                STATUS_OK
            } else {
                STATUS_CAPACITY
            }
        }
        Err(detail) => {
            let body = json!({ "error": detail }).to_string();
            // SAFETY: host buffer contract.
            if unsafe { write_out(body.as_bytes(), out, cap, out_len) } {
                STATUS_FAILED
            } else {
                STATUS_CAPACITY
            }
        }
    }
}

/// No listeners are declared; the host never routes events here.
///
/// # Safety
///
/// The buffer contract is the host's export protocol.
pub(crate) const unsafe extern "C" fn on_event(
    _handle: *mut c_void,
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

/// No waterfall is declared.
///
/// # Safety
///
/// The buffer contract is the host's export protocol.
pub(crate) const unsafe extern "C" fn on_next(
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

/// Teardown: cancels every live run and joins every run thread.
///
/// # Safety
///
/// The handle is the setup product, taken back exactly once.
pub(crate) unsafe extern "C" fn teardown(handle: *mut c_void) {
    if handle.is_null() {
        return;
    }
    // SAFETY: the host calls teardown exactly once for the setup handle.
    let state = unsafe { Box::from_raw(handle.cast::<ShellState>()) };
    state.engine.dispose_all();
}

#[cfg(test)]
mod tests {
    use super::DESCRIPTOR;
    use serde_json::Value;

    #[test]
    fn descriptor_declares_the_engine_and_dependencies() {
        let descriptor: Value =
            serde_json::from_slice(DESCRIPTOR.as_bytes()).expect("descriptor JSON");
        assert_eq!(descriptor["name"], "fr-workflow-ptc");
        assert_eq!(descriptor["provide"], serde_json::json!(["workflowEngine"]));
        assert_eq!(
            descriptor["inject"],
            serde_json::json!([
                "subagents",
                "ptcRuntime",
                "sandbox-policy",
                "working-directory",
                "session-persistence",
                "jobs"
            ])
        );
    }

    #[test]
    fn setup_grants_the_ptc_runtime_and_jobs_services() {
        assert_eq!(super::GRANT_TARGETS, ["ptcRuntime", "jobs"]);
    }
}
