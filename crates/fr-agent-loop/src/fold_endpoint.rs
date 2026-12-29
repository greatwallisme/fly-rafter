// Rust guideline compliant 2026-11-12
//! The activation-level projection fold endpoints (`turnBoundary`,
//! `inbox`, and `modelSelection`).
//!
//! The pure cold-log faces the session-projections relay calls back
//! (dsh agent-loop/index.ts:378-380 registers the same pair). Each
//! registration carries its own endpoint because the relay's fold
//! request (`{header, inheritedEventCount, events, seed, fromSeq}` →
//! `{"state": …}`) names no key and a first cold read carries no seed,
//! so one shared endpoint could not route between the folds.
//! `seed`/`fromSeq` tail-fold semantics mirror the presets precedent:
//! a present seed replaces `init` and rows at or below `fromSeq` are
//! already folded into it. No outbound requires inside (the
//! `FoldEndpoint` contract).
//!
//! The registration rows point the relay at `fr-session-folds` (the
//! zero-outbound pure-endpoint activation), not at this activation's
//! stateful `agent` service: a checkpoint fold waiting on the agent
//! activation lock wedged when that lock was held across child realm
//! disposal's thread join (the cross-instance wait graph cannot see
//! thread joins, so the lock ring hung instead of returning
//! `reentrancy_cycle`).

#![forbid(unsafe_code)]

use serde_json::{Value, json};

use crate::inbox::{self, InboxState};
use crate::loop_inbox::EVENT_INBOX_SPLICED;
use crate::model_selection;
use crate::turn_boundary::{self, TurnBoundaryState};

/// The registration rows the setup face posts to the relay
/// (`{key, stateVersion, fold, view?}`); each endpoint targets the
/// pure `session-folds` activation at its method selector.
///
/// `inbox` declares dsh's `view: state => state`; `turnBoundary` declares
/// no wire at all (dsh `turnBoundaryProjectionDefinition` has no `wire`
/// field), so it registers without a view endpoint and no delivery edge
/// serves it. `modelSelection` declares the dsh `{lastUsed, next}` view.
#[must_use]
pub fn registrations() -> Vec<Value> {
    use fr_wire::services::session_folds;
    [
        (
            turn_boundary::PROJECTION_KEY,
            turn_boundary::STATE_VERSION,
            session_folds::METHOD_AGENT_TURN_BOUNDARY_FOLD,
            None,
        ),
        (
            inbox::PROJECTION_KEY,
            inbox::STATE_VERSION,
            session_folds::METHOD_AGENT_INBOX_FOLD,
            Some(session_folds::METHOD_AGENT_INBOX_VIEW),
        ),
        (
            model_selection::PROJECTION_KEY,
            model_selection::STATE_VERSION,
            session_folds::METHOD_AGENT_MODEL_SELECTION_FOLD,
            Some(session_folds::METHOD_AGENT_MODEL_SELECTION_VIEW),
        ),
        (
            fr_system_prompt::admission::PROJECTION_KEY,
            fr_system_prompt::admission::STATE_VERSION,
            session_folds::METHOD_AGENT_SYSTEM_SECTIONS_FOLD,
            None,
        ),
    ]
    .into_iter()
    .map(|(key, version, method, view)| {
        let mut row = json!({
            "key": key,
            "stateVersion": version,
            "fold": { "service": session_folds::SERVICE_NAME, "method": method },
        });
        if let Some(view) = view {
            row["view"] = json!({
                "service": session_folds::SERVICE_NAME,
                "method": view,
            });
        }
        let event_types = match key {
            turn_boundary::PROJECTION_KEY => {
                json!(["turn/start", "turn/end", "step/start", "step/end"])
            }
            inbox::PROJECTION_KEY => json!([EVENT_INBOX_SPLICED]),
            fr_system_prompt::admission::PROJECTION_KEY => {
                json!(["system/message", "compaction/summary"])
            }
            _ => json!(["model/selection", "request/header"]),
        };
        row["eventTypes"] = event_types;
        row
    })
    .collect()
}

/// Serves one view call (`inbox`'s `view: state => state`, and
/// `modelSelection`'s `{lastUsed, next}` projection over the same input).
///
/// # Errors
///
/// The payload decode refusal when the request carries no object, or a
/// model-selection state the decoder refuses.
pub fn serve_model_selection_view(payload: &[u8]) -> Result<Vec<u8>, String> {
    let request: Value = serde_json::from_slice(payload)
        .map_err(|error| format!("view payload must be JSON: {error}"))?;
    let Some(state) = request.get("state").filter(|value| !value.is_null()) else {
        return serde_json::to_vec(&json!({}))
            .map_err(|error| format!("view reply encode failed: {error}"));
    };
    let decoded = model_selection::decode_state(state)?;
    let reply = json!({ "value": model_selection::view(&decoded) });
    serde_json::to_vec(&reply).map_err(|error| format!("view reply encode failed: {error}"))
}

