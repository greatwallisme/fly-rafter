//! The `lsp` tool plugin (dsh `packages/lsp/tool-lsp` 1:1): one read-only
//! tool with four operations over the `lsp` service, its prompt section,
//! the one-based cursor conversion, and the location/hover renderers.
//!
//! The plugin registers its row with the tools fabric from `setup` and
//! serves the execute/render/present endpoints on its own face; the tool
//! body forwards to the `lsp` service with the configured timeout budget
//! and the execution token the abort probe reads.

pub mod catalog_gen;
pub mod dialect;
pub mod plugin_shell;
pub mod render;
pub mod schema;
