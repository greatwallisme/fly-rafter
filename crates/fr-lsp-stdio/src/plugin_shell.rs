// Rust guideline compliant 2026-11-14
//! The dylib shell: the `lsp-stdio` provider face (dsh `lsp-stdio` 1:1).
//!
//! `setup` parses `servers`, resolves every executable (all-or-nothing),
//! registers each provider with the `lsp` service (the caller activation is
//! the owner), grants the registry access to this face, and registers the
//! kernel teardown delivery that releases the owner's routes. The query
//! endpoint adapts the `fs`, `subprocess`, and abort-probe faces onto the
//! provider core.

use std::collections::BTreeMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use dougong_abi::{
    ABI_VERSION, HostExports, STATUS_CAPACITY, STATUS_FAILED, STATUS_INVALID_PAYLOAD, STATUS_OK,
    write_out,
};
use fr_wire::services::lsp::{
    METHOD_REGISTER_PROVIDER, METHOD_RELEASE_BY_OWNER, SERVICE_NAME as LSP_SERVICE,
};
use fr_wire::services::lsp_stdio::{METHOD_DESCRIBE, METHOD_QUERY, SERVICE_NAME};
use fr_wire::services::tools::{METHOD_ABORT_STATE, SERVICE_NAME as TOOLS_SERVICE};
use serde_json::{Value, json};

use crate::config::{ServerConfig, parse_config};
use crate::provider::{
    AbortProbe, FsFace, OutputSlice, Provider, QueryRequest, Source, SubprocessFace, Workspace,
};

/// The plugin name (the loader row's `name` field).
const PLUGIN_NAME: &str = "fr-lsp-stdio";

/// Upper bound for one endpoint round trip on the growable buffer protocol.
const MAX_REPLY_CAPACITY: usize = 16 * 1024 * 1024;

/// The descriptor: provide the provider face, consume fs/lsp/subprocess/tools
/// (tools supplies the read-only abort probe; the dsh inject face carries no
/// probe because the signal stays in process there).
const DESCRIPTOR: &str = concat!(
    r#"{"name":"","#,
    r#""version":""#,
    env!("CARGO_PKG_VERSION"),
    r#"","provide":["lsp-stdio"],"inject":["fs","lsp","subprocess","tools"]}"#
);

/// The copied host vtable.
#[derive(Clone, Copy)]
struct HostSeam {
    host: HostExports,
}

// SAFETY: the ABI vtable contract allows require/emit from any plugin
// thread, concurrently; the copy stays valid until this activation's
// `teardown` returns, and these faces never outlive their activation.
unsafe impl Send for HostSeam {}
// SAFETY: see `Send`; sharing one copy only issues concurrent vtable calls,
// which the same contract explicitly allows.
unsafe impl Sync for HostSeam {}

impl HostSeam {
    fn require(
        &self,
        service: &str,
        method: u32,
        payload: &[u8],
    ) -> Result<Vec<u8>, (i32, Vec<u8>)> {
        let mut cap = fr_wire::outbound::INITIAL_REPLY_CAPACITY;
        loop {
            let mut buf = vec![0_u8; cap];
            let mut len = 0_usize;
            // SAFETY: the copied vtable is live until this activation's
            // `teardown` returns; buffers are caller-owned.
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
            if status == STATUS_CAPACITY {
                if cap >= MAX_REPLY_CAPACITY {
                    return Err((STATUS_FAILED, b"reply exceeds the size ceiling".to_vec()));
                }
                cap = cap.saturating_mul(2);
                continue;
            }
            buf.truncate(len);
            if status == STATUS_OK {
                return Ok(buf);
            }
            return Err((status, buf));
        }
    }

    fn grant(&self, target: &str, granted: &str) -> i32 {
        // SAFETY: the vtable is live; both names are readable.
        unsafe {
            (self.host.grant)(
                self.host.host_handle,
                target.as_ptr(),
                target.len(),
                granted.as_ptr(),
                granted.len(),
            )
        }
    }

