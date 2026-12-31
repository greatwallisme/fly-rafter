// Rust guideline compliant 2026-11-25
//! The interaction/aux RPC namespaces (appendix v3 §11.3 W2 remainder;
//! REQ-FR-WEB-INTERACTION).
//!
//! Six namespaces over one dispatcher, same shape as the session adapter:
//! `commands.list/execute`, the seven `goals.*` methods, the continued
//! `userQuestions.answer`, the `userQuestions.attachWait` stream status
//! poll, `permissionPresets.catalog`, `skills.list`, and
//! `fileReferences.list`. Each adapter composes the existing fr domain
//! services over the [`Services`] seam and answers the dsh error codes
//! verbatim; an unreachable composed service is `gateway/internal`.
//!
//! The dsh `lookup: agent` parameter (the wire field `agentId`, the
//! resource kind `session` — core/agent/src/index.ts:258) is carried by
//! the descriptor's `agentId` argument plus the adapter's session
//! resource reader, which reads that field too.

use serde_json::{Value, json};

use fr_wire::services::{
    commands, goals, permission_presets, session_persistence, skills, user_questions,
    working_directory,
};
use fr_wire::web_rpc::{RpcError, RpcResult};

use crate::services::Services;

/// One decoded RPC call: the endpoint's arguments.
#[derive(Debug, Clone, Copy)]
pub struct Call<'a> {
    /// The `namespace/method` endpoint.
    pub endpoint: &'a str,
    /// The validated named arguments.
    pub args: &'a Value,
}

/// Dispatches one interaction/aux method to its adapter, answering
/// `Some(_)` when one of the six namespaces owns the endpoint and `None`
/// when it does not (the session adapter and later slices then answer).
///
/// An unexported method in an owned namespace answers the truthful
/// `gateway/invocation-unavailable`.
pub fn dispatch(services: &dyn Services, call: Call<'_>) -> Option<RpcResult> {
    let (namespace, method) = fr_wire::web_rpc::parse_endpoint(call.endpoint)?;
    let owned = matches!(
        namespace,
        "commands" | "goals" | "userQuestions" | "permissionPresets" | "skills" | "fileReferences"
    );
    let outcome = match namespace {
        "commands" => commands_dispatch(services, method, call.args),
        "goals" => goals_dispatch(services, method, call.args),
        "userQuestions" => user_questions_dispatch(services, method, call.args),
        "permissionPresets" => permission_presets_dispatch(services, method, call.args),
        "skills" => skills_dispatch(services, method, call.args),
        "fileReferences" => file_references_dispatch(services, method, call.args),
        _ => None,
    };
    if owned && outcome.is_none() {
        return Some(RpcResult::failure(RpcError::at_endpoint(
            fr_wire::web_rpc::CODE_INVOCATION_UNAVAILABLE,
            call.endpoint,
            format!("this build exports no such {namespace} method"),
        )));
    }
    outcome
}

/// A domain failure as a `RpcResult` with the code, message, and details.
fn failure(code: &str, message: impl Into<String>, details: Value) -> RpcResult {
    RpcResult::failure(RpcError::new(code, message, details))
}

/// A `gateway/bad-request` failure with an empty details map.
fn bad_request(message: impl Into<String>) -> RpcResult {
    failure(
        fr_wire::web_rpc::CODE_BAD_REQUEST,
        message,
        Value::Object(serde_json::Map::new()),
    )
}

/// A `gateway/internal` failure with empty details.
fn internal(message: impl Into<String>) -> RpcResult {
    failure(
        fr_wire::web_rpc::CODE_INTERNAL,
        message,
        Value::Object(serde_json::Map::new()),
    )
}

/// One argument as a non-empty string, or a `gateway/bad-request`.
#[expect(
    clippy::result_large_err,
    reason = "RpcResult is the wire error document and is intentionally rich; boxing it would only relocate the same bytes"
)]
fn require_string(args: &Value, field: &str) -> Result<String, RpcResult> {
    args.get(field)
        .and_then(Value::as_str)
        .filter(|value| !value.is_empty())
        .map(str::to_owned)
        .ok_or_else(|| bad_request(format!("{field} must be a non-empty string")))
}

