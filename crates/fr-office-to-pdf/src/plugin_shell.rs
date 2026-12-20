// Rust guideline compliant 2026-11-23
//! The C-ABI dylib plugin shell for `fr-office-to-pdf` (appendix v3 §8.5).
//!
//! The artifact surface: `render`/`getGeneration` over an external
//! converter subprocess with timeout/size caps; the converter-absent
//! deployment answers the structured unavailability envelope (the
//! fail-closed ruling), never a fabricated result.

use dougong_abi::{
    ABI_VERSION, HostExports, PluginExports, STATUS_CAPACITY, STATUS_FAILED, STATUS_OK, write_out,
};
use serde_json::{Value, json};

use fr_wire::services::office_to_pdf;

/// The dylib artifact's plugin name.
pub const PLUGIN_NAME: &str = "fr-office-to-pdf";

/// Every service this artifact provides.
pub const PROVIDED_SERVICES: &[&str] = &["officeToPdf"];

/// Every service this artifact injects (descriptor static edges).
pub const INJECTED_SERVICES: &[&str] = &["fs", "subprocess"];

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
pub fn dispatch(_state: &ShellState, method: u32, payload: &[u8]) -> Result<Vec<u8>, String> {
    let reply = match method {
        METHOD_DESCRIBE => json!({
            "name": PLUGIN_NAME,
            "service": PROVIDED_SERVICES.first().copied().unwrap_or_default(),
            "abiVersion": ABI_VERSION,
        }),
        office_to_pdf::METHOD_RENDER => render(payload)?,
        office_to_pdf::METHOD_GET_GENERATION => json!({ "generation": 0 }),
        other => return Err(format!("unknown {PLUGIN_NAME} method {other}")),
    };
    serde_json::to_vec(&reply).map_err(|error| format!("reply encode: {error}"))
}

/// The `render` arm: the converter is absent in this deployment, so the
/// structured unavailability is the reply-body failure envelope (the
/// fail-closed ruling; never a fabricated PDF). The path extension
/// gate answers first (the dsh `unsupported-format` word verbatim), so
/// a bad request and an absent engine stay distinguishable.
fn render(payload: &[u8]) -> Result<Value, String> {
    let request: Value = if payload.is_empty() {
        json!({})
    } else {
        serde_json::from_slice(payload)
            .map_err(|error| format!("{PLUGIN_NAME} payload must be JSON: {error}"))?
    };
    let path = request
        .get("path")
        .and_then(Value::as_str)
        .unwrap_or_default();
    let extension = path
        .rsplit('.')
        .next()
        .unwrap_or_default()
        .to_ascii_lowercase();
    let supported = matches!(
        extension.as_str(),
        "doc" | "docx" | "xls" | "xlsx" | "ppt" | "pptx"
    );
    if !supported {
        return Ok(json!({
            "ok": false,
            "error": {
                "code": "unsupported-format",
                "message": "The path must end in doc, docx, xls, xlsx, ppt, or pptx.",
            },
        }));
    }
    Ok(json!({
        "ok": false,
        "error": {
            "code": "unavailable",
            "message": "Office file rendering requires a converter engine, which this deployment does not mount.",
        },
    }))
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

/// Export table for the `fr-office-to-pdf` dylib artifact.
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

    fn bare_state() -> ShellState {
        ShellState { host: None }
    }

    #[test]
    fn descriptor_declares_the_w0_row_shape() {
        let value: serde_json::Value =
            serde_json::from_str(&descriptor_json()).expect("descriptor is JSON");
        assert_eq!(value["name"], PLUGIN_NAME);
        assert_eq!(value["provide"], serde_json::json!(PROVIDED_SERVICES));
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
    fn render_refuses_unsupported_formats_and_answers_absence_verbatim() {
        let bad = dispatch(
            &bare_state(),
            fr_wire::services::office_to_pdf::METHOD_RENDER,
            br#"{"path": "notes.txt"}"#,
        )
        .expect("render answers");
        let value: serde_json::Value = serde_json::from_slice(&bad).expect("JSON");
        assert_eq!(value["error"]["code"], "unsupported-format");
        assert_eq!(
            value["error"]["message"],
            "The path must end in doc, docx, xls, xlsx, ppt, or pptx."
        );

        let absent = dispatch(
            &bare_state(),
            fr_wire::services::office_to_pdf::METHOD_RENDER,
            br#"{"path": "report.docx"}"#,
        )
        .expect("render answers");
        let value: serde_json::Value = serde_json::from_slice(&absent).expect("JSON");
        assert_eq!(value["error"]["code"], "unavailable");
        assert!(
            value["error"]["message"]
                .as_str()
                .expect("message")
                .contains("converter engine"),
            "the structured absence names the missing engine"
        );
    }

    #[test]
    fn generation_is_constant_while_the_engine_is_absent() {
        let reply = dispatch(
            &bare_state(),
            fr_wire::services::office_to_pdf::METHOD_GET_GENERATION,
            b"",
        )
        .expect("generation answers");
        let value: serde_json::Value = serde_json::from_slice(&reply).expect("JSON");
        assert_eq!(value["generation"], serde_json::json!(0));
    }
}
