// Rust guideline compliant 2026-11-23
//! The C-ABI dylib plugin shell for `fr-remote-access` (appendix v3 §7/§9.1).
//!
//! The artifact provides `remoteAccess` and answers the gateway's three faces
//! over the dynamic channel: `decide` (the codec-decoded, lookup-unresolved
//! access ask), `snapshot-for` (a page's opening baseline), and `allows` (the
//! list-filter check). M5 ships the mechanism only — no business policy is
//! registered here, so every non-owner ask denies `no-allow` until a business
//! package registers one per principal kind (the deferred ruling).

use dougong_abi::{
    ABI_VERSION, HostExports, PluginExports, STATUS_CAPACITY, STATUS_FAILED, STATUS_OK, write_out,
};

use serde::Deserialize;
use serde_json::{Value, json};

use crate::policy::{PolicyRequest, Principal, RemoteAccess};
use crate::resource::Resource;

/// The dylib artifact's plugin name.
pub const PLUGIN_NAME: &str = "fr-remote-access";

/// Every service this artifact provides.
pub const PROVIDED_SERVICES: &[&str] = &["remoteAccess"];

/// Every service this artifact injects (descriptor static edges).
pub const INJECTED_SERVICES: &[&str] = &[];

/// Method selector: face metadata echo.
pub const METHOD_DESCRIBE: u32 = 0;
/// Method selector: the `decide` face.
pub const METHOD_DECIDE: u32 = fr_wire::services::remote_access::METHOD_DECIDE;
/// Method selector: the snapshot baseline face.
pub const METHOD_SNAPSHOT_FOR: u32 = fr_wire::services::remote_access::METHOD_SNAPSHOT_FOR;
/// Method selector: the list-filter face.
pub const METHOD_ALLOWS: u32 = fr_wire::services::remote_access::METHOD_ALLOWS;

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

/// The shell state: the copied vtable and the policy registry.
#[derive(Debug)]
pub struct ShellState {
    /// One copied host vtable (kept for later faces).
    pub host: Option<HostExports>,
    /// The access registry (mechanism only in M5).
    registry: RemoteAccess,
}

/// Dispatches one inbound method call.
///
/// # Errors
///
/// Returns the failure the host surfaces as `STATUS_FAILED`.
pub fn dispatch(state: &ShellState, method: u32, payload: &[u8]) -> Result<Vec<u8>, String> {
    match method {
        METHOD_DESCRIBE => serde_json::to_vec(&json!({
            "name": PLUGIN_NAME,
            "service": PROVIDED_SERVICES.first().copied().unwrap_or_default(),
            "abiVersion": ABI_VERSION,
        }))
        .map_err(|error| format!("describe encode: {error}")),
        METHOD_DECIDE => decide(state, payload),
        METHOD_SNAPSHOT_FOR => snapshot_for(state, payload),
        METHOD_ALLOWS => allows(state, payload),
        other => Err(format!("unknown {PLUGIN_NAME} method {other}")),
    }
}

/// One `decide` payload.
#[derive(Deserialize)]
struct DecidePayload {
    principal: Principal,
    action: String,
    #[serde(default)]
    resources: Vec<Resource>,
    #[serde(default)]
    args: Option<Value>,
}

fn decide(state: &ShellState, payload: &[u8]) -> Result<Vec<u8>, String> {
    let document: DecidePayload =
        serde_json::from_slice(payload).map_err(|error| format!("decide decode: {error}"))?;
    let request = PolicyRequest {
        principal: &document.principal,
        action: &document.action,
        resources: &document.resources,
        args: document.args.as_ref(),
    };
    let decision = state.registry.decide(&request);
    let reply = decision.reason.map_or_else(
        || json!({"allow": true}),
        |reason| json!({"deny": true, "reason": reason}),
    );
    serde_json::to_vec(&reply).map_err(|error| format!("decide reply encode: {error}"))
}

