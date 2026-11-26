// Rust guideline compliant 2026-11-26
//! The `subagents` roster face (appendix v3 §8.5 row 6; the dsh
//! `subagent` `@Remote prompt`/`interruptByParent` over the fr-subagent
//! domain).
//!
//! The dsh prompt arms compose: the control schema gate, the
//! time-zone canonicalization refusal, the parent-liveness probe (the
//! `subagent/parent-unavailable` word), the image admission (the
//! `attachments` store; the session prompt chain's `admit_content`),
//! and the browser source stamp (`{kind:'user', rpcId, clientTimeZone}`
//! — the principal field is owner-only in fr; PRD 19.2 登记), then the
//! steer/followup delivery through the live child agent. The interrupt
//! face forwards the durable parent authority; the domain's
//! `UNAUTHORIZED` maps onto `subagent/unauthorized` verbatim and the
//! absent/idle/completed targets stay accepted no-ops.

use fr_wire::services::{agent, subagents as wire};
use serde_json::{Value, json};

use fr_wire::web_rpc::RpcResult;

use crate::services::Services;

/// Dispatches one `subagents/*` call, answering `Some` when this
/// namespace owns it and `None` otherwise.
#[must_use]
pub fn subagents_dispatch(
    services: &dyn Services,
    method: &str,
    args: &Value,
) -> Option<RpcResult> {
    match method {
        "prompt" => Some(prompt(services, args)),
        "interruptByParent" => Some(interrupt_by_parent(services, args)),
        _ => None,
    }
}

/// The control-id gate (the dsh `CONTROL_ID_SCHEMAS['subagent.prompt']`):
/// non-empty session ids, the `continuable` mode literal, and the
/// queue/steer discriminator.
fn control_refusal(request: &Value, child: &str) -> Option<RpcResult> {
    for field in ["parentSessionId", "childSessionId"] {
        if request
            .get(field)
            .and_then(Value::as_str)
            .is_none_or(str::is_empty)
        {
            return Some(crate::session::bad_request(format!(
                "invalid payload for subagent.prompt: {field} must be a non-empty session id"
            )));
        }
    }
    if request.get("mode").and_then(Value::as_str) != Some("continuable") {
        return Some(crate::session::bad_request(
            "invalid payload for subagent.prompt: mode must be 'continuable'",
        ));
    }
    if !matches!(
        request.get("delivery").and_then(Value::as_str),
        Some("queue" | "steer")
    ) {
        return Some(crate::session::bad_request(
            "invalid payload for subagent.prompt: delivery must be 'queue' or 'steer'",
        ));
    }
    let _ = child;
    None
}

/// The prompt arm (the dsh `@Remote prompt` chain).
fn prompt(services: &dyn Services, args: &Value) -> RpcResult {
    let parent = args
        .get("parentSessionId")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_owned();
    let child = args
        .get("childSessionId")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_owned();
    if let Some(refusal) = control_refusal(args, &child) {
        return refusal;
    }
    // The time-zone canonicalization refusal (the dsh
    // `subagent/invalid-time-zone` word verbatim).
    if let Some(zone) = args.get("clientTimeZone").and_then(Value::as_str)
        && !crate::session::valid_time_zone(zone)
    {
        return crate::session::failure(
            "subagent/invalid-time-zone",
            "clientTimeZone must be UTC or a valid IANA Area/Location name",
            json!({ "value": zone }),
        );
    }
    // The parent-liveness probe precedes any admission (the dsh
    // `agents.get(parentSessionId)` undefined arm).
    if !is_live(services, &parent) {
        return crate::session::failure(
            "subagent/parent-unavailable",
            format!("parent session \"{parent}\" is not live"),
            json!({ "parentSessionId": parent }),
        );
    }
    let content = args
        .get("content")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    if !crate::session::has_prompt_content(&content) {
        return crate::session::bad_request(
            "prompt content must include non-whitespace text or an attachment",
        );
    }
    // Admission precedes delivery: the image parts become durable
    // references (the dsh `attachments.admitPromptContent`).
    let blocks = match crate::session::admit_content(services, &content) {
        Ok(blocks) => blocks,
        Err(refusal) => return refusal,
    };
    // The browser source stamp (the dsh `BrowserPromptSource`; the fr
    // wire form carries the same fields the session prompt composes).
    let request_id = args
        .get("requestId")
        .and_then(Value::as_str)
        .map_or_else(crate::session::mint_message_id, str::to_owned);
    let mut source = serde_json::Map::new();
    source.insert("kind".to_owned(), json!("user"));
    source.insert("rpcId".to_owned(), json!(request_id));
    if let Some(zone) = args.get("clientTimeZone").and_then(Value::as_str) {
        source.insert("clientTimeZone".to_owned(), json!(zone));
    }
    let message = json!({
        "role": "user",
        "id": crate::session::mint_message_id(),
        "content": blocks,
        "source": Value::Object(source),
    });
    // The delivery: `steer` targets the nearest step, `queue` the next
    // turn (the dsh `steerPrompt`/`queuePrompt` pair over the live
    // child agent).
    let method = if args.get("delivery").and_then(Value::as_str) == Some("steer") {
        agent::METHOD_STEER
    } else {
        agent::METHOD_FOLLOWUP
    };
    match services.call(
        agent::SERVICE_NAME,
        method,
        &json!({ "sessionId": child, "message": message }),
    ) {
        Ok(_reply) => RpcResult::value(json!({ "messageId": request_id })),
        Err(error) => delivery_refusal(&child, &error),
    }
}

