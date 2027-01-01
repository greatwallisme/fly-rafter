//! The SDK approval and user-question answerer protocol (the dsh
//! `HarnessSdkJsonRpcServer` `approval/request` listener and
//! `SdkUserQuestionBridge`).
//!
//! The independently activated `sdk-answerer` endpoint calls the
//! non-blocking begin/poll/cancel handshake on this server's `sdk-startup`
//! service: `begin` validates the ask and sends the server-to-client
//! request, `poll` observes its settlement, and `cancel` withdraws it when
//! the asking tool aborts or the SDK activation shuts down. Keeping the
//! wait in the answerer activation leaves this server's instance lock free
//! for session events, client requests, and notifications while a decision
//! is pending. The synchronous `answer_approval`/`answer_question`
//! helpers drive the same begin/poll pair for in-process tests.

use std::collections::HashSet;
use std::io::Write as _;
use std::time::Duration;

use serde_json::{Value, json};
use uuid::Uuid;

use fr_wire::sdk;
use fr_wire::services::{agent, subagents};

use crate::outbound::{CancelCause, OutboundFailure, OutboundRequest, PendingOutbox};
use crate::server::Server;
use crate::sync;
use crate::wire;

pub use fr_wire::sdk::{
    BAD_ANSWER_MESSAGE, DISMISSED_MESSAGE, QUESTION_CANCELLED_MESSAGE,
    QUESTION_PROVIDER_ERROR_MESSAGE,
};

/// Writes one diagnostic to stderr without the print-macro lint family.
fn warn(message: &str) {
    let mut err = std::io::stderr().lock();
    let _ = writeln!(err, "fr: sdk: {message}");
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
    token: Option<u64>,
}

/// One decoded question answerer payload.
#[derive(Debug)]
struct QuestionPayload {
    agent: Option<String>,
    questions: Vec<Value>,
    token: Option<u64>,
}

/// What one pending answerer request settles to.
#[derive(Debug)]
enum PendingKind {
    /// One approval ask.
    Approval,
    /// One user-question ask with its question-id roster and wire
    /// `requestId` (for the cancellation notice).
    Question {
        question_ids: Vec<String>,
        request_id: String,
    },
}

/// One in-flight server-to-client answerer request stored on the server
/// until `poll` observes its settlement.
#[derive(Debug)]
pub(crate) struct PendingAnswer {
    kind: PendingKind,
    session_id: String,
    active_token: u64,
    outbound: OutboundRequest,
}

impl Server {
    /// Begins one answerer ask (the `sdk-startup` answer-begin face):
    /// either answers immediately with `{reply}` (delegate, unavailable,
    /// disabled) or sends the outbound request and answers `{pending,
    /// token?}`.
    ///
    /// # Errors
    ///
    /// Returns an unknown-kind, payload-decode, or encode refusal.
    pub fn begin_answer(&self, kind: &str, payload: &Value) -> Result<Value, String> {
        match kind {
            sdk::ANSWER_KIND_APPROVAL => self.begin_approval(payload),
            sdk::ANSWER_KIND_QUESTION => self.begin_question(payload),
            other => Err(format!("unknown SDK answerer kind \"{other}\"")),
        }
    }

    /// Observes one pending answerer ask: `{pending:true}` keeps waiting,
    /// `{reply}` carries the final answerer reply document.
    ///
    /// # Errors
    ///
    /// Returns an unknown-request refusal.
    pub fn poll_answer(&self, request_id: u64) -> Result<Value, String> {
        let (entry, outcome) = {
            let mut state = sync::lock(&self.state);
            let Some(entry) = state.pending_answers.get(&request_id) else {
                return Err(format!("unknown SDK answerer request {request_id}"));
            };
            let Some(outcome) = entry.outbound.try_wait() else {
                return Ok(json!({ "pending": true }));
            };
            let entry = state
                .pending_answers
                .remove(&request_id)
                .ok_or_else(|| format!("unknown SDK answerer request {request_id}"))?;
            drop(state);
            (entry, outcome)
        };
        let reply = match outcome {
            Ok(result) => Self::final_success_reply(&entry.kind, &result),
            Err(failure) => {
                self.final_failure_reply(&entry.kind, &entry.session_id, &failure, true)
            }
        };
        self.finish_active_request(entry.active_token);
        Ok(json!({ "reply": reply }))
    }

    /// Cancels one pending answerer ask with the given cause word
    /// (`tool` or `shutdown`); the next poll settles it.
    ///
    /// # Errors
    ///
    /// Returns an unknown-cause refusal.
    pub fn cancel_answer(&self, request_id: u64, cause: &str) -> Result<Value, String> {
        let cause = match cause {
            sdk::CANCEL_CAUSE_TOOL => CancelCause::ToolAborted,
            sdk::CANCEL_CAUSE_SHUTDOWN => CancelCause::Shutdown,
            other => return Err(format!("unknown SDK answerer cancel cause \"{other}\"")),
        };
        let target = {
            let state = sync::lock(&self.state);
            state
                .pending_answers
                .get(&request_id)
                .map(|entry| (entry.active_token, entry.outbound.id().to_owned()))
        };
        if let Some((token, outbound_id)) = target {
            self.mark_active_request_cancelled(token, cause);
            self.connection()
                .cancel_request(&outbound_id, &OutboundFailure::Cancelled(cause));
        }
        Ok(json!({}))
    }