    fn watch(&self, service: &str, method: u32) -> i32 {
        // SAFETY: the vtable is live; the name is readable.
        unsafe {
            (self.host.watch)(
                self.host.host_handle,
                service.as_ptr(),
                service.len(),
                method,
            )
        }
    }

    fn self_activation(&self) -> Option<u64> {
        let mut buf = [0_u8; 64];
        let mut len = 0_usize;
        // SAFETY: the vtable is live; the out buffer is caller-owned.
        let status = unsafe {
            (self.host.self_activation)(
                self.host.host_handle,
                buf.as_mut_ptr(),
                buf.len(),
                &raw mut len,
            )
        };
        if status != STATUS_OK {
            return None;
        }
        serde_json::from_slice::<Value>(&buf[..len])
            .ok()
            .and_then(|doc| doc.get("activation").and_then(Value::as_u64))
    }
}

/// The `fs` face over the service wire shape.
struct FsSeam {
    host: HostSeam,
}

fn fs_call(host: &HostSeam, method: u32, payload: &Value) -> Result<Value, String> {
    let body = payload.to_string();
    let reply = host
        .require(fr_wire::services::fs::SERVICE_NAME, method, body.as_bytes())
        .map_err(|(status, body)| {
            format!(
                "fs call failed with status {status}: {}",
                String::from_utf8_lossy(&body)
            )
        })?;
    serde_json::from_slice(&reply).map_err(|error| format!("fs reply decode: {error}"))
}

fn target_of(reply: &Value) -> Result<Value, String> {
    reply
        .get("target")
        .cloned()
        .ok_or_else(|| "fs reply carries no target".to_owned())
}

impl FsFace for FsSeam {
    fn canonicalize_workspace(&self, root: &str) -> Result<Workspace, String> {
        let resolved = fs_call(
            &self.host,
            fr_wire::services::fs::METHOD_RESOLVE,
            &json!({ "path": root }),
        )?;
        let target = target_of(&resolved)?;
        let info = fs_call(
            &self.host,
            fr_wire::services::fs::METHOD_STAT,
            &json!({ "target": target }),
        )?;
        if info
            .pointer("/info/kind")
            .and_then(Value::as_str)
            .is_none_or(|kind| !kind.eq_ignore_ascii_case("directory"))
        {
            return Err(format!("workspace root \"{root}\" is not a directory"));
        }
        let path = fs_call(
            &self.host,
            fr_wire::services::fs::METHOD_PROCESS_PATH,
            &json!({ "target": target }),
        )?;
        let url = fs_call(
            &self.host,
            fr_wire::services::fs::METHOD_FILE_URL,
            &json!({ "target": target }),
        )?;
        let target_key = target
            .get("target_key")
            .and_then(Value::as_str)
            .ok_or_else(|| "fs target carries no key".to_owned())?;
        Ok(Workspace {
            target_key: target_key.to_owned(),
            canonical_path: path
                .get("path")
                .and_then(Value::as_str)
                .ok_or_else(|| "fs process-path reply carries no path".to_owned())?
                .to_owned(),
            file_url: url
                .get("url")
                .and_then(Value::as_str)
                .ok_or_else(|| "fs file-url reply carries no url".to_owned())?
                .to_owned(),
        })
    }

