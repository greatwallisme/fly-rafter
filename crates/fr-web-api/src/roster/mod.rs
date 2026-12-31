// Rust guideline compliant 2026-11-26
//! The W4-a roster adapters (appendix v3 §8.5 rows 1-2/§11.3 rows
//! 429-444): the `workspace` ten-method unary set plus the `follow`
//! stream, and the `workspaceFiles` five read methods plus the
//! `changes` stream.
//!
//! The dsh controllers validate the payload and map the registry
//! refusals onto the Remote error codes; the registry carries the
//! business logic — this adapter is the same forwarder shape the
//! settings adapter rides, with the dsh verbatim texts. The stream
//! tails ride the adapter-poll judgment (the 2026-11-26 user ruling):
//! the opening frames answer at open, the tail names the domain queue
//! the gateway's 16 ms `METHOD_STREAM_POLL` drains.

pub mod directory_picker;
pub mod feedback;
pub mod office;
pub mod plugins;
mod search;
pub mod session_references;
pub mod subagents;
pub mod terminal_jobs;

use fr_wire::services::fs as fs_wire;
use fr_wire::services::{
    schedule as schedule_wire, session_persistence, working_directory, workspace as workspace_wire,
};
use serde_json::{Value, json};

use fr_wire::web_rpc::{RpcError, RpcResult};

use crate::services::Services;

/// The deployment caps (the dsh `WorkspaceFiles.Config` defaults).
const MAX_BYTES: u64 = 2 * 1024 * 1024;
/// The full-file read cap: the wire face is one RPC reply, so the dsh
/// 32 MiB default folds under the reply ceiling with headroom for the
/// base64 expansion (×4/3) and the reply envelope: 11 MiB of bytes
/// encodes to ~14.7 MiB, safely inside the 16 MiB ceiling a 12 MiB cap
/// would touch exactly (PRD 19.2 登记).
const MAX_FILE_BYTES: u64 = 11 * 1024 * 1024;
const MAX_LINES: u64 = 5_000;
const MAX_ENTRIES: usize = 2_000;

/// Dispatches one `workspace/*` call, answering `Some` when this
/// namespace owns it and `None` otherwise.
#[must_use]
pub fn workspace_dispatch(
    services: &dyn Services,
    method: &str,
    args: &Value,
) -> Option<RpcResult> {
    if let Some(result) = environment_dispatch(services, method, args) {
        return Some(result);
    }
    if let Some(result) = archive_dispatch(services, method, args) {
        return Some(result);
    }
    let forward = |wire_method: u32, payload: Value| -> Option<RpcResult> {
        Some(call_workspace(services, wire_method, &payload))
    };
    match method {
        "create" => forward(
            workspace_wire::METHOD_CREATE,
            json!({ "path": args.get("path").cloned().unwrap_or(Value::Null) }),
        ),
        // The dsh Remote takes no request; the registry resolves the
        // host's Documents directory itself.
        "initializeDefault" => forward(workspace_wire::METHOD_INITIALIZE_DEFAULT, json!({})),
        // The blank-title refusal is the adapter's (the dsh commands.rename
        // first arm): the registry sees pre-trimmed titles only.
        "rename" => {
            let title = args.get("title").and_then(Value::as_str).unwrap_or("");
            if title.trim().is_empty() {
                Some(RpcResult::failure(RpcError::new(
                    fr_wire::web_rpc::CODE_BAD_REQUEST,
                    "Workspace rename requires a non-blank title",
                    json!({}),
                )))
            } else {
                forward(
                    workspace_wire::METHOD_RENAME,
                    json!({
                        "workspaceId": args.get("workspaceId").cloned().unwrap_or(Value::Null),
                        "title": title.trim(),
                    }),
                )
            }
        }
        // The dsh delete: an unknown id is the workspace/not-found Remote
        // error (the registry's idempotent false is the domain face; the
        // Remote layer owns the mapping).
        "delete" => {
            let payload =
                json!({ "workspaceId": args.get("workspaceId").cloned().unwrap_or(Value::Null) });
            let result = call_workspace(services, workspace_wire::METHOD_DELETE, &payload);
            match result {
                RpcResult::Ok(success)
                    if success
                        .value
                        .as_ref()
                        .and_then(|value| value.get("deleted"))
                        == Some(&json!(false)) =>
                {
                    Some(RpcResult::failure(RpcError::new(
                        "workspace/not-found",
                        format!(
                            "Workspace \"{}\" not found",
                            args.get("workspaceId")
                                .and_then(Value::as_str)
                                .unwrap_or_default()
                        ),
                        json!({
                            "workspaceId":
                                args.get("workspaceId").cloned().unwrap_or(Value::Null),
                        }),
                    )))
                }
                other => Some(other),
            }
        }
        "insertBefore" => forward(
            workspace_wire::METHOD_INSERT_BEFORE,
            json!({
                "workspaceId": args.get("workspaceId").cloned().unwrap_or(Value::Null),
                "beforeWorkspaceId": args.get("beforeWorkspaceId").cloned().unwrap_or(Value::Null),
            }),
        ),
        "insertSessionBefore" => forward(
            workspace_wire::METHOD_INSERT_SESSION_BEFORE,
            json!({
                "workspaceId": args.get("workspaceId").cloned().unwrap_or(Value::Null),
                "sessionId": args.get("sessionId").cloned().unwrap_or(Value::Null),
                "beforeSessionId": args.get("beforeSessionId").cloned().unwrap_or(Value::Null),
            }),
        ),
        "pinSession" => forward(
            workspace_wire::METHOD_PIN_SESSION,
            json!({ "sessionId": args.get("sessionId").cloned().unwrap_or(Value::Null) }),
        ),
        "unpinSession" => forward(
            workspace_wire::METHOD_UNPIN_SESSION,
            json!({ "sessionId": args.get("sessionId").cloned().unwrap_or(Value::Null) }),
        ),
        "baseline" => forward(workspace_wire::METHOD_BASELINE, json!({})),
        _ => None,
    }
}

/// Dispatches one `workspaceFiles/*` call, answering `Some` when this
/// namespace owns it and `None` otherwise.
#[must_use]
pub fn workspace_files_dispatch(
    services: &dyn Services,
    method: &str,
    args: &Value,
) -> Option<RpcResult> {
    match method {
        "read" => Some(read(services, args)),
        "readBytes" => Some(read_bytes(services, args)),
        "stat" => Some(stat(services, args)),
        "list" => Some(list(services, args)),
        "search" => Some(search::search(services, args)),
        _ => None,
    }
}

