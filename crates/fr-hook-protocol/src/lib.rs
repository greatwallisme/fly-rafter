// Rust guideline compliant 2026-12-18
//! Shared hook protocol (dsh `packages/experimental/hook-protocol` 1:1):
//! dialect-neutral matching, command execution plumbing, output decoding,
//! restrictive outcome merging, durable event payloads, and the bridge
//! runtime shared by the Claude Code and Codex hook plugins.
//!
//! The library stays free of kernel types except the copied `HostExports`
//! vtable in [`host`] (the fr-mcp-core precedent). The two bridge plugin
//! crates are thin cdylib shells exporting their descriptors and forwarding
//! the C-ABI callbacks to [`bridge::BridgeState`].

pub mod bridge;
pub mod codec;
pub mod config;
pub mod events;
pub mod host;
pub mod matcher;
pub mod merge;
pub mod runner;
pub mod types;

#[doc(inline)]
pub use codec::parse_hook_output;
#[doc(inline)]
pub use config::{BridgeSettings, Dialect, LoadedHooks, load_hooks, parse_settings};
#[doc(inline)]
pub use events::{
    DEFAULT_STDERR_SUMMARY_MAX_CHARS, HookInvocation, HookResultRecord, hook_invoked_payload,
    hook_result_payload, summarize_stderr,
};
#[doc(inline)]
pub use matcher::{matcher_diagnostic, matches_matcher, select_hook_groups};
#[doc(inline)]
pub use merge::{MergedDecision, MergedHookOutcome, merge_hook_outputs};
#[doc(inline)]
pub use runner::{
    DEFAULT_HOOK_TIMEOUT_MS, HookShell, HookShellOutcome, HookShellRequest, RunHookOptions,
    RunHookResult, run_hook,
};
#[doc(inline)]
pub use types::{CommandHook, HookDecision, HookDialect, HookOutput, MatcherGroup, MatcherMode};