/// Serves one view call (the `inbox` unit's `view: state => state`).
///
/// # Errors
///
/// The payload decode refusal when the request carries no object.
pub fn serve_view(payload: &[u8]) -> Result<Vec<u8>, String> {
    let request: Value = serde_json::from_slice(payload)
        .map_err(|error| format!("view payload must be JSON: {error}"))?;
    // A request without a state declines the row (no `value` key), matching
    // every other owner endpoint: the relay omits the key instead of failing
    // the whole read.
    let Some(state) = request.get("state").cloned() else {
        return serde_json::to_vec(&json!({}))
            .map_err(|error| format!("view reply encode failed: {error}"));
    };
    let reply = json!({ "value": state });
    serde_json::to_vec(&reply).map_err(|error| format!("view reply encode failed: {error}"))
}

/// Serves one fold call on the legacy `agent` method selectors (kept for
/// the owner-side service face and its tests).
///
/// # Errors
///
/// The unknown-method refusal, the payload decode refusal, or a
/// rejected persisted splice (the dsh verbatim `invalid persisted
/// inbox splice at session seq N` text).
pub fn serve(method: u32, payload: &[u8]) -> Result<Vec<u8>, String> {
    let kind = match method {
        crate::agent_service::METHOD_FOLD => FoldKind::TurnBoundary,
        crate::agent_service::METHOD_FOLD_INBOX => FoldKind::Inbox,
        model_selection::METHOD_FOLD_MODEL_SELECTION => FoldKind::ModelSelection,
        other => return Err(format!("unknown fold method {other}")),
    };
    serve_kind(kind, payload)
}

/// Serves the `turnBoundary` fold endpoint (`session-folds` method).
///
/// # Errors
///
/// The payload decode refusal or a malformed persisted row.
pub fn serve_turn_boundary(payload: &[u8]) -> Result<Vec<u8>, String> {
    serve_kind(FoldKind::TurnBoundary, payload)
}

/// Serves the `inbox` fold endpoint (`session-folds` method).
///
/// # Errors
///
/// The payload decode refusal or a rejected persisted splice.
pub fn serve_inbox(payload: &[u8]) -> Result<Vec<u8>, String> {
    serve_kind(FoldKind::Inbox, payload)
}

/// Serves the `modelSelection` fold endpoint (`session-folds` method).
///
/// # Errors
///
/// The payload decode refusal or the model-selection state decode refusal.
pub fn serve_model_selection(payload: &[u8]) -> Result<Vec<u8>, String> {
    serve_kind(FoldKind::ModelSelection, payload)
}

/// Serves the `systemSections` fold endpoint (`session-folds` method): the
/// committed system-prompt section state (dsh `sectionAdmissionsDefinition`).
///
/// # Errors
///
/// The payload decode refusal or a malformed seed/row.
pub fn serve_system_sections(payload: &[u8]) -> Result<Vec<u8>, String> {
    let request: Value = serde_json::from_slice(payload)
        .map_err(|error| format!("fold payload must be JSON: {error}"))?;
    let events = request
        .get("events")
        .and_then(Value::as_array)
        .ok_or_else(|| "fold payload requires an events array".to_owned())?;
    let seed = request.get("seed").filter(|value| !value.is_null());
    let from_seq = request.get("fromSeq").and_then(Value::as_i64);
    let mut state: fr_system_prompt::admission::SectionAdmissions = seed
        .map(|value| {
            serde_json::from_value(value.clone())
                .map_err(|error| format!("systemSections seed decode: {error}"))
        })
        .transpose()?
        .unwrap_or_default();
    for row in events {
        let event = decode_row(row)?;
        if skip_row(event.seq.get(), from_seq) {
            continue;
        }
        state = fr_system_prompt::admission::apply(&state, &event);
    }
    let reply = json!({ "state": state });
    serde_json::to_vec(&reply).map_err(|error| format!("fold reply encode: {error}"))
}

