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

use crate::config::{MAX_TIMER_DELAY_MS, ServerConfig, parse_config};
use crate::provider::{
    AbortProbe, FsFace, OutputSlice, Provider, QueryRequest, Source, SubprocessFace, Workspace,
};

/// The plugin name (the loader row's `name` field).
pub(crate) const PLUGIN_NAME: &str = "fr-lsp-stdio";

/// The query budget when the caller omits `timeout_ms` (the tool always
/// sends one; a direct service caller may not).
const DEFAULT_QUERY_TIMEOUT_MS: u64 = 60_000;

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
                if cap >= fr_wire::outbound::MAX_REPLY_CAPACITY {
                    // The same `{code,message}` body every other failure
                    // path on this face uses: a bare byte string would make
                    // the caller's error decoder fall back to its generic
                    // text (session.md Nit-39).
                    return Err((
                        STATUS_FAILED,
                        json!({
                            "code": "LSP_INTERNAL",
                            "message": "endpoint reply exceeds the size ceiling",
                        })
                        .to_string()
                        .into_bytes(),
                    ));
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
        max_stdout_bytes: u64,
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
                    // The stdout cap follows the decoder ceiling: a larger
                    // frame can never decode, and a smaller one would
                    // truncate a frame the decoder accepts.
                    "stdout": { "max_bytes": max_stdout_bytes },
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
        // The wire carries the frame as JSON text, so the bytes must be valid
        // UTF-8 anyway. A lossy conversion would replace invalid bytes with
        // U+FFFD, silently changing the payload length that the already
        // written `Content-Length` promised; refuse instead.
        let text = std::str::from_utf8(data)
            .map_err(|error| format!("outbound LSP frame is not UTF-8: {error}"))?;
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
        // Every field is required: a reply that omits one describes a
        // stream this face cannot interpret, and defaulting it (empty text,
        // unchanged offset, open stream) would make the reader spin at 10 Hz
        // against a stream that never advances. A refusal lets `read_loop`
        // close the connection instead.
        let read = reply
            .get("read")
            .and_then(Value::as_object)
            .ok_or_else(|| "subprocess read reply carries no read object".to_owned())?;
        let text = read
            .get("text")
            .and_then(Value::as_str)
            .ok_or_else(|| "subprocess read reply carries no text".to_owned())?
            .to_owned();
        let next_offset = read
            .get("next_offset")
            .and_then(Value::as_u64)
            .ok_or_else(|| "subprocess read reply carries no next_offset".to_owned())?;
        let sealed = reply
            .get("sealed")
            .and_then(Value::as_bool)
            .ok_or_else(|| "subprocess read reply carries no sealed flag".to_owned())?;
        Ok(OutputSlice {
            text,
            next_offset,
            sealed,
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
    fn state(&self, token: u64) -> Result<(bool, Option<String>), String> {
        let payload = json!({ "token": token }).to_string();
        let reply = self
            .host
            .require(TOOLS_SERVICE, METHOD_ABORT_STATE, payload.as_bytes())
            .map_err(|(status, body)| {
                format!(
                    "tools abort-state failed with status {status}: {}",
                    String::from_utf8_lossy(&body)
                )
            })?;
        let doc: Value = serde_json::from_slice(&reply)
            .map_err(|error| format!("tools abort-state reply decode: {error}"))?;
        Ok((
            doc.get("aborted").and_then(Value::as_bool).unwrap_or(false),
            doc.get("timeout_code")
                .and_then(Value::as_str)
                .map(str::to_owned),
        ))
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
}

impl Shared {
    /// Takes the entries lock, tolerating a poisoned holder (plain data; a
    /// panic must not escape an `extern "C"` entry and abort the host).
    fn entries(&self) -> std::sync::MutexGuard<'_, BTreeMap<String, Arc<Entry>>> {
        self.entries
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }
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
    // The provider face is reachable directly by any holder of a grant, so
    // the required fields are validated here (the shared shape checks keep
    // this face identical to the registry face). A missing operation used to
    // default to `""`, which the protocol translator turned into a `0:0`
    // hover — a well-formed answer to a question nobody asked.
    let fields = fr_wire::services::lsp::validate_query(&request)
        .map_err(|refusal| ShellFailure::coded(STATUS_FAILED, refusal.code, &refusal.message))?;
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
    let language_id = request
        .get("language_id")
        .and_then(Value::as_str)
        .ok_or_else(|| {
            ShellFailure::coded(
                STATUS_FAILED,
                "LSP_BAD_REQUEST",
                "language_id must be a string",
            )
        })?;
    if language_id.trim().is_empty() {
        return Err(ShellFailure::coded(
            STATUS_FAILED,
            "LSP_BAD_REQUEST",
            "language_id must be a non-empty string",
        ));
    }
    let entry = {
        let entries = shared.entries();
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
        operation: fields.operation,
        file_path: fields.file_path,
        line: fields.line,
        character: fields.character,
        workspace_root: fields.workspace_root,
        language_id: language_id.to_owned(),
        timeout_ms: request
            .get("timeout_ms")
            .and_then(|raw| {
                raw.as_u64().or_else(|| {
                    raw.as_f64()
                        .filter(|value| value.is_finite() && value.fract() == 0.0 && *value >= 1.0)
                        .and_then(|value| value.to_string().parse::<u64>().ok())
                })
            })
            .unwrap_or(DEFAULT_QUERY_TIMEOUT_MS)
            // The face is directly reachable, so the timer ceiling is
            // enforced here instead of trusting the tool's schema bound.
            .min(MAX_TIMER_DELAY_MS),
        // A token-less call has no dispatch to consult, so it must not
        // probe slot 0 (which some other call could own).
        abort_token: request.get("abort_token").and_then(Value::as_u64),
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
///
/// A failure part-way leaves the registry holding routes that point at this
/// activation's face. The activation will never tear down (setup returns
/// null), so those routes would stay until the lazy liveness prune noticed
/// — meanwhile every routed query fails against a face that never answers.
/// The failure arm therefore releases the owner first: the same call the
/// kernel's teardown delivery would make.
fn register_with_registry(
    host: &HostSeam,
    entries: &BTreeMap<String, Arc<Entry>>,
) -> Result<(), String> {
    let owner = host
        .self_activation()
        .ok_or_else(|| format!("{PLUGIN_NAME}: no self activation"))?;
    match register_owned(host, entries) {
        Ok(()) => Ok(()),
        Err(error) => {
            release_owner(host, owner);
            Err(error)
        }
    }
}

/// Releases one owner's provider reservations (`lsp` release-by-owner).
fn release_owner(host: &HostSeam, owner: u64) {
    let payload = json!({ "owner": owner }).to_string();
    // A failed rollback is not recoverable here; the activation refuses
    // either way and the liveness prune is the remaining backstop.
    let _ = host.require(LSP_SERVICE, METHOD_RELEASE_BY_OWNER, payload.as_bytes());
}

/// The registration sequence proper (see [`register_with_registry`] for the
/// rollback).
fn register_owned(host: &HostSeam, entries: &BTreeMap<String, Arc<Entry>>) -> Result<(), String> {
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
    Ok(())
}

/// One activation refusal: the reason the loader cannot report.
#[derive(Debug)]
struct ActivationFailure(String);

impl std::fmt::Display for ActivationFailure {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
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
        unsafe { fr_host_link::read_host_slice(config, config_len) }
    };
    // The loader can only report "setup returned null", which carries no
    // reason (the ABI has no refusal-text channel), so the refusal text is
    // written here — dsh's load-time messages name the offending field and
    // are the only actionable part of a failed activation.
    // SAFETY: the host exports pointer is valid for the duration of
    // `setup`; the vtable is copied by value.
    let host = HostSeam {
        // SAFETY: the host exports pointer is valid for the duration of
        // `setup`; the vtable is copied by value.
        host: unsafe { *host },
    };
    match activate(&host, config_bytes) {
        Ok(state) => Box::into_raw(Box::new(state)).cast::<std::os::raw::c_void>(),
        Err(failure) => {
            crate::diagnostics::line(&failure.0);
            std::ptr::null_mut()
        }
    }
}

/// The activation proper (parse → resolve → register → build the state).
///
/// Split out of `setup` so the refusal reasons are assertable directly
/// instead of through a process-global diagnostic buffer.
fn activate(host: &HostSeam, config_bytes: &[u8]) -> Result<ShellState, ActivationFailure> {
    let config_value: Value = serde_json::from_slice(config_bytes)
        .map_err(|error| ActivationFailure(format!("config decode failed: {error}")))?;
    fr_schema::validate_plugin_config(PLUGIN_NAME, &config_value).map_err(ActivationFailure)?;
    let servers = parse_config(&config_value).map_err(|error| ActivationFailure(error.message))?;
    let entries = build_entries(host, &servers).map_err(ActivationFailure)?;
    register_with_registry(host, &entries).map_err(ActivationFailure)?;
    Ok(ShellState {
        shared: Shared {
            entries: Mutex::new(entries),
            probe: ToolsProbe { host: *host },
        },
    })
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
        unsafe { fr_host_link::read_host_slice(in_data, in_len) }
    };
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
    // The kernel guarantees no `call` overlaps or follows `teardown`, so a
    // disposal flag on the call path would be a guard the kernel already
    // provides (session.md item 33: the flag and its `{"code"}`-only body
    // are dropped, matching the fr-lsp sibling).
    let state = unsafe { Box::from_raw(handle.cast::<ShellState>()) };
    // A poisoned lock must not abort the host: this runs inside
    // `extern "C" fn teardown`, where a panic is a process abort. The rest of
    // this crate already recovers (`PoisonError::into_inner`); teardown was
    // the one arm still using `expect`.
    let entries: Vec<Arc<Entry>> = std::mem::take(
        &mut *state
            .shared
            .entries
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner),
    )
    .into_values()
    .collect();
    for entry in entries {
        entry.provider.dispose_all();
    }
    // Each dispose ladder is bounded by its own configured shares plus
    // the reader-join bound (`Provider::dispose_budget`), so one wedged
    // server cannot hang the host teardown. The loop itself is
    // O(instances x ladder bound) with no aggregate cap — a deployment
    // holding many wedged servers pays the sum, by the same logic that
    // keeps every configured budget honest.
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