/// Projects one domain error-reply document (`{error: {code, message}}`
/// — the fr-commands/goals/user-questions refusal shape) onto the wire.
///
/// The domain code rides verbatim (the deliberate 1:1 deviation named in
/// the contract: dsh `rpcFailure` compresses a non-`RemoteError`
/// `HarnessError` into `gateway/internal`, but the UI reads only the
/// `{code, message}` pair off the failure, so the direct code carries the
/// same routing semantics with less information loss).
fn domain_error(reply: &Value) -> RpcResult {
    let code = reply
        .pointer("/error/code")
        .and_then(Value::as_str)
        .unwrap_or(fr_wire::web_rpc::CODE_INTERNAL);
    let message = reply
        .pointer("/error/message")
        .and_then(Value::as_str)
        .unwrap_or("domain refusal");
    failure(code, message, json!({}))
}

/// Wraps one transport refusal as `gateway/internal`.
fn transport(error: String) -> RpcResult {
    internal(error)
}

// ---- commands ---------------------------------------------------------

fn commands_dispatch(services: &dyn Services, method: &str, args: &Value) -> Option<RpcResult> {
    match method {
        "list" => Some(commands_list(services, args)),
        "execute" => Some(commands_execute(services, args)),
        _ => None,
    }
}

/// `commands.list{agentId}` — the descriptor rows verbatim (the domain
/// keeps them name-ascending).
fn commands_list(services: &dyn Services, args: &Value) -> RpcResult {
    let agent_id = match require_string(args, "agentId") {
        Ok(agent_id) => agent_id,
        Err(error) => return error,
    };
    let reply = match services.call(
        commands::SERVICE_NAME,
        commands::METHOD_LIST,
        &json!({ "agent": agent_id }),
    ) {
        Ok(reply) => reply,
        Err(error) => return transport(error),
    };
    RpcResult::value(
        json!({ "commands": reply.get("commands").cloned().unwrap_or_else(|| json!([])) }),
    )
}

/// `commands.execute{agentId, line, submittedAttachments?}` — an
/// unmatched line is `null` (the dsh `undefined` wire form), a match
/// projects `{commandId, result}`.
fn commands_execute(services: &dyn Services, args: &Value) -> RpcResult {
    let agent_id = match require_string(args, "agentId") {
        Ok(agent_id) => agent_id,
        Err(error) => return error,
    };
    let line = match require_string(args, "line") {
        Ok(line) => line,
        Err(error) => return error,
    };
    // The dsh `commands.execute` takes a live Agent: the typert `agent`
    // lookup resolves (resumes) a stored Session before the command runs.
    // Without this the command lifecycle's `command/run` append hits the
    // live-only persistence face and fails with "is not live in this store".
    if let Err(error) = crate::session::ensure_live(services, &agent_id) {
        return error;
    }
    let mut request = json!({ "agent": agent_id, "rawInput": line });
    if let Some(attachments) = args
        .get("submittedAttachments")
        .filter(|value| value.is_array())
    {
        request["attachments"] = attachments.clone();
    }
    let reply = match services.call(commands::SERVICE_NAME, commands::METHOD_EXECUTE, &request) {
        Ok(reply) => reply,
        Err(error) => return transport(error),
    };
    if reply.get("matched").and_then(Value::as_bool) == Some(true) {
        RpcResult::value(json!({
            "commandId": reply.get("commandId").cloned().unwrap_or(Value::Null),
            "result": reply.get("result").cloned().unwrap_or(Value::Null),
        }))
    } else {
        RpcResult::value(Value::Null)
    }
}

// ---- goals ------------------------------------------------------------

/// The `{id, revision}` ref one mutation reads, or a `gateway/bad-request`.
#[expect(
    clippy::result_large_err,
    reason = "RpcResult is the wire error document and is intentionally rich; boxing it would only relocate the same bytes"
)]
fn goal_ref(args: &Value) -> Result<Value, RpcResult> {
    let revision = args
        .pointer("/ref/revision")
        .and_then(Value::as_i64)
        .ok_or_else(|| bad_request("ref.revision must be an integer"))?;
    let id = args
        .pointer("/ref/id")
        .and_then(Value::as_str)
        .filter(|id| !id.is_empty())
        .ok_or_else(|| bad_request("ref.id must be a non-empty string"))?;
    Ok(json!({ "id": id, "revision": revision }))
}

