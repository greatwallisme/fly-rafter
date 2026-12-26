// Rust guideline compliant 2026-12-16
//! Paged live and cold log reads over the session-persistence wire face.
//!
//! The dougong ABI caps one reply at 16 MiB, so long session logs cannot be
//! fetched in a single `SESSION_READ` or `PERSISTED_COLD_READ` reply. These
//! helpers probe the balanced log length, fetch bounded pages, and shrink a
//! page that still crosses the cap. The legacy full-reply shape (no `total`)
//! is still accepted for compatibility with older peers and scripted tests.

use serde_json::{Value, json};

use crate::services::session_persistence;

/// One complete session log read over the persistence wire faces.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SessionLog {
    /// The session header object verbatim (`None` when the reply omitted it).
    pub header: Option<Value>,
    /// The inherited event count reported by the log envelope.
    pub inherited_event_count: u64,
    /// The durable events in ascending order, verbatim JSON values.
    pub events: Vec<Value>,
    /// The number of balanced events in the complete log.
    pub total: u64,
    /// The stored artifact revision when the peer reports paged cold reads.
    pub revision: Option<String>,
}

/// The initial page width in events for each paged read.
const PAGE_EVENTS: u64 = 128;

/// The caller-supplied persistence wire require closure.
type RequireFn<'a> = dyn FnMut(u32, &[u8]) -> Result<Vec<u8>, String> + 'a;

/// The decoded fields shared by live and cold log envelopes.
struct LogFields {
    /// The header object when present.
    header: Option<Value>,
    /// The inherited event count.
    inherited_event_count: u64,
    /// The balanced event count when the peer reports it.
    total: Option<u64>,
    /// The stored artifact revision when the reply carries it.
    revision: Option<String>,
    /// The verbatim event array when the reply carries it.
    events: Option<Vec<Value>>,
}

/// Whether one wire refusal is the ABI reply-ceiling family.
///
/// The web history-window read shares this matcher: its bounded pages
/// halve on the same refusal instead of failing the page.
#[must_use]
pub fn is_reply_ceiling(error: &str) -> bool {
    error.contains("ABI reply ceiling") || error.contains("reply still exceeds")
}

/// Encodes one JSON request body.
fn encode_request(method: &str, value: &Value) -> Result<Vec<u8>, String> {
    serde_json::to_vec(value)
        .map_err(|error| format!("session {method} request encode failed: {error}"))
}

/// Decodes one reply body with a stable diagnostic prefix.
fn decode_reply(prefix: &str, reply: &[u8]) -> Result<Value, String> {
    serde_json::from_slice(reply).map_err(|error| format!("{prefix} decode failed: {error}"))
}

/// Slices a legacy full reply's event array to the requested tail and
/// returns the full log length.
fn legacy_tail(prefix: &str, events: Vec<Value>, start: u64) -> Result<(Vec<Value>, u64), String> {
    let total = u64::try_from(events.len()).map_err(|error| error.to_string())?;
    if start > total {
        return Err(format!(
            "{prefix} range {start}..{total} is outside the log (0..{total})"
        ));
    }
    let skip = usize::try_from(start).map_err(|error| error.to_string())?;
    Ok((events.into_iter().skip(skip).collect(), total))
}

/// Extracts the shared log fields from one owned log object, moving
/// the event array out instead of cloning every event value.
fn log_fields(mut log: Value) -> Result<LogFields, String> {
    let header = log.get("header").cloned();
    let inherited_event_count = log
        .get("inheritedEventCount")
        .and_then(Value::as_u64)
        .unwrap_or_default();
    let total = log.get("total").and_then(Value::as_u64);
    let revision = log
        .get("revision")
        .and_then(Value::as_str)
        .map(str::to_owned);
    let events = match log.get_mut("events").map(Value::take) {
        Some(Value::Array(items)) => Some(items),
        Some(_) => return Err("session read reply events must be an array".to_owned()),
        None => None,
    };
    Ok(LogFields {
        header,
        inherited_event_count,
        total,
        revision,
        events,
    })
}

