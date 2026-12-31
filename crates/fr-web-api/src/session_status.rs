// Rust guideline compliant 2026-12-31
//! Host-authoritative session reading records (the dsh 0.4
//! `ui-session-status` Host service): in-memory completion/read state behind
//! the `sessionStatus` Remote namespace.
//!
//! Records are deliberately process-local: a `turn/end` observed while this
//! Host runs raises an unread reminder, and reloading or restarting clears
//! it. `sessionStatus/mark` updates a record only after the Sessions /
//! persistence metadata confirms the Session exists; `sessionStatus/follow`
//! opens with a complete baseline and then carries whole-record changes over
//! the adapter-poll tail.

use std::collections::{HashMap, VecDeque};
use std::sync::{Mutex, MutexGuard};

use serde_json::{Value, json};

use fr_wire::services::{agent, session_persistence};
use fr_wire::web_rpc::{CODE_BAD_REQUEST, RpcError, RpcResult};

use crate::services::Services;

/// The dsh `session-status/not-found` error code.
pub const CODE_NOT_FOUND: &str = "session-status/not-found";
/// The dsh `session-status/unavailable` error code.
pub const CODE_UNAVAILABLE: &str = "session-status/unavailable";
/// JavaScript's `Number.MAX_SAFE_INTEGER`: `throughTurn` is validated as a
/// safe integer on the wire.
const MAX_SAFE_INTEGER: u64 = 9_007_199_254_740_991;
/// Retained change frames per process; older cursors resynchronize from the
/// current records (the client replaces whole records).
const FEED_LIMIT: usize = 1024;

/// One Session's reading record (dsh `SessionReadRecord`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
struct Record {
    completed_turn: u64,
    failed: bool,
    read_turn: u64,
    manual_unread: bool,
}

/// One parsed `sessionStatus/mark` action (dsh `SessionReadAction`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Action {
    Unread,
    Read { through_turn: u64 },
    Acknowledge { through_turn: u64 },
}

#[derive(Debug, Default)]
struct Inner {
    records: HashMap<String, Record>,
    feed: VecDeque<(u64, Value)>,
    watermark: u64,
    dropped_through: u64,
    closed: bool,
}

/// The process-local reading table and its change feed.
#[derive(Debug, Default)]
pub struct SessionStatusState {
    inner: Mutex<Inner>,
}

impl SessionStatusState {
    /// A fresh empty table.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    fn lock(&self) -> MutexGuard<'_, Inner> {
        self.inner
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    /// Marks the service closing and discards every record (teardown).
    pub fn close(&self) {
        let mut inner = self.lock();
        inner.closed = true;
        inner.records.clear();
        inner.feed.clear();
    }

    /// Observes one full `session/event` payload; only `turn/end` advances a
    /// record (the dsh `SessionStatusService` listener).
    pub fn observe_session_event(&self, payload: &Value) {
        let Some(session_id) = payload
            .get("sessionId")
            .and_then(Value::as_str)
            .filter(|id| !id.is_empty())
        else {
            return;
        };
        let Some(event) = payload.get("event") else {
            return;
        };
        if event.get("type").and_then(Value::as_str) != Some("turn/end") {
            return;
        }
        let Some(turn) = event.pointer("/data/turn").and_then(Value::as_u64) else {
            return;
        };
        let failed = event.pointer("/data/reason/kind").and_then(Value::as_str) == Some("error");
        let mut inner = self.lock();
        if inner.closed {
            return;
        }
        let record = inner.records.entry(session_id.to_owned()).or_default();
        record.completed_turn = turn;
        record.failed = failed;
        let state = view(session_id, *record);
        publish(&mut inner, &state);
        drop(inner);
    }

    /// Validates and applies one `sessionStatus/mark` action for an existing
    /// Session.
    fn apply_mark(&self, session_id: &str, action: Action) -> Result<(), RpcError> {
        let mut inner = self.lock();
        if inner.closed {
            return Err(unavailable("Session status service is closing"));
        }
        let record = inner.records.entry(session_id.to_owned()).or_default();
        match action {
            Action::Unread => {
                record.manual_unread = true;
            }
            Action::Read { through_turn } => {
                record.manual_unread = false;
                record.read_turn = record
                    .read_turn
                    .max(through_turn.min(record.completed_turn));
            }
            Action::Acknowledge { through_turn } => {
                record.read_turn = record
                    .read_turn
                    .max(through_turn.min(record.completed_turn));
            }
        }
        let state = view(session_id, *record);
        publish(&mut inner, &state);
        drop(inner);
        Ok(())
    }

    /// Opens a follow stream: the complete baseline frame plus the current
    /// feed watermark the adapter tail resumes from.
    ///
    /// # Errors
    ///
    /// `session-status/unavailable` once the service is closing.
    pub fn open(&self) -> Result<(Vec<Value>, u64), RpcError> {
        let inner = self.lock();
        if inner.closed {
            return Err(unavailable("Session status service is closing"));
        }
        let items: Vec<Value> = inner
            .records
            .iter()
            .map(|(id, record)| view(id, *record))
            .collect();
        Ok((
            vec![json!({ "type": "baseline", "items": items })],
            inner.watermark,
        ))
    }