/// Dispatches one `workspace/*` or `workspaceFiles/*` stream endpoint,
/// answering the opening frames plus the adapter-poll tail.
///
/// The caller passes the full wire endpoint (`workspace/follow`,
/// `workspaceFiles/changes`), matching the terminal/job stream dispatcher's
/// endpoint contract.
#[must_use]
pub fn workspace_stream_dispatch(
    services: &dyn Services,
    method: &str,
    args: &Value,
) -> Option<Result<WorkspaceStreamOpen, RpcError>> {
    match method {
        "workspace/follow" => Some(follow_open(services)),
        "workspaceFiles/changes" => Some(changes_open(services, args)),
        _ => None,
    }
}

/// One stream-open answer: the opening frames plus the adapter-poll
/// tail identity.
#[derive(Debug)]
pub struct WorkspaceStreamOpen {
    /// The opening frames the gateway queues before the poll tail runs.
    pub frames: Vec<Value>,
    /// The tail document (`{kind:'adapter', streamId, cursor}` — the
    /// gateway's poll face drives the increments from `cursor` on).
    pub tail: Value,
}

/// Dispatches the 0.4 archive admission RPCs (`archiveSession` with
/// `stopActivity`, `archiveAllSessions`, `unarchiveSession`).
fn archive_dispatch(services: &dyn Services, method: &str, args: &Value) -> Option<RpcResult> {
    match method {
        "archiveSession" => Some(call_workspace(
            services,
            workspace_wire::METHOD_ARCHIVE_SESSION,
            &json!({
                "sessionId": args.get("sessionId").cloned().unwrap_or(Value::Null),
                "stopActivity": args.get("stopActivity").cloned().unwrap_or(Value::Null),
            }),
        )),
        // The 0.4 `archiveAllSessions`: an unknown Workspace is the
        // workspace/not-found Remote error (the registry answers
        // `{workspace: null}` on its domain channel).
        "archiveAllSessions" => {
            let workspace_id = args.get("workspaceId").cloned().unwrap_or(Value::Null);
            let result = call_workspace(
                services,
                workspace_wire::METHOD_ARCHIVE_ALL_SESSIONS,
                &json!({ "workspaceId": workspace_id }),
            );
            match result {
                RpcResult::Ok(success)
                    if success
                        .value
                        .as_ref()
                        .and_then(|value| value.get("workspace"))
                        == Some(&Value::Null) =>
                {
                    Some(RpcResult::failure(RpcError::new(
                        "workspace/not-found",
                        format!(
                            "Workspace \"{}\" not found",
                            workspace_id.as_str().unwrap_or_default()
                        ),
                        json!({ "workspaceId": workspace_id }),
                    )))
                }
                other => Some(other),
            }
        }
        "unarchiveSession" => Some(call_workspace(
            services,
            workspace_wire::METHOD_UNARCHIVE_SESSION,
            &json!({ "sessionId": args.get("sessionId").cloned().unwrap_or(Value::Null) }),
        )),
        _ => None,
    }
}

/// Dispatches the 0.4 environment RPCs over the registry's environment
/// faces, answering `Some` when this namespace owns the method.
fn environment_dispatch(services: &dyn Services, method: &str, args: &Value) -> Option<RpcResult> {
    match method {
        // The dsh `workspace.updateEnvironment` (the 0.4 Remote over the
        // registry's `environments.setResources`): the stored environment
        // view after the change.
        "updateEnvironment" => {
            let resources = args.get("resources").cloned().unwrap_or(Value::Null);
            let result = call_workspace(
                services,
                workspace_wire::METHOD_ENVIRONMENT_SET_RESOURCES,
                &json!({
                    "environmentId": args.get("environmentId").cloned().unwrap_or(Value::Null),
                    "resources": resources,
                }),
            );
            Some(map_environment_update(result, &resources))
        }
        // The dsh `workspace.checkResources` (the 0.4 Remote over the
        // registry's `environments.unavailable`): the unavailable resources
        // in the given order.
        "checkResources" => Some(call_workspace(
            services,
            workspace_wire::METHOD_ENVIRONMENT_UNAVAILABLE,
            &json!({ "resources": args.get("resources").cloned().unwrap_or(Value::Null) }),
        )),
        _ => None,
    }
}

/// Calls the workspace registry face and projects the transport
/// refusal or the registry's own error text onto the wire error.
fn call_workspace(services: &dyn Services, wire_method: u32, payload: &Value) -> RpcResult {
    match services.call(workspace_wire::SERVICE_NAME, wire_method, payload) {
        Ok(reply) => {
            // A body-level refusal (`{error: <text>}`) would ride here, but
            // the registry answers every refusal on the wire-failure channel
            // (STATUS_FAILED), which dougong wraps — see below.
            if let Some(error) = reply.get("error") {
                return registry_error(error);
            }
            RpcResult::value(reply)
        }
        Err(error) => registry_refusal(&error),
    }
}

/// Maps one registry refusal onto the dsh Remote error codes (the dsh
/// commands.ts mapping table).
///
/// The refusal crosses dougong as a wire failure whose body text is the
/// host's `service_error` envelope wrapping the registry's own
/// `{error: <text>}` document (the settings `project_refusal` precedent:
/// the `message` field names the callee failure and carries the callee's
/// body verbatim after the `failed: ` separator).
fn registry_refusal(text: &str) -> RpcResult {
    // One level of unwrapping: the envelope's message carries the callee
    // body after `failed: ` (or as a bare JSON document).
    let mut candidate = serde_json::from_str::<Value>(text).ok();
    if let Some(document) = candidate.as_ref()
        && document.get("error").is_none()
        && let Some(message) = document.get("message").and_then(Value::as_str)
    {
        if let Some(position) = message.find("failed: ") {
            candidate = serde_json::from_str(&message[position + "failed: ".len()..]).ok();
        } else if message.trim_start().starts_with('{') {
            candidate = serde_json::from_str(message).ok();
        }
    }
    if let Some(document) = candidate.as_ref()
        && let Some(error) = document.get("error")
    {
        return registry_error(error);
    }
    // Not a wrapped registry refusal (a transport or envelope fault):
    // keep the text diagnosable under gateway/internal.
    transport(text.to_owned())
}

/// The transport failure (`gateway/internal`; the unreachable face is
/// an assembly fact, not a business value).
fn transport(error: String) -> RpcResult {
    RpcResult::failure(RpcError::new(
        fr_wire::web_rpc::CODE_INTERNAL,
        error,
        json!({}),
    ))
}

