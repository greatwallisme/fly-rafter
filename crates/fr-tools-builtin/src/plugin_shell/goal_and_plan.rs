use super::{BuiltinState, HostLink, PLUGIN_NAME};
use dougong_abi::ABI_VERSION;
use serde_json::Value;
use serde_json::json;

/// The durable todo snapshots over the `'session-persistence'` append
/// face (the dsh `agent.session.append` consumption for the whole-list
/// tool).
pub(super) struct WireSessionAppend {
    pub(super) link: HostLink,
}

impl crate::todo::SessionAppend for WireSessionAppend {
    fn append(&self, session: &str, event_type: &str, data: &Value) -> Result<(), String> {
        let bytes = serde_json::to_vec(&json!({
            "id": session,
            "type": event_type,
            "data": data,
        }))
        .map_err(|error| format!("session append encode failed: {error}"))?;
        self.link.require(
            fr_wire::services::session_persistence::SERVICE_NAME,
            fr_wire::services::session_persistence::METHOD_SESSION_APPEND,
            &bytes,
        )?;
        Ok(())
    }
}

/// The goal domain's wire seams: the session-persistence read/append
/// faces and the session-projections relay (the dsh
/// `snapshotEvents`/`session.append`/`stateOf` consumption).
/// The interaction bodies ride the same wire seam (the delegated
/// projection read; one seam type serves both faces).
impl crate::interaction_tools::InteractionSeam for WireGoalSeams {
    fn projection_state(&self, session: &str, key: &str) -> Result<Option<Value>, String> {
        crate::goal_service::GoalSeams::projection_state(self, session, key)
    }
}

pub(super) struct WireGoalSeams {
    pub(super) link: HostLink,
}

impl std::fmt::Debug for WireGoalSeams {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("WireGoalSeams").finish_non_exhaustive()
    }
}

impl crate::goal_service::GoalSeams for WireGoalSeams {
    fn read_log(&self, session: &str) -> Result<Option<crate::goal_service::ColdGoalLog>, String> {
        let bytes = serde_json::to_vec(&json!({ "id": session, "includeSurface": false }))
            .map_err(|error| format!("session read encode failed: {error}"))?;
        let reply = self.link.require(
            fr_wire::services::session_persistence::SERVICE_NAME,
            fr_wire::services::session_persistence::METHOD_SESSION_READ,
            &bytes,
        )?;
        let parsed: Value = serde_json::from_slice(&reply)
            .map_err(|error| format!("session read decode failed: {error}"))?;
        if parsed.get("header").is_none() {
            // The read face answers nothing for an absent session.
            return Ok(None);
        }
        Ok(Some(crate::goal_service::ColdGoalLog {
            inherited_event_count: parsed
                .get("inheritedEventCount")
                .and_then(Value::as_u64)
                .unwrap_or_default(),
            events: parsed
                .get("events")
                .and_then(Value::as_array)
                .cloned()
                .unwrap_or_default(),
            is_subagent: parsed.pointer("/header/origin").and_then(Value::as_str)
                == Some("subagent"),
        }))
    }

    fn append_change(&self, session: &str, change: &Value) -> Result<i64, String> {
        let bytes = serde_json::to_vec(&json!({
            "id": session,
            "type": crate::goal::CHANGE_EVENT,
            "data": change,
        }))
        .map_err(|error| format!("session append encode failed: {error}"))?;
        let reply = self.link.require(
            fr_wire::services::session_persistence::SERVICE_NAME,
            fr_wire::services::session_persistence::METHOD_SESSION_APPEND,
            &bytes,
        )?;
        let parsed: Value = serde_json::from_slice(&reply)
            .map_err(|error| format!("session append decode failed: {error}"))?;
        Ok(parsed
            .pointer("/event/seq")
            .and_then(Value::as_i64)
            .unwrap_or_default())
    }

    fn projection_state(&self, session: &str, key: &str) -> Result<Option<Value>, String> {
        let bytes = serde_json::to_vec(&json!({ "id": session, "key": key }))
            .map_err(|error| format!("projection encode failed: {error}"))?;
        let reply = self.link.require(
            fr_wire::services::session_projections::SERVICE_NAME,
            fr_wire::services::session_projections::METHOD_STATE_OF,
            &bytes,
        )?;
        let parsed: Value = serde_json::from_slice(&reply)
            .map_err(|error| format!("projection decode failed: {error}"))?;
        Ok(parsed.get("state").cloned())
    }

    fn emit_activation_changed(&self, session: &str, payload: &Value) {
        let bytes = serde_json::to_string(payload)
            .unwrap_or_else(|_| json!({ "sessionId": session }).to_string());
        let _ = self
            .link
            .emit(crate::goal::ACTIVATION_CHANGED_EVENT, bytes.as_bytes());
    }

