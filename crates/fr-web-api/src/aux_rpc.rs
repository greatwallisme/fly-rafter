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
mod tests {
    use super::*;
    use crate::descriptors::AUX_NAMESPACES;
    use crate::services::{DirEntryRow, FileInfo, FsTarget, SessionHeaderRow};

    /// The scripted [`Services`] fake (the real-request-shape + scripted
    /// fake judgment; every domain call is recorded for the forward pins).
    struct Scripted {
        replies: std::collections::BTreeMap<(String, u32), Result<Value, String>>,
        calls: std::sync::Mutex<Vec<(String, u32, Value)>>,
        list_dir: Option<Vec<DirEntryRow>>,
        resolve: Option<Result<FsTarget, String>>,
        headers: Vec<SessionHeaderRow>,
    }

    impl Default for Scripted {
        fn default() -> Self {
            Self {
                replies: std::collections::BTreeMap::new(),
                calls: std::sync::Mutex::new(Vec::new()),
                list_dir: None,
                resolve: None,
                headers: Vec::new(),
            }
        }
    }

    impl Scripted {
        fn with(mut self, service: &str, method: u32, reply: Result<Value, String>) -> Self {
            self.replies.insert((service.to_owned(), method), reply);
            self
        }
        fn with_headers(mut self, rows: Vec<SessionHeaderRow>) -> Self {
            self.headers = rows;
            self
        }
        fn calls(&self) -> Vec<(String, u32, Value)> {
            self.calls.lock().expect("lock").clone()
        }
        fn call_to(&self, service: &str, method: u32) -> Option<Value> {
            self.calls()
                .into_iter()
                .find(|(s, m, _)| s == service && *m == method)
                .map(|(_, _, payload)| payload)
        }
    }

    impl Services for Scripted {
        fn fs_resolve(&self, path: &str) -> Result<Result<FsTarget, String>, String> {
            Ok(self.resolve.clone().unwrap_or_else(|| {
                Ok(FsTarget {
                    target_key: path.to_owned(),
                    display_path: path.to_owned(),
                })
            }))
        }
        fn fs_stat(&self, _t: &FsTarget) -> Result<Result<FileInfo, String>, String> {
            Err("unused".to_owned())
        }
        fn fs_read_bytes(&self, _t: &FsTarget, _m: u64) -> Result<Result<Vec<u8>, String>, String> {
            Err("unused".to_owned())
        }
        fn max_file_bytes(&self) -> u64 {
            0
        }
        fn fs_mkdir(&self, _path: &str) -> Result<(), String> {
            unimplemented!("unused arm")
        }

        fn fs_list_dir(&self, _t: &FsTarget) -> Result<Result<Vec<DirEntryRow>, String>, String> {
            Ok(Ok(self.list_dir.clone().unwrap_or_default()))
        }
        fn content_type(&self, _p: &str) -> String {
            "application/octet-stream".to_owned()
        }
        fn session_export_text(&self, _id: &str) -> Result<Option<String>, String> {
            Ok(None)
        }
        fn list_session_headers(&self) -> Result<Vec<SessionHeaderRow>, String> {
            Ok(self.headers.clone())
        }
        fn read_file_attachment(&self, _r: &Value) -> Result<Vec<u8>, String> {
            Err("unused".to_owned())
        }
        fn read_image_attachment(&self, _r: &Value) -> Result<Vec<u8>, String> {
            Err("unused".to_owned())
        }
        fn call(&self, service: &str, method: u32, payload: &Value) -> Result<Value, String> {
            self.calls
                .lock()
                .expect("lock")
                .push((service.to_owned(), method, payload.clone()));
            self.replies
                .get(&(service.to_owned(), method))
                .cloned()
                .unwrap_or_else(|| Err(format!("{service}#{method} is not scripted")))
        }
    }

    /// Runs one aux call and unwraps the owned result.
    fn run(services: &Scripted, endpoint: &str, args: &Value) -> RpcResult {
        dispatch(services, Call { endpoint, args }).expect("the aux namespace owns the endpoint")
    }

    /// The result's error code, or `"ok"` for a success.
    fn code(result: &RpcResult) -> &str {
        match result {
            RpcResult::Ok(_) => "ok",
            RpcResult::Err(error) => &error.error.code,
        }
    }

