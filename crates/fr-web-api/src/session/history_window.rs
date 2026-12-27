//! The windowed history read face (the WEB-01 repair): bounded `[from, to)`
//! windows over the live and stored persisted reads instead of full-log
//! reads.
//!
//! A full-log read reply crosses the host's ABI reply ceiling, and the
//! host's grow-retry protocol re-executes the whole decode per attempt —
//! minutes of API-wide lockup on a large session. The windowed face keeps
//! every call bounded:
//!
//! - a header probe answers `{total, header, inheritedEventCount}` with no
//!   event payload;
//! - a fixed-size counting walk locates the pagination boundary seq;
//! - the serving range `[boundary, end)` is fetched in forward pages of the
//!   same bounded size, halving on an ABI reply-ceiling refusal (the
//!   fr-wire `fetch_cold_pages` protocol), and paginated once over the
//!   assembly.
//!
//! A page whose assembled answer still exceeds the ceiling cannot be
//! delivered through a unary RPC at all: the walk refuses loudly with the
//! narrowing guidance instead of feeding the retry storm. `page`/`follow`
//! in the parent module ride this face for both live sessions (the
//! `SESSION_READ` window) and stored sessions (the paged
//! `PERSISTED_COLD_READ` window).

use serde_json::{Value, json};

use super::Services;
use fr_wire::services::{agent, session_persistence};
use fr_wire::session_read::is_reply_ceiling;

/// Which persisted read serves the windows: the in-memory live log (its
/// rows are the live cut, closers already committed on resume) or the
/// stored cold log (the cached decode, interrupted-turn closers
/// synthesized per read).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum HistoryFace {
    Live,
    Stored,
}

/// One window reply: the balanced-log slice `[from, to)` plus the totals
/// the probe needs. Shape violations are refusals, never defaults (绝不
/// 伪造业务值): a missing `total` or `events` array is a read-face fault.
pub(super) struct HistoryWindow {
    pub(super) header: Value,
    pub(super) inherited_event_count: u64,
    pub(super) total: u64,
    pub(super) events: Vec<Value>,
}

/// The per-call window size: bounded replies keep every read under the
/// host's ABI reply ceiling for any sane row sizes, and the counting walk
/// reaches even a quota-starved log in bounded calls.
const WINDOW_EVENTS: u64 = 512;

/// Whether the agent registry holds a live session for the id (the same
/// probe the listing rides): a live session's windows read the in-memory
/// `SESSION_READ` face, whose persisted counterpart would lag the live
/// cut. A probe failure is a genuine agent-service fault, not "not live"
/// (the `projection_baseline` precedent).
pub(super) fn session_is_live(services: &dyn Services, session_id: &str) -> Result<bool, String> {
    let reply = services.call(
        agent::SERVICE_NAME,
        agent::METHOD_LIVE_SET,
        &json!({ "sessionIds": [session_id] }),
    )?;
    let live = reply.get("live").cloned().unwrap_or_else(|| json!({}));
    Ok(live
        .get(session_id)
        .and_then(Value::as_bool)
        .unwrap_or(false))
}

/// The balanced log's cursor: the highest event seq (-1 for an empty log).
pub(super) fn cursor_of_total(total: u64) -> i64 {
    i64::try_from(total).unwrap_or(-1).saturating_sub(1)
}

/// The exclusive top index of one page (dsh
/// `SessionLogOffset(Math.min(throughSeq + 1, ...))`): `throughSeq=-1` is
/// the empty-prefix cut (`end=0`), so the page carries no record.
pub(super) fn page_end(through: i64, before_seq: Option<i64>) -> usize {
    let ceiling = usize::try_from(through.saturating_add(1).max(0)).unwrap_or(0);
    before_seq.map_or(ceiling, |before| {
        usize::try_from(before.max(0))
            .unwrap_or(usize::MAX)
            .min(ceiling)
    })
}