    fn emit_changed(&self, session: &str, payload: &Value) {
        let bytes = serde_json::to_string(payload)
            .unwrap_or_else(|_| json!({ "sessionId": session }).to_string());
        let _ = self.link.emit(
            fr_wire::services::events::EVENT_GOAL_CHANGED,
            bytes.as_bytes(),
        );
    }
}

/// Resolves the wire ask caller facts (`caller_live` from the agent
/// liveness face, `caller_root` from the stored session origin).
/// A missing agent needs no fence (dsh skips `assertLiveRoot`); a
/// failed liveness probe fails closed and a failed origin read treats
/// the caller as delegated.
pub(super) fn ask_caller_seams(link: HostLink, agent: Option<&str>) -> (bool, bool) {
    let Some(agent) = agent else {
        return (true, true);
    };
    let live = serde_json::to_vec(&json!({ "sessionId": agent }))
        .ok()
        .and_then(|payload| {
            link.require(
                fr_wire::services::agent::SERVICE_NAME,
                fr_wire::services::agent::METHOD_LIVE,
                &payload,
            )
            .ok()
        })
        .and_then(|reply| serde_json::from_slice::<Value>(&reply).ok())
        .and_then(|reply| reply.get("live").and_then(Value::as_bool))
        .unwrap_or(false);
    let root = live && !session_is_subagent(link, agent);
    (live, root)
}

/// Whether one session's header carries the subagent origin (dsh
/// `session.header.origin === 'subagent'`). An unreadable header is
/// treated as a subagent (fail-closed: the caller is not a root).
pub(super) fn session_is_subagent(link: HostLink, session: &str) -> bool {
    let Ok(bytes) = serde_json::to_vec(&json!({ "id": session, "includeSurface": false })) else {
        return true;
    };
    let Ok(reply) = link.require(
        fr_wire::services::session_persistence::SERVICE_NAME,
        fr_wire::services::session_persistence::METHOD_SESSION_READ,
        &bytes,
    ) else {
        return true;
    };
    let Ok(parsed) = serde_json::from_slice::<Value>(&reply) else {
        return true;
    };
    parsed.pointer("/header/origin").and_then(Value::as_str) == Some("subagent")
}

/// Dispatches one question batch through the registered answerer
/// endpoint chain (the dsh waterfall twin over the dynamic channel).
///
/// The endpoint payload carries the original questions and the optional
/// asking agent (`{"questions": [...], "agent": "..."}`, the dsh
/// `request.agent` routing fact). The first endpoint returning an
/// `answers` array claims the request; a claimed error document
/// (`{"error": {code, message}}`) propagates that error without trying
/// later endpoints; `{"delegate": true}` and any transport/decode
/// failure delegate to the next endpoint; `{"cancelled": true}` settles
/// as `ASK_CANCELLED`; an exhausted chain resolves `NO_PROVIDER`.
pub(super) fn answer_via_endpoints(
    link: HostLink,
    answerers: &crate::user_questions::Answerers,
    request: &crate::user_questions::AskRequest,
) -> Result<Value, crate::user_questions::UserQuestionError> {
    let mut document = json!({
        "questions": request.questions,
        "agent": request.agent,
    });
    if let Some(token) = request.token {
        document["token"] = json!(token);
    }
    let payload = serde_json::to_vec(&document)
        .map_err(|_error| crate::user_questions::UserQuestionError::no_provider())?;
    for endpoint in answerers.endpoints() {
        let Ok(reply) = link.require(&endpoint.service, endpoint.method, &payload) else {
            continue;
        };
        let Ok(value) = serde_json::from_slice::<Value>(&reply) else {
            continue;
        };
        if let Some(error) = value.get("error").and_then(Value::as_object)
            && let (Some(code), Some(message)) = (
                error.get("code").and_then(Value::as_str),
                error.get("message").and_then(Value::as_str),
            )
        {
            return Err(crate::user_questions::UserQuestionError::from_wire(
                code,
                message.to_owned(),
            ));
        }
        if value.get("cancelled").and_then(Value::as_bool) == Some(true) {
            return Err(crate::user_questions::UserQuestionError::cancelled());
        }
        if value.get("answers").is_some_and(Value::is_array) {
            return Ok(value);
        }
    }
    Err(crate::user_questions::UserQuestionError::no_provider())
}

/// The plan controller's wire seams (the same session-persistence append
/// and session-projections relay the goal domain uses, plus the agent
/// service's non-waking inject for the narration).
pub(super) struct WirePlanSeams {
    pub(super) link: HostLink,
}

impl std::fmt::Debug for WirePlanSeams {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("WirePlanSeams").finish_non_exhaustive()
    }
}

