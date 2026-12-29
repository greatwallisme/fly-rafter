// Rust guideline compliant 2026-12-21
//! Shared filesystem domain for Fly Rafter.
//!
//! This rlib owns the filesystem vocabulary ([`fs_types`]), local IO
//! mechanics ([`fsio`]), the per-call policy fence ([`fence`]), and the
//! composed local/sandbox/remote domain ([`fs_domain`]). Both the
//! built-in tools plugin and the SSH helper runtime consume the same
//! implementation, so their safety and path-policy behavior cannot drift.

#![forbid(unsafe_code)]

pub mod fence;
pub mod fs_domain;
pub mod fs_patch;
pub mod fs_types;
pub mod fsio;