/// Reads one window of the face's balanced log. Absence answers `None`:
/// the stored face's legacy empty object, or the live face's
/// `is not live in this store` refusal (a session disposed between the
/// liveness probe and this read).
pub(super) fn face_window(
    services: &dyn Services,
    face: HistoryFace,
    session_id: &str,
    from: u64,
    to: u64,
) -> Result<Option<HistoryWindow>, String> {
    let (payload, method) = match face {
        HistoryFace::Live => (
            json!({ "id": session_id, "from": from, "to": to }),
            session_persistence::METHOD_SESSION_READ,
        ),
        HistoryFace::Stored => (
            json!({ "id": session_id, "from": from, "to": to }),
            session_persistence::METHOD_PERSISTED_COLD_READ,
        ),
    };
    let reply = match services.call(session_persistence::SERVICE_NAME, method, &payload) {
        Ok(reply) => reply,
        Err(error) if face == HistoryFace::Live && error.contains("is not live in this store") => {
            return Ok(None);
        }
        Err(error) => return Err(error),
    };
    // The stored paged arm wraps in `log` and answers the legacy empty
    // object for an absent session; the live read answers at the top.
    let log = match face {
        HistoryFace::Stored => match reply.get("log") {
            Some(log) => log,
            None => return Ok(None),
        },
        HistoryFace::Live => &reply,
    };
    let Some(events) = log.get("events").filter(|events| events.is_array()) else {
        return Err("history window reply requires an events array".to_owned());
    };
    let Some(total) = log.get("total").and_then(Value::as_u64) else {
        return Err("history window reply requires the balanced total".to_owned());
    };
    Ok(Some(HistoryWindow {
        header: log.get("header").cloned().unwrap_or(Value::Null),
        inherited_event_count: log
            .get("inheritedEventCount")
            .and_then(Value::as_u64)
            .unwrap_or(0),
        total,
        events: events.as_array().cloned().unwrap_or_default(),
    }))
}

/// Reads the opening probe for a page/follow call. A live-face refusal
/// (`is not live in this store`, a session disposed between the liveness
/// probe and this read) falls back to the stored cold face instead of
/// reporting the session absent.
pub(super) fn probe_window(
    services: &dyn Services,
    face: HistoryFace,
    session_id: &str,
) -> Result<Option<(HistoryFace, HistoryWindow)>, String> {
    match face_window(services, face, session_id, 0, 0)? {
        Some(window) => Ok(Some((face, window))),
        None if face == HistoryFace::Live => {
            Ok(
                face_window(services, HistoryFace::Stored, session_id, 0, 0)?
                    .map(|window| (HistoryFace::Stored, window)),
            )
        }
        None => Ok(None),
    }
}

/// Fetches `[from, to)` of the face's balanced log in bounded forward
/// pages, halving the page on an ABI reply-ceiling refusal (the fr-wire
/// `fetch_cold_pages` protocol) until it fits or a single event proves the
/// range undeliverable.
fn fetch_range(
    services: &dyn Services,
    face: HistoryFace,
    session_id: &str,
    mut from: u64,
    to: u64,
) -> Result<Vec<Value>, String> {
    let mut rows = Vec::new();
    let mut page = WINDOW_EVENTS.min(to.saturating_sub(from)).max(1);
    while from < to {
        match face_window(
            services,
            face,
            session_id,
            from,
            from.saturating_add(page).min(to),
        ) {
            Ok(Some(window)) => {
                let fetched = window.events.len() as u64;
                rows.extend(window.events);
                from += fetched.max(1);
            }
            // Absence mid-range is a store fault (the probe saw the log).
            Ok(None) => return Err("history window read lost the session".to_owned()),
            Err(error) if page > 1 && is_reply_ceiling(&error) => {
                page = (page / 2).max(1);
            }
            Err(error) => return Err(error),
        }
    }
    Ok(rows)
}

/// One stored or live session's page read: the header, the log cursor, and
/// the message-aligned records (the dsh `page` over a persisted log).
pub(super) struct HistoryPage {
    pub(super) header: Value,
    pub(super) cursor: i64,
    pub(super) records: Vec<Value>,
    pub(super) has_more: bool,
    /// The latest `request/header` event before the window (the tool schema
    /// seed for a windowed snapshot that starts mid-session). The trajectory
    /// `callSchemas` map needs the request header even when the window cut
    /// omitted it.
    pub(super) request_header: Option<Value>,
}

