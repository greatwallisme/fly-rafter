// Rust guideline compliant 2026-11-24
//! The M5 Web interaction answerer (appendix v3 §6.1/§11.8; PRD 19.2 clause 58).
//!
//! This artifact owns the `approval` and `user-questions` answerer endpoints
//! for the Web entry: a request is forwarded as one scoped waterfall on the
//! gateway (`start-waterfall`) and the caller polls the gateway's settled
//! queue (`take-settled`) until the browser answers via `$events/result` — or
//! the stop latch, the wait budget, or a disconnect ends the wait, which maps
//! fail-closed to a delegate.
//!
//! Why a separate artifact: a dougong per-instance lock is held across every
//! foreign entry, and the gateway's `rpc-dispatch` calls `webApi#rpc-call`
//! while holding the gateway's own lock. An answerer that lived inside
//! `fr-web-api` would form the lock cycle `L_fw → L_gw → L_fw` (the answerer
//! polls the gateway inside its `call`; the gateway requires `fr-web-api`
//! inside its dispatch), so a pending approval plus one concurrent browser
//! session RPC tripped `reentrancy_cycle` and mis-delegated the ask or failed
//! the RPC. This row's lock (`L_ans`) sits on no answer-delivery path: the
//! chain is one-way `L_approval → L_ans → L_gw → L_fw` with no edge back.

pub mod plugin_shell;
pub mod wait;

/// The provided service name (`dougong` resolves grants by service).
pub const SERVICE_NAME: &str = "web-answerer";
