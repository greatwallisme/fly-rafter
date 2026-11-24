// Rust guideline compliant 2026-11-23
//! The forwarded-event bridge (appendix v3 §6.1/§6.4/§11.8; REQ-FR-WEB-EVENTS).
//!
//! Three responsibilities, all riding the copied vtable:
//!
//! 1. **Whitelist forward**: every live emit entry in
//!    [`fr_wire::services::forwarded_events::FORWARDED_EVENTS`] is listened for
//!    and forwarded to the gateway as a `broadcast-event` (the gateway then
//!    access-filters it per generation). Dead and excluded entries are never
//!    listened.
//! 2. **api-session emit**: the five `api-session/*` notifications are minted
//!    from the existing kernel events (`session/created`, `session/disposed`,
//!    `agent/status`, `agent/error`, `session/event`), never from a second
//!    session-state source.
//! 3. **answerer forwarding**: this artifact registers as the `approval` and
//!    `user-questions` answerer. An answerer call starts one scoped waterfall on
//!    the gateway (`start-waterfall`) and **polls** the gateway's `take-settled`
//!    queue from inside its own call until the browser answers via
//!    `$events/result` (or the budget/stop edge fires), then maps the outcome to
//!    the answerer's reply shape.
//!
//! Why poll and not a callback: a dougong per-instance lock is held across the
//! whole answerer `call`, so an inbound callback into this instance (an `emit`
//! listener) would deadlock. The gateway records settlements in a queue the
//! answerer drains with a nested `require` instead — the same pull discipline
//! the carrier already uses for `mux-poll`.

use std::io::Write as _;
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use serde_json::{Value, json};

use crate::wire_link::WireLink;
use fr_wire::services::forwarded_events::{EventMode, lookup};

/// Method selector: one approval answerer call (`webApi` service).
pub const METHOD_APPROVAL_ANSWER: u32 = 9;
/// Method selector: one question answerer call (`webApi` service).
pub const METHOD_QUESTION_ANSWER: u32 = 10;

/// The approval waterfall event name.
pub const EVENT_APPROVAL_REQUEST: &str = "approval/request";
/// The question waterfall event name.
pub const EVENT_USER_QUESTIONS_REQUEST: &str = "user-questions/request";

/// The answerer wait slice (poll cadence while a waterfall is pending).
pub const WAIT_SLICE: Duration = Duration::from_millis(200);
/// The answerer wait ceiling (a pending browser answer that never comes).
pub const MAX_WAIT: Duration = Duration::from_secs(600);

/// The approval `delegate` reply word (fail-closed: the ask continues down the
/// answerer chain).
pub const APPROVAL_DELEGATE: &str = "delegate";

/// The mutable wait budget behind one mutex (injectable for tests; the poison
/// recovery writes through so a shorter injected budget is never silently lost).
#[derive(Debug)]
pub struct WaitBudget(Mutex<Duration>);

impl Default for WaitBudget {
    fn default() -> Self {
        Self(Mutex::new(MAX_WAIT))
    }
}

impl WaitBudget {
    /// The current ceiling.
    #[must_use]
    pub fn get(&self) -> Duration {
        *self
            .0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    /// Overrides the ceiling (tests inject a millisecond-scale budget).
    pub fn set(&self, budget: Duration) {
        *self
            .0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = budget;
    }
}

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

/// The bridge's exit for one answerer wait (a stderr-documented reason).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WaitExit {
    /// The browser answered (a settlement was drained).
    Answered,
    /// The stop latch was set (teardown / shutdown).
    Stopped,
    /// The wait budget expired.
    Budget,
    /// No gateway is reachable (the settlement was never drained).
    Disconnected,
}

/// Starts one waterfall and polls `take-settled` until it settles.
///
/// Returns the settled outcome (`{kind,value?,error?}`) plus the exit reason. A
/// non-`Answered` exit maps the caller to a fail-closed `delegate`.
///
/// # Errors
///
/// A `start-waterfall` transport failure (no gateway) is `Disconnected`.
pub fn start_and_wait(
    link: &WireLink,
    stop: &AtomicBool,
    budget: Duration,
    event: &str,
    agent_id: &str,
    request: &Value,
) -> Result<(Option<Value>, WaitExit), WaitExit> {
    let Ok(event_id) = start_waterfall(link, event, agent_id, request) else {
        return Err(WaitExit::Disconnected);
    };
    let deadline = Instant::now() + budget;
    loop {
        if stop.load(Ordering::SeqCst) {
            return Ok((None, WaitExit::Stopped));
        }
        match drain_settled(link) {
            Some(rows) => {
                if let Some(outcome) = rows.into_iter().find(|row| {
                    row.get("eventId").and_then(Value::as_str) == Some(event_id.as_str())
                }) {
                    return Ok((outcome.get("outcome").cloned(), WaitExit::Answered));
                }
            }
            None => return Err(WaitExit::Disconnected),
        }
        if Instant::now() >= deadline {
            note_late_reply(link, &event_id);
            return Ok((None, WaitExit::Budget));
        }
        std::thread::sleep(WAIT_SLICE);
    }
}

