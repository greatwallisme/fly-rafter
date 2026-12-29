// Rust guideline compliant 2026-12-19
//! Remote filesystem operation mapping over the `'ssh'` service.

use std::sync::Arc;

use fr_ssh::protocol::RpcError;
use fr_wire::services::fs_ssh as face;
use serde_json::{Value, json};

/// The synchronous helper-operation bridge provider plugins receive from
/// their `'ssh'` service grant.
pub type SshRequester = Arc<dyn Fn(&str, Value, bool) -> Result<Value, RpcError> + Send + Sync>;

/// The fr-owned remote filesystem provider service.
pub struct FsSshService {
    requester: SshRequester,
}

impl std::fmt::Debug for FsSshService {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("FsSshService").finish_non_exhaustive()
    }
}

impl FsSshService {
    /// Builds the service over one helper requester.
    #[must_use]
    pub fn new(requester: SshRequester) -> Self {
        Self { requester }
    }

    fn call(&self, method: &str, params: Value) -> Result<Value, RpcError> {
        (self.requester)(method, params, false)
    }

    /// Serves one `'fs-ssh'` method.
    ///
    /// # Errors
    ///
    /// Returns the mapped filesystem/remote failures.
    #[expect(
        clippy::too_many_lines,
        reason = "the dispatch table mirrors the fs-ssh provider methods one arm each"
    )]
    pub fn serve(&self, method: u32, request: &Value) -> Result<Value, RpcError> {
        match method {
            face::METHOD_DESCRIBE => Ok(json!({
                "plugin": "fr-fs-ssh",
                "service": face::SERVICE_NAME,
                "methods": [
                    "describe", "resolve", "stat", "lstat", "readText", "streamOpen",
                    "streamNext", "streamClose", "readBytes", "readByteRange", "listDir",
                    "writeText", "editText", "patchText", "deleteFile", "moveFile",
                    "mkdir", "watch",
                ],
            })),
            face::METHOD_RESOLVE => {
                let params = json!({
                    "path": require_str(request, "path")?,
                    "cwd": request.get("cwd").cloned().filter(|v| !v.is_null()),
                });
                let reply = self.call("fs.resolve", strip_null_fields(params))?;
                let target = target_from_wire(&reply)?;
                Ok(json!({ "target": target }))
            }
            face::METHOD_STAT => {
                let target = require_field(request, "target")?;
                let reply = self.call("fs.stat", json!({ "target": target_to_wire(target)? }))?;
                Ok(json!({ "info": info_from_wire(&reply)? }))
            }
            face::METHOD_LSTAT => {
                let params = json!({
                    "path": require_str(request, "path")?,
                    "cwd": request.get("cwd").cloned().filter(|v| !v.is_null()),
                });
                let reply = self.call("fs.lstat", strip_null_fields(params))?;
                Ok(json!({ "info": path_info_from_wire(&reply)? }))
            }
            face::METHOD_READ_TEXT => {
                let target = require_field(request, "target")?;
                let reply =
                    self.call("fs.readText", json!({ "target": target_to_wire(target)? }))?;
                let text = reply
                    .as_str()
                    .ok_or_else(|| RpcError::new("fs.readText reply must be a string"))?;
                Ok(json!({ "text": text }))
            }
            face::METHOD_STREAM_OPEN => {
                let target = require_field(request, "target")?;
                let id = self.call("fs.stream", json!({ "target": target_to_wire(target)? }))?;
                let id = id
                    .as_str()
                    .ok_or_else(|| RpcError::new("fs.stream reply must be a stream id"))?;
                Ok(json!({ "id": id }))
            }
            face::METHOD_STREAM_NEXT => {
                let id = require_str(request, "id")?;
                self.call("fs.next", json!({ "id": id }))
            }
            face::METHOD_STREAM_CLOSE => {
                let id = require_str(request, "id")?;
                let _ = self.call("fs.streamClose", json!({ "id": id }));
                Ok(json!({}))
            }
            face::METHOD_READ_BYTES => {
                let target = require_field(request, "target")?;
                let mut params = json!({ "target": target_to_wire(target)? });
                if let Some(max_bytes) = request.get("max_bytes") {
                    params["maxBytes"] = max_bytes.clone();
                }
                let reply = self.call("fs.readBytes", params)?;
                Ok(json!({ "bytes": reply }))
            }
            face::METHOD_READ_BYTE_RANGE => {
                let target = require_field(request, "target")?;
                let offset = request.get("offset").cloned().unwrap_or_else(|| json!(0));
                let length = request.get("length").cloned().unwrap_or_else(|| json!(0));
                let reply = self.call(
                    "fs.readRange",
                    json!({
                        "target": target_to_wire(target)?,
                        "offset": offset,
                        "length": length,
                    }),
                )?;
                Ok(json!({ "bytes": reply }))
            }
            face::METHOD_LIST_DIR => {
                let target = require_field(request, "target")?;
                let reply = self.call("fs.list", json!({ "target": target_to_wire(target)? }))?;
                let entries = reply
                    .as_array()
                    .ok_or_else(|| RpcError::new("fs.list reply must be an array"))?
                    .iter()
                    .map(entry_from_wire)
                    .collect::<Result<Vec<_>, _>>()?;
                Ok(json!({ "entries": entries }))
            }
            face::METHOD_WRITE_TEXT => {
                let target = require_field(request, "target")?;
                let mut params = json!({
                    "target": target_to_wire(target)?,
                    "content": require_str(request, "content")?,
                    "policy": policy_to_wire(require_field(request, "policy")?)?,
                });
                if let Some(expected) = request.get("expected").filter(|v| !v.is_null()) {
                    params["expected"] = intent_to_wire(expected)?;
                }
                let reply = self.call("fs.write", params)?;
                Ok(json!({ "outcome": write_outcome_from_wire(&reply)? }))
            }
            face::METHOD_EDIT_TEXT => {
                let target = require_field(request, "target")?;
                let edit = require_field(request, "edit")?;
                let edit_wire = json!({
                    "oldString": edit
                        .get("old_string")
                        .or_else(|| edit.get("oldString"))
                        .and_then(Value::as_str)
                        .ok_or_else(|| RpcError::new("edit.old_string is required"))?,
                    "newString": edit
                        .get("new_string")
                        .or_else(|| edit.get("newString"))
                        .and_then(Value::as_str)
                        .ok_or_else(|| RpcError::new("edit.new_string is required"))?,
                    "replaceAll": edit
                        .get("replace_all")
                        .or_else(|| edit.get("replaceAll"))
                        .and_then(Value::as_bool)
                        .unwrap_or(false),
                });
                let mut params = json!({
                    "target": target_to_wire(target)?,
                    "edit": edit_wire,
                    "policy": policy_to_wire(require_field(request, "policy")?)?,
                });
                if let Some(expected) = request.get("expected").filter(|v| !v.is_null()) {
                    let version = expected
                        .get("version")
                        .and_then(Value::as_str)
                        .ok_or_else(|| RpcError::new("edit expected requires version"))?;
                    params["expected"] = json!({ "version": version });
                }
                let reply = self.call("fs.edit", params)?;
                let version = reply
                    .get("version")
                    .and_then(Value::as_str)
                    .ok_or_else(|| RpcError::new("fs.edit reply requires version"))?;
                let before = reply
                    .get("before")
                    .and_then(Value::as_str)
                    .unwrap_or_default();
                let after = reply
                    .get("after")
                    .and_then(Value::as_str)
                    .ok_or_else(|| RpcError::new("fs.edit reply requires after"))?;
                Ok(json!({ "outcome": {
                    "version": version,
                    "before": before,
                    "after": after,
                }}))
            }
            face::METHOD_PATCH_TEXT => {
                let target = require_field(request, "target")?;
                let hunks = request
                    .get("hunks")
                    .cloned()
                    .ok_or_else(|| RpcError::new("patch requires hunks"))?;
                let mut params = json!({
                    "target": target_to_wire(target)?,
                    "hunks": hunks,
                    "policy": policy_to_wire(require_field(request, "policy")?)?,
                });
                if let Some(expected) = request.get("expected").filter(|v| !v.is_null()) {
                    let version = expected
                        .get("version")
                        .and_then(Value::as_str)
                        .ok_or_else(|| RpcError::new("patch expected requires version"))?;
                    params["expected"] = json!({ "version": version });
                }
                let reply = self.call("fs.patch", params)?;
                let version = reply
                    .get("version")
                    .and_then(Value::as_str)
                    .ok_or_else(|| RpcError::new("fs.patch reply requires version"))?;
                let before = reply
                    .get("before")
                    .and_then(Value::as_str)
                    .unwrap_or_default();
                let after = reply
                    .get("after")
                    .and_then(Value::as_str)
                    .ok_or_else(|| RpcError::new("fs.patch reply requires after"))?;
                Ok(json!({ "outcome": {
                    "version": version,
                    "before": before,
                    "after": after,
                }}))
            }
            face::METHOD_DELETE_FILE => {
                let target = require_field(request, "target")?;
                let mut params = json!({
                    "target": target_to_wire(target)?,
                    "policy": policy_to_wire(require_field(request, "policy")?)?,
                });
                if let Some(expected) = request.get("expected").filter(|v| !v.is_null()) {
                    let version = expected
                        .get("version")
                        .and_then(Value::as_str)
                        .ok_or_else(|| RpcError::new("delete expected requires version"))?;
                    params["expected"] = json!({ "version": version });
                }
                let reply = self.call("fs.delete", params)?;
                let mut outcome = json!({});
                if let Some(before) = reply.get("before").filter(|v| !v.is_null()) {
                    outcome["before"] = before.clone();
                }
                Ok(json!({ "outcome": outcome }))
            }
            face::METHOD_MOVE_FILE => {
                let source = require_field(request, "source")?;
                let destination = require_field(request, "destination")?;
                let options = request.get("options").cloned().unwrap_or_else(|| json!({}));
                let params = json!({
                    "source": target_to_wire(source)?,
                    "destination": target_to_wire(destination)?,
                    "options": options,
                    "policy": policy_to_wire(require_field(request, "policy")?)?,
                });
                let reply = self.call("fs.move", params)?;
                Ok(json!({ "outcome": reply }))
            }
            face::METHOD_MKDIR => {
                let mut params = json!({ "path": require_str(request, "path")? });
                if let Some(cwd) = request.get("cwd").filter(|v| !v.is_null()) {
                    params["cwd"] = cwd.clone();
                }
                if let Some(policy) = request.get("policy").filter(|v| !v.is_null()) {
                    params["policy"] = policy_to_wire(policy)?;
                }
                let reply = self.call("fs.mkdir", params)?;
                let target = reply
                    .get("target")
                    .and_then(Value::as_str)
                    .ok_or_else(|| RpcError::new("fs.mkdir reply requires target"))?;
                Ok(json!({
                    "created": true,
                    "target": target,
                }))
            }
            face::METHOD_WATCH => Err(RpcError::named(
                "FsError",
                "Filesystem watching is not supported by this provider.",
                Some("FS_IO_ERROR".to_owned()),
            )),
            other => Err(RpcError::new(format!("unknown fs-ssh method {other}"))),
        }
    }
}