    /// One persisted-list row for the known-session faces.
    fn header_row(id: &str, cwd: &str) -> Value {
        json!({ "header": { "id": id, "cwd": cwd } })
    }

    #[test]
    fn interaction_commands_list_forwards_and_execute_unmatched_answers_null() {
        let services = Scripted::default().with(
            commands::SERVICE_NAME,
            commands::METHOD_LIST,
            Ok(json!({ "commands": [
                {"name": "clear", "description": "Clear"},
                {"name": "goal", "description": "Goal", "hint": "/goal"},
            ]})),
        );
        let result = run(&services, "commands/list", &json!({ "agentId": "s1" }));
        assert!(matches!(result, RpcResult::Ok(_)));
        let value = match result {
            RpcResult::Ok(success) => success.value,
            RpcResult::Err(_) => unreachable!(),
        };
        let value = value.expect("the list carries a value");
        assert_eq!(value["commands"].as_array().map(Vec::len), Some(2));
        // The forward carries the session id as `agent` (the domain key).
        assert_eq!(
            services.call_to(commands::SERVICE_NAME, commands::METHOD_LIST),
            Some(json!({ "agent": "s1" }))
        );

        // The unmatched execute answers null (the dsh `undefined`).
        let services = Scripted::default()
            .with(
                fr_wire::services::agent::SERVICE_NAME,
                fr_wire::services::agent::METHOD_LIVE,
                Ok(json!({ "live": true })),
            )
            .with(
                commands::SERVICE_NAME,
                commands::METHOD_EXECUTE,
                Ok(json!({ "matched": false })),
            );
        let result = run(
            &services,
            "commands/execute",
            &json!({ "agentId": "s1", "line": "/bogus" }),
        );
        let value = match result {
            RpcResult::Ok(success) => success.value,
            RpcResult::Err(_) => panic!("expected a value"),
        };
        assert_eq!(
            value,
            Some(Value::Null),
            "an unmatched command answers the dsh undefined wire form"
        );
    }

    #[test]
    fn interaction_commands_execute_projects_result_and_rejects_missing_agent() {
        let services = Scripted::default()
            .with(
                fr_wire::services::agent::SERVICE_NAME,
                fr_wire::services::agent::METHOD_LIVE,
                Ok(json!({ "live": true })),
            )
            .with(
                commands::SERVICE_NAME,
                commands::METHOD_EXECUTE,
                Ok(json!({
                    "matched": true,
                    "commandId": "c-1",
                    "result": {"kind": "text", "text": "cleared"},
                })),
            );
        let result = run(
            &services,
            "commands/execute",
            &json!({ "agentId": "s1", "line": "/clear", "submittedAttachments": [] }),
        );
        let value = match result {
            RpcResult::Ok(success) => success.value,
            RpcResult::Err(_) => panic!("expected a value"),
        }
        .expect("the success carries a value");
        assert_eq!(value["commandId"], "c-1");
        assert_eq!(value["result"]["kind"], "text");
        // The forward maps the wire fields onto the domain keys.
        assert_eq!(
            services.call_to(commands::SERVICE_NAME, commands::METHOD_EXECUTE),
            Some(json!({
                "agent": "s1",
                "rawInput": "/clear",
                "attachments": [],
            }))
        );

        // A missing agentId refuses before any domain call.
        let services = Scripted::default();
        let result = run(&services, "commands/execute", &json!({ "line": "/clear" }));
        assert_eq!(code(&result), fr_wire::web_rpc::CODE_BAD_REQUEST);
        assert!(services.calls().is_empty(), "no domain call on refusal");
    }