impl crate::plan_controller::PlanSeams for WirePlanSeams {
    fn projection_state(&self, session: &str, key: &str) -> Result<Option<Value>, String> {
        let bytes = serde_json::to_vec(&json!({ "id": session, "key": key }))
            .map_err(|error| format!("projection encode failed: {error}"))?;
        let reply = self.link.require(
            fr_wire::services::session_projections::SERVICE_NAME,
            fr_wire::services::session_projections::METHOD_STATE_OF,
            &bytes,
        )?;
        let parsed: Value = serde_json::from_slice(&reply)
            .map_err(|error| format!("projection decode failed: {error}"))?;
        Ok(parsed.get("state").cloned())
    }

    fn append_plan_mode(&self, session: &str, active: bool) -> Result<(), String> {
        let bytes = serde_json::to_vec(&json!({
            "id": session,
            "type": crate::plan_controller::CHANGE_EVENT,
            "data": { "active": active },
        }))
        .map_err(|error| format!("plan append encode failed: {error}"))?;
        self.link.require(
            fr_wire::services::session_persistence::SERVICE_NAME,
            fr_wire::services::session_persistence::METHOD_SESSION_APPEND,
            &bytes,
        )?;
        Ok(())
    }

    fn inject(&self, session: &str, message: Value) -> Result<(), String> {
        let bytes = serde_json::to_vec(&json!({
            "sessionId": session,
            "message": message,
        }))
        .map_err(|error| format!("plan inject encode failed: {error}"))?;
        self.link.require(
            fr_wire::services::agent::SERVICE_NAME,
            fr_wire::services::agent::METHOD_INJECT,
            &bytes,
        )?;
        Ok(())
    }

    fn set_agent_tools(&self, agent: &str, names: &[String]) -> Result<(), String> {
        let bytes = serde_json::to_vec(&json!({
            "agent": agent,
            "names": names,
        }))
        .map_err(|error| format!("plan agent-tools encode failed: {error}"))?;
        self.link.require(
            fr_wire::services::tools::SERVICE_NAME,
            fr_wire::services::tools::METHOD_SET_AGENT_TOOLS,
            &bytes,
        )?;
        Ok(())
    }

    fn list_agents(&self) -> Result<Vec<String>, String> {
        let reply = self.link.require(
            fr_wire::services::agent::SERVICE_NAME,
            fr_wire::services::agent::METHOD_LIST,
            b"{}",
        )?;
        let parsed: Value = serde_json::from_slice(&reply)
            .map_err(|error| format!("agent list decode failed: {error}"))?;
        Ok(parsed
            .get("sessionIds")
            .and_then(Value::as_array)
            .map(|items| {
                items
                    .iter()
                    .filter_map(Value::as_str)
                    .map(str::to_owned)
                    .collect()
            })
            .unwrap_or_default())
    }
}

/// The goal view's wire rendering (the durable snapshot plus the
/// counters and activation the `/goal` status block reads).
pub(super) fn goal_view_value(view: &crate::goal_service::GoalView) -> Value {
    view.to_value()
}

/// One domain-error reply envelope (the structured code stays routable
/// to the command layer).
pub(super) fn goal_error_reply(error: &crate::goal_service::GoalError) -> Value {
    json!({
        "error": {
            "code": error.code,
            "message": error.message,
            "name": "GoalError",
        }
    })
}

/// Reads the `{id, revision}` goal reference from a service payload.
pub(super) fn goal_ref_of(request: &Value) -> Result<crate::goal::GoalRef, String> {
    let id = request
        .get("id")
        .and_then(Value::as_str)
        .ok_or_else(|| "goal request requires an id".to_owned())?;
    let revision = request
        .get("revision")
        .and_then(Value::as_i64)
        .ok_or_else(|| "goal request requires a revision".to_owned())?;
    Ok(crate::goal::GoalRef {
        id: id.to_owned(),
        revision,
    })
}

