//! The two model-facing session-search tool bodies (dsh
//! `@deepseek-ai/dsh-tool-session-query` `operations.ts` search arms and
//! `presentation.ts` search rendering).
//!
//! They consume the `session-search` service through [`SessionSearchWire`],
//! authorize every hit against the caller workspace, and translate the
//! closed `SESSION_SEARCH_*` failures onto the dsh model-safe table.

use serde_json::{Value, json};

use crate::session_query::signed_to_f64;
use crate::session_query::{SessionQueryErrorCode, header_cwd};
use crate::session_query_tools::{
    SessionQueryRuntime, TitleView, assert_non_empty_array, authorize_session_ids,
    authorize_target, caller_of, format_empty_event_search, format_empty_session_search,
    format_event_search_header, format_time, materialize_parent_session_ids, normalize_query,
    query_error, read_title, sequence_range_pair, target_id, timestamp_range, unauthorized_target,
    validated_seq,
};
use crate::tools::BodyError;
use fr_wire::session_search::{
    SessionSearchCapabilities, SessionSearchErrorCode, SessionSearchField, SessionSearchMatch,
    SessionSearchNumberRange, SessionSearchQuery, SessionSearchRequest, SessionSearchResult,
    SessionSearchScope, SessionSearchSessionHit, SessionSearchWithinQuery,
    SessionSearchWithinRequest, SessionSearchWithinResult,
};

/// The session-search service seam the two search tools consume (dsh
/// `ctx.sessionSearch`).
pub trait SessionSearchWire: Send + Sync {
    /// Static capabilities and availability.
    ///
    /// # Errors
    ///
    /// The service transport failure text.
    fn capabilities(&self) -> Result<SessionSearchCapabilities, String>;
    /// Cross-session search.
    ///
    /// # Errors
    ///
    /// The service failure text (a `SESSION_SEARCH_*` code prefix).
    fn search(&self, request: &SessionSearchRequest) -> Result<SessionSearchResult, String>;
    /// Single-session search.
    ///
    /// # Errors
    ///
    /// The service failure text (a `SESSION_SEARCH_*` code prefix).
    fn search_session(
        &self,
        request: &SessionSearchWithinRequest,
    ) -> Result<SessionSearchWithinResult, String>;
}

/// Parses the optional `session_ids` allowlist (dsh `buildSessionFilters`:
/// empty arrays refuse).
fn parse_session_ids(args: &Value) -> Result<Option<Vec<String>>, BodyError> {
    let Some(values) = args.get("session_ids").and_then(Value::as_array) else {
        return Ok(None);
    };
    assert_non_empty_array("session_ids", values)?;
    Ok(Some(
        values
            .iter()
            .filter_map(|value| value.as_str().map(str::to_owned))
            .collect(),
    ))
}