    /// Serves one `sdk-answerer` approval call synchronously (test and
    /// compatibility face over the begin/poll pair).
    ///
    /// # Errors
    ///
    /// Returns the payload decode refusal or the reply encode failure.
    pub fn answer_approval(&self, payload: &[u8]) -> Result<Vec<u8>, String> {
        let value: Value = serde_json::from_slice(payload)
            .map_err(|error| format!("approval answerer payload must be JSON: {error}"))?;
        let reply = self.answer_sync(sdk::ANSWER_KIND_APPROVAL, &value)?;
        serde_json::to_vec(&reply)
            .map_err(|error| format!("approval answerer reply encode: {error}"))
    }

    /// Serves one `sdk-answerer` user-question call synchronously (test
    /// and compatibility face over the begin/poll pair).
    ///
    /// # Errors
    ///
    /// Returns the payload decode refusal or the reply encode failure.
    pub fn answer_question(&self, payload: &[u8]) -> Result<Vec<u8>, String> {
        let value: Value = serde_json::from_slice(payload)
            .map_err(|error| format!("question answerer payload must be JSON: {error}"))?;
        let reply = self.answer_sync(sdk::ANSWER_KIND_QUESTION, &value)?;
        serde_json::to_vec(&reply)
            .map_err(|error| format!("question answerer reply encode: {error}"))
    }

    /// Drives the begin/poll pair to one final reply (the synchronous test
    /// face).
    fn answer_sync(&self, kind: &str, payload: &Value) -> Result<Value, String> {
        let started = self.begin_answer(kind, payload)?;
        if let Some(reply) = started.get("reply") {
            return Ok(reply.clone());
        }
        let request_id = started
            .get("pending")
            .and_then(Value::as_u64)
            .ok_or_else(|| format!("{kind} answerer begin reply carries no pending id"))?;
        loop {
            let polled = self.poll_answer(request_id)?;
            if let Some(reply) = polled.get("reply") {
                return Ok(reply.clone());
            }
            let _outcome = fr_timeout::WaitToken::new().wait_for(Duration::from_millis(2));
        }
    }

    /// Begins one approval ask (the dsh `approval/request` listener).
    fn begin_approval(&self, payload: &Value) -> Result<Value, String> {
        let ask = decode_approval_value(payload)?;
        if !self.approval_bridge_enabled() {
            return Ok(final_reply(&json!({ "answer": "delegate" })));
        }
        match ownership(self, &ask.agent) {
            Ownership::Foreign => Ok(final_reply(&json!({ "answer": "delegate" }))),
            Ownership::Failed(error) => {
                warn(&format!("approval ownership probe failed: {error}"));
                Ok(final_reply(&json!({ "answer": "unavailable" })))
            }
            Ownership::Owned => {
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
                Ok(self.start_answer_request(
                    PendingKind::Approval,
                    &ask.agent,
                    wire::requests::APPROVAL_REQUEST,
                    &params,
                    ask.token,
                ))
            }
        }
    }

    /// Begins one user-question ask (the dsh `SdkUserQuestionBridge`).
    fn begin_question(&self, payload: &Value) -> Result<Value, String> {
        let ask = decode_question_value(payload)?;
        if !self.question_bridge_enabled() {
            return Ok(final_reply(&json!({ "delegate": true })));
        }
        let Some(session_id) = ask.agent.as_deref() else {
            return Ok(final_reply(&json!({ "delegate": true })));
        };
        match ownership(self, session_id) {
            Ownership::Foreign => Ok(final_reply(&json!({ "delegate": true }))),
            Ownership::Failed(error) => {
                let message = if error.is_empty() {
                    "the user-questions answerer failed before the user answered".to_owned()
                } else {
                    error
                };
                Ok(final_reply(&question_error("PROVIDER_ERROR", &message)))
            }
            Ownership::Owned => {
                let Some(question_ids) = question_ids(&ask.questions) else {
                    return Ok(final_reply(&question_error(
                        "BAD_ANSWER",
                        BAD_ANSWER_MESSAGE,
                    )));
                };
                let request_id = Uuid::new_v4().to_string();
                let params = json!({
                    "requestId": request_id,
                    "sessionId": session_id,
                    "questions": ask.questions,
                });
                Ok(self.start_answer_request(
                    PendingKind::Question {
                        question_ids,
                        request_id,
                    },
                    session_id,
                    wire::requests::USER_QUESTION_ASK,
                    &params,
                    ask.token,
                ))
            }
        }
    }

