// Rust guideline compliant 2026-11-23
//! The `$events` forwarded-event stream (appendix v3 §6.1; transcribed from dsh
//! `stream-protocol.ts` and `index.ts`'s `openRemoteEvents` /
//! `receiveRemoteEventResult`).
//!
//! An `$events` open requires the exactly-empty payload `{args:{}}` and a peer
//! whose `interactions` is `answer`; it opens a generation whose first downlink
//! frame is `{type:'ready',clientId,host:{home}}`, before any event. Downlink
//! events are `emit` (broadcast), `waterfall` (a scoped request one owner
//! generation answers) and `cancel` (a waterfall settled or abandoned). The
//! `$events/result` reply must come from the same Peer that holds the
//! generation, and its `outcome` is validated exactly: `next`, `result`
//! (optional JSON `value`), or `rejected` (a `{name,message,code?,details?}`
//! error).

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::frames::{EVENTS_OPEN_PAYLOAD, ServerFrame, has_exact_keys};

/// The interaction mode that may answer forwarded waterfalls.
pub const INTERACTIONS_ANSWER: &str = "answer";
/// The interaction mode that may not.
pub const INTERACTIONS_NONE: &str = "none";

/// The `gateway/arguments-invalid` failure code.
pub const CODE_ARGUMENTS_INVALID: &str = "gateway/arguments-invalid";
/// The `gateway/service-unavailable` failure code.
pub const CODE_SERVICE_UNAVAILABLE: &str = "gateway/service-unavailable";
/// The `gateway/interactions-forbidden` failure code.
pub const CODE_INTERACTIONS_FORBIDDEN: &str = "gateway/interactions-forbidden";
/// The `gateway/invocation-unavailable` failure code.
pub const CODE_INVOCATION_UNAVAILABLE: &str = "gateway/invocation-unavailable";

/// The stable Host facts published with every event generation.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct HostInfo {
    /// The host account home used only to abbreviate displayed paths.
    pub home: String,
}

/// The `{type:'ready',clientId,host}` opening frame.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReadyFrame {
    /// The frame tag.
    #[serde(rename = "type")]
    pub tag: String,
    /// The generation identity.
    #[serde(rename = "clientId")]
    pub client_id: String,
    /// The stable Host facts.
    pub host: HostInfo,
}

impl ReadyFrame {
    /// The ready frame for one generation.
    #[must_use]
    pub fn new(client_id: &str, home: &str) -> Self {
        Self {
            tag: "ready".to_owned(),
            client_id: client_id.to_owned(),
            host: HostInfo {
                home: home.to_owned(),
            },
        }
    }
}

/// One forwarded-event downlink (`emit` / `waterfall` / `cancel`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "lowercase")]
pub enum EventFrame {
    /// A broadcast notification.
    Emit {
        /// The Host event name.
        event: String,
        /// The event arguments.
        args: Vec<Value>,
    },
    /// A scoped waterfall delivered to owner generations.
    Waterfall {
        /// The Host event name.
        event: String,
        /// The correlation id.
        #[serde(rename = "eventId")]
        event_id: String,
        /// The Agent identity.
        #[serde(rename = "agentId")]
        agent_id: String,
        /// The wire-safe request.
        request: Value,
    },
    /// The cancellation of a pending waterfall.
    Cancel {
        /// The correlation id.
        #[serde(rename = "eventId")]
        event_id: String,
    },
}

/// One `$events/result` outcome.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Outcome {
    /// Delegate back to the Host chain.
    Next,
    /// Settle with an optional JSON value.
    Result(Option<Value>),
    /// Reject with a wire-safe error.
    Rejected(Rejection),
}

impl Outcome {
    /// Serializes this outcome to the `$events/result` `outcome` wire shape:
    /// `{kind:'next'}`, `{kind:'result',value?}`, or
    /// `{kind:'rejected',error:{name,message,code?,details?}}`. The answerer
    /// bridge (`fr-web-api`) reads this to turn a settled waterfall into an
    /// answer word (or a fail-closed delegate).
    #[must_use]
    pub fn to_wire_value(&self) -> Value {
        match self {
            Self::Next => serde_json::json!({ "kind": "next" }),
            Self::Result(None) => serde_json::json!({ "kind": "result" }),
            Self::Result(Some(value)) => serde_json::json!({ "kind": "result", "value": value }),
            Self::Rejected(rejection) => {
                let mut error = serde_json::Map::new();
                error.insert("name".to_owned(), Value::String(rejection.name.clone()));
                error.insert(
                    "message".to_owned(),
                    Value::String(rejection.message.clone()),
                );
                if let Some(code) = &rejection.code {
                    error.insert("code".to_owned(), Value::String(code.clone()));
                }
                if let Some(details) = &rejection.details {
                    error.insert("details".to_owned(), details.clone());
                }
                serde_json::json!({ "kind": "rejected", "error": Value::Object(error) })
            }
        }
    }
}