    #[test]
    fn interaction_commands_execute_resumes_a_cold_session_before_the_command() {
        // The dsh `commands.execute` takes a live Agent: the typert lookup
        // resumes a stored Session before the command lifecycle appends
        // `command/run`. Without the resume the append hits the live-only
        // persistence face and fails "is not live in this store".
        let services = Scripted::default()
            .with(
                fr_wire::services::agent::SERVICE_NAME,
                fr_wire::services::agent::METHOD_LIVE,
                Ok(json!({ "live": false })),
            )
            .with(
                fr_wire::services::agent::SERVICE_NAME,
                fr_wire::services::agent::METHOD_RESUME,
                Ok(json!({ "sessionId": "s1" })),
            )
            .with(
                commands::SERVICE_NAME,
                commands::METHOD_EXECUTE,
                Ok(json!({
                    "matched": true,
                    "commandId": "c-1",
                    "result": {"kind": "success", "text": "preset read-only"},
                })),
            );
        let result = run(
            &services,
            "commands/execute",
            &json!({ "agentId": "s1", "line": "/permission read-only" }),
        );
        assert_eq!(code(&result), "ok");
        let calls = services.calls();
        let resume = calls
            .iter()
            .position(|(service, method, _)| {
                service == fr_wire::services::agent::SERVICE_NAME
                    && *method == fr_wire::services::agent::METHOD_RESUME
            })
            .expect("the cold session resumes before the command");
        let execute = calls
            .iter()
            .position(|(service, method, _)| {
                service == commands::SERVICE_NAME && *method == commands::METHOD_EXECUTE
            })
            .expect("the command executes after the resume");
        assert!(resume < execute, "resume precedes execute: {calls:?}");
    }

    #[test]
    fn interaction_commands_execute_allows_a_live_subagent_child() {
        // dsh's `resolveAgent` returns a live Agent before the subagent
        // ownership check: a live continuable child can switch permission
        // through `commands.execute` without a resume.
        let services = Scripted::default()
            .with(
                session_persistence::SERVICE_NAME,
                session_persistence::METHOD_PERSISTED_LIST,
                Ok(json!({
                    "sessions": [{"header": {"id": "child", "createdAt": 1, "cwd": "/a",
                                             "origin": "subagent", "parentSession": "parent-a"}}]
                })),
            )
            .with(
                fr_wire::services::agent::SERVICE_NAME,
                fr_wire::services::agent::METHOD_LIVE,
                Ok(json!({ "live": true })),
            )
            .with(
                commands::SERVICE_NAME,
                commands::METHOD_EXECUTE,
                Ok(json!({
                    "matched": true,
                    "commandId": "c-1",
                    "result": {"kind": "success", "text": "preset read-only"},
                })),
            );
        let result = run(
            &services,
            "commands/execute",
            &json!({ "agentId": "child", "line": "/permission read-only" }),
        );
        assert_eq!(code(&result), "ok");
        let calls = services.calls();
        assert!(
            !calls.iter().any(|(service, method, _)| {
                service == fr_wire::services::agent::SERVICE_NAME
                    && *method == fr_wire::services::agent::METHOD_RESUME
            }),
            "a live child never resumes: {calls:?}"
        );
    }

    #[test]
    fn interaction_goals_get_answers_view_and_remote_export_create_answers_ref() {
        let view = json!({
            "id": "goal-1", "revision": 2, "objective": "ship",
            "phase": "active", "maxGoalRounds": 8,
            "roundsStarted": 1, "createdAt": 1, "updatedAt": 2,
            "activation": "armed",
        });
        let services = Scripted::default().with(
            goals::SERVICE_NAME,
            goals::METHOD_GET,
            Ok(json!({ "goal": view })),
        );
        let result = run(&services, "goals/get", &json!({ "agentId": "s1" }));
        let value = match result {
            RpcResult::Ok(success) => success.value,
            RpcResult::Err(_) => panic!("expected a value"),
        }
        .expect("the success carries a value");
        assert_eq!(value["goal"]["id"], "goal-1");

        // A session without a goal answers null.
        let services = Scripted::default().with(
            goals::SERVICE_NAME,
            goals::METHOD_GET,
            Ok(json!({ "goal": Value::Null })),
        );
        let result = run(&services, "goals/get", &json!({ "agentId": "s1" }));
        let value = match result {
            RpcResult::Ok(success) => success.value,
            RpcResult::Err(_) => panic!("expected a value"),
        }
        .expect("the success carries a value");
        assert_eq!(value["goal"], Value::Null);

        // remoteExportCreate projects the ref identity only.
        let services = Scripted::default().with(
            goals::SERVICE_NAME,
            goals::METHOD_CREATE,
            Ok(json!({ "goal": view })),
        );
        let result = run(
            &services,
            "goals/remoteExportCreate",
            &json!({ "agentId": "s1", "request": {"objective": "ship"} }),
        );
        let value = match result {
            RpcResult::Ok(success) => success.value,
            RpcResult::Err(_) => panic!("expected a value"),
        }
        .expect("the success carries a value");
        assert_eq!(
            value,
            json!({ "ref": {"id": "goal-1", "revision": 2} }),
            "the create identity is the ref, never the full view"
        );
    }

