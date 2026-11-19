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
/// Each rule requires a nonzero exit, its optional exit-code gate, and a
/// fatal signature on one stderr line after exact informational lines are
/// excluded. A [`RunnerFailureRule::leading_line_only`] rule inspects only
/// the first non-empty line.
///
/// The PTC program path has no stdout witness: the child's protocol runs
/// over the control channel and its stdout is not collected, so the
/// structural guarantee the shell path uses (empty stdout proves the
/// command never ran) is unavailable here. The leading-line restriction
/// still narrows the evidence; the remaining single-line ambiguity is
/// recorded in PRD 19.2 alongside the shell path's deviation.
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
    let lines: Vec<&str> = stderr
        .split('\n')
        .map(|line| line.strip_suffix('\r').unwrap_or(line))
        .collect();
    // The first non-empty line for the signature-only rules' leading-line
    // gate (see the fr-sandbox twin; dsh has no such gate).
    let leading = lines.iter().find(|line| !line.trim().is_empty()).copied();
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
        let candidates: Vec<&str> = if rule.leading_line_only {
            leading.into_iter().collect()
        } else {
            lines.clone()
        };
        for line in candidates {
            let lowered = line.to_lowercase();
            if informational.contains(&lowered) {
                continue;
            }
            if fatal.iter().any(|signature| lowered.contains(signature)) {
                return Some(line.to_owned());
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

#[cfg(test)]
mod tests {
    use super::{RunnerFailureRule, classify_runner_failure};

    fn bwrap_rule() -> RunnerFailureRule {
        RunnerFailureRule {
            allowed_exit_codes: None,
            informational_lines: None,
            fatal_signatures: vec!["bwrap: ".to_owned()],
            leading_line_only: true,
        }
    }

    /// The PTC program path shares the shell's classifier shape, so it
    /// needs the same leading-line gate: a program that prints the
    /// launcher's word and exits nonzero is a program failure, not a
    /// sandbox-backend failure.
    #[test]
    fn the_leading_line_gate_applies_to_the_program_path() {
        assert_eq!(
            classify_runner_failure(Some(1), "bwrap: denied", &[bwrap_rule()]).as_deref(),
            Some("bwrap: denied"),
            "a launcher diagnostic on the leading line is runner evidence"
        );
        assert_eq!(
            classify_runner_failure(Some(3), "program output\nbwrap: oops", &[bwrap_rule()]),
            None,
            "a program's own bwrap: line must not read as runner failure"
        );
    }

    /// Without the gate bit the rule keeps the dsh signature-only shape
    /// (the exit-gated backends rely on that).
    #[test]
    fn an_exit_gated_rule_still_matches_any_line() {
        let gated = RunnerFailureRule {
            allowed_exit_codes: Some(vec![125]),
            informational_lines: None,
            fatal_signatures: vec!["landlock-run: ".to_owned()],
            leading_line_only: false,
        };
        assert_eq!(
            classify_runner_failure(Some(125), "noise\nlandlock-run: boom", &[gated]).as_deref(),
            Some("landlock-run: boom")
        );
    }
}