/// One goal mutation request over the wire shape (`agent` + `id` +
/// `revision` + the method's own fields).
fn goal_request(args: &Value, reference: &Value) -> Value {
    json!({
        "agent": args.get("agentId").cloned().unwrap_or(Value::Null),
        "id": reference.get("id").cloned().unwrap_or(Value::Null),
        "revision": reference.get("revision").cloned().unwrap_or(Value::Null),
    })
}

fn goals_dispatch(services: &dyn Services, method: &str, args: &Value) -> Option<RpcResult> {
    let outcome = match method {
        "get" => goals_get(services, args),
        "edit" => goals_edit(services, args),
        "pause" => goals_transition(services, args, goals::METHOD_PAUSE),
        "resume" => goals_transition(services, args, goals::METHOD_RESUME),
        "complete" => goals_transition(services, args, goals::METHOD_COMPLETE),
        "clear" => goals_clear(services, args),
        "remoteExportCreate" => goals_remote_export_create(services, args),
        _ => return None,
    };
    Some(outcome)
}

/// `goals.get{agentId}` — `{goal: View | null}`.
fn goals_get(services: &dyn Services, args: &Value) -> RpcResult {
    let agent_id = match require_string(args, "agentId") {
        Ok(agent_id) => agent_id,
        Err(error) => return error,
    };
    let reply = match services.call(
        goals::SERVICE_NAME,
        goals::METHOD_GET,
        &json!({ "agent": agent_id }),
    ) {
        Ok(reply) => reply,
        Err(error) => return transport(error),
    };
    if reply.get("error").is_some() {
        return domain_error(&reply);
    }
    RpcResult::value(json!({ "goal": reply.get("goal").cloned().unwrap_or(Value::Null) }))
}

/// `goals.edit{agentId, ref, request}` — the request object rides
/// verbatim (`objective` / `maxGoalRounds`).
fn goals_edit(services: &dyn Services, args: &Value) -> RpcResult {
    let reference = match goal_ref(args) {
        Ok(reference) => reference,
        Err(error) => return error,
    };
    let Some(request) = args.get("request").filter(|value| value.is_object()) else {
        return bad_request("request must be an object");
    };
    let mut payload = goal_request(args, &reference);
    if let Some(objective) = request.get("objective") {
        payload["objective"] = objective.clone();
    }
    // The domain face reads `max_goal_rounds` (the fr goal wire keys are
    // snake_case; the dsh camelCase key is this adapter's input).
    if let Some(rounds) = request.get("maxGoalRounds") {
        payload["max_goal_rounds"] = rounds.clone();
    }
    goals_mutation(services, goals::METHOD_EDIT, &payload)
}

/// `goals.pause/resume/complete{agentId, ref}` — the shared transition
/// shape.
fn goals_transition(services: &dyn Services, args: &Value, method: u32) -> RpcResult {
    let reference = match goal_ref(args) {
        Ok(reference) => reference,
        Err(error) => return error,
    };
    goals_mutation(services, method, &goal_request(args, &reference))
}

/// `goals.clear{agentId, ref}` — `{}` on success (the tombstone rides the
/// `goal/change` log, not the reply).
fn goals_clear(services: &dyn Services, args: &Value) -> RpcResult {
    let reference = match goal_ref(args) {
        Ok(reference) => reference,
        Err(error) => return error,
    };
    let reply = match services.call(
        goals::SERVICE_NAME,
        goals::METHOD_CLEAR,
        &goal_request(args, &reference),
    ) {
        Ok(reply) => reply,
        Err(error) => return transport(error),
    };
    if reply.get("error").is_some() {
        return domain_error(&reply);
    }
    RpcResult::value(json!({}))
}