/// The registry's error document (`{error: <text>}`) mapped onto the
/// dsh Remote error codes (commands.ts mapping table).
fn registry_error(error: &Value) -> RpcResult {
    if let Some(result) = structured_registry_error(error) {
        return result;
    }
    let text = error.as_str().unwrap_or_default().to_owned();
    let (code, details) = if text.contains("is already in use") {
        // `workspace/name-conflict` — the details carry the title.
        let name = text.split('\'').nth(1).unwrap_or_default().to_owned();
        ("workspace/name-conflict", json!({ "name": name }))
    } else if text.starts_with("cannot create a Workspace at") {
        // `workspace/invalid-path` — the details carry the path.
        let path = text.split('"').nth(1).unwrap_or_default().to_owned();
        ("workspace/invalid-path", json!({ "path": path }))
    } else if let Some(id) = text
        .strip_prefix("cannot reorder unknown workspace '")
        .and_then(|rest| rest.strip_suffix('\''))
    {
        ("workspace/not-found", json!({ "workspaceId": id }))
    } else if let Some(id) = text
        .strip_prefix("Workspace \"")
        .and_then(|rest| rest.strip_suffix("\" not found"))
    {
        ("workspace/not-found", json!({ "workspaceId": id }))
    } else if text.starts_with("cannot move session '") {
        // `workspace/move-invalid` — the details carry the ids the text
        // names (the dsh payload shape): sessionId is the first quoted
        // id, workspaceId is the path-quoted segment, and the anchor
        // rides the `before '<id>'` clause when present.
        let session_id = text.split('\'').nth(1).unwrap_or_default();
        let workspace_id = text
            .split("workspace '")
            .nth(1)
            .and_then(|rest| rest.split('\'').next())
            .unwrap_or_default();
        let before = text
            .split("before '")
            .nth(1)
            .and_then(|rest| rest.split('\'').next())
            .filter(|id| !id.is_empty());
        let mut details = json!({
            "workspaceId": workspace_id,
            "sessionId": session_id,
        });
        if let Some(before_id) = before
            && let Some(object) = details.as_object_mut()
        {
            object.insert("beforeSessionId".to_owned(), json!(before_id));
        }
        ("workspace/move-invalid", details)
    } else if let Some(session) = text
        .strip_prefix("cannot archive session '")
        .or_else(|| text.strip_prefix("cannot pin session '"))
        .and_then(|rest| rest.split('\'').next())
    {
        if text.contains("hold no such session") {
            ("session/not-found", json!({ "sessionId": session }))
        } else {
            // `cannot pin ... the session is archived` — the dsh
            // gateway/bad-request mapping.
            (fr_wire::web_rpc::CODE_BAD_REQUEST, json!({}))
        }
    } else {
        (fr_wire::web_rpc::CODE_INTERNAL, json!({}))
    };
    RpcResult::failure(RpcError::new(code, text, details))
}

/// Decodes one structured registry refusal (`{code, message, details}`),
/// carried either as an object or as a JSON string inside the error
/// envelope (the archive admission errors).
fn structured_registry_error(error: &Value) -> Option<RpcResult> {
    let document = match error {
        Value::Object(_) => error.clone(),
        Value::String(text) => serde_json::from_str::<Value>(text).ok()?,
        _ => return None,
    };
    let code = document.get("code").and_then(Value::as_str)?;
    let message = document.get("message").and_then(Value::as_str)?;
    let details = document
        .get("details")
        .cloned()
        .unwrap_or_else(|| json!({}));
    Some(RpcResult::failure(RpcError::new(code, message, details)))
}

/// Maps one `updateEnvironment` refusal onto the dsh `workspace/environment-*`
/// Remote errors: the registry's `environments.setResources` plain texts carry
/// the identity / the requested resources into the details document.
fn map_environment_update(result: RpcResult, resources: &Value) -> RpcResult {
    let RpcResult::Err(failure) = &result else {
        return result;
    };
    let text = failure.error.message.as_str();
    if let Some(id) = text
        .strip_prefix("no environment has the id '")
        .and_then(|rest| rest.strip_suffix('\''))
    {
        return RpcResult::failure(RpcError::new(
            "workspace/environment-not-found",
            format!("environment \"{id}\" not found"),
            json!({ "environmentId": id }),
        ));
    }
    if text == "an environment needs at least one directory"
        || text.starts_with("environment directory '")
        || text.starts_with("environment resource kind '")
    {
        return RpcResult::failure(RpcError::new(
            "workspace/environment-resources-invalid",
            text.to_owned(),
            json!({ "resources": resources }),
        ));
    }
    result
}

/// Resolves one scope (`sessionId` → `{workspaceRoot}`), the dsh
/// `workspaceFileScope` lookup twin: an unknown Session refuses
/// `gateway/lookup-not-found`; a known Session uses its stored header cwd,
/// else the working-directory default (the sandbox-root fallback's wire twin).
#[expect(
    clippy::result_large_err,
    reason = "RpcResult is the wire error document and is intentionally rich; boxing it would only relocate the same bytes"
)]
fn resolve_scope(services: &dyn Services, args: &Value) -> Result<String, RpcResult> {
    let session_id = args
        .get("workspaceFileScopeId")
        .and_then(Value::as_str)
        // The fr office render adapter still carries the W4-a scope object;
        // workspaceFiles itself uses the 0.4 `workspaceFileScopeId`.
        .or_else(|| {
            args.get("workspaceFileScope")
                .and_then(|scope| scope.get("sessionId"))
                .and_then(Value::as_str)
        })
        .filter(|id| !id.is_empty())
        .ok_or_else(|| bad_request("workspaceFileScopeId must be a non-empty string"))?
        .to_owned();
    let rows = services
        .call(
            session_persistence::SERVICE_NAME,
            session_persistence::METHOD_PERSISTED_LIST,
            &json!({}),
        )
        .map_err(transport)?;
    let session = rows
        .get("sessions")
        .and_then(Value::as_array)
        .and_then(|sessions| {
            sessions.iter().find(|row| {
                row.pointer("/header/id").and_then(Value::as_str) == Some(session_id.as_str())
            })
        });
    let Some(session) = session else {
        return Err(RpcResult::failure(RpcError::new(
            "gateway/lookup-not-found",
            "lookup provider \"workspaceFileScope\" did not resolve the requested identity",
            json!({ "field": "workspaceFileScopeId" }),
        )));
    };
    if let Some(cwd) = session
        .pointer("/header/cwd")
        .and_then(Value::as_str)
        .filter(|cwd| !cwd.is_empty())
    {
        return Ok(cwd.to_owned());
    }
    let reply = services
        .call(
            working_directory::SERVICE_NAME,
            working_directory::METHOD_GET,
            &json!({}),
        )
        .map_err(transport)?;
    Ok(reply
        .get("cwd")
        .or_else(|| reply.get("defaultDirectory"))
        .and_then(Value::as_str)
        .unwrap_or("/")
        .to_owned())
}