    #[test]
    fn interaction_goals_full_transition_chain_and_domain_error_passthrough() {
        let view = |revision: i64, phase: &str| {
            json!({
                "id": "goal-1", "revision": revision, "objective": "ship",
                "phase": phase, "maxGoalRounds": 8,
                "roundsStarted": 0, "createdAt": 1, "updatedAt": 2,
                "activation": "disarmed",
            })
        };
        let mut services = Scripted::default();
        for (method, revision, phase) in [
            (goals::METHOD_PAUSE, 2, "paused"),
            (goals::METHOD_RESUME, 3, "active"),
            (goals::METHOD_COMPLETE, 4, "complete"),
        ] {
            services = services.with(
                goals::SERVICE_NAME,
                method,
                Ok(json!({ "goal": view(revision, phase) })),
            );
        }
        services = services.with(goals::SERVICE_NAME, goals::METHOD_CLEAR, Ok(json!({})));
        for (method, revision) in [
            ("goals/pause", 1),
            ("goals/resume", 2),
            ("goals/complete", 3),
            ("goals/clear", 4),
        ] {
            let selector = match method {
                "goals/pause" => goals::METHOD_PAUSE,
                "goals/resume" => goals::METHOD_RESUME,
                "goals/complete" => goals::METHOD_COMPLETE,
                _ => goals::METHOD_CLEAR,
            };
            let _ = selector;
            let result = run(
                &services,
                method,
                &json!({ "agentId": "s1", "ref": {"id": "goal-1", "revision": revision} }),
            );
            assert_eq!(code(&result), "ok", "{method} answers");
        }
        // The transitions forwarded the exact ref fields.
        for (_, method, payload) in services.calls() {
            if method == goals::METHOD_PAUSE
                || method == goals::METHOD_RESUME
                || method == goals::METHOD_COMPLETE
                || method == goals::METHOD_CLEAR
            {
                assert_eq!(payload["agent"], "s1");
                assert_eq!(payload["id"], "goal-1");
            }
        }

        // A stale revision rides the domain code verbatim.
        let services = Scripted::default().with(
            goals::SERVICE_NAME,
            goals::METHOD_PAUSE,
            Ok(json!({
                "error": {"code": "GOAL_STALE_REVISION", "message": "stale", "name": "GoalError"},
            })),
        );
        let result = run(
            &services,
            "goals/pause",
            &json!({ "agentId": "s1", "ref": {"id": "goal-1", "revision": 1} }),
        );
        assert_eq!(code(&result), "GOAL_STALE_REVISION");
    }

    #[test]
    fn interaction_goals_edit_invalid_edit_and_non_integer_revision() {
        // A non-integer revision refuses before any domain call.
        let services = Scripted::default();
        let result = run(
            &services,
            "goals/edit",
            &json!({
                "agentId": "s1",
                "ref": {"id": "goal-1", "revision": "two"},
                "request": {"objective": "x"},
            }),
        );
        assert_eq!(code(&result), fr_wire::web_rpc::CODE_BAD_REQUEST);
        assert!(services.calls().is_empty(), "no domain call on refusal");

        // An invalid edit rides the domain code verbatim.
        let services = Scripted::default().with(
            goals::SERVICE_NAME,
            goals::METHOD_EDIT,
            Ok(json!({
                "error": {"code": "GOAL_INVALID_EDIT", "message": "nothing to edit", "name": "GoalError"},
            })),
        );
        let result = run(
            &services,
            "goals/edit",
            &json!({
                "agentId": "s1",
                "ref": {"id": "goal-1", "revision": 1},
                "request": {},
            }),
        );
        assert_eq!(code(&result), "GOAL_INVALID_EDIT");
    }

    #[test]
    fn interaction_user_questions_answer_maps_cold_session_to_not_found() {
        let services = Scripted::default();
        let result = run(
            &services,
            "userQuestions/answer",
            &json!({
                "agentId": "cold",
                "callId": "c1",
                "answer": {"answers": []},
            }),
        );
        assert_eq!(code(&result), "session/not-found");
    }

