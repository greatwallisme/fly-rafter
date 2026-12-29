//! The `enter_worktree` / `exit_worktree` tool plugin (dsh 0.4
//! `packages/experimental/tool-worktree` 1:1; PRD 19.2 entry 134).
//!
//! The plugin registers the two tool rows on the tools fabric and serves
//! their execute/render/present-call endpoints on its own face. The
//! bodies forward to the `worktrees` service with the calling agent and
//! the execution token the runtime abort probe reads; the canonical
//! results are the entered/exited checkout records.

pub mod catalog_gen;
pub mod dialect;
pub mod plugin_shell;
pub mod schema;
pub mod tool_texts_v4;

// The dylib export table lives in its own module (the 18b CGU
// co-location finding): the version script promotes the export symbol to
// a GC root in every cdylib link, so its codegen unit must never share
// an object with generic monomorphizations a dependent crate's rlib link
// could pull.
mod export;
