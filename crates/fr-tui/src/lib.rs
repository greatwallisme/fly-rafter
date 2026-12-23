// Rust guideline compliant 2026-11-09
//! The Fly Rafter TUI entry (M2): the ratatui projection layer, the
//! band-stack renderer, the approval/question modals, the key router, and
//! the terminal event loop over the session/agent event bus.
//!
//! The four ported modules (`render::markdown`, `render::diff`,
//! `complete`, `env`) carry shadow-tui provenance headers; everything
//! else is the Fly Rafter rewrite PRD 18.2 specifies.

pub(crate) mod availability;
pub mod backfill;
pub(crate) mod bus;
pub mod complete;
pub(crate) mod context_pressure;
pub mod details;
pub mod diagnostics;
pub mod env;
pub mod error;
pub mod export;
pub(crate) mod history;
pub(crate) mod input_layout;
pub mod keymap;
pub mod keys;
pub mod model;
pub mod mouse;
pub mod paste;
pub mod picker;
pub mod plugin_shell;
pub mod render;
pub mod search;
pub mod sync_output;
pub mod terminal_view;
pub mod theme;
pub mod tui_view;
pub mod ui;