/// The delivery refusal mapping (the dsh `rejectPrompt` table over the
/// `SubagentError` codes the domain carries in its `CODE: message`
/// refusal text).
fn delivery_refusal(child: &str, error: &str) -> RpcResult {
    let code = error.split(':').next().unwrap_or_default().trim();
    match code {
        "MODEL_DOES_NOT_SUPPORT_IMAGES" => crate::session::failure(
            "subagent/attachment-invalid",
            error,
            json!({ "reason": code, "childSessionId": child }),
        ),
        "NOT_RESUMABLE" => crate::session::failure(
            "subagent/not-resumable",
            "subagent cannot be resumed",
            json!({ "childSessionId": child }),
        ),
        "UNAUTHORIZED" => crate::session::failure(
            "subagent/unauthorized",
            "subagent does not belong to this parent",
            json!({ "childSessionId": child }),
        ),
        "DRAINING"
        | "ACTIVATION_CLOSING"
        | "ACTIVATION_LIMIT_REACHED"
        | "CONTINUATION_UNAVAILABLE"
        | "PERSISTENCE_UNAVAILABLE" => crate::session::failure(
            "subagent/delivery-unavailable",
            "subagent follow-up is temporarily unavailable",
            json!({ "childSessionId": child }),
        ),
        _ => crate::session::failure("gateway/internal", "subagent prompt failed", json!({})),
    }
}

/// The interrupt arm (the dsh `@Remote interruptByParent`): the durable
/// parent authority forwards to the domain; absent/idle/completed
/// targets are accepted no-ops there.
fn interrupt_by_parent(services: &dyn Services, args: &Value) -> RpcResult {
    for field in ["childSessionId", "parentSessionId"] {
        if args
            .get(field)
            .and_then(Value::as_str)
            .is_none_or(str::is_empty)
        {
            return crate::session::bad_request(format!(
                "invalid payload for subagent.interrupt: {field} must be a non-empty session id"
            ));
        }
    }
    if args.get("mode").and_then(Value::as_str) != Some("continuable") {
        return crate::session::bad_request(
            "invalid payload for subagent.interrupt: mode must be 'continuable'",
        );
    }
    let child = args
        .get("childSessionId")
        .and_then(Value::as_str)
        .unwrap_or_default();
    let parent = args
        .get("parentSessionId")
        .and_then(Value::as_str)
        .unwrap_or_default();
    match services.call(
        wire::SERVICE_NAME,
        wire::METHOD_INTERRUPT,
        &json!({
            "targetSessionId": child,
            "authority": { "kind": "user", "parentSessionId": parent },
        }),
    ) {
        Ok(_) => RpcResult::value(json!({ "accepted": true })),
        // The domain's `UNAUTHORIZED` word maps verbatim; any other
        // domain refusal is an internal fact (the dsh default arm).
        Err(error) if error.contains("UNAUTHORIZED") => crate::session::failure(
            "subagent/unauthorized",
            "subagent does not belong to this parent",
            json!({ "childSessionId": child }),
        ),
        Err(error) => crate::session::failure("gateway/internal", error, json!({})),
    }
}

/// Whether one session is live (the dsh `agents.get` probe).
fn is_live(services: &dyn Services, session_id: &str) -> bool {
    services
        .call(
            agent::SERVICE_NAME,
            agent::METHOD_LIVE,
            &json!({ "sessionId": session_id }),
        )
        .ok()
        .and_then(|reply| reply.get("live").and_then(Value::as_bool))
        .unwrap_or(false)
}
