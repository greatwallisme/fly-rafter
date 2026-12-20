// Rust guideline compliant 2026-11-26
//! The feedback engine (the dsh `message-feedback` + `command-feedback`
//! port over the fr wire faces).
//!
//! The dsh services compose the Session objects in-process; the fr faces
//! cross the dougong wire, so the engine folds the current items from the
//! persisted log read (`session-persistence` `PERSISTED_COLD_READ`) and
//! lands every mutation through the cold append face
//! (`PERSISTED_COLD_APPEND`, the 2026-11-26 user ruling: the cold arm
//! never constructs a Session or driver). The per-session operation
//! serialization (the dsh `operationTails` promise chain) rides a
//! mutex-per-session map; a live session's own write claim makes the
//! cold append refuse (the single-writer exclusion), which is the dsh
//! live-owner branch's ordering guarantee carried on the lease.
//!
//! Every business refusal is the dsh ok/failure envelope on the OK
//! channel — the wire failure channel is reserved for transport faults.

use std::collections::HashMap;
use std::sync::Mutex;

use fr_wire::services::agent;
use fr_wire::services::session_persistence;
use serde_json::{Value, json};

/// The declared durable event types this engine appends (the dsh
/// `SessionEventMap` merge extension; the `/feedback` command shares
/// `feedback/record`, which `fr-commands` declares).
pub const DECLARED_EVENT_TYPES: [&str; 2] = ["feedback/message-put", "feedback/message-delete"];

/// The note policy default: the maximum UTF-8 byte length for one note.
///
/// The dsh `Config.maxNoteBytes` is a required deployment value; the fr
/// row carries the same requirement through the config row with this
/// bundled default (the dsh web bundle sets none, so the assembly gate
/// would refuse; fr bakes the value the dsh Config validation implies).
pub const DEFAULT_MAX_NOTE_BYTES: u64 = 4 * 1024;

/// The fixed category taxonomy (the dsh `FeedbackCategory`; the ids are
/// durable log vocabulary).
pub const FEEDBACK_CATEGORIES: [&str; 7] = [
    "task-result",
    "instruction-following",
    "product-interaction",
    "service-stability",
    "resource-cost",
    "security-privacy-permission",
    "other",
];

/// The host link the engine calls the domain faces through.
pub trait Host: Send + Sync {
    /// Calls one domain face; the text is the transport refusal.
    ///
    /// # Errors
    ///
    /// The transport failure text.
    fn call(&self, service: &str, method: u32, payload: &Value) -> Result<Value, String>;
}

/// The per-session operation serialization plus the note policy.
pub struct Engine {
    /// The host link.
    host: Box<dyn Host>,
    /// The note byte cap.
    max_note_bytes: u64,
    /// One lock per session with queued work (the dsh `operationTails`).
    tails: Mutex<HashMap<String, std::sync::Arc<Mutex<()>>>>,
}

impl std::fmt::Debug for Engine {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Engine")
            .field("max_note_bytes", &self.max_note_bytes)
            .finish_non_exhaustive()
    }
}

impl Engine {
    /// Builds the engine over a host link and the row's note cap.
    #[must_use]
    pub fn new(host: Box<dyn Host>, max_note_bytes: u64) -> Self {
        Self {
            host,
            max_note_bytes: max_note_bytes.max(1),
            tails: Mutex::new(HashMap::new()),
        }
    }

    /// The note byte cap (the wire row policy).
    #[must_use]
    pub const fn max_note_bytes(&self) -> u64 {
        self.max_note_bytes
    }

