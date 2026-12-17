//! The `create_worktree` tool plugin (dsh
//! `packages/experimental/tool-worktree` 1:1; PRD 19.2 entry 134).
//!
//! The plugin registers the `create_worktree` tool row on the tools
//! fabric and serves its execute/render/present-call endpoints on its own
//! face. The body forwards to the `worktrees` service with the calling
//! agent and the execution token the runtime abort probe reads; the
//! canonical result is the created checkout record
//! `{path, branch, baseCommit, repositoryRoot}`.

pub mod catalog_gen;
pub mod dialect;
pub mod plugin_shell;
pub mod schema;

// The dylib export table lives in its own module (the 18b CGU
// co-location finding): the version script promotes the export symbol to
// a GC root in every cdylib link, so its codegen unit must never share
// an object with generic monomorphizations a dependent crate's rlib link
// could pull.
mod export;