    /// Registers one active outbound request and starts its answerer wait
    /// (the pre-send cancellation checks of the dsh listener).
    fn start_answer_request(
        &self,
        kind: PendingKind,
        session_id: &str,
        method: &str,
        params: &Value,
        token: Option<u64>,
    ) -> Value {
        let id = PendingOutbox::fresh_id();
        let active_token = self.begin_active_request(&id, session_id);
        let pre_send = self.active_request_cancel(active_token).map_or_else(
            || {
                if self.is_shutting_down() {
                    Some(OutboundFailure::Cancelled(CancelCause::Shutdown))
                } else {
                    match agent_live(self, session_id) {
                        Ok(true) => None,
                        Ok(false) => Some(OutboundFailure::Cancelled(CancelCause::SessionDisposed)),
                        Err(error) => Some(OutboundFailure::Transport(error)),
                    }
                }
            },
            |cause| Some(OutboundFailure::Cancelled(cause)),
        );
        if let Some(failure) = pre_send {
            self.finish_active_request(active_token);
            let reply = self.final_failure_reply(&kind, session_id, &failure, true);
            return final_reply(&reply);
        }
        let request = match self.connection().send_request(&id, method, params) {
            Ok(request) => request,
            Err(failure) => {
                self.finish_active_request(active_token);
                let reply = self.final_failure_reply(&kind, session_id, &failure, true);
                return final_reply(&reply);
            }
        };
        if self.is_shutting_down() {
            self.connection()
                .cancel_request(&id, &OutboundFailure::Cancelled(CancelCause::Shutdown));
        } else if let Some(cause) = self.active_request_cancel(active_token) {
            self.connection()
                .cancel_request(&id, &OutboundFailure::Cancelled(cause));
        }
        let request_id = {
            let mut state = sync::lock(&self.state);
            state.next_pending_answer = state.next_pending_answer.wrapping_add(1);
            let request_id = state.next_pending_answer;
            state.pending_answers.insert(
                request_id,
                PendingAnswer {
                    kind,
                    session_id: session_id.to_owned(),
                    active_token,
                    outbound: request,
                },
            );
            request_id
        };
        let mut reply = json!({ "pending": request_id });
        if let Some(token) = token {
            reply["token"] = json!(token);
        }
        reply
    }

    /// Maps one settled client result to the answerer reply document.
    fn final_success_reply(kind: &PendingKind, result: &Value) -> Value {
        match kind {
            PendingKind::Approval => {
                json!({ "answer": approval_outcome(result).unwrap_or("unavailable") })
            }
            PendingKind::Question { question_ids, .. } => {
                match parse_host_answer(result, question_ids) {
                    Ok(answers) => json!({ "answers": answers }),
                    Err(AnswerParseError::Cancelled) => {
                        question_error("ASK_CANCELLED", DISMISSED_MESSAGE)
                    }
                    Err(AnswerParseError::BadAnswer) => {
                        question_error("BAD_ANSWER", BAD_ANSWER_MESSAGE)
                    }
                }
            }
        }
    }

    /// Maps one outbound failure to the answerer reply document; a
    /// cancelled question writes the `user-question.cancelled` notice
    /// before the active entry clears.
    fn final_failure_reply(
        &self,
        kind: &PendingKind,
        session_id: &str,
        failure: &OutboundFailure,
        notify: bool,
    ) -> Value {
        match kind {
            PendingKind::Approval => {
                let answer = match failure {
                    OutboundFailure::Cancelled(
                        CancelCause::SessionDisposed | CancelCause::ToolAborted,
                    ) => "cancelled",
                    _ => "unavailable",
                };
                json!({ "answer": answer })
            }
            PendingKind::Question { request_id, .. } => match failure {
                OutboundFailure::Cancelled(_) => {
                    if notify {
                        self.connection().notify(
                            wire::notifications::USER_QUESTION_CANCELLED,
                            &json!({
                                "requestId": request_id,
                                "sessionId": session_id,
                            }),
                        );
                    }
                    question_error("ASK_ABORTED", QUESTION_CANCELLED_MESSAGE)
                }
                OutboundFailure::Rpc { .. } | OutboundFailure::Transport(_) => {
                    question_error("PROVIDER_ERROR", QUESTION_PROVIDER_ERROR_MESSAGE)
                }
            },
        }
    }
}

/// Wraps one final reply document in the begin/poll `{reply}` envelope.
fn final_reply(reply: &Value) -> Value {
    json!({ "reply": reply })
}

/// Decodes one approval answerer payload.
fn decode_approval_value(value: &Value) -> Result<ApprovalPayload, String> {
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
        token: value.get("token").and_then(Value::as_u64),
    })
}

/// Decodes one question answerer payload.
fn decode_question_value(value: &Value) -> Result<QuestionPayload, String> {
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
        token: value.get("token").and_then(Value::as_u64),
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
