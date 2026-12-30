// Rust guideline compliant 2026-12-30
//! The two tool bodies (dsh `tool-session-list/src/list.ts`, call-for-call):
//! header-only pagination, Workspace registry order, archive/subagent
//! filtering, and live/cached metadata selection.

use std::collections::{BTreeMap, BTreeSet};

use serde_json::{Value, json};

use crate::instant::canonical_instant;

/// Entries per page when the model passes no `limit` (dsh
/// `DEFAULT_PAGE_LIMIT`).
pub const DEFAULT_PAGE_LIMIT: i64 = 20;
/// Largest accepted `limit` (dsh `MAX_PAGE_LIMIT`).
pub const MAX_PAGE_LIMIT: i64 = 100;
/// The JavaScript safe-integer ceiling.
const MAX_SAFE_INTEGER: i64 = 9_007_199_254_740_991;
/// The same ceiling as an exact `f64` (2^53 - 1 is representable).
const MAX_SAFE_INTEGER_F64: f64 = 9_007_199_254_740_991.0;

/// One failed tool body: the wire body error envelope.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BodyError {
    /// The harness error code, when the failure is coded.
    pub code: Option<String>,
    /// The error class name (dsh `ToolArgsError` for argument refusals).
    pub name: String,
    /// The model-visible message.
    pub message: String,
}

impl BodyError {
    /// A `ToolArgsError` refusal (dsh `INVALID_ARGS`).
    #[must_use]
    pub fn args(message: impl Into<String>) -> Self {
        Self {
            code: Some("INVALID_ARGS".to_owned()),
            name: "ToolArgsError".to_owned(),
            message: message.into(),
        }
    }

    /// A plain failure (a dependency or listing refusal).
    #[must_use]
    pub fn plain(message: impl Into<String>) -> Self {
        Self {
            code: None,
            name: "Error".to_owned(),
            message: message.into(),
        }
    }
}

/// The service seams the listing bodies compose.
pub trait ListingBackend {
    /// The Workspace baseline document (`workspace#baseline`): `{items:
    /// [{workspaceId, path, title, sessionIds, createdAt, updatedAt}],
    /// archivedSessionIds, pinnedSessionIds}`.
    ///
    /// # Errors
    ///
    /// The registry refusal text.
    fn workspace_baseline(&self) -> Result<Value, String>;

    /// Every stored Session header (`session-persistence#persisted-list`),
    /// live-pending rows included.
    ///
    /// # Errors
    ///
    /// The persistence listing refusal text.
    fn persisted_list(&self) -> Result<Vec<Value>, String>;

    /// Batch liveness of candidate Session ids (`agent#live-set`).
    ///
    /// # Errors
    ///
    /// The liveness probe refusal text.
    fn live_set(&self, ids: &[String]) -> Result<BTreeMap<String, bool>, String>;

    /// One live Session's projection state (`session-projections#state-of`):
    /// `None` when the unit has no state for the session.
    ///
    /// # Errors
    ///
    /// The fold failure text (a stopped unit fails the listing).
    fn live_state(&self, id: &str, key: &str) -> Result<Option<Value>, String>;

    /// The zero-I/O cached projection snapshot (`session-projection-cache`):
    /// `Some({values, asOfSeq})` when at least one requested key is cached.
    ///
    /// # Errors
    ///
    /// The cache refusal text.
    fn cached_projections(
        &self,
        header: &Value,
        keys: &[&str],
        accept_lower_format_version: bool,
    ) -> Result<Option<Value>, String>;
}

/// One validated page window.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Page {
    /// Entries to return.
    pub limit: usize,
    /// Matching entries to skip.
    pub offset: usize,
}

/// Reads one JSON value as a JavaScript safe integer (integral floats
/// accepted, as `Number.isSafeInteger` accepts `1.0`).
fn safe_integer(value: &Value) -> Option<i64> {
    match value {
        Value::Number(number) => {
            if let Some(integer) = number.as_i64() {
                return (-MAX_SAFE_INTEGER..=MAX_SAFE_INTEGER)
                    .contains(&integer)
                    .then_some(integer);
            }
            if let Some(unsigned) = number.as_u64() {
                return i64::try_from(unsigned)
                    .ok()
                    .filter(|value| *value <= MAX_SAFE_INTEGER);
            }
            let float = number.as_f64()?;
            if float.is_finite() && float.fract() == 0.0 && float.abs() <= MAX_SAFE_INTEGER_F64 {
                float.to_string().parse::<i64>().ok()
            } else {
                None
            }
        }
        _ => None,
    }
}

