// Rust guideline compliant 2026-12-31
//! Archive cleanup's checkout inspection and removal (dsh
//! `packages/experimental/worktree/src/removal.ts` 1:1).
//!
//! Every Git and filesystem read goes through the injected seams so the
//! eligibility rules are testable without a repository; production
//! bindings run Git unconfined (archiving is the user's authorization to
//! remove the checkout, so no sandbox policy is consulted).

use fr_wire::services::worktrees::CreatedWorktree;
use serde_json::Value;

use crate::service::{strip_line_ending, worktree_records};

/// One bounded Git command's stdout and exit status.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GitOutput {
    /// Collected stdout text (the retained tail when `lossy`).
    pub stdout: String,
    /// Process exit code (zero for every command this module accepts).
    pub exit_code: i32,
    /// Whether stdout exceeded the inspection collection bound.
    pub lossy: bool,
}

/// Runs one Git command in the owning host and reports its output.
pub trait GitOps {
    /// Runs `git <args>` in `directory`; a non-zero exit is an error.
    ///
    /// # Errors
    ///
    /// Returns the command failure text, timeout, cancellation, or a
    /// transport refusal.
    fn run(&self, directory: &str, args: &[&str]) -> Result<GitOutput, String>;
}

/// Filesystem operations the removal inspection needs.
pub trait FsOps {
    /// Resolves `path` relative to `cwd` into an opaque target document.
    ///
    /// # Errors
    ///
    /// Returns the filesystem refusal text.
    fn resolve(&self, path: &str, cwd: Option<&str>) -> Result<Value, String>;

    /// Maps one target document to the canonical absolute path.
    ///
    /// # Errors
    ///
    /// Returns the filesystem refusal text.
    fn process_path(&self, target: &Value) -> Result<String, String>;

    /// Whether `child` stays beneath `parent`.
    ///
    /// # Errors
    ///
    /// Returns the filesystem refusal text.
    fn contains(&self, parent: &Value, child: &Value) -> Result<bool, String>;

    /// Probes `path` without following the final symlink.
    ///
    /// # Errors
    ///
    /// Returns the filesystem refusal text.
    fn lstat(&self, path: &str, cwd: Option<&str>) -> Result<Option<Value>, String>;
}

/// Resolved canonical locations of a checkout that validation confirmed.
#[derive(Debug)]
pub struct CheckoutIdentity {
    /// Resolved source checkout root.
    pub root: Value,
    /// Resolved checkout directory.
    pub target: Value,
}

/// Extracts the opaque target key from a target document.
///
/// # Errors
///
/// Returns an error when the document carries no string target key.
fn target_key(target: &Value) -> Result<&str, String> {
    target
        .get("target_key")
        .or_else(|| target.get("targetKey"))
        .and_then(Value::as_str)
        .ok_or_else(|| "fs target carries no target_key".to_owned())
}

/// Runs one Git command and requires a zero exit code.
///
/// # Errors
///
/// Returns the tool's refusal text when the command failed.
fn require_success(output: &GitOutput, args: &[&str]) -> Result<(), String> {
    if output.exit_code == 0 {
        Ok(())
    } else {
        Err(format!(
            "git {} failed with exit code {}",
            args.join(" "),
            output.exit_code
        ))
    }
}

/// Requires bounded read output to be complete.
///
/// # Errors
///
/// Returns the inspection output-bound refusal when stdout was truncated.
fn require_complete(output: &GitOutput, args: &[&str]) -> Result<(), String> {
    if output.lossy {
        return Err(format!(
            "git {} output exceeds the inspection bound",
            args.join(" ")
        ));
    }
    Ok(())
}

/// Confirms that a recorded checkout names a canonical directory inside
/// the configured pool of the source checkout it claims.
///
/// Also verifies that the source is still that repository's top level
/// (dsh `checkoutIdentity`).
///
/// # Errors
///
/// Returns the first filesystem or Git refusal.
pub fn checkout_identity(
    fs: &dyn FsOps,
    git: &dyn GitOps,
    directory: &str,
    request: &CreatedWorktree,
) -> Result<Option<CheckoutIdentity>, String> {
    let root = fs.resolve(&request.repository_root, None)?;
    let pool = fs.resolve(directory, Some(&request.repository_root))?;
    let target = fs.resolve(&request.path, Some(&request.repository_root))?;
    if fs.process_path(&root)? != request.repository_root
        || fs.process_path(&target)? != request.path
        || !fs.contains(&root, &pool)?
        || !fs.contains(&pool, &target)?
        || target_key(&pool)? == target_key(&target)?
    {
        return Ok(None);
    }
    let top_args = ["rev-parse", "--show-toplevel"];
    let top = git.run(&request.repository_root, &top_args)?;
    require_success(&top, &top_args)?;
    require_complete(&top, &top_args)?;
    let actual = fs.resolve(
        strip_line_ending(&top.stdout),
        Some(&request.repository_root),
    )?;
    if target_key(&actual)? != target_key(&root)? {
        return Ok(None);
    }
    Ok(Some(CheckoutIdentity { root, target }))
}