    fn read_source(
        &self,
        path: &str,
        workspace: &Workspace,
        max_document_bytes: u64,
    ) -> Result<Source, String> {
        let resolved = fs_call(
            &self.host,
            fr_wire::services::fs::METHOD_RESOLVE,
            &json!({ "path": path, "cwd": workspace.canonical_path }),
        )?;
        let target = target_of(&resolved)?;
        let parent = json!({
            "target_key": workspace.target_key,
            "display_path": workspace.canonical_path,
        });
        let contained = fs_call(
            &self.host,
            fr_wire::services::fs::METHOD_CONTAINS,
            &json!({ "parent": parent, "child": target }),
        )?;
        if contained.get("contained").and_then(Value::as_bool) != Some(true) {
            return Err(format!("source \"{path}\" resolves outside the workspace"));
        }
        let streamed = fs_call(
            &self.host,
            fr_wire::services::fs::METHOD_STREAM_TEXT,
            &json!({ "target": target }),
        )?;
        let chunks = streamed
            .get("chunks")
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default();
        let mut text = String::new();
        let mut bytes = 0_u64;
        for chunk in chunks {
            let Some(chunk) = chunk.as_str() else {
                continue;
            };
            bytes += chunk.len() as u64;
            if bytes > max_document_bytes {
                return Err(format!(
                    "source \"{path}\" exceeds the {max_document_bytes}-byte limit; reading stopped after {bytes} bytes"
                ));
            }
            text.push_str(chunk);
        }
        let url = fs_call(
            &self.host,
            fr_wire::services::fs::METHOD_FILE_URL,
            &json!({ "target": target }),
        )?;
        Ok(Source {
            file_url: url
                .get("url")
                .and_then(Value::as_str)
                .ok_or_else(|| "fs file-url reply carries no url".to_owned())?
                .to_owned(),
            text,
        })
    }
}

/// The `subprocess` face over the service wire shape.
struct SubprocessSeam {
    host: HostSeam,
}

fn subprocess_call(host: &HostSeam, method: u32, payload: &Value) -> Result<Value, String> {
    let body = payload.to_string();
    let reply = host
        .require(
            fr_wire::services::subprocess::SERVICE_NAME,
            method,
            body.as_bytes(),
        )
        .map_err(|(status, body)| {
            format!(
                "subprocess call failed with status {status}: {}",
                String::from_utf8_lossy(&body)
            )
        })?;
    serde_json::from_slice(&reply).map_err(|error| format!("subprocess reply decode: {error}"))
}

impl SubprocessFace for SubprocessSeam {
    fn spawn(
        &self,
        argv: &[String],
        cwd: &str,
        env: &BTreeMap<String, String>,
        max_stderr_bytes: u64,
        grace_ms: u64,
    ) -> Result<String, String> {
        let reply = subprocess_call(
            &self.host,
            fr_wire::services::subprocess::METHOD_SPAWN,
            &json!({
                "argv": argv,
                "cwd": cwd,
                "stdio": {
                    "stdin": { "stream": true },
                    "stdout": { "max_bytes": 4_000_000 },
                    "stderr": { "max_bytes": max_stderr_bytes },
                },
                "grace_ms": grace_ms,
                "env": env,
            }),
        )?;
        reply
            .get("handle")
            .and_then(Value::as_str)
            .map(str::to_owned)
            .ok_or_else(|| "subprocess spawn reply carries no handle".to_owned())
    }

    fn write_stdin(&self, handle: &str, data: &[u8]) -> Result<(), String> {
        let text = String::from_utf8_lossy(data).into_owned();
        subprocess_call(
            &self.host,
            fr_wire::services::subprocess::METHOD_WRITE,
            &json!({ "handle": handle, "data": text }),
        )
        .map(|_| ())
    }

    fn read_output(&self, handle: &str, from: u64, timeout_ms: u64) -> Result<OutputSlice, String> {
        let reply = subprocess_call(
            &self.host,
            fr_wire::services::subprocess::METHOD_WAIT_OUTPUT,
            &json!({
                "handle": handle,
                "stream": "stdout",
                "from": from,
                "timeout_ms": timeout_ms,
            }),
        )?;
        let read = reply.get("read").cloned().unwrap_or(Value::Null);
        Ok(OutputSlice {
            text: read
                .get("text")
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_owned(),
            next_offset: read
                .get("next_offset")
                .and_then(Value::as_u64)
                .unwrap_or(from),
            sealed: reply
                .get("sealed")
                .and_then(Value::as_bool)
                .unwrap_or(false),
        })
    }

    fn wait(&self, handle: &str, timeout_ms: u64) -> Result<bool, String> {
        let reply = subprocess_call(
            &self.host,
            fr_wire::services::subprocess::METHOD_WAIT,
            &json!({ "handle": handle, "timeout_ms": timeout_ms }),
        )?;
        Ok(reply
            .get("settled")
            .and_then(Value::as_bool)
            .unwrap_or(false))
    }

