// Rust guideline compliant 2026-11-23
//! The C-ABI dylib plugin shell for `fr-plugin-inventory` (appendix v3
//! §11.5).
//!
//! The artifact surface: the read-only assembly snapshot (`list`,
//! `fiberPhase` null rows per PRD 19.2 item 29) and the patch/profile
//! row surface (`listPlugins`/`setPluginEnabled`/`setBundleEnabled`).
//! The install/remove/version-exemption family returns the structured
//! refusal per PRD 19.2 item 31 — no npm/HMR carrier is fabricated.

use dougong_abi::{
    ABI_VERSION, HostExports, PluginExports, STATUS_CAPACITY, STATUS_FAILED, STATUS_OK, write_out,
};
use serde_json::{Value, json};

/// The dylib artifact's plugin name.
pub const PLUGIN_NAME: &str = "fr-plugin-inventory";

/// Every service this artifact provides.
pub const PROVIDED_SERVICES: &[&str] = &["pluginInventory", "pluginManager"];

/// Every service this artifact injects (descriptor static edges).
pub const INJECTED_SERVICES: &[&str] = &[];

/// Method selector: face metadata echo.
pub const METHOD_DESCRIBE: u32 = 0;

/// The static descriptor the loader consumes.
fn descriptor_json() -> String {
    json!({
        "name": PLUGIN_NAME,
        "version": env!("CARGO_PKG_VERSION"),
        "provide": PROVIDED_SERVICES,
        "inject": INJECTED_SERVICES,
        "listen": {},
    })
    .to_string()
}

/// The shell state; the W0 skeleton carries no service logic yet.
#[derive(Debug)]
pub struct ShellState {
    /// One copied host vtable (kept for the slice implementations).
    pub host: Option<HostExports>,
}

/// Dispatches one inbound method call.
///
/// # Errors
///
/// Returns the failure the host surfaces as `STATUS_FAILED`.
pub fn dispatch(state: &ShellState, method: u32, payload: &[u8]) -> Result<Vec<u8>, String> {
    use fr_wire::services::plugin_inventory as inventory_wire;
    use fr_wire::services::plugin_manager as manager_wire;
    // The launcher fact: without an active FR_PROFILE the engine
    // resolves no profile (the engine faces answer their own
    // profile-absent shapes).
    let profile = crate::engine::resolve_profile()?;
    let reply = match method {
        METHOD_DESCRIBE => json!({
            "name": PLUGIN_NAME,
            "service": PROVIDED_SERVICES.first().copied().unwrap_or_default(),
            "abiVersion": ABI_VERSION,
        }),
        inventory_wire::METHOD_LIST => {
            let mut value = crate::engine::inventory_list(profile.as_ref())?;
            if let Some(map) = value.as_object_mut() {
                map.insert("managementAvailable".to_owned(), json!(profile.is_some()));
            }
            value
        }
        manager_wire::METHOD_LIST_PLUGINS => crate::engine::manager_list_plugins(profile.as_ref())?,
        manager_wire::METHOD_SET_PLUGIN_ENABLED => {
            let request = decode(payload)?;
            let (Some(id), Some(enabled)) = (
                request.get("id").and_then(Value::as_str),
                request.get("enabled").and_then(Value::as_bool),
            ) else {
                return Err(format!(
                    "{PLUGIN_NAME} payload requires non-empty string id and boolean enabled"
                ));
            };
            let result = crate::engine::manager_set_plugin_enabled(profile.as_ref(), id, enabled)?;
            apply_live(state.host, result)
        }
        manager_wire::METHOD_SET_BUNDLE_ENABLED => {
            let request = decode(payload)?;
            let (Some(name), Some(enabled)) = (
                request.get("name").and_then(Value::as_str),
                request.get("enabled").and_then(Value::as_bool),
            ) else {
                return Err(format!(
                    "{PLUGIN_NAME} payload requires non-empty string name and boolean enabled"
                ));
            };
            crate::engine::manager_set_bundle_enabled(profile.as_ref(), name, enabled)?
        }
        manager_wire::METHOD_LIST_BUNDLES => json!({ "rows": [] }),
        manager_wire::METHOD_REMOVE_BUNDLE => {
            let request = decode(payload)?;
            let name = request
                .get("name")
                .and_then(Value::as_str)
                .unwrap_or_default();
            crate::engine::manager_remove_bundle(name)
        }
        manager_wire::METHOD_INSTALL_BUNDLE => {
            let request = decode(payload)?;
            let spec = request
                .get("spec")
                .and_then(Value::as_str)
                .unwrap_or_default();
            crate::engine::refuse_kind("installBundle", spec)
        }
        manager_wire::METHOD_WAIT_FOR_INSTALL => json!({ "result": Value::Null }),
        manager_wire::METHOD_CANCEL_INSTALL => json!({ "status": "not-running" }),
        manager_wire::METHOD_LIST_VERSION_EXEMPTIONS => {
            crate::engine::refuse_kind("listVersionExemptions", "")
        }
        manager_wire::METHOD_SET_VERSION_EXEMPTION => {
            let request = decode(payload)?;
            let package_version = request
                .get("packageVersion")
                .and_then(Value::as_str)
                .unwrap_or_default();
            crate::engine::refuse_kind("setVersionExemption", package_version)
        }
        manager_wire::METHOD_REGISTRIES => crate::engine::refuse_kind("registries", ""),
        manager_wire::METHOD_INSPECT => {
            let request = decode(payload)?;
            let spec = request
                .get("spec")
                .and_then(Value::as_str)
                .unwrap_or_default();
            crate::engine::refuse_kind("inspect", spec)
        }
        other => return Err(format!("unknown {PLUGIN_NAME} method {other}")),
    };
    serde_json::to_vec(&reply).map_err(|error| format!("reply encode: {error}"))
}

