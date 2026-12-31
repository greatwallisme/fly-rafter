//! The SDK approval and user-question answerer bridge (the dsh
//! `HarnessSdkJsonRpcServer` `approval/request` listener and
//! `SdkUserQuestionBridge`).
//!
//! The fr approval and user-questions providers dispatch registered wire
//! answerer endpoints synchronously; this module serves the `sdk-answerer`
//! endpoint and forwards asks to the JSON-RPC client as server-to-client
//! requests when the client enabled the capability at `initialize` and
//! the asking session belongs to this server (the session record exists
//! and the agent is live, or `subagents#root-of` resolves to an owned
//! live root).
//!
//! Approval asks fail closed (`unavailable`) for invalid replies, RPC
//! errors, transport failures, and shutdown; a session disposal maps to
//! `cancelled`. Question asks validate the untrusted host answer before
//! it reaches the tool (the dsh `parseHostAnswer` rules), map explicit
//! dismissal to `ASK_CANCELLED`, and emit `user-question.cancelled` when
//! the pending request is cancelled by shutdown or session disposal.

use std::collections::HashSet;
use std::io::Write as _;

use serde_json::{Value, json};
use uuid::Uuid;

use fr_wire::services::{agent, approval, subagents, user_questions};

use crate::link::Link;
use crate::outbound::{CancelCause, OutboundFailure, PendingOutbox};
use crate::server::Server;
use crate::wire;

/// The `BAD_ANSWER` refusal text (dsh `parseHostAnswer`, verbatim).
pub const BAD_ANSWER_MESSAGE: &str = "SDK host must answer each question id exactly once with selected labels and optional custom text";
/// The explicit dismissal message (dsh `parseHostAnswer`, verbatim).
pub const DISMISSED_MESSAGE: &str = "The user dismissed the SDK question";
/// The cancellation message for a pending host question.
pub const QUESTION_CANCELLED_MESSAGE: &str = "SDK user question was cancelled";
/// The transport/RPC failure message for a pending host question.
pub const QUESTION_PROVIDER_ERROR_MESSAGE: &str = "SDK host could not answer the user question";

/// Writes one diagnostic to stderr without the print-macro lint family.
fn warn(message: &str) {
    let mut err = std::io::stderr().lock();
    let _ = writeln!(err, "fr: sdk: {message}");
}

/// Grants the answerer face to both providers and registers the two
/// endpoints.
///
/// # Errors
///
/// Returns the first grant or registration refusal; a half-registered
/// pair is rolled back.
pub fn register_answerers(link: &dyn Link, server: &Server) -> Result<(), String> {
    link.grant(approval::SERVICE_NAME, wire::PROVIDED_ANSWERER)?;
    link.grant(user_questions::SERVICE_NAME, wire::PROVIDED_ANSWERER)?;
    let approval_token = register_endpoint(
        link,
        approval::SERVICE_NAME,
        approval::METHOD_REGISTER_ANSWERER,
        wire::ANSWERER_METHOD_APPROVAL,
    )?;
    match register_endpoint(
        link,
        user_questions::SERVICE_NAME,
        user_questions::METHOD_REGISTER_ANSWERER,
        wire::ANSWERER_METHOD_QUESTION,
    ) {
        Ok(questions_token) => {
            server.install_answerer_tokens(approval_token, questions_token);
            Ok(())
        }
        Err(error) => {
            if let Err(rollback) = link.require(
                approval::SERVICE_NAME,
                approval::METHOD_UNREGISTER_ANSWERER,
                &json!({ "token": approval_token }),
            ) {
                warn(&format!(
                    "approval answerer rollback failed after question registration error: {rollback}"
                ));
            }
            Err(error)
        }
    }
}

/// Registers one answerer endpoint and reads back its token.
fn register_endpoint(
    link: &dyn Link,
    service: &str,
    register_method: u32,
    endpoint_method: u32,
) -> Result<u64, String> {
    let reply = link.require(
        service,
        register_method,
        &json!({
            "endpoint": {
                "service": wire::PROVIDED_ANSWERER,
                "method": endpoint_method,
            }
        }),
    )?;
    reply
        .get("token")
        .and_then(Value::as_u64)
        .ok_or_else(|| format!("{service} register-answerer reply carries no token"))
}

/// How one asking session relates to this server.
#[derive(Debug, PartialEq, Eq)]
enum Ownership {
    /// The live agent belongs to this server's session table (root or
    /// managed descendant).
    Owned,
    /// The live agent belongs to another owner or is not live.
    Foreign,
    /// The ownership probe itself failed (an internal service error).
    Failed(String),
}

/// One decoded approval answerer payload (the fr-approval `WireAnswerer`
/// DTO; `null` optionals are absent).
#[derive(Debug)]
struct ApprovalPayload {
    agent: String,
    tool_name: String,
    call_id: Option<String>,
    reason: Option<String>,
}