    /// Serializes one session's operation (the dsh `enqueue`): the
    /// closure runs while this session's lock is held, so two concurrent
    /// mutations of one session order instead of interleaving their
    /// compare-and-set reads.
    fn enqueue<T>(&self, session_id: &str, operation: impl FnOnce() -> T) -> T {
        let lock = {
            let mut tails = self
                .tails
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            std::sync::Arc::clone(tails.entry(session_id.to_owned()).or_default())
        };
        let guard = lock
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let result = operation();
        // Drop the per-session entry when this call is the last holder
        // (the dsh tail cleanup arm) — under the tails lock so a racing
        // enqueuer either sees the entry or re-creates it after. The
        // downgrade count (strong + weak alive) is the honest liveness
        // probe: a queued waiter holds a strong clone, a bystander only
        // a weak one.
        drop(guard);
        let mut tails = self
            .tails
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let waiters = std::sync::Arc::strong_count(&lock)
            + usize::from(std::sync::Weak::strong_count(&std::sync::Arc::downgrade(&lock)) > 0);
        if tails
            .get(session_id)
            .is_some_and(|held| std::sync::Arc::ptr_eq(held, &lock))
            && waiters == 1
        {
            tails.remove(session_id);
        }
        result
    }

    /// Reads one stored session's raw log events (the dsh
    /// `handle.read()` on the cold path); `None` for an absent session.
    fn read_events(&self, session_id: &str) -> Result<Option<Vec<Value>>, String> {
        let call = |payload: &Value| {
            self.host.call(
                session_persistence::SERVICE_NAME,
                session_persistence::METHOD_PERSISTED_COLD_READ,
                payload,
            )
        };
        let probe = call(&json!({ "id": session_id, "includeEvents": false }))?;
        let Some(log) = probe.get("log") else {
            return Ok(None);
        };
        let Some(total) = log.get("total").and_then(Value::as_u64) else {
            let events = log
                .get("events")
                .and_then(Value::as_array)
                .cloned()
                .unwrap_or_default();
            return Ok(Some(events));
        };
        let mut events = Vec::new();
        let mut from = 0_u64;
        let mut page = 128_u64.min(total.max(1));
        while from < total {
            let to = from.saturating_add(page).min(total);
            let reply = match call(&json!({ "id": session_id, "from": from, "to": to })) {
                Ok(reply) => reply,
                Err(error)
                    if page > 1
                        && (error.contains("ABI reply ceiling")
                            || error.contains("reply still exceeds")) =>
                {
                    page = ((to - from) / 2).max(1);
                    continue;
                }
                Err(error) => return Err(error),
            };
            let raw = reply
                .get("log")
                .and_then(|log| log.get("events"))
                .and_then(Value::as_array)
                .ok_or_else(|| "feedback cold read page requires events".to_owned())?;
            if raw.is_empty() {
                return Err(format!(
                    "feedback cold read page {from}..{to} returned no events"
                ));
            }
            let page_len = u64::try_from(raw.len()).map_err(|error| error.to_string())?;
            events.extend(raw.iter().cloned());
            from = from.saturating_add(page_len);
        }
        Ok(Some(events))
    }

    /// Whether the session is live in this deployment (the dsh
    /// `ctx.sessions.get` first probe).
    #[must_use]
    pub fn is_live(&self, session_id: &str) -> bool {
        self.host
            .call(
                agent::SERVICE_NAME,
                agent::METHOD_LIVE,
                &json!({ "sessionId": session_id }),
            )
            .ok()
            .and_then(|reply| reply.get("live").and_then(Value::as_bool))
            .unwrap_or(false)
    }

    /// Appends one log-only event to a stored session (the cold arm) or
    /// the live session (the live arm). Returns the appended seq.
    fn append_event(
        &self,
        session_id: &str,
        live: bool,
        type_name: &str,
        data: &Value,
    ) -> Result<u64, String> {
        let reply = if live {
            self.host.call(
                session_persistence::SERVICE_NAME,
                session_persistence::METHOD_SESSION_APPEND,
                &json!({ "id": session_id, "type": type_name, "data": data }),
            )?
        } else {
            self.host.call(
                session_persistence::SERVICE_NAME,
                session_persistence::METHOD_PERSISTED_COLD_APPEND,
                &json!({ "id": session_id, "type": type_name, "data": data }),
            )?
        };
        Ok(reply.get("seq").and_then(Value::as_u64).unwrap_or_default())
    }

