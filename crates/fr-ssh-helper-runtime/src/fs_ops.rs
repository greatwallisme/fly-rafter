// Rust guideline compliant 2026-12-19
//! Helper-side filesystem operations over the shared local+sandbox
//! filesystem domain (`fr-fs-domain`).
//!
//! It preserves canonical target identity, guarded atomic mutations, bounded
//! byte reads, whole-text transfer caps and pull text streams.

use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::Sender;
use std::sync::{Arc, Mutex, PoisonError};

use fr_fs_domain::fs_domain::{FsDomain, FsDomainConfig, StandingPolicy};
use fr_fs_domain::fs_types::{
    FsEditOutcome, FsEditRequest, FsError, FsErrorCode, FsInfo, FsKind, FsPathInfo, FsPathKind,
    FsTarget, FsWriteIntent, FsWriteOutcome, WriteOperation,
};
use fr_fs_domain::{fence, fsio};
use fr_ssh::protocol::{CancelToken, RpcError};
use fr_ssh::schemas::{
    Edit, EditResult, Entry, Info, PathInfo, Policy, Target, WriteIntent, WriteResult,
};
use fr_wire::base64::encode_base64;
use serde_json::{Value, json};

/// The whole-text transfer and single-window ceiling (8 MiB, dsh
/// `MAX_TEXT_BYTES`).
pub const MAX_TEXT_BYTES: u64 = 8 * 1024 * 1024;
/// Maximum open text iterators owned by one helper.
pub const MAX_TEXT_STREAMS: usize = 128;

struct HelperStandingPolicy {
    workspace: Arc<Mutex<String>>,
}

impl StandingPolicy for HelperStandingPolicy {
    fn resolve(&self, _session: Option<&str>) -> Result<Value, String> {
        let workspace = self
            .workspace
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone();
        Ok(json!({ "mode": "read-only", "workspace_root": workspace }))
    }
}

struct NextRequest {
    reply: Sender<Result<Option<String>, RpcError>>,
}

struct StreamHandle {
    requests: Mutex<Option<Sender<NextRequest>>>,
    abort: Arc<AtomicBool>,
}

impl std::fmt::Debug for StreamHandle {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("StreamHandle")
            .field("abort", &self.abort.load(Ordering::SeqCst))
            .finish_non_exhaustive()
    }
}

/// The helper's filesystem world: one local composed backend plus the
/// workspace default resolved by `hello` and the open text-stream handles.
pub struct HelperFs {
    domain: FsDomain,
    workspace: Arc<Mutex<String>>,
    streams: Mutex<HashMap<String, Arc<StreamHandle>>>,
}

impl std::fmt::Debug for HelperFs {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("HelperFs")
            .field("workspace", &self.workspace())
            .finish_non_exhaustive()
    }
}

fn fs_error(error: FsError) -> RpcError {
    RpcError::named(
        "FsError",
        error.message,
        Some(error.code.as_str().to_owned()),
    )
}

fn local_target(target: Target) -> FsTarget {
    FsTarget {
        target_key: target.target_key,
        display_path: target.display_path,
    }
}

fn wire_target(target: &FsTarget) -> Target {
    Target {
        target_key: target.target_key.clone(),
        display_path: target.display_path.clone(),
    }
}

fn kind_word(kind: FsKind) -> String {
    match kind {
        FsKind::File => "file".to_owned(),
        FsKind::Directory => "directory".to_owned(),
        FsKind::Other => "other".to_owned(),
    }
}

fn path_kind_word(kind: FsPathKind) -> String {
    match kind {
        FsPathKind::File => "file".to_owned(),
        FsPathKind::Directory => "directory".to_owned(),
        FsPathKind::Symlink => "symlink".to_owned(),
        FsPathKind::Other => "other".to_owned(),
    }
}

fn wire_info(info: &FsInfo) -> Info {
    Info {
        version: info.version.clone(),
        kind: kind_word(info.kind),
        size: info.size,
    }
}

fn wire_path_info(info: &FsPathInfo) -> PathInfo {
    PathInfo {
        version: info.version.clone(),
        kind: path_kind_word(info.kind),
        size: info.size,
    }
}

fn wire_write_result(outcome: &FsWriteOutcome) -> WriteResult {
    WriteResult {
        operation: match outcome.operation {
            WriteOperation::Create => "create".to_owned(),
            WriteOperation::Update => "update".to_owned(),
        },
        version: outcome.version.clone(),
        before: outcome.before.clone(),
        after: outcome.after.clone(),
    }
}