/// One decoded question answerer payload.
#[derive(Debug)]
struct QuestionPayload {
    agent: Option<String>,
    questions: Vec<Value>,
}

impl Server {
    /// Serves one `sdk-answerer` approval call and returns the fr-approval
    /// reply document `{answer: word}`.
    ///
    /// # Errors
    ///
    /// Returns the payload decode refusal or the reply encode failure.
    pub fn answer_approval(&self, payload: &[u8]) -> Result<Vec<u8>, String> {
        let ask: ApprovalPayload = decode_approval(payload)?;
        let reply = if self.approval_bridge_enabled() {
            match ownership(self, &ask.agent) {
                Ownership::Foreign => json!({ "answer": "delegate" }),
                Ownership::Failed(error) => {
                    warn(&format!("approval ownership probe failed: {error}"));
                    json!({ "answer": "unavailable" })
                }
                Ownership::Owned => self.forward_approval(&ask),
            }
        } else {
            json!({ "answer": "delegate" })
        };
        serde_json::to_vec(&reply)
            .map_err(|error| format!("approval answerer reply encode: {error}"))
    }

    /// Serves one `sdk-answerer` user-question call and returns the
    /// fr-tools-builtin endpoint reply document (`answers`, `delegate`,
    /// or the claimed error envelope).
    ///
    /// # Errors
    ///
    /// Returns the payload decode refusal or the reply encode failure.
    pub fn answer_question(&self, payload: &[u8]) -> Result<Vec<u8>, String> {
        let ask: QuestionPayload = decode_question(payload)?;
        let reply = if self.question_bridge_enabled() {
            match ask.agent.as_deref() {
                None => json!({ "delegate": true }),
                Some(session_id) => match ownership(self, session_id) {
                    Ownership::Foreign => json!({ "delegate": true }),
                    Ownership::Failed(error) => {
                        let message = if error.is_empty() {
                            "the user-questions answerer failed before the user answered".to_owned()
                        } else {
                            error
                        };
                        question_error("PROVIDER_ERROR", &message)
                    }
                    Ownership::Owned => self.forward_question(session_id, &ask.questions),
                },
            }
        } else {
            json!({ "delegate": true })
        };
        serde_json::to_vec(&reply)
            .map_err(|error| format!("question answerer reply encode: {error}"))
    }

    /// Sends one approval ask to the client and maps the reply to the
    /// fr-approval answer word.
    fn forward_approval(&self, ask: &ApprovalPayload) -> Value {
        let mut params = json!({
            "sessionId": ask.agent,
            "toolName": ask.tool_name,
        });
        if let Some(call_id) = &ask.call_id {
            params["callId"] = json!(call_id);
        }
        if let Some(reason) = &ask.reason {
            params["reason"] = json!(reason);
        }
        match self.request_client(&ask.agent, wire::requests::APPROVAL_REQUEST, &params) {
            Ok(result) => {
                json!({ "answer": approval_outcome(&result).unwrap_or("unavailable") })
            }
            Err(OutboundFailure::Cancelled(CancelCause::SessionDisposed)) => {
                json!({ "answer": "cancelled" })
            }
            Err(_) => json!({ "answer": "unavailable" }),
        }
    }

    /// Sends one user-question ask to the client, validates the untrusted
    /// reply, and maps errors/cancellation.
    fn forward_question(&self, session_id: &str, questions: &[Value]) -> Value {
        let Some(question_ids) = question_ids(questions) else {
            return question_error("BAD_ANSWER", BAD_ANSWER_MESSAGE);
        };
        let request_id = Uuid::new_v4().to_string();
        let params = json!({
            "requestId": request_id,
            "sessionId": session_id,
            "questions": questions,
        });
        match self.request_client(session_id, wire::requests::USER_QUESTION_ASK, &params) {
            Ok(result) => match parse_host_answer(&result, &question_ids) {
                Ok(answers) => json!({ "answers": answers }),
                Err(AnswerParseError::Cancelled) => {
                    question_error("ASK_CANCELLED", DISMISSED_MESSAGE)
                }
                Err(AnswerParseError::BadAnswer) => {
                    question_error("BAD_ANSWER", BAD_ANSWER_MESSAGE)
                }
            },
            Err(OutboundFailure::Cancelled(_)) => {
                question_error("ASK_ABORTED", QUESTION_CANCELLED_MESSAGE)
            }
            Err(OutboundFailure::Rpc { .. } | OutboundFailure::Transport(_)) => {
                question_error("PROVIDER_ERROR", QUESTION_PROVIDER_ERROR_MESSAGE)
            }
        }
    }

