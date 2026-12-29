//! The `session-search` wire shapes (dsh `@deepseek-ai/dsh-session-search`
//! 1:1): semantic fields, query filters, streamed result frames, and the
//! closed error taxonomy.
//!
//! The service contract lives in [`crate::services::session_search`]; this
//! module carries the JSON documents that cross the dynamic channel. Field
//! names are protocol-wire-verbatim (camelCase) and exempt from the project
//! naming rule.

use serde::{Deserialize, Serialize};

/// Every semantic field in canonical display order (dsh
/// `SESSION_SEARCH_FIELDS`).
pub const SESSION_SEARCH_FIELDS: [SessionSearchField; 6] = [
    SessionSearchField::Title,
    SessionSearchField::Prompt,
    SessionSearchField::Response,
    SessionSearchField::Thinking,
    SessionSearchField::ToolCall,
    SessionSearchField::ToolResult,
];

/// Searchable semantic field kinds across session titles and events;
/// `prompt` is text the user sent (dsh `SessionSearchField`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum SessionSearchField {
    /// Session title (`session/title`).
    Title,
    /// User-sent prompt text (`user/message` with `source.kind == "user"`).
    Prompt,
    /// Assistant response text (`assistant/message` text blocks).
    Response,
    /// Assistant reasoning text (`assistant/message` reasoning blocks).
    Thinking,
    /// Tool name and arguments (`tool/call`).
    ToolCall,
    /// Tool result text and error fields (`tool/result`).
    ToolResult,
}

impl SessionSearchField {
    /// The wire word (dsh field string).
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Title => "title",
            Self::Prompt => "prompt",
            Self::Response => "response",
            Self::Thinking => "thinking",
            Self::ToolCall => "tool-call",
            Self::ToolResult => "tool-result",
        }
    }

    /// Parses one wire word; `None` for an unknown field.
    #[must_use]
    pub fn from_wire(word: &str) -> Option<Self> {
        SESSION_SEARCH_FIELDS
            .into_iter()
            .find(|field| field.as_str() == word)
    }
}

/// Closed error codes thrown by the session-search service (dsh
/// `SessionSearchErrorCode`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SessionSearchErrorCode {
    /// The caller's signal aborted the search.
    Aborted,
    /// The provider was closed; it accepts no further queries.
    Closed,
    /// No usable `session-search`: none is mounted, or it reports
    /// `capabilities().enabled: false`.
    Disabled,
    /// The provider's index could not be opened, read, or written.
    IndexFailed,
    /// The provider configuration was rejected when it loaded.
    InvalidConfig,
    /// A filter, range, or field selection of the request was rejected.
    InvalidFilter,
    /// The requested `limit` is not a positive integer within `maxLimit`.
    InvalidLimit,
    /// The search text is empty, contains NUL, or is not a string.
    InvalidQuery,
    /// `searchSession()` named a session the source does not store.
    SessionNotFound,
    /// The store the provider reads sessions from is missing or unreadable.
    SourceUnavailable,
}

impl SessionSearchErrorCode {
    /// The wire code word.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Aborted => "SESSION_SEARCH_ABORTED",
            Self::Closed => "SESSION_SEARCH_CLOSED",
            Self::Disabled => "SESSION_SEARCH_DISABLED",
            Self::IndexFailed => "SESSION_SEARCH_INDEX_FAILED",
            Self::InvalidConfig => "SESSION_SEARCH_INVALID_CONFIG",
            Self::InvalidFilter => "SESSION_SEARCH_INVALID_FILTER",
            Self::InvalidLimit => "SESSION_SEARCH_INVALID_LIMIT",
            Self::InvalidQuery => "SESSION_SEARCH_INVALID_QUERY",
            Self::SessionNotFound => "SESSION_SEARCH_SESSION_NOT_FOUND",
            Self::SourceUnavailable => "SESSION_SEARCH_SOURCE_UNAVAILABLE",
        }
    }

    /// Parses one wire code word; `None` for an unknown code.
    #[must_use]
    pub fn from_wire(word: &str) -> Option<Self> {
        [
            Self::Aborted,
            Self::Closed,
            Self::Disabled,
            Self::IndexFailed,
            Self::InvalidConfig,
            Self::InvalidFilter,
            Self::InvalidLimit,
            Self::InvalidQuery,
            Self::SessionNotFound,
            Self::SourceUnavailable,
        ]
        .into_iter()
        .find(|code| code.as_str() == word)
    }
}

/// The typed session-search failure (dsh `SessionSearchError`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SessionSearchError {
    /// The closed taxonomy code.
    pub code: SessionSearchErrorCode,
    /// The failure text.
    pub message: String,
}

impl SessionSearchError {
    /// Builds one failure over the closed code.
    #[must_use]
    pub fn new(code: SessionSearchErrorCode, message: impl Into<String>) -> Self {
        Self {
            code,
            message: message.into(),
        }
    }

    /// The wire error text the dynamic channel carries: `"<CODE>: <message>"`.
    #[must_use]
    pub fn to_wire(&self) -> String {
        format!("{}: {}", self.code.as_str(), self.message)
    }
}