/// On a non-answered exit, checks whether the settlement nevertheless arrived
/// just now and writes a stderr diagnostic for the discarded reply (a late
/// browser answer must never vanish silently; PRD 19.2 条 58 point 5).
fn note_late_reply(link: &WireLink, event_id: &str) {
    let Some(rows) = drain_settled(link) else {
        return;
    };
    if rows
        .iter()
        .any(|row| row.get("eventId").and_then(Value::as_str) == Some(event_id))
    {
        let _ = writeln!(
            std::io::stderr(),
            "fr-web-api: a late $events/result for {event_id} arrived after the waiter left; dropping it"
        );
    }
}

/// Starts one waterfall, returning its correlation id.
fn start_waterfall(
    link: &WireLink,
    event: &str,
    agent_id: &str,
    request: &Value,
) -> Result<String, String> {
    let payload = json!({ "event": event, "agentId": agent_id, "request": request });
    let bytes = serde_json::to_vec(&payload).map_err(|error| error.to_string())?;
    let reply = link.require(
        fr_wire::services::typert_gateway::SERVICE_NAME,
        fr_wire::services::typert_gateway::METHOD_START_WATERFALL,
        &bytes,
    )?;
    let document: Value = serde_json::from_slice(&reply).map_err(|error| error.to_string())?;
    document
        .get("eventId")
        .and_then(Value::as_str)
        .filter(|id| !id.is_empty())
        .map(str::to_owned)
        .ok_or_else(|| "start-waterfall reply carries no eventId".to_owned())
}

/// Drains the gateway's settled queue (`None` on a transport failure).
fn drain_settled(link: &WireLink) -> Option<Vec<Value>> {
    let reply = link
        .require(
            fr_wire::services::typert_gateway::SERVICE_NAME,
            fr_wire::services::typert_gateway::METHOD_TAKE_SETTLED,
            b"{}",
        )
        .ok()?;
    let document: Value = serde_json::from_slice(&reply).ok()?;
    document.get("settled").and_then(Value::as_array).cloned()
}

/// Maps one settled outcome to the approval answerer reply (`{answer: word}`).
#[must_use]
pub fn approval_reply(outcome: Option<&Value>) -> Value {
    let word = outcome
        .and_then(|outcome| outcome.get("value"))
        .and_then(|value| value.get("answer"))
        .and_then(Value::as_str)
        .filter(|word| !word.is_empty())
        .unwrap_or(APPROVAL_DELEGATE);
    json!({ "answer": word })
}

/// Maps one settled outcome to the question answerer reply (`{answers:[...]}`).
///
/// A `result` carrying an `answers` array claims; anything else (a `next`, a
/// rejection, a cancellation, an absent outcome) delegates.
#[must_use]
pub fn question_reply(outcome: Option<&Value>) -> Value {
    if let Some(answers) = outcome
        .and_then(|outcome| outcome.get("value"))
        .and_then(|value| value.get("answers"))
        .and_then(Value::as_array)
    {
        return json!({ "answers": answers });
    }
    json!({ "delegate": true })
}

/// Writes one stderr diagnostic for a non-answered wait exit (the operator must
/// be able to tell a legitimate delegate from a stuck bridge).
pub fn report_wait_exit(what: &str, exit: WaitExit) {
    let reason = match exit {
        WaitExit::Answered => return,
        WaitExit::Stopped => "stop",
        WaitExit::Budget => "budget",
        WaitExit::Disconnected => "disconnect",
    };
    let _ = writeln!(
        std::io::stderr(),
        "fr-web-api: the {what} answerer left the wait without a reply ({reason}); delegating"
    );
}

#[cfg(test)]
mod tests {
    use super::{BridgeAction, WaitExit, approval_reply, bridge_action, question_reply};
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
        for dead in [
            "cordis/request-run",
            "plugin-manager/changed",
            "llm/adapters-updated",
        ] {
            assert_eq!(bridge_action(dead, &json!({})), None, "{dead}");
        }
        // An excluded plugin-market event too.
        assert_eq!(bridge_action("plugin-market/changed", &json!({})), None);
        // A waterfall entry is not an emit forward.
        assert_eq!(bridge_action("approval/request", &json!({})), None);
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

    #[test]
    fn approval_reply_reads_the_answer_word_or_delegates() {
        assert_eq!(
            approval_reply(Some(
                &json!({ "kind": "result", "value": { "answer": "allowed-once" } })
            )),
            json!({ "answer": "allowed-once" })
        );
        // A `next`, a null outcome, or an answer-less result delegates.
        assert_eq!(
            approval_reply(Some(&json!({ "kind": "next" }))),
            json!({ "answer": "delegate" })
        );
        assert_eq!(approval_reply(None), json!({ "answer": "delegate" }));
    }

    #[test]
    fn question_reply_claims_answers_or_delegates() {
        assert_eq!(
            question_reply(Some(
                &json!({ "kind": "result", "value": { "answers": [{"q": 0}] } })
            )),
            json!({ "answers": [{"q": 0}] })
        );
        assert_eq!(
            question_reply(Some(&json!({ "kind": "next" }))),
            json!({ "delegate": true })
        );
        assert_eq!(question_reply(None), json!({ "delegate": true }));
    }

    #[test]
    fn wait_exit_answered_is_not_reported() {
        // The reporting helper is silent on the answered exit (a smoke test of the
        // match arms; the stderr text itself is not asserted).
        super::report_wait_exit("approval", WaitExit::Answered);
    }
}
