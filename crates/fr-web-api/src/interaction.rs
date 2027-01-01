// Rust guideline compliant 2026-11-24
//! The api-session notification bridge (appendix v3 §6.1/§6.4/§11.8;
//! REQ-FR-WEB-EVENTS).
//!
//! Since the W2-d lock-order fix this module owns the notification-minting
//! half of the event bridge only:
//!
//! 1. **api-session emit**: the five `api-session/*` notifications are minted
//!    from the existing kernel events (`session/created`, `session/disposed`,
//!    `agent/status`, `agent/error`, `session/event`), never from a second
//!    session-state source, and bus-emitted (`emit` is enqueue-and-return).
//!    The gateway self-listens them and runs the broadcast itself, so no
//!    `require` edge into the gateway exists anymore.
//! 2. **forward whitelist resolution**: the live emit entries of the forwarded
//!    whitelist resolve to a `Forward` action whose delivery now lives in the
//!    gateway's own listener; this row keeps the resolver for the descriptor's
//!    listen set and the tests that pin the whitelist contract.
//!
//! The answerer forwarding (approval / user-questions waterfall + bounded
//! wait) moved to the `fr-web-answerer` artifact: an answerer must live on no
//! answer-delivery path, and both the gateway and this artifact do (the
//! gateway's `rpc-dispatch` holds its instance lock while calling
//! `webApi#rpc-call`).
//!
//! Why the bus emit and not a cross-instance require: `emit` is
//! enqueue-and-return and never waits on another instance's lock; a require
//! from here into the gateway would form `L_fw → L_gw` against the gateway's
//! own `L_gw → L_fw` dispatch edge.

use serde_json::Value;

use fr_wire::services::forwarded_events::{EventMode, lookup};

/// The three provisioning actions one bridge event resolves to.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BridgeAction {
    /// Forward this host emit to the gateway as a `broadcast-event`.
    Forward {
        /// The event name.
        event: String,
        /// The original emit arguments.
        args: Vec<Value>,
    },
    /// Mint one `api-session/*` notification from this kernel event.
    Emit {
        /// The api-session event name.
        event: String,
        /// The notification arguments (a JSON array).
        args: Vec<Value>,
    },
}

/// Resolves one listened event name + its single payload argument into a bridge
/// action, or `None` when the event is not bridged here.
///
/// Forwarded live emits become a `Forward`; the five kernel events become an
/// `Emit` of their `api-session/*` sibling; everything else is `None`.
#[must_use]
pub fn bridge_action(event: &str, payload: &Value) -> Option<BridgeAction> {
    // A kernel event that drives an `api-session/*` notification.
    if let Some(action) = api_session_notification(event, payload) {
        return Some(action);
    }
    // A forwarded emit whitelist entry that this build forwards live.
    let row = lookup(event)?;
    if row.mode != EventMode::Emit || !row.provision.is_forwarded_emit(row.mode) {
        return None;
    }
    // A forwarded `api-session/*` notification carries the same payload shape as
    // its emitter; forward the args as the emit produced them.
    Some(BridgeAction::Forward {
        event: event.to_owned(),
        args: notification_args(event, payload),
    })
}

/// The argument vector a forwarded notification carries (the dsh `emit(...args)`).
///
/// The `api-session/*` notifications are emitted as `{args:[...]}` so this bridge
/// forwards them verbatim; a kernel event payload that is a bare array is used
/// as-is.
fn notification_args(event: &str, payload: &Value) -> Vec<Value> {
    if let Some(args) = payload.get("args").and_then(Value::as_array) {
        return args.clone();
    }
    if event.starts_with("api-session/") {
        return Vec::new();
    }
    vec![payload.clone()]
}