/// Runs one `session_search` call (dsh `executeSessionSearch`).
///
/// The caller workspace gate, the query/filter shapes, the parent
/// authorization, the `ctx.sessionSearch` call, and the hit
/// authorization run in the dsh order.
///
/// # Errors
///
/// The caller, filter, provider, and authorization refusal families.
pub fn execute_session_search(
    args: &Value,
    agent: Option<&str>,
    runtime: &SessionQueryRuntime,
) -> Result<Value, BodyError> {
    let caller = caller_of(agent, runtime)?;
    let Some(cwd) = header_cwd(&caller.header) else {
        return Err(BodyError {
            code: Some("SESSION_QUERY_TOOL_UNAUTHORIZED".to_owned()),
            name: "HarnessError".to_owned(),
            message:
                "cross-session search is unavailable because the caller session has no workspace"
                    .to_owned(),
        });
    };
    let query = normalize_query(
        args.get("query")
            .and_then(Value::as_str)
            .unwrap_or_default(),
    )?;
    let include_session_ids = parse_session_ids(args)?;
    let created_at = timestamp_range(
        "created_at",
        args.get("created_at_from").and_then(Value::as_str),
        args.get("created_at_to").and_then(Value::as_str),
    )?;
    let fields = indexed_fields(runtime, search_fields(args.get("fields"))?)?;
    let event_seq_from = args.get("event_seq_from").and_then(Value::as_f64);
    let event_seq_to = args.get("event_seq_to").and_then(Value::as_f64);
    sequence_range_pair(event_seq_from, event_seq_to)?;
    let event_seq = SessionSearchNumberRange {
        from: event_seq_from.map(validated_seq),
        to: event_seq_to.map(validated_seq),
    };
    let event_time = timestamp_range(
        "event_time",
        args.get("event_time_from").and_then(Value::as_str),
        args.get("event_time_to").and_then(Value::as_str),
    )?;
    let parent_sessions = match parent_filter(&caller, args, runtime)? {
        ParentFilter::Empty => return Ok(json!(format_empty_session_search())),
        ParentFilter::None => None,
        ParentFilter::Some(parents) => Some(parents),
    };
    let created_at = match stored_range(created_at) {
        StoredRange::Impossible => return Ok(json!(format_empty_session_search())),
        StoredRange::Absent => None,
        StoredRange::Range(range) => Some(range),
    };
    let event_time = match stored_range(event_time) {
        StoredRange::Impossible => return Ok(json!(format_empty_session_search())),
        StoredRange::Absent => None,
        StoredRange::Range(range) => Some(range),
    };
    let capabilities = search_capabilities(runtime)?;
    let limit = runtime.max_search_results.min(capabilities.max_limit);
    let request = SessionSearchQuery {
        query,
        scope: Some(SessionSearchScope::Workspace {
            paths: vec![cwd.to_owned()],
        }),
        require_cwd: None,
        fields,
        include_session_ids,
        exclude_session_ids: Some(vec![caller.id.clone()]),
        origins: None,
        parent_sessions,
        created_at,
        event_time,
        event_seq: Some(event_seq),
        limit: Some(limit),
    };
    let result = search_call(runtime, "session search", || {
        runtime.search.search(&SessionSearchRequest {
            query: request,
            options: None,
        })
    })?;
    let ids: Vec<String> = result
        .items
        .iter()
        .flat_map(|hit| {
            hit.parent_session.as_ref().map_or_else(
                || vec![hit.session_id.clone()],
                |parent| vec![hit.session_id.clone(), parent.clone()],
            )
        })
        .collect();
    let authorized = authorize_session_ids(&caller, &ids, runtime)?;
    let items: Vec<SessionSearchSessionHit> = result
        .items
        .into_iter()
        .filter(|hit| authorized.contains(&hit.session_id))
        .collect();
    Ok(json!(format_session_search(
        &items,
        result.has_more,
        result.complete,
        &authorized,
    )))
}

/// Runs one `session_event_search` call (dsh `executeEventSearch`).
///
/// The authorization, the query and range shapes, the current-session
/// step cap, and the `ctx.sessionSearch.searchSession` call run in the
/// dsh order.
///
/// # Errors
///
/// The caller, filter, provider, and authorization refusal families.
pub fn execute_event_search(
    args: &Value,
    agent: Option<&str>,
    runtime: &SessionQueryRuntime,
) -> Result<Value, BodyError> {
    let caller = caller_of(agent, runtime)?;
    let session_id = target_id(args, &caller);
    authorize_target(&caller, &session_id, runtime)?;
    let query = normalize_query(
        args.get("query")
            .and_then(Value::as_str)
            .unwrap_or_default(),
    )?;
    let fields = indexed_fields(runtime, search_fields(args.get("fields"))?)?;
    let range_from = args.get("seq_from").and_then(Value::as_f64);
    let mut range_to = args.get("seq_to").and_then(Value::as_f64);
    if session_id == caller.id {
        let Some(step_start) = caller
            .boundary
            .as_ref()
            .and_then(|state| state.get("lastStepStartSeq"))
        else {
            return Err(BodyError {
                code: Some("SESSION_QUERY_TOOL_NO_CURRENT_STEP".to_owned()),
                name: "HarnessError".to_owned(),
                message: "current-session search requires an active step boundary".to_owned(),
            });
        };
        let cap = step_start.as_f64().unwrap_or(0.0) - 1.0;
        range_to = Some(range_to.unwrap_or(9_007_199_254_740_991.0).min(cap));
    }
    sequence_range_pair(range_from, range_to)?;
    let range = SessionSearchNumberRange {
        from: range_from.map(validated_seq),
        to: range_to.map(validated_seq),
    };
    let title = read_title(&caller, &session_id, runtime)?;
    if let (Some(from), Some(to)) = (range.from, range.to)
        && from > to
    {
        return Ok(json!(format_event_search(
            &session_id,
            &title,
            &[],
            false,
            true
        )));
    }
    let time = timestamp_range(
        "time",
        args.get("time_from").and_then(Value::as_str),
        args.get("time_to").and_then(Value::as_str),
    )?;
    let time = match stored_range(time) {
        StoredRange::Impossible => {
            return Ok(json!(format_event_search(
                &session_id,
                &title,
                &[],
                false,
                true
            )));
        }
        StoredRange::Absent => None,
        StoredRange::Range(range) => Some(range),
    };
    let capabilities = search_capabilities(runtime)?;
    let limit = runtime.max_search_results.min(capabilities.max_limit);
    let seq = (range.from.is_some() || range.to.is_some()).then_some(range);
    let request = SessionSearchWithinQuery {
        session_id: session_id.clone(),
        query,
        fields,
        seq,
        time,
        limit: Some(limit),
    };
    let result = search_call(runtime, "event search", || {
        runtime
            .search
            .search_session(&SessionSearchWithinRequest { query: request })
    })?;
    if result.session_id != session_id
        || (session_id != caller.id && result.cwd.as_deref() != header_cwd(&caller.header))
    {
        return Err(unauthorized_target());
    }
    Ok(json!(format_event_search(
        &session_id,
        &title,
        &result.items,
        result.has_more,
        result.complete,
    )))
}

