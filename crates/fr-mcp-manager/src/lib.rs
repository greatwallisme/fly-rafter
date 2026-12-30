// Rust guideline compliant 2026-12-30
//! The MCP server manager plugin (dsh `@deepseek-ai/dsh-mcp-manager`): a
//! live fleet of MCP servers from the manager row's `servers` config and
//! plugin registrations, with aggregated status, restart, probe and
//! `whenSettled`.

pub mod config;
mod export;
pub mod plugin_shell;