/// Dispatches the host assembly reconcile waterfall from a plugin-owned
/// thread (an inbound service call runs on a foreign entry thread, which
/// dougong refuses for dispatch). The host recompiles the profile patch rows
/// and reconciles the live tree, so enabling or disabling a row takes effect
/// without a restart.
fn request_assembly_reconcile(host: HostExports) -> Result<(), String> {
    let link = fr_host_link::HostLink::new(host);
    let reply = std::thread::scope(|scope| {
        scope
            .spawn(move || {
                link.dispatch(
                    fr_wire::services::ASSEMBLY_RECONCILE_EVENT,
                    dougong_abi::MODE_WATERFALL,
                    b"{}",
                )
            })
            .join()
            .unwrap_or_else(|_| Err("assembly reconcile dispatch thread panicked".to_owned()))
    })?;
    // A successful dispatch answers the bridge's JSON report; a missing
    // bridge leaves the identity `{}` echo, which must not read as applied.
    let value: Value = serde_json::from_slice(&reply)
        .map_err(|error| format!("assembly reconcile reply decode failed: {error}"))?;
    if value.get("inserted").is_none() {
        return Err("the host assembly reconcile bridge is unavailable".to_owned());
    }
    Ok(())
}

/// Rewrites one changed plugin result to the live-apply outcome: the host
/// reconcile answer decides `applied` vs the dsh structured failure.
fn apply_live(host: Option<HostExports>, mut result: Value) -> Value {
    let Some(host) = host else {
        return result;
    };
    if result.get("error").is_some()
        || result.get("application").and_then(Value::as_str) == Some("overridden")
    {
        return result;
    }
    if result.get("changed").and_then(Value::as_bool) == Some(true) {
        match request_assembly_reconcile(host) {
            Ok(()) => {
                result["application"] = json!("applied");
                if let Some(map) = result.as_object_mut() {
                    map.remove("restartReason");
                    map.remove("nextStep");
                }
            }
            Err(message) => {
                result["application"] = json!("failed");
                result["error"] = json!({
                    "code": "operation-error",
                    "diagnostic": message,
                });
                if let Some(map) = result.as_object_mut() {
                    map.remove("restartReason");
                }
                result["nextStep"] = json!(
                    "Report the diagnostic to the user; retry only after its cause is addressed."
                );
            }
        }
    } else if result.get("application").and_then(Value::as_str) == Some("restart-required") {
        // A no-op change is already in effect; with the host reconcile bridge
        // mounted there is no restart to ask for (the dsh-hmr answer).
        result["application"] = json!("applied");
        if let Some(map) = result.as_object_mut() {
            map.remove("restartReason");
            map.remove("nextStep");
        }
    }
    result
}

/// Decodes one JSON payload (an empty payload is the empty object).
fn decode(payload: &[u8]) -> Result<Value, String> {
    if payload.is_empty() {
        Ok(json!({}))
    } else {
        serde_json::from_slice(payload)
            .map_err(|error| format!("{PLUGIN_NAME} payload must be JSON: {error}"))
    }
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
    let text = descriptor_json();
    // SAFETY: same host buffer contract as `plugin_name`.
    if unsafe { write_out(text.as_bytes(), out, cap, len) } {
        STATUS_OK
    } else {
        STATUS_CAPACITY
    }
}