/// One `gateway/bad-request` failure with empty details.
fn bad_request(message: impl Into<String>) -> RpcResult {
    RpcResult::failure(RpcError::new(
        fr_wire::web_rpc::CODE_BAD_REQUEST,
        message,
        json!({}),
    ))
}

/// Whether a wire path is absolute in POSIX, Windows drive, or UNC
/// syntax (the dsh `assertAbsolutePath`).
fn is_absolute_wire_path(path: &str) -> bool {
    if path.starts_with('/') || path.starts_with("\\\\") {
        return true;
    }
    let bytes = path.as_bytes();
    bytes.len() >= 3
        && bytes[0].is_ascii_alphabetic()
        && bytes[1] == b':'
        && (bytes[2] == b'/' || bytes[2] == b'\\')
}

/// Validates one wire path field: absolute and NUL-free, else the dsh
/// `gateway/bad-request` text (`<name> must be an absolute path`).
#[expect(
    clippy::result_large_err,
    reason = "RpcResult is the wire error document and is intentionally rich"
)]
fn validate_absolute_path(path: &str, name: &str) -> Result<(), RpcResult> {
    if !is_absolute_wire_path(path) || path.contains('\u{0}') {
        return Err(bad_request(format!("{name} must be an absolute path")));
    }
    Ok(())
}

/// Reads and authorizes one `WorkspaceLocation` (`{path, hostId?}`): an
/// optional `hostId` is refused as not authorized (fr composes no remote
/// filesystem provider), and the returned path is the validated absolute
/// wire path (or `baseFile` when the `readBytes` options carry one).
#[expect(
    clippy::result_large_err,
    reason = "RpcResult is the wire error document and is intentionally rich"
)]
fn resolve_location_path(args: &Value, base_file: Option<&str>) -> Result<String, RpcResult> {
    let location = args
        .get("location")
        .and_then(Value::as_object)
        .ok_or_else(|| bad_request("location must be an object with a string path"))?;
    if let Some(host) = location.get("hostId") {
        let host = host
            .as_str()
            .filter(|id| !id.is_empty() && !id.contains('\u{0}'))
            .ok_or_else(|| bad_request("hostId must be a non-empty string when provided"))?;
        return Err(RpcResult::failure(RpcError::new(
            "workspace-file/host-not-authorized",
            format!("Execution host \"{host}\" is not authorized for this Session"),
            json!({ "host": host }),
        )));
    }
    let (raw, name) = match base_file {
        Some(path) => (path, "baseFile"),
        None => (
            location
                .get("path")
                .and_then(Value::as_str)
                .ok_or_else(|| bad_request("location must carry a string path"))?,
            "path",
        ),
    };
    validate_absolute_path(raw, name)?;
    Ok(raw.to_owned())
}

/// Reads one `fs` target doc from one validated absolute wire path.
#[expect(
    clippy::result_large_err,
    reason = "RpcResult is the wire error document and is intentionally rich"
)]
fn fs_target(services: &dyn Services, path: &str) -> Result<crate::services::FsTarget, RpcResult> {
    match services.fs_resolve(path) {
        Ok(Ok(target)) => Ok(target),
        Ok(Err(code)) => Err(RpcResult::failure(RpcError::new(
            fr_wire::web_rpc::CODE_INTERNAL,
            code,
            json!({ "path": path }),
        ))),
        Err(error) => Err(transport(error)),
    }
}

/// The `workspaceFiles.read` arm: the line window over `fs.streamText`
/// chunks (the dsh `cutPage` semantics: lines before the page are
/// counted not kept, the page refuses the moment its bytes exceed the
/// cap, and a final `\n` terminates the last line rather than starting
/// an empty one).
#[expect(
    clippy::too_many_lines,
    reason = "the read arm mirrors the dsh cutPage one stage per block; splitting it would hide the correspondence"
)]
fn read(services: &dyn Services, args: &Value) -> RpcResult {
    let range = args.get("range").cloned().unwrap_or(json!({}));
    let offset = match range.get("offset") {
        None | Some(Value::Null) => 1_u64,
        Some(value) => match integer_at_least(value, 1, "offset") {
            Ok(offset) => offset,
            Err(result) => return result,
        },
    };
    let limit = match range.get("limit") {
        None | Some(Value::Null) => MAX_LINES,
        Some(value) => match integer_at_least(value, 1, "limit") {
            Ok(limit) => limit,
            Err(result) => return result,
        },
    };
    if limit > MAX_LINES {
        return RpcResult::failure(RpcError::new(
            fr_wire::web_rpc::CODE_BAD_REQUEST,
            format!("limit must be at most {MAX_LINES}"),
            json!({}),
        ));
    }
    if let Err(result) = resolve_scope(services, args) {
        return result;
    }
    let path = match resolve_location_path(args, None) {
        Ok(path) => path,
        Err(result) => return result,
    };
    let target = match fs_target(services, &path) {
        Ok(target) => target,
        Err(result) => return result,
    };
    // The stat names the version the page reports (the dsh statOf).
    let info = match services.fs_stat(&target) {
        Ok(Ok(info)) => info,
        Ok(Err(code)) => {
            return RpcResult::failure(RpcError::new(
                fr_wire::web_rpc::CODE_INTERNAL,
                code,
                json!({ "path": path }),
            ));
        }
        Err(error) => return transport(error),
    };
    if info.kind != "file" {
        return RpcResult::failure(RpcError::new(
            "workspace-file/not-regular-file",
            format!("\"{path}\" is a {}", info.kind),
            json!({ "path": path, "kind": info.kind }),
        ));
    }

    // The whole decoded text (the fr fs face carries the stream as one
    // bounded reply; the page cut runs on it).
    let text = match services.call(
        fs_wire::SERVICE_NAME,
        fs_wire::METHOD_READ_TEXT,
        &json!({ "target": target_value(&target) }),
    ) {
        Ok(reply) => reply,
        Err(error) => return transport(error),
    };
    if let Some(error) = text.get("error") {
        return fs_body_error(error, &path);
    }
    let whole = text.get("text").and_then(Value::as_str).unwrap_or_default();
    if whole.contains('\u{0}') {
        return RpcResult::failure(RpcError::new(
            "workspace-file/not-text",
            format!("\"{path}\" contains NUL bytes"),
            json!({ "path": path }),
        ));
    }
    // The dsh line judgment: a final `\n` TERMINATES the last line
    // rather than starting an empty one, so the trailing empty segment a
    // naive split fabricates is dropped (empty text = zero lines).
    let trimmed = whole.strip_suffix('\n').unwrap_or(whole);
    let lines: Vec<&str> = if trimmed.is_empty() {
        Vec::new()
    } else {
        trimmed.split('\n').collect()
    };
    let total = lines.len() as u64;
    let mut page: Vec<&str> = Vec::new();
    let mut bytes = 0_u64;
    let mut index = offset.saturating_sub(1);
    let mut eof = true;
    while index < total {
        let line = lines[usize::try_from(index).unwrap_or(0)];
        bytes += line.len() as u64 + 1; // the line + its newline
        if bytes > MAX_BYTES {
            return RpcResult::failure(RpcError::new(
                "workspace-file/too-large",
                format!(
                    "lines {offset}-{} of \"{path}\" exceed the {MAX_BYTES} byte cap",
                    offset + limit - 1
                ),
                json!({ "path": path, "limit": MAX_BYTES }),
            ));
        }
        page.push(line);
        index += 1;
        if page.len() as u64 >= limit {
            eof = index < total;
            break;
        }
    }
    let stat = stat_of(&info);
    let mut document = stat;
    let Some(value) = document.as_object_mut() else {
        return RpcResult::failure(RpcError::new(
            fr_wire::web_rpc::CODE_INTERNAL,
            "roster stat is not an object",
            json!({ "path": path }),
        ));
    };
    value.insert("offset".to_owned(), json!(offset));
    let page_text = if page.is_empty() {
        String::new()
    } else {
        page.join("\n")
    };
    value.insert("text".to_owned(), json!(page_text));
    value.insert("lines".to_owned(), json!(page.len()));
    let at_page_end = total < offset + page.len() as u64;
    value.insert(
        "eof".to_owned(),
        json!(eof && at_page_end || total == 0 || index >= total),
    );
    RpcResult::value(document)
}

