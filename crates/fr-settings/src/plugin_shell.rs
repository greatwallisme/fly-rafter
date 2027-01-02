// Rust guideline compliant 2026-11-25
//! The C-ABI dylib plugin shell for `fr-settings` (appendix v3 §8.4/§9.1 B-case
//! row 6; REQ-FR-WEB-SETTINGS).
//!
//! The artifact provides `settings`: the layer view of every assembly row
//! (`describe`), the three write forms under `expectedRevision` optimistic
//! concurrency (`update`/`replace`/`mutate`), and the settings-document
//! open (`openSettingsDocument`, PRD 19.2 条 49 xdg-open carrier). A
//! successful write persists into `<FR_HOME>/fr.patch.yml` (restart applies
//! the row value, 条 48), bumps the namespace revision, and emits
//! `settings/document-updated` on the bus (the gateway self-listens and
//! broadcasts it).
//!
//! The engine reads the assembly through the fr-config host library
//! directly (appendix §9.1 row: "storage（fr-config 宿主库直链）" — the
//! document face is the profile patch, not a storage domain), so the
//! descriptor carries no static inject; the baked facts (`FR_HOME`, the
//! profile selection) ride the process environment like fr-storage's baked
//! root (the `baked_storage_root` precedent).

use std::io::Write as _;
use std::path::PathBuf;

use dougong_abi::{
    ABI_VERSION, HostExports, PluginExports, STATUS_CAPACITY, STATUS_FAILED, STATUS_OK, write_out,
};
use serde_json::{Value, json};

use crate::document::{AssemblySnapshot, mutate_change, replace_change, update_change};
use fr_wire::services::settings as wire;

/// The dylib artifact's plugin name.
pub const PLUGIN_NAME: &str = "fr-settings";

/// Every service this artifact provides.
pub const PROVIDED_SERVICES: &[&str] = &["settings"];

/// Every service this artifact injects (descriptor static edges): none —
/// the engine links the fr-config host library directly and the open face
/// spawns the desktop opener, so no service edge exists.
pub const INJECTED_SERVICES: &[&str] = &[];

/// Method selector: face metadata echo.
pub const METHOD_DESCRIBE: u32 = wire::METHOD_DESCRIBE;
/// Method selector: every namespace's layer view.
pub const METHOD_LIST_NAMESPACES: u32 = wire::METHOD_LIST_NAMESPACES;
/// Method selector: merge a patch into one user section.
pub const METHOD_UPDATE: u32 = wire::METHOD_UPDATE;
/// Method selector: replace one user section wholesale.
pub const METHOD_REPLACE: u32 = wire::METHOD_REPLACE;
/// Method selector: path-addressed edits on one user section.
pub const METHOD_MUTATE: u32 = wire::METHOD_MUTATE;
/// Method selector: materialize + hand the document to the opener.
pub const METHOD_OPEN_DOCUMENT: u32 = wire::METHOD_OPEN_DOCUMENT;

/// Resolves the fr home the document lives under (the fr-config judgment
/// chain: `FR_HOME` > `~/.fly-rafter`). `FR_PROFILE_DIR` is the active
/// profile directory, not the home root: `AssemblySnapshot::load` needs the
/// root to find both the profile patch and the higher home patch.
fn baked_home() -> PathBuf {
    if let Ok(home) = fr_config::process::var("FR_HOME")
        && !home.trim().is_empty()
    {
        return PathBuf::from(home);
    }
    default_home()
}

fn default_home() -> PathBuf {
    match fr_config::process::var("HOME") {
        Ok(os_home) if !os_home.trim().is_empty() => PathBuf::from(os_home).join(".fly-rafter"),
        _ => PathBuf::from(".fly-rafter"),
    }
}