/// `goals.remoteExportCreate{agentId, request}` — the created goal's
/// `{ref: {id, revision}}` identity (never the full view).
fn goals_remote_export_create(services: &dyn Services, args: &Value) -> RpcResult {
    let agent_id = match require_string(args, "agentId") {
        Ok(agent_id) => agent_id,
        Err(error) => return error,
    };
    let Some(request) = args.get("request").filter(|value| value.is_object()) else {
        return bad_request("request must be an object");
    };
    let mut payload = json!({ "agent": agent_id });
    if let Some(objective) = request.get("objective") {
        payload["objective"] = objective.clone();
    }
    if let Some(rounds) = request.get("maxGoalRounds") {
        payload["max_goal_rounds"] = rounds.clone();
    }
    let reply = match services.call(goals::SERVICE_NAME, goals::METHOD_CREATE, &payload) {
        Ok(reply) => reply,
        Err(error) => return transport(error),
    };
    if reply.get("error").is_some() {
        return domain_error(&reply);
    }
    let view = reply.get("goal").cloned().unwrap_or(Value::Null);
    RpcResult::value(json!({
        "ref": {
            "id": view.get("id").cloned().unwrap_or(Value::Null),
            "revision": view.get("revision").cloned().unwrap_or(Value::Null),
        }
    }))
}

/// One goal mutation: a domain error reply projects verbatim, a success
/// projects `{goal: View}`.
fn goals_mutation(services: &dyn Services, method: u32, payload: &Value) -> RpcResult {
    let reply = match services.call(goals::SERVICE_NAME, method, payload) {
        Ok(reply) => reply,
        Err(error) => return transport(error),
    };
    if reply.get("error").is_some() {
        return domain_error(&reply);
    }
    RpcResult::value(json!({ "goal": reply.get("goal").cloned().unwrap_or(Value::Null) }))
}

// ---- userQuestions ----------------------------------------------------

fn user_questions_dispatch(
    services: &dyn Services,
    method: &str,
    args: &Value,
) -> Option<RpcResult> {
    match method {
        "answer" => Some(user_questions_answer(services, args)),
        // The attachWait stream opens through `webApi#stream-open`, never
        // the unary seat; the gateway answers `gateway/signature-invalid`
        // before it gets here, so this arm is a truthful backstop.
        "attachWait" => Some(RpcResult::failure(RpcError::at_endpoint(
            fr_wire::web_rpc::CODE_SIGNATURE_INVALID,
            "userQuestions/attachWait",
            "stream methods must be opened through the stream carrier",
        ))),
        _ => None,
    }
}

/// `userQuestions.answer{agentId, callId, answer}` — forwards the batch to
/// the new `user-questions#answer` face (`answered: true/false` or the
/// domain error reply).
fn user_questions_answer(services: &dyn Services, args: &Value) -> RpcResult {
    let agent_id = match require_string(args, "agentId") {
        Ok(agent_id) => agent_id,
        Err(error) => return error,
    };
    let call_id = match require_string(args, "callId") {
        Ok(call_id) => call_id,
        Err(error) => return error,
    };
    if let Err(error) = ensure_known_session(services, &agent_id) {
        return error;
    }
    let Some(answer) = args.get("answer").filter(|value| value.is_object()) else {
        return bad_request("answer must be an object");
    };
    let payload = json!({
        "agent": agent_id,
        "callId": call_id,
        "answer": { "answers": answer.get("answers").cloned().unwrap_or_else(|| json!([])) },
    });
    let reply = match services.call(
        user_questions::SERVICE_NAME,
        user_questions::METHOD_ANSWER,
        &payload,
    ) {
        Ok(reply) => reply,
        Err(error) => return transport(error),
    };
    if reply.get("error").is_some() {
        return domain_error(&reply);
    }
    RpcResult::value(
        json!({ "answered": reply.get("answered").and_then(Value::as_bool).unwrap_or(false) }),
    )
}

/// The `userQuestions.attachWait` stream open: one `{remainingMs}` frame
/// while a foreground wait is live, then end; a call without a wait ends
/// immediately (the dsh `wait === undefined` arm).
///
/// The wait polls `user-questions#wait-status` on a bounded slice and
/// never holds a lock while waiting (the W2-d lock-order judgment).
#[derive(Debug)]
pub struct AttachWaitOpen {
    /// The first frame, when a wait is live.
    pub frames: Vec<Value>,
}