fn strip_null_fields(value: Value) -> Value {
    match value {
        Value::Object(map) => Value::Object(
            map.into_iter()
                .filter(|(_, value)| !value.is_null())
                .collect(),
        ),
        other => other,
    }
}

fn require_str(request: &Value, key: &str) -> Result<String, RpcError> {
    request
        .get(key)
        .and_then(Value::as_str)
        .map(str::to_owned)
        .ok_or_else(|| RpcError::new(format!("fs-ssh request requires string field `{key}`")))
}

fn require_field<'a>(request: &'a Value, key: &str) -> Result<&'a Value, RpcError> {
    request
        .get(key)
        .ok_or_else(|| RpcError::new(format!("fs-ssh request requires field `{key}`")))
}

fn target_to_wire(target: &Value) -> Result<Value, RpcError> {
    let target_key = target
        .get("target_key")
        .or_else(|| target.get("targetKey"))
        .and_then(Value::as_str)
        .ok_or_else(|| RpcError::new("target.target_key is required"))?;
    let display_path = target
        .get("display_path")
        .or_else(|| target.get("displayPath"))
        .and_then(Value::as_str)
        .ok_or_else(|| RpcError::new("target.display_path is required"))?;
    Ok(json!({ "targetKey": target_key, "displayPath": display_path }))
}