/// The settlement result of [`EventHub::receive_result`]: the cancel frames to
/// queue on every still-holding generation, plus the settled records the gateway
/// publishes on `EVENT_WATERFALL_SETTLED`.
pub type ReceiveResult = (Vec<(String, EventFrame)>, Vec<Settled>);

/// One settled waterfall: the correlation id and its outcome wire value (a
/// cancelled event reports `null`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Settled {
    /// The waterfall correlation id.
    pub event_id: String,
    /// The outcome wire value, or `null` on a pure cancellation.
    pub outcome: Value,
}

impl Settled {
    /// The `EVENT_WATERFALL_SETTLED` payload (`{eventId, outcome}`).
    #[must_use]
    pub fn to_payload(&self) -> Value {
        serde_json::json!({ "eventId": self.event_id, "outcome": self.outcome })
    }
}

/// One wire-safe rejection.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Rejection {
    /// The error name (non-empty).
    pub name: String,
    /// The error message.
    pub message: String,
    /// An optional stable code.
    pub code: Option<String>,
    /// Optional JSON details.
    pub details: Option<Value>,
}

/// One validated `$events/result` payload.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EventResult {
    /// The generation the result names.
    pub client_id: String,
    /// The waterfall correlation id.
    pub event_id: String,
    /// The outcome.
    pub outcome: Outcome,
}

/// Parses one `$events/result` payload (dsh `parseRemoteEventResult`).
///
/// # Errors
///
/// A payload with an inexact top-level key set, a non-id `clientId`/`eventId`,
/// or a malformed `outcome` fails with the `gateway/input-invalid` diagnostic.
pub fn parse_event_result(value: &Value) -> Result<EventResult, String> {
    let Some(map) = value.as_object() else {
        return Err("api gateway: invalid Remote event result".to_owned());
    };
    if !has_exact_keys(map, &["clientId", "eventId", "outcome"]) {
        return Err("api gateway: invalid Remote event result".to_owned());
    }
    let client_id = valid_id(map.get("clientId"))?;
    let event_id = valid_id(map.get("eventId"))?;
    let Some(outcome) = map.get("outcome").and_then(Value::as_object) else {
        return Err("api gateway: invalid Remote event result".to_owned());
    };
    let outcome = match outcome.get("kind").and_then(Value::as_str) {
        Some("next") if has_exact_keys(outcome, &["kind"]) => Outcome::Next,
        Some("result")
            if (has_exact_keys(outcome, &["kind"])
                || has_exact_keys(outcome, &["kind", "value"])) =>
        {
            match outcome.get("value") {
                None => Outcome::Result(None),
                Some(value) => {
                    if !is_json_value(value) {
                        return Err("api gateway: invalid Remote event result".to_owned());
                    }
                    Outcome::Result(Some(value.clone()))
                }
            }
        }
        Some("rejected") if has_exact_keys(outcome, &["kind", "error"]) => {
            let Some(error) = outcome.get("error").and_then(Value::as_object) else {
                return Err("api gateway: invalid Remote event rejection".to_owned());
            };
            Outcome::Rejected(parse_rejection(error)?)
        }
        _ => return Err("api gateway: invalid Remote event result".to_owned()),
    };
    Ok(EventResult {
        client_id,
        event_id,
        outcome,
    })
}

