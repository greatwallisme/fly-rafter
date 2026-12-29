//! Request validation and SQL WHERE compilation for the SQLite FTS5 session
//! search provider (dsh `session-search-sqlite/query-plan.ts` 1:1).

use fr_wire::session_search::{
    SessionSearchError, SessionSearchErrorCode, SessionSearchField, SessionSearchNumberRange,
    SessionSearchQuery, SessionSearchWithinQuery,
};
use rusqlite::types::Value as SqlValue;

/// Resolved configuration limits and field sets consumed during query
/// planning.
#[derive(Debug, Clone)]
pub struct SearchQueryPlanConfig {
    /// Semantic fields currently indexed and searchable.
    pub indexed_fields: Vec<SessionSearchField>,
    /// Fields searched when a query omits `fields`.
    pub default_fields: Vec<SessionSearchField>,
    /// Hits returned when a query omits `limit`.
    pub default_limit: u64,
    /// Largest accepted `limit`.
    pub max_limit: u64,
}

/// Validated cross-session or workspace search specification.
#[derive(Debug, Clone)]
pub struct ResolvedSessionSearchQuery {
    /// Normalized query text.
    pub query: String,
    /// Workspace paths to match against session `cwd`.
    pub workspace_paths: Option<Vec<String>>,
    /// Keep only sessions whose header records a working directory.
    pub require_cwd: bool,
    /// Whether titles are searched.
    pub search_title: bool,
    /// Event fields to search (title excluded).
    pub event_fields: Vec<SessionSearchField>,
    /// Allowlist of session ids.
    pub include_session_ids: Option<Vec<String>>,
    /// Excluded session ids.
    pub exclude_session_ids: Option<Vec<String>>,
    /// Allowed origin values (`None` matches no origin).
    pub origins: Option<Vec<Option<String>>>,
    /// Allowed parent session values (`None` matches root sessions).
    pub parent_sessions: Option<Vec<Option<String>>>,
    /// Inclusive session creation-time filter.
    pub created_at: Option<SessionSearchNumberRange>,
    /// Inclusive matched-event time filter.
    pub event_time: Option<SessionSearchNumberRange>,
    /// Inclusive matched-event sequence filter.
    pub event_seq: Option<SessionSearchNumberRange>,
    /// Resolved result limit.
    pub limit: u64,
}

/// Validated single-session search specification.
#[derive(Debug, Clone)]
pub struct ResolvedWithinSearchQuery {
    /// Target session identity.
    pub session_id: String,
    /// Normalized query text.
    pub query: String,
    /// Whether titles are searched.
    pub search_title: bool,
    /// Event fields to search (title excluded).
    pub event_fields: Vec<SessionSearchField>,
    /// Inclusive matched-event sequence filter.
    pub seq: Option<SessionSearchNumberRange>,
    /// Inclusive matched-event time filter.
    pub time: Option<SessionSearchNumberRange>,
    /// Resolved result limit.
    pub limit: u64,
}

/// Parameterized SQL predicate fragment over the index's `sessions AS s`.
#[derive(Debug, Clone)]
pub struct CompiledSessionPredicate {
    /// SQL predicate text.
    pub sql: String,
    /// Ordered bind values.
    pub params: Vec<SqlValue>,
    /// Whether no session can pass the predicate.
    pub impossible: bool,
}

fn resolve_limit(
    limit: Option<u64>,
    config: &SearchQueryPlanConfig,
) -> Result<u64, SessionSearchError> {
    let resolved = limit.unwrap_or(config.default_limit);
    if resolved < 1 || resolved > config.max_limit {
        return Err(SessionSearchError::new(
            SessionSearchErrorCode::InvalidLimit,
            format!(
                "session-search limit must be an integer between 1 and {}",
                config.max_limit
            ),
        ));
    }
    Ok(resolved)
}

fn resolve_range(
    label: &str,
    range: Option<SessionSearchNumberRange>,
) -> Result<Option<SessionSearchNumberRange>, SessionSearchError> {
    let Some(range) = range else {
        return Ok(None);
    };
    let safe = fr_wire::ids::SAFE_INTEGER_MAX;
    if let Some(from) = range.from
        && from > safe
    {
        return Err(SessionSearchError::new(
            SessionSearchErrorCode::InvalidFilter,
            format!("{label}.from must be a non-negative safe integer"),
        ));
    }
    if let Some(to) = range.to
        && to > safe
    {
        return Err(SessionSearchError::new(
            SessionSearchErrorCode::InvalidFilter,
            format!("{label}.to must be a non-negative safe integer"),
        ));
    }
    Ok(Some(range))
}