/// Resolves pagination before reading any registry or persistence data
/// (dsh `resolvePage`; the limit check precedes the offset check).
///
/// # Errors
///
/// A `ToolArgsError` naming the offending bound.
pub fn resolve_page(args: &Value) -> Result<Page, BodyError> {
    let limit = match args.get("limit").filter(|value| !value.is_null()) {
        None => DEFAULT_PAGE_LIMIT,
        Some(raw) => safe_integer(raw).ok_or_else(|| {
            BodyError::args(format!(
                "limit must be an integer from 1 to {MAX_PAGE_LIMIT}"
            ))
        })?,
    };
    if !(1..=MAX_PAGE_LIMIT).contains(&limit) {
        return Err(BodyError::args(format!(
            "limit must be an integer from 1 to {MAX_PAGE_LIMIT}"
        )));
    }
    let offset = match args.get("offset").filter(|value| !value.is_null()) {
        None => 0,
        Some(raw) => safe_integer(raw)
            .ok_or_else(|| BodyError::args("offset must be a non-negative safe integer"))?,
    };
    if offset < 0 {
        return Err(BodyError::args(
            "offset must be a non-negative safe integer",
        ));
    }
    Ok(Page {
        limit: usize::try_from(limit).unwrap_or(usize::MAX),
        offset: usize::try_from(offset).unwrap_or(usize::MAX),
    })
}

/// Slices one sequence to the page window (the JS `slice(offset,
/// offset + limit)` clamping).
fn page_slice<T: Clone>(items: &[T], page: Page) -> Vec<T> {
    let start = page.offset.min(items.len());
    let end = start.saturating_add(page.limit).min(items.len());
    items[start..end].to_vec()
}

/// The `list_workspace` body: Workspace metadata in registry order,
/// including empty workspaces (dsh `listWorkspaces`).
///
/// # Errors
///
/// A pagination refusal or the registry read refusal.
pub fn list_workspace(backend: &dyn ListingBackend, args: &Value) -> Result<Value, BodyError> {
    let page = resolve_page(args)?;
    let baseline = backend.workspace_baseline().map_err(BodyError::plain)?;
    let items = baseline
        .get("items")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    let rows: Vec<Value> = page_slice(&items, page)
        .into_iter()
        .map(|item| {
            json!({
                "workspace_id": item.get("workspaceId").cloned().unwrap_or(Value::Null),
                "title": item.get("title").cloned().unwrap_or(Value::Null),
                "path": item.get("path").cloned().unwrap_or(Value::Null),
                "created_at": item.get("createdAt").cloned().unwrap_or(Value::Null),
                "updated_at": item.get("updatedAt").cloned().unwrap_or(Value::Null),
            })
        })
        .collect();
    Ok(Value::Array(rows))
}

/// One Session listing row before serialization.
#[derive(Clone)]
struct SessionItem {
    id: String,
    title: Option<String>,
    created_at: i64,
    updated_ms: i64,
}

/// Compares two ids by UTF-16 code units (the JS `<` string order).
fn utf16_cmp(left: &str, right: &str) -> std::cmp::Ordering {
    left.encode_utf16().cmp(right.encode_utf16())
}

/// Collects the archived Session ids from the baseline document.
fn archived_session_ids(baseline: &Value) -> BTreeSet<String> {
    baseline
        .get("archivedSessionIds")
        .and_then(Value::as_array)
        .map(|ids| {
            ids.iter()
                .filter_map(Value::as_str)
                .map(str::to_owned)
                .collect()
        })
        .unwrap_or_default()
}

/// Selects the candidate headers: the scoped Workspace's member headers, or
/// the whole persisted corpus (dsh `workspace.getSessionHeaders` /
/// `sessionQuery.listSessions`).
fn select_headers(
    backend: &dyn ListingBackend,
    baseline: &Value,
    workspace_id: Option<&str>,
) -> Result<Vec<Value>, BodyError> {
    let Some(workspace_id) = workspace_id else {
        return backend.persisted_list().map_err(BodyError::plain);
    };
    let items = baseline
        .get("items")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    let workspace = items
        .iter()
        .find(|item| item.get("workspaceId").and_then(Value::as_str) == Some(workspace_id))
        .ok_or_else(|| {
            let quoted = serde_json::to_string(workspace_id)
                .unwrap_or_else(|_| format!("\"{workspace_id}\""));
            BodyError::args(format!(
                "workspace_id {quoted} is not registered; use list_workspace to find a workspace"
            ))
        })?;
    let members: BTreeSet<String> = workspace
        .get("sessionIds")
        .and_then(Value::as_array)
        .map(|ids| {
            ids.iter()
                .filter_map(Value::as_str)
                .map(str::to_owned)
                .collect()
        })
        .unwrap_or_default();
    Ok(backend
        .persisted_list()
        .map_err(BodyError::plain)?
        .into_iter()
        .filter(|header| {
            header
                .get("id")
                .and_then(Value::as_str)
                .is_some_and(|id| members.contains(id))
        })
        .collect())
}