    /// Issues one correlated server-to-client request under a session's
    /// active-request entry (cancellable by session disposal and
    /// shutdown).
    pub(crate) fn request_client(
        &self,
        session_id: &str,
        method: &str,
        params: &Value,
    ) -> Result<Value, OutboundFailure> {
        let id = PendingOutbox::fresh_id();
        let token = self.begin_active_request(&id, session_id);
        let outcome = self.run_outbound(&id, token, session_id, method, params);
        // The cancellation notice is written before the active entry
        // clears, so shutdown waits for it before closing the connection.
        if method == wire::requests::USER_QUESTION_ASK
            && matches!(outcome, Err(OutboundFailure::Cancelled(_)))
        {
            self.connection().notify(
                wire::notifications::USER_QUESTION_CANCELLED,
                &json!({
                    "requestId": params.get("requestId").cloned().unwrap_or(Value::Null),
                    "sessionId": session_id,
                }),
            );
        }
        self.finish_active_request(token);
        outcome
    }

    /// Runs the pre-send cancellation checks, writes the request, and
    /// waits for its outcome.
    fn run_outbound(
        &self,
        id: &str,
        token: u64,
        session_id: &str,
        method: &str,
        params: &Value,
    ) -> Result<Value, OutboundFailure> {
        if let Some(cause) = self.active_request_cancel(token) {
            return Err(OutboundFailure::Cancelled(cause));
        }
        if self.is_shutting_down() {
            return Err(OutboundFailure::Cancelled(CancelCause::Shutdown));
        }
        match agent_live(self, session_id) {
            Ok(true) => {}
            Ok(false) => return Err(OutboundFailure::Cancelled(CancelCause::SessionDisposed)),
            Err(error) => return Err(OutboundFailure::Transport(error)),
        }
        let request = self.connection().send_request(id, method, params)?;
        if self.is_shutting_down() {
            self.connection()
                .cancel_request(id, &OutboundFailure::Cancelled(CancelCause::Shutdown));
        } else if let Some(cause) = self.active_request_cancel(token) {
            self.connection()
                .cancel_request(id, &OutboundFailure::Cancelled(cause));
        }
        let outcome = request.wait_alive(&|| self.link().activation_alive());
        if let Err(OutboundFailure::Cancelled(cause)) = &outcome {
            self.connection()
                .cancel_request(id, &OutboundFailure::Cancelled(*cause));
        }
        outcome
    }

    /// Unregisters the answerer endpoints (shutdown cleanup; best-effort
    /// with a stderr diagnostic per failure).
    pub(crate) fn unregister_answerers(&self) {
        let tokens = self.take_answerer_tokens();
        if let Some(token) = tokens.approval
            && let Err(error) = self.link().require(
                approval::SERVICE_NAME,
                approval::METHOD_UNREGISTER_ANSWERER,
                &json!({ "token": token }),
            )
        {
            warn(&format!("approval answerer unregister failed: {error}"));
        }
        if let Some(token) = tokens.questions
            && let Err(error) = self.link().require(
                user_questions::SERVICE_NAME,
                user_questions::METHOD_UNREGISTER_ANSWERER,
                &json!({ "token": token }),
            )
        {
            warn(&format!("question answerer unregister failed: {error}"));
        }
    }
}

/// Decodes one approval answerer payload.
fn decode_approval(payload: &[u8]) -> Result<ApprovalPayload, String> {
    let value: Value = serde_json::from_slice(payload)
        .map_err(|error| format!("approval answerer payload must be JSON: {error}"))?;
    let agent = value
        .get("agent")
        .and_then(Value::as_str)
        .filter(|agent| !agent.is_empty())
        .ok_or_else(|| "approval answerer payload requires an agent".to_owned())?;
    let tool_name = value
        .get("tool_name")
        .and_then(Value::as_str)
        .ok_or_else(|| "approval answerer payload requires a tool_name".to_owned())?;
    Ok(ApprovalPayload {
        agent: agent.to_owned(),
        tool_name: tool_name.to_owned(),
        call_id: value
            .get("call_id")
            .and_then(Value::as_str)
            .map(str::to_owned),
        reason: value
            .get("reason")
            .and_then(Value::as_str)
            .map(str::to_owned),
    })
}

/// Decodes one question answerer payload.
fn decode_question(payload: &[u8]) -> Result<QuestionPayload, String> {
    let value: Value = serde_json::from_slice(payload)
        .map_err(|error| format!("question answerer payload must be JSON: {error}"))?;
    let questions = value
        .get("questions")
        .and_then(Value::as_array)
        .cloned()
        .ok_or_else(|| "question answerer payload requires a questions array".to_owned())?;
    Ok(QuestionPayload {
        agent: value
            .get("agent")
            .and_then(Value::as_str)
            .filter(|agent| !agent.is_empty())
            .map(str::to_owned),
        questions,
    })
}

