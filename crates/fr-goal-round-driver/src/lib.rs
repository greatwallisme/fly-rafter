// Rust guideline compliant 2026-12-31
//! The goal-round driver plugin (dsh `@deepseek-ai/dsh-goal-round-driver`
//! 1:1): automatic same-session continuation of an active armed goal while
//! the agent is idle and the configured round allowance remains.
//!
//! Split: [`prompt`] renders the model-visible `<goal_round>` prompt,
//! [`driver`] owns the scheduling state machine and its seams,
//! [`outbound`] adapts the fr service wire onto those seams, and
//! [`plugin_shell`] is the only `dougong-abi` consumer (descriptor,
//! worker thread, event/waterfall entries, teardown).

pub mod driver;
pub mod outbound;
pub mod plugin_shell;
pub mod prompt;

// The dylib export table lives in its own module (the 18b CGU co-location
// finding): the version script promotes the export symbol to a GC root in
// every cdylib link, so its codegen unit must never share an object with
// generic monomorphizations a dependent crate's rlib link could pull.
mod export;

#[cfg(test)]
mod driver_tests;