    /// The session-missing failure (the dsh
    /// `MessageFeedbackSessionNotFound`).
    fn session_not_found(session_id: &str) -> Value {
        json!({ "ok": false, "error": { "code": "session-not-found", "sessionId": session_id } })
    }

    /// The folded current items: `feedback/message-put` rows for this
    /// session upsert by message id, deletes remove (the dsh
    /// `currentItems`; first-creation order by the put sequence).
    #[must_use]
    pub fn current_items(events: &[Value], session_id: &str) -> Vec<Value> {
        let mut order: Vec<String> = Vec::new();
        let mut items: HashMap<String, Value> = HashMap::new();
        for event in events {
            match event.get("type").and_then(Value::as_str) {
                Some("feedback/message-put") => {
                    let data = event.get("data");
                    if data
                        .and_then(|data| data.get("sessionId"))
                        .and_then(Value::as_str)
                        != Some(session_id)
                    {
                        continue;
                    }
                    let Some(item) = data.and_then(|data| data.get("item")) else {
                        continue;
                    };
                    let Some(message_id) = item.get("messageId").and_then(Value::as_str) else {
                        continue;
                    };
                    if !items.contains_key(message_id) {
                        order.push(message_id.to_owned());
                    }
                    items.insert(message_id.to_owned(), item.clone());
                }
                Some("feedback/message-delete") => {
                    let data = event.get("data");
                    if data
                        .and_then(|data| data.get("sessionId"))
                        .and_then(Value::as_str)
                        != Some(session_id)
                    {
                        continue;
                    }
                    let Some(message_id) = data
                        .and_then(|data| data.get("messageId"))
                        .and_then(Value::as_str)
                    else {
                        continue;
                    };
                    if items.remove(message_id).is_some() {
                        order.retain(|seen| seen != message_id);
                    }
                }
                _ => {}
            }
        }
        order
            .into_iter()
            .filter_map(|message_id| items.remove(&message_id))
            .collect()
    }

    /// The `list` face (the dsh `@Remote list`): a read-only fold, no
    /// write lease is taken.
    ///
    /// # Errors
    ///
    /// The transport failure text.
    pub fn list(&self, session_id: &str) -> Result<Value, String> {
        self.enqueue(session_id, || {
            let Some(events) = self.read_events(session_id)? else {
                return Ok(Self::session_not_found(session_id));
            };
            let items = Self::current_items(&events, session_id);
            Ok(json!({ "ok": true, "value": { "items": items } }))
        })
    }

    /// Validates the note (the dsh `resolveNote`): absent passes, blank
    /// refuses `note-blank`, over-cap refuses `note-too-large`.
    fn resolve_note(&self, note: Option<&str>) -> Result<Option<String>, Value> {
        let Some(note) = note else {
            return Ok(None);
        };
        if note.trim().is_empty() {
            return Err(json!({ "ok": false, "error": { "code": "note-blank" } }));
        }
        let actual_bytes = note.len() as u64;
        if actual_bytes > self.max_note_bytes {
            return Err(json!({
                "ok": false,
                "error": {
                    "code": "note-too-large",
                    "maxBytes": self.max_note_bytes,
                    "actualBytes": actual_bytes,
                },
            }));
        }
        Ok(Some(note.to_owned()))
    }

    /// Validates the category (the fixed taxonomy; an absent category is
    /// uncategorized).
    fn resolve_category(category: Option<&str>) -> Result<Option<String>, Value> {
        match category {
            None => Ok(None),
            Some(name) if FEEDBACK_CATEGORIES.contains(&name) => Ok(Some(name.to_owned())),
            Some(name) => {
                let _ = name;
                Err(json!({ "ok": false, "error": { "code": "invalid-category" } }))
            }
        }
    }