/// Parses one rejection (`{name,message}` plus optional `code`/`details`).
fn parse_rejection(error: &serde_json::Map<String, Value>) -> Result<Rejection, String> {
    let has_required = ["name", "message"]
        .iter()
        .all(|key| error.contains_key(*key));
    let only_known = error
        .keys()
        .all(|key| ["name", "message", "code", "details"].contains(&key.as_str()));
    if !has_required || !only_known {
        return Err("api gateway: invalid Remote event rejection".to_owned());
    }
    let name = error
        .get("name")
        .and_then(Value::as_str)
        .filter(|name| !name.is_empty())
        .ok_or_else(|| "api gateway: invalid Remote event rejection".to_owned())?;
    let message = error
        .get("message")
        .and_then(Value::as_str)
        .ok_or_else(|| "api gateway: invalid Remote event rejection".to_owned())?;
    let code = match error.get("code") {
        None => None,
        Some(Value::String(code)) => Some(code.clone()),
        Some(_) => return Err("api gateway: invalid Remote event rejection".to_owned()),
    };
    let details = match error.get("details") {
        None => None,
        Some(value) if is_json_value(value) => Some(value.clone()),
        Some(_) => return Err("api gateway: invalid Remote event rejection".to_owned()),
    };
    Ok(Rejection {
        name: name.to_owned(),
        message: message.to_owned(),
        code,
        details,
    })
}

/// A non-empty string id, or the `gateway/input-invalid` diagnostic.
fn valid_id(value: Option<&Value>) -> Result<String, String> {
    value
        .and_then(Value::as_str)
        .filter(|text| !text.is_empty())
        .map(str::to_owned)
        .ok_or_else(|| "api gateway: invalid Remote event result".to_owned())
}

/// Whether one value is a legal JSON value (always true for `serde_json`
/// values; the check exists so the boundary vocabulary matches the dsh one).
#[must_use]
pub const fn is_json_value(_value: &Value) -> bool {
    true
}

/// Whether an `$events` open payload is exactly `{args:{}}`.
#[must_use]
pub fn is_exact_events_payload(payload: &Value) -> bool {
    let Some(map) = payload.as_object() else {
        return false;
    };
    has_exact_keys(map, &["args"])
        && map
            .get("args")
            .and_then(Value::as_object)
            .is_some_and(serde_json::Map::is_empty)
}

/// One open event generation.
#[derive(Debug)]
struct Generation {
    client_id: String,
    /// The Peer identity that opened the generation (its results answer it).
    peer_id: String,
    /// The principal this generation speaks for (its own access identity for
    /// every broadcast frame; the opener's, never another stream's).
    principal: fr_wire::access::Principal,
    /// Whether this generation answers scoped waterfalls (owner only).
    answers: bool,
    /// The pending waterfalls delivered to this generation.
    pending: Vec<String>,
}

/// One pending waterfall delivery.
#[derive(Debug)]
struct PendingEvent {
    /// The wire frame every answering generation receives (replayed to a late
    /// generation so it can answer too).
    frame: EventFrame,
    /// The generations it was delivered to.
    deliveries: Vec<String>,
    /// Whether any generation already settled it.
    settled: bool,
}

/// The forwarded-event registry.
#[derive(Debug, Default)]
pub struct EventHub {
    generations: BTreeMap<String, Generation>,
    pending: BTreeMap<String, PendingEvent>,
    /// The registered Host facts (absent until an event source registers).
    host: Option<HostInfo>,
    next_id: u64,
}

/// The gate outcome for one `$events`/`$events/result` ask.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum GateError {
    /// The peer's interactions is not `answer`.
    InteractionsForbidden,
    /// The `$events/result` caller is not the owner principal.
    NotOwner,
    /// The result names a generation held by a different Peer.
    ForeignPeer,
    /// The event source is unavailable.
    ServiceUnavailable,
    /// The payload is malformed.
    ArgumentsInvalid,
    /// The result identifies no active generation / pending event.
    NoSuchTarget,
}

impl GateError {
    /// The wire failure code.
    #[must_use]
    pub const fn code(&self) -> &'static str {
        match self {
            Self::InteractionsForbidden | Self::ForeignPeer => CODE_INTERACTIONS_FORBIDDEN,
            Self::NotOwner => CODE_INVOCATION_UNAVAILABLE,
            Self::ServiceUnavailable => CODE_SERVICE_UNAVAILABLE,
            Self::ArgumentsInvalid => CODE_ARGUMENTS_INVALID,
            Self::NoSuchTarget => "gateway/invocation-unavailable",
        }
    }
}

impl EventHub {
    /// Registers the Host facts (the event source is now available).
    pub fn register_source(&mut self, home: &str) {
        self.host = Some(HostInfo {
            home: home.to_owned(),
        });
    }

    /// Whether an event source is registered.
    #[must_use]
    pub const fn has_source(&self) -> bool {
        self.host.is_some()
    }