fn wire_edit_result(outcome: &FsEditOutcome) -> EditResult {
    EditResult {
        version: outcome.version.clone(),
        before: outcome.before.clone(),
        after: outcome.after.clone(),
    }
}

fn decode_target(raw: &Value) -> Result<Target, RpcError> {
    let target: Target = serde_json::from_value(raw.clone())
        .map_err(|error| RpcError::new(format!("target: {error}")))?;
    target.validate().map_err(RpcError::new)?;
    Ok(target)
}

fn decode_policy(raw: &Value) -> Result<Policy, RpcError> {
    let policy: Policy = serde_json::from_value(raw.clone())
        .map_err(|error| RpcError::new(format!("policy: {error}")))?;
    policy.validate().map_err(RpcError::new)?;
    Ok(policy)
}

impl HelperFs {
    /// Creates the helper filesystem backend rooted at the process cwd
    /// (the workspace becomes the default after `hello`).
    ///
    /// # Errors
    ///
    /// Returns the base-config failure text.
    pub fn new() -> Result<Self, String> {
        let config = FsDomainConfig::new()?;
        let workspace = Arc::new(Mutex::new(config.cwd.clone()));
        let policy = HelperStandingPolicy {
            workspace: Arc::clone(&workspace),
        };
        let domain = FsDomain::new(config, Box::new(policy), None);
        Ok(Self {
            domain,
            workspace,
            streams: Mutex::new(HashMap::new()),
        })
    }

    /// The current default workspace spelling.
    #[must_use]
    pub fn workspace(&self) -> String {
        self.workspace
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }

    /// Resolves and stores the canonical workspace from the `hello`
    /// handshake.
    ///
    /// # Errors
    ///
    /// Returns the resolve failure as a remote error.
    pub fn set_workspace(&self, workspace: &str) -> Result<String, RpcError> {
        let target = self
            .domain
            .resolve(workspace, Some(&self.workspace()))
            .map_err(fs_error)?;
        let key = target.target_key;
        self.workspace
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone_from(&key);
        Ok(key)
    }

    /// Canonicalizes one path in the helper world (for policy roots and
    /// process cwd).
    ///
    /// # Errors
    ///
    /// Returns the resolve failure.
    pub fn resolve_path(&self, path: &str, cwd: Option<&str>) -> Result<String, RpcError> {
        let base = cwd.map_or_else(|| self.workspace(), str::to_owned);
        self.domain
            .resolve(path, Some(&base))
            .map(|target| target.target_key)
            .map_err(fs_error)
    }

    fn cwd_or_workspace(&self, cwd: Option<&str>) -> String {
        cwd.map_or_else(|| self.workspace(), str::to_owned)
    }

    fn policy_value(&self, policy: &Policy) -> Result<Value, RpcError> {
        let root = self.resolve_path(&policy.workspace_root, None)?;
        let mut value = json!({
            "mode": policy.mode,
            "workspace_root": root,
        });
        if let Some(session) = &policy.session_id {
            value["session_id"] = json!(session);
        }
        Ok(value)
    }

    /// Aborts and drops every open text stream (helper close cleanup).
    pub fn close(&self) {
        let drained: Vec<Arc<StreamHandle>> = self
            .streams
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .drain()
            .map(|(_, handle)| handle)
            .collect();
        for handle in drained {
            handle.abort.store(true, Ordering::SeqCst);
            *handle
                .requests
                .lock()
                .unwrap_or_else(PoisonError::into_inner) = None;
        }
    }

    /// Dispatches one `fs.*` helper operation.
    ///
    /// # Errors
    ///
    /// Returns the typed filesystem or request-shape failure.
    pub fn handle(
        &self,
        method: &str,
        params: &Value,
        token: &CancelToken,
    ) -> Result<Value, RpcError> {
        match method {
            "fs.resolve" => self.resolve(params),
            "fs.lstat" => self.lstat(params),
            "fs.stat" => self.stat(params),
            "fs.list" => self.list(params),
            "fs.readText" => self.read_text(params, token),
            "fs.stream" => self.stream(params),
            "fs.next" => self.next(params, token),
            "fs.streamClose" => self.stream_close(params),
            "fs.readBytes" => self.read_bytes(params),
            "fs.readRange" => self.read_range(params),
            "fs.write" => self.write(params),
            "fs.edit" => self.edit(params),
            "fs.patch" => self.patch(params),
            "fs.delete" => self.delete(params),
            "fs.move" => self.move_file(params),
            "fs.mkdir" => self.mkdir(params),
            other => Err(RpcError::new(format!(
                "Unknown SSH helper operation: {other}"
            ))),
        }
    }