/// One snapshot payload.
#[derive(Deserialize)]
struct SnapshotPayload {
    principal: Principal,
}

fn snapshot_for(state: &ShellState, payload: &[u8]) -> Result<Vec<u8>, String> {
    let document: SnapshotPayload =
        serde_json::from_slice(payload).map_err(|error| format!("snapshot decode: {error}"))?;
    let frame = state.registry.snapshot_for(&document.principal);
    serde_json::to_vec(&frame).map_err(|error| format!("snapshot reply encode: {error}"))
}

/// One list-filter payload.
#[derive(Deserialize)]
struct AllowsPayload {
    principal: Principal,
    action: String,
    resource: Resource,
}

fn allows(state: &ShellState, payload: &[u8]) -> Result<Vec<u8>, String> {
    let document: AllowsPayload =
        serde_json::from_slice(payload).map_err(|error| format!("allows decode: {error}"))?;
    let allowed = state
        .registry
        .allows(&document.principal, &document.action, &document.resource);
    serde_json::to_vec(&json!({ "allow": allowed }))
        .map_err(|error| format!("allows reply encode: {error}"))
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
    Box::into_raw(Box::new(ShellState {
        host,
        registry: RemoteAccess::new(),
    }))
    .cast::<std::ffi::c_void>()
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

/// Export table for the `fr-remote-access` dylib artifact.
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
    use super::{
        INJECTED_SERVICES, PLUGIN_NAME, PROVIDED_SERVICES, ShellState, descriptor_json, dispatch,
    };

    fn bare_state() -> ShellState {
        ShellState {
            host: None,
            registry: super::RemoteAccess::new(),
        }
    }

    #[test]
    fn descriptor_declares_the_row_shape() {
        let value: serde_json::Value =
            serde_json::from_str(&descriptor_json()).expect("descriptor is JSON");
        assert_eq!(value["name"], PLUGIN_NAME);
        assert_eq!(value["provide"], serde_json::json!(PROVIDED_SERVICES));
        assert_eq!(value["inject"], serde_json::json!(INJECTED_SERVICES));
    }

    #[test]
    fn no_business_policy_means_non_owner_decide_is_no_allow() {
        let reply = dispatch(
            &bare_state(),
            super::METHOD_DECIDE,
            br#"{"principal":{"kind":"guest","id":"g1"},"action":"session/list","resources":[{"kind":"global"}]}"#,
        )
        .expect("decide answers");
        let value: serde_json::Value = serde_json::from_slice(&reply).expect("decide JSON");
        assert_eq!(value["deny"], true);
        assert_eq!(value["reason"], "no-allow");
    }

    #[test]
    fn owner_decide_allows_and_snapshot_is_the_owner_baseline() {
        let state = bare_state();
        let reply = dispatch(
            &state,
            super::METHOD_DECIDE,
            br#"{"principal":{"kind":"owner"},"action":"session/list","resources":[{"kind":"global"}]}"#,
        )
        .expect("decide answers");
        let value: serde_json::Value = serde_json::from_slice(&reply).expect("decide JSON");
        assert_eq!(value["allow"], true);

        let reply = dispatch(
            &state,
            super::METHOD_SNAPSHOT_FOR,
            br#"{"principal":{"kind":"owner"}}"#,
        )
        .expect("snapshot answers");
        let value: serde_json::Value = serde_json::from_slice(&reply).expect("snapshot JSON");
        assert_eq!(
            value,
            serde_json::json!({"type": "baseline", "owner": true})
        );
    }

    #[test]
    fn allows_is_false_for_a_non_owner_without_a_policy() {
        let reply = dispatch(
            &bare_state(),
            super::METHOD_ALLOWS,
            br#"{"principal":{"kind":"guest","id":"g1"},"action":"session/list","resource":{"kind":"global"}}"#,
        )
        .expect("allows answers");
        let value: serde_json::Value = serde_json::from_slice(&reply).expect("allows JSON");
        assert_eq!(value["allow"], false);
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
}