    /// Whether an owner answering generation is open (dsh `hasLiveClient`).
    #[must_use]
    pub fn has_live_client(&self) -> bool {
        self.generations
            .values()
            .any(|generation| generation.answers)
    }

    /// Opens one `$events` generation.
    ///
    /// # Errors
    ///
    /// A non-`answer` peer, a non-empty payload, or an absent source refuses.
    pub fn open(
        &mut self,
        peer_id: &str,
        principal: &fr_wire::access::Principal,
        interactions: &str,
        payload: &Value,
    ) -> Result<(ReadyFrame, Vec<ServerFrame>), GateError> {
        if interactions != INTERACTIONS_ANSWER {
            return Err(GateError::InteractionsForbidden);
        }
        if !is_exact_events_payload(payload) {
            return Err(GateError::ArgumentsInvalid);
        }
        let Some(host) = self.host.clone() else {
            return Err(GateError::ServiceUnavailable);
        };
        self.next_id += 1;
        let client_id = format!("events-{}", self.next_id);
        let ready = ReadyFrame::new(&client_id, &host.home);
        self.generations.insert(
            client_id.clone(),
            Generation {
                client_id: client_id.clone(),
                peer_id: peer_id.to_owned(),
                principal: principal.clone(),
                // Only an owner answers scoped waterfalls; a non-owner
                // generation receives access-filtered emits only.
                answers: principal.is_owner(),
                pending: Vec::new(),
            },
        );
        // Replay every still-pending waterfall to the new answering generation
        // (dsh `deliverRemoteEvent` for each pending event).
        let mut frames = Vec::new();
        let pending_ids: Vec<String> = self.pending.keys().cloned().collect();
        for event_id in pending_ids {
            let Some(pending) = self.pending.get_mut(&event_id) else {
                continue;
            };
            pending.deliveries.push(client_id.clone());
            if let Some(generation) = self.generations.get_mut(&client_id) {
                generation.pending.push(event_id.clone());
            }
            frames.push(ServerFrame::Event {
                stream_id: client_id.clone(),
                frame: pending.frame.clone(),
            });
        }
        Ok((ready, frames))
    }

    /// Closes one generation and returns the cancel frames for its pending
    /// waterfalls that no other generation still holds.
    pub fn close(&mut self, client_id: &str) -> (Vec<EventFrame>, Vec<Settled>) {
        let Some(generation) = self.generations.remove(client_id) else {
            return (Vec::new(), Vec::new());
        };
        let mut cancels = Vec::new();
        let mut settled = Vec::new();
        for event_id in generation.pending {
            if let Some(pending) = self.pending.get_mut(&event_id) {
                pending.deliveries.retain(|holder| holder != client_id);
                if pending.deliveries.is_empty() {
                    pending.settled = true;
                    settled.push(Settled {
                        event_id: event_id.clone(),
                        outcome: Value::Null,
                    });
                    cancels.push(EventFrame::Cancel { event_id });
                }
            }
        }
        self.pending.retain(|_, pending| !pending.settled);
        (cancels, settled)
    }

    /// Snapshots every open generation's delivery identity for one broadcast:
    /// `(client_id, principal, answers)`. The caller resolves each non-owner
    /// generation's access WITHOUT the gateway lock held (a `decide` is an
    /// outbound require that must not run under this activation's lock), then
    /// hands the allowed ids back to the gateway's downlink queue.
    #[must_use]
    pub fn broadcast_targets(&self) -> Vec<(String, fr_wire::access::Principal, bool)> {
        self.generations
            .values()
            .map(|generation| {
                (
                    generation.client_id.clone(),
                    generation.principal.clone(),
                    generation.answers,
                )
            })
            .collect()
    }

    /// The generations of answer-mode owner peers.
    #[must_use]
    pub fn answering_generations(&self) -> Vec<String> {
        self.generations
            .values()
            .filter(|generation| generation.answers)
            .map(|generation| generation.client_id.clone())
            .collect()
    }

    /// Starts one scoped waterfall and returns its frame for the answering
    /// generations, plus the correlation id.
    pub fn start_waterfall(
        &mut self,
        event: &str,
        agent_id: &str,
        request: &Value,
    ) -> (String, EventFrame, Vec<String>) {
        self.next_id += 1;
        let event_id = format!("event-{}", self.next_id);
        let generations = self.answering_generations();
        let frame = EventFrame::Waterfall {
            event: event.to_owned(),
            event_id: event_id.clone(),
            agent_id: agent_id.to_owned(),
            request: request.clone(),
        };
        self.pending.insert(
            event_id.clone(),
            PendingEvent {
                frame: frame.clone(),
                deliveries: generations.clone(),
                settled: false,
            },
        );
        for client_id in &generations {
            if let Some(generation) = self.generations.get_mut(client_id) {
                generation.pending.push(event_id.clone());
            }
        }
        (event_id, frame, generations)
    }

