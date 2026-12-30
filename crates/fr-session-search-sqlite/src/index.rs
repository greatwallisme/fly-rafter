//! The SQLite FTS5 provider of `session-search` (dsh
//! `session-search-sqlite/index.ts` 1:1).
//!
//! It keeps a disposable trigram index in its own database file and fills it
//! from sessions read through the persistence wire, so it works with every
//! persistence backend. Queries match folded substrings, so CJK text, word
//! fragments, numbers, and punctuation all match.

use std::fmt::Write as _;
use std::io::Write;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use fr_wire::session_search::{
    SESSION_SEARCH_FIELDS, SessionSearchCapabilities, SessionSearchError, SessionSearchErrorCode,
    SessionSearchField, SessionSearchProgress, SessionSearchProgressCounts, SessionSearchRequest,
    SessionSearchResult, SessionSearchStreamFrame, SessionSearchStreamReply,
    SessionSearchStreamRequest, SessionSearchWithinRequest, SessionSearchWithinResult,
    collect_frames,
};
use rusqlite::Connection;
use serde_json::Value;
use sha2::Digest;

use crate::database::{
    SearchJournalMode, open_search_database, rebuild_derived_tables, reclaim_free_pages,
    transaction,
};
use crate::extract::ExtractionConfig;
use crate::matcher::compile_query;
use crate::query_plan::{
    SearchQueryPlanConfig, compile_session_predicate, resolve_session_search_query,
    resolve_within_search_query,
};
use crate::searcher::{SearchWeights, SearcherConfig, SessionSearcher};
use crate::source::{
    IndexProgress, IndexedEvent, PersistenceSource, PersistenceWire, SourceConfig,
};
use crate::sql;
use crate::text::{TEXT_FOLD_VERSION, TextFolder};

/// Resolved provider configuration.
#[derive(Debug, Clone)]
pub struct ResolvedConfig {
    /// Fixed index file or `:memory:`; omission shares a cache by store and
    /// extraction settings.
    pub index_path: Option<String>,
    /// Journal mode of the index.
    pub journal_mode: SearchJournalMode,
    /// Field extraction switches and byte caps.
    pub extraction: ExtractionConfig,
    /// Relative ranking weights.
    pub weights: SearchWeights,
    /// Fields searched when a query omits `fields`.
    pub default_fields: Vec<SessionSearchField>,
    /// Semantic fields currently indexed.
    pub indexed_fields: Vec<SessionSearchField>,
    /// Hits returned when a query omits `limit`.
    pub default_limit: u64,
    /// Largest accepted `limit`.
    pub max_limit: u64,
    /// Excerpt length in Unicode code points.
    pub snippet_chars: usize,
    /// Texts one window of a short-query scan verifies.
    pub candidate_window: usize,
    /// Newest candidate texts one cross-session search ranks together.
    pub candidate_limit: usize,
    /// Candidate texts one cross-session search verifies at most.
    pub candidate_depth: usize,
    /// Minimum milliseconds between fallback full-store reconciliations.
    pub refresh_interval_ms: u64,
    /// Shorter minimum interval while search is actively used.
    pub active_search_refresh_ms: u64,
    /// Sessions one build slice reads.
    pub build_sessions: usize,
    /// Milliseconds of indexing after which one build slice stops.
    pub build_slice_ms: u64,
    /// Milliseconds a query waits for indexing.
    pub query_wait_ms: u64,
    /// Minimum pause between background indexing slices.
    pub background_pause_ms: u64,
    /// Rest-to-work multiplier of warmup slice pauses.
    pub warmup_cooldown_multiplier: f64,
    /// Maximum adaptive pause between two warmup slices.
    pub max_warmup_pause_ms: u64,
    /// Milliseconds after startup before warmup indexing begins.
    pub warmup_delay_ms: u64,
    /// Whether warmup indexing is enabled.
    pub warmup: bool,
    /// Searchable live events one session buffers before falling back.
    pub max_live_buffer_events: usize,
    /// Minimum UTF-8 byte length of stored doc text compressed as Zstandard.
    pub compress_doc_bytes: usize,
    /// Milliseconds SQLite waits on a concurrent index lock.
    pub busy_timeout_ms: u64,
}