    fn terminate(&self, handle: &str) {
        let _ = subprocess_call(
            &self.host,
            fr_wire::services::subprocess::METHOD_TERMINATE,
            &json!({ "handle": handle }),
        );
    }

    fn dispose(&self, handle: &str) {
        let _ = subprocess_call(
            &self.host,
            fr_wire::services::subprocess::METHOD_DISPOSE,
            &json!({ "handle": handle }),
        );
    }

    fn resolve_executable(&self, command: &str) -> Result<String, String> {
        let reply = subprocess_call(
            &self.host,
            fr_wire::services::subprocess::METHOD_RESOLVE_EXECUTABLE,
            &json!({ "command": command }),
        )?;
        reply
            .get("path")
            .and_then(Value::as_str)
            .map(str::to_owned)
            .ok_or_else(|| format!("executable \"{command}\" could not be resolved"))
    }
}

/// The abort probe over the tools `abort-state` read.
struct ToolsProbe {
    host: HostSeam,
}

impl AbortProbe for ToolsProbe {
    fn state(&self, token: u64) -> (bool, Option<String>) {
        let payload = json!({ "token": token }).to_string();
        let Ok(reply) = self
            .host
            .require(TOOLS_SERVICE, METHOD_ABORT_STATE, payload.as_bytes())
        else {
            return (false, None);
        };
        let Ok(doc) = serde_json::from_slice::<Value>(&reply) else {
            return (false, None);
        };
        (
            doc.get("aborted").and_then(Value::as_bool).unwrap_or(false),
            doc.get("timeout_code")
                .and_then(Value::as_str)
                .map(str::to_owned),
        )
    }
}

/// One registered provider plus its server configuration.
struct Entry {
    provider: Provider,
}

/// The service state.
struct Shared {
    entries: Mutex<BTreeMap<String, Arc<Entry>>>,
    probe: ToolsProbe,
    closed: AtomicBool,
}

/// One failed call: the status and the body.
struct ShellFailure {
    status: i32,
    body: Vec<u8>,
}

impl ShellFailure {
    fn coded(status: i32, code: &str, message: &str) -> Self {
        Self {
            status,
            body: json!({ "code": code, "message": message })
                .to_string()
                .into_bytes(),
        }
    }
}

/// One failure message from the provider core, refined into the coded
/// failure body the registry forwards.
fn provider_failure(error: &crate::provider::ProviderError) -> ShellFailure {
    ShellFailure::coded(STATUS_FAILED, error.code, &error.message)
}

fn dispatch(shared: &Shared, method: u32, payload: &[u8]) -> Result<Vec<u8>, ShellFailure> {
    match method {
        METHOD_DESCRIBE => Ok(json!({ "name": PLUGIN_NAME, "service": SERVICE_NAME })
            .to_string()
            .into_bytes()),
        METHOD_QUERY => serve_query(shared, payload),
        other => Err(ShellFailure::coded(
            STATUS_FAILED,
            "LSP_BAD_REQUEST",
            &format!("unknown {PLUGIN_NAME} method {other}"),
        )),
    }
}