    fn resolve(&self, params: &Value) -> Result<Value, RpcError> {
        let path = params
            .get("path")
            .and_then(Value::as_str)
            .ok_or_else(|| RpcError::new("fs.resolve requires path"))?;
        let cwd = params.get("cwd").and_then(Value::as_str);
        let base = self.cwd_or_workspace(cwd);
        let target = self.domain.resolve(path, Some(&base)).map_err(fs_error)?;
        serde_json::to_value(wire_target(&target))
            .map_err(|error| RpcError::new(format!("target encode failed: {error}")))
    }

    fn lstat(&self, params: &Value) -> Result<Value, RpcError> {
        let path = params
            .get("path")
            .and_then(Value::as_str)
            .ok_or_else(|| RpcError::new("fs.lstat requires path"))?;
        let cwd = params.get("cwd").and_then(Value::as_str);
        let base = self.cwd_or_workspace(cwd);
        let info = self
            .domain
            .lstat(path, Some(&base))
            .map_err(fs_error)?
            .map(|info| wire_path_info(&info));
        serde_json::to_value(info)
            .map_err(|error| RpcError::new(format!("path info encode failed: {error}")))
    }

    fn stat(&self, params: &Value) -> Result<Value, RpcError> {
        let target = local_target(decode_target(
            params
                .get("target")
                .ok_or_else(|| RpcError::new("fs.stat requires target"))?,
        )?);
        let info = self
            .domain
            .stat(&target)
            .map_err(fs_error)?
            .map(|info| wire_info(&info));
        serde_json::to_value(info)
            .map_err(|error| RpcError::new(format!("info encode failed: {error}")))
    }

    fn list(&self, params: &Value) -> Result<Value, RpcError> {
        let target = local_target(decode_target(
            params
                .get("target")
                .ok_or_else(|| RpcError::new("fs.list requires target"))?,
        )?);
        let entries = self.domain.list_dir(&target).map_err(fs_error)?;
        let wire: Vec<Entry> = entries
            .iter()
            .map(|entry| Entry {
                name: entry.name.clone(),
                kind: kind_word(entry.kind),
                target: wire_target(&entry.target),
                version: entry.version.clone(),
                size: entry.size,
            })
            .collect();
        serde_json::to_value(wire)
            .map_err(|error| RpcError::new(format!("entries encode failed: {error}")))
    }

    fn read_text(&self, params: &Value, token: &CancelToken) -> Result<Value, RpcError> {
        let target = local_target(decode_target(
            params
                .get("target")
                .ok_or_else(|| RpcError::new("fs.readText requires target"))?,
        )?);
        let abort_token = token.clone();
        let mut stream = self
            .domain
            .stream_text(&target, Box::new(move || abort_token.is_aborted()))
            .map_err(fs_error)?;
        let mut text = String::new();
        let mut bytes = 0_u64;
        for chunk in &mut stream {
            let chunk = chunk.map_err(fs_error)?;
            bytes = bytes.saturating_add(chunk.len() as u64);
            if bytes > MAX_TEXT_BYTES {
                return Err(fs_error(FsError::new(
                    FsErrorCode::TooLarge,
                    "SSH whole-text transfer exceeds its bounded frame budget; use streaming",
                )));
            }
            text.push_str(&chunk);
        }
        Ok(Value::String(text))
    }