impl Default for ResolvedConfig {
    fn default() -> Self {
        Self {
            index_path: None,
            journal_mode: SearchJournalMode::Wal,
            extraction: ExtractionConfig::default(),
            weights: SearchWeights::default(),
            default_fields: vec![
                SessionSearchField::Title,
                SessionSearchField::Prompt,
                SessionSearchField::Response,
                SessionSearchField::Thinking,
                SessionSearchField::ToolCall,
            ],
            indexed_fields: SESSION_SEARCH_FIELDS.to_vec(),
            default_limit: 20,
            max_limit: 100,
            snippet_chars: 160,
            candidate_window: 1024,
            candidate_limit: 4096,
            candidate_depth: 65_536,
            refresh_interval_ms: 86_400_000,
            active_search_refresh_ms: 5_000,
            build_sessions: 2,
            build_slice_ms: 50,
            query_wait_ms: 250,
            background_pause_ms: 5,
            warmup_cooldown_multiplier: 3.0,
            max_warmup_pause_ms: 2_000,
            warmup_delay_ms: 5_000,
            warmup: true,
            max_live_buffer_events: 10_000,
            compress_doc_bytes: 2048,
            busy_timeout_ms: 5_000,
        }
    }
}

impl ResolvedConfig {
    /// Resolves the provider configuration from its JSON row (kebab-case
    /// keys; unknown keys are ignored).
    ///
    /// # Errors
    ///
    /// `SESSION_SEARCH_INVALID_CONFIG` for a malformed or inconsistent row.
    pub fn from_value(value: &Value) -> Result<Self, SessionSearchError> {
        let mut config = Self::default();
        if value.is_null() {
            return Ok(config);
        }
        let object = value
            .as_object()
            .ok_or_else(|| invalid_config("session-search-sqlite config must be an object"))?;
        parse_index_path(object, &mut config)?;
        parse_journal_mode(object, &mut config)?;
        parse_extraction(object, &mut config)?;
        parse_default_fields(object, &mut config)?;
        parse_weights(object, &mut config)?;
        parse_limits(object, &mut config)?;
        parse_pacing(object, &mut config)?;
        finalize(config)
    }

    fn plan_config(&self) -> SearchQueryPlanConfig {
        SearchQueryPlanConfig {
            indexed_fields: self.indexed_fields.clone(),
            default_fields: self.default_fields.clone(),
            default_limit: self.default_limit,
            max_limit: self.max_limit,
        }
    }

    const fn searcher_config(&self) -> SearcherConfig {
        SearcherConfig {
            weights: self.weights,
            snippet_chars: self.snippet_chars,
            candidate_limit: self.candidate_limit,
            candidate_depth: self.candidate_depth,
            candidate_window: self.candidate_window,
        }
    }

    const fn source_config(&self) -> SourceConfig {
        SourceConfig {
            refresh_interval_ms: self.refresh_interval_ms,
            active_search_refresh_ms: self.active_search_refresh_ms,
            build_sessions: self.build_sessions,
            build_slice_ms: self.build_slice_ms,
            max_live_buffer_events: self.max_live_buffer_events,
        }
    }
}

fn parse_index_path(
    object: &serde_json::Map<String, Value>,
    config: &mut ResolvedConfig,
) -> Result<(), SessionSearchError> {
    if let Some(path) = object.get("index-path") {
        config.index_path = match path {
            Value::Null => None,
            Value::String(path) => Some(path.clone()),
            _ => {
                return Err(invalid_config(
                    "session-search-sqlite index-path must be a string",
                ));
            }
        };
    }
    Ok(())
}