fn target_from_wire(target: &Value) -> Result<Value, RpcError> {
    let target_key = target
        .get("targetKey")
        .and_then(Value::as_str)
        .ok_or_else(|| RpcError::new("resolved target requires targetKey"))?;
    let display_path = target
        .get("displayPath")
        .and_then(Value::as_str)
        .ok_or_else(|| RpcError::new("resolved target requires displayPath"))?;
    Ok(json!({ "target_key": target_key, "display_path": display_path }))
}

fn kind_fr(kind: &str) -> Result<&'static str, RpcError> {
    match kind {
        "file" => Ok("File"),
        "directory" => Ok("Directory"),
        "other" => Ok("Other"),
        other => Err(RpcError::new(format!("unknown entry kind {other}"))),
    }
}

fn path_kind_fr(kind: &str) -> Result<&'static str, RpcError> {
    match kind {
        "file" => Ok("File"),
        "directory" => Ok("Directory"),
        "symlink" => Ok("Symlink"),
        "other" => Ok("Other"),
        other => Err(RpcError::new(format!("unknown path kind {other}"))),
    }
}

fn info_from_wire(reply: &Value) -> Result<Value, RpcError> {
    if reply.is_null() {
        return Ok(Value::Null);
    }
    Ok(json!({
        "version": reply.get("version").and_then(Value::as_str)
            .ok_or_else(|| RpcError::new("info requires version"))?,
        "kind": kind_fr(reply.get("type").and_then(Value::as_str)
            .ok_or_else(|| RpcError::new("info requires type"))?)?,
        "size": reply.get("size").cloned().filter(|v| !v.is_null()),
    }))
}

