// Rust guideline compliant 2026-12-18
//! Dialect-neutral vocabulary shared by the Claude Code and Codex hook
//! bridges (dsh `hook-protocol/src/types.ts`).

/// The bridge that ran a hook (`claude-code` or `codex`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HookDialect {
    /// The Claude Code bridge.
    ClaudeCode,
    /// The Codex bridge.
    Codex,
}

impl HookDialect {
    /// The wire word stamped into `hook/*` events.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::ClaudeCode => "claude-code",
            Self::Codex => "codex",
        }
    }
}

/// One configured command hook (`{ type: 'command', command, timeout? }`).
#[derive(Debug, Clone, PartialEq)]
pub struct CommandHook {
    /// The shell command line to run.
    pub command: String,
    /// Per-hook timeout in seconds (the dsh wire unit).
    pub timeout_sec: Option<f64>,
}

/// One matcher group: an optional matcher pattern plus command hooks.
#[derive(Debug, Clone, PartialEq)]
pub struct MatcherGroup {
    /// The matcher pattern; `None`/`Some("")`/`Some("*")` are match-all.
    pub matcher: Option<String>,
    /// Command hooks belonging to the group.
    pub hooks: Vec<CommandHook>,
}

/// How a matcher pattern is interpreted.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MatcherMode {
    /// Claude Code: word-and-pipe patterns are literal alternatives; all
    /// other patterns are unanchored regexes.
    ClaudeCode,
    /// Codex: every non-empty pattern is an unanchored regex.
    Codex,
}

impl MatcherMode {
    /// The diagnostic word for this mode.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::ClaudeCode => "claude-code",
            Self::Codex => "codex",
        }
    }
}

/// The neutral blocking decision parsed from one hook outcome.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HookDecision {
    /// Legacy top-level `approve`.
    Approve,
    /// `hookSpecificOutput.permissionDecision: allow`.
    Allow,
    /// Legacy top-level `block`.
    Block,
    /// `hookSpecificOutput.permissionDecision: deny`.
    Deny,
    /// `hookSpecificOutput.permissionDecision: ask`.
    Ask,
}

impl HookDecision {
    /// The wire word recorded on `hook/result`.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Approve => "approve",
            Self::Allow => "allow",
            Self::Block => "block",
            Self::Deny => "deny",
            Self::Ask => "ask",
        }
    }
}

/// The dialect-neutral outcome a hook produced.
#[expect(
    clippy::derive_partial_eq_without_eq,
    reason = "the updatedInput map embeds serde_json values whose numbers are f64"
)]
#[derive(Debug, Clone, PartialEq)]
pub struct HookOutput {
    /// The process exit code, or `None` when the hook could not run or
    /// died by signal.
    pub exit_code: Option<i32>,
    /// Trimmed stderr.
    pub stderr: String,
    /// Trimmed stdout, verbatim.
    pub stdout: String,
    /// `false` requests a halt; `true`/absent proceeds.
    pub continue_run: Option<bool>,
    /// Human-readable reason for `continue: false`.
    pub stop_reason: Option<String>,
    /// The neutral permission decision, when one was expressed.
    pub decision: Option<HookDecision>,
    /// The reason accompanying the decision.
    pub reason: Option<String>,
    /// The `hookSpecificOutput.hookEventName` discriminator, when present.
    pub hook_event_name: Option<String>,
    /// Extra context for the next request.
    pub additional_context: Option<String>,
    /// A warning surfaced to the user.
    pub system_message: Option<String>,
    /// A tool-input rewrite request (parsed but not honored).
    pub updated_input: Option<serde_json::Map<String, serde_json::Value>>,
}