fn parse_journal_mode(
    object: &serde_json::Map<String, Value>,
    config: &mut ResolvedConfig,
) -> Result<(), SessionSearchError> {
    if let Some(mode) = object.get("journal-mode") {
        let word = mode
            .as_str()
            .ok_or_else(|| invalid_config("session-search-sqlite journal-mode must be a string"))?;
        config.journal_mode = SearchJournalMode::from_wire(word).ok_or_else(|| {
            invalid_config(
                "session-search-sqlite journal-mode must be wal, delete, truncate, or persist",
            )
        })?;
    }
    Ok(())
}

fn parse_extraction(
    object: &serde_json::Map<String, Value>,
    config: &mut ResolvedConfig,
) -> Result<(), SessionSearchError> {
    config.extraction.index_thinking = bool_field(object, "index-thinking", true)?;
    config.extraction.index_tool_results = bool_field(object, "index-tool-results", false)?;
    config.extraction.max_tool_call_bytes = usize_field(object, "max-tool-call-bytes", 1_048_576)?;
    config.extraction.max_tool_result_bytes = usize_field(object, "max-tool-result-bytes", 4096)?;
    config.extraction.max_message_bytes = usize_field(object, "max-message-bytes", 1_048_576)?;
    Ok(())
}

fn parse_default_fields(
    object: &serde_json::Map<String, Value>,
    config: &mut ResolvedConfig,
) -> Result<(), SessionSearchError> {
    let Some(fields) = object.get("default-fields") else {
        return Ok(());
    };
    let array = fields
        .as_array()
        .ok_or_else(|| invalid_config("session-search-sqlite default-fields must be an array"))?;
    let mut parsed = Vec::new();
    for field in array {
        let word = field.as_str().ok_or_else(|| {
            invalid_config("session-search-sqlite default-fields entries must be strings")
        })?;
        parsed.push(SessionSearchField::from_wire(word).ok_or_else(|| {
            invalid_config(format!("session-search-sqlite unknown field {word:?}"))
        })?);
    }
    config.default_fields = parsed;
    Ok(())
}

fn parse_weights(
    object: &serde_json::Map<String, Value>,
    config: &mut ResolvedConfig,
) -> Result<(), SessionSearchError> {
    let Some(weights) = object.get("weights") else {
        return Ok(());
    };
    let map = weights
        .as_object()
        .ok_or_else(|| invalid_config("session-search-sqlite weights must be an object"))?;
    config.weights.title = weight_field(map, "title", 4.0)?;
    config.weights.prompt = weight_field(map, "prompt", 3.0)?;
    config.weights.response = weight_field(map, "response", 2.0)?;
    config.weights.thinking = weight_field(map, "thinking", 1.0)?;
    config.weights.tool_call = weight_field(map, "tool-call", 1.5)?;
    config.weights.tool_result = weight_field(map, "tool-result", 0.5)?;
    Ok(())
}

fn parse_limits(
    object: &serde_json::Map<String, Value>,
    config: &mut ResolvedConfig,
) -> Result<(), SessionSearchError> {
    config.default_limit = bounded_u64(object, "default-limit", 20, 1, u64::MAX)?;
    config.max_limit = bounded_u64(object, "max-limit", 100, 1, 1000)?;
    config.snippet_chars = bounded_usize(object, "snippet-chars", 160, 16, 4096)?;
    config.candidate_window = bounded_usize(object, "candidate-window", 1024, 1, 1_000_000)?;
    config.candidate_limit = bounded_usize(object, "candidate-limit", 4096, 1, 10_000_000)?;
    config.candidate_depth = bounded_usize(object, "candidate-depth", 65_536, 1, 10_000_000)?;
    Ok(())
}