fn serve_query(shared: &Shared, payload: &[u8]) -> Result<Vec<u8>, ShellFailure> {
    let request: Value = serde_json::from_slice(payload).map_err(|error| {
        ShellFailure::coded(
            STATUS_INVALID_PAYLOAD,
            "LSP_BAD_REQUEST",
            &format!("query decode failed: {error}"),
        )
    })?;
    let provider_id = request
        .get("provider")
        .and_then(Value::as_str)
        .ok_or_else(|| {
            ShellFailure::coded(
                STATUS_FAILED,
                "LSP_BAD_REQUEST",
                "provider must be a string",
            )
        })?;
    let entry = {
        let entries = shared.entries.lock().expect("entries lock");
        entries.get(provider_id).map(Arc::clone)
    };
    let Some(entry) = entry else {
        return Err(ShellFailure::coded(
            STATUS_FAILED,
            "LSP_UNAVAILABLE",
            &format!("no LSP provider named \"{provider_id}\""),
        ));
    };
    let query = QueryRequest {
        operation: request
            .get("operation")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_owned(),
        file_path: request
            .get("file_path")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_owned(),
        line: request
            .pointer("/position/line")
            .and_then(Value::as_i64)
            .unwrap_or(0),
        character: request
            .pointer("/position/character")
            .and_then(Value::as_i64)
            .unwrap_or(0),
        workspace_root: request
            .get("workspace_root")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_owned(),
        language_id: request
            .get("language_id")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_owned(),
        timeout_ms: request
            .get("timeout_ms")
            .and_then(|raw| {
                raw.as_u64().or_else(|| {
                    raw.as_f64()
                        .filter(|value| value.is_finite() && value.fract() == 0.0 && *value >= 1.0)
                        .and_then(|value| value.to_string().parse::<u64>().ok())
                })
            })
            .unwrap_or(60_000),
        abort_token: request
            .get("abort_token")
            .and_then(Value::as_u64)
            .unwrap_or(0),
    };
    entry
        .provider
        .query(&query, &shared.probe)
        .map(|result| result.to_string().into_bytes())
        .map_err(|error| provider_failure(&error))
}

/// Builds one provider per configured server; any executable resolution
/// failure leaves the whole table unpublished (fail-closed).
fn build_entries(
    host: &HostSeam,
    servers: &BTreeMap<String, ServerConfig>,
) -> Result<BTreeMap<String, Arc<Entry>>, String> {
    let subprocess: Arc<dyn SubprocessFace> = Arc::new(SubprocessSeam { host: *host });
    let fs: Arc<dyn FsFace> = Arc::new(FsSeam { host: *host });
    let mut entries = BTreeMap::new();
    let mut resolved = Vec::new();
    for (id, config) in servers {
        let executable = subprocess.resolve_executable(&config.command)?;
        resolved.push((id.clone(), config.clone(), executable));
    }
    for (id, config, executable) in resolved {
        entries.insert(
            id,
            Arc::new(Entry {
                provider: Provider::new(
                    config,
                    executable,
                    Arc::clone(&fs),
                    Arc::clone(&subprocess),
                ),
            }),
        );
    }
    Ok(entries)
}

/// Registers every provider with the `lsp` service (the caller activation is
/// the owner), grants the registry access to this face, and registers the
/// teardown delivery that releases the owner.
fn register_with_registry(
    host: &HostSeam,
    entries: &BTreeMap<String, Arc<Entry>>,
) -> Result<(), String> {
    let owner = host
        .self_activation()
        .ok_or_else(|| format!("{PLUGIN_NAME}: no self activation"))?;
    for (id, entry) in entries {
        let extensions: BTreeMap<String, String> = entry
            .provider
            .extension_to_language()
            .iter()
            .map(|(extension, language)| {
                let normalized = if extension.starts_with('.') {
                    extension.to_lowercase()
                } else {
                    format!(".{}", extension.to_lowercase())
                };
                (normalized, language.clone())
            })
            .collect();
        let payload = json!({
            "id": id,
            "extension_to_language": extensions,
            "service": SERVICE_NAME,
        });
        host.require(
            LSP_SERVICE,
            METHOD_REGISTER_PROVIDER,
            payload.to_string().as_bytes(),
        )
        .map_err(|(status, body)| {
            format!(
                "{PLUGIN_NAME}: provider {id} registration failed with status {status}: {}",
                String::from_utf8_lossy(&body)
            )
        })?;
    }
    let granted = host.grant(LSP_SERVICE, SERVICE_NAME);
    if granted != STATUS_OK {
        return Err(format!(
            "{PLUGIN_NAME}: grant {SERVICE_NAME} to {LSP_SERVICE} failed with status {granted}"
        ));
    }
    let watched = host.watch(LSP_SERVICE, METHOD_RELEASE_BY_OWNER);
    if watched != STATUS_OK {
        return Err(format!(
            "{PLUGIN_NAME}: watch {LSP_SERVICE} failed with status {watched}"
        ));
    }
    let _ = owner;
    Ok(())
}