/// Builds the engine from the baked environment (the boot facts: the home
/// root and the selected profile).
fn build_engine() -> crate::document::SettingsEngine {
    let home = baked_home();
    // The snapshot composes with the PROCESS environment — the same context
    // the boot path uses (assembly.rs `EvalContext::process`). A neutral
    // context would evaluate every env-conditional `!!js` bundle row to its
    // fallback, and the settings page would display a permission posture the
    // live process is not running.
    let eval = fr_config::EvalContext::process(true);
    let profile = fr_config::process::var("FR_PROFILE")
        .ok()
        .filter(|name| !name.trim().is_empty());
    let (snapshot, degraded) = match AssemblySnapshot::load(&home, profile.as_deref(), &eval) {
        Ok(snapshot) => (snapshot, false),
        Err(error) => {
            // A broken settings document is boot-fatal on the host path. The
            // serve path cannot exit the process, so it degrades LOUDLY: the
            // stderr diagnostic names the repair (fix or delete the file),
            // and describe flags the degradation through hasDocument:false —
            // shape-distinct from a legitimately empty assembly, which keeps
            // hasDocument:true. Writes keep refusing truthfully; the fix
            // (edit or remove fr.patch.yml, restart) stays a manual step (条
            // 48: no watcher).
            let _ = writeln!(
                std::io::stderr(),
                "{PLUGIN_NAME}: settings document unusable ({error}); \
                 describe reports hasDocument:false until the document is repaired and the process restarted"
            );
            (crate::document::AssemblySnapshot::empty(), true)
        }
    };
    crate::document::SettingsEngine::new_degraded(snapshot, home, eval, degraded)
}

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

/// One decoded wire failure (the two-level settings error the adapter maps).
#[derive(Debug)]
struct WireFailure {
    code: &'static str,
    message: String,
    details: Value,
}

/// Serves one settings method; the reply is the wire document or the
/// structured failure.
fn serve(state: &ShellState, method: u32, payload: &[u8]) -> Result<Vec<u8>, WireFailure> {
    serve_inner(state, method, payload)
}

/// The test face of [`serve`] (the W3-b 移交项一 shell 校验臂钉测驱动；
/// production callers ride the C-ABI dispatch).
#[cfg(test)]
pub(crate) fn serve_for_test(method: u32, payload: &[u8]) -> Result<Vec<u8>, String> {
    let state = ShellState {
        host: None,
        engine: build_engine(),
    };
    serve_inner(&state, method, payload).map_err(|failure| failure.message)
}

/// The dispatch body (the serve arms the C-ABI call path and the test
/// face share).
fn serve_inner(state: &ShellState, method: u32, payload: &[u8]) -> Result<Vec<u8>, WireFailure> {
    let request: Value = if payload.is_empty() {
        Value::Object(serde_json::Map::new())
    } else {
        serde_json::from_slice(payload).map_err(|error| WireFailure {
            code: "gateway/bad-request",
            message: format!("payload must be JSON: {error}"),
            details: json!({}),
        })?
    };
    let failure = |error: crate::document::SettingsError| WireFailure {
        code: error.code,
        message: error.message,
        details: error.details,
    };
    let reply = match method {
        METHOD_DESCRIBE => json!({
            "name": PLUGIN_NAME,
            "service": wire::SERVICE_NAME,
            "abiVersion": ABI_VERSION,
        }),
        METHOD_LIST_NAMESPACES => {
            let views = state.engine.describe().map_err(failure)?;
            json!({
                "writable": true,
                "hasDocument": state.engine.document_usable(),
                "namespaces": views.iter().map(crate::document::NamespaceView::to_value).collect::<Vec<_>>(),
            })
        }
        METHOD_UPDATE => write_arm(state, &request, "patch", |payload| {
            Ok(update_change(payload))
        })?,
        METHOD_REPLACE => write_arm(state, &request, "section", |payload| {
            Ok(replace_change(payload))
        })?,
        METHOD_MUTATE => write_arm(state, &request, "ops", |ops| {
            crate::document::decode_ops(&ops)
                .map(mutate_change)
                .map_err(|error| WireFailure {
                    code: error.code,
                    message: error.message,
                    details: error.details,
                })
        })?,
        METHOD_OPEN_DOCUMENT => {
            let path = state.engine.document_path().to_path_buf();
            open_document(&path).map_err(|message| WireFailure {
                code: "gateway/internal",
                message,
                details: json!({}),
            })?;
            json!({ "opened": true })
        }
        other => {
            return Err(WireFailure {
                code: "gateway/bad-request",
                message: format!("unknown {PLUGIN_NAME} method {other}"),
                details: json!({}),
            });
        }
    };
    serde_json::to_vec(&reply).map_err(|error| WireFailure {
        code: "gateway/internal",
        message: format!("reply encode failed: {error}"),
        details: json!({}),
    })
}