/// Finds the registration of `target` among the source repository's
/// worktrees (dsh `registration`).
///
/// # Errors
///
/// Returns the first filesystem or Git refusal.
pub fn registration(
    fs: &dyn FsOps,
    git: &dyn GitOps,
    repository_root: &str,
    target: &Value,
) -> Result<Option<Vec<String>>, String> {
    let list_args = ["worktree", "list", "--porcelain", "-z"];
    let listing = git.run(repository_root, &list_args)?;
    require_success(&listing, &list_args)?;
    if listing.lossy {
        return Ok(None);
    }
    let wanted = target_key(target)?;
    for (path, fields) in worktree_records(&listing.stdout) {
        let recorded = fs.resolve(&path, Some(repository_root))?;
        if target_key(&recorded)? == wanted {
            return Ok(Some(fields));
        }
    }
    Ok(None)
}

/// Checks whether the checkout is eligible for archive removal (dsh
/// `inspectRemoval`).
///
/// Requires identity, directory kind, unlocked registration on the
/// recorded branch, clean status, and no initialized submodule repository
/// under the checkout's administrative `modules` directory.
///
/// # Errors
///
/// Returns the first filesystem or Git refusal.
pub fn inspect_removal(
    fs: &dyn FsOps,
    git: &dyn GitOps,
    directory: &str,
    request: &CreatedWorktree,
) -> Result<bool, String> {
    let Some(identity) = checkout_identity(fs, git, directory, request)? else {
        return Ok(false);
    };
    let Some(info) = fs.lstat(&request.path, None)? else {
        return Ok(false);
    };
    let is_directory = info
        .get("kind")
        .and_then(Value::as_str)
        .is_some_and(|kind| kind.eq_ignore_ascii_case("directory"));
    if !is_directory {
        return Ok(false);
    }
    let Some(fields) = registration(fs, git, &request.repository_root, &identity.target)? else {
        return Ok(false);
    };
    let branch_field = format!("branch refs/heads/{}", request.branch);
    if !fields.iter().any(|field| field == &branch_field)
        || fields.iter().any(|field| {
            field == "detached" || field.starts_with("locked") || field.starts_with("prunable")
        })
    {
        return Ok(false);
    }
    let head_args = ["symbolic-ref", "HEAD"];
    let head = git.run(&request.path, &head_args)?;
    require_success(&head, &head_args)?;
    require_complete(&head, &head_args)?;
    if head.stdout.trim() != format!("refs/heads/{}", request.branch) {
        return Ok(false);
    }
    let status_args = [
        "status",
        "--porcelain=v1",
        "-z",
        "--untracked-files=all",
        "--ignore-submodules=none",
    ];
    let status = git.run(&request.path, &status_args)?;
    require_success(&status, &status_args)?;
    if status.lossy || !status.stdout.is_empty() {
        return Ok(false);
    }
    let modules_args = ["rev-parse", "--git-path", "modules"];
    let modules = git.run(&request.path, &modules_args)?;
    require_success(&modules, &modules_args)?;
    require_complete(&modules, &modules_args)?;
    if fs
        .lstat(strip_line_ending(&modules.stdout), Some(&request.path))?
        .is_some()
    {
        return Ok(false);
    }
    Ok(true)
}

/// Inspects the checkout and, when eligible and still admitted, removes
/// it and its registration with a non-force `git worktree remove` (dsh
/// `removeCheckout`). The branch and its commits are retained.
///
/// # Errors
///
/// Returns the filesystem or Git refusal text.
pub fn remove_checkout(
    fs: &dyn FsOps,
    git: &dyn GitOps,
    directory: &str,
    request: &CreatedWorktree,
    admit: &dyn Fn() -> bool,
) -> Result<bool, String> {
    if !inspect_removal(fs, git, directory, request)? {
        return Ok(false);
    }
    if !admit() {
        return Ok(false);
    }
    let remove_args = ["worktree", "remove", "--", request.path.as_str()];
    let removed = git.run(&request.repository_root, &remove_args)?;
    require_success(&removed, &remove_args)?;
    Ok(true)
}
