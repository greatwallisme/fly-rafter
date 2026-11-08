// Rust guideline compliant 2026-11-08
//! The sandbox runner-failure classifiers (dsh `sandbox/src/diagnostics.ts`
//! 1:1).
//!
//! The fr-sandbox `diagnostics.rs` port is duplicated per the Phase 21
//! ruling: the PTC plugin owns its `SandboxHooks` injection, and the two
//! classifiers are pure functions — no wire round-trip exists for them.
//!
//! The structural adaptation note from fr-sandbox applies verbatim: Rust
//! `io::Error` carries no `path`/`syscall`, so the spawn-failure
//! attribution keeps the conservative preconditions (a supplied runner
//! plus an independently usable cwd) and matches the error kind.

use std::io;
use std::path::Path;

#[cfg(unix)]
use std::os::unix::fs::PermissionsExt;

use crate::runtime::RunnerFailureRule;

/// Whether the caller-owned spawn cwd can be entered (dsh
/// `isUsableWorkdir`): an existing directory searchable by this process.
fn is_usable_workdir(path: &Path) -> bool {
    let Ok(metadata) = std::fs::metadata(path) else {
        return false;
    };
    if !metadata.is_dir() {
        return false;
    }
    #[cfg(unix)]
    {
        metadata.permissions().mode() & 0o111 != 0
    }
    #[cfg(not(unix))]
    {
        true
    }
}

/// Attributes a spawn rejection to the runner executable (dsh
/// `isRunnerSpawnFailure`, adapted).
///
/// The runner program must be supplied and the caller-owned cwd
/// independently usable, and the rejection must be executable resolution
/// or permission (`NotFound`/`PermissionDenied` — the Rust spellings of
/// `ENOENT`/`EACCES`, which also cover the shebang-interpreter arm dsh
/// documents). The workdir is checked at
/// classification time, not atomically with spawn; concurrent path
/// replacement may change attribution but cannot permit an unconfined
/// execution.
#[must_use]
pub fn is_runner_spawn_failure(
    error: &io::Error,
    runner_program: Option<&str>,
    workdir: &Path,
) -> bool {
    if runner_program.is_none() || !is_usable_workdir(workdir) {
        return false;
    }
    matches!(
        error.kind(),
        io::ErrorKind::NotFound | io::ErrorKind::PermissionDenied
    )
}

/// Classifies one settled process against the selected backend's structured runner-failure rules (dsh `classifyRunnerFailure`).
///
/// Each
/// rule requires a nonzero exit, its optional exit-code gate, and a
/// fatal signature on one stderr line after exact informational lines
/// are excluded.
///
/// Returns the first matching fatal line, or `None` when evidence is
/// insufficient (`exit_code` `None` means signal termination).
#[must_use]
pub fn classify_runner_failure(
    exit_code: Option<i32>,
    stderr: &str,
    rules: &[RunnerFailureRule],
) -> Option<String> {
    // The filter encodes both guards (None = signal termination; zero
    // = success) and `?` keeps the early return clippy wants.
    let exit_code = exit_code.filter(|code| *code != 0)?;
    let _ = exit_code;
    let lines: Vec<&str> = stderr
        .split('\n')
        .map(|line| line.strip_suffix('\r').unwrap_or(line))
        .collect();
    for rule in rules {
        if let Some(allowed) = rule.allowed_exit_codes.as_ref()
            && !allowed.contains(&exit_code)
        {
            continue;
        }
        let informational: Vec<String> = rule
            .informational_lines
            .iter()
            .flatten()
            .map(|line| line.to_lowercase())
            .collect();
        // An empty or whitespace-only substring is not meaningful runner
        // evidence. Ignore it while keeping any valid signatures beside
        // it active.
        let fatal: Vec<String> = rule
            .fatal_signatures
            .iter()
            .filter(|signature| !signature.trim().is_empty())
            .map(|signature| signature.to_lowercase())
            .collect();
        for line in &lines {
            let lowered = line.to_lowercase();
            if informational.contains(&lowered) {
                continue;
            }
            if fatal.iter().any(|signature| lowered.contains(signature)) {
                return Some((*line).to_owned());
            }
        }
    }
    None
}

/// Matches a non-zero exit against case-insensitive stderr signatures
/// (dsh `matchesSignature`).
#[must_use]
pub fn matches_signature(exit_code: Option<i32>, stderr: &str, signatures: &[String]) -> bool {
    if exit_code.is_none_or(|code| code == 0) {
        return false;
    }
    let lowered = stderr.to_lowercase();
    signatures
        .iter()
        .any(|signature| lowered.contains(&signature.to_lowercase()))
}
