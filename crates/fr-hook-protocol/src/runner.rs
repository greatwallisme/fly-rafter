// Rust guideline compliant 2026-12-18
//! Command-hook execution plumbing (dsh `hook-protocol/src/runner.ts`).
//!
//! The bridge plugin supplies the wire-backed [`HookShell`] seam; this
//! module owns timeout selection, stdin framing, and the never-rejecting
//! outcome decoding contract.

use std::collections::BTreeMap;

use serde_json::Value;

use crate::codec::parse_hook_output;
use crate::types::{CommandHook, HookOutput};

/// The reference default per-hook timeout in milliseconds (10 minutes).
pub const DEFAULT_HOOK_TIMEOUT_MS: f64 = 600_000.0;

/// One command invocation request handed to the shell seam.
#[derive(Debug, Clone, PartialEq)]
pub struct HookShellRequest {
    /// The command line to execute.
    pub command: String,
    /// The working directory override, when one was resolved.
    pub workdir: Option<String>,
    /// The timeout in milliseconds.
    pub timeout_ms: f64,
    /// The serialized payload written to stdin before closing it.
    pub stdin: Option<String>,
    /// Extra environment entries merged after the credential scrub.
    pub env: Option<BTreeMap<String, String>>,
}

/// The captured process result returned by a shell seam.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HookShellOutcome {
    /// The numeric exit code, absent when the process died by signal.
    pub exit_code: Option<i32>,
    /// Captured stdout text.
    pub stdout: String,
    /// Captured stderr text.
    pub stderr: String,
}

/// The shell execution seam the bridges implement over the `shell` service.
pub trait HookShell {
    /// Runs one hook command, polling `cancelled` while waiting.
    ///
    /// # Errors
    ///
    /// Returns an infrastructure failure (unusable workdir, missing shell,
    /// service unavailable). The caller maps an error to a non-blocking
    /// hook outcome with no exit code rather than failing the turn.
    fn execute(
        &self,
        request: &HookShellRequest,
        cancelled: &dyn Fn() -> bool,
    ) -> Result<HookShellOutcome, String>;
}

/// Everything one hook invocation needs beyond the command line.
pub struct RunHookOptions<'a> {
    /// The JSON payload object written to the hook's stdin.
    pub payload: &'a Value,
    /// Extra environment entries for the hook process.
    pub env: Option<&'a BTreeMap<String, String>>,
    /// Working directory for the hook.
    pub cwd: Option<&'a str>,
    /// Cancellation probe polled while the command runs.
    pub cancelled: &'a dyn Fn() -> bool,
    /// Whether to append a trailing newline to the stdin payload.
    pub trailing_newline: bool,
    /// Timeout applied when the hook's config sets no timeout of its own.
    pub default_timeout_ms: f64,
    /// The firing event used to guard event-scoped hook output fields.
    pub expected_event_name: Option<&'a str>,
}

impl std::fmt::Debug for RunHookOptions<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("RunHookOptions")
            .field("env", &self.env)
            .field("cwd", &self.cwd)
            .field("trailing_newline", &self.trailing_newline)
            .field("default_timeout_ms", &self.default_timeout_ms)
            .field("expected_event_name", &self.expected_event_name)
            .finish_non_exhaustive()
    }
}

/// The decoded output plus wall-clock duration of one hook run.
#[derive(Debug, Clone, PartialEq)]
pub struct RunHookResult {
    /// The decoded dialect-neutral output.
    pub output: HookOutput,
    /// Wall-clock duration in milliseconds.
    pub duration_ms: u64,
}

/// Runs one hook through the shell seam and decodes its outcome.
///
/// The function never rejects: an infrastructure failure becomes an
/// outcome with no exit code and the failure text on stderr.
#[must_use]
pub fn run_hook(
    shell: &dyn HookShell,
    hook: &CommandHook,
    options: &RunHookOptions<'_>,
    now: &dyn Fn() -> u64,
) -> RunHookResult {
    let started = now();
    let timeout_ms = hook
        .timeout_sec
        .map_or(options.default_timeout_ms, |seconds| seconds * 1000.0);
    let mut stdin = match serde_json::to_string(options.payload) {
        Ok(text) => text,
        Err(error) => {
            let message = format!("hook payload encode failed: {error}");
            return RunHookResult {
                output: parse_hook_output(None, "", &message, options.expected_event_name),
                duration_ms: now().saturating_sub(started),
            };
        }
    };
    if options.trailing_newline {
        stdin.push('\n');
    }
    let request = HookShellRequest {
        command: hook.command.clone(),
        workdir: options.cwd.map(str::to_owned),
        timeout_ms,
        stdin: Some(stdin),
        env: options.env.cloned(),
    };
    let outcome = shell.execute(&request, options.cancelled);
    let output = match outcome {
        Ok(outcome) => parse_hook_output(
            outcome.exit_code,
            &outcome.stdout,
            &outcome.stderr,
            options.expected_event_name,
        ),
        Err(error) => parse_hook_output(None, "", &error, options.expected_event_name),
    };
    RunHookResult {
        output,
        duration_ms: now().saturating_sub(started),
    }
}