/// Opens one `attachWait` stream over the wire arguments.
///
/// # Errors
///
/// A missing argument or an unreachable `user-questions` face.
#[expect(
    clippy::result_large_err,
    reason = "RpcResult is the wire error document and is intentionally rich; boxing it would only relocate the same bytes"
)]
pub fn attach_wait_open(
    services: &dyn Services,
    args: &Value,
) -> Result<AttachWaitOpen, RpcResult> {
    let agent_id = require_string(args, "agentId")?;
    let call_id = require_string(args, "callId")?;
    let reply = services
        .call(
            user_questions::SERVICE_NAME,
            user_questions::METHOD_WAIT_STATUS,
            &json!({ "agent": agent_id, "callId": call_id }),
        )
        .map_err(transport)?;
    if reply.get("error").is_some() {
        return Err(domain_error(&reply));
    }
    let Some(wait) = reply.get("wait").filter(|value| value.is_object()) else {
        // No live wait: the stream ends immediately with zero data frames
        // (the dsh `attach` arm on an absent wait).
        return Ok(AttachWaitOpen { frames: Vec::new() });
    };
    let deadline = wait
        .get("deadlineMs")
        .and_then(Value::as_u64)
        .ok_or_else(|| internal("wait-status reply carries no deadlineMs"))?;
    let now = now_ms();
    let remaining = deadline.saturating_sub(now);
    Ok(AttachWaitOpen {
        frames: vec![json!({ "remainingMs": remaining })],
    })
}

/// The host-clock epoch milliseconds (the `remainingMs` clock).
#[must_use]
pub fn now_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |elapsed| u64::try_from(elapsed.as_millis()).unwrap_or(0))
}

/// The attachWait poll: whether the polled wait has settled (the stream
/// then ends and the claim releases).
///
/// # Errors
///
/// An unreachable `user-questions` face.
#[expect(
    clippy::result_large_err,
    reason = "RpcResult is the wire error document and is intentionally rich; boxing it would only relocate the same bytes"
)]
pub fn attach_wait_settled(
    services: &dyn Services,
    agent_id: &str,
    call_id: &str,
) -> Result<bool, RpcResult> {
    let reply = services
        .call(
            user_questions::SERVICE_NAME,
            user_questions::METHOD_WAIT_STATUS,
            &json!({ "agent": agent_id, "callId": call_id }),
        )
        .map_err(transport)?;
    Ok(reply
        .pointer("/wait/settled")
        .and_then(Value::as_bool)
        .unwrap_or(true))
}

// ---- permissionPresets ------------------------------------------------

fn permission_presets_dispatch(
    services: &dyn Services,
    method: &str,
    args: &Value,
) -> Option<RpcResult> {
    match method {
        "catalog" => Some(permission_presets_catalog(services, args)),
        _ => None,
    }
}

/// `permissionPresets.catalog{}` — the domain catalog with the dsh wire
/// keys (`defaultOptions` / `defaultPreset`; the fr serde field names are
/// `snake_case`, so the projection renames them).
fn permission_presets_catalog(services: &dyn Services, args: &Value) -> RpcResult {
    let _ = args;
    let reply = match services.call(
        permission_presets::SERVICE_NAME,
        permission_presets::METHOD_CATALOG,
        &json!({}),
    ) {
        Ok(reply) => reply,
        Err(error) => return transport(error),
    };
    let options = reply.get("options").cloned().unwrap_or_else(|| json!([]));
    let default_options = reply
        .get("default_options")
        .cloned()
        .unwrap_or_else(|| json!([]));
    let default_preset = reply
        .get("default_preset")
        .cloned()
        .unwrap_or_else(|| json!(""));
    RpcResult::value(json!({
        "options": options,
        "defaultOptions": default_options,
        "defaultPreset": default_preset,
    }))
}

// ---- skills -----------------------------------------------------------

fn skills_dispatch(services: &dyn Services, method: &str, args: &Value) -> Option<RpcResult> {
    match method {
        "list" => Some(skills_list(services, args)),
        _ => None,
    }
}

