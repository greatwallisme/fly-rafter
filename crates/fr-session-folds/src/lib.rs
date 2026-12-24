// Rust guideline compliant 2026-12-24
//! `fr-session-folds` — the pure projection fold/view activation.
//!
//! The `session-projections` relay invokes projection fold/view endpoints
//! while holding its own activation lock. Keeping those pure endpoints on
//! the stateful owners (`agent`, `subagents`) let a relay fold wait on a
//! lifecycle lock held across a child-realm teardown thread join: a wait
//! graph cannot see thread joins, so the ring deadlocked instead of
//! returning `reentrancy_cycle`. This activation owns no state and makes
//! no outbound calls inside its service handlers, so its lock is never
//! held across a wait.

pub mod plugin_shell;

#[cfg(test)]
mod tests;