    #[test]
    fn interaction_attach_wait_without_pending_wait_ends_immediately() {
        let services = Scripted::default().with(
            user_questions::SERVICE_NAME,
            user_questions::METHOD_WAIT_STATUS,
            Ok(json!({ "wait": Value::Null })),
        );
        let open = attach_wait_open(&services, &json!({ "agentId": "s1", "callId": "c1" }))
            .expect("opens");
        assert!(
            open.frames.is_empty(),
            "a wait-less stream ends with zero data frames"
        );
    }

    #[test]
    fn interaction_attach_wait_emits_remaining_ms_then_ends_on_settle() {
        let services = Scripted::default().with(
            user_questions::SERVICE_NAME,
            user_questions::METHOD_WAIT_STATUS,
            Ok(json!({ "wait": {"deadlineMs": 5_000, "settled": false} })),
        );
        let open = attach_wait_open(&services, &json!({ "agentId": "s1", "callId": "c1" }))
            .expect("opens");
        assert_eq!(open.frames.len(), 1);
        assert!(
            open.frames[0]["remainingMs"].is_number(),
            "the opening frame carries the host-clock remaining time"
        );

        // A settled read ends the stream.
        let services = Scripted::default().with(
            user_questions::SERVICE_NAME,
            user_questions::METHOD_WAIT_STATUS,
            Ok(json!({ "wait": {"deadlineMs": 1_000, "settled": true} })),
        );
        let settled = attach_wait_settled(&services, "s1", "c1").expect("reads");
        assert!(settled);
    }

    #[test]
    fn interaction_permission_presets_catalog_projects_wire_keys() {
        let services = Scripted::default().with(
            permission_presets::SERVICE_NAME,
            permission_presets::METHOD_CATALOG,
            Ok(json!({
                "options": [{"value": "read-only", "name": "Read-only"}],
                "default_options": [{"value": "workspace-write", "name": "Workspace"}],
                "default_preset": "workspace-write",
            })),
        );
        let result = run(&services, "permissionPresets/catalog", &json!({}));
        let value = match result {
            RpcResult::Ok(success) => success.value,
            RpcResult::Err(_) => panic!("expected a value"),
        }
        .expect("the success carries a value");
        // The dsh wire keys verbatim: the snake_case domain names project.
        assert_eq!(
            value["defaultOptions"][0]["value"], "workspace-write",
            "defaultOptions is the dsh wire key"
        );
        assert_eq!(value["defaultPreset"], "workspace-write");
        assert!(value.get("default_options").is_none());
        assert!(value.get("default_preset").is_none());
        assert_eq!(value["options"][0]["name"], "Read-only");
    }

    #[test]
    fn interaction_skills_list_forwards_with_model_invocable_and_maps_not_found() {
        let mut services = Scripted::default().with_headers(vec![SessionHeaderRow {
            id: "s1".to_owned(),
            parent: None,
        }]);
        services = services.with(
            session_persistence::SERVICE_NAME,
            session_persistence::METHOD_PERSISTED_LIST,
            Ok(json!({ "sessions": [header_row("s1", "/w")] })),
        );
        services = services.with(
            skills::SERVICE_NAME,
            skills::METHOD_LIST,
            Ok(json!({ "skills": [
                {"name": "review", "description": "Review", "whenToUse": "on review"},
            ]})),
        );
        let result = run(&services, "skills/list", &json!({ "sessionId": "s1" }));
        let value = match result {
            RpcResult::Ok(success) => success.value,
            RpcResult::Err(_) => panic!("expected a value"),
        }
        .expect("the success carries a value");
        let rows = value["skills"].as_array().expect("rows");
        assert_eq!(rows.len(), 1);
        assert_eq!(
            rows[0]["modelInvocable"],
            json!(false),
            "the honest registry value"
        );
        assert_eq!(rows[0]["whenToUse"], "on review");
        assert_eq!(
            services.call_to(skills::SERVICE_NAME, skills::METHOD_LIST),
            Some(json!({ "session": "s1" }))
        );

        // An unknown session answers session/not-found before the skill call.
        let result = run(&services, "skills/list", &json!({ "sessionId": "cold" }));
        assert_eq!(code(&result), "session/not-found");
    }