/// Reads the session-search capabilities, mapping an absent or disabled
/// service to the dsh `SESSION_SEARCH_DISABLED` refusal.
fn search_capabilities(
    runtime: &SessionQueryRuntime,
) -> Result<SessionSearchCapabilities, BodyError> {
    match runtime.search.capabilities() {
        Ok(capabilities) if capabilities.enabled => Ok(capabilities),
        Ok(_) | Err(_) => Err(search_error(
            SessionSearchErrorCode::Disabled,
            "session search is unavailable in this deployment",
        )),
    }
}

/// Builds one `SessionSearchError`-named body error.
#[must_use]
pub fn search_error(code: SessionSearchErrorCode, message: &str) -> BodyError {
    BodyError {
        code: Some(code.as_str().to_owned()),
        name: "SessionSearchError".to_owned(),
        message: message.to_owned(),
    }
}

/// Runs one search operation through the service boundary (dsh
/// `serviceBoundary.call`): the safe body replaces the full error text.
fn search_call<T>(
    runtime: &SessionQueryRuntime,
    operation: &str,
    invoke: impl FnOnce() -> Result<T, String>,
) -> Result<T, BodyError> {
    let _ = operation;
    let _ = runtime;
    invoke().map_err(|text| sanitize_search_error(&text))
}

/// Maps one wire search failure onto the dsh model-safe search table.
#[must_use]
pub fn sanitize_search_error(text: &str) -> BodyError {
    let (code, _message) = fr_wire::session_search::parse_wire_error(text);
    let Some(code) = code else {
        return BodyError {
            code: Some("SESSION_QUERY_TOOL_FAILED".to_owned()),
            name: "HarnessError".to_owned(),
            message: "session query operation failed".to_owned(),
        };
    };
    let (mapped, message) = match code {
        SessionSearchErrorCode::Aborted => (
            SessionSearchErrorCode::Aborted,
            "session search was cancelled",
        ),
        SessionSearchErrorCode::Closed
        | SessionSearchErrorCode::Disabled
        | SessionSearchErrorCode::SourceUnavailable => (
            SessionSearchErrorCode::Disabled,
            "session search is unavailable in this deployment",
        ),
        SessionSearchErrorCode::IndexFailed => (
            SessionSearchErrorCode::IndexFailed,
            "session search index is unavailable",
        ),
        SessionSearchErrorCode::InvalidConfig => {
            return BodyError {
                code: Some("SESSION_QUERY_TOOL_FAILED".to_owned()),
                name: "HarnessError".to_owned(),
                message: "session query operation failed".to_owned(),
            };
        }
        SessionSearchErrorCode::InvalidFilter => (
            SessionSearchErrorCode::InvalidFilter,
            "session search filters were rejected",
        ),
        SessionSearchErrorCode::InvalidLimit => (
            SessionSearchErrorCode::InvalidLimit,
            "session search result limit was rejected",
        ),
        SessionSearchErrorCode::InvalidQuery => (
            SessionSearchErrorCode::InvalidQuery,
            "session search query was rejected",
        ),
        SessionSearchErrorCode::SessionNotFound => (
            SessionSearchErrorCode::SessionNotFound,
            "session was not found in the search index",
        ),
    };
    search_error(mapped, message)
}

