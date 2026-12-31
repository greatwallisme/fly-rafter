//! The worktree service plugin (dsh `packages/experimental/worktree` 1:1;
//! PRD 19.2 entry 134 scope expansion).
//!
//! `worktrees` creates a fresh Git branch and checkout at a pinned local
//! revision, then publishes the canonical checkout as the calling
//! session's working directory. The operation never fetches objects or
//! copies uncommitted source files; every Git and directory allocation
//! command runs under the calling session's existing file policy.
//!
//! Split (the `fr-working-directory` precedent): [`config`] owns the
//! configuration rail and relative-path grammar, [`outbound`] owns the
//! copied-vtable require seam and the consumed service faces, [`service`]
//! owns the creation state machine, and [`plugin_shell`] is the only
//! `dougong-abi` consumer. The service-face vocabulary lives in
//! `fr_wire::services::worktrees`.

pub mod archive;
pub mod archive_host;
#[cfg(test)]
mod archive_tests;
pub mod config;
pub mod outbound;
pub mod plugin_shell;
pub mod removal;
pub mod service;

// The dylib export table lives in its own module (the 18b CGU
// co-location finding): the version script promotes the export symbol to
// a GC root in every cdylib link, so its codegen unit must never share
// an object with generic monomorphizations a dependent crate's rlib link
// could pull.
mod export;