    /// Receives one validated `$events/result` for one generation.
    ///
    /// Returns the cancel frames every OTHER generation still holding the
    /// waterfall must receive: a `result`/`rejected` settles the whole event at
    /// once (the pending entry is removed and every other holder is cancelled),
    /// while a `next` only delegates the caller — if no other holder remains the
    /// event settles and the caller's own generation is cancelled; otherwise
    /// nothing is answered yet.
    ///
    /// # Errors
    ///
    /// A non-`answer` peer, a non-owner result caller, a foreign peer, or an
    /// unknown generation/event refuses.
    pub fn receive_result(
        &mut self,
        caller_peer: &str,
        interactions: &str,
        is_owner: bool,
        result: &EventResult,
    ) -> Result<ReceiveResult, GateError> {
        if interactions != INTERACTIONS_ANSWER {
            return Err(GateError::InteractionsForbidden);
        }
        if !is_owner {
            return Err(GateError::NotOwner);
        }
        let Some(generation) = self.generations.get(&result.client_id) else {
            return Err(GateError::NoSuchTarget);
        };
        if generation.peer_id != caller_peer {
            return Err(GateError::ForeignPeer);
        }
        let Some(pending) = self.pending.get_mut(&result.event_id) else {
            return Err(GateError::NoSuchTarget);
        };
        if !pending.deliveries.contains(&result.client_id) {
            return Err(GateError::NoSuchTarget);
        }
        // The caller's own generation stops tracking the event either way.
        if let Some(generation) = self.generations.get_mut(&result.client_id) {
            generation
                .pending
                .retain(|event_id| event_id != &result.event_id);
        }
        let settles_now = match &result.outcome {
            Outcome::Next => {
                pending
                    .deliveries
                    .retain(|holder| holder != &result.client_id);
                pending.deliveries.is_empty()
            }
            Outcome::Result(_) | Outcome::Rejected(_) => true,
        };
        if !settles_now {
            return Ok((Vec::new(), Vec::new()));
        }
        let settled = vec![Settled {
            event_id: result.event_id.clone(),
            outcome: result.outcome.to_wire_value(),
        }];
        // The event settles: every generation still holding it (every other
        // delivery, plus the caller's own generation) receives the cancel frame.
        let mut holders: Vec<String> = pending.deliveries.clone();
        holders.push(result.client_id.clone());
        pending.settled = true;
        self.pending.retain(|_, pending| !pending.settled);
        let cancel = EventFrame::Cancel {
            event_id: result.event_id.clone(),
        };
        let mut frames = Vec::new();
        for holder in holders {
            if let Some(generation) = self.generations.get_mut(&holder) {
                generation
                    .pending
                    .retain(|event_id| event_id != &result.event_id);
            }
            frames.push((holder, cancel.clone()));
        }
        Ok((frames, settled))
    }

    /// Number of pending waterfall deliveries (test/diagnostic read).
    #[must_use]
    pub fn pending_count(&self) -> usize {
        self.pending.len()
    }
}

/// The exactly-empty `$events` payload text (the wire constant).
#[must_use]
pub const fn events_open_payload_text() -> &'static str {
    EVENTS_OPEN_PAYLOAD
}

#[cfg(test)]
mod tests {
    use super::{
        EventFrame, EventHub, EventResult, GateError, Outcome, Rejection, is_exact_events_payload,
        parse_event_result,
    };
    use fr_wire::access::Principal;
    use serde_json::json;

    #[test]
    fn ready_frame_precedes_every_event() {
        let mut hub = EventHub::default();
        hub.register_source("/home/user");
        let (ready, frames) = hub
            .open(
                "peer-a",
                &Principal::owner(),
                "answer",
                &json!({"args": {}}),
            )
            .expect("open");
        assert_eq!(ready.tag, "ready");
        assert_ne!(ready.client_id.len(), 0);
        assert_eq!(ready.host.home, "/home/user");
        assert_eq!(frames.len(), 0, "no event before ready");
    }