/// Parses the optional `fields` array (dsh `searchFields`: dedupe, empty
/// arrays refuse).
///
/// # Errors
///
/// The filter-shape refusals.
pub fn search_fields(value: Option<&Value>) -> Result<Option<Vec<SessionSearchField>>, BodyError> {
    let Some(value) = value else {
        return Ok(None);
    };
    let Some(values) = value.as_array() else {
        return Ok(None);
    };
    assert_non_empty_array("fields", values)?;
    let mut fields: Vec<SessionSearchField> = Vec::new();
    for value in values {
        let word = value.as_str().ok_or_else(|| {
            query_error(
                SessionQueryErrorCode::InvalidFilter,
                "session fields filter values must be an array of strings",
            )
        })?;
        let field = SessionSearchField::from_wire(word).ok_or_else(|| {
            query_error(
                SessionQueryErrorCode::InvalidFilter,
                &format!("session fields filter contains unknown value \"{word}\""),
            )
        })?;
        if !fields.contains(&field) {
            fields.push(field);
        }
    }
    Ok(Some(fields))
}

/// Keeps the requested fields this deployment indexes (dsh
/// `indexedFields`); a request for none but unindexed fields refuses
/// naming the indexed ones.
fn indexed_fields(
    runtime: &SessionQueryRuntime,
    fields: Option<Vec<SessionSearchField>>,
) -> Result<Option<Vec<SessionSearchField>>, BodyError> {
    let Some(fields) = fields else {
        return Ok(None);
    };
    let Ok(capabilities) = runtime.search.capabilities() else {
        return Ok(Some(fields));
    };
    if !capabilities.enabled {
        return Ok(Some(fields));
    }
    let kept: Vec<SessionSearchField> = fields
        .iter()
        .copied()
        .filter(|field| capabilities.indexed_fields.contains(field))
        .collect();
    if kept.is_empty() {
        let indexed: Vec<&str> = capabilities
            .indexed_fields
            .iter()
            .map(|field| field.as_str())
            .collect();
        return Err(search_error(
            SessionSearchErrorCode::InvalidFilter,
            &format!(
                "none of the requested fields is indexed in this deployment; indexed fields: {}",
                indexed.join(", ")
            ),
        ));
    }
    Ok(Some(kept))
}

/// The parent-filter outcome of one `session_search` call.
enum ParentFilter {
    /// No parent filter was requested.
    None,
    /// The filter was requested but no parent is authorized.
    Empty,
    /// The authorized parent list (with `None` for root sessions).
    Some(Vec<Option<String>>),
}

/// Builds the authorized parent filter (dsh `executeSessionSearch`'s
/// parent clause).
fn parent_filter(
    caller: &crate::session_query_tools::Caller,
    args: &Value,
    runtime: &SessionQueryRuntime,
) -> Result<ParentFilter, BodyError> {
    let requested_parents = materialize_parent_session_ids(args);
    let include_roots = args
        .get("include_root_sessions")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    if requested_parents.is_none() && !include_roots {
        return Ok(ParentFilter::None);
    }
    let requested = requested_parents.transpose()?.unwrap_or_default();
    let authorized = authorize_session_ids(caller, &requested, runtime)?;
    let mut parents: Vec<Option<String>> = requested
        .iter()
        .filter(|id| authorized.contains(*id))
        .cloned()
        .map(Some)
        .collect();
    if include_roots {
        parents.push(None);
    }
    if parents.is_empty() {
        return Ok(ParentFilter::Empty);
    }
    Ok(ParentFilter::Some(parents))
}

/// The stored-time filter outcome (dsh `storedTimeRange`).
enum StoredRange {
    /// No time filter was requested.
    Absent,
    /// The range matches nothing (a negative upper bound).
    Impossible,
    /// The inclusive millisecond range.
    Range(SessionSearchNumberRange),
}