/// `skills.list{sessionId}` — the user-invocable catalog with the dsh
/// `modelInvocable` key filled with the registry's honest `false` (the
/// fr skill face carries no model-invocation row), and the dsh
/// `session/not-found` mapping for an unknown session.
fn skills_list(services: &dyn Services, args: &Value) -> RpcResult {
    let session_id = match require_string(args, "sessionId") {
        Ok(session_id) => session_id,
        Err(error) => return error,
    };
    if let Err(error) = ensure_known_session(services, &session_id) {
        return error;
    }
    let reply = match services.call(
        skills::SERVICE_NAME,
        skills::METHOD_LIST,
        &json!({ "session": session_id }),
    ) {
        Ok(reply) => reply,
        Err(error) => return transport(error),
    };
    let rows = reply
        .get("skills")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default()
        .into_iter()
        .map(|row| {
            let mut projected = row;
            projected["modelInvocable"] = json!(false);
            projected
        })
        .collect::<Vec<_>>();
    RpcResult::value(json!({ "skills": rows }))
}

/// Whether one session has a persisted row (`session/not-found` when it
/// does not — the dsh `SESSION_QUERY_SESSION_NOT_FOUND` mapping).
#[expect(
    clippy::result_large_err,
    reason = "RpcResult is the wire error document and is intentionally rich; boxing it would only relocate the same bytes"
)]
fn ensure_known_session(services: &dyn Services, session_id: &str) -> Result<(), RpcResult> {
    let known = services
        .list_session_headers()
        .map_err(transport)?
        .iter()
        .any(|row| row.id == session_id);
    if known {
        Ok(())
    } else {
        Err(failure(
            "session/not-found",
            format!("session \"{session_id}\" not found"),
            json!({ "sessionId": session_id }),
        ))
    }
}

// ---- fileReferences ---------------------------------------------------

fn file_references_dispatch(
    services: &dyn Services,
    method: &str,
    args: &Value,
) -> Option<RpcResult> {
    match method {
        "list" => Some(file_references_list(services, args)),
        _ => None,
    }
}

/// The workspace index budget (the dsh `DEFAULT_FILE_SEARCH_MAX_ENTRIES`,
/// the fr-tui judgment value).
pub const MAX_INDEX_ENTRIES: usize = 50_000;

/// The per-query candidate cap (the fr-tui judgment value).
pub const MAX_FILE_CANDIDATES: usize = 20;

/// Directory basenames never offered or traversed (the dsh
/// `DEFAULT_FILE_SEARCH_EXCLUDED_DIRECTORIES` list, verbatim from the
/// fr-tui port; `lib` deliberately absent).
pub const EXCLUDED_DIRECTORIES: [&str; 15] = [
    ".git",
    "node_modules",
    "dist",
    "build",
    "out",
    "coverage",
    "target",
    ".next",
    ".nuxt",
    ".turbo",
    ".venv",
    "__pycache__",
    ".pytest_cache",
    ".mypy_cache",
    ".gradle",
];

/// Whether one directory basename stays out of the candidate universe.
#[must_use]
pub fn is_excluded_directory(name: &str) -> bool {
    EXCLUDED_DIRECTORIES.contains(&name)
}

/// Whether a path may surface for a bare (no `/`) query (the dsh
/// `visibleForGlobalQuery` gate over hidden segments).
#[must_use]
pub fn visible_for_global_query(path: &str, query: &str) -> bool {
    if query.starts_with('.') || query.contains("/.") {
        return true;
    }
    !path.split('/').any(|segment| segment.starts_with('.'))
}

/// Case-insensitive subsequence gap score (the dsh `subsequenceScore`).
#[must_use]
fn subsequence_score(target: &str, query: &str) -> Option<i64> {
    let chars: Vec<char> = target.chars().collect();
    let mut cursor = 0_usize;
    let mut gap = 0_i64;
    for qc in query.chars() {
        let found = cursor + chars[cursor..].iter().position(|&tc| tc == qc)?;
        gap += i64::try_from(found - cursor).unwrap_or(i64::MAX);
        cursor = found + 1;
    }
    Some((100 - gap).max(0))
}