/// Resolves whether one asking session belongs to this server.
fn ownership(server: &Server, session_id: &str) -> Ownership {
    if session_id.is_empty() {
        return Ownership::Foreign;
    }
    if server
        .record(session_id)
        .is_some_and(|record| record.is_disposed())
    {
        return Ownership::Foreign;
    }
    match agent_live(server, session_id) {
        Ok(true) => {}
        Ok(false) => return Ownership::Foreign,
        Err(error) => return Ownership::Failed(error),
    }
    if server.record(session_id).is_some() {
        return Ownership::Owned;
    }
    match server.link().require(
        subagents::SERVICE_NAME,
        subagents::METHOD_ROOT_OF,
        &json!({ "agent": session_id }),
    ) {
        Ok(reply) => {
            let Some(root) = reply.get("root").and_then(Value::as_str) else {
                return Ownership::Failed("subagents root-of reply carries no root".to_owned());
            };
            if server
                .record(root)
                .is_none_or(|record| record.is_disposed())
            {
                return Ownership::Foreign;
            }
            if root == session_id {
                return Ownership::Owned;
            }
            match agent_live(server, root) {
                Ok(true) => Ownership::Owned,
                Ok(false) => Ownership::Foreign,
                Err(error) => Ownership::Failed(error),
            }
        }
        Err(error) if error.contains("UNAUTHORIZED") => Ownership::Foreign,
        Err(error) => Ownership::Failed(error),
    }
}

/// Reads one agent's liveness through the agent service face.
fn agent_live(server: &Server, session_id: &str) -> Result<bool, String> {
    let reply = server.link().require(
        agent::SERVICE_NAME,
        agent::METHOD_LIVE,
        &json!({ "sessionId": session_id }),
    )?;
    Ok(reply.get("live").and_then(Value::as_bool) == Some(true))
}

/// Extracts the question ids (the host-answer validation roster).
fn question_ids(questions: &[Value]) -> Option<Vec<String>> {
    questions
        .iter()
        .map(|question| {
            question
                .get("id")
                .and_then(Value::as_str)
                .map(str::to_owned)
        })
        .collect()
}

/// Reads the one-shot approval outcome from a client reply.
fn approval_outcome(result: &Value) -> Option<&'static str> {
    let outcome = result.as_object()?.get("outcome")?.as_str()?;
    match outcome {
        "allowed-once" => Some("allowed-once"),
        "rejected" => Some("rejected"),
        "cancelled" => Some("cancelled"),
        _ => None,
    }
}

/// The host-answer parse failure taxonomy.
#[derive(Debug, PartialEq, Eq)]
enum AnswerParseError {
    /// The answer did not match the one-item-per-question contract.
    BadAnswer,
    /// The user explicitly dismissed the question.
    Cancelled,
}

/// Validates and normalizes one untrusted host answer (the dsh
/// `parseHostAnswer` rules).
fn parse_host_answer(
    value: &Value,
    question_ids: &[String],
) -> Result<Vec<Value>, AnswerParseError> {
    let Some(object) = value.as_object() else {
        return Err(AnswerParseError::BadAnswer);
    };
    if object.contains_key("cancelled") {
        if object.get("cancelled").and_then(Value::as_bool) == Some(true) && object.len() == 1 {
            return Err(AnswerParseError::Cancelled);
        }
        return Err(AnswerParseError::BadAnswer);
    }
    let Some(answers) = object.get("answers").and_then(Value::as_array) else {
        return Err(AnswerParseError::BadAnswer);
    };
    let mut normalized = Vec::with_capacity(answers.len());
    let mut seen = HashSet::new();
    for answer in answers {
        let Some(row) = answer.as_object() else {
            return Err(AnswerParseError::BadAnswer);
        };
        let Some(id) = row.get("id").and_then(Value::as_str) else {
            return Err(AnswerParseError::BadAnswer);
        };
        let Some(selected) = row.get("selected").and_then(Value::as_array) else {
            return Err(AnswerParseError::BadAnswer);
        };
        if !selected.iter().all(Value::is_string) {
            return Err(AnswerParseError::BadAnswer);
        }
        let mut item = json!({ "id": id, "selected": selected });
        if let Some(custom) = row.get("custom") {
            let Some(custom) = custom.as_str() else {
                return Err(AnswerParseError::BadAnswer);
            };
            item["custom"] = json!(custom);
        }
        if !seen.insert(id.to_owned()) {
            return Err(AnswerParseError::BadAnswer);
        }
        normalized.push(item);
    }
    if normalized.len() != answers.len()
        || answers.len() != question_ids.len()
        || !question_ids.iter().all(|id| seen.contains(id))
    {
        return Err(AnswerParseError::BadAnswer);
    }
    Ok(normalized)
}

/// Builds the fr-tools-builtin claimed-error reply envelope.
fn question_error(code: &str, message: &str) -> Value {
    json!({
        "error": {
            "code": code,
            "message": message,
            "name": "UserQuestionError",
        }
    })
}