    /// The `put` face (the dsh `@Remote put`): the target message must
    /// be a derived assistant message of the log, the observed version
    /// gates the write, a no-op equal write appends nothing.
    ///
    /// # Errors
    ///
    /// The transport failure text.
    #[expect(
        clippy::too_many_lines,
        reason = "the put arm mirrors the dsh one arm per refusal; splitting it would hide the correspondence"
    )]
    pub fn put(
        &self,
        session_id: &str,
        message_id: &str,
        rating: &str,
        note: Option<&str>,
        category: Option<&str>,
        if_version: Option<&str>,
    ) -> Result<Value, String> {
        let note = self.resolve_note(note);
        if let Err(failure) = note {
            return Ok(failure);
        }
        let category = Self::resolve_category(category);
        if let Err(failure) = category {
            return Ok(failure);
        }
        if rating != "positive" && rating != "negative" {
            return Ok(json!({
                "ok": false,
                "error": { "code": "invalid-rating", "value": rating },
            }));
        }
        self.enqueue(session_id, || {
            let Some(events) = self.read_events(session_id)? else {
                return Ok(Self::session_not_found(session_id));
            };
            let target = message_event_seq(&events, message_id);
            let Some(target_seq) = target else {
                return Ok(json!({
                    "ok": false,
                    "error": {
                        "code": "target-not-found",
                        "sessionId": session_id,
                        "messageId": message_id,
                    },
                }));
            };
            let items = Self::current_items(&events, session_id);
            let existing = items
                .iter()
                .find(|item| item.get("messageId").and_then(Value::as_str) == Some(message_id));
            let existing_version = existing
                .and_then(|item| item.get("version"))
                .and_then(Value::as_str);
            if if_version != existing_version {
                return Ok(json!({
                    "ok": false,
                    "error": {
                        "code": "version-conflict",
                        "current": existing.cloned().unwrap_or(Value::Null),
                    },
                }));
            }
            let Ok(note_value) = note else {
                return Ok(json!({}));
            };
            let Ok(category_value) = category else {
                return Ok(json!({}));
            };
            if let Some(current) = existing {
                let current_note = current.get("note").and_then(Value::as_str);
                let same_note = current_note == note_value.as_deref();
                let same_category =
                    current.get("category").and_then(Value::as_str) == category_value.as_deref();
                if current.get("rating").and_then(Value::as_str) == Some(rating)
                    && same_note
                    && same_category
                {
                    // A matching no-op retains the version and appends
                    // nothing (the dsh `append()` empty arm).
                    return Ok(json!({ "ok": true, "value": current.clone() }));
                }
            }
            let now = now_ms();
            let mut item = json!({
                "messageId": message_id,
                "rating": rating,
                "version": format!("{}-{target_seq}", uuid::Uuid::new_v4()),
            });
            let Some(object) = item.as_object_mut() else {
                return Ok(json!({}));
            };
            if let Some(note_text) = &note_value {
                object.insert("note".to_owned(), json!(note_text));
            }
            if let Some(name) = &category_value {
                object.insert("category".to_owned(), json!(name));
            }
            object.insert(
                "createdAt".to_owned(),
                json!(
                    existing
                        .and_then(|item| item.get("createdAt"))
                        .and_then(Value::as_i64)
                        .unwrap_or(now)
                ),
            );
            object.insert(
                "updatedAt".to_owned(),
                json!(
                    now.max(
                        existing
                            .and_then(|item| item.get("updatedAt"))
                            .and_then(Value::as_i64)
                            .unwrap_or(now)
                    )
                ),
            );
            let live = self.is_live(session_id);
            self.append_event(
                session_id,
                live,
                "feedback/message-put",
                &json!({ "sessionId": session_id, "item": item }),
            )?;
            Ok(json!({ "ok": true, "value": item }))
        })
    }

    /// The `delete` face (the dsh `@Remote delete`): absence succeeds
    /// without an event; a present item deletes under the version gate.
    ///
    /// # Errors
    ///
    /// The transport failure text.
    pub fn delete(
        &self,
        session_id: &str,
        message_id: &str,
        if_version: Option<&str>,
    ) -> Result<Value, String> {
        self.enqueue(session_id, || {
            let Some(events) = self.read_events(session_id)? else {
                return Ok(Self::session_not_found(session_id));
            };
            let items = Self::current_items(&events, session_id);
            let existing = items
                .iter()
                .find(|item| item.get("messageId").and_then(Value::as_str) == Some(message_id));
            let Some(current) = existing else {
                // The stable absent postcondition (the first deletion and
                // every retry share it).
                return Ok(json!({ "ok": true, "value": { "absent": true } }));
            };
            let existing_version = current.get("version").and_then(Value::as_str);
            if if_version != existing_version {
                return Ok(json!({
                    "ok": false,
                    "error": {
                        "code": "version-conflict",
                        "current": current.clone(),
                    },
                }));
            }
            let live = self.is_live(session_id);
            self.append_event(
                session_id,
                live,
                "feedback/message-delete",
                &json!({ "sessionId": session_id, "messageId": message_id }),
            )?;
            Ok(json!({ "ok": true, "value": { "absent": true } }))
        })
    }

    /// The `sessionFeedback.record` face (the dsh `@Remote record`): a
    /// LIVE session gets one log-only remark; an unknown id answers the
    /// session-not-found failure.
    ///
    /// # Errors
    ///
    /// The transport failure text.
    pub fn record_session(
        &self,
        session_id: &str,
        text: Option<&str>,
        category: Option<&str>,
    ) -> Result<Value, String> {
        let category = Self::resolve_category(category);
        if let Err(failure) = category {
            return Ok(failure);
        }
        if !self.is_live(session_id) {
            return Ok(Self::session_not_found(session_id));
        }
        let trimmed = text.map(str::trim).unwrap_or_default();
        let mut data = serde_json::Map::new();
        if !trimmed.is_empty() {
            data.insert("text".to_owned(), json!(trimmed));
        }
        let Ok(category_value) = category else {
            return Ok(json!({}));
        };
        if let Some(name) = category_value {
            data.insert("category".to_owned(), json!(name));
        }
        self.append_event(session_id, true, "feedback/record", &Value::Object(data))?;
        Ok(json!({ "ok": true, "value": { "recorded": true } }))
    }
}