/// The `workspaceFiles.readBytes` arm: the complete file or one byte
/// window (the dsh `readBytes`; the full-file cap folds to the reply
/// ceiling — PRD 19.2 登记).
#[expect(
    clippy::too_many_lines,
    reason = "the readBytes arm mirrors the dsh window/full-file pair one arm per shape; splitting it would hide the correspondence"
)]
fn read_bytes(services: &dyn Services, args: &Value) -> RpcResult {
    if let Err(result) = resolve_scope(services, args) {
        return result;
    }
    let options = args.get("options").cloned().unwrap_or(json!({}));
    let base_file = match options.get("baseFile") {
        None | Some(Value::Null) => None,
        Some(Value::String(base)) => Some(base.clone()),
        Some(_) => return bad_request("baseFile must be an absolute path"),
    };
    let path = match resolve_location_path(args, base_file.as_deref()) {
        Ok(path) => path,
        Err(result) => return result,
    };
    let target = match fs_target(services, &path) {
        Ok(target) => target,
        Err(result) => return result,
    };
    let info = match services.fs_stat(&target) {
        Ok(Ok(info)) => info,
        Ok(Err(code)) => {
            return RpcResult::failure(RpcError::new(
                fr_wire::web_rpc::CODE_INTERNAL,
                code,
                json!({ "path": path }),
            ));
        }
        Err(error) => return transport(error),
    };
    if info.kind != "file" {
        return RpcResult::failure(RpcError::new(
            "workspace-file/not-regular-file",
            format!("\"{path}\" is a {}", info.kind),
            json!({ "path": path, "kind": info.kind }),
        ));
    }

    let mut document;
    let eof;
    let offset;
    match options.get("range") {
        None | Some(Value::Null) => {
            // The full-file arm under the folded cap.
            if info.size > MAX_FILE_BYTES {
                return RpcResult::failure(RpcError::new(
                    "workspace-file/too-large",
                    format!("\"{path}\" exceeds the {MAX_FILE_BYTES} byte full-file cap"),
                    json!({ "path": path, "limit": MAX_FILE_BYTES }),
                ));
            }
            let reply = match services.call(
                fs_wire::SERVICE_NAME,
                fs_wire::METHOD_READ_BYTES,
                &json!({
                    "target": target_value(&target),
                    "max_bytes": MAX_FILE_BYTES,
                }),
            ) {
                Ok(reply) => reply,
                Err(error) => return transport(error),
            };
            if let Some(error) = reply.get("error") {
                return fs_body_error_too_large(error, &path, MAX_FILE_BYTES);
            }
            offset = 0_u64;
            eof = true;
            document = stat_of(&info);
            if let Some(object) = document.as_object_mut() {
                object.insert(
                    "data".to_owned(),
                    json!(reply.get("bytes").cloned().unwrap_or(Value::Null)),
                );
            }
        }
        Some(range) => {
            let range_offset = match range.get("offset") {
                None | Some(Value::Null) => 0_u64,
                Some(value) => match integer_at_least(value, 0, "offset") {
                    Ok(offset) => offset,
                    Err(result) => return result,
                },
            };
            let length = match range.get("length") {
                None | Some(Value::Null) => MAX_BYTES,
                Some(value) => match integer_at_least(value, 1, "length") {
                    Ok(length) => length,
                    Err(result) => return result,
                },
            };
            if length > MAX_BYTES {
                return RpcResult::failure(RpcError::new(
                    "workspace-file/too-large",
                    format!("{length} bytes of \"{path}\" exceed the {MAX_BYTES} byte cap"),
                    json!({ "path": path, "limit": MAX_BYTES }),
                ));
            }
            let reply = match services.call(
                fs_wire::SERVICE_NAME,
                fs_wire::METHOD_READ_BYTE_RANGE,
                &json!({
                    "target": target_value(&target),
                    "offset": range_offset,
                    "length": length,
                }),
            ) {
                Ok(reply) => reply,
                Err(error) => return transport(error),
            };
            if let Some(error) = reply.get("error") {
                return fs_body_error_too_large(error, &path, MAX_BYTES);
            }
            offset = range_offset;
            // The dsh eof judgment: `offset + data.length >= info.size` —
            // the bytes actually read (a short final window overruns the
            // tail), not the requested length.
            let encoded = reply.get("bytes").and_then(Value::as_str).unwrap_or("");
            eof = offset + encoded.len() as u64 >= info.size;
            document = stat_of(&info);
            if let Some(object) = document.as_object_mut() {
                object.insert("data".to_owned(), json!(encoded));
            }
        }
    }
    if let Some(object) = document.as_object_mut() {
        object.insert("offset".to_owned(), json!(offset));
        object.insert("eof".to_owned(), json!(eof));
    }
    RpcResult::value(document)
}