fn serve_kind(kind: FoldKind, payload: &[u8]) -> Result<Vec<u8>, String> {
    let request: Value = serde_json::from_slice(payload)
        .map_err(|error| format!("fold payload must be JSON: {error}"))?;
    let events = request
        .get("events")
        .and_then(Value::as_array)
        .ok_or_else(|| "fold payload requires an events array".to_owned())?;
    let seed = request.get("seed").filter(|value| !value.is_null());
    let from_seq = request.get("fromSeq").and_then(Value::as_i64);
    let state = match kind {
        FoldKind::TurnBoundary => fold_turn_boundary_rows(seed, from_seq, events)?,
        FoldKind::Inbox => fold_inbox_rows(seed, from_seq, events)?,
        FoldKind::ModelSelection => fold_model_selection_rows(seed, from_seq, events)?,
    };
    let reply = json!({ "state": state });
    serde_json::to_vec(&reply).map_err(|error| format!("fold reply encode: {error}"))
}

/// The three activation-level projection units this crate folds.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum FoldKind {
    /// `turnBoundary` (the turn boundary fold).
    TurnBoundary,
    /// `inbox` (the durable inbox splice fold).
    Inbox,
    /// `modelSelection` (the durable model-selection fold).
    ModelSelection,
}

fn fold_model_selection_rows(
    seed: Option<&Value>,
    from_seq: Option<i64>,
    events: &[Value],
) -> Result<Value, String> {
    let mut state: model_selection::ModelSelectionState = seed
        .map(model_selection::decode_state)
        .transpose()?
        .unwrap_or_default();
    for row in events {
        let event = decode_row(row)?;
        if skip_row(event.seq.get(), from_seq) {
            continue;
        }
        let data = match &event.data {
            fr_wire::event::SessionEventData::Unknown(unknown) => {
                Value::Object(unknown.data.clone())
            }
            fr_wire::event::SessionEventData::RequestHeader(header) => serde_json::to_value(header)
                .map_err(|error| format!("modelSelection fold row encode: {error}"))?,
            _ => continue,
        };
        state = model_selection::apply(&state, event.event_type(), &data);
    }
    Ok(model_selection::encode_state(&state))
}

fn fold_turn_boundary_rows(
    seed: Option<&Value>,
    from_seq: Option<i64>,
    events: &[Value],
) -> Result<Value, String> {
    let mut state: TurnBoundaryState = seed
        .map(|value| {
            serde_json::from_value(value.clone())
                .map_err(|error| format!("turnBoundary seed decode: {error}"))
        })
        .transpose()?
        .unwrap_or_else(turn_boundary::init);
    for row in events {
        let event = decode_row(row)?;
        if skip_row(event.seq.get(), from_seq) {
            continue;
        }
        state = turn_boundary::fold_turn_boundary(state, &event);
    }
    serde_json::to_value(state).map_err(|error| format!("turnBoundary state encode: {error}"))
}

fn fold_inbox_rows(
    seed: Option<&Value>,
    from_seq: Option<i64>,
    events: &[Value],
) -> Result<Value, String> {
    let mut state: InboxState = seed.map(decode_inbox_seed).transpose()?.unwrap_or_default();
    for row in events {
        let event = decode_row(row)?;
        if skip_row(event.seq.get(), from_seq) {
            continue;
        }
        if event.event_type() != EVENT_INBOX_SPLICED {
            continue;
        }
        let splice = crate::loop_inbox::committed_splice(&event)?;
        state = inbox::fold_inbox(&state, event.seq.get(), &splice)
            .map_err(|error| error.to_string())?;
    }
    Ok(json!({
        "next-turn": state.next_turn,
        "next-step": state.next_step,
    }))
}

fn skip_row(seq: u64, from_seq: Option<i64>) -> bool {
    from_seq.is_some_and(|from| i64::try_from(seq).is_ok_and(|seq| seq <= from))
}

fn decode_row(row: &Value) -> Result<fr_wire::event::SessionEvent, String> {
    serde_json::from_value(row.clone()).map_err(|error| format!("fold row decode: {error}"))
}

fn decode_inbox_seed(seed: &Value) -> Result<InboxState, String> {
    let empty: Vec<Value> = Vec::new();
    Ok(InboxState {
        next_turn: decode_messages(
            seed.get("next-turn")
                .and_then(Value::as_array)
                .unwrap_or(&empty),
        )?,
        next_step: decode_messages(
            seed.get("next-step")
                .and_then(Value::as_array)
                .unwrap_or(&empty),
        )?,
    })
}