fn parse_pacing(
    object: &serde_json::Map<String, Value>,
    config: &mut ResolvedConfig,
) -> Result<(), SessionSearchError> {
    config.refresh_interval_ms =
        bounded_u64(object, "refresh-interval-ms", 86_400_000, 0, 604_800_000)?;
    config.active_search_refresh_ms =
        bounded_u64(object, "active-search-refresh-ms", 5_000, 0, 604_800_000)?;
    config.build_sessions = bounded_usize(object, "build-sessions", 2, 1, 10_000)?;
    config.build_slice_ms = bounded_u64(object, "build-slice-ms", 50, 0, 60_000)?;
    config.query_wait_ms = bounded_u64(object, "query-wait-ms", 250, 0, 60_000)?;
    config.background_pause_ms = bounded_u64(object, "background-pause-ms", 5, 0, 60_000)?;
    config.warmup_cooldown_multiplier =
        number_field(object, "warmup-cooldown-multiplier", 3.0, 0.0, 20.0)?;
    config.max_warmup_pause_ms = bounded_u64(object, "max-warmup-pause-ms", 2_000, 1, 60_000)?;
    config.warmup_delay_ms = bounded_u64(object, "warmup-delay-ms", 5_000, 0, 300_000)?;
    config.warmup = bool_field(object, "warmup", true)?;
    config.max_live_buffer_events =
        bounded_usize(object, "max-live-buffer-events", 10_000, 1, 1_000_000)?;
    config.compress_doc_bytes = bounded_usize(object, "compress-doc-bytes", 2048, 0, 1_048_576)?;
    config.busy_timeout_ms = bounded_u64(object, "busy-timeout-ms", 5_000, 0, 60_000)?;
    Ok(())
}

fn finalize(mut config: ResolvedConfig) -> Result<ResolvedConfig, SessionSearchError> {
    config.indexed_fields = SESSION_SEARCH_FIELDS
        .into_iter()
        .filter(|field| {
            (*field != SessionSearchField::Thinking || config.extraction.index_thinking)
                && (*field != SessionSearchField::ToolResult
                    || config.extraction.index_tool_results)
        })
        .collect();
    let mut default_fields = Vec::new();
    for field in &config.default_fields {
        if config.indexed_fields.contains(field) && !default_fields.contains(field) {
            default_fields.push(*field);
        }
    }
    config.default_fields = default_fields;
    if config.default_fields.is_empty() {
        return Err(invalid_config(
            "session-search-sqlite defaultFields selects no indexed field",
        ));
    }
    if config.default_limit > config.max_limit {
        return Err(invalid_config(
            "session-search-sqlite defaultLimit exceeds maxLimit",
        ));
    }
    if config.candidate_limit > config.candidate_depth {
        return Err(invalid_config(
            "session-search-sqlite candidateLimit exceeds candidateDepth",
        ));
    }
    Ok(config)
}

fn invalid_config(message: impl Into<String>) -> SessionSearchError {
    SessionSearchError::new(SessionSearchErrorCode::InvalidConfig, message)
}

fn bool_field(
    object: &serde_json::Map<String, Value>,
    key: &str,
    default: bool,
) -> Result<bool, SessionSearchError> {
    match object.get(key) {
        None | Some(Value::Null) => Ok(default),
        Some(Value::Bool(value)) => Ok(*value),
        Some(_) => Err(invalid_config(format!(
            "session-search-sqlite {key} must be a boolean"
        ))),
    }
}

fn number_field(
    object: &serde_json::Map<String, Value>,
    key: &str,
    default: f64,
    min: f64,
    max: f64,
) -> Result<f64, SessionSearchError> {
    match object.get(key) {
        None | Some(Value::Null) => Ok(default),
        Some(Value::Number(number)) => {
            let value = number.as_f64().unwrap_or(f64::NAN);
            if !value.is_finite() || value < min || value > max {
                return Err(invalid_config(format!(
                    "session-search-sqlite {key} must be between {min} and {max}"
                )));
            }
            Ok(value)
        }
        Some(_) => Err(invalid_config(format!(
            "session-search-sqlite {key} must be a number"
        ))),
    }
}