    /// Polls the adapter tail: frames after `cursor`, the new watermark, and
    /// `closed: false`.
    ///
    /// # Errors
    ///
    /// `session-status/unavailable` once the service is closing.
    pub fn poll(&self, cursor: u64) -> Result<Value, RpcError> {
        let inner = self.lock();
        if inner.closed {
            return Err(unavailable("Session status service is closing"));
        }
        let frames: Vec<Value> = if cursor < inner.dropped_through {
            inner
                .records
                .iter()
                .map(|(id, record)| json!({ "type": "changed", "state": view(id, *record) }))
                .collect()
        } else {
            inner
                .feed
                .iter()
                .filter(|(seq, _)| *seq > cursor)
                .map(|(_, frame)| frame.clone())
                .collect()
        };
        let watermark = inner.watermark;
        drop(inner);
        Ok(json!({
            "frames": frames,
            "cursor": watermark,
            "closed": false,
        }))
    }
}

/// Serializes one record as the dsh `SessionReadState` wire shape.
fn view(session_id: &str, record: Record) -> Value {
    json!({
        "sessionId": session_id,
        "completedTurn": record.completed_turn,
        "failed": record.failed,
        "readTurn": record.read_turn,
        "manualUnread": record.manual_unread,
    })
}

/// Appends one whole-record change frame to the bounded feed.
fn publish(inner: &mut Inner, state: &Value) {
    inner.watermark = inner.watermark.saturating_add(1);
    inner.feed.push_back((
        inner.watermark,
        json!({ "type": "changed", "state": state }),
    ));
    while inner.feed.len() > FEED_LIMIT {
        if let Some((seq, _)) = inner.feed.pop_front() {
            inner.dropped_through = seq;
        }
    }
}

/// The dsh `session-status/unavailable` failure.
fn unavailable(cause: &str) -> RpcError {
    RpcError::new(
        CODE_UNAVAILABLE,
        format!(
            "Reading state could not be updated: {cause}. Try the operation again; reload the page if synchronization is unavailable."
        ),
        json!({}),
    )
}

/// Parses one `SessionReadAction` document.
fn parse_action(action: &Value) -> Result<Action, RpcError> {
    let kind = action.get("type").and_then(Value::as_str);
    match kind {
        Some("unread") => {
            if action.as_object().is_some_and(|object| object.len() != 1) {
                return Err(bad_action("a `unread` action takes no other fields"));
            }
            Ok(Action::Unread)
        }
        Some("read" | "acknowledge") => {
            let through_turn = action
                .get("throughTurn")
                .and_then(Value::as_u64)
                .filter(|turn| *turn <= MAX_SAFE_INTEGER)
                .ok_or_else(|| bad_action("`throughTurn` must be a non-negative safe integer"))?;
            Ok(if kind == Some("read") {
                Action::Read { through_turn }
            } else {
                Action::Acknowledge { through_turn }
            })
        }
        _ => Err(bad_action(
            "`type` must be `unread`, `read`, or `acknowledge`",
        )),
    }
}

fn bad_action(message: &str) -> RpcError {
    RpcError::new(
        CODE_BAD_REQUEST,
        format!("sessionStatus/mark: {message}"),
        json!({}),
    )
}

/// Whether the Session is live or has persisted metadata (the dsh
/// `sessions.get` + `sessionPersistence.stat` pair); never opens a cold log.
fn session_exists(services: &dyn Services, session_id: &str) -> Result<bool, String> {
    let live = services.call(
        agent::SERVICE_NAME,
        agent::METHOD_LIVE_SET,
        &json!({ "sessionIds": [session_id] }),
    )?;
    if live
        .get("live")
        .and_then(Value::as_object)
        .and_then(|live| live.get(session_id))
        .and_then(Value::as_bool)
        == Some(true)
    {
        return Ok(true);
    }
    let listing = services.call(
        session_persistence::SERVICE_NAME,
        session_persistence::METHOD_PERSISTED_LIST,
        &json!({}),
    )?;
    Ok(listing
        .get("sessions")
        .and_then(Value::as_array)
        .is_some_and(|rows| {
            rows.iter().any(|row| {
                row.get("header")
                    .and_then(|header| header.get("id"))
                    .and_then(Value::as_str)
                    == Some(session_id)
            })
        }))
}

/// Dispatches one `sessionStatus` unary call; `None` for another endpoint.
pub fn dispatch(
    services: &dyn Services,
    state: &SessionStatusState,
    endpoint: &str,
    args: &Value,
) -> Option<RpcResult> {
    if endpoint != "sessionStatus/mark" {
        return None;
    }
    Some(mark(services, state, args))
}

fn mark(services: &dyn Services, state: &SessionStatusState, args: &Value) -> RpcResult {
    let Some(session_id) = args
        .get("sessionId")
        .and_then(Value::as_str)
        .filter(|id| !id.is_empty())
    else {
        return RpcResult::failure(RpcError::new(
            CODE_BAD_REQUEST,
            "sessionStatus/mark: `sessionId` must be a non-empty string",
            json!({}),
        ));
    };
    let action = match parse_action(args.get("action").unwrap_or(&Value::Null)) {
        Ok(action) => action,
        Err(error) => return RpcResult::failure(error),
    };
    match session_exists(services, session_id) {
        Ok(true) => {}
        Ok(false) => {
            return RpcResult::failure(RpcError::new(
                CODE_NOT_FOUND,
                "Session no longer exists",
                json!({ "sessionId": session_id }),
            ));
        }
        Err(_) => return RpcResult::failure(unavailable("Session metadata is unavailable")),
    }
    match state.apply_mark(session_id, action) {
        Ok(()) => RpcResult::void(),
        Err(error) => RpcResult::failure(error),
    }
}

#[cfg(test)]
mod tests;
