use super::{BuiltinState, answer_via_endpoints};
use serde_json::Value;
use serde_json::json;

/// One user-question error envelope (the taxonomy rides as data so the
/// consumer keeps the machine-routable code).
pub(super) fn user_question_error_reply(error: &crate::user_questions::UserQuestionError) -> Value {
    json!({
        "error": {
            "code": error.code,
            "message": error.message,
            "name": "UserQuestionError",
        }
    })
}

/// Decodes the ask request shared by the plain and timed faces.
pub(super) fn ask_request_of(request: &Value) -> Result<crate::user_questions::AskRequest, String> {
    let questions = serde_json::from_value::<Vec<crate::user_questions::Question>>(
        request.get("questions").cloned().unwrap_or(Value::Null),
    )
    .map_err(|error| format!("questions must decode: {error}"))?;
    Ok(crate::user_questions::AskRequest {
        questions,
        agent: request
            .get("agent")
            .and_then(Value::as_str)
            .map(str::to_owned),
        aborted: request
            .get("aborted")
            .and_then(Value::as_bool)
            .unwrap_or(false),
        token: request.get("token").and_then(Value::as_u64),
    })
}

/// Serves the `'user-questions'` service face (the ask arms plus the M2
/// answerer registration).
pub(super) fn serve_user_questions(
    state: &BuiltinState,
    method: u32,
    payload: &[u8],
) -> Result<Vec<u8>, String> {
    use fr_wire::services::user_questions as wire;
    match method {
        wire::METHOD_REGISTER_ANSWERER => {
            #[derive(serde::Deserialize)]
            struct Request {
                endpoint: crate::user_questions::AnswererEndpoint,
            }
            let request: Request = serde_json::from_slice(payload)
                .map_err(|error| format!("register-answerer payload must be JSON: {error}"))?;
            let token = state.answerers.register(request.endpoint);
            Ok(json!({ "token": token }).to_string().into_bytes())
        }
        wire::METHOD_UNREGISTER_ANSWERER => {
            #[derive(serde::Deserialize)]
            struct Request {
                token: u64,
            }
            let request: Request = serde_json::from_slice(payload)
                .map_err(|error| format!("unregister-answerer payload must be JSON: {error}"))?;
            let removed = state.answerers.unregister(request.token);
            Ok(json!({ "removed": removed }).to_string().into_bytes())
        }
        wire::METHOD_ASK | wire::METHOD_ASK_TIMED => {
            let request: Value = serde_json::from_slice(payload)
                .map_err(|error| format!("ask payload must be JSON: {error}"))?;
            let ask = ask_request_of(&request)?;
            let answerer = |request: &crate::user_questions::AskRequest| {
                answer_via_endpoints(state.link, &state.answerers, request)
            };
            let (caller_live, caller_root) =
                super::goal_and_plan::ask_caller_seams(state.link, ask.agent.as_deref());
            let seams = crate::user_questions::AskSeams {
                answerer: Some(&answerer),
                caller_live,
                caller_root,
            };
            if method == wire::METHOD_ASK {
                return Ok(match crate::user_questions::ask(&ask, &seams) {
                    Ok(answer) => answer.to_string().into_bytes(),
                    Err(error) => user_question_error_reply(&error).to_string().into_bytes(),
                });
            }
            let call_id = request
                .get("call_id")
                .and_then(Value::as_str)
                .ok_or_else(|| "ask-timed requires a call_id".to_owned())?;
            let timeout_ms = request
                .get("timeout_ms")
                .and_then(Value::as_u64)
                .ok_or_else(|| "ask-timed requires a timeout_ms".to_owned())?;
            let waits = &state.tools().interactions().questions;
            let reply =
                match crate::user_questions::ask_timed(&ask, call_id, timeout_ms, waits, &seams) {
                    Ok(crate::user_questions::TimedAskResult::Answer(answer)) => {
                        json!({ "answer": answer })
                    }
                    Ok(crate::user_questions::TimedAskResult::Pending { call_id }) => {
                        json!({ "pending": true, "call_id": call_id })
                    }
                    Err(error) => user_question_error_reply(&error),
                };
            Ok(reply.to_string().into_bytes())
        }
        wire::METHOD_ANSWER => serve_user_questions_answer(state, payload),
        wire::METHOD_WAIT_STATUS => serve_user_questions_wait_status(state, payload),
        other => Err(format!("unknown user-questions method {other}")),
    }
}