/// Maps one kernel event to its `api-session/*` notification, per the dsh
/// `session-controller` triggers.
fn api_session_notification(event: &str, payload: &Value) -> Option<BridgeAction> {
    let session_id = payload
        .get("sessionId")
        .and_then(Value::as_str)
        .filter(|id| !id.is_empty());
    match event {
        "session/created" => {
            let summary = payload
                .get("summary")
                .cloned()
                .unwrap_or_else(|| payload.clone());
            Some(BridgeAction::Emit {
                event: "api-session/added".to_owned(),
                args: vec![summary],
            })
        }
        "session/disposed" => {
            let id = session_id?;
            Some(BridgeAction::Emit {
                event: "api-session/removed".to_owned(),
                args: vec![Value::String(id.to_owned())],
            })
        }
        "agent/status" => {
            let id = session_id?;
            let running = payload
                .get("status")
                .and_then(Value::as_str)
                .is_some_and(|status| status == "running");
            Some(BridgeAction::Emit {
                event: "api-session/status".to_owned(),
                args: vec![Value::String(id.to_owned()), Value::Bool(running)],
            })
        }
        "agent/error" => {
            let id = session_id?;
            // The kernel `agent/error` payload carries the failure under `error`
            // (`{message, code, ...}`), not a top-level `message` (the dsh
            // `errorChain` text comes from there).
            let message = payload
                .get("error")
                .and_then(|error| error.get("message"))
                .and_then(Value::as_str)
                .map_or_else(|| "agent error".to_owned(), str::to_owned);
            Some(BridgeAction::Emit {
                event: "api-session/error".to_owned(),
                args: vec![Value::String(id.to_owned()), Value::String(message)],
            })
        }
        "session/event" => {
            // Only a user-sourced message advances activity (dsh: `user/message`
            // with `source.kind === 'user'`).
            let event = payload.get("event")?;
            let is_user_message = event.get("type").and_then(Value::as_str) == Some("user/message")
                && event
                    .get("data")
                    .and_then(|data| data.get("source"))
                    .and_then(|source| source.get("kind"))
                    .and_then(Value::as_str)
                    == Some("user");
            if !is_user_message {
                return None;
            }
            let id = session_id?;
            let time = payload.get("time").and_then(Value::as_i64).unwrap_or(0);
            Some(BridgeAction::Emit {
                event: "api-session/activity".to_owned(),
                args: vec![Value::String(id.to_owned()), Value::from(time)],
            })
        }
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::{BridgeAction, bridge_action};
    use serde_json::json;

    #[test]
    fn a_live_host_event_is_forwarded_as_a_broadcast() {
        let action = bridge_action("commands/change", &json!({}));
        assert_eq!(
            action,
            Some(BridgeAction::Forward {
                event: "commands/change".to_owned(),
                args: vec![json!({})],
            })
        );
    }

    #[test]
    fn dead_source_events_are_never_listened_or_forwarded() {
        // `llm/adapters-updated` flipped to NewEmit (W3-b; fr-llm emits
        // it), so the dead list keeps only the still-dead sources.
        for dead in [
            "cordis/request-run",
            "plugin-manager/changed",
            "plugin-manager/update-state",
        ] {
            assert_eq!(bridge_action(dead, &json!({})), None, "{dead}");
        }
        // The flipped entry now forwards.
        assert_eq!(
            bridge_action("llm/adapters-updated", &json!({})),
            Some(BridgeAction::Forward {
                event: "llm/adapters-updated".to_owned(),
                args: vec![json!({})],
            })
        );
        // An excluded plugin-market event too.
        assert_eq!(bridge_action("plugin-market/changed", &json!({})), None);
        // A waterfall entry is not an emit forward.
        assert_eq!(bridge_action("approval/request", &json!({})), None);
    }

    #[test]
    fn new_forwarded_events_forward_with_dsh_argument_shapes() {
        // The two 0.4 producers carry dsh's argument vectors through the
        // `{args:[...]}` envelope: `llm/models-updated(provider)` and the
        // payload-free `web/providers-changed()`.
        assert_eq!(
            bridge_action(
                "llm/models-updated",
                &json!({ "args": ["deepseek-official"] })
            ),
            Some(BridgeAction::Forward {
                event: "llm/models-updated".to_owned(),
                args: vec![json!("deepseek-official")],
            })
        );
        assert_eq!(
            bridge_action("web/providers-changed", &json!({ "args": [] })),
            Some(BridgeAction::Forward {
                event: "web/providers-changed".to_owned(),
                args: Vec::new(),
            })
        );
    }

    #[test]
    fn session_created_emits_api_session_added() {
        let action = bridge_action(
            "session/created",
            &json!({ "sessionId": "s1", "summary": { "sessionId": "s1" } }),
        );
        assert_eq!(
            action,
            Some(BridgeAction::Emit {
                event: "api-session/added".to_owned(),
                args: vec![json!({ "sessionId": "s1" })],
            })
        );
    }

    #[test]
    fn agent_status_emits_api_session_status() {
        let action = bridge_action(
            "agent/status",
            &json!({ "sessionId": "s1", "status": "running" }),
        );
        assert_eq!(
            action,
            Some(BridgeAction::Emit {
                event: "api-session/status".to_owned(),
                args: vec![json!("s1"), json!(true)],
            })
        );
        // A non-running status reports false.
        let idle = bridge_action(
            "agent/status",
            &json!({ "sessionId": "s1", "status": "idle" }),
        );
        assert_eq!(
            idle,
            Some(BridgeAction::Emit {
                event: "api-session/status".to_owned(),
                args: vec![json!("s1"), json!(false)],
            })
        );
    }

    #[test]
    fn agent_error_emits_api_session_error_with_the_failure_message() {
        let action = bridge_action(
            "agent/error",
            &json!({
                "sessionId": "s1",
                "turn": 1,
                "step": 1,
                "error": { "message": "provider timeout", "code": "PROVIDER_TIMEOUT" },
                "seq": 9
            }),
        );
        assert_eq!(
            action,
            Some(BridgeAction::Emit {
                event: "api-session/error".to_owned(),
                args: vec![json!("s1"), json!("provider timeout")],
            })
        );
    }

    #[test]
    fn a_user_message_session_event_emits_api_session_activity() {
        let action = bridge_action(
            "session/event",
            &json!({
                "sessionId": "s1",
                "time": 42,
                "event": { "type": "user/message", "data": { "source": { "kind": "user" } } }
            }),
        );
        assert_eq!(
            action,
            Some(BridgeAction::Emit {
                event: "api-session/activity".to_owned(),
                args: vec![json!("s1"), json!(42)],
            })
        );
        // A non-user message does not advance activity.
        let other = bridge_action(
            "session/event",
            &json!({
                "sessionId": "s1",
                "event": { "type": "user/message", "data": { "source": { "kind": "agent" } } }
            }),
        );
        assert_eq!(other, None);
    }
}