    #[test]
    fn payload_and_source_gates_refuse() {
        let mut hub = EventHub::default();
        hub.register_source("/h");
        assert_eq!(
            hub.open(
                "p",
                &Principal::owner(),
                "answer",
                &json!({"args": {"x": 1}})
            ),
            Err(GateError::ArgumentsInvalid)
        );
        assert_eq!(
            hub.open("p", &Principal::owner(), "answer", &json!({})),
            Err(GateError::ArgumentsInvalid)
        );
        let mut empty = EventHub::default();
        assert_eq!(
            empty.open("p", &Principal::owner(), "answer", &json!({"args": {}})),
            Err(GateError::ServiceUnavailable)
        );
    }

    #[test]
    fn interactions_and_owner_gates() {
        let mut hub = EventHub::default();
        hub.register_source("/h");
        assert_eq!(
            hub.open("p", &Principal::owner(), "none", &json!({"args": {}})),
            Err(GateError::InteractionsForbidden)
        );
        let result = EventResult {
            client_id: "events-1".to_owned(),
            event_id: "event-1".to_owned(),
            outcome: Outcome::Next,
        };
        // A non-owner `$events/result` caller is refused before any lookup.
        assert_eq!(
            hub.receive_result("p", "answer", false, &result),
            Err(GateError::NotOwner)
        );
        assert_eq!(
            hub.receive_result("p", "none", true, &result),
            Err(GateError::InteractionsForbidden)
        );
    }

    #[test]
    fn waterfall_result_must_come_from_the_same_peer() {
        let mut hub = EventHub::default();
        hub.register_source("/h");
        hub.open(
            "peer-a",
            &Principal::owner(),
            "answer",
            &json!({"args": {}}),
        )
        .expect("open A");
        hub.open(
            "peer-b",
            &Principal::owner(),
            "answer",
            &json!({"args": {}}),
        )
        .expect("open B");
        let (event_id, frame, _holders) =
            hub.start_waterfall("approval/request", "agent-1", &json!({}));
        assert!(matches!(frame, EventFrame::Waterfall { .. }));
        let result = EventResult {
            client_id: "events-1".to_owned(),
            event_id,
            outcome: Outcome::Result(Some(json!("ok"))),
        };
        // Peer B (a different generation's peer) submitting for peer A's
        // generation is refused.
        assert_eq!(
            hub.receive_result("peer-b", "answer", true, &result),
            Err(GateError::ForeignPeer)
        );
        assert_eq!(hub.pending_count(), 1, "the pending event stays");
    }

    #[test]
    fn next_leaves_pending_until_every_delivery_delegates() {
        let mut hub = EventHub::default();
        hub.register_source("/h");
        hub.open(
            "peer-a",
            &Principal::owner(),
            "answer",
            &json!({"args": {}}),
        )
        .expect("open A");
        hub.open(
            "peer-a",
            &Principal::owner(),
            "answer",
            &json!({"args": {}}),
        )
        .expect("open A2");
        let (event_id, _, _holders) = hub.start_waterfall("approval/request", "a", &json!({}));
        let first = EventResult {
            client_id: "events-1".to_owned(),
            event_id: event_id.clone(),
            outcome: Outcome::Next,
        };
        // The first `next` leaves the second delivery pending: no cancel frame.
        assert_eq!(
            hub.receive_result("peer-a", "answer", true, &first),
            Ok((Vec::new(), Vec::new()))
        );
        let second = EventResult {
            client_id: "events-2".to_owned(),
            event_id,
            outcome: Outcome::Next,
        };
        // The last `next` settles it: the caller's own generation is cancelled.
        assert!(matches!(
            hub.receive_result("peer-a", "answer", true, &second),
            Ok((frames, _)) if frames.iter().any(|(_, f)| matches!(f, EventFrame::Cancel { .. }))
        ));
        assert_eq!(hub.pending_count(), 0);
    }

    #[test]
    fn a_settled_reject_answers_a_cancel() {
        let mut hub = EventHub::default();
        hub.register_source("/h");
        hub.open(
            "peer-a",
            &Principal::owner(),
            "answer",
            &json!({"args": {}}),
        )
        .expect("open");
        let (event_id, _, _holders) = hub.start_waterfall("approval/request", "a", &json!({}));
        let result = EventResult {
            client_id: "events-1".to_owned(),
            event_id,
            outcome: Outcome::Rejected(Rejection {
                name: "Error".to_owned(),
                message: "no".to_owned(),
                code: None,
                details: None,
            }),
        };
        assert!(matches!(
            hub.receive_result("peer-a", "answer", true, &result),
            Ok((frames, _)) if frames.iter().any(|(_, f)| matches!(f, EventFrame::Cancel { .. }))
        ));
    }