fn weight_field(
    object: &serde_json::Map<String, Value>,
    key: &str,
    default: f64,
) -> Result<f64, SessionSearchError> {
    match object.get(key) {
        None | Some(Value::Null) => Ok(default),
        Some(Value::Number(number)) => {
            let value = number.as_f64().unwrap_or(f64::NAN);
            if !value.is_finite() || value < 0.0 {
                return Err(invalid_config(format!(
                    "session-search-sqlite weights.{key} must be a non-negative number"
                )));
            }
            Ok(value)
        }
        Some(_) => Err(invalid_config(format!(
            "session-search-sqlite weights.{key} must be a number"
        ))),
    }
}

fn bounded_u64(
    object: &serde_json::Map<String, Value>,
    key: &str,
    default: u64,
    min: u64,
    max: u64,
) -> Result<u64, SessionSearchError> {
    match object.get(key) {
        None | Some(Value::Null) => Ok(default),
        Some(Value::Number(number)) => {
            let value = number.as_u64().ok_or_else(|| {
                invalid_config(format!(
                    "session-search-sqlite {key} must be an integer between {min} and {max}"
                ))
            })?;
            if value < min || value > max {
                return Err(invalid_config(format!(
                    "session-search-sqlite {key} must be an integer between {min} and {max}"
                )));
            }
            Ok(value)
        }
        Some(_) => Err(invalid_config(format!(
            "session-search-sqlite {key} must be an integer between {min} and {max}"
        ))),
    }
}

fn bounded_usize(
    object: &serde_json::Map<String, Value>,
    key: &str,
    default: usize,
    min: usize,
    max: usize,
) -> Result<usize, SessionSearchError> {
    let value = bounded_u64(object, key, default as u64, min as u64, max as u64)?;
    usize::try_from(value).map_err(|_error| {
        invalid_config(format!(
            "session-search-sqlite {key} must be an integer between {min} and {max}"
        ))
    })
}

fn usize_field(
    object: &serde_json::Map<String, Value>,
    key: &str,
    default: usize,
) -> Result<usize, SessionSearchError> {
    bounded_usize(object, key, default, 0, 1_048_576)
}

/// One open index connection.
struct OpenIndex {
    conn: Connection,
}

/// The provider's mutable state behind one mutex.
struct ProviderState {
    source: PersistenceSource,
    index: Option<OpenIndex>,
    closed: bool,
}

/// The SQLite FTS5 provider of `session-search`.
pub struct SearchProvider {
    config: ResolvedConfig,
    folder: TextFolder,
    wire: Arc<dyn PersistenceWire>,
    state: Mutex<ProviderState>,
}

impl std::fmt::Debug for SearchProvider {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SearchProvider")
            .field("config", &self.config)
            .finish_non_exhaustive()
    }
}

impl SearchProvider {
    /// Builds the provider over its resolved config and persistence wire.
    #[must_use]
    pub fn new(config: ResolvedConfig, wire: Arc<dyn PersistenceWire>) -> Self {
        let warn: Box<dyn Fn(&str) + Send + Sync> = Box::new(|message| {
            let _ = writeln!(std::io::stderr(), "fr: session-search: {message}");
        });
        let source = PersistenceSource::new(config.extraction, config.source_config(), warn);
        Self {
            config,
            folder: TextFolder::new(),
            wire,
            state: Mutex::new(ProviderState {
                source,
                index: None,
                closed: false,
            }),
        }
    }

    /// Reports whether the backend is enabled, which fields are indexed, and
    /// the largest accepted limit.
    #[must_use]
    pub fn capabilities(&self) -> SessionSearchCapabilities {
        let enabled = self.state.lock().is_ok_and(|state| !state.closed);
        SessionSearchCapabilities {
            enabled,
            indexed_fields: self.config.indexed_fields.clone(),
            max_limit: self.config.max_limit,
        }
    }

    /// Records a newly announced session (seeded or forked history).
    pub fn on_created(&self, session_id: &str, seq: u64) {
        if let Ok(mut state) = self.state.lock()
            && !state.closed
        {
            state.source.created(session_id, seq);
        }
    }