/// One write arm: decode the namespace-specific payload field, build the
/// engine change from it, run the write, answer the full redacted namespace
/// view (the dsh `namespaceView` reply: bumped revision + secrets), and emit
/// the update event.
fn write_arm(
    state: &ShellState,
    request: &Value,
    field: &str,
    build: impl Fn(Value) -> Result<crate::document::Change, WireFailure>,
) -> Result<Value, WireFailure> {
    let ns = require_ns(request)?;
    let payload = request
        .get(field)
        .cloned()
        .ok_or_else(|| bad_request(format!("{field} must be present")))?;
    let expected = expected_revision(request)?;
    let change = build(payload)?;
    let failure = |error: crate::document::SettingsError| WireFailure {
        code: error.code,
        message: error.message,
        details: error.details,
    };
    let (merged, _, revision) = state
        .engine
        .write(&ns, &change, expected)
        .map_err(failure)?;
    // The reply is the whole namespace view (the dsh `settings.update`
    // contract): the client folds it straight into its describe mirror, so
    // the bumped revision and the secret slots must ride, not just `value`.
    let view = state.engine.view_after_write(&ns).map_err(failure)?;
    emit_document_updated(state.host, &ns, revision);
    if let Some(name) = state.engine.primary_plugin_of(&ns) {
        emit_applied(state.host, &ns, &name, &merged);
    }
    Ok(view.to_value())
}

/// The `gateway/bad-request` failure for one malformed payload field.
fn bad_request(message: impl Into<String>) -> WireFailure {
    WireFailure {
        code: "gateway/bad-request",
        message: message.into(),
        details: json!({}),
    }
}

/// Reads the `ns` field (a non-empty string per the dsh `ns.min(1)`).
fn require_ns(request: &Value) -> Result<String, WireFailure> {
    request
        .get("ns")
        .and_then(Value::as_str)
        .filter(|ns| !ns.is_empty())
        .map(str::to_owned)
        .ok_or_else(|| {
            bad_request("invalid payload for settings write: ns must be a non-empty string")
        })
}

/// Reads the optional `expectedRevision` (an integer ≥ 0 when present; the
/// dsh schema admits any integer, fr pins u64 revisions so negatives and
/// fractions refuse as `gateway/bad-request`).
fn expected_revision(request: &Value) -> Result<Option<i64>, WireFailure> {
    match request.get("expectedRevision") {
        None | Some(Value::Null) => Ok(None),
        Some(value) => value
            .as_u64()
            .and_then(|revision| i64::try_from(revision).ok())
            .map(Some)
            .ok_or_else(|| bad_request("invalid payload for settings write: expectedRevision must be a non-negative integer")),
    }
}

/// Emits `settings/document-updated` on the bus (enqueue-and-return; a
/// failed emit is dropped with a stderr diagnostic — the event is advisory
/// state-coherence, the document write itself is already durable).
fn emit_document_updated(host: Option<HostExports>, ns: &str, revision: u64) {
    let Some(host) = host.map(fr_host_link::HostLink::new) else {
        let _ = writeln!(
            std::io::stderr(),
            "{PLUGIN_NAME}: document-updated dropped (no host link)"
        );
        return;
    };
    let payload = json!({ "ns": ns, "revision": revision }).to_string();
    let status = host.emit(wire::EVENT_DOCUMENT_UPDATED, payload.as_bytes());
    if status != STATUS_OK {
        let _ = writeln!(
            std::io::stderr(),
            "{PLUGIN_NAME}: document-updated emit failed with host status {status}"
        );
    }
}