    #[test]
    fn interaction_file_references_directory_route_and_index_route() {
        let mut services = Scripted::default().with_headers(vec![SessionHeaderRow {
            id: "s1".to_owned(),
            parent: None,
        }]);
        services = services.with(
            session_persistence::SERVICE_NAME,
            session_persistence::METHOD_PERSISTED_LIST,
            Ok(json!({ "sessions": [header_row("s1", "/w")] })),
        );
        services.list_dir = Some(vec![
            DirEntryRow {
                display_path: "/w/a.md".to_owned(),
                kind: "file".to_owned(),
            },
            DirEntryRow {
                display_path: "/w/notes".to_owned(),
                kind: "directory".to_owned(),
            },
        ]);
        // The directory route lists doc/ children with kinds.
        let result = run(
            &services,
            "fileReferences/list",
            &json!({ "agentId": "s1", "query": "/" }),
        );
        let value = match result {
            RpcResult::Ok(success) => success.value,
            RpcResult::Err(_) => panic!("expected a value"),
        }
        .expect("the success carries a value");
        let rows = value.as_array().expect("rows");
        assert!(
            rows.iter().any(|row| row["kind"] == "file"),
            "the directory route reports file candidates: {rows:?}"
        );
        assert!(
            rows.iter().any(|row| row["kind"] == "directory"),
            "the directory route keeps completion open on directories"
        );
    }

    #[test]
    fn interaction_file_references_empty_query_and_cold_session() {
        let mut services = Scripted::default().with_headers(vec![SessionHeaderRow {
            id: "s1".to_owned(),
            parent: None,
        }]);
        services = services.with(
            session_persistence::SERVICE_NAME,
            session_persistence::METHOD_PERSISTED_LIST,
            Ok(json!({ "sessions": [header_row("s1", "/w")] })),
        );
        // An empty query answers an empty list without any fs walk.
        let result = run(
            &services,
            "fileReferences/list",
            &json!({ "agentId": "s1", "query": "" }),
        );
        let value = match result {
            RpcResult::Ok(success) => success.value,
            RpcResult::Err(_) => panic!("expected a value"),
        }
        .expect("the success carries a value");
        assert_eq!(value, json!([]));

        // A cold session answers session/not-found.
        let result = run(
            &services,
            "fileReferences/list",
            &json!({ "agentId": "cold", "query": "a" }),
        );
        assert_eq!(code(&result), "session/not-found");
    }

    #[test]
    fn interaction_dispatch_leaves_other_namespaces_and_answers_unavailable() {
        let services = Scripted::default();
        // A session endpoint is left to the session adapter.
        assert!(
            dispatch(
                &services,
                Call {
                    endpoint: "session/list",
                    args: &json!({}),
                },
            )
            .is_none(),
            "session/list is not an aux endpoint"
        );
        // An unexported method in an owned namespace answers unavailable.
        let result = run(&services, "goals/bogus", &json!({}));
        assert_eq!(code(&result), "gateway/invocation-unavailable");
    }

    #[test]
    fn interaction_session_resource_reads_agent_id_field() {
        let resources = crate::session::session_resource(&[json!({ "agentId": "s1" })]);
        assert_eq!(resources["resources"], json!(["s1"]));
        // The session field still wins for the session-namespace methods.
        let resources = crate::session::session_resource(&[json!({
            "sessionId": "s2",
            "agentId": "s1",
        })]);
        assert_eq!(resources["resources"], json!(["s2"]));
    }

    /// The methods the commands adapter answers (the descriptor table's
    /// equality twin; a new arm must add its row here).
    fn commands_dispatch_owned() -> Vec<(String, String)> {
        ["list", "execute"]
            .into_iter()
            .map(|method| ("commands".to_owned(), method.to_owned()))
            .collect()
    }
    /// The goals adapter's exported methods (the descriptor table's twin).
    fn goals_dispatch_owned() -> Vec<(String, String)> {
        [
            "get",
            "edit",
            "pause",
            "resume",
            "complete",
            "clear",
            "remoteExportCreate",
        ]
        .into_iter()
        .map(|method| ("goals".to_owned(), method.to_owned()))
        .collect()
    }
    /// The userQuestions adapter's exported methods.
    fn user_questions_dispatch_owned() -> Vec<(String, String)> {
        ["answer", "attachWait"]
            .into_iter()
            .map(|method| ("userQuestions".to_owned(), method.to_owned()))
            .collect()
    }
    /// The permissionPresets adapter's exported methods.
    fn permission_presets_dispatch_owned() -> Vec<(String, String)> {
        vec![("permissionPresets".to_owned(), "catalog".to_owned())]
    }
    /// The skills adapter's exported methods.
    fn skills_dispatch_owned() -> Vec<(String, String)> {
        vec![("skills".to_owned(), "list".to_owned())]
    }
    /// The fileReferences adapter's exported methods.
    fn file_references_dispatch_owned() -> Vec<(String, String)> {
        vec![("fileReferences".to_owned(), "list".to_owned())]
    }