    /// Buffers one appended live event.
    pub fn on_event(&self, session_id: &str, event: IndexedEvent) {
        if let Ok(mut state) = self.state.lock()
            && !state.closed
        {
            state.source.observe(session_id, event);
        }
    }

    /// Drops a disposed live session's buffer.
    pub fn on_disposed(&self, session_id: &str) {
        if let Ok(mut state) = self.state.lock()
            && !state.closed
        {
            state.source.disposed(session_id);
        }
    }

    /// Streams ranked cross-session hits in batches, ending with one `done`
    /// frame.
    ///
    /// # Errors
    ///
    /// The closed, disabled, invalid, or index failure taxonomy.
    #[expect(
        clippy::significant_drop_tightening,
        reason = "the searcher borrows the connection owned by the locked provider state"
    )]
    pub fn stream(
        &self,
        request: &SessionSearchStreamRequest,
    ) -> Result<SessionSearchStreamReply, SessionSearchError> {
        let spec = resolve_session_search_query(&request.query, &self.config.plan_config())?;
        let compiled = compile_query(&spec.query, &self.folder);
        let predicate = compile_session_predicate(&spec);
        let Some(compiled) = compiled.filter(|_| !predicate.impossible) else {
            return Ok(SessionSearchStreamReply {
                frames: vec![SessionSearchStreamFrame::Done {
                    has_more: false,
                    complete: true,
                    progress: None,
                }],
            });
        };
        let options = request.options.unwrap_or_default();
        let mut state = self.lock_open()?;
        let progress = self.ready(&mut state, options.continuation != Some(true))?;
        let ProviderState { index, .. } = &*state;
        let index = index.as_ref().ok_or_else(closed_error)?;
        let searcher_config = self.config.searcher_config();
        let searcher = SessionSearcher::new(&index.conn, &searcher_config, &self.folder);
        let (batches, has_more) = searcher.sessions(
            &spec,
            &compiled,
            &predicate,
            options.prefer_content_excerpt == Some(true),
        )?;
        let mut frames: Vec<SessionSearchStreamFrame> = batches
            .into_iter()
            .map(|items| SessionSearchStreamFrame::Matches { items })
            .collect();
        frames.push(done_frame(&progress, has_more));
        Ok(SessionSearchStreamReply { frames })
    }

    /// Collects the streamed hits into one bounded result.
    ///
    /// # Errors
    ///
    /// The closed, disabled, invalid, or index failure taxonomy.
    pub fn search(
        &self,
        request: &SessionSearchRequest,
    ) -> Result<SessionSearchResult, SessionSearchError> {
        let reply = self.stream(&SessionSearchStreamRequest {
            query: request.query.clone(),
            options: request.options,
        })?;
        Ok(collect_frames(&reply.frames))
    }

    /// Searches semantic fields within one session.
    ///
    /// # Errors
    ///
    /// The closed, disabled, invalid, not-found, or index failure taxonomy.
    #[expect(
        clippy::significant_drop_tightening,
        reason = "the searcher borrows the connection owned by the locked provider state"
    )]
    pub fn search_session(
        &self,
        request: &SessionSearchWithinRequest,
    ) -> Result<SessionSearchWithinResult, SessionSearchError> {
        let spec = resolve_within_search_query(&request.query, &self.config.plan_config())?;
        let mut state = self.lock_open()?;
        let _progress = self.ready(&mut state, true)?;
        let ProviderState { source, index, .. } = &mut *state;
        let index = index.as_ref().ok_or_else(closed_error)?;
        let complete = source.ensure(
            self.wire.as_ref(),
            &index.conn,
            &self.folder,
            self.config.compress_doc_bytes,
            &spec.session_id,
        )?;
        let searcher_config = self.config.searcher_config();
        let searcher = SessionSearcher::new(&index.conn, &searcher_config, &self.folder);
        let Some(session) = searcher.session(&spec.session_id)? else {
            return Err(SessionSearchError::new(
                SessionSearchErrorCode::SessionNotFound,
                format!("session \"{}\" is not stored", spec.session_id),
            ));
        };
        let header = SessionSearchWithinResult {
            session_id: spec.session_id.clone(),
            cwd: session.cwd.clone(),
            items: Vec::new(),
            has_more: false,
            complete,
        };
        let Some(compiled) = compile_query(&spec.query, &self.folder) else {
            return Ok(header);
        };
        if !spec.search_title && spec.event_fields.is_empty() {
            return Ok(header);
        }
        let hits = searcher.within_session(&spec, &compiled, session.session_key)?;
        let limit = usize::try_from(spec.limit).unwrap_or(usize::MAX);
        let has_more = hits.len() > limit;
        Ok(SessionSearchWithinResult {
            items: hits.into_iter().take(limit).collect(),
            has_more,
            ..header
        })
    }

    /// Stops accepting queries and closes the index.
    pub fn close(&self) {
        let Ok(mut state) = self.state.lock() else {
            return;
        };
        state.closed = true;
        if let Some(index) = state.index.take() {
            let _ = index
                .conn
                .execute(sql::REMOVE_WRITER, [state.source.instance()]);
        }
    }

    /// Runs one paced background indexing slice (dsh `background` →
    /// `update(false)`): opens the index on first use, never waits for the
    /// store to settle, and reports what remains outstanding.
    ///
    /// # Errors
    ///
    /// The closed, source-unavailable, or index failure taxonomy.
    #[expect(
        clippy::significant_drop_tightening,
        reason = "the source update borrows the connection owned by the locked provider state"
    )]
    pub fn background_slice(
        &self,
        stopped: &dyn Fn() -> bool,
    ) -> Result<IndexProgress, SessionSearchError> {
        let mut state = self.lock_open()?;
        let ProviderState { source, index, .. } = &mut *state;
        let index = index.as_ref().ok_or_else(closed_error)?;
        let progress = source.update(
            self.wire.as_ref(),
            &index.conn,
            &self.folder,
            self.config.compress_doc_bytes,
            stopped,
            false,
        )?;
        if progress.idle && !progress.complete {
            let _ = reclaim_free_pages(&index.conn);
        }
        Ok(progress)
    }

    fn lock_open(&self) -> Result<std::sync::MutexGuard<'_, ProviderState>, SessionSearchError> {
        let mut state = self.state.lock().map_err(|_error| {
            SessionSearchError::new(
                SessionSearchErrorCode::IndexFailed,
                "session search state lock poisoned",
            )
        })?;
        if state.closed {
            return Err(closed_error());
        }
        if state.index.is_none() {
            let index = self.open_index(&mut state)?;
            state.index = Some(index);
        }
        Ok(state)
    }

    fn open_index(&self, state: &mut ProviderState) -> Result<OpenIndex, SessionSearchError> {
        let options_key = serde_json::to_string(&serde_json::json!([
            TEXT_FOLD_VERSION,
            self.config.extraction,
            self.config.compress_doc_bytes,
        ]))
        .unwrap_or_else(|_| "[]".to_owned());
        let persistence_id = self.wire.persistence_id().map_err(|error| {
            SessionSearchError::new(
                SessionSearchErrorCode::SourceUnavailable,
                format!("the Session store could not be read: {error}"),
            )
        })?;
        let source_tag = persistence_id
            .clone()
            .unwrap_or_else(|| state.source.instance().to_owned());
        let path = self.config.index_path.as_ref().map_or_else(
            || default_index_path(persistence_id.as_deref(), &options_key),
            Clone::clone,
        );
        let conn =
            open_search_database(&path, self.config.journal_mode, self.config.busy_timeout_ms)?;
        let result = transaction(&conn, || {
            let meta: Option<(String, String)> = conn
                .query_row(sql::READ_META, [], |row| Ok((row.get(0)?, row.get(1)?)))
                .map(Some)
                .or_else(|error| match error {
                    rusqlite::Error::QueryReturnedNoRows => Ok(None),
                    other => Err(SessionSearchError::new(
                        SessionSearchErrorCode::IndexFailed,
                        format!("failed to read session-search metadata: {other}"),
                    )),
                })?;
            let matches = meta
                .as_ref()
                .is_some_and(|(tag, key)| tag == &source_tag && key == &options_key);
            if !matches {
                rebuild_derived_tables(&conn)?;
                conn.execute(sql::WRITE_META, rusqlite::params![source_tag, options_key])
                    .map_err(|error| {
                        SessionSearchError::new(
                            SessionSearchErrorCode::IndexFailed,
                            format!("failed to write session-search metadata: {error}"),
                        )
                    })?;
            }
            conn.execute(
                sql::ADD_WRITER,
                rusqlite::params![state.source.instance(), i64::from(std::process::id())],
            )
            .map_err(|error| {
                SessionSearchError::new(
                    SessionSearchErrorCode::IndexFailed,
                    format!("failed to register session-search writer: {error}"),
                )
            })?;
            Ok(())
        });
        result?;
        state.source.attach();
        Ok(OpenIndex { conn })
    }

    fn ready(
        &self,
        state: &mut ProviderState,
        discover: bool,
    ) -> Result<IndexProgress, SessionSearchError> {
        let started = Instant::now();
        let wait = Duration::from_millis(self.config.query_wait_ms);
        loop {
            let ProviderState { source, index, .. } = &mut *state;
            let index = index.as_ref().ok_or_else(closed_error)?;
            let progress = source.update(
                self.wire.as_ref(),
                &index.conn,
                &self.folder,
                self.config.compress_doc_bytes,
                &|| false,
                discover,
            )?;
            if progress.complete || progress.idle || started.elapsed() >= wait {
                if progress.idle && !progress.complete {
                    let _ = reclaim_free_pages(&index.conn);
                }
                return Ok(progress);
            }
        }
    }
}