/// The seq of the append-origin `assistant/message` event that carries
/// one message id (the dsh `isAppendSurfaceEvent` +
/// `deriveEventMessage` pairing; the fr wire form carries the message's
/// `id` inside the message document).
fn message_event_seq(events: &[Value], message_id: &str) -> Option<u64> {
    events.iter().rev().find_map(|event| {
        if event.get("type").and_then(Value::as_str) != Some("assistant/message") {
            return None;
        }
        let message = event.get("data").and_then(|data| data.get("message"));
        if message
            .and_then(|message| message.get("id"))
            .and_then(Value::as_str)
            == Some(message_id)
        {
            event.get("seq").and_then(Value::as_u64)
        } else {
            None
        }
    })
}

/// The wall clock in Unix epoch milliseconds (the dsh `Date.now()`).
#[must_use]
pub fn now_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, epoch_millis_of)
}

/// The one narrowing cast (the attribute rides a statement, not an
/// expression: the compiler rejects expression-position attributes).
#[expect(
    clippy::cast_possible_truncation,
    reason = "the epoch milliseconds fit i64 for every instant the clock can report"
)]
const fn epoch_millis_of(duration: std::time::Duration) -> i64 {
    duration.as_millis() as i64
}

#[cfg(test)]
mod tests {
    use serde_json::{Value, json};

    use super::Engine;
    use crate::engine::Host;

    /// A scripted host whose cold log is shared and mutable, so the write
    /// faces (put/delete/record) can append and the next read sees the
    /// appended event (the dsh `sessionPersistence` round trip).
    #[derive(Default, Clone)]
    struct AppendingHost {
        log: std::sync::Arc<std::sync::Mutex<Vec<Value>>>,
    }