fn resolve_fields(
    requested: Option<&[SessionSearchField]>,
    config: &SearchQueryPlanConfig,
) -> Result<(bool, Vec<SessionSearchField>), SessionSearchError> {
    if requested.is_some_and(<[SessionSearchField]>::is_empty) {
        return Err(SessionSearchError::new(
            SessionSearchErrorCode::InvalidFilter,
            "session-search fields must not be empty",
        ));
    }
    let source: Vec<SessionSearchField> = requested.map_or_else(
        || config.default_fields.clone(),
        <[SessionSearchField]>::to_vec,
    );
    let mut active: Vec<SessionSearchField> = Vec::new();
    for field in source {
        if config.indexed_fields.contains(&field) && !active.contains(&field) {
            active.push(field);
        }
    }
    let search_title = active.contains(&SessionSearchField::Title);
    let event_fields = active
        .into_iter()
        .filter(|field| *field != SessionSearchField::Title)
        .collect();
    Ok((search_title, event_fields))
}

fn validate_query_text(query: &str) -> Result<String, SessionSearchError> {
    if query.contains('\0') {
        return Err(SessionSearchError::new(
            SessionSearchErrorCode::InvalidQuery,
            "session-search query must not contain NUL",
        ));
    }
    let trimmed = query.trim();
    if trimmed.is_empty() {
        return Err(SessionSearchError::new(
            SessionSearchErrorCode::InvalidQuery,
            "session-search query must contain non-whitespace text",
        ));
    }
    Ok(trimmed.to_owned())
}

/// Validates and normalizes a cross-session or workspace search query (dsh
/// `resolveSessionSearchQuery`).
///
/// # Errors
///
/// The `SESSION_SEARCH_INVALID_QUERY` / `INVALID_LIMIT` / `INVALID_FILTER`
/// refusals.
pub fn resolve_session_search_query(
    request: &SessionSearchQuery,
    config: &SearchQueryPlanConfig,
) -> Result<ResolvedSessionSearchQuery, SessionSearchError> {
    let query = validate_query_text(&request.query)?;
    let limit = resolve_limit(request.limit, config)?;
    let (search_title, event_fields) = resolve_fields(request.fields.as_deref(), config)?;
    let workspace_paths = match &request.scope {
        Some(fr_wire::session_search::SessionSearchScope::Workspace { paths }) => {
            let mut unique = Vec::new();
            for path in paths {
                if !unique.contains(path) {
                    unique.push(path.clone());
                }
            }
            Some(unique)
        }
        _ => None,
    };
    Ok(ResolvedSessionSearchQuery {
        query,
        workspace_paths,
        require_cwd: request.require_cwd == Some(true),
        search_title,
        event_fields,
        include_session_ids: request.include_session_ids.as_ref().map(dedup_strings),
        exclude_session_ids: request.exclude_session_ids.as_ref().map(dedup_strings),
        origins: request.origins.as_ref().map(dedup_options),
        parent_sessions: request.parent_sessions.as_ref().map(dedup_options),
        created_at: resolve_range("createdAt", request.created_at)?,
        event_time: resolve_range("eventTime", request.event_time)?,
        event_seq: resolve_range("eventSeq", request.event_seq)?,
        limit,
    })
}

/// Validates and normalizes a single-session search query (dsh
/// `resolveWithinSearchQuery`).
///
/// # Errors
///
/// The `SESSION_SEARCH_INVALID_QUERY` / `INVALID_LIMIT` / `INVALID_FILTER`
/// refusals.
pub fn resolve_within_search_query(
    request: &SessionSearchWithinQuery,
    config: &SearchQueryPlanConfig,
) -> Result<ResolvedWithinSearchQuery, SessionSearchError> {
    if request.session_id.trim().is_empty() {
        return Err(SessionSearchError::new(
            SessionSearchErrorCode::InvalidFilter,
            "session-search sessionId must be a non-empty string",
        ));
    }
    let query = validate_query_text(&request.query)?;
    let limit = resolve_limit(request.limit, config)?;
    let (search_title, event_fields) = resolve_fields(request.fields.as_deref(), config)?;
    Ok(ResolvedWithinSearchQuery {
        session_id: request.session_id.clone(),
        query,
        search_title,
        event_fields,
        seq: resolve_range("seq", request.seq)?,
        time: resolve_range("time", request.time)?,
        limit,
    })
}