/// The `workspaceFiles.stat` arm.
fn stat(services: &dyn Services, args: &Value) -> RpcResult {
    if let Err(result) = resolve_scope(services, args) {
        return result;
    }
    let path = match resolve_location_path(args, None) {
        Ok(path) => path,
        Err(result) => return result,
    };
    let target = match fs_target(services, &path) {
        Ok(target) => target,
        Err(result) => return result,
    };
    let info = match services.fs_stat(&target) {
        Ok(Ok(info)) => info,
        Ok(Err(code)) => {
            return RpcResult::failure(RpcError::new(
                fr_wire::web_rpc::CODE_INTERNAL,
                code,
                json!({ "path": path }),
            ));
        }
        Err(error) => return transport(error),
    };
    if info.kind != "file" {
        return RpcResult::failure(RpcError::new(
            "workspace-file/not-regular-file",
            format!("\"{path}\" is a {}", info.kind),
            json!({ "path": path, "kind": info.kind }),
        ));
    }

    RpcResult::value(stat_of(&info))
}

/// The `workspaceFiles.list` arm: the direct children of one directory
/// confined to the workspace root (the dsh `inspect` → `confine` →
/// `listDir` chain; the entry cap drops and reports `truncated`).
fn list(services: &dyn Services, args: &Value) -> RpcResult {
    let scope = match resolve_scope(services, args) {
        Ok(scope) => scope,
        Err(result) => return result,
    };
    let path = match resolve_location_path(args, None) {
        Ok(path) => path,
        Err(result) => return result,
    };
    let target = match fs_target(services, &path) {
        Ok(target) => target,
        Err(result) => return result,
    };
    // The confine gate: the resolved target must sit inside the scope
    // (the dsh `contains` check; the escape answer is
    // `workspace-file/outside-workspace` with the request path).
    match services.call(
        fs_wire::SERVICE_NAME,
        fs_wire::METHOD_CONTAINS,
        &json!({
            "parent": { "target_key": scope, "display_path": scope },
            "child": target_value(&target),
        }),
    ) {
        Ok(reply) => {
            if reply.get("contained").and_then(Value::as_bool) != Some(true) {
                return RpcResult::failure(RpcError::new(
                    "workspace-file/outside-workspace",
                    format!("\"{path}\" is outside the workspace"),
                    json!({ "path": path }),
                ));
            }
        }
        Err(error) => return transport(error),
    }
    let entries = match services.fs_list_dir(&target) {
        Ok(Ok(entries)) => entries,
        Ok(Err(code)) => {
            return RpcResult::failure(RpcError::new(
                fr_wire::web_rpc::CODE_INTERNAL,
                code,
                json!({ "path": path }),
            ));
        }
        Err(error) => return transport(error),
    };
    let truncated = entries.len() > MAX_ENTRIES;
    let rows: Vec<Value> = entries
        .into_iter()
        .take(MAX_ENTRIES)
        .map(|entry| {
            // The basename rides the display path's final segment (the
            // fs face carries paths, not basenames); the byte size rides
            // when the entry is a regular file whose stat reported one —
            // the listing face reports names and kinds only, so `size`
            // stays absent (the dsh `directoryEntry` drops the field too
            // when the backend cannot report it cheaply).
            let name = entry
                .display_path
                .rsplit('/')
                .next()
                .unwrap_or(&entry.display_path)
                .to_owned();
            json!({ "name": name, "type": entry.kind })
        })
        .collect();
    // The workspace path of the listed directory relative to the root
    // (empty for the root itself).
    let relative = path
        .strip_prefix(scope.trim_end_matches('/'))
        .unwrap_or("")
        .trim_start_matches('/')
        .to_owned();
    RpcResult::value(json!({
        "path": relative,
        "entries": rows,
        "truncated": truncated,
    }))
}

/// The `workspace.follow` stream open: the baseline snapshot plus the
/// adapter-poll tail (cursor 0 drains every increment the registry has
/// queued since its activation; a fresh stream starts at the live
/// watermark so the tail carries only future changes).
fn follow_open(services: &dyn Services) -> Result<WorkspaceStreamOpen, RpcError> {
    let reply = match services.call(
        workspace_wire::SERVICE_NAME,
        workspace_wire::METHOD_BASELINE,
        &json!({}),
    ) {
        Ok(reply) => reply,
        Err(error) => {
            return Err(RpcError::new(
                fr_wire::web_rpc::CODE_INTERNAL,
                error,
                json!({}),
            ));
        }
    };
    if let Some(error) = reply.get("error") {
        return Err(RpcError::new(
            fr_wire::web_rpc::CODE_INTERNAL,
            error.as_str().unwrap_or_default(),
            json!({}),
        ));
    }
    // The watermark the tail resumes from: PEEK it without draining (a
    // new generation must never steal the frames another live stream has
    // not polled yet — the dsh per-generation feed semantics; every
    // generation still opens with the complete baseline, so the frames
    // another stream later delivers are redundant-but-ordered, and the
    // poll's watermark check keeps the cursor monotone).
    let watermark = match services.call(
        workspace_wire::SERVICE_NAME,
        workspace_wire::METHOD_FOLLOW_WATERMARK,
        &json!({}),
    ) {
        Ok(reply) => reply
            .get("watermark")
            .and_then(Value::as_u64)
            .unwrap_or_default(),
        Err(error) => {
            return Err(RpcError::new(
                fr_wire::web_rpc::CODE_INTERNAL,
                error,
                json!({}),
            ));
        }
    };
    Ok(WorkspaceStreamOpen {
        frames: vec![json!({ "type": "baseline", "value": reply })],
        tail: json!({
            "kind": "adapter",
            "streamId": format!("ws-follow-{}", uuid::Uuid::new_v4()),
            "cursor": watermark,
        }),
    })
}