/// Serves the `userQuestions.answer` continued path (the dsh
/// `UserQuestionService.answer`, interaction/user-questions/src/index.ts:164).
///
/// The reply lands as one steered `user` message whose source names the
/// call — the projection's reply arm then settles the question when the
/// log carries the message. Validations run in the dsh order: the call
/// must be a live continued question (`false` when unknown), the batch
/// must name each question exactly once (`BAD_ANSWER`), and no reply may
/// already be queued (`REPLY_QUEUED`).
pub(super) fn serve_user_questions_answer(
    state: &BuiltinState,
    payload: &[u8],
) -> Result<Vec<u8>, String> {
    use fr_wire::services::agent as agent_wire;
    let request: Value = serde_json::from_slice(payload)
        .map_err(|error| format!("answer payload must be JSON: {error}"))?;
    let agent = request
        .get("agent")
        .and_then(Value::as_str)
        .filter(|agent| !agent.is_empty())
        .ok_or_else(|| "answer requires an agent".to_owned())?;
    let call_id = request
        .get("callId")
        .and_then(Value::as_str)
        .filter(|call| !call.is_empty())
        .ok_or_else(|| "answer requires a callId".to_owned())?;
    let batch: crate::user_questions::AnswerBatch =
        serde_json::from_value(request.get("answer").cloned().unwrap_or(Value::Null))
            .map_err(|error| format!("answer batch must decode: {error}"))?;
    // The continued row comes from the folded projection (the durable
    // fact), not a process-local map: the same fold the TUI and web
    // surfaces render settles against.
    let folded_value = crate::user_questions::fold(&projection_events(state, agent)?);
    let questions_value = folded_value
        .get("questions")
        .cloned()
        .unwrap_or(Value::Null);
    let view: crate::user_questions::ProjectionView =
        serde_json::from_value(questions_value).unwrap_or_default();
    let Some(question) = view.active.iter().find(|item| {
        item.call_id == call_id && item.state == crate::user_questions::QuestionState::Continued
    }) else {
        // An unknown or already-settled call answers false (the dsh
        // `find === undefined` arm; a stale double-answer is a no-op,
        // not an error).
        return Ok(json!({ "answered": false }).to_string().into_bytes());
    };
    if let Err(error) =
        crate::user_questions::validate_answer_batch(call_id, &question.questions, &batch)
    {
        // The refusal rides the wire-OK error document (the dsh
        // `BAD_ANSWER` code + verbatim text), not the wire failure.
        return Ok(user_question_error_reply(&error).to_string().into_bytes());
    }
    // A reply for this call must not already be waiting in the inbox:
    // the queued table holds the accepts whose steered message has not
    // landed in the durable log yet (the dsh queuedReplies map), and a
    // landed reply retires the row before this check (the dsh queue-or-
    // history observation). The reservation is atomic with the check —
    // check-then-insert across two locks would let two concurrent answers
    // for the same call both pass and double-steer the reply message.
    retire_landed_reply(state, agent, call_id);
    {
        let mut queued = state
            .queued_replies
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if queued.contains(&(agent.to_owned(), call_id.to_owned())) {
            let error = crate::user_questions::reply_queued();
            return Ok(user_question_error_reply(&error).to_string().into_bytes());
        }
        // Reserve under the same lock: a concurrent twin answer sees the
        // row and refuses even before this steer lands.
        queued.insert((agent.to_owned(), call_id.to_owned()));
    }
    let text = crate::user_questions::reply_message_text(call_id, &question.questions, &batch);
    let message = json!({
        "role": "user",
        "id": uuid::Uuid::new_v4().to_string(),
        "content": [{ "type": "text", "text": text }],
        "source": {
            "kind": crate::user_questions::REPLY_SOURCE_KIND,
            "callId": call_id,
            "outcome": "answered",
        },
    });
    let bytes = serde_json::to_vec(&json!({ "sessionId": agent, "message": message }))
        .map_err(|error| format!("steer encode failed: {error}"))?;
    // A steer refusal rides the structured error document (the same shape
    // as BAD_ANSWER/REPLY_QUEUED) so the web caller can route on a code
    // instead of a bare internal-error string.
    if state
        .link
        .require(agent_wire::SERVICE_NAME, agent_wire::METHOD_STEER, &bytes)
        .is_err()
    {
        // The steer never landed: release the reservation so a retry is
        // possible (the dsh queued.delete on a failed enqueue).
        state
            .queued_replies
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .remove(&(agent.to_owned(), call_id.to_owned()));
        let error = crate::user_questions::UserQuestionError {
            message: "the session refused the steered reply".to_owned(),
            code: "REPLY_REFUSED",
        };
        return Ok(user_question_error_reply(&error).to_string().into_bytes());
    }
    // The steer was accepted: the reservation made before the steer stays
    // as the queued row until the durable log retires it.
    Ok(json!({ "answered": true }).to_string().into_bytes())
}