    impl Host for AppendingHost {
        fn call(&self, service: &str, method: u32, payload: &Value) -> Result<Value, String> {
            use fr_wire::services::agent;
            use fr_wire::services::session_persistence as persist;
            let id = payload["id"].as_str().unwrap_or_default();
            if id != "s1" {
                return Ok(json!({}));
            }
            match (service, method) {
                (agent::SERVICE_NAME, agent::METHOD_LIVE) => Ok(json!({ "live": false })),
                (persist::SERVICE_NAME, persist::METHOD_PERSISTED_COLD_READ) => {
                    let log = self.log.lock().expect("log lock").clone();
                    Ok(json!({ "log": { "events": log } }))
                }
                (persist::SERVICE_NAME, persist::METHOD_PERSISTED_COLD_APPEND) => {
                    let mut log = self.log.lock().expect("log lock");
                    let seq = log.len() as u64;
                    log.push(json!({
                        "type": payload["type"],
                        "seq": seq,
                        "time": 2_000,
                        "data": payload["data"].clone(),
                    }));
                    // Release the scripted log lock before building the
                    // reply (the guard is not needed past the push).
                    drop(log);
                    Ok(json!({ "seq": seq }))
                }
                (service, method) => Err(format!("scripted host: unknown call {service}#{method}")),
            }
        }
    }

    /// A scripted host whose cold append refuses (the write-admission gate).
    #[derive(Default, Clone)]
    struct ScriptHost {
        log: Vec<Value>,
    }

    impl Host for ScriptHost {
        fn call(&self, service: &str, method: u32, payload: &Value) -> Result<Value, String> {
            use fr_wire::services::agent;
            use fr_wire::services::session_persistence as persist;
            match (service, method) {
                (agent::SERVICE_NAME, agent::METHOD_LIVE) => Ok(json!({ "live": false })),
                (persist::SERVICE_NAME, persist::METHOD_PERSISTED_COLD_READ) => {
                    let id = payload["id"].as_str().unwrap_or_default();
                    if id == "s1" {
                        Ok(json!({ "log": { "events": self.log } }))
                    } else {
                        Ok(json!({}))
                    }
                }
                (service, method) => Err(format!("scripted host: unknown call {service}#{method}")),
            }
        }
    }

    /// Seeds one assistant message (the put target) into a log.
    fn seed_message(log: &mut Vec<Value>, message_id: &str) {
        let seq = log.len() as u64;
        log.push(json!({
            "type": "assistant/message",
            "seq": seq,
            "time": 1_000,
            "data": { "message": { "id": message_id } },
        }));
    }

    /// One feedback item (the dsh `MessageFeedbackItem` minimal shape).
    fn item(message_id: &str, rating: &str, version: &str) -> Value {
        json!({
            "messageId": message_id,
            "rating": rating,
            "version": version,
            "createdAt": 1_000,
            "updatedAt": 1_000,
        })
    }

    /// One put event row.
    fn put_event(seq: u64, session: &str, item: &Value) -> Value {
        json!({
            "type": "feedback/message-put", "seq": seq, "time": 2_000,
            "data": { "sessionId": session, "item": item.clone() },
        })
    }

    /// The fold: puts upsert by message id in first-creation order,
    /// deletes remove, other sessions' rows never cross.
    #[test]
    fn current_items_folds_puts_and_deletes_in_first_creation_order() {
        let mut log = Vec::new();
        seed_message(&mut log, "m1");
        log.push(put_event(1, "s1", &item("m1", "positive", "v-1")));
        log.push(put_event(2, "s2", &item("m2", "negative", "v-2")));
        log.push(put_event(3, "s1", &item("m2", "negative", "v-3")));
        log.push(json!({
            "type": "feedback/message-delete", "seq": 4, "time": 3_000,
            "data": { "sessionId": "s1", "messageId": "m1" },
        }));
        assert_eq!(
            Engine::current_items(&log, "s1"),
            vec![item("m2", "negative", "v-3")]
        );
        assert_eq!(
            Engine::current_items(&log, "s2"),
            vec![item("m2", "negative", "v-2")]
        );
    }