/// The dsh `scoreCandidate` table (exact 1000 > prefix 900 > substring
/// 700 > path substring 500 > subsequence 300 + gap decay, +25 directory
/// bonus).
#[must_use]
pub fn score_candidate(path: &str, is_dir: bool, query: &str) -> Option<i64> {
    if query.is_empty() {
        return Some(0);
    }
    let lowered = path.to_lowercase();
    let needle = query.to_lowercase();
    let name = lowered.rsplit('/').next().unwrap_or(&lowered);
    let bonus = i64::from(is_dir) * 25;
    if name == needle {
        return Some(1_000 + bonus);
    }
    if name.starts_with(&needle) {
        return Some(900 + bonus);
    }
    if name.contains(&needle) {
        return Some(700 + bonus);
    }
    if lowered.contains(&needle) {
        return Some(500 + bonus);
    }
    subsequence_score(&lowered, &needle).map(|subsequence| 300 + subsequence + bonus)
}

/// One candidate row (the dsh `FileReferenceCandidate`).
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct FileReferenceCandidate {
    /// User-facing path accepted by normal prompts and filesystem tools.
    pub path: String,
    /// Directories keep completion open; files finish the mention.
    pub kind: &'static str,
}

/// `fileReferences.list{agentId, query}` — the two local routes (one live
/// directory for a query carrying `/`, the bounded workspace index for a
/// bare word), over the `fs` service reads.
fn file_references_list(services: &dyn Services, args: &Value) -> RpcResult {
    let agent_id = match require_string(args, "agentId") {
        Ok(agent_id) => agent_id,
        Err(error) => return error,
    };
    let query = args
        .get("query")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_owned();
    if let Err(error) = ensure_known_session(services, &agent_id) {
        return error;
    }
    let cwd = match session_cwd(services, &agent_id) {
        Ok(cwd) => cwd,
        Err(error) => return error,
    };
    let paths = if query.contains('/') {
        directory_candidates(services, &cwd, &query)
    } else {
        index_candidates(services, &cwd, &query)
    };
    let rows = paths
        .into_iter()
        .map(|path| FileReferenceCandidate {
            kind: if path.ends_with('/') {
                "directory"
            } else {
                "file"
            },
            path: path.trim_end_matches('/').to_owned(),
        })
        .collect::<Vec<_>>();
    RpcResult::value(serde_json::to_value(rows).unwrap_or_else(|_| json!([])))
}