    #[test]
    fn a_result_cancels_every_other_holder() {
        // Two owner generations hold the same waterfall; one answers with a
        // result. Both the answering generation and the other holder receive the
        // cancel frame, and the pending entry settles at once (dsh
        // `finishRemoteEvent` pushes the cancel to every delivery).
        let mut hub = EventHub::default();
        hub.register_source("/h");
        hub.open(
            "peer-a",
            &Principal::owner(),
            "answer",
            &json!({"args": {}}),
        )
        .expect("open A");
        hub.open(
            "peer-a",
            &Principal::owner(),
            "answer",
            &json!({"args": {}}),
        )
        .expect("open A2");
        let (event_id, _, _holders) = hub.start_waterfall("approval/request", "a", &json!({}));
        let result = EventResult {
            client_id: "events-1".to_owned(),
            event_id,
            outcome: Outcome::Result(Some(json!("ok"))),
        };
        let (frames, _settled) = hub
            .receive_result("peer-a", "answer", true, &result)
            .expect("result accepted");
        let holders: Vec<&str> = frames.iter().map(|(holder, _)| holder.as_str()).collect();
        assert!(
            holders.contains(&"events-1"),
            "caller cancelled: {holders:?}"
        );
        assert!(
            holders.contains(&"events-2"),
            "other holder cancelled: {holders:?}"
        );
        assert_eq!(hub.pending_count(), 0, "settled at once");
    }

    #[test]
    fn exact_events_payload_matches_the_wire_constant() {
        assert!(is_exact_events_payload(&json!({"args": {}})));
        assert!(!is_exact_events_payload(&json!({"args": {"x": 1}})));
        assert!(!is_exact_events_payload(&json!({"args": null})));
        assert!(!is_exact_events_payload(&json!({"args": {}, "x": 1})));
    }

    #[test]
    fn outcome_shapes_validate_exactly() {
        for payload in [
            json!({"clientId": "c1", "eventId": "e1", "outcome": {"kind": "next"}}),
            json!({"clientId": "c1", "eventId": "e1", "outcome": {"kind": "result"}}),
            json!({"clientId": "c1", "eventId": "e1", "outcome": {"kind": "result", "value": 1}}),
            json!({"clientId": "c1", "eventId": "e1", "outcome": {"kind": "rejected", "error": {"name": "E", "message": "m"}}}),
        ] {
            assert!(parse_event_result(&payload).is_ok(), "{payload}");
        }
        for payload in [
            json!({"clientId": "c1", "eventId": "e1", "outcome": {"kind": "rejected", "error": {"name": "", "message": "m"}}}),
            json!({"clientId": "c1", "eventId": "e1", "outcome": {"kind": "bogus"}}),
            json!({"eventId": "e1", "outcome": {"kind": "next"}}),
            json!({"clientId": "c1", "eventId": "e1", "outcome": {"kind": "next", "x": 1}}),
            json!({"clientId": "c1", "eventId": "e1", "outcome": {"kind": "rejected", "error": {"name": "E", "message": "m", "extra": 1}}}),
        ] {
            assert!(parse_event_result(&payload).is_err(), "{payload}");
        }
    }

    #[test]
    fn closing_a_generation_cancels_its_orphaned_waterfalls() {
        let mut hub = EventHub::default();
        hub.register_source("/h");
        hub.open(
            "peer-a",
            &Principal::owner(),
            "answer",
            &json!({"args": {}}),
        )
        .expect("open");
        hub.start_waterfall("approval/request", "a", &json!({}));
        let (cancels, _settled) = hub.close("events-1");
        assert_eq!(cancels.len(), 1);
        assert_eq!(hub.pending_count(), 0);
    }

    #[test]
    fn has_live_client_counts_answering_generations() {
        let mut hub = EventHub::default();
        hub.register_source("/h");
        assert!(!hub.has_live_client());
        hub.open(
            "peer-a",
            &Principal::owner(),
            "answer",
            &json!({"args": {}}),
        )
        .expect("open");
        assert!(hub.has_live_client());
        hub.close("events-1");
        assert!(!hub.has_live_client());
    }
}