unsafe extern "C" fn plugin_name(out: *mut u8, cap: usize, len: *mut usize) -> i32 {
    // SAFETY: host buffer contract.
    if unsafe { write_out(PLUGIN_NAME.as_bytes(), out, cap, len) } {
        STATUS_OK
    } else {
        STATUS_CAPACITY
    }
}

unsafe extern "C" fn descriptor(out: *mut u8, cap: usize, len: *mut usize) -> i32 {
    // SAFETY: host buffer contract.
    if unsafe { write_out(DESCRIPTOR.as_bytes(), out, cap, len) } {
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
    let config_bytes: &[u8] = if config.is_null() {
        b"null"
    } else {
        // SAFETY: the activation contract keeps `config` readable for this
        // call; absent config arrives as null.
        unsafe { std::slice::from_raw_parts(config, config_len) }
    };
    let Ok(config_value) = serde_json::from_slice::<Value>(config_bytes) else {
        return std::ptr::null_mut();
    };
    if fr_schema::validate_plugin_config(PLUGIN_NAME, &config_value).is_err() {
        return std::ptr::null_mut();
    }
    let Ok(servers) = parse_config(&config_value) else {
        return std::ptr::null_mut();
    };
    // SAFETY: the host exports pointer is valid for the duration of
    // `setup`; the vtable is copied by value.
    let host = HostSeam {
        // SAFETY: the host exports pointer is valid for the duration of
        // `setup`; the vtable is copied by value.
        host: unsafe { *host },
    };
    let Ok(entries) = build_entries(&host, &servers) else {
        return std::ptr::null_mut();
    };
    if register_with_registry(&host, &entries).is_err() {
        return std::ptr::null_mut();
    }
    Box::into_raw(Box::new(ShellState {
        shared: Shared {
            entries: Mutex::new(entries),
            probe: ToolsProbe { host },
            closed: AtomicBool::new(false),
        },
    }))
    .cast::<std::os::raw::c_void>()
}

/// The per-activation shell state.
struct ShellState {
    shared: Shared,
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
    // SAFETY: the host passes back a handle previously returned by `setup`
    // and not yet released via `teardown`.
    let state = unsafe { &*(handle.cast::<ShellState>()) };
    let payload: &[u8] = if in_len == 0 || in_data.is_null() {
        &[]
    } else {
        // SAFETY: the host contract delivers `in_data` valid for `in_len`
        // readable bytes.
        unsafe { std::slice::from_raw_parts(in_data, in_len) }
    };
    if state.shared.closed.load(Ordering::Acquire) {
        // SAFETY: host buffer contract.
        let _ = unsafe { write_out(br#"{"code":"LSP_DISPOSED"}"#, out, cap, out_len) };
        return STATUS_FAILED;
    }
    match dispatch(&state.shared, method, payload) {
        Ok(reply) => {
            // SAFETY: host buffer contract.
            if unsafe { write_out(&reply, out, cap, out_len) } {
                STATUS_OK
            } else {
                STATUS_CAPACITY
            }
        }
        Err(failure) => {
            // SAFETY: host buffer contract.
            let _ = unsafe { write_out(&failure.body, out, cap, out_len) };
            failure.status
        }
    }
}

unsafe extern "C" fn teardown(handle: *mut std::os::raw::c_void) {
    if handle.is_null() {
        return;
    }
    // SAFETY: the handle was produced by `setup` and torn down exactly once.
    let state = unsafe { Box::from_raw(handle.cast::<ShellState>()) };
    state.shared.closed.store(true, Ordering::Release);
    let entries: Vec<Arc<Entry>> =
        std::mem::take(&mut *state.shared.entries.lock().expect("entries lock"))
            .into_values()
            .collect();
    for entry in entries {
        entry.provider.dispose_all();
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
    // No listeners are declared; the host never routes events here.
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
    // No waterfall is declared.
    STATUS_FAILED
}

mod export;

#[cfg(test)]
mod tests;