/// Splits one wire error text back into its code and message; a text without
/// a known code prefix keeps the whole text as the message.
#[must_use]
pub fn parse_wire_error(text: &str) -> (Option<SessionSearchErrorCode>, &str) {
    if let Some((prefix, rest)) = text.split_once(": ")
        && let Some(code) = SessionSearchErrorCode::from_wire(prefix)
    {
        return (Some(code), rest);
    }
    (None, text)
}

/// Inclusive range over non-negative safe integers such as Unix epoch
/// milliseconds (dsh `SessionSearchNumberRange`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct SessionSearchNumberRange {
    /// Inclusive lower bound; omitted means unbounded below.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub from: Option<u64>,
    /// Inclusive upper bound; omitted means unbounded above.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub to: Option<u64>,
}

/// Cross-session search scope (dsh `SessionSearchScope`).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "kebab-case")]
pub enum SessionSearchScope {
    /// All sessions.
    #[default]
    Global,
    /// Sessions under selected workspaces (canonical absolute paths matched
    /// against session `cwd`; an empty list matches no session).
    Workspace {
        /// Canonical absolute workspace directory paths.
        paths: Vec<String>,
    },
}

/// Cross-session or workspace-scoped search request (dsh
/// `SessionSearchQuery`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SessionSearchQuery {
    /// Caller search text; surrounding whitespace is ignored and empty
    /// queries are rejected.
    pub query: String,
    /// Global or workspace scope; defaults to `{ kind: 'global' }`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub scope: Option<SessionSearchScope>,
    /// Keep only sessions whose header records a working directory.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub require_cwd: Option<bool>,
    /// Semantic fields to search; omission uses the provider's default set.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub fields: Option<Vec<SessionSearchField>>,
    /// Restrict results to this allowlist of session ids.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub include_session_ids: Option<Vec<String>>,
    /// Exclude these session ids before ranking and `limit`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub exclude_session_ids: Option<Vec<String>>,
    /// Restrict session `origin` values (`null` matches ordinary top-level
    /// sessions with no `origin`).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub origins: Option<Vec<Option<String>>>,
    /// Restrict parent session identities (`null` matches root sessions).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub parent_sessions: Option<Vec<Option<String>>>,
    /// Inclusive session `createdAt` timestamp filter.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub created_at: Option<SessionSearchNumberRange>,
    /// Inclusive matched-event timestamp filter.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub event_time: Option<SessionSearchNumberRange>,
    /// Inclusive matched-event sequence filter.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub event_seq: Option<SessionSearchNumberRange>,
    /// Maximum ranked session hits to emit.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub limit: Option<u64>,
}

/// Single-session search request (dsh `SessionSearchWithinQuery`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SessionSearchWithinQuery {
    /// Target session to search within.
    pub session_id: String,
    /// Caller search text.
    pub query: String,
    /// Semantic fields to search.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub fields: Option<Vec<SessionSearchField>>,
    /// Inclusive matched-event sequence filter.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub seq: Option<SessionSearchNumberRange>,
    /// Inclusive matched-event timestamp filter.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub time: Option<SessionSearchNumberRange>,
    /// Maximum ranked matches to return.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub limit: Option<u64>,
}

/// Per-call execution options (dsh `SessionSearchOptions`).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SessionSearchOptions {
    /// Prefer a matching non-title excerpt for each cross-session hit without
    /// changing its rank.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub prefer_content_excerpt: Option<bool>,
    /// Marks a later page or an automatic retry of the same search.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub continuation: Option<bool>,
}

/// Half-open UTF-16 code-unit highlight interval `[start, end)` within a
/// snippet (dsh `SessionSearchHighlightSpan`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct SessionSearchHighlightSpan {
    /// Inclusive UTF-16 code-unit start offset.
    pub start: usize,
    /// Exclusive UTF-16 code-unit end offset.
    pub end: usize,
}

/// Highlighted excerpt from one matched field (dsh `SessionSearchMatch`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SessionSearchMatch {
    /// Semantic field that produced this excerpt.
    pub field: SessionSearchField,
    /// Event sequence in the session log, or `null` when matched from
    /// session metadata without an event seq.
    pub seq: Option<u64>,
    /// Event or title timestamp in Unix epoch milliseconds.
    pub time: i64,
    /// Bounded plain-text excerpt containing the matched terms.
    pub snippet: String,
    /// Non-overlapping, ascending UTF-16 code-unit intervals within
    /// `snippet` that matched the query.
    pub highlights: Vec<SessionSearchHighlightSpan>,
}

/// Ranked session hit carrying metadata and one representative match (dsh
/// `SessionSearchSessionHit`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SessionSearchSessionHit {
    /// Matched session identity.
    pub session_id: String,
    /// Latest known session title when available.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    /// Canonical working directory recorded on the session header.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub cwd: Option<String>,
    /// Session creation timestamp in Unix epoch milliseconds.
    pub created_at: i64,
    /// Direct parent session identity when present.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub parent_session: Option<String>,
    /// Highlighted match chosen when the session is emitted.
    pub r#match: SessionSearchMatch,
}

