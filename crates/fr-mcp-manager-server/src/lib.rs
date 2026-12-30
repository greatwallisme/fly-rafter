// Rust guideline compliant 2026-12-30
//! The `mcp-manager/server` row plugin (dsh
//! `@deepseek-ai/dsh-mcp-manager/server`): registers one managed MCP server
//! with the `mcpManager` service for the row's lifetime; the row's own
//! `disabled` field switches it off.

mod export;
pub mod plugin_shell;