/// Reads one session's history page through bounded windows. The caller
/// has already probed the header and validated the address.
///
/// Phase A marches fixed-size counting blocks downward from `end`,
/// retaining only the counters and the rule boundary's seq — the same walk
/// `paginate` runs, applied to discarded rows, so a quota-starved log
/// costs bounded calls instead of one unbounded reply. Phase B fetches
/// `[boundary, end)` in the same bounded pages and paginates once over the
/// assembly; a quota boundary's `sourceEventSeqs` group reaching below the
/// assembly lowers it and refetches (the cut keeps a projected message's
/// sources).
#[expect(
    clippy::too_many_arguments,
    reason = "the page/follow pair shares the exact window shape; grouping would hide the one-to-one dsh mapping"
)]
pub(super) fn history_page(
    services: &dyn Services,
    face: HistoryFace,
    session_id: &str,
    probe: &HistoryWindow,
    through: i64,
    before_seq: Option<i64>,
    max_messages: usize,
    turn_window: Option<TurnWindow>,
) -> Result<HistoryPage, String> {
    let cursor = cursor_of_total(probe.total);
    let end = page_end(through, before_seq).min(usize::try_from(probe.total).unwrap_or(0));
    if end == 0 {
        return Ok(HistoryPage {
            header: probe.header.clone(),
            cursor,
            records: Vec::new(),
            has_more: false,
            request_header: None,
        });
    }
    let boundary = count_boundary(services, face, session_id, end, max_messages, turn_window)?;
    // The serving assembly starts at or below the rule boundary (the
    // boundary row itself must be present for the group cut).
    let mut start = boundary;
    loop {
        let rows = fetch_range(services, face, session_id, start, end as u64)?;
        let (records, has_more, boundary_min) =
            paginate(&rows, rows.len(), max_messages, turn_window, start);
        // A quota cut whose group reaches below the assembly lowers it.
        let Some(min_source) = boundary_min.filter(|min_source| *min_source < start) else {
            // The window rule bounds the message COUNT, not the bytes between
            // cuts; a byte-heavy window (multi-MB tool outputs inside 500
            // messages) would cross the kernel reply ceiling on the assembled
            // reply. Trim to the serialized budget, keeping the round-aligned
            // head — the tail window and `has_more` stay the wire truth.
            let (records, trimmed) = trim_to_reply_budget(records);
            let request_header = if records_have_tool_calls(&records) {
                latest_request_header(services, face, session_id, start)?
            } else {
                None
            };
            return Ok(HistoryPage {
                header: probe.header.clone(),
                cursor,
                records,
                has_more: has_more || trimmed,
                request_header,
            });
        };
        start = min_source;
    }
}

/// Whether one assembled window carries a tool call whose schema the
/// trajectory inspector needs (the `request/header` seed is only read then).
fn records_have_tool_calls(records: &[Value]) -> bool {
    records.iter().any(|record| {
        matches!(
            record.pointer("/event/type").and_then(Value::as_str),
            Some("tool/call" | "tool/ptc-dispatch" | "tool/ptc-dispatch-start")
        )
    })
}

/// The latest `request/header` event before `before`, scanning backward in
/// bounded windows. A windowed snapshot that starts mid-session may omit the
/// initial request header (fr logs it once, at the first request), so the
/// trajectory schema map would otherwise be empty for every loaded tool call.
fn latest_request_header(
    services: &dyn Services,
    face: HistoryFace,
    session_id: &str,
    before: u64,
) -> Result<Option<Value>, String> {
    let mut end = before;
    while end > 0 {
        let from = end.saturating_sub(WINDOW_EVENTS);
        let rows = fetch_range(services, face, session_id, from, end)?;
        for event in rows.iter().rev() {
            if event.get("type").and_then(Value::as_str) == Some("request/header") {
                return Ok(Some(event.clone()));
            }
        }
        end = from;
    }
    Ok(None)
}