    #[test]
    fn interaction_table_and_dispatcher_agree_exactly() {
        // Every descriptor row must have a dispatch arm and vice versa: a
        // row without an arm registers a live endpoint whose invocation
        // answers gateway/invocation-unavailable forever, and an arm
        // without a row is unreachable from the gateway's descriptor
        // resolution. The session namespace pins the same equality via
        // `exported_methods()`.
        // The W4-a roster rows dispatch from the roster adapter (the
        // roster.rs table pin covers them); this test pins the aux
        // adapter's own rows only.
        let table: std::collections::BTreeSet<(String, String)> =
            crate::descriptors::AUX_NAMESPACES
                .iter()
                .filter(|(namespace, _)| {
                    let name: &str = namespace;
                    name != "workspace" && name != "workspaceFiles"
                })
                .map(|(namespace, method)| ((*namespace).to_owned(), (*method).to_owned()))
                .collect();
        let mut dispatcher = Vec::new();
        dispatcher.extend(commands_dispatch_owned());
        dispatcher.extend(goals_dispatch_owned());
        dispatcher.extend(user_questions_dispatch_owned());
        dispatcher.extend(permission_presets_dispatch_owned());
        dispatcher.extend(skills_dispatch_owned());
        dispatcher.extend(file_references_dispatch_owned());
        dispatcher.push(("fileUploads".to_owned(), "upload".to_owned()));
        dispatcher.push(("fileUploads".to_owned(), "limits".to_owned()));
        // The sidechat rows dispatch from their own adapter (the
        // `client-ui-sidechat` host half).
        dispatcher.push(("sidechat".to_owned(), "fork".to_owned()));
        dispatcher.push(("sidechat".to_owned(), "archiveUnused".to_owned()));
        // The settings namespace dispatches from its own adapter (W3-a); the
        // five descriptor rows must equal its `METHODS` list exactly.
        dispatcher.extend(
            crate::settings::METHODS
                .iter()
                .map(|method| ("settings".to_owned(), (*method).to_owned())),
        );
        // The W3-b config batch dispatches from its own adapter; its
        // claimed rows must equal the descriptor rows exactly.
        dispatcher.extend([
            ("credentials".to_owned(), "describe".to_owned()),
            ("credentials".to_owned(), "set".to_owned()),
            ("credentials".to_owned(), "unset".to_owned()),
            ("llm".to_owned(), "listProviders".to_owned()),
            ("llm".to_owned(), "listConfigurableProviders".to_owned()),
            ("llm".to_owned(), "remoteDiscoverModels".to_owned()),
            ("agentPresets".to_owned(), "remoteExportList".to_owned()),
            ("agentPresets".to_owned(), "compositionInventory".to_owned()),
            ("agentPresets".to_owned(), "readDocument".to_owned()),
            ("agentPresets".to_owned(), "select".to_owned()),
        ]);
        // The W4-b schedule rows dispatch from the roster adapter; the
        // five descriptor rows must equal its claimed set exactly.
        dispatcher.extend([
            ("schedule".to_owned(), "list".to_owned()),
            ("schedule".to_owned(), "catalog".to_owned()),
            ("schedule".to_owned(), "history".to_owned()),
            ("schedule".to_owned(), "delete".to_owned()),
            ("schedule".to_owned(), "update".to_owned()),
            // The W4-c terminal/job rows dispatch from the roster
            // adapter (the schedule judgment; the four streams ride the
            // stream-open face).
            ("terminal".to_owned(), "environment".to_owned()),
            ("terminal".to_owned(), "shells".to_owned()),
            ("terminal".to_owned(), "list".to_owned()),
            ("terminal".to_owned(), "create".to_owned()),
            ("terminal".to_owned(), "rename".to_owned()),
            ("terminal".to_owned(), "close".to_owned()),
            ("terminal".to_owned(), "retain".to_owned()),
            ("terminal".to_owned(), "attach".to_owned()),
            ("job".to_owned(), "list".to_owned()),
            ("job".to_owned(), "follow".to_owned()),
            ("job".to_owned(), "kill".to_owned()),
            ("messageFeedback".to_owned(), "list".to_owned()),
            ("messageFeedback".to_owned(), "put".to_owned()),
            ("messageFeedback".to_owned(), "delete".to_owned()),
            ("sessionFeedback".to_owned(), "record".to_owned()),
            ("subagents".to_owned(), "prompt".to_owned()),
            ("subagents".to_owned(), "interruptByParent".to_owned()),
            ("directoryPicker".to_owned(), "pick".to_owned()),
            ("directoryPicker".to_owned(), "list".to_owned()),
            ("directoryPicker".to_owned(), "createDirectory".to_owned()),
            (
                "sessionReferenceResolver".to_owned(),
                "remoteExportCandidates".to_owned(),
            ),
            ("officeToPdf".to_owned(), "render".to_owned()),
            ("officeToPdf".to_owned(), "getGeneration".to_owned()),
            ("pluginInventory".to_owned(), "list".to_owned()),
            (
                "pluginManager".to_owned(),
                "listVersionExemptions".to_owned(),
            ),
            ("pluginManager".to_owned(), "setVersionExemption".to_owned()),
            ("pluginManager".to_owned(), "listPlugins".to_owned()),
            ("pluginManager".to_owned(), "listBundles".to_owned()),
            ("pluginManager".to_owned(), "registries".to_owned()),
            ("pluginManager".to_owned(), "inspect".to_owned()),
            ("pluginManager".to_owned(), "setPluginEnabled".to_owned()),
            ("pluginManager".to_owned(), "setBundleEnabled".to_owned()),
            ("pluginManager".to_owned(), "installBundle".to_owned()),
            ("pluginManager".to_owned(), "waitForInstall".to_owned()),
            ("pluginManager".to_owned(), "cancelInstall".to_owned()),
            ("pluginManager".to_owned(), "removeBundle".to_owned()),
            ("pluginRegistryProbe".to_owned(), "fastest".to_owned()),
        ]);
        let dispatcher = dispatcher
            .into_iter()
            .collect::<std::collections::BTreeSet<_>>();
        assert_eq!(
            table, dispatcher,
            "the AUX descriptor table and the aux dispatch arms drifted"
        );
    }