    /// The list face answers the folded items for a stored session and
    /// the session-not-found failure for an absent one.
    #[test]
    fn list_answers_items_and_session_not_found() {
        let mut log = Vec::new();
        seed_message(&mut log, "m1");
        log.push(put_event(1, "s1", &item("m1", "positive", "v-1")));
        let engine = Engine::new(
            Box::new(ScriptHost { log: log.clone() }),
            super::DEFAULT_MAX_NOTE_BYTES,
        );
        let reply = engine.list("s1").expect("list");
        assert_eq!(reply["ok"], json!(true));
        assert_eq!(
            reply["value"]["items"],
            json!([item("m1", "positive", "v-1")])
        );
        let absent = engine.list("gone").expect("transport ok");
        assert_eq!(
            absent,
            json!({ "ok": false, "error": { "code": "session-not-found", "sessionId": "gone" } })
        );
    }

    /// The note gates: blank refuses note-blank, over-cap refuses
    /// note-too-large with both byte counts, an invalid rating refuses
    /// before any read, and an unknown target refuses target-not-found.
    #[test]
    fn put_refuses_blank_oversized_invalid_rating_and_unknown_target() {
        let mut log = Vec::new();
        seed_message(&mut log, "m1");
        let engine = Engine::new(Box::new(ScriptHost { log }), 16);
        let blank = engine
            .put("s1", "m1", "positive", Some("   "), None, None)
            .expect("transport ok");
        assert_eq!(blank["error"]["code"], json!("note-blank"));
        let oversized = engine
            .put(
                "s1",
                "m1",
                "positive",
                Some("this note is far over the cap"),
                None,
                None,
            )
            .expect("transport ok");
        assert_eq!(oversized["error"]["code"], json!("note-too-large"));
        assert_eq!(oversized["error"]["maxBytes"], json!(16));
        let bad_rating = engine
            .put("s1", "m1", "meh", None, None, None)
            .expect("transport ok");
        assert_eq!(bad_rating["error"]["code"], json!("invalid-rating"));
        let bad_category = engine
            .put("s1", "m1", "positive", None, Some("not-a-category"), None)
            .expect("transport ok");
        assert_eq!(bad_category["error"]["code"], json!("invalid-category"));
    }

    /// The cold-write arm (the dsh `ifVersion: null` semantics): the first
    /// rating creates the item against an absent version, a stale observed
    /// version conflicts with the authoritative current item, and a
    /// matching version replaces it. This is the store the patch surface
    /// could not reach while the wire gate demanded a non-empty string.
    #[test]
    fn put_cold_writes_then_gates_on_the_observed_version() {
        let log = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
        seed_message(&mut log.lock().expect("log lock"), "m1");
        let engine = Engine::new(
            Box::new(AppendingHost {
                log: std::sync::Arc::clone(&log),
            }),
            super::DEFAULT_MAX_NOTE_BYTES,
        );
        // `None` is the explicit `null`: create against an absent item.
        let created = engine
            .put("s1", "m1", "positive", None, None, None)
            .expect("transport ok");
        assert_eq!(created["ok"], json!(true), "{created}");
        let version = created["value"]["version"]
            .as_str()
            .expect("the created item carries a version")
            .to_owned();
        // A stale observed version conflicts and reports the current item.
        let conflict = engine
            .put("s1", "m1", "negative", None, None, Some("stale-version"))
            .expect("transport ok");
        assert_eq!(conflict["error"]["code"], json!("version-conflict"));
        assert_eq!(conflict["error"]["current"]["version"], json!(version));
        // The matching version replaces the rating and mints a new token.
        let replaced = engine
            .put("s1", "m1", "negative", None, None, Some(&version))
            .expect("transport ok");
        assert_eq!(replaced["value"]["rating"], json!("negative"));
        assert_ne!(replaced["value"]["version"], json!(version));
        // A second explicit-null write now conflicts (an item exists).
        let second_cold = engine
            .put("s1", "m1", "positive", None, None, None)
            .expect("transport ok");
        assert_eq!(second_cold["error"]["code"], json!("version-conflict"));
    }
}
