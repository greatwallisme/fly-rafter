// Rust guideline compliant 2026-11-10
//! The ACP delegation bridge (dsh `subagent-acp` 1:1): an out-of-process
//! subagent provider that spawns an external ACP agent over stdio, drives
//! one prompt to its settlement, and returns the child's closing text.
//!
//! The ACP wire vocabulary (frames, methods, content blocks, stop
//! reasons) is the shared `fr-wire::acp` module; the subprocess transport
//! rides the `subprocess` service (streamed stdin, slice-wait reads).
//! Disposal follows the dsh ladder: stdin EOF, a grace window, then the
//! managed-range termination.

pub mod child;
pub mod config;
pub mod engine;
pub mod plugin_shell;
pub mod wire;

mod export;