/// One session's working directory (live header cwd → persisted header
/// cwd → the working-directory default; the dsh skill-catalog cwd order).
#[expect(
    clippy::result_large_err,
    reason = "RpcResult is the wire error document and is intentionally rich; boxing it would only relocate the same bytes"
)]
pub(crate) fn session_cwd(services: &dyn Services, session_id: &str) -> Result<String, RpcResult> {
    let rows = services
        .call(
            session_persistence::SERVICE_NAME,
            session_persistence::METHOD_PERSISTED_LIST,
            &json!({}),
        )
        .map_err(transport)?;
    let cwd = rows
        .get("sessions")
        .and_then(Value::as_array)
        .and_then(|sessions| {
            sessions
                .iter()
                .find(|row| row.pointer("/header/id").and_then(Value::as_str) == Some(session_id))
                .and_then(|row| {
                    row.pointer("/header/cwd")
                        .and_then(Value::as_str)
                        .map(str::to_owned)
                })
        });
    if let Some(cwd) = cwd {
        return Ok(cwd);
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

/// Lists one directory's direct children (the `@dir/fragment` route) over
/// the `fs` service: resolve → list-dir → rank, with the hidden-segment
/// and excluded-directory rules of the fr-tui port.
fn directory_candidates(services: &dyn Services, cwd: &str, query: &str) -> Vec<String> {
    let (directory, fragment) = match query.rsplit_once('/') {
        Some((directory, fragment)) => (directory, fragment),
        None => ("", query),
    };
    if directory.split('/').any(is_excluded_directory) {
        return Vec::new();
    }
    let prefix = format!("{directory}/");
    let mut absolute = cwd.trim_end_matches('/').to_owned();
    for segment in directory.split('/').filter(|segment| !segment.is_empty()) {
        if segment == ".." {
            return Vec::new();
        }
        absolute.push('/');
        absolute.push_str(segment);
    }
    let Ok(Ok(target)) = services.fs_resolve(&absolute) else {
        return Vec::new();
    };
    let Ok(Ok(entries)) = services.fs_list_dir(&target) else {
        return Vec::new();
    };
    let fragment_hidden = fragment.starts_with('.');
    let mut rows = Vec::new();
    for entry in entries {
        let name = entry
            .display_path
            .rsplit('/')
            .next()
            .unwrap_or(&entry.display_path)
            .to_owned();
        if name.starts_with('.') && !fragment_hidden {
            continue;
        }
        if entry.kind == "directory" {
            if is_excluded_directory(&name) {
                continue;
            }
            rows.push(format!("{prefix}{name}/"));
        } else if entry.kind == "file" {
            rows.push(format!("{prefix}{name}"));
        }
    }
    rank_candidates(&rows, fragment, MAX_FILE_CANDIDATES)
}

/// Walks one workspace tree breadth-first into the bare-query candidate
/// index (the `scanWorkspace` shape) over the `fs` service: entries sorted
/// per directory, directories and files share the entry budget, excluded
/// directory names are never traversed or offered.
fn collect_project_paths(services: &dyn Services, root: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut queue: std::collections::VecDeque<(String, String)> = std::collections::VecDeque::new();
    queue.push_back((root.trim_end_matches('/').to_owned(), String::new()));
    while let Some((dir, relative)) = queue.pop_front() {
        if out.len() >= MAX_INDEX_ENTRIES {
            break;
        }
        let Ok(Ok(target)) = services.fs_resolve(&dir) else {
            continue;
        };
        let Ok(Ok(entries)) = services.fs_list_dir(&target) else {
            continue;
        };
        let mut rows = entries;
        rows.sort_by(|a, b| a.display_path.cmp(&b.display_path));
        for entry in rows {
            if out.len() >= MAX_INDEX_ENTRIES {
                break;
            }
            let name = entry
                .display_path
                .rsplit('/')
                .next()
                .unwrap_or(&entry.display_path)
                .to_owned();
            let path = if relative.is_empty() {
                name.clone()
            } else {
                format!("{relative}/{name}")
            };
            if entry.kind == "directory" {
                if is_excluded_directory(&name) {
                    continue;
                }
                out.push(format!("{path}/"));
                queue.push_back((entry.display_path.clone(), path));
            } else if entry.kind == "file" {
                out.push(path);
            }
        }
    }
    out
}

/// Ranks the bare-query index (the `rankCandidates` tie chain: score,
/// directory first, shorter path on a non-empty query, lexicographic).
fn index_candidates(services: &dyn Services, root: &str, query: &str) -> Vec<String> {
    let paths = collect_project_paths(services, root);
    let matched: Vec<String> = paths
        .into_iter()
        .filter(|path| visible_for_global_query(path, query))
        .collect();
    rank_candidates(&matched, query, MAX_FILE_CANDIDATES)
}

/// The shared rank: best score first with the dsh tie chain, truncated.
fn rank_candidates(paths: &[String], query: &str, cap: usize) -> Vec<String> {
    let query_is_empty = query.is_empty();
    let mut scored: Vec<(i64, bool, usize, &String)> = paths
        .iter()
        .filter_map(|path| {
            let is_dir = path.ends_with('/');
            let score = score_candidate(path, is_dir, query)?;
            Some((score, is_dir, path.chars().count(), path))
        })
        .collect();
    scored.sort_by(|a, b| {
        b.0.cmp(&a.0)
            .then_with(|| b.1.cmp(&a.1))
            .then_with(|| {
                if query_is_empty {
                    std::cmp::Ordering::Equal
                } else {
                    a.2.cmp(&b.2)
                }
            })
            .then_with(|| a.3.cmp(b.3))
    });
    scored.truncate(cap);
    scored.into_iter().map(|(.., path)| path.clone()).collect()
}

#[cfg(test)]
mod tests;