fn closed_error() -> SessionSearchError {
    SessionSearchError::new(SessionSearchErrorCode::Closed, "session search is closed")
}

fn done_frame(progress: &IndexProgress, has_more: bool) -> SessionSearchStreamFrame {
    let progress_field = if progress.complete {
        None
    } else {
        let (state, counts) = progress.progress.clone().unwrap_or_else(|| {
            (
                if progress.idle { "settled" } else { "indexing" }.to_owned(),
                None,
            )
        });
        Some(SessionSearchProgress {
            state,
            counts: counts.map(|(indexed, total)| SessionSearchProgressCounts { indexed, total }),
        })
    };
    SessionSearchStreamFrame::Done {
        has_more,
        complete: progress.complete,
        progress: progress_field,
    }
}

/// Selects the disposable index of a store and its indexed text format (dsh
/// `defaultIndexPath`).
#[must_use]
pub fn default_index_path(persistence_id: Option<&str>, options_key: &str) -> String {
    let Some(persistence_id) = persistence_id else {
        return ":memory:".to_owned();
    };
    let key = sha2::Sha256::digest(
        serde_json::to_vec(&serde_json::json!([persistence_id, options_key])).unwrap_or_default(),
    );
    let mut hex = String::with_capacity(key.len() * 2);
    for byte in key {
        let _ = write!(hex, "{byte:02x}");
    }
    fr_home()
        .map(|home| {
            home.join("cache")
                .join("session-search")
                .join(format!("{hex}.sqlite"))
        })
        .map_or_else(
            || ":memory:".to_owned(),
            |path| path.to_string_lossy().into_owned(),
        )
}

fn fr_home() -> Option<PathBuf> {
    if let Ok(home) = fr_config::process::var("FR_HOME")
        && !home.trim().is_empty()
    {
        return Some(PathBuf::from(home));
    }
    fr_config::process::var("HOME")
        .ok()
        .filter(|home| !home.trim().is_empty())
        .map(|home| PathBuf::from(home).join(".fly-rafter"))
}

#[cfg(test)]
mod tests;