/// The `workspaceFiles.changes` stream open: the real `watch` refusal
/// arm (the fr fs-local watcher is not landed — the Q105′A judgment —
/// so the stream answers the dsh watch-unavailable error frame verbatim;
/// directory escapes refuse before the watch).
fn changes_open(services: &dyn Services, args: &Value) -> Result<WorkspaceStreamOpen, RpcError> {
    let scope = resolve_scope(services, args).map_err(|result| match result {
        RpcResult::Err(failure) => failure.error,
        RpcResult::Ok(_) => RpcError::plain(
            fr_wire::web_rpc::CODE_INTERNAL,
            "workspace changes answered an unary result on the stream path",
        ),
    })?;
    let path = resolve_location_path(args, None).map_err(|result| match result {
        RpcResult::Err(failure) => failure.error,
        RpcResult::Ok(_) => RpcError::plain(
            fr_wire::web_rpc::CODE_INTERNAL,
            "workspace changes answered an unary result on the stream path",
        ),
    })?;
    let target = fs_target(services, &path).map_err(|result| match result {
        RpcResult::Err(failure) => failure.error,
        RpcResult::Ok(_) => RpcError::plain(
            fr_wire::web_rpc::CODE_INTERNAL,
            "workspace changes answered an unary result on the stream path",
        ),
    })?;
    // The confine gate precedes the watch (the dsh `stat()` arm: a
    // directory outside the workspace refuses with
    // `workspace-file/outside-workspace`).
    match services.call(
        fs_wire::SERVICE_NAME,
        fs_wire::METHOD_CONTAINS,
        &json!({
            "parent": { "target_key": scope, "display_path": scope },
            "child": target_value(&target),
        }),
    ) {
        Ok(reply) => {
            if reply.get("contained").and_then(Value::as_bool) != Some(true) {
                return Err(RpcError::new(
                    "workspace-file/outside-workspace",
                    format!("\"{path}\" is outside the workspace"),
                    json!({ "path": path }),
                ));
            }
        }
        Err(error) => {
            return Err(RpcError::new(
                fr_wire::web_rpc::CODE_INTERNAL,
                error,
                json!({}),
            ));
        }
    }
    // The watch: the fr fs-local provider answers the base-contract
    // refusal, which becomes the stream's error frame (the dsh
    // watch-unsupported arm verbatim).
    match services.call(
        fs_wire::SERVICE_NAME,
        fs_wire::METHOD_WATCH,
        &json!({ "target": target_value(&target) }),
    ) {
        Ok(_) => {
            // A watch that succeeds has no fr producer yet: the stream
            // stays an honest refusal rather than a silent hang.
            Err(RpcError::new(
                "workspace-file/watch-unsupported",
                "Filesystem watching is not supported by this provider.",
                json!({ "path": path }),
            ))
        }
        Err(error) => Err(RpcError::new(
            "workspace-file/watch-unsupported",
            error,
            json!({ "path": path }),
        )),
    }
}

/// One safe-integer-at-least check (the dsh `integerAtLeast`).
#[expect(
    clippy::result_large_err,
    reason = "RpcResult is the wire error document and is intentionally rich"
)]
fn integer_at_least(value: &Value, min: u64, name: &str) -> Result<u64, RpcResult> {
    let number = value.as_f64().unwrap_or(f64::NAN);
    let valid = number.is_finite()
        && number.fract() == 0.0
        && (0.0..=9_007_199_254_740_991.0).contains(&number);
    if !valid {
        return Err(RpcResult::failure(RpcError::new(
            fr_wire::web_rpc::CODE_BAD_REQUEST,
            format!("{name} must be a safe integer"),
            json!({}),
        )));
    }
    #[expect(
        clippy::cast_sign_loss,
        clippy::cast_possible_truncation,
        reason = "the branch predicate already proved the value a non-negative safe integer"
    )]
    let integer = number as u64;
    if integer < min {
        return Err(RpcResult::failure(RpcError::new(
            fr_wire::web_rpc::CODE_BAD_REQUEST,
            format!("{name} must be a safe integer of at least {min}"),
            json!({}),
        )));
    }
    Ok(integer)
}

/// The stat projection (the dsh `statOf`: the absolute display path,
/// the opaque version, and the byte size when the backend reports it).
fn stat_of(info: &crate::services::FileInfo) -> Value {
    let mut object = json!({
        "absolutePath": info.display_path,
        "version": info.version,
    });
    if info.size > 0
        && let Some(object) = object.as_object_mut()
    {
        object.insert("bytes".to_owned(), json!(info.size));
    }
    object
}

/// The fs target document the wire face round-trips.
fn target_value(target: &crate::services::FsTarget) -> Value {
    json!({
        "target_key": target.target_key,
        "display_path": target.display_path,
    })
}

/// The fs face's body-error document: the `{code,message,name}` object the
/// domain answers on a successful wire reply (the 16a `{value}|{error}`
/// judgment). The `code` is the typed classifier; the message renders.
struct FsBodyError {
    code: String,
    message: String,
}

/// Reads one fs body error (`{error:{code,message,name}}`), answering `None`
/// when the reply carries no error body.
fn fs_body_error_of(reply: &Value) -> Option<FsBodyError> {
    let error = reply.get("error")?;
    let code = error
        .get("code")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_owned();
    let message = error
        .get("message")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_owned();
    Some(FsBodyError { code, message })
}

/// Maps one fs body error onto the workspace-file codes: the typed
/// `FS_NOT_TEXT` and `FS_TOO_LARGE` refusals become their dsh words; every
/// other code passes through as `gateway/internal` with the fs text.
fn fs_body_error(error: &Value, path: &str) -> RpcResult {
    let parsed = fs_body_error_of(error).unwrap_or_else(|| FsBodyError {
        code: String::new(),
        message: error.as_str().unwrap_or_default().to_owned(),
    });
    match parsed.code.as_str() {
        "FS_NOT_TEXT" => RpcResult::failure(RpcError::new(
            "workspace-file/not-text",
            format!("\"{path}\" is not UTF-8 text"),
            json!({ "path": path }),
        )),
        "FS_TOO_LARGE" => RpcResult::failure(RpcError::new(
            "workspace-file/too-large",
            format!("\"{path}\" exceeds the read cap"),
            json!({ "path": path, "limit": MAX_BYTES }),
        )),
        _ => RpcResult::failure(RpcError::new(
            fr_wire::web_rpc::CODE_INTERNAL,
            parsed.message,
            json!({ "path": path }),
        )),
    }
}

/// The readBytes classifier: the typed `FS_TOO_LARGE` becomes the dsh word
/// carrying the cap that fired.
fn fs_body_error_too_large(error: &Value, path: &str, limit: u64) -> RpcResult {
    let parsed = fs_body_error_of(error).unwrap_or_else(|| FsBodyError {
        code: String::new(),
        message: error.as_str().unwrap_or_default().to_owned(),
    });
    if parsed.code == "FS_TOO_LARGE" {
        return RpcResult::failure(RpcError::new(
            "workspace-file/too-large",
            format!("\"{path}\" exceeds the {limit} byte cap"),
            json!({ "path": path, "limit": limit }),
        ));
    }
    RpcResult::failure(RpcError::new(
        fr_wire::web_rpc::CODE_INTERNAL,
        parsed.message,
        json!({ "path": path }),
    ))
}