    fn stream(&self, params: &Value) -> Result<Value, RpcError> {
        let target = local_target(decode_target(
            params
                .get("target")
                .ok_or_else(|| RpcError::new("fs.stream requires target"))?,
        )?);
        {
            let streams = self.streams.lock().unwrap_or_else(PoisonError::into_inner);
            if streams.len() >= MAX_TEXT_STREAMS {
                return Err(RpcError::new("SSH text stream limit reached"));
            }
        }
        let abort = Arc::new(AtomicBool::new(false));
        let abort_flag = Arc::clone(&abort);
        let mut iterator = self
            .domain
            .stream_text(&target, Box::new(move || abort_flag.load(Ordering::SeqCst)))
            .map_err(fs_error)?;
        let (sender, receiver) = std::sync::mpsc::channel::<NextRequest>();
        let id = uuid::Uuid::new_v4().to_string();
        let worker_abort = Arc::clone(&abort);
        let _ignored = std::thread::Builder::new()
            .name(format!("fr-ssh-fs-stream-{id}"))
            .spawn(move || {
                while let Ok(request) = receiver.recv() {
                    if worker_abort.load(Ordering::SeqCst) {
                        let _ignored = request.reply.send(Err(RpcError::new(
                            "SSH operation cancelled; a completed remote mutation is not rolled back",
                        )));
                        break;
                    }
                    let result = match iterator.next() {
                        Some(Ok(chunk)) => Ok(Some(chunk)),
                        Some(Err(error)) => Err(fs_error(error)),
                        None => Ok(None),
                    };
                    let terminal = matches!(result, Ok(None) | Err(_));
                    let _ignored = request.reply.send(result);
                    if terminal {
                        break;
                    }
                }
            });
        let mut streams = self.streams.lock().unwrap_or_else(PoisonError::into_inner);
        if streams.len() >= MAX_TEXT_STREAMS {
            drop(streams);
            return Err(RpcError::new("SSH text stream limit reached"));
        }
        streams.insert(
            id.clone(),
            Arc::new(StreamHandle {
                requests: Mutex::new(Some(sender)),
                abort,
            }),
        );
        drop(streams);
        Ok(Value::String(id))
    }

