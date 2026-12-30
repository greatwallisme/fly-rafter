// Rust guideline compliant 2026-12-30
//! The C-ABI dylib shell for the `deliverable-file-references` guidance
//! plugin (dsh `deliverable-file-references/src/index.ts` 1:1).
//!
//! `setup` registers the fixed `ui:deliverable-file-references` section at
//! the shared `DELIVERABLE_FILE_REFERENCES` order (9000) with the dsh
//! retirement notice; `teardown` unregisters it. The plugin reads no files
//! and provides no service.

use std::ffi::c_void;

use dougong_abi::{HostExports, STATUS_CAPACITY, STATUS_FAILED, STATUS_OK, write_out};
use fr_host_link::HostLink;
use fr_wire::services::system_prompt;
use serde_json::{Value, json};

/// The dylib artifact's plugin name.
pub const PLUGIN_NAME: &str = "fr-deliverable-file-references";

/// The section name (dsh source-verbatim).
pub const SECTION_NAME: &str = "ui:deliverable-file-references";

/// The shared section order (dsh `DELIVERABLE_FILE_REFERENCES`, the
/// `fr-system-prompt` orders table's 9000 entry).
pub const SECTION_ORDER: f64 = 9000.0;

/// The retirement notice (dsh source-verbatim).
pub const RETIREMENT: &str = "The instructions for ui:deliverable-file-references no longer apply.";

/// The static Web guidance paragraph (dsh `FILE_REFERENCE_PROMPT`
/// source-verbatim).
pub const FILE_REFERENCE_PROMPT: &str = "Prefer showing the primary results within your final response alongside a brief explanation. \
Use ![Description](</absolute/path/to/image.png>) when an image supports an explanation or comparison. \
Use [Description](</absolute/path/to/image.png>) when referring to an image or listing files. \
Enclose Markdown file destinations in angle brackets, especially paths containing spaces. \
Do not call present just to list edited source files, or run commands to check whether a diff view will appear. \
Use present to publish complete deliverables, including images, Office documents, spreadsheets, and slide decks, when separate access helps the user. \
Hosts that support file cards can show the presented file with preview and open actions. \
Avoid repeating results already shown inline unless the separate card adds useful access. \
Outside commands, configuration expressions, and code blocks, link every mention of an existing file, including repeats and tables, to its absolute path; append #L24 or #L24-L30 to the target for known lines. \
Use the filename or a clear alias as the label, adding only enough parent directories to distinguish files; keep full paths out of labels. \
Default to the name alone; when precise locations matter, append :24 or :24–30, with no # or L in the line suffix.";

/// The static descriptor the loader consumes.
fn descriptor_json() -> String {
    json!({
        "name": PLUGIN_NAME,
        "version": env!("CARGO_PKG_VERSION"),
        "provide": [],
        "inject": [system_prompt::SERVICE_NAME],
        "listen": {},
    })
    .to_string()
}

/// The section registration payload (dsh `ctx.systemPrompt.section`).
fn section_payload() -> Value {
    json!({
        "name": SECTION_NAME,
        "order": SECTION_ORDER,
        "text": FILE_REFERENCE_PROMPT,
        "retirement": RETIREMENT,
    })
}

/// One activation's state: the copied host link.
struct ShellState {
    link: HostLink,
}

/// Writes one activation refusal where an operator can read it.
fn report_setup_failure(message: &str) {
    use std::io::Write as _;
    let _ = writeln!(std::io::stderr(), "fr: {PLUGIN_NAME}: {message}");
}

pub(crate) unsafe extern "C" fn plugin_name(out: *mut u8, cap: usize, len: *mut usize) -> i32 {
    // SAFETY: host buffer contract.
    if unsafe { write_out(PLUGIN_NAME.as_bytes(), out, cap, len) } {
        STATUS_OK
    } else {
        STATUS_CAPACITY
    }
}

pub(crate) unsafe extern "C" fn descriptor(out: *mut u8, cap: usize, len: *mut usize) -> i32 {
    let text = descriptor_json();
    // SAFETY: host buffer contract.
    if unsafe { write_out(text.as_bytes(), out, cap, len) } {
        STATUS_OK
    } else {
        STATUS_CAPACITY
    }
}

pub(crate) unsafe extern "C" fn setup(
    host: *const HostExports,
    _config: *const u8,
    _config_len: usize,
) -> *mut c_void {
    if host.is_null() {
        return std::ptr::null_mut();
    }
    // SAFETY: the vtable pointer is valid for this call; the copy stays
    // callable until teardown returns.
    let link = HostLink::new(unsafe { *host });
    let Ok(bytes) = serde_json::to_vec(&section_payload()) else {
        return std::ptr::null_mut();
    };
    if let Err(error) = link.require_status(
        system_prompt::SERVICE_NAME,
        system_prompt::METHOD_REGISTER_SECTION,
        &bytes,
    ) {
        report_setup_failure(&format!(
            "section registration failed: {}",
            String::from_utf8_lossy(&error.1)
        ));
        return std::ptr::null_mut();
    }
    Box::into_raw(Box::new(ShellState { link })).cast::<c_void>()
}

pub(crate) unsafe extern "C" fn call(
    _handle: *mut c_void,
    method: u32,
    _payload: *const u8,
    _payload_len: usize,
    out: *mut u8,
    out_cap: usize,
    out_len: *mut usize,
) -> i32 {
    let body = json!({ "error": { "name": "Error", "message": format!("unknown {PLUGIN_NAME} method {method}") } })
        .to_string();
    // SAFETY: host buffer contract.
    let _ = unsafe { write_out(body.as_bytes(), out, out_cap, out_len) };
    STATUS_FAILED
}

pub(crate) unsafe extern "C" fn teardown(handle: *mut c_void) {
    if handle.is_null() {
        return;
    }
    // SAFETY: the handle was produced by `setup` and torn down exactly
    // once.
    let state = unsafe { Box::from_raw(handle.cast::<ShellState>()) };
    let payload = json!({ "kind": "section", "name": SECTION_NAME }).to_string();
    let _ = state.link.require_status(
        system_prompt::SERVICE_NAME,
        system_prompt::METHOD_UNREGISTER,
        payload.as_bytes(),
    );
}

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

#[cfg(test)]
mod tests;