/// Fetches the bounded event pages for one live log.
fn fetch_live_pages(
    id: &str,
    initial_page: u64,
    start: u64,
    total: u64,
    types: Option<&[&str]>,
    require: &mut RequireFn<'_>,
) -> Result<Vec<Value>, String> {
    if start > total {
        return Err(format!(
            "session read range {start}..{total} is outside the log (0..{total})"
        ));
    }
    let mut events = Vec::new();
    let mut from = start;
    let mut page = initial_page.min((total - start).max(1));
    while from < total {
        let to = from.saturating_add(page).min(total);
        let mut request = json!({
            "id": id,
            "from": from,
            "to": to,
            "includeSurface": false,
        });
        if let Some(types) = types {
            request["types"] = json!(types);
        }
        let payload = encode_request("live read", &request)?;
        let reply = match require(session_persistence::METHOD_SESSION_READ, &payload) {
            Ok(reply) => reply,
            Err(error) if page > 1 && is_reply_ceiling(&error) => {
                page = ((to - from) / 2).max(1);
                continue;
            }
            Err(error) => return Err(error),
        };
        let mut parsed = decode_reply("session read", &reply)?;
        let Some(Value::Array(raw)) = parsed.get_mut("events").map(Value::take) else {
            return Err("session read reply requires an events array".to_owned());
        };
        if raw.is_empty() && types.is_none() {
            return Err(format!(
                "session read page {from}..{to} returned no events (total {total})"
            ));
        }
        if types.is_some() {
            // A filtered page carries only matching events, so its length
            // cannot measure the raw span; `from`/`to` index the raw log.
            events.extend(raw);
            from = to;
        } else {
            let page_len = u64::try_from(raw.len()).map_err(|error| error.to_string())?;
            events.extend(raw);
            from = from.saturating_add(page_len);
        }
    }
    if types.is_none() && u64::try_from(events.len()).ok() != Some(total.saturating_sub(start)) {
        return Err(format!(
            "session read collected {} events, expected {}",
            events.len(),
            total.saturating_sub(start)
        ));
    }
    Ok(events)
}

/// Reads one live session log without crossing the ABI reply ceiling.
///
/// `require(method, payload)` invokes the persistence service face. The
/// function returns `Ok(None)` for the store's `is not live in this store`
/// refusal and propagates every other wire or decode failure.
///
/// # Errors
///
/// Returns the request encode, wire, decode, range, or incomplete-page refusal.
pub fn read_live_log(id: &str, require: &mut RequireFn<'_>) -> Result<Option<SessionLog>, String> {
    read_live_log_from(id, 0, require)
}

/// Reads one live session log starting at `start` (an event index).
///
/// # Errors
///
/// Returns the same refusal family as [`read_live_log`].
pub fn read_live_log_from(
    id: &str,
    start: u64,
    require: &mut RequireFn<'_>,
) -> Result<Option<SessionLog>, String> {
    let mut probe_request = json!({
        "id": id,
        "includeEvents": false,
        "includeSurface": false,
    });
    if start > 0 {
        probe_request["from"] = json!(start);
    }
    let probe = encode_request("live probe", &probe_request)?;
    let reply = match require(session_persistence::METHOD_SESSION_READ, &probe) {
        Ok(reply) => reply,
        Err(error) if error.contains("is not live in this store") => return Ok(None),
        Err(error) => return Err(error),
    };
    let parsed = decode_reply("session read", &reply)?;
    let fields = log_fields(parsed)?;
    let LogFields {
        header,
        inherited_event_count,
        total,
        revision,
        events: legacy_events,
    } = fields;
    let Some(total) = total else {
        let events = legacy_events.unwrap_or_default();
        let (events, total) = legacy_tail("session read", events, start)?;
        return Ok(Some(SessionLog {
            header,
            inherited_event_count,
            events,
            total,
            revision,
        }));
    };
    let events = fetch_live_pages(id, PAGE_EVENTS, start, total, None, require)?;
    Ok(Some(SessionLog {
        header,
        inherited_event_count,
        events,
        total,
        revision,
    }))
}

/// Fetches the bounded event pages for one stored (cold) log.
fn fetch_cold_pages(
    id: &str,
    initial_page: u64,
    start: u64,
    total: u64,
    require: &mut RequireFn<'_>,
) -> Result<Vec<Value>, String> {
    if start > total {
        return Err(format!(
            "session cold read range {start}..{total} is outside the log (0..{total})"
        ));
    }
    let mut events = Vec::new();
    let mut from = start;
    let mut page = initial_page.min((total - start).max(1));
    while from < total {
        let to = from.saturating_add(page).min(total);
        let request = json!({ "id": id, "from": from, "to": to });
        let payload = encode_request("cold read", &request)?;
        let reply = match require(session_persistence::METHOD_PERSISTED_COLD_READ, &payload) {
            Ok(reply) => reply,
            Err(error) if page > 1 && is_reply_ceiling(&error) => {
                page = ((to - from) / 2).max(1);
                continue;
            }
            Err(error) => return Err(error),
        };
        let mut parsed = decode_reply("session cold read", &reply)?;
        let mut log = parsed
            .get_mut("log")
            .map(Value::take)
            .ok_or_else(|| "session cold read page reply requires a log object".to_owned())?;
        let Some(Value::Array(raw)) = log.get_mut("events").map(Value::take) else {
            return Err("session cold read page reply requires an events array".to_owned());
        };
        if raw.is_empty() {
            return Err(format!(
                "session cold read page {from}..{to} returned no events (total {total})"
            ));
        }
        let page_len = u64::try_from(raw.len()).map_err(|error| error.to_string())?;
        events.extend(raw);
        from = from.saturating_add(page_len);
    }
    if u64::try_from(events.len()).ok() != Some(total.saturating_sub(start)) {
        return Err(format!(
            "session cold read collected {} events, expected {}",
            events.len(),
            total.saturating_sub(start)
        ));
    }
    Ok(events)
}