fn decode_messages(rows: &[Value]) -> Result<Vec<fr_wire::message::Message>, String> {
    rows.iter()
        .map(|row| {
            serde_json::from_value(row.clone())
                .map_err(|error| format!("inbox seed decode: {error}"))
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::{registrations, serve, serve_model_selection_view};
    use crate::agent_service::{METHOD_FOLD, METHOD_FOLD_INBOX};
    use crate::inbox;
    use crate::loop_inbox::EVENT_INBOX_SPLICED;
    use crate::turn_boundary;
    use fr_wire::content::RawObject;
    use fr_wire::event::{
        SessionEvent, SessionEventData, TurnEndData, TurnEndReason, TurnEndReasonKind,
        TurnStartData, UnknownEventData,
    };
    use fr_wire::ids::SessionSeq;
    use serde_json::{Value, json};

    fn seq(value: u64) -> SessionSeq {
        SessionSeq::new(value).expect("test seqs fit")
    }

    fn turn_start_row(n: u64, turn: u64, time: i64) -> Value {
        serde_json::to_value(SessionEvent {
            seq: seq(n),
            time,
            data: SessionEventData::TurnStart(TurnStartData {
                turn,
                extra: RawObject::new(),
            }),
            ignorable: None,
            surface_op: None,
            source_event_seqs: None,
        })
        .expect("turn/start serializes")
    }

    fn turn_end_row(n: u64, turn: u64, time: i64) -> Value {
        serde_json::to_value(SessionEvent {
            seq: seq(n),
            time,
            data: SessionEventData::TurnEnd(TurnEndData {
                turn,
                reason: TurnEndReason::Known(TurnEndReasonKind::Completed),
                extra: RawObject::new(),
            }),
            ignorable: None,
            surface_op: None,
            source_event_seqs: None,
        })
        .expect("turn/end serializes")
    }

    fn spliced_row(n: u64, time: i64, target: &str, text: &str) -> Value {
        let data = json!({
            "target": target,
            "start": 0,
            "inserted": [
                {"id": format!("m-{n}"), "role": "user",
                 "content": [{"type": "text", "text": text}],
                 "source": {"kind": "user"}}
            ],
        });
        serde_json::to_value(SessionEvent {
            seq: seq(n),
            time,
            data: SessionEventData::Unknown(UnknownEventData {
                type_name: EVENT_INBOX_SPLICED.to_owned(),
                data: data.as_object().expect("object").clone(),
            }),
            ignorable: None,
            surface_op: None,
            source_event_seqs: None,
        })
        .expect("spliced row serializes")
    }

    fn fold_request(rows: &[Value], seed: &Value, from_seq: &Value) -> Value {
        json!({
            "header": {},
            "inheritedEventCount": 0,
            "events": rows,
            "seed": seed,
            "fromSeq": from_seq,
        })
    }

    #[test]
    fn registrations_carry_each_owns_endpoint() {
        use fr_wire::services::session_folds;
        let rows = registrations();
        assert_eq!(rows.len(), 4);
        assert_eq!(rows[0]["key"], json!(turn_boundary::PROJECTION_KEY));
        assert_eq!(rows[0]["stateVersion"], json!(turn_boundary::STATE_VERSION));
        assert_eq!(
            rows[0]["fold"],
            json!({
                "service": session_folds::SERVICE_NAME,
                "method": session_folds::METHOD_AGENT_TURN_BOUNDARY_FOLD,
            })
        );
        assert!(
            rows[0].get("view").is_none(),
            "turnBoundary declares no wire"
        );
        assert_eq!(rows[1]["key"], json!(inbox::PROJECTION_KEY));
        assert_eq!(rows[1]["stateVersion"], json!(inbox::STATE_VERSION));
        assert_eq!(
            rows[1]["fold"],
            json!({
                "service": session_folds::SERVICE_NAME,
                "method": session_folds::METHOD_AGENT_INBOX_FOLD,
            })
        );
        assert_eq!(
            rows[1]["view"],
            json!({
                "service": session_folds::SERVICE_NAME,
                "method": session_folds::METHOD_AGENT_INBOX_VIEW,
            })
        );
        assert_eq!(
            rows[2]["key"],
            json!(crate::model_selection::PROJECTION_KEY)
        );
        assert_eq!(
            rows[2]["stateVersion"],
            json!(crate::model_selection::STATE_VERSION)
        );
        assert_eq!(
            rows[2]["fold"],
            json!({
                "service": session_folds::SERVICE_NAME,
                "method": session_folds::METHOD_AGENT_MODEL_SELECTION_FOLD,
            })
        );
        assert_eq!(
            rows[2]["view"],
            json!({
                "service": session_folds::SERVICE_NAME,
                "method": session_folds::METHOD_AGENT_MODEL_SELECTION_VIEW,
            })
        );
    }

    /// The model-selection fold advances on the two event types the dsh
    /// projection names, and its view answers `{lastUsed, next}`.
    #[test]
    fn the_model_selection_fold_and_view_agree() {
        let rows = vec![
            json!({ "seq": 1, "time": 1, "type": "model/selection",
                "data": { "provider": "openai", "model": "gpt-x" } }),
            json!({ "seq": 2, "time": 2, "type": "request/header",
                "data": { "header": { "config": { "provider": "openai", "model": "gpt-x" } },
                    "reason": "initial" } }),
        ];
        let request = fold_request(&rows, &Value::Null, &Value::Null);
        let reply: Value = serde_json::from_slice(
            &serve(
                crate::model_selection::METHOD_FOLD_MODEL_SELECTION,
                request.to_string().as_bytes(),
            )
            .expect("fold"),
        )
        .expect("reply decodes");
        assert_eq!(
            reply["state"]["lastUsed"],
            json!({ "provider": "openai", "model": "gpt-x" })
        );
        assert!(
            reply["state"]["pending"].is_null(),
            "the header retired the pick"
        );
        let view_request = json!({ "state": reply["state"].clone() });
        let viewed: Value = serde_json::from_slice(
            &serve_model_selection_view(view_request.to_string().as_bytes()).expect("view"),
        )
        .expect("view decodes");
        assert_eq!(
            viewed["value"]["next"],
            json!({ "provider": "openai", "model": "gpt-x" })
        );
    }

    #[test]
    fn fold_endpoint_folds_the_cold_log_rows() {
        let request = fold_request(
            &[
                turn_start_row(1, 1, 10),
                turn_end_row(2, 1, 20),
                turn_start_row(3, 2, 30),
            ],
            &Value::Null,
            &Value::Null,
        );
        let reply: Value = serde_json::from_slice(
            &serve(METHOD_FOLD, request.to_string().as_bytes()).expect("fold"),
        )
        .expect("reply decodes");
        assert_eq!(reply["state"]["openTurnStartSeq"], json!(3));
        assert_eq!(reply["state"]["lastTurn"], json!(2));
        assert_eq!(reply["state"]["lastStepStartSeq"], json!(Value::Null));
    }

    #[test]
    fn turn_boundary_tail_fold_matches_the_full_fold() {
        let full = fold_request(
            &[turn_start_row(1, 1, 10), turn_end_row(2, 1, 20)],
            &Value::Null,
            &Value::Null,
        );
        let seed = json!({"openTurnStartSeq": 1, "lastStepStartSeq": null,
                          "lastStepBoundary": null, "lastTurn": 1});
        let from = json!(1);
        let seeded = fold_request(&[turn_end_row(2, 1, 20)], &seed, &from);
        for request in [full, seeded] {
            let reply: Value = serde_json::from_slice(
                &serve(METHOD_FOLD, request.to_string().as_bytes()).expect("fold"),
            )
            .expect("reply decodes");
            assert_eq!(reply["state"]["openTurnStartSeq"], json!(Value::Null));
            assert_eq!(reply["state"]["lastTurn"], json!(1));
        }
    }

    #[test]
    fn fold_endpoint_reconstructs_pending_inbox_input() {
        let request = fold_request(
            &[
                spliced_row(1, 10, "next-turn", "first"),
                spliced_row(2, 20, "next-step", "second"),
            ],
            &Value::Null,
            &Value::Null,
        );
        let reply: Value = serde_json::from_slice(
            &serve(METHOD_FOLD_INBOX, request.to_string().as_bytes()).expect("fold"),
        )
        .expect("reply decodes");
        assert_eq!(
            reply["state"]["next-turn"][0]["content"][0]["text"],
            json!("first")
        );
        assert_eq!(
            reply["state"]["next-step"][0]["content"][0]["text"],
            json!("second")
        );
    }

    #[test]
    fn inbox_invalid_splice_history_refuses() {
        let bad = json!({"target": "next-turn", "start": 5, "inserted": []});
        let request = fold_request(
            &[serde_json::to_value(SessionEvent {
                seq: seq(1),
                time: 10,
                data: SessionEventData::Unknown(UnknownEventData {
                    type_name: EVENT_INBOX_SPLICED.to_owned(),
                    data: bad.as_object().expect("object").clone(),
                }),
                ignorable: None,
                surface_op: None,
                source_event_seqs: None,
            })
            .expect("row serializes")],
            &Value::Null,
            &Value::Null,
        );
        let error = serve(METHOD_FOLD_INBOX, request.to_string().as_bytes())
            .expect_err("invalid splice refuses");
        assert_eq!(error, "invalid persisted inbox splice at session seq 1");
    }

    #[test]
    fn unknown_fold_method_refuses() {
        let error = serve(99, b"{}").expect_err("unknown method refuses");
        assert_eq!(error, "unknown fold method 99");
    }
}
