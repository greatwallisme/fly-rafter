//! `fr-session-stats` — the `sessionStats` projection unit (dsh
//! `@deepseek-ai/dsh-session-stats` 1:1).
//!
//! This crate is a cdylib plugin (ABI v10) that provides no service of its
//! own: its whole purpose is to register the `sessionStats` projection unit
//! (stateVersion 1) with the `session-projections` relay, so clients render
//! whole-log turn/step counts and LLM/tool/first-token/decode wall times that
//! paging and compaction cannot change. It owns only the fold; delivery is
//! the seam's.
//!
//! The unit's wire view is the eight-totals [`types::SessionStatsProjection`],
//! so the client (`web/src/components/stats/StatsPills.tsx` `useSessionStats`)
//! swaps the window-scoped fallback for the durable projection wholesale.

pub mod projection;
pub mod types;

pub mod plugin_shell;
