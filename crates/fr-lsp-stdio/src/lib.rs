//! The stdio LSP provider (dsh `packages/lsp/lsp-stdio` 1:1): one plugin
//! instance configures a named table of language-server commands and
//! registers one isolated provider per entry with the `lsp` service.
//!
//! Every provider lazily single-flights one server process per canonical
//! workspace, serves transient-open queries through it, and replaces a
//! transport that fails during the next read-only query. Providers read
//! sources through the `fs` face and launch servers through the
//! `subprocess` face.

pub mod config;
pub mod diagnostics;
pub mod framing;
pub mod plugin_shell;
pub mod provider;
pub mod translate;