/// Converts one validated timestamp range into the search's non-negative
/// millisecond range (dsh `storedTimeRange`: a negative upper bound
/// matches nothing; a negative lower bound is unbounded below).
fn stored_range(range: (Option<f64>, Option<f64>)) -> StoredRange {
    let (from, to) = range;
    if from.is_none() && to.is_none() {
        return StoredRange::Absent;
    }
    if let Some(to) = to
        && to < 0.0
    {
        return StoredRange::Impossible;
    }
    let from = from.filter(|value| *value >= 0.0).map(|value| {
        #[expect(
            clippy::cast_possible_truncation,
            clippy::cast_sign_loss,
            reason = "the value is a non-negative finite epoch millisecond bound"
        )]
        let bound = value.ceil() as u64;
        bound
    });
    let to = to.map(|value| {
        #[expect(
            clippy::cast_possible_truncation,
            clippy::cast_sign_loss,
            reason = "the value is a non-negative finite epoch millisecond bound"
        )]
        let bound = value.floor() as u64;
        bound
    });
    StoredRange::Range(SessionSearchNumberRange { from, to })
}

/// The incomplete-coverage note (dsh `INCOMPLETE_NOTE`).
const INCOMPLETE_NOTE: &str =
    "The search index covers only part of the stored history. Some matches may be missing.";

/// The result-cap note (dsh `formatSessionSearch`/`formatEventSearch`).
const RESULT_CAP_NOTE: &str =
    "Result cap reached. Narrow the query or add filters to find additional matches.";

/// Formats one cross-session search result (dsh `formatSessionSearch`).
#[must_use]
pub fn format_session_search<S: std::hash::BuildHasher>(
    items: &[SessionSearchSessionHit],
    has_more: bool,
    complete: bool,
    authorized_parents: &std::collections::HashSet<String, S>,
) -> String {
    if items.is_empty() {
        return if complete {
            format_empty_session_search()
        } else {
            format!("{}\n\n{INCOMPLETE_NOTE}", format_empty_session_search())
        };
    }
    let mut lines: Vec<String> = vec![format!("Session search results ({}):", items.len())];
    for (index, hit) in items.iter().enumerate() {
        let parent = match &hit.parent_session {
            None => "root".to_owned(),
            Some(parent) if authorized_parents.contains(parent) => parent.clone(),
            Some(_) => "[outside workspace]".to_owned(),
        };
        lines.push(String::new());
        lines.push(format!(
            "{}. Session {} — {}",
            index + 1,
            hit.session_id,
            hit.title.as_deref().unwrap_or("untitled")
        ));
        lines.push(format!(
            "   Created: {}",
            format_time(signed_to_f64(hit.created_at))
        ));
        lines.push(format!("   Parent: {parent}"));
        lines.push(format!(
            "   Match: {} | {} | {}",
            match_location(hit.r#match.seq),
            hit.r#match.field.as_str(),
            format_time(signed_to_f64(hit.r#match.time))
        ));
        lines.push(format!("   Snippet: {}", hit.r#match.snippet));
    }
    if has_more {
        lines.push(String::new());
        lines.push(RESULT_CAP_NOTE.to_owned());
    }
    if !complete {
        lines.push(String::new());
        lines.push(INCOMPLETE_NOTE.to_owned());
    }
    lines.join("\n")
}

/// Formats one single-session search result (dsh `formatEventSearch`).
#[must_use]
pub fn format_event_search(
    session_id: &str,
    title: &TitleView,
    items: &[SessionSearchMatch],
    has_more: bool,
    complete: bool,
) -> String {
    let mut lines: Vec<String> = vec![format_event_search_header(session_id, title)];
    if items.is_empty() {
        lines.push(String::new());
        lines.push(format_empty_event_search());
        if !complete {
            lines.push(String::new());
            lines.push(INCOMPLETE_NOTE.to_owned());
        }
        return lines.join("\n");
    }
    lines.push(String::new());
    lines.push(format!("Event search results ({}):", items.len()));
    for (index, hit) in items.iter().enumerate() {
        lines.push(format!(
            "{}. {} | {} | {}",
            index + 1,
            match_location(hit.seq),
            hit.field.as_str(),
            format_time(signed_to_f64(hit.time))
        ));
        lines.push(format!("   Snippet: {}", hit.snippet));
    }
    if has_more {
        lines.push(String::new());
        lines.push(RESULT_CAP_NOTE.to_owned());
    }
    if !complete {
        lines.push(String::new());
        lines.push(INCOMPLETE_NOTE.to_owned());
    }
    lines.join("\n")
}

/// The match location word (dsh `matchLocation`: title or seq).
#[must_use]
pub fn match_location(seq: Option<u64>) -> String {
    seq.map_or_else(|| "title".to_owned(), |seq| format!("seq {seq}"))
}

#[cfg(test)]
mod tests;