fn path_info_from_wire(reply: &Value) -> Result<Value, RpcError> {
    if reply.is_null() {
        return Ok(Value::Null);
    }
    Ok(json!({
        "version": reply.get("version").and_then(Value::as_str)
            .ok_or_else(|| RpcError::new("path info requires version"))?,
        "kind": path_kind_fr(reply.get("type").and_then(Value::as_str)
            .ok_or_else(|| RpcError::new("path info requires type"))?)?,
        "size": reply.get("size").cloned().filter(|v| !v.is_null()),
    }))
}

fn entry_from_wire(entry: &Value) -> Result<Value, RpcError> {
    let target = entry
        .get("target")
        .ok_or_else(|| RpcError::new("entry requires target"))?;
    Ok(json!({
        "name": entry.get("name").and_then(Value::as_str)
            .ok_or_else(|| RpcError::new("entry requires name"))?,
        "kind": kind_fr(entry.get("type").and_then(Value::as_str)
            .ok_or_else(|| RpcError::new("entry requires type"))?)?,
        "target": target_from_wire(target)?,
        "version": entry.get("version").cloned().filter(|v| !v.is_null()),
        "size": entry.get("size").cloned().filter(|v| !v.is_null()),
    }))
}

fn policy_to_wire(policy: &Value) -> Result<Value, RpcError> {
    let mode = policy
        .get("mode")
        .and_then(Value::as_str)
        .ok_or_else(|| RpcError::new("policy requires mode"))?;
    let root = policy
        .get("workspace_root")
        .or_else(|| policy.get("workspaceRoot"))
        .and_then(Value::as_str)
        .ok_or_else(|| RpcError::new("policy requires workspace_root"))?;
    let mut wire = json!({ "mode": mode, "workspaceRoot": root });
    if let Some(session) = policy
        .get("session_id")
        .or_else(|| policy.get("sessionId"))
        .and_then(Value::as_str)
    {
        wire["sessionId"] = json!(session);
    }
    Ok(wire)
}

fn intent_to_wire(intent: &Value) -> Result<Value, RpcError> {
    let kind = intent
        .get("kind")
        .and_then(Value::as_str)
        .ok_or_else(|| RpcError::new("expected intent requires kind"))?;
    match kind {
        "create-if-absent" | "createIfAbsent" => Ok(json!({ "kind": "createIfAbsent" })),
        "replace-if-version" | "replaceIfVersion" => Ok(json!({
            "kind": "replaceIfVersion",
            "version": intent
                .get("version")
                .and_then(Value::as_str)
                .ok_or_else(|| RpcError::new("replace-if-version requires version"))?,
        })),
        other => Err(RpcError::new(format!("unknown write intent kind {other}"))),
    }
}

fn write_outcome_from_wire(reply: &Value) -> Result<Value, RpcError> {
    let mut outcome = json!({
        "operation": reply.get("operation").and_then(Value::as_str)
            .ok_or_else(|| RpcError::new("write result requires operation"))?,
        "version": reply.get("version").and_then(Value::as_str)
            .ok_or_else(|| RpcError::new("write result requires version"))?,
        "after": reply.get("after").and_then(Value::as_str)
            .ok_or_else(|| RpcError::new("write result requires after"))?,
    });
    if let Some(before) = reply.get("before")
        && !before.is_null()
    {
        outcome["before"] = before.clone();
    }
    Ok(outcome)
}