unsafe extern "C" fn setup(
    host: *const HostExports,
    _config: *const u8,
    _config_len: usize,
) -> *mut std::os::raw::c_void {
    let host = if host.is_null() {
        None
    } else {
        // SAFETY: the vtable contract guarantees validity for this call;
        // copying by value is the sanctioned pattern (dylib-plugin.md).
        Some(unsafe { *host })
    };
    Box::into_raw(Box::new(ShellState { host })).cast::<std::ffi::c_void>()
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
    // matching `teardown`; the host serializes calls per the export-table
    // contract.
    let state = unsafe { &*(handle.cast::<ShellState>()) };
    let reply = match dispatch(state, method, payload) {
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
    // No listeners are declared in the W0 skeleton.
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
    // SAFETY: the handle was produced by `setup` and torn down exactly once.
    drop(unsafe { Box::from_raw(handle.cast::<ShellState>()) });
}

/// Export table for the `fr-plugin-inventory` dylib artifact.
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
    use super::{PLUGIN_NAME, PROVIDED_SERVICES, ShellState, descriptor_json, dispatch};
    use fr_wire::services::plugin_manager as manager_wire;

    fn bare_state() -> ShellState {
        ShellState { host: None }
    }

    #[test]
    fn descriptor_declares_the_two_services() {
        let value: serde_json::Value =
            serde_json::from_str(&descriptor_json()).expect("descriptor is JSON");
        assert_eq!(value["name"], PLUGIN_NAME);
        assert_eq!(value["provide"], serde_json::json!(PROVIDED_SERVICES));
        assert_eq!(value["inject"], serde_json::json!(super::INJECTED_SERVICES));
    }

    #[test]
    fn describe_reports_the_first_provided_service() {
        let reply = dispatch(&bare_state(), 0, b"").expect("describe succeeds");
        let value: serde_json::Value = serde_json::from_slice(&reply).expect("describe is JSON");
        assert_eq!(value["name"], PLUGIN_NAME);
        assert_eq!(value["service"], PROVIDED_SERVICES[0]);
    }

    #[test]
    fn unknown_methods_fail_loud() {
        let error = dispatch(&bare_state(), 99, b"").expect_err("unknown method fails");
        assert!(error.contains("unknown"), "{error}");
    }

    #[test]
    fn install_and_exemption_refusals_are_structured() {
        let install = dispatch(
            &bare_state(),
            manager_wire::METHOD_INSTALL_BUNDLE,
            br#"{"spec": "some-bundle"}"#,
        )
        .expect("install answers");
        let value: serde_json::Value = serde_json::from_slice(&install).expect("JSON");
        assert_eq!(value["changed"], serde_json::json!(false));
        assert_eq!(value["application"], serde_json::json!("failed"));
        assert_eq!(value["error"]["code"], serde_json::json!("operation-error"));
        assert!(
            value["error"]["diagnostic"]
                .as_str()
                .expect("diagnostic")
                .contains("no carrier in fr"),
            "the fr-authored diagnostic rides"
        );

        let exemptions = dispatch(
            &bare_state(),
            manager_wire::METHOD_LIST_VERSION_EXEMPTIONS,
            b"",
        )
        .expect("exemptions answers");
        let value: serde_json::Value = serde_json::from_slice(&exemptions).expect("JSON");
        assert_eq!(value["ok"], serde_json::json!(false));
        assert!(
            value["error"]["diagnostic"]
                .as_str()
                .expect("diagnostic")
                .contains("no runtime compatibility machinery"),
        );
    }

    #[test]
    fn wait_and_cancel_are_the_no_install_faces() {
        let wait = dispatch(
            &bare_state(),
            manager_wire::METHOD_WAIT_FOR_INSTALL,
            br#"{"requestId": "r1"}"#,
        )
        .expect("wait answers");
        let value: serde_json::Value = serde_json::from_slice(&wait).expect("JSON");
        assert_eq!(value["result"], serde_json::Value::Null);

        let cancel = dispatch(
            &bare_state(),
            manager_wire::METHOD_CANCEL_INSTALL,
            br#"{"requestId": "r1"}"#,
        )
        .expect("cancel answers");
        let value: serde_json::Value = serde_json::from_slice(&cancel).expect("JSON");
        assert_eq!(value["status"], serde_json::json!("not-running"));
    }
}