/// Emits `settings/applied` for a successful write on the plugin's primary
/// row: the composed new row config (fr-internal runtime-config seam; a
/// failed emit is dropped with a stderr diagnostic — the write is already
/// durable and the consumer reads its activation config on the next boot).
fn emit_applied(host: Option<HostExports>, ns: &str, name: &str, value: &Value) {
    let Some(host) = host.map(fr_host_link::HostLink::new) else {
        let _ = writeln!(
            std::io::stderr(),
            "{PLUGIN_NAME}: applied event dropped (no host link)"
        );
        return;
    };
    let payload = json!({ "ns": ns, "name": name, "value": value }).to_string();
    let status = host.emit(wire::EVENT_APPLIED, payload.as_bytes());
    if status != STATUS_OK {
        let _ = writeln!(
            std::io::stderr(),
            "{PLUGIN_NAME}: applied event emit failed with host status {status}"
        );
    }
}

/// Hands the materialized document to the desktop opener (PRD 19.2 条 49):
/// a head-environment gate first (fail-closed, no doomed spawn), then
/// `xdg-open <path>` without waiting for the editor to exit.
fn open_document(path: &std::path::Path) -> Result<(), String> {
    let has_display = ["DISPLAY", "WAYLAND_DISPLAY"]
        .iter()
        .any(|name| fr_config::process::var(name).is_ok_and(|value| !value.trim().is_empty()));
    if !has_display {
        return Err("settings document open failed: no desktop environment".to_owned());
    }
    let prepared = path.display().to_string();
    std::process::Command::new("xdg-open")
        .arg(&prepared)
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn()
        .map(|child| {
            // Reap the opener so a successful open does not leave one
            // zombie per call against this long-lived server process.
            std::thread::spawn(move || {
                let mut child = child;
                let _ = child.wait();
            });
        })
        .map_err(|error| format!("path open failed: {error}"))
        .map(drop)
}

/// Dispatches one inbound method call (the shell contract the host drives).
///
/// # Errors
///
/// Returns the failure text (the structured document when the payload was
/// decodable, else the plain text) the host surfaces as `STATUS_FAILED`.
pub fn dispatch(state: &ShellState, method: u32, payload: &[u8]) -> Result<Vec<u8>, String> {
    match serve(state, method, payload) {
        Ok(reply) => Ok(reply),
        Err(failure) => {
            let body = json!({
                "error": {
                    "code": failure.code,
                    "message": failure.message,
                    "details": failure.details,
                },
            })
            .to_string();
            Err(body)
        }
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
    let copied = if host.is_null() {
        None
    } else {
        // SAFETY: the vtable contract guarantees validity for this call;
        // copying by value is the sanctioned pattern (dylib-plugin.md).
        Some(unsafe { *host })
    };
    // The engine belongs to this activation: a runtime reconcile can retire
    // and re-activate the settings row inside the same process (the engine
    // must re-read the current home/profile document, not a stale one).
    let state = Box::new(ShellState {
        host: copied,
        engine: build_engine(),
    });
    Box::into_raw(state).cast::<std::ffi::c_void>()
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
            // SAFETY: host buffer contract.
            let _ = unsafe { write_out(text.as_bytes(), out, cap, out_len) };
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
    // No listeners are declared in the descriptor.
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

/// The shell state: one copied host vtable and this activation's document
/// engine (per-activation so a live reconcile re-activation builds fresh).
#[derive(Debug)]
pub struct ShellState {
    /// One copied host vtable the emit arm reads.
    pub host: Option<HostExports>,
    /// This activation's settings engine (snapshot + document path + lock).
    pub engine: crate::document::SettingsEngine,
}

/// Export table for the `fr-settings` dylib artifact.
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

/// The test face of the desktop opener (the W3-b 移交项二钉测驱动：
/// the `DISPLAY`/`WAYLAND_DISPLAY` gate without spawning a real editor).
#[cfg(test)]
pub(crate) fn open_document_for_test(path: &std::path::Path) -> Result<(), String> {
    open_document(path)
}