#[cfg(test)]
mod search_tests;
#[cfg(test)]
mod tests;

/// Dispatches one `schedule/*` call, answering `Some` when this
/// namespace owns it and `None` otherwise (the dsh 0.4 Host-wide
/// `@Remote` faces over the migrated `fr-schedule` service).
///
/// Every row is `global` — the dsh `@Remote` signatures carry no
/// `resources`, so no session-scoped resource reader rides.
#[must_use]
pub fn schedule_dispatch(services: &dyn Services, method: &str, args: &Value) -> Option<RpcResult> {
    let forward = |wire_method: u32, document: Value| -> Option<RpcResult> {
        Some(call_schedule(services, wire_method, &document))
    };
    match method {
        "create" | "edit" => forward(
            if method == "create" {
                schedule_wire::METHOD_CREATE
            } else {
                schedule_wire::METHOD_EDIT
            },
            json!({ "request": args }),
        ),
        "list" => {
            if let Some(session_id) = args.get("sessionId").and_then(Value::as_str) {
                // Compatibility shim for the pre-0.4 web client: list this
                // session's active tasks in the old `{records}` shape.
                return Some(call_schedule_compat_list(services, session_id));
            }
            forward(schedule_wire::METHOD_LIST, json!({ "request": args }))
        }
        "catalog" => forward(schedule_wire::METHOD_CATALOG, json!({})),
        "view" => forward(
            schedule_wire::METHOD_VIEW,
            json!({ "id": args.get("id").cloned().unwrap_or(Value::Null) }),
        ),
        "history" => {
            let mut document = json!({
                "id": args.get("id").cloned().unwrap_or(Value::Null),
                "limit": args.get("limit").cloned().unwrap_or(Value::Null),
            });
            if let Some(before) = args.get("before").filter(|value| !value.is_null()) {
                document["before"] = before.clone();
            }
            forward(schedule_wire::METHOD_HISTORY, document)
        }
        "delete" => Some(call_schedule_compat_delete(services, args)),
        "deleteInactive" => forward(schedule_wire::METHOD_DELETE_INACTIVE, json!({})),
        "run" => forward(
            schedule_wire::METHOD_RUN,
            json!({ "id": args.get("id").cloned().unwrap_or(Value::Null) }),
        ),
        "deliveryLimits" => forward(schedule_wire::METHOD_DELIVERY_LIMITS, json!({})),
        _ => None,
    }
}

/// Compatibility list for the pre-0.4 web client: active Host tasks whose
/// target Session is `session_id`, in the old `{records}` wrapper.
fn call_schedule_compat_list(services: &dyn Services, session_id: &str) -> RpcResult {
    match services.call(
        schedule_wire::SERVICE_NAME,
        schedule_wire::METHOD_LIST,
        &json!({ "request": { "active": true } }),
    ) {
        Ok(reply) => {
            let records: Vec<Value> = reply
                .get("items")
                .and_then(Value::as_array)
                .into_iter()
                .flatten()
                .filter(|item| {
                    item.pointer("/target/sessionId").and_then(Value::as_str) == Some(session_id)
                })
                .cloned()
                .collect();
            RpcResult::value(json!({ "records": records }))
        }
        Err(error) => RpcResult::failure(RpcError::new(
            fr_wire::web_rpc::CODE_INTERNAL,
            error,
            json!({}),
        )),
    }
}

/// Compatibility delete for the pre-0.4 web client: the old
/// `{id, deleted, code?}` value shape over the new edit action.
fn call_schedule_compat_delete(services: &dyn Services, args: &Value) -> RpcResult {
    let id = args.get("id").cloned().unwrap_or(Value::Null);
    match services.call(
        schedule_wire::SERVICE_NAME,
        schedule_wire::METHOD_EDIT,
        &json!({ "request": { "id": id, "action": "delete" } }),
    ) {
        Ok(reply) => {
            if reply.get("deleted").and_then(Value::as_bool) == Some(true) {
                RpcResult::value(
                    json!({ "id": reply.get("id").cloned().unwrap_or(Value::Null), "deleted": true }),
                )
            } else if reply.get("code").and_then(Value::as_str) == Some("schedule_not_found") {
                RpcResult::value(
                    json!({ "id": id, "deleted": false, "code": "schedule_not_found" }),
                )
            } else {
                RpcResult::value(reply)
            }
        }
        Err(error) => RpcResult::failure(RpcError::new(
            fr_wire::web_rpc::CODE_INTERNAL,
            error,
            json!({}),
        )),
    }
}

/// The Schedule input error codes the Remote transport maps onto
/// `schedule/input-invalid` (dsh `ScheduleInputErrorCode`).
const SCHEDULE_INPUT_CODES: [&str; 8] = [
    "invalid_prompt",
    "invalid_selector",
    "invalid_rule",
    "invalid_time_zone",
    "not_future",
    "time_out_of_range",
    "frequency_too_high",
    "subagent_session",
];

/// Calls the schedule face and projects the transport refusal onto the
/// wire error (the domain answers its business values — including the
/// `{code, message}` refusals — on the OK channel, so this is a pure
/// transport mapping).
fn call_schedule(services: &dyn Services, wire_method: u32, payload: &Value) -> RpcResult {
    match services.call(schedule_wire::SERVICE_NAME, wire_method, payload) {
        Ok(reply) => {
            if let Some(code) = reply.get("code").and_then(Value::as_str)
                && let Some(message) = reply.get("message").and_then(Value::as_str)
            {
                if SCHEDULE_INPUT_CODES.contains(&code) {
                    return RpcResult::failure(RpcError::new(
                        "schedule/input-invalid",
                        message,
                        json!({ "code": code }),
                    ));
                }
                if code.starts_with("schedule/")
                    || code.starts_with("workspace/")
                    || code.starts_with("session/")
                {
                    let mut details = reply.as_object().cloned().unwrap_or_default();
                    details.remove("code");
                    details.remove("message");
                    return RpcResult::failure(RpcError::new(
                        code,
                        message,
                        Value::Object(details),
                    ));
                }
                return RpcResult::failure(RpcError::new(
                    fr_wire::web_rpc::CODE_INTERNAL,
                    message,
                    json!({}),
                ));
            }
            RpcResult::value(reply)
        }
        Err(error) => RpcResult::failure(RpcError::new(
            fr_wire::web_rpc::CODE_INTERNAL,
            error,
            json!({}),
        )),
    }
}