/// Incomplete coverage progress of a `done` frame (dsh
/// `SessionSearchStreamFrame` progress).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SessionSearchProgress {
    /// `indexing`, `settled`, or `failed`.
    pub state: String,
    /// Indexed and total session counts when known.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub counts: Option<SessionSearchProgressCounts>,
}

/// Indexed and total session counts of a progress frame.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct SessionSearchProgressCounts {
    /// Sessions whose stored history is indexed.
    pub indexed: u64,
    /// Sessions known to the store.
    pub total: u64,
}

/// Incremental frame emitted by the streamed search (dsh
/// `SessionSearchStreamFrame`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "kebab-case")]
pub enum SessionSearchStreamFrame {
    /// Newly found session hits, best first within the batch.
    Matches {
        /// Newly found session hits.
        items: Vec<SessionSearchSessionHit>,
    },
    /// Terminal frame.
    Done {
        /// Whether the provider found matching sessions beyond the limit.
        #[serde(rename = "hasMore")]
        has_more: bool,
        /// Whether the provider's index held the whole stored history.
        complete: bool,
        /// Incomplete coverage: retry only while indexing.
        #[serde(skip_serializing_if = "Option::is_none")]
        progress: Option<SessionSearchProgress>,
    },
}

/// Complete collected result of a cross-session search (dsh
/// `SessionSearchResult`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SessionSearchResult {
    /// Session hits in arrival order, bounded by `limit`.
    pub items: Vec<SessionSearchSessionHit>,
    /// Whether the provider found matching sessions beyond `items.length`.
    pub has_more: bool,
    /// Whether the provider's index held the whole stored history.
    pub complete: bool,
}

/// Complete collected result of a single-session search (dsh
/// `SessionSearchWithinResult`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SessionSearchWithinResult {
    /// Target session identity.
    pub session_id: String,
    /// Canonical working directory recorded on the session header.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub cwd: Option<String>,
    /// Ranked event or title matches within the session.
    pub items: Vec<SessionSearchMatch>,
    /// Whether additional matches existed beyond `items.length`.
    pub has_more: bool,
    /// Whether the session's whole stored history was searchable.
    pub complete: bool,
}

/// Static capabilities and current availability of a mounted provider (dsh
/// `SessionSearchCapabilities`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SessionSearchCapabilities {
    /// Whether the backend is currently enabled and has an accessible source
    /// store.
    pub enabled: bool,
    /// Semantic fields currently indexed and searchable.
    pub indexed_fields: Vec<SessionSearchField>,
    /// Maximum accepted `limit` per query.
    pub max_limit: u64,
}

/// The streamed request document the service face carries.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SessionSearchStreamRequest {
    /// The cross-session query.
    pub query: SessionSearchQuery,
    /// Per-call options.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub options: Option<SessionSearchOptions>,
}

/// The streamed reply document: every frame the provider emitted, in order.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SessionSearchStreamReply {
    /// The frames (`matches` batches followed by one `done`).
    pub frames: Vec<SessionSearchStreamFrame>,
}

/// One `session-search#stream-open` reply: the opening frame plus the poll
/// token (`closed` when the opening frame was also the terminal one).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SessionSearchStreamOpenReply {
    /// The poll token (`""` when `closed`).
    pub token: String,
    /// The opening frame.
    pub frame: SessionSearchStreamFrame,
    /// The next poll cursor (frames delivered so far).
    pub cursor: u64,
    /// Whether the stream ended with the opening frame.
    pub closed: bool,
}

/// One `session-search#stream-poll` reply.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SessionSearchStreamPollReply {
    /// The frames delivered by this poll (at most one frame; empty when the
    /// token is gone or the stream is closed).
    pub frames: Vec<SessionSearchStreamFrame>,
    /// The next poll cursor.
    pub cursor: u64,
    /// Whether the stream is finished.
    pub closed: bool,
}

/// The unary search request document.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SessionSearchRequest {
    /// The cross-session query.
    pub query: SessionSearchQuery,
    /// Per-call options.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub options: Option<SessionSearchOptions>,
}

/// The single-session search request document.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SessionSearchWithinRequest {
    /// The single-session query.
    pub query: SessionSearchWithinQuery,
}

/// Collects streamed frames into one bounded result (the dsh `search()`
/// collector over `stream()`), stopping at the first `done` frame.
#[must_use]
pub fn collect_frames(frames: &[SessionSearchStreamFrame]) -> SessionSearchResult {
    let mut items = Vec::new();
    for frame in frames {
        match frame {
            SessionSearchStreamFrame::Matches { items: batch } => {
                items.extend(batch.iter().cloned());
            }
            SessionSearchStreamFrame::Done {
                has_more, complete, ..
            } => {
                return SessionSearchResult {
                    items,
                    has_more: *has_more,
                    complete: *complete,
                };
            }
        }
    }
    SessionSearchResult {
        items,
        has_more: false,
        complete: false,
    }
}