/// Reads one stored (cold) balanced session log under the ABI reply ceiling.
///
/// Returns `Ok(None)` for the absent-log `{}` reply. The legacy full-reply
/// shape without `total` is returned as-is.
///
/// # Errors
///
/// Returns the request encode, wire, decode, range, or incomplete-page refusal.
pub fn read_cold_log(id: &str, require: &mut RequireFn<'_>) -> Result<Option<SessionLog>, String> {
    read_cold_log_from(id, 0, require)
}

/// Reads one stored (cold) balanced-only log starting at `start`.
///
/// # Errors
///
/// Returns the same refusal family as [`read_cold_log`].
pub fn read_cold_log_from(
    id: &str,
    start: u64,
    require: &mut RequireFn<'_>,
) -> Result<Option<SessionLog>, String> {
    let mut probe_request = json!({ "id": id, "includeEvents": false });
    if start > 0 {
        probe_request["from"] = json!(start);
    }
    let probe = encode_request("cold probe", &probe_request)?;
    let reply = require(session_persistence::METHOD_PERSISTED_COLD_READ, &probe)?;
    let mut parsed = decode_reply("session cold read", &reply)?;
    let Some(log) = parsed.get_mut("log").map(Value::take) else {
        return Ok(None);
    };
    let fields = log_fields(log)?;
    let LogFields {
        header,
        inherited_event_count,
        total,
        revision,
        events: legacy_events,
    } = fields;
    let Some(total) = total else {
        let events = legacy_events.unwrap_or_default();
        let (events, total) = legacy_tail("session cold read", events, start)?;
        return Ok(Some(SessionLog {
            header,
            inherited_event_count,
            events,
            total,
            revision,
        }));
    };
    let events = fetch_cold_pages(id, PAGE_EVENTS, start, total, require)?;
    Ok(Some(SessionLog {
        header,
        inherited_event_count,
        events,
        total,
        revision,
    }))
}

/// Reads one live session log projected to the named event types.
///
/// The peer applies the same `types` filter as `SESSION_READ` so a
/// tool-heavy session does not cross the wire whole; events are filtered
/// client-side as well for peers that ignore the field. The read pages
/// under the ABI reply ceiling like [`read_live_log`], and a legacy
/// full-reply peer still reports its raw balanced-log `total`.
///
/// # Errors
///
/// Returns the request encode, wire, decode, range, or incomplete-page
/// refusal; the store's `is not live in this store` refusal answers
/// `Ok(None)`.
pub fn read_live_log_filtered(
    id: &str,
    types: &[&str],
    require: &mut RequireFn<'_>,
) -> Result<Option<SessionLog>, String> {
    let probe_request = json!({
        "id": id,
        "includeEvents": false,
        "includeSurface": false,
        "types": types,
    });
    let probe = encode_request("live filtered probe", &probe_request)?;
    let reply = match require(session_persistence::METHOD_SESSION_READ, &probe) {
        Ok(reply) => reply,
        Err(error) if error.contains("is not live in this store") => return Ok(None),
        Err(error) => return Err(error),
    };
    let parsed = decode_reply("session read", &reply)?;
    let fields = log_fields(parsed)?;
    let LogFields {
        header,
        inherited_event_count,
        total,
        revision,
        events: legacy_events,
    } = fields;
    let Some(total) = total else {
        let events = legacy_events
            .ok_or_else(|| "session read reply requires an events array".to_owned())?;
        let (events, total) = legacy_tail("session read", events, 0)?;
        let events = filter_typed_events(events, types);
        return Ok(Some(SessionLog {
            header,
            inherited_event_count,
            events,
            total,
            revision,
        }));
    };
    let events = fetch_live_pages(id, PAGE_EVENTS, 0, total, Some(types), require)?;
    let events = filter_typed_events(events, types);
    Ok(Some(SessionLog {
        header,
        inherited_event_count,
        events,
        total,
        revision,
    }))
}

/// Reads one stored (cold) session log projected to the named event types.
///
/// This is a single request: a cold read decodes the whole stored artifact
/// in the peer, so paging a filtered cold log would pay that decode once
/// per page (the 2026-12-24 CPU regression: 66 full decodes of one large
/// log). The reply carries only the matching events; a reply that still
/// crosses the ABI ceiling fails loudly and the caller skips that session.
/// Events are filtered client-side as well for peers that ignore `types`.
///
/// # Errors
///
/// Returns the request encode, wire, or decode refusal, or a reply missing
/// the events array; an absent log answers `Ok(None)`.
pub fn read_cold_log_filtered(
    id: &str,
    types: &[&str],
    require: &mut RequireFn<'_>,
) -> Result<Option<SessionLog>, String> {
    let payload = encode_request("cold filtered read", &json!({ "id": id, "types": types }))?;
    let reply = require(session_persistence::METHOD_PERSISTED_COLD_READ, &payload)?;
    let mut parsed = decode_reply("session cold read", &reply)?;
    let Some(log) = parsed.get_mut("log").map(Value::take) else {
        return Ok(None);
    };
    let fields = log_fields(log)?;
    let LogFields {
        header,
        inherited_event_count,
        total,
        revision,
        events: raw_events,
    } = fields;
    let Some(total) = total else {
        let events = raw_events
            .ok_or_else(|| "session cold read reply requires an events array".to_owned())?;
        let (events, total) = legacy_tail("session cold read", events, 0)?;
        let events = filter_typed_events(events, types);
        return Ok(Some(SessionLog {
            header,
            inherited_event_count,
            events,
            total,
            revision,
        }));
    };
    let events =
        raw_events.ok_or_else(|| "session cold read reply requires an events array".to_owned())?;
    let events = filter_typed_events(events, types);
    Ok(Some(SessionLog {
        header,
        inherited_event_count,
        events,
        total,
        revision,
    }))
}