/// The serialized-records budget for one assembled history reply: half the
/// kernel's 16 MiB ABI ceiling, leaving the envelope (header, cursor,
/// projections, frame wrapper) the remainder.
const RECORDS_REPLY_BUDGET_BYTES: usize = 8 * 1024 * 1024;

/// Trim assembled records so their serialized form fits the reply budget.
/// The walk runs backward accumulating per-record sizes and lands on the
/// nearest `turn/start` whose suffix still fits (the WEB-04 round-aligned
/// head); without any fitting `turn/start` it drops the budget-breaking
/// record and everything older. The newest record always survives. Returns
/// the kept slice and whether a trim happened (the caller then reports
/// `has_more` — history below the trim exists by construction).
fn trim_to_reply_budget(mut records: Vec<Value>) -> (Vec<Value>, bool) {
    let Some(last) = records.len().checked_sub(1) else {
        return (records, false);
    };
    let mut total = 0usize;
    let mut aligned_cut: Option<usize> = None;
    let mut cut = 0usize;
    for index in (0..records.len()).rev() {
        let serialized = serde_json::to_vec(&records[index]).map_or(0, |bytes| bytes.len());
        total += serialized;
        if total > RECORDS_REPLY_BUDGET_BYTES {
            // This record breaks the budget: keep from the last fitting
            // `turn/start`, or (none seen) from the record after this one
            // (clamped so the newest record always survives).
            cut = aligned_cut.unwrap_or(index + 1).min(last);
            break;
        }
        if records[index]
            .pointer("/event/type")
            .and_then(Value::as_str)
            == Some("turn/start")
        {
            aligned_cut = Some(index);
        }
    }
    if cut == 0 {
        return (records, false);
    }
    (records.split_off(cut), true)
}

/// The rule boundary's seq for one page: the seq of the row where the
/// backward quota/turnWindow walk stops, or `0` when the walk reaches the
/// log start (the whole prefix is the answer). The counters mirror
/// [`paginate`]'s rule exactly — phase B re-runs that rule on the
/// assembled rows, so a divergence here only widens the fetch, never
/// truncates the answer.
fn count_boundary(
    services: &dyn Services,
    face: HistoryFace,
    session_id: &str,
    end: usize,
    max_messages: usize,
    turn_window: Option<TurnWindow>,
) -> Result<u64, String> {
    let max_messages = max_messages.max(1);
    let mut count = 0_usize;
    let mut turns = 0_usize;
    let mut top = end as u64;
    // The counting block halves on an ABI reply-ceiling refusal (a
    // byte-heavy block serializes past the ceiling) and keeps marching.
    let mut block = WINDOW_EVENTS;
    while top > 0 {
        let span = block.min(top);
        let base = top.saturating_sub(span);
        let window = match face_window(services, face, session_id, base, top) {
            Ok(Some(window)) => window,
            Ok(None) => return Err("history window read lost the session".to_owned()),
            Err(error) if span > 1 && is_reply_ceiling(&error) => {
                block = (span / 2).max(1);
                continue;
            }
            Err(error) => return Err(error),
        };
        for row in window.events.iter().rev() {
            let kind = row.get("type").and_then(Value::as_str).unwrap_or_default();
            let seq = row.get("seq").and_then(Value::as_u64).unwrap_or(base);
            if turn_window.is_some() && kind == "turn/start" {
                turns += 1;
                let min_messages_ok = count >= turn_window.map_or(0, |window| window.min_messages);
                let min_turns_ok = turns >= turn_window.map_or(0, |window| window.min_turns);
                if min_messages_ok && min_turns_ok {
                    return Ok(seq);
                }
            }
            if !matches!(kind, "user/message" | "assistant/message") {
                continue;
            }
            if let Some(op) = row.get("surfaceOp")
                && op.as_str() != Some("append")
            {
                continue;
            }
            count += 1;
            if count >= max_messages {
                return Ok(seq);
            }
        }
        top = base;
    }
    Ok(0)
}