/// Serves the `'goal'` service face (the `/goal` command's domain
/// access; the tool bodies keep their open-turn authority gates).
pub(super) fn serve_goal(
    state: &BuiltinState,
    method: u32,
    payload: &[u8],
) -> Result<Vec<u8>, String> {
    use fr_wire::services::goals as wire;
    if method == wire::METHOD_DESCRIBE {
        return Ok(json!({
            "name": PLUGIN_NAME,
            "service": wire::SERVICE_NAME,
            "abiVersion": ABI_VERSION,
        })
        .to_string()
        .into_bytes());
    }
    let request: Value = serde_json::from_slice(payload)
        .map_err(|error| format!("goal payload must be JSON: {error}"))?;
    let agent = request
        .get("agent")
        .and_then(Value::as_str)
        .ok_or_else(|| "goal request requires an agent".to_owned())?;
    let goals = state.tools().goals();
    let reply = match method {
        wire::METHOD_GET => match goals.get(agent) {
            Ok(view) => json!({ "goal": view.as_ref().map(goal_view_value) }),
            Err(error) => goal_error_reply(&error),
        },
        wire::METHOD_CREATE => {
            let objective = request
                .get("objective")
                .and_then(Value::as_str)
                .ok_or_else(|| "goal create requires an objective".to_owned())?;
            let create = crate::goal_service::CreateGoalRequest {
                objective: objective.to_owned(),
                max_goal_rounds: request.get("max_goal_rounds").and_then(Value::as_i64),
            };
            match goals.create(agent, &create) {
                Ok(view) => json!({ "goal": goal_view_value(&view) }),
                Err(error) => goal_error_reply(&error),
            }
        }
        wire::METHOD_EDIT => {
            let reference = goal_ref_of(&request)?;
            let objective = request.get("objective").and_then(Value::as_str);
            let edit = crate::goal_service::EditGoalRequest {
                objective: objective.map(str::to_owned),
                max_goal_rounds: request.get("max_goal_rounds").and_then(Value::as_i64),
            };
            match goals.edit(agent, &reference, &edit) {
                Ok(view) => json!({ "goal": goal_view_value(&view) }),
                Err(error) => goal_error_reply(&error),
            }
        }
        wire::METHOD_PAUSE => {
            let reference = goal_ref_of(&request)?;
            match goals.pause(agent, &reference) {
                Ok(view) => json!({ "goal": goal_view_value(&view) }),
                Err(error) => goal_error_reply(&error),
            }
        }
        wire::METHOD_RESUME => {
            let reference = goal_ref_of(&request)?;
            match goals.resume(agent, &reference) {
                Ok(view) => json!({ "goal": goal_view_value(&view) }),
                Err(error) => goal_error_reply(&error),
            }
        }
        wire::METHOD_COMPLETE => {
            let reference = goal_ref_of(&request)?;
            match goals.complete(agent, &reference) {
                Ok(view) => json!({ "goal": goal_view_value(&view) }),
                Err(error) => goal_error_reply(&error),
            }
        }
        wire::METHOD_CLEAR => {
            let reference = goal_ref_of(&request)?;
            match goals.clear(agent, &reference) {
                Ok(_) => json!({}),
                Err(error) => goal_error_reply(&error),
            }
        }
        wire::METHOD_DISARM => match goals.disarm(agent) {
            Ok(view) => json!({ "goal": view.as_ref().map(goal_view_value) }),
            Err(error) => goal_error_reply(&error),
        },
        wire::METHOD_BLOCK => {
            let reference = goal_ref_of(&request)?;
            let code = request
                .get("code")
                .and_then(Value::as_str)
                .ok_or_else(|| "goal block requires a code".to_owned())?;
            let message = request
                .get("message")
                .and_then(Value::as_str)
                .ok_or_else(|| "goal block requires a message".to_owned())?;
            match goals.block(agent, &reference, code, message) {
                Ok(view) => json!({ "goal": goal_view_value(&view) }),
                Err(error) => goal_error_reply(&error),
            }
        }
        other => return Err(format!("unknown goal method {other}")),
    };
    Ok(reply.to_string().into_bytes())
}

/// Serves the `'plan-mode'` service face (`/plan`'s get/set).
pub(super) fn serve_plan_mode(
    state: &BuiltinState,
    method: u32,
    payload: &[u8],
) -> Result<Vec<u8>, String> {
    use fr_wire::services::plan_mode as wire;
    let request: Value = serde_json::from_slice(payload)
        .map_err(|error| format!("plan-mode payload must be JSON: {error}"))?;
    let agent = request
        .get("agent")
        .and_then(Value::as_str)
        .ok_or_else(|| "plan-mode request requires an agent".to_owned())?;
    if method == wire::METHOD_GET {
        return state
            .plans
            .get(agent)
            .map(|view| view.to_string().into_bytes());
    }
    if method == wire::METHOD_PRE_STEP_BOUNDARY {
        let narration = state.plans.flush_at_boundary(agent)?;
        return serde_json::to_vec(&json!({ "message": narration }))
            .map_err(|error| format!("plan-mode boundary flush encode: {error}"));
    }
    let active = request
        .get("active")
        .and_then(Value::as_bool)
        .ok_or_else(|| "plan-mode set requires an active boolean".to_owned())?;
    let outcome = state.plans.set(agent, active)?;
    Ok(json!({ "outcome": outcome.as_str() })
        .to_string()
        .into_bytes())
}