/// Reads one Session's title and latest human-prompt time: live state from
/// the projection registry, cold metadata from the projection cache (with
/// the predecessor title-only fallback).
fn session_metadata(
    backend: &dyn ListingBackend,
    header: &Value,
    id: &str,
    live: bool,
) -> Result<(Option<String>, Option<i64>), BodyError> {
    if live {
        let title_state = backend.live_state(id, "title").map_err(BodyError::plain)?;
        let title = title_state
            .as_ref()
            .and_then(Value::as_str)
            .map(str::to_owned);
        let metadata_state = backend
            .live_state(id, "sessionListMetadata")
            .map_err(BodyError::plain)?;
        let last = metadata_state
            .as_ref()
            .and_then(|state| state.get("lastPromptAt"))
            .and_then(Value::as_i64);
        return Ok((title, last));
    }
    let snapshot = backend
        .cached_projections(header, &["title", "sessionListMetadata"], false)
        .map_err(BodyError::plain)?;
    if let Some(snapshot) = snapshot {
        let title = snapshot
            .pointer("/values/title")
            .and_then(Value::as_str)
            .map(str::to_owned);
        let last = snapshot
            .pointer("/values/sessionListMetadata/lastPromptAt")
            .and_then(Value::as_i64);
        return Ok((title, last));
    }
    let fallback = backend
        .cached_projections(header, &["title"], true)
        .map_err(BodyError::plain)?;
    let title = fallback.and_then(|snapshot| {
        snapshot
            .pointer("/values/title")
            .and_then(Value::as_str)
            .map(str::to_owned)
    });
    Ok((title, None))
}

/// The `list_session` body: non-subagent Session metadata ordered by
/// activity then identity (dsh `listSessions`).
///
/// # Errors
///
/// A pagination refusal, an unknown Workspace, a header shape refusal, a
/// live unit failure, or a listing read refusal.
pub fn list_session(backend: &dyn ListingBackend, args: &Value) -> Result<Value, BodyError> {
    let page = resolve_page(args)?;
    let baseline = backend.workspace_baseline().map_err(BodyError::plain)?;
    let archived = archived_session_ids(&baseline);
    let headers = select_headers(
        backend,
        &baseline,
        args.get("workspace_id").and_then(Value::as_str),
    )?;
    let candidate_ids: Vec<String> = headers
        .iter()
        .filter_map(|header| header.get("id").and_then(Value::as_str).map(str::to_owned))
        .collect();
    let live = if candidate_ids.is_empty() {
        BTreeMap::new()
    } else {
        backend.live_set(&candidate_ids).map_err(BodyError::plain)?
    };
    let archived_filter = args
        .get("archived")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    let mut items: Vec<SessionItem> = Vec::with_capacity(headers.len());
    for header in &headers {
        let Some(id) = header.get("id").and_then(Value::as_str) else {
            continue;
        };
        if header.get("origin").and_then(Value::as_str) == Some("subagent") {
            continue;
        }
        if archived.contains(id) != archived_filter {
            continue;
        }
        let is_live = live.get(id).copied().unwrap_or(false);
        let (title, last_prompt_at) = session_metadata(backend, header, id, is_live)?;
        let created_at = header
            .get("createdAt")
            .and_then(Value::as_i64)
            .ok_or_else(|| BodyError::plain("session header createdAt must be a number"))?;
        let updated_ms = created_at.max(last_prompt_at.unwrap_or(0));
        items.push(SessionItem {
            id: id.to_owned(),
            title,
            created_at,
            updated_ms,
        });
    }
    items.sort_by(|left, right| {
        right
            .updated_ms
            .cmp(&left.updated_ms)
            .then_with(|| utf16_cmp(&left.id, &right.id))
    });
    let rows: Vec<Value> = page_slice(&items, page)
        .into_iter()
        .map(|item| {
            json!({
                "session_id": item.id,
                "title": item.title.map_or(Value::Null, Value::String),
                "created_at": canonical_instant(item.created_at),
                "updated_at": canonical_instant(item.updated_ms),
            })
        })
        .collect();
    Ok(Value::Array(rows))
}

#[cfg(test)]
mod tests;