/// Reads one live session log's matching events from `start` on.
///
/// One request: the peer applies `types` to the `[start, total)` slice and
/// returns the filtered events plus `total`; a legacy peer that ignores
/// `types` or omits `total` is sliced from `start` and filtered locally.
/// The subagent catalog poll rides this face so a descendant's appended
/// transcript (tool results included) no longer crosses the wire once per
/// poll just to fold the sparse `subagent/catalog` rows.
///
/// # Errors
///
/// Returns the request encode, wire, decode, range, or missing-events
/// refusal; the store's `is not live in this store` refusal answers
/// `Ok(None)`.
pub fn read_live_log_from_filtered(
    id: &str,
    start: u64,
    types: &[&str],
    require: &mut RequireFn<'_>,
) -> Result<Option<SessionLog>, String> {
    let payload = encode_request(
        "live filtered read",
        &json!({
            "id": id,
            "from": start,
            "includeSurface": false,
            "types": types,
        }),
    )?;
    let reply = match require(session_persistence::METHOD_SESSION_READ, &payload) {
        Ok(reply) => reply,
        Err(error) if error.contains("is not live in this store") => return Ok(None),
        Err(error) => return Err(error),
    };
    let parsed = decode_reply("session read", &reply)?;
    let fields = log_fields(parsed)?;
    let LogFields {
        header,
        inherited_event_count,
        total,
        revision,
        events: raw_events,
    } = fields;
    let Some(total) = total else {
        let events =
            raw_events.ok_or_else(|| "session read reply requires an events array".to_owned())?;
        let (events, total) = legacy_tail("session read", events, start)?;
        let events = filter_typed_events(events, types);
        return Ok(Some(SessionLog {
            header,
            inherited_event_count,
            events,
            total,
            revision,
        }));
    };
    let events =
        raw_events.ok_or_else(|| "session read reply requires an events array".to_owned())?;
    let events = filter_typed_events(events, types);
    Ok(Some(SessionLog {
        header,
        inherited_event_count,
        events,
        total,
        revision,
    }))
}

/// Reads one stored (cold) session log's matching events from `start` on.
///
/// One request with `from` and `types`: the peer slices and filters in the
/// same decode pass (the single-shot cold-filtered judgment), so a
/// descendant poll never decodes a large cold transcript per page.
///
/// # Errors
///
/// Returns the request encode, wire, decode, range, or missing-events
/// refusal; an absent log answers `Ok(None)`.
pub fn read_cold_log_from_filtered(
    id: &str,
    start: u64,
    types: &[&str],
    require: &mut RequireFn<'_>,
) -> Result<Option<SessionLog>, String> {
    let payload = encode_request(
        "cold filtered read",
        &json!({ "id": id, "from": start, "types": types }),
    )?;
    let reply = require(session_persistence::METHOD_PERSISTED_COLD_READ, &payload)?;
    let mut parsed = decode_reply("session cold read", &reply)?;
    let Some(log) = parsed.get_mut("log").map(Value::take) else {
        return Ok(None);
    };
    let fields = log_fields(log)?;
    let LogFields {
        header,
        inherited_event_count,
        total,
        revision,
        events: raw_events,
    } = fields;
    let Some(total) = total else {
        let events = raw_events
            .ok_or_else(|| "session cold read reply requires an events array".to_owned())?;
        let (events, total) = legacy_tail("session cold read", events, start)?;
        let events = filter_typed_events(events, types);
        return Ok(Some(SessionLog {
            header,
            inherited_event_count,
            events,
            total,
            revision,
        }));
    };
    let events =
        raw_events.ok_or_else(|| "session cold read reply requires an events array".to_owned())?;
    let events = filter_typed_events(events, types);
    Ok(Some(SessionLog {
        header,
        inherited_event_count,
        events,
        total,
        revision,
    }))
}