/// Retires one queued reply once the durable log carries it (the dsh
/// queue-or-history observation: the message landing settles the call,
/// so the table row must not outlive it).
pub(super) fn retire_landed_reply(state: &BuiltinState, agent: &str, call_id: &str) {
    let landed = projection_has_queued_reply(state, agent, call_id).unwrap_or(false);
    if landed {
        state
            .queued_replies
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .remove(&(agent.to_owned(), call_id.to_owned()));
    }
}

/// Reads the session events one answer validation folds over (the
/// persisted cold read; an absent session names the wire refusal the
/// caller maps to `session/not-found`).
pub(super) fn projection_events(state: &BuiltinState, session: &str) -> Result<Value, String> {
    let bytes = serde_json::to_vec(&json!({ "id": session }))
        .map_err(|error| format!("session read encode failed: {error}"))?;
    let reply = state
        .link
        .require(
            fr_wire::services::session_persistence::SERVICE_NAME,
            fr_wire::services::session_persistence::METHOD_PERSISTED_COLD_READ,
            &bytes,
        )
        .map_err(|error| format!("session {session:?} is not available: {error}"))?;
    let parsed: Value = serde_json::from_slice(&reply)
        .map_err(|error| format!("session read decode failed: {error}"))?;
    // The fold consumes the events array (the durable rows), not the log
    // wrapper.
    Ok(parsed
        .pointer("/log/events")
        .cloned()
        .unwrap_or_else(|| json!([])))
}

/// Whether a `user-question-reply` message for this call is already in
/// the session's events but not yet consumed by the projection's settle
/// arm (the dsh inbox/queued duplicate check over the durable log).
pub(super) fn projection_has_queued_reply(
    state: &BuiltinState,
    session: &str,
    call_id: &str,
) -> Result<bool, String> {
    let events = projection_events(state, session)?;
    let Some(rows) = events.as_array() else {
        return Ok(false);
    };
    Ok(rows.iter().any(|event| {
        event.get("type").and_then(Value::as_str) == Some("user/message")
            && event.pointer("/data/source/kind").and_then(Value::as_str)
                == Some(crate::user_questions::REPLY_SOURCE_KIND)
            && event.pointer("/data/source/callId").and_then(Value::as_str) == Some(call_id)
    }))
}

/// Serves the `userQuestions.attachWait` status read (the dsh `waits` map
/// face the attach stream polls; no lock is held across polls — the
/// stream's slice loop re-enters this selector).
pub(super) fn serve_user_questions_wait_status(
    state: &BuiltinState,
    payload: &[u8],
) -> Result<Vec<u8>, String> {
    let request: Value = serde_json::from_slice(payload)
        .map_err(|error| format!("wait-status payload must be JSON: {error}"))?;
    let agent = request
        .get("agent")
        .and_then(Value::as_str)
        .filter(|agent| !agent.is_empty())
        .ok_or_else(|| "wait-status requires an agent".to_owned())?;
    let call_id = request
        .get("callId")
        .and_then(Value::as_str)
        .filter(|call| !call.is_empty())
        .ok_or_else(|| "wait-status requires a callId".to_owned())?;
    let wait = state.tools().interactions().questions.get(agent, call_id);
    let Some(wait) = wait else {
        return Ok(json!({ "wait": Value::Null }).to_string().into_bytes());
    };
    Ok(json!({
        "wait": {
            "deadlineMs": wait.deadline_ms(),
            "settled": wait.aborted(),
        }
    })
    .to_string()
    .into_bytes())
}