    fn next(&self, params: &Value, token: &CancelToken) -> Result<Value, RpcError> {
        let id = params
            .get("id")
            .and_then(Value::as_str)
            .ok_or_else(|| RpcError::new("fs.next requires id"))?;
        let handle = {
            let streams = self.streams.lock().unwrap_or_else(PoisonError::into_inner);
            streams
                .get(id)
                .cloned()
                .ok_or_else(|| RpcError::new("Unknown SSH text stream"))?
        };
        let sender = handle
            .requests
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
            .ok_or_else(|| RpcError::new("Unknown SSH text stream"))?;
        let (reply, receiver) = std::sync::mpsc::channel();
        sender
            .send(NextRequest { reply })
            .map_err(|_error| RpcError::new("Unknown SSH text stream"))?;
        loop {
            if token.is_aborted() {
                handle.abort.store(true, Ordering::SeqCst);
                self.streams
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner)
                    .remove(id);
                return Err(RpcError::new(
                    token
                        .reason()
                        .unwrap_or_else(|| "SSH operation cancelled".to_owned()),
                ));
            }
            match receiver.recv_timeout(std::time::Duration::from_millis(10)) {
                Ok(Ok(Some(value))) => {
                    return Ok(json!({ "done": false, "value": value }));
                }
                Ok(Ok(None)) => {
                    self.streams
                        .lock()
                        .unwrap_or_else(PoisonError::into_inner)
                        .remove(id);
                    return Ok(json!({ "done": true, "value": "" }));
                }
                Ok(Err(error)) => {
                    self.streams
                        .lock()
                        .unwrap_or_else(PoisonError::into_inner)
                        .remove(id);
                    return Err(error);
                }
                Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {}
                Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => {
                    self.streams
                        .lock()
                        .unwrap_or_else(PoisonError::into_inner)
                        .remove(id);
                    return Err(RpcError::new("Unknown SSH text stream"));
                }
            }
        }
    }

    fn stream_close(&self, params: &Value) -> Result<Value, RpcError> {
        let id = params
            .get("id")
            .and_then(Value::as_str)
            .ok_or_else(|| RpcError::new("fs.streamClose requires id"))?;
        let handle = self
            .streams
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .remove(id)
            .ok_or_else(|| RpcError::new("Unknown SSH text stream"))?;
        handle.abort.store(true, Ordering::SeqCst);
        *handle
            .requests
            .lock()
            .unwrap_or_else(PoisonError::into_inner) = None;
        Ok(Value::Null)
    }

    fn read_bytes(&self, params: &Value) -> Result<Value, RpcError> {
        let target = local_target(decode_target(
            params
                .get("target")
                .ok_or_else(|| RpcError::new("fs.readBytes requires target"))?,
        )?);
        let max_bytes = match params.get("maxBytes") {
            None | Some(Value::Null) => MAX_TEXT_BYTES,
            Some(value) => value
                .as_u64()
                .ok_or_else(|| RpcError::new("fs.readBytes maxBytes must be a nonnegative int"))
                .map(|value| value.min(MAX_TEXT_BYTES))?,
        };
        let bytes = self
            .domain
            .read_bytes(&target, max_bytes)
            .map_err(fs_error)?;
        Ok(Value::String(encode_base64(&bytes)))
    }

    fn read_range(&self, params: &Value) -> Result<Value, RpcError> {
        let target = local_target(decode_target(
            params
                .get("target")
                .ok_or_else(|| RpcError::new("fs.readRange requires target"))?,
        )?);
        let offset = params
            .get("offset")
            .and_then(Value::as_u64)
            .ok_or_else(|| RpcError::new("fs.readRange offset must be a nonnegative int"))?;
        let length = params
            .get("length")
            .and_then(Value::as_u64)
            .ok_or_else(|| RpcError::new("fs.readRange length must be a nonnegative int"))?;
        if length > MAX_TEXT_BYTES {
            return Err(RpcError::new(format!(
                "fs.readRange length must be at most {MAX_TEXT_BYTES}"
            )));
        }
        let bytes = self
            .domain
            .read_byte_range(&target, offset, length)
            .map_err(fs_error)?;
        Ok(Value::String(encode_base64(&bytes)))
    }

    fn write(&self, params: &Value) -> Result<Value, RpcError> {
        let target = local_target(decode_target(
            params
                .get("target")
                .ok_or_else(|| RpcError::new("fs.write requires target"))?,
        )?);
        let content = params
            .get("content")
            .and_then(Value::as_str)
            .ok_or_else(|| RpcError::new("fs.write requires content"))?;
        let expected: Option<FsWriteIntent> = match params.get("expected") {
            None | Some(Value::Null) => None,
            Some(value) => {
                let intent: WriteIntent = serde_json::from_value(value.clone())
                    .map_err(|error| RpcError::new(format!("expected: {error}")))?;
                Some(match intent {
                    WriteIntent::CreateIfAbsent => FsWriteIntent::CreateIfAbsent,
                    WriteIntent::ReplaceIfVersion { version } => {
                        FsWriteIntent::ReplaceIfVersion { version }
                    }
                })
            }
        };
        let policy = decode_policy(
            params
                .get("policy")
                .ok_or_else(|| RpcError::new("fs.write requires policy"))?,
        )?;
        let policy_value = self.policy_value(&policy)?;
        let outcome = self
            .domain
            .write_text(&target, content, expected.as_ref(), Some(&policy_value))
            .map_err(fs_error)?;
        serde_json::to_value(wire_write_result(&outcome))
            .map_err(|error| RpcError::new(format!("write result encode failed: {error}")))
    }

    fn edit(&self, params: &Value) -> Result<Value, RpcError> {
        let target = local_target(decode_target(
            params
                .get("target")
                .ok_or_else(|| RpcError::new("fs.edit requires target"))?,
        )?);
        let edit: Edit = serde_json::from_value(
            params
                .get("edit")
                .cloned()
                .ok_or_else(|| RpcError::new("fs.edit requires edit"))?,
        )
        .map_err(|error| RpcError::new(format!("edit: {error}")))?;
        let expected = match params.get("expected") {
            None | Some(Value::Null) => None,
            Some(value) => Some(
                value
                    .get("version")
                    .and_then(Value::as_str)
                    .ok_or_else(|| RpcError::new("edit expected requires version"))?
                    .to_owned(),
            ),
        };
        let policy = decode_policy(
            params
                .get("policy")
                .ok_or_else(|| RpcError::new("fs.edit requires policy"))?,
        )?;
        let policy_value = self.policy_value(&policy)?;
        let request = FsEditRequest {
            old_string: edit.old_string,
            new_string: edit.new_string,
            replace_all: edit.replace_all,
        };
        let outcome = self
            .domain
            .edit_text(&target, &request, expected.as_deref(), Some(&policy_value))
            .map_err(fs_error)?;
        serde_json::to_value(wire_edit_result(&outcome))
            .map_err(|error| RpcError::new(format!("edit result encode failed: {error}")))
    }

    fn expected_version(params: &Value, operation: &str) -> Result<Option<String>, RpcError> {
        match params.get("expected") {
            None | Some(Value::Null) => Ok(None),
            Some(value) => Ok(Some(
                value
                    .get("version")
                    .and_then(Value::as_str)
                    .ok_or_else(|| RpcError::new(format!("{operation} expected requires version")))?
                    .to_owned(),
            )),
        }
    }

    fn patch(&self, params: &Value) -> Result<Value, RpcError> {
        let target = local_target(decode_target(
            params
                .get("target")
                .ok_or_else(|| RpcError::new("fs.patch requires target"))?,
        )?);
        let hunks: Vec<fr_fs_domain::fs_patch::PatchHunk> = serde_json::from_value(
            params
                .get("hunks")
                .cloned()
                .ok_or_else(|| RpcError::new("fs.patch requires hunks"))?,
        )
        .map_err(|error| RpcError::new(format!("hunks: {error}")))?;
        let expected = Self::expected_version(params, "fs.patch")?;
        let policy = decode_policy(
            params
                .get("policy")
                .ok_or_else(|| RpcError::new("fs.patch requires policy"))?,
        )?;
        let policy_value = self.policy_value(&policy)?;
        let outcome = self
            .domain
            .patch_text(&target, &hunks, expected.as_deref(), Some(&policy_value))
            .map_err(fs_error)?;
        serde_json::to_value(wire_edit_result(&outcome))
            .map_err(|error| RpcError::new(format!("patch result encode failed: {error}")))
    }

    fn delete(&self, params: &Value) -> Result<Value, RpcError> {
        let target = local_target(decode_target(
            params
                .get("target")
                .ok_or_else(|| RpcError::new("fs.delete requires target"))?,
        )?);
        let expected = Self::expected_version(params, "fs.delete")?;
        let policy = decode_policy(
            params
                .get("policy")
                .ok_or_else(|| RpcError::new("fs.delete requires policy"))?,
        )?;
        let policy_value = self.policy_value(&policy)?;
        let outcome = self
            .domain
            .delete_file(&target, expected.as_deref(), Some(&policy_value))
            .map_err(fs_error)?;
        let mut reply = json!({});
        if let Some(before) = outcome.before {
            reply["before"] = json!(before);
        }
        Ok(reply)
    }

    fn move_file(&self, params: &Value) -> Result<Value, RpcError> {
        let source = local_target(decode_target(
            params
                .get("source")
                .ok_or_else(|| RpcError::new("fs.move requires source"))?,
        )?);
        let destination = local_target(decode_target(
            params
                .get("destination")
                .ok_or_else(|| RpcError::new("fs.move requires destination"))?,
        )?);
        let options: fr_fs_domain::fs_types::FsMoveOptions =
            serde_json::from_value(params.get("options").cloned().unwrap_or_else(|| json!({})))
                .map_err(|error| RpcError::new(format!("move options: {error}")))?;
        let policy = decode_policy(
            params
                .get("policy")
                .ok_or_else(|| RpcError::new("fs.move requires policy"))?,
        )?;
        let policy_value = self.policy_value(&policy)?;
        let outcome = self
            .domain
            .move_file(&source, &destination, &options, Some(&policy_value))
            .map_err(fs_error)?;
        serde_json::to_value(&outcome)
            .map_err(|error| RpcError::new(format!("move result encode failed: {error}")))
    }

    fn mkdir(&self, params: &Value) -> Result<Value, RpcError> {
        let path = params
            .get("path")
            .and_then(Value::as_str)
            .ok_or_else(|| RpcError::new("fs.mkdir requires path"))?;
        let cwd = params.get("cwd").and_then(Value::as_str);
        let base = self.cwd_or_workspace(cwd);
        let target = self.domain.resolve(path, Some(&base)).map_err(fs_error)?;
        let policy = match params.get("policy") {
            None | Some(Value::Null) => json!({
                "mode": "read-only",
                "workspace_root": self.workspace(),
            }),
            Some(value) => self.policy_value(&decode_policy(value)?)?,
        };
        let fresh = fence::checked_target(&target, Some(&policy)).map_err(fs_error)?;
        if fsio::probe(&fresh.target_key)
            .map_err(|error| fs_error(FsError::from(error)))?
            .is_some()
        {
            return Err(fs_error(FsError::new(
                FsErrorCode::IoError,
                format!("{} already exists", fresh.display_path),
            )));
        }
        std::fs::create_dir(&fresh.target_key).map_err(|error| {
            fs_error(FsError::new(
                FsErrorCode::IoError,
                format!("cannot create {}: {error}", fresh.display_path),
            ))
        })?;
        Ok(json!({ "created": true, "target": fresh.target_key }))
    }
}