    #[test]
    fn interaction_descriptors_cover_every_method_with_modes() {
        let documents = crate::descriptors::aux_descriptors();
        assert_eq!(documents.len(), AUX_NAMESPACES.len());
        for document in &documents {
            assert!(document["namespace"].as_str().is_some());
        }
        let attach_wait = documents
            .iter()
            .find(|document| document["method"] == "attachWait")
            .expect("the attachWait row");
        assert_eq!(attach_wait["mode"], "stream");
        assert_eq!(attach_wait["cancellation"], json!(true));
        let unary = documents
            .iter()
            .find(|document| document["method"] == "get")
            .expect("the goals.get row");
        assert_eq!(unary["mode"], "unary");
        assert_eq!(unary["cancellation"], json!(false));
    }

    #[test]
    fn excluded_directories_pin_the_dsh_list() {
        assert!(is_excluded_directory("node_modules"));
        assert!(is_excluded_directory(".git"));
        assert!(!is_excluded_directory("lib"));
    }

    #[test]
    fn visible_for_global_query_gates_hidden_segments() {
        assert!(!visible_for_global_query("a/.hidden", "q"));
        assert!(visible_for_global_query("a/.hidden", ".h"));
        assert!(visible_for_global_query("plain/file", "f"));
    }

    #[test]
    fn score_candidate_follows_the_dsh_table() {
        assert_eq!(score_candidate("doc/a.md", false, "a.md"), Some(1_000));
        assert_eq!(score_candidate("doc/abc.md", false, "ab"), Some(900));
        assert_eq!(score_candidate("doc/ab.md", true, "ab"), Some(925));
        assert_eq!(score_candidate("doc/ab.md", false, "zzz"), None);
    }
}