/// The decoded `turnWindow` request (dsh `SessionPageRequest['turnWindow']`).
#[derive(Debug, Clone, Copy)]
pub(super) struct TurnWindow {
    pub(super) min_messages: usize,
    pub(super) min_turns: usize,
}

impl TurnWindow {
    /// Decodes the window from the request args (`None` when absent).
    pub(super) fn from_args(args: &Value) -> Option<Self> {
        let window = args.get("turnWindow").filter(|value| value.is_object())?;
        Some(Self {
            min_messages: usize::try_from(window.get("minMessages").and_then(Value::as_u64)?)
                .ok()?,
            min_turns: usize::try_from(window.get("minTurns").and_then(Value::as_u64)?).ok()?,
        })
    }
}

/// One paginated slice (the dsh `paginate`): the records, whether an
/// earlier cut exists, and the quota boundary's lowest `sourceEventSeqs`
/// value (`None` when the scan met no quota — the caller widens downward
/// on it).
///
/// The walk runs backwards over the `end` prefix, stopping at a `turn/start`
/// once both window minima are met (`turnWindow`) or after `max_messages`
/// append-origin messages, cutting to the group start (the lowest
/// `sourceEventSeqs` entry) so a projected message keeps its sources.
/// `base` is the slice's lowest global seq: the rows may be a window of a
/// larger log, so seq-sensitive cuts translate through it (a full-log
/// caller passes 0 and behaves exactly as before).
pub(super) fn paginate(
    events: &[Value],
    end: usize,
    max_messages: usize,
    turn_window: Option<TurnWindow>,
    base: u64,
) -> (Vec<Value>, bool, Option<u64>) {
    let end = end.min(events.len());
    let max_messages = max_messages.max(1);
    let mut count = 0_usize;
    let mut turns = 0_usize;
    let mut cut = 0_usize;
    let mut boundary = base;
    let mut met_quota = false;
    for index in (0..end).rev() {
        let event = &events[index];
        let kind = event
            .get("type")
            .and_then(Value::as_str)
            .unwrap_or_default();
        if let Some(window) = turn_window
            && kind == "turn/start"
        {
            turns += 1;
            if count >= window.min_messages && turns >= window.min_turns {
                cut = index;
                boundary = base.saturating_add(u64::try_from(index).unwrap_or(0));
                met_quota = true;
                break;
            }
        }
        if !matches!(kind, "user/message" | "assistant/message") {
            continue;
        }
        if let Some(op) = event.get("surfaceOp")
            && op.as_str() != Some("append")
        {
            continue;
        }
        count += 1;
        if count >= max_messages {
            let (group, min_source) = group_start(event, index, base);
            cut = group;
            boundary = min_source;
            met_quota = true;
            break;
        }
    }
    let records: Vec<Value> = events[cut..end]
        .iter()
        .map(|event| json!({ "type": "event", "event": event }))
        .collect();
    let has_more = base.saturating_add(u64::try_from(cut).unwrap_or(0)) > 0;
    (records, has_more, met_quota.then_some(boundary))
}

/// The lowest local index a message's `sourceEventSeqs` reaches (never
/// above the message itself): the cut keeps a projected message's sources
/// in the slice. Also returns the lowest source's GLOBAL seq — when it
/// falls below the slice's `base`, the caller widens the window and
/// repaginates instead of serving a cut whose sources are missing.
fn group_start(event: &Value, index: usize, base: u64) -> (usize, u64) {
    let mut min_source = base.saturating_add(u64::try_from(index).unwrap_or(0));
    if let Some(sources) = event.get("sourceEventSeqs").and_then(Value::as_array) {
        for source in sources.iter().filter_map(Value::as_u64) {
            if source < min_source {
                min_source = source;
            }
        }
    }
    let local = usize::try_from(min_source.saturating_sub(base))
        .unwrap_or(0)
        .min(index);
    (local, min_source)
}