/// Narrows raw event values to the named wire `type` values.
fn filter_typed_events(events: Vec<Value>, types: &[&str]) -> Vec<Value> {
    events
        .into_iter()
        .filter(|event| {
            event
                .get("type")
                .and_then(Value::as_str)
                .is_some_and(|kind| types.contains(&kind))
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::{
        read_cold_log, read_cold_log_filtered, read_cold_log_from, read_live_log,
        read_live_log_filtered, read_live_log_from,
    };
    use crate::services::session_persistence as fr_wire_services;
    use serde_json::{Value, json};
    use std::collections::VecDeque;

    fn event(seq: u64) -> Value {
        json!({
            "type": "user/message",
            "seq": seq,
            "time": seq,
            "data": { "role": "user", "id": format!("m-{seq}") },
        })
    }

    #[test]
    fn live_read_pages_until_total_and_accepts_legacy_reply() {
        let all: Vec<Value> = (0..130).map(event).collect();
        let mut queue: VecDeque<Value> = VecDeque::new();
        queue.push_back(
            json!({"header": {"id": "s1"}, "inheritedEventCount": 0, "total": 130, "events": []}),
        );
        queue.push_back(json!({"events": all[..128], "total": 130}));
        queue.push_back(json!({"events": all[128..], "total": 130}));
        let mut payloads = Vec::new();
        let mut require = |method: u32, payload: &[u8]| {
            assert_eq!(method, fr_wire_services::METHOD_SESSION_READ);
            let parsed: Value = serde_json::from_slice(payload).expect("payload json");
            payloads.push(parsed);
            Ok(
                serde_json::to_vec(&queue.pop_front().expect("scripted reply"))
                    .expect("reply json"),
            )
        };
        let log = read_live_log("s1", &mut require)
            .expect("live read")
            .expect("live session");
        assert_eq!(log.events.len(), 130);
        assert_eq!(log.total, 130);
        assert_eq!(log.header, Some(json!({"id": "s1"})));
        assert_eq!(payloads[0]["includeEvents"], json!(false));
        assert_eq!(payloads[1]["from"], json!(0));
        assert_eq!(payloads[1]["to"], json!(128));
        assert_eq!(payloads[2]["from"], json!(128));
        assert_eq!(payloads[2]["to"], json!(130));

        let mut legacy = |_method: u32, _payload: &[u8]| {
            Ok(serde_json::to_vec(&json!({"events": [event(0)]})).expect("legacy"))
        };
        let log = read_live_log("s1", &mut legacy)
            .expect("legacy read")
            .expect("live");
        assert_eq!(log.events.len(), 1);
        assert_eq!(log.total, 1);
    }

    #[test]
    fn live_read_from_start_fetches_only_the_requested_tail() {
        let all: Vec<Value> = (0..140).map(event).collect();
        let mut queue: VecDeque<Value> = VecDeque::new();
        queue.push_back(
            json!({"header": {"id": "s1"}, "inheritedEventCount": 0, "total": 140, "events": []}),
        );
        queue.push_back(json!({"events": all[128..], "total": 140}));
        let mut payloads = Vec::new();
        let mut require = |method: u32, payload: &[u8]| {
            assert_eq!(method, fr_wire_services::METHOD_SESSION_READ);
            let parsed: Value = serde_json::from_slice(payload).expect("payload json");
            payloads.push(parsed);
            Ok(
                serde_json::to_vec(&queue.pop_front().expect("scripted reply"))
                    .expect("reply json"),
            )
        };
        let log = read_live_log_from("s1", 128, &mut require)
            .expect("tail read")
            .expect("live session");
        assert_eq!(log.events.len(), 12);
        assert_eq!(log.total, 140);
        assert_eq!(payloads[0]["from"], json!(128));
        assert_eq!(payloads[1]["from"], json!(128));
        assert_eq!(payloads[1]["to"], json!(140));
    }

    #[test]
    fn cold_read_from_start_fetches_only_the_requested_tail() {
        let all: Vec<Value> = (0..140).map(event).collect();
        let mut queue: VecDeque<Value> = VecDeque::new();
        queue.push_back(json!({"log": {
            "header": {"id": "s1"},
            "inheritedEventCount": 0,
            "total": 140,
            "revision": "rev-1",
            "events": []
        }}));
        queue.push_back(json!({"log": {"events": all[128..]}}));
        let mut payloads = Vec::new();
        let mut require = |method: u32, payload: &[u8]| {
            assert_eq!(method, fr_wire_services::METHOD_PERSISTED_COLD_READ);
            let parsed: Value = serde_json::from_slice(payload).expect("payload json");
            payloads.push(parsed);
            Ok(
                serde_json::to_vec(&queue.pop_front().expect("scripted reply"))
                    .expect("reply json"),
            )
        };
        let log = read_cold_log_from("s1", 128, &mut require)
            .expect("cold tail read")
            .expect("stored session");
        assert_eq!(log.events.len(), 12);
        assert_eq!(log.total, 140);
        assert_eq!(log.revision.as_deref(), Some("rev-1"));
        assert_eq!(payloads[0]["from"], json!(128));
        assert_eq!(payloads[1]["from"], json!(128));
        assert_eq!(payloads[1]["to"], json!(140));
    }

    #[test]
    fn tail_reads_slice_legacy_replies_and_refuse_starts_beyond_the_log() {
        let mut legacy_live = |_method: u32, _payload: &[u8]| {
            Ok(
                serde_json::to_vec(&json!({"events": [event(0), event(1), event(2)]}))
                    .expect("legacy reply"),
            )
        };
        let log = read_live_log_from("s1", 1, &mut legacy_live)
            .expect("legacy live tail")
            .expect("live");
        assert_eq!(log.total, 3);
        assert_eq!(log.events.len(), 2);
        assert_eq!(log.events[0]["seq"], json!(1));

        let mut legacy_cold = |_method: u32, _payload: &[u8]| {
            Ok(
                serde_json::to_vec(&json!({"log": {"events": [event(0), event(1), event(2)]}}))
                    .expect("legacy reply"),
            )
        };
        let log = read_cold_log_from("s1", 1, &mut legacy_cold)
            .expect("legacy cold tail")
            .expect("stored");
        assert_eq!(log.total, 3);
        assert_eq!(log.events.len(), 2);
        assert_eq!(log.events[0]["seq"], json!(1));

        let mut legacy_beyond = |_method: u32, _payload: &[u8]| {
            Ok(serde_json::to_vec(&json!({"events": [event(0)]})).expect("legacy reply"))
        };
        let error = read_live_log_from("s1", 2, &mut legacy_beyond)
            .expect_err("a legacy start beyond the log refuses");
        assert!(error.contains("session read range 2..1"), "{error}");

        let mut cold_beyond = |_method: u32, payload: &[u8]| {
            let parsed: Value = serde_json::from_slice(payload).expect("payload json");
            assert_eq!(parsed["from"], json!(5));
            Ok(serde_json::to_vec(&json!({"log": {
                "header": {"id": "s1"},
                "inheritedEventCount": 0,
                "total": 3,
                "events": []
            }}))
            .expect("probe reply"))
        };
        let error = read_cold_log_from("s1", 5, &mut cold_beyond)
            .expect_err("a cold start beyond the log refuses");
        assert!(error.contains("session cold read range 5..3"), "{error}");
    }

    #[test]
    fn live_read_returns_none_for_not_live_and_shrinks_on_ceiling() {
        let mut absent = |_method: u32, _payload: &[u8]| {
            Err("session \"s1\" is not live in this store".to_owned())
        };
        assert_eq!(read_live_log("s1", &mut absent).expect("absence"), None);

        let all: Vec<Value> = (0..200).map(event).collect();
        let mut first = true;
        let mut require = |_method: u32, payload: &[u8]| {
            let parsed: Value = serde_json::from_slice(payload).expect("payload json");
            if parsed.get("includeEvents") == Some(&json!(false)) {
                return Ok(serde_json::to_vec(&json!({
                    "header": {"id": "s1"}, "total": 200, "events": []
                }))
                .expect("probe"));
            }
            if first {
                first = false;
                return Err(
                    "dylib call(method=9) output exceeds the 16777216 byte ABI reply ceiling"
                        .to_owned(),
                );
            }
            let from = usize::try_from(parsed["from"].as_u64().expect("from"))
                .expect("test page from fits usize");
            let to = usize::try_from(parsed["to"].as_u64().expect("to"))
                .expect("test page to fits usize");
            Ok(serde_json::to_vec(&json!({"events": all[from..to]})).expect("page"))
        };
        let log = read_live_log("s1", &mut require)
            .expect("paged read")
            .expect("live");
        assert_eq!(log.events.len(), 200);
    }

    #[test]
    fn cold_read_pages_and_returns_none_for_absent_log() {
        let all: Vec<Value> = (0..3).map(event).collect();
        let mut queue: VecDeque<Value> = VecDeque::new();
        queue.push_back(
            json!({"log": {"header": {"id": "s1"}, "inheritedEventCount": 1, "total": 3, "events": []}}),
        );
        queue.push_back(json!({"log": {"events": all}}));
        let mut require = |method: u32, payload: &[u8]| {
            assert_eq!(method, fr_wire_services::METHOD_PERSISTED_COLD_READ);
            let parsed: Value = serde_json::from_slice(payload).expect("payload json");
            if queue.len() == 1 {
                assert_eq!(parsed["from"], json!(0));
                assert_eq!(parsed["to"], json!(3));
            }
            Ok(
                serde_json::to_vec(&queue.pop_front().expect("scripted reply"))
                    .expect("reply json"),
            )
        };
        let log = read_cold_log("s1", &mut require)
            .expect("cold read")
            .expect("stored");
        assert_eq!(log.events.len(), 3);
        assert_eq!(log.inherited_event_count, 1);

        let mut absent =
            |_method: u32, _payload: &[u8]| Ok(serde_json::to_vec(&json!({})).expect("absence"));
        assert_eq!(read_cold_log("gone", &mut absent).expect("absence"), None);
    }

    #[test]
    fn filtered_reads_project_to_the_requested_types() {
        let mut payloads = Vec::new();
        let mut live = |method: u32, payload: &[u8]| {
            assert_eq!(method, fr_wire_services::METHOD_SESSION_READ);
            let parsed: Value = serde_json::from_slice(payload).expect("payload json");
            payloads.push(parsed);
            Ok(serde_json::to_vec(&json!({
                "header": {"id": "s1"},
                "inheritedEventCount": 2,
                "total": 7,
                "events": [
                    event(0),
                    {"type": "tool/result", "seq": 1, "time": 1, "data": {}}
                ]
            }))
            .expect("reply"))
        };
        let log = read_live_log_filtered("s1", &["user/message"], &mut live)
            .expect("live filtered read")
            .expect("live session");
        assert_eq!(payloads[0]["types"], json!(["user/message"]));
        assert_eq!(log.events.len(), 1);
        assert_eq!(log.events[0]["type"], json!("user/message"));
        assert_eq!(log.total, 7);
        assert_eq!(log.inherited_event_count, 2);

        let mut legacy = |_method: u32, _payload: &[u8]| {
            Ok(serde_json::to_vec(&json!({
                "events": [
                    event(0),
                    {"type": "tool/result", "seq": 1, "time": 1, "data": {}}
                ]
            }))
            .expect("legacy reply"))
        };
        let log = read_live_log_filtered("s1", &["user/message"], &mut legacy)
            .expect("legacy filtered read")
            .expect("live session");
        assert_eq!(log.events.len(), 1);
        assert_eq!(log.total, 2, "total stays the raw balanced-log length");

        let mut cold = |method: u32, payload: &[u8]| {
            assert_eq!(method, fr_wire_services::METHOD_PERSISTED_COLD_READ);
            let parsed: Value = serde_json::from_slice(payload).expect("payload json");
            assert_eq!(parsed["types"], json!(["user/message"]));
            Ok(serde_json::to_vec(&json!({"log": {
                "header": {"id": "s1"},
                "inheritedEventCount": 0,
                "total": 4,
                "revision": "rev-9",
                "events": [event(0)]
            }}))
            .expect("reply"))
        };
        let log = read_cold_log_filtered("s1", &["user/message"], &mut cold)
            .expect("cold filtered read")
            .expect("stored session");
        assert_eq!(log.events.len(), 1);
        assert_eq!(log.total, 4);
        assert_eq!(log.revision.as_deref(), Some("rev-9"));

        let mut absent =
            |_method: u32, _payload: &[u8]| Ok(serde_json::to_vec(&json!({})).expect("absence"));
        assert_eq!(
            read_cold_log_filtered("gone", &["user/message"], &mut absent).expect("absence"),
            None
        );

        let mut not_live = |_method: u32, _payload: &[u8]| {
            Err("session \"s1\" is not live in this store".to_owned())
        };
        assert_eq!(
            read_live_log_filtered("s1", &["user/message"], &mut not_live).expect("not live"),
            None
        );

        let mut malformed = |_method: u32, _payload: &[u8]| {
            Ok(serde_json::to_vec(&json!({"header": {"id": "s1"}})).expect("malformed reply"))
        };
        let error = read_live_log_filtered("s1", &["user/message"], &mut malformed)
            .expect_err("a reply without events refuses");
        assert!(error.contains("requires an events array"), "{error}");

        let mut legacy_cold = |_method: u32, _payload: &[u8]| {
            Ok(serde_json::to_vec(&json!({"log": {"events": [
                event(0),
                {"type": "tool/result", "seq": 1, "time": 1, "data": {}}
            ]}}))
            .expect("legacy reply"))
        };
        let log = read_cold_log_filtered("s1", &["user/message"], &mut legacy_cold)
            .expect("legacy cold filtered read")
            .expect("stored session");
        assert_eq!(log.events.len(), 1);
        assert_eq!(log.total, 2);

        let mut malformed_cold = |_method: u32, _payload: &[u8]| {
            Ok(
                serde_json::to_vec(&json!({"log": {"header": {"id": "s1"}}}))
                    .expect("malformed reply"),
            )
        };
        let error = read_cold_log_filtered("s1", &["user/message"], &mut malformed_cold)
            .expect_err("a cold reply without events refuses");
        assert!(error.contains("requires an events array"), "{error}");
    }

    #[test]
    fn filtered_live_read_pages_past_empty_filtered_pages_and_shrinks_on_ceiling() {
        let all: Vec<Value> = (0..130)
            .map(|seq| {
                json!({
                    "type": if seq == 129 { "user/message" } else { "tool/result" },
                    "seq": seq,
                    "time": seq,
                    "data": {},
                })
            })
            .collect();
        let mut first_page = true;
        let mut payloads = Vec::new();
        let mut require = |method: u32, payload: &[u8]| {
            assert_eq!(method, fr_wire_services::METHOD_SESSION_READ);
            let parsed: Value = serde_json::from_slice(payload).expect("payload json");
            payloads.push(parsed.clone());
            assert_eq!(parsed["types"], json!(["user/message"]));
            if parsed.get("includeEvents") == Some(&json!(false)) {
                return Ok(serde_json::to_vec(&json!({
                    "header": {"id": "s1"},
                    "total": 130,
                    "events": []
                }))
                .expect("probe"));
            }
            let from = usize::try_from(parsed["from"].as_u64().expect("from"))
                .expect("test page from fits usize");
            let to = usize::try_from(parsed["to"].as_u64().expect("to"))
                .expect("test page to fits usize");
            if first_page && to - from > 64 {
                first_page = false;
                return Err(
                    "dylib call(method=9) output exceeds the 16777216 byte ABI reply ceiling"
                        .to_owned(),
                );
            }
            let matching: Vec<Value> = all[from..to]
                .iter()
                .filter(|event| event["type"] == json!("user/message"))
                .cloned()
                .collect();
            Ok(serde_json::to_vec(&json!({"events": matching})).expect("page"))
        };
        let log = read_live_log_filtered("s1", &["user/message"], &mut require)
            .expect("filtered paged read")
            .expect("live");
        assert_eq!(log.events.len(), 1);
        assert_eq!(log.events[0]["seq"], json!(129));
        assert_eq!(log.total, 130);
        assert_eq!(payloads[1]["to"], json!(128));
        assert_eq!(payloads[2]["to"], json!(64), "ceiling shrinks the page");
        assert_eq!(payloads[4]["from"], json!(128));
    }

    #[test]
    fn filtered_cold_read_is_one_shot_so_one_log_decodes_once() {
        let mut calls = 0_u32;
        let mut payloads = Vec::new();
        let mut require = |method: u32, payload: &[u8]| {
            calls += 1;
            assert_eq!(method, fr_wire_services::METHOD_PERSISTED_COLD_READ);
            let parsed: Value = serde_json::from_slice(payload).expect("payload json");
            payloads.push(parsed.clone());
            assert_eq!(parsed["types"], json!(["user/message"]));
            assert!(parsed.get("from").is_none());
            assert!(parsed.get("to").is_none());
            assert!(parsed.get("includeEvents").is_none());
            // The peer filters; an older peer ignoring `types` still gets
            // narrowed client-side.
            Ok(serde_json::to_vec(&json!({"log": {
                "header": {"id": "s1"},
                "total": 130,
                "revision": "rev-1",
                "events": [
                    {"type": "tool/result", "seq": 0, "time": 0, "data": {}},
                    {"type": "user/message", "seq": 1, "time": 1, "data": {}},
                    {"type": "user/message", "seq": 129, "time": 129, "data": {}}
                ]
            }}))
            .expect("filtered reply"))
        };
        let log = read_cold_log_filtered("s1", &["user/message"], &mut require)
            .expect("filtered cold read")
            .expect("stored");
        assert_eq!(calls, 1, "cold filtered read must be a single request");
        assert_eq!(payloads.len(), 1);
        assert_eq!(log.events.len(), 2);
        assert_eq!(log.events[0]["seq"], json!(1));
        assert_eq!(log.events[1]["seq"], json!(129));
        assert_eq!(log.total, 130);
        assert_eq!(log.revision.as_deref(), Some("rev-1"));
    }

    #[test]
    fn filtered_tail_reads_are_one_shot_and_start_at_the_requested_index() {
        let mut live_payload = Value::Null;
        let mut live = |method: u32, payload: &[u8]| {
            assert_eq!(method, fr_wire_services::METHOD_SESSION_READ);
            live_payload = serde_json::from_slice(payload).expect("payload json");
            Ok(serde_json::to_vec(&json!({
                "header": {"id": "s1"},
                "inheritedEventCount": 0,
                "total": 10,
                "events": [
                    {"type": "tool/result", "seq": 8, "time": 8, "data": {}},
                    {"type": "subagent/catalog", "seq": 9, "time": 9, "data": {}}
                ]
            }))
            .expect("live reply"))
        };
        let log = super::read_live_log_from_filtered("s1", 7, &["subagent/catalog"], &mut live)
            .expect("live filtered tail")
            .expect("live session");
        assert_eq!(live_payload["from"], json!(7));
        assert_eq!(live_payload["types"], json!(["subagent/catalog"]));
        assert!(live_payload.get("to").is_none());
        assert_eq!(live_payload["includeSurface"], json!(false));
        assert_eq!(log.total, 10);
        assert_eq!(log.events.len(), 1);
        assert_eq!(log.events[0]["seq"], json!(9));

        let mut cold_payload = Value::Null;
        let mut cold = |method: u32, payload: &[u8]| {
            assert_eq!(method, fr_wire_services::METHOD_PERSISTED_COLD_READ);
            cold_payload = serde_json::from_slice(payload).expect("payload json");
            Ok(serde_json::to_vec(&json!({"log": {
                "header": {"id": "s1"},
                "inheritedEventCount": 0,
                "total": 10,
                "revision": "rev-2",
                "events": [
                    {"type": "subagent/catalog", "seq": 9, "time": 9, "data": {}}
                ]
            }}))
            .expect("cold reply"))
        };
        let log = super::read_cold_log_from_filtered("s1", 7, &["subagent/catalog"], &mut cold)
            .expect("cold filtered tail")
            .expect("stored session");
        assert_eq!(cold_payload["from"], json!(7));
        assert_eq!(cold_payload["types"], json!(["subagent/catalog"]));
        assert!(cold_payload.get("to").is_none());
        assert_eq!(log.total, 10);
        assert_eq!(log.events.len(), 1);
        assert_eq!(log.revision.as_deref(), Some("rev-2"));
    }
}
