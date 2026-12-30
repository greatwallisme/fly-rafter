// Rust guideline compliant 2026-11-26
//! M5 workspace-changes domain (the dsh `@deepseek-ai/dsh-workspace-changes`
//! port, package-for-package): per-top-level-turn changed-file summaries
//! from git working-tree snapshots, whole-file captures around each
//! file-tool edit for paths git does not cover, and the summaries plus
//! their comparisons served through the `workspaceChanges` service until
//! the session is disposed.
//!
//! Module-for-module the dsh source tree:
//! [`paths`] (path classification and display forms), [`numstat`]
//! (`diff-tree --numstat -z` parsing), [`capture`] (content-addressed
//! whole-file captures), [`compare`] (the line comparison with the
//! coarse timeout), [`git`] (the command runner and the snapshot/diff
//! primitives), [`recorder`] (the per-session turn recorder), and
//! [`plugin_shell`] (the C-ABI dylib surface).

pub mod capture;
pub mod compare;
pub mod git;
pub mod numstat;
pub mod paths;
pub mod plugin_shell;
pub mod recorder;
#[cfg(test)]
pub(crate) mod scratch;

pub use capture::{Capture, capture_file, same_capture};
pub use compare::{Comparison, compare_text};
pub use git::{GitLimits, GitRunResult, GitRunner, GitWorkspace};
pub use numstat::NumstatEntry;
pub use paths::canonical_path;
pub use recorder::{RecorderEnvironment, TurnRecorder};

/// The five default bounds (the dsh `Config` defaults, kebab-case keys).
pub const DEFAULT_TIMEOUT_MS: u64 = 3_000;
/// The dsh `outputMaxBytes` default: 8 MiB of git output per command.
pub const DEFAULT_OUTPUT_MAX_BYTES: u64 = 8 * 1024 * 1024;
/// The dsh `maxFiles` default.
pub const DEFAULT_MAX_FILES: usize = 500;
/// The dsh `maxFileBytes` default: 2 MiB per captured or compared file.
pub const DEFAULT_MAX_FILE_BYTES: usize = 2 * 1024 * 1024;
/// The dsh `diffTimeoutMs` default.
pub const DEFAULT_DIFF_TIMEOUT_MS: u64 = 100;

/// The validated bounds every recorder of one activation runs under
/// (the dsh `Config` face; the JSON document the loader passes at
/// setup).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ChangesConfig {
    /// Milliseconds one git command may run before the turn's record is
    /// abandoned.
    pub timeout_ms: u64,
    /// Bytes of git output retained per command; a larger diff listing
    /// abandons the record.
    pub output_max_bytes: u64,
    /// Maximum files carried by one summary; `total` still reports the
    /// complete count.
    pub max_files: usize,
    /// Bytes a file may hold to be captured around a file-tool edit or
    /// read from a snapshot for its comparison.
    pub max_file_bytes: usize,
    /// Milliseconds a line comparison may run before it degrades to
    /// whole-file replacement.
    pub diff_timeout_ms: u64,
}

impl Default for ChangesConfig {
    fn default() -> Self {
        Self {
            timeout_ms: DEFAULT_TIMEOUT_MS,
            output_max_bytes: DEFAULT_OUTPUT_MAX_BYTES,
            max_files: DEFAULT_MAX_FILES,
            max_file_bytes: DEFAULT_MAX_FILE_BYTES,
            diff_timeout_ms: DEFAULT_DIFF_TIMEOUT_MS,
        }
    }
}

impl ChangesConfig {
    /// Decodes and validates one setup config document (the dsh
    /// `Config` zod face: every field must be a safe integer of at
    /// least one; an invalid value declines the activation).
    ///
    /// # Errors
    ///
    /// The dsh refusal wording per field (`workspace-changes requires
    /// a positive integer <field>`).
    pub fn from_value(value: &serde_json::Value) -> Result<Self, String> {
        let config = Self {
            timeout_ms: positive_integer(value, "timeout-ms")?,
            output_max_bytes: positive_integer(value, "output-max-bytes")?,
            max_files: usize::try_from(positive_integer(value, "max-files")?)
                .map_err(|error| error.to_string())?,
            max_file_bytes: usize::try_from(positive_integer(value, "max-file-bytes")?)
                .map_err(|error| error.to_string())?,
            diff_timeout_ms: positive_integer(value, "diff-timeout-ms")?,
        };
        Ok(config)
    }
}

/// Reads one positive-integer config field (the dsh
/// `Number.isSafeInteger(value) && value >= 1` gate, kebab-case keys).
fn positive_integer(value: &serde_json::Value, field: &str) -> Result<u64, String> {
    let raw = value
        .get(field)
        .ok_or_else(|| format!("workspace-changes requires a positive integer {field}"))?;
    let number = raw
        .as_i64()
        .ok_or_else(|| format!("workspace-changes requires a positive integer {field}"))?;
    if number < 1 {
        return Err(format!(
            "workspace-changes requires a positive integer {field}"
        ));
    }
    u64::try_from(number).map_err(|error| error.to_string())
}

#[cfg(test)]
mod tests;