fn dedup_strings(values: &Vec<String>) -> Vec<String> {
    let mut unique = Vec::new();
    for value in values {
        if !unique.contains(value) {
            unique.push(value.clone());
        }
    }
    unique
}

fn dedup_options(values: &Vec<Option<String>>) -> Vec<Option<String>> {
    let mut unique: Vec<Option<String>> = Vec::new();
    for value in values {
        if !unique.contains(value) {
            unique.push(value.clone());
        }
    }
    unique
}

/// Compiles session-level SQL predicates over the index's `sessions AS s`,
/// using `json_each(?)` for arbitrary-size id/path lists (dsh
/// `compileSessionPredicate`).
#[must_use]
pub fn compile_session_predicate(spec: &ResolvedSessionSearchQuery) -> CompiledSessionPredicate {
    let impossible = || CompiledSessionPredicate {
        sql: "0".to_owned(),
        params: Vec::new(),
        impossible: true,
    };
    if !spec.search_title && spec.event_fields.is_empty() {
        return impossible();
    }
    if spec.workspace_paths.as_ref().is_some_and(Vec::is_empty) {
        return impossible();
    }
    if spec.include_session_ids.as_ref().is_some_and(Vec::is_empty) {
        return impossible();
    }
    if spec.origins.as_ref().is_some_and(Vec::is_empty) {
        return impossible();
    }
    if spec.parent_sessions.as_ref().is_some_and(Vec::is_empty) {
        return impossible();
    }
    if let Some(created) = &spec.created_at
        && let (Some(from), Some(to)) = (created.from, created.to)
        && from > to
    {
        return impossible();
    }
    let mut clauses: Vec<String> = Vec::new();
    let mut params: Vec<SqlValue> = Vec::new();
    if let Some(paths) = &spec.workspace_paths {
        clauses.push("s.cwd IN (SELECT value FROM json_each(?))".to_owned());
        params.push(SqlValue::Text(json_array(paths)));
    }
    if spec.require_cwd {
        clauses.push("s.cwd IS NOT NULL".to_owned());
    }
    if let Some(ids) = &spec.include_session_ids {
        clauses.push("s.session_id IN (SELECT value FROM json_each(?))".to_owned());
        params.push(SqlValue::Text(json_array(ids)));
    }
    if let Some(ids) = &spec.exclude_session_ids
        && !ids.is_empty()
    {
        clauses.push("s.session_id NOT IN (SELECT value FROM json_each(?))".to_owned());
        params.push(SqlValue::Text(json_array(ids)));
    }
    if let Some(origins) = &spec.origins {
        add_nullable_json_list(&mut clauses, &mut params, "s.origin", origins);
    }
    if let Some(parents) = &spec.parent_sessions {
        add_nullable_json_list(&mut clauses, &mut params, "s.parent_session", parents);
    }
    if let Some(created) = &spec.created_at {
        if let Some(from) = created.from {
            clauses.push("s.created_at >= ?".to_owned());
            params.push(SqlValue::Integer(i64::try_from(from).unwrap_or(i64::MAX)));
        }
        if let Some(to) = created.to {
            clauses.push("s.created_at <= ?".to_owned());
            params.push(SqlValue::Integer(i64::try_from(to).unwrap_or(i64::MAX)));
        }
    }
    CompiledSessionPredicate {
        sql: if clauses.is_empty() {
            "1".to_owned()
        } else {
            clauses.join(" AND ")
        },
        params,
        impossible: false,
    }
}

fn json_array(values: &[String]) -> String {
    serde_json::to_string(values).unwrap_or_else(|_| "[]".to_owned())
}

fn add_nullable_json_list(
    clauses: &mut Vec<String>,
    params: &mut Vec<SqlValue>,
    column: &str,
    values: &[Option<String>],
) {
    let non_null: Vec<String> = values.iter().filter_map(Clone::clone).collect();
    let mut parts: Vec<String> = Vec::new();
    if !non_null.is_empty() {
        parts.push(format!("{column} IN (SELECT value FROM json_each(?))"));
        params.push(SqlValue::Text(json_array(&non_null)));
    }
    if values.iter().any(Option::is_none) {
        parts.push(format!("{column} IS NULL"));
    }
    clauses.push(format!("({})", parts.join(" OR ")));
}

#[cfg(test)]
mod tests;
