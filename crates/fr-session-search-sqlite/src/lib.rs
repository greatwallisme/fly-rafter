//! `fr-session-search-sqlite` — the `session-search` service provider (dsh
//! `@deepseek-ai/dsh-session-search-sqlite` 1:1).
//!
//! A disposable SQLite FTS5 trigram index over session titles, user prompts,
//! assistant responses, thinking, tool calls, and optional tool results. It
//! reads sessions through the `session-persistence` service, so it covers
//! every persistence backend, and listens to the live session lifecycle
//! events. Queries match folded substrings (word fragments, numbers, CJK,
//! emoji), rank by the dsh scoring formula, and return UTF-16 highlight
//! intervals.

pub mod casefold;
pub mod database;
pub mod extract;
pub mod index;
pub mod matcher;
pub mod plugin_shell;
pub mod query_plan;
pub mod searcher;
pub mod source;
pub mod sql;
pub mod text;
pub mod warmup;
pub mod writer;
