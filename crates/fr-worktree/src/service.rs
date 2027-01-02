// Rust guideline compliant 2026-12-17
//! The worktree creation state machine (dsh
//! `packages/experimental/worktree/src/index.ts` plus `process.ts` and
//! `directory.ts`, 1:1).
//!
//! Every command runs under the calling session's unchanged file policy:
//! the resolved policy goes to the `subprocess` face unmodified, wraps the
//! argv through `sandbox.confine` unless the mode is `danger-full-access`,
//! removes the Git selector environment, and awaits the full managed-range
//! settlement. Directory allocation runs the static Node child so the
//! pool `.gitignore` is written only by the process that creates the pool
//! and the checkout path is claimed exclusively.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};

use fr_timeout::TimeoutReason;
use fr_wire::services::worktrees::{
    CreateWorktreeRequest, CreatedWorktree, EnterWorktreeRequest, EnteredWorktree, ExitedWorktree,
};
use serde_json::{Value, json};
use uuid::Uuid;

use crate::archive::{Reclamation, WorktreeCleanup};
use crate::archive_host::WireReclamationHost;
use crate::config::{Config, relative_path};
use crate::outbound::Outbound;

/// Plugin record type of a checkout this service created for the
/// Session, written after the Session entered it (dsh
/// `CREATED_RECORD`).
pub const CREATED_RECORD: &str = "plugin:worktree/created";
/// Plugin record type of an existing checkout the Session entered,
/// written after the Session entered it (dsh `ENTERED_RECORD`).
pub const ENTERED_RECORD: &str = "plugin:worktree/entered";

/// The worktree failure code for a name that is not a relative path
/// inside the pool (dsh `WORKTREE_INVALID_ARGUMENT`).
pub const WORKTREE_INVALID_ARGUMENT: &str = "WORKTREE_INVALID_ARGUMENT";
/// The worktree failure code for a name the pool holds no registered
/// worktree of (dsh `WORKTREE_NOT_FOUND`).
pub const WORKTREE_NOT_FOUND: &str = "WORKTREE_NOT_FOUND";
/// The worktree failure code for an exit outside any recorded worktree
/// (dsh `WORKTREE_NOT_ENTERED`).
pub const WORKTREE_NOT_ENTERED: &str = "WORKTREE_NOT_ENTERED";
/// The worktree failure code for a failing Git or directory command
/// (dsh `WORKTREE_COMMAND_FAILED`).
pub const WORKTREE_COMMAND_FAILED: &str = "WORKTREE_COMMAND_FAILED";

/// One worktree failure: a stable dsh code plus the model-facing
/// message.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WorktreeError {
    /// The stable failure code.
    pub code: &'static str,
    /// The model-facing message.
    pub message: String,
}

impl WorktreeError {
    /// Builds one coded failure.
    #[must_use]
    pub fn new(code: &'static str, message: impl Into<String>) -> Self {
        Self {
            code,
            message: message.into(),
        }
    }

    /// Wraps a command or working-directory refusal as
    /// `WORKTREE_COMMAND_FAILED`.
    #[must_use]
    pub fn command_failed(message: impl Into<String>) -> Self {
        Self::new(WORKTREE_COMMAND_FAILED, message)
    }
}

/// The environment selectors cleared for every worktree command (dsh
/// `GIT_ENV`): inherited repository, attribute-tree, command-line
/// configuration, and replacement-ref selectors never leak into the
/// managed subprocess.
pub(crate) const GIT_ENV: [&str; 15] = [
    "GIT_DIR",
    "GIT_WORK_TREE",
    "GIT_COMMON_DIR",
    "GIT_INDEX_FILE",
    "GIT_OBJECT_DIRECTORY",
    "GIT_ALTERNATE_OBJECT_DIRECTORIES",
    "GIT_CONFIG",
    "GIT_CONFIG_PARAMETERS",
    "GIT_CONFIG_COUNT",
    "GIT_CEILING_DIRECTORIES",
    "GIT_PREFIX",
    "GIT_SHALLOW_FILE",
    "GIT_GRAFT_FILE",
    "GIT_REPLACE_REF_BASE",
    "GIT_ATTR_SOURCE",
];

/// The static child program for exclusive checkout-directory allocation
/// inside the process sandbox (dsh `PREPARE_DIRECTORY`).
const PREPARE_DIRECTORY: &str = r"
import fs from 'node:fs/promises';
import path from 'node:path';
async function main() {
  const [root, destination] = process.argv.slice(1);
  await fs.mkdir(path.dirname(root), { recursive: true });
  let created = false;
  try {
    await fs.mkdir(root);
    created = true;
  } catch (error) {
    if (error.code !== 'EEXIST' || !(await fs.stat(root)).isDirectory()) throw error;
  }
  if (created) await fs.writeFile(path.join(root, '.gitignore'), '*\n', { flag: 'wx' });
  await fs.mkdir(path.dirname(destination), { recursive: true });
  await fs.mkdir(destination);
}
main().catch(error => { console.error(error.message); process.exitCode = 1; });
";

/// The timeout code carried by one command's deadline (dsh
/// `WORKTREE_TIMEOUT`).
pub(crate) const TIMEOUT_CODE: &str = "WORKTREE_TIMEOUT";
/// The wait slice used to observe cancellation while a child runs.
const WAIT_SLICE_MS: u64 = 50;
/// The cleanup wait beyond the configured termination grace.
const CLEANUP_SLACK_MS: u64 = 5_000;

/// The service lifetime: disposal aborts pending operations and waits for
/// their settlement (dsh `ctx.effect` disposal).
#[derive(Debug, Default)]
pub struct Lifetime {
    aborted: AtomicBool,
    active: Mutex<usize>,
    ready: Condvar,
}

impl Lifetime {
    /// Whether disposal has started.
    #[must_use]
    pub fn is_aborted(&self) -> bool {
        self.aborted.load(Ordering::Acquire)
    }

    /// Starts disposal: pending operations observe the abort at their next
    /// check.
    pub fn abort(&self) {
        self.aborted.store(true, Ordering::Release);
        let _active = self
            .active
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        self.ready.notify_all();
    }

    /// Registers one pending operation, refusing after disposal.
    fn enter(self: &Arc<Self>) -> Result<ActiveGuard, String> {
        let mut active = self
            .active
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if self.is_aborted() {
            return Err("worktree service disposed".to_owned());
        }
        *active += 1;
        drop(active);
        Ok(ActiveGuard {
            lifetime: Arc::clone(self),
        })
    }

    /// Waits until every pending operation has settled.
    pub fn wait_idle(&self) {
        let mut active = self
            .active
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        while *active > 0 {
            active = self
                .ready
                .wait(active)
                .unwrap_or_else(std::sync::PoisonError::into_inner);
        }
        drop(active);
    }
}

/// One pending operation's liveness registration.
struct ActiveGuard {
    lifetime: Arc<Lifetime>,
}

impl Drop for ActiveGuard {
    fn drop(&mut self) {
        let mut active = self
            .lifetime
            .active
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        *active = active.saturating_sub(1);
        if *active == 0 {
            self.lifetime.ready.notify_all();
        }
    }
}

/// The worktree service domain.
pub struct Worktrees {
    outbound: Outbound,
    config: Config,
    /// The live `retain-on-archive` switch (dsh Volatile config; the
    /// `settings/applied` event updates it without a restart).
    retain_on_archive: Arc<AtomicBool>,
    lifetime: Arc<Lifetime>,
    reclamation: Arc<Reclamation>,
}

impl std::fmt::Debug for Worktrees {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Worktrees")
            .field("config", &self.config)
            .field("aborted", &self.lifetime.is_aborted())
            .finish_non_exhaustive()
    }
}

/// One command's captured output and exit status.
#[derive(Debug, Clone)]
struct CommandOutput {
    stdout: String,
    exit_code: i32,
}

/// The branch and revision resolved from one request.
#[derive(Debug, Clone)]
struct WorktreeSpec {
    branch: String,
    revision: String,
}

impl Worktrees {
    /// Builds the service over one outbound face and resolved config.
    #[must_use]
    pub fn new(outbound: Outbound, config: Config) -> Self {
        let retain_on_archive = Arc::new(AtomicBool::new(config.retain_on_archive));
        let host = Arc::new(WireReclamationHost::new(
            outbound,
            config.clone(),
            Arc::clone(&retain_on_archive),
        ));
        Self {
            outbound,
            config,
            retain_on_archive,
            lifetime: Arc::new(Lifetime::default()),
            reclamation: Arc::new(Reclamation::new(host)),
        }
    }

    /// Applies a live row-config update: parses the full config and stores
    /// only the volatile `retain-on-archive` switch (the other fields stay
    /// activation-time, matching dsh's non-volatile placement).
    ///
    /// # Errors
    ///
    /// Returns the constructor refusal when the updated config is invalid
    /// (the live switch then keeps its previous value).
    pub fn apply_config(&self, value: &Value) -> Result<(), String> {
        let config = Config::parse(value)?;
        self.retain_on_archive
            .store(config.retain_on_archive, Ordering::Release);
        Ok(())
    }

    /// Whether archive cleanup currently keeps every checkout.
    #[must_use]
    pub fn retain_on_archive(&self) -> bool {
        self.retain_on_archive.load(Ordering::Acquire)
    }

    /// The archive-triggered cleanup domain (the shell's event face).
    #[must_use]
    pub(crate) const fn reclamation(&self) -> &Arc<Reclamation> {
        &self.reclamation
    }

    /// Reads one archive cleanup attempt (dsh `WorktreeService.cleanupOf`).
    #[must_use]
    pub(crate) fn cleanup_of(
        &self,
        session_id: &str,
        revision: Option<u64>,
    ) -> Option<WorktreeCleanup> {
        self.reclamation.cleanup_of(session_id, revision)
    }

    /// Aborts every pending operation and waits for its settlement (the
    /// dsh disposal effect).
    pub fn dispose(&self) {
        self.lifetime.abort();
        self.reclamation.dispose();
        self.lifetime.wait_idle();
    }

    /// The configured service limits (for diagnostics and tests).
    #[must_use]
    pub const fn config(&self) -> &Config {
        &self.config
    }

    /// Creates a fresh branch and checkout at a pinned local revision,
    /// then enters it through the working-directory service.
    ///
    /// # Errors
    ///
    /// Returns the dsh creation refusal text: invalid name or revision,
    /// an existing branch or checkout path, a failing Git/Node command,
    /// timeout/cancellation, or the wrapped incomplete-worktree error.
    pub fn create(
        &self,
        agent: &str,
        request: &CreateWorktreeRequest,
        token: Option<u64>,
        tool_call: Option<&Value>,
    ) -> Result<CreatedWorktree, String> {
        let _active = self.lifetime.enter()?;
        let operation = Operation {
            service: self,
            token,
            tool_call,
        };
        operation.check_signal()?;
        let spec = self.resolve(agent, request)?;
        self.create_checkout(&operation, agent, &spec)
    }

    /// Runs one confined Git command with the managed environment
    /// (dsh `gitRunner`).
    fn run_git(
        &self,
        operation: &Operation<'_>,
        policy: &Value,
        directory: &str,
        args: &[&str],
        allowed: &[i32],
        overrides: &[(String, String)],
    ) -> Result<CommandOutput, String> {
        let mut command = vec![
            self.config.git_command.clone(),
            "-c".to_owned(),
            "core.hooksPath=/dev/null".to_owned(),
            "-c".to_owned(),
            "core.fsmonitor=false".to_owned(),
        ];
        command.extend(args.iter().map(|arg| (*arg).to_owned()));
        operation.run_command(policy, directory, &command, allowed, overrides)
    }

    /// Resolves the repository root, pool, and target of one enter
    /// request (the dsh `enterCheckout` lookup prefix).
    fn enter_targets(
        &self,
        operation: &Operation<'_>,
        policy: &Value,
        agent: &str,
        name: &str,
    ) -> Result<(String, Value, Value, String, String), WorktreeError> {
        let cwd = self
            .outbound
            .working_directory_ensure(agent, operation.token)
            .map_err(WorktreeError::command_failed)?;
        operation
            .check_signal()
            .map_err(WorktreeError::command_failed)?;
        let root_output = self
            .run_git(
                operation,
                policy,
                &cwd,
                &["rev-parse", "--show-toplevel"],
                &[0],
                &[],
            )
            .map_err(WorktreeError::command_failed)?;
        let root_text = strip_line_ending(&root_output.stdout);
        let root_target = self
            .outbound
            .fs_resolve(root_text, Some(&cwd))
            .map_err(WorktreeError::command_failed)?;
        let repository_root = self
            .outbound
            .fs_process_path(&root_target)
            .map_err(WorktreeError::command_failed)?;
        let pool = self
            .outbound
            .fs_resolve(&self.config.directory, Some(&repository_root))
            .map_err(WorktreeError::command_failed)?;
        let pool_path = self
            .outbound
            .fs_process_path(&pool)
            .map_err(WorktreeError::command_failed)?;
        let target = self
            .outbound
            .fs_resolve(name, Some(&pool_path))
            .map_err(WorktreeError::command_failed)?;
        let target_path = self
            .outbound
            .fs_process_path(&target)
            .map_err(WorktreeError::command_failed)?;
        Ok((repository_root, pool, target, target_path, pool_path))
    }

    /// Moves the calling Session into an existing worktree in the pool
    /// of the checkout it works in (dsh `WorktreeService.enter`).
    ///
    /// # Errors
    ///
    /// Returns the dsh refusal text: an invalid name, a directory that
    /// is not a registered worktree of the repository, a failing Git
    /// command, timeout/cancellation, or the working-directory
    /// refusal.
    pub fn enter(
        &self,
        agent: &str,
        request: &EnterWorktreeRequest,
        token: Option<u64>,
        tool_call: Option<&Value>,
    ) -> Result<EnteredWorktree, WorktreeError> {
        let _active = self
            .lifetime
            .enter()
            .map_err(WorktreeError::command_failed)?;
        let operation = Operation {
            service: self,
            token,
            tool_call,
        };
        operation
            .check_signal()
            .map_err(WorktreeError::command_failed)?;
        if !relative_path(&request.name) {
            return Err(WorktreeError::new(
                WORKTREE_INVALID_ARGUMENT,
                "worktree name must be a relative path inside the worktree pool",
            ));
        }
        let policy = self
            .outbound
            .sandbox_policy_resolve(agent)
            .map_err(WorktreeError::command_failed)?;
        operation
            .check_signal()
            .map_err(WorktreeError::command_failed)?;
        let (repository_root, pool, target, target_path, pool_path) =
            self.enter_targets(&operation, &policy, agent, &request.name)?;
        let not_found = || {
            WorktreeError::new(
                WORKTREE_NOT_FOUND,
                format!(
                    "cannot enter worktree {}: {pool_path} holds no registered worktree of that name",
                    quote(&request.name)
                ),
            )
        };
        if !self
            .outbound
            .fs_contains(&pool, &target)
            .map_err(WorktreeError::command_failed)?
        {
            return Err(not_found());
        }
        let listing = self
            .run_git(
                &operation,
                &policy,
                &repository_root,
                &["worktree", "list", "--porcelain", "-z"],
                &[0],
                &[],
            )
            .map_err(WorktreeError::command_failed)?;
        let mut matched_fields: Option<Vec<String>> = None;
        for (path, fields) in worktree_records(&listing.stdout) {
            let recorded = self
                .outbound
                .fs_resolve(&path, Some(&repository_root))
                .map_err(WorktreeError::command_failed)?;
            if target_key_of(&recorded) == target_key_of(&target) {
                matched_fields = Some(fields);
                break;
            }
        }
        let Some(fields) = matched_fields else {
            return Err(not_found());
        };
        let branch = fields
            .iter()
            .find_map(|field| field.strip_prefix("branch refs/heads/"))
            .map(str::to_owned);
        let path = self
            .outbound
            .working_directory_set(agent, &target_path, operation.token)
            .map_err(WorktreeError::command_failed)?;
        let entered = EnteredWorktree {
            path,
            branch,
            repository_root,
        };
        let record = serde_json::to_value(&entered).map_err(|error| {
            WorktreeError::command_failed(format!("worktree record encode failed: {error}"))
        })?;
        self.outbound
            .session_append(agent, ENTERED_RECORD, &record)
            .map_err(WorktreeError::command_failed)?;
        Ok(entered)
    }

    /// Returns the calling Session from the worktree it works in to the
    /// checkout it entered that worktree from (dsh
    /// `WorktreeService.exit`).
    ///
    /// # Errors
    ///
    /// Returns the dsh `WORKTREE_NOT_ENTERED` refusal text when no
    /// recorded worktree contains the current directory, or the
    /// working-directory refusal.
    pub fn exit(
        &self,
        agent: &str,
        token: Option<u64>,
        tool_call: Option<&Value>,
    ) -> Result<ExitedWorktree, WorktreeError> {
        let _active = self
            .lifetime
            .enter()
            .map_err(WorktreeError::command_failed)?;
        let operation = Operation {
            service: self,
            token,
            tool_call,
        };
        operation
            .check_signal()
            .map_err(WorktreeError::command_failed)?;
        let cwd = self
            .outbound
            .working_directory_ensure(agent, operation.token)
            .map_err(WorktreeError::command_failed)?;
        operation
            .check_signal()
            .map_err(WorktreeError::command_failed)?;
        let events = self
            .outbound
            .session_events(agent, &[CREATED_RECORD, ENTERED_RECORD])
            .map_err(WorktreeError::command_failed)?;
        let mut entered: Vec<EnteredWorktree> = Vec::new();
        let mut created: Vec<CreatedWorktree> = Vec::new();
        for event in &events {
            let Some(data) = event.get("data") else {
                continue;
            };
            match event.get("type").and_then(Value::as_str) {
                Some(ENTERED_RECORD) => {
                    let Ok(record) = serde_json::from_value::<EnteredWorktree>(data.clone()) else {
                        continue;
                    };
                    entered.retain(|existing| existing.path != record.path);
                    entered.push(record);
                }
                Some(CREATED_RECORD) => {
                    let Ok(record) = serde_json::from_value::<CreatedWorktree>(data.clone()) else {
                        continue;
                    };
                    created.push(record);
                }
                _ => {}
            }
        }
        let mut left: Option<ExitedWorktree> = None;
        let entered_records = entered.into_iter().map(|entry| ExitedWorktree {
            path: entry.path,
            branch: entry.branch,
            base_commit: None,
            repository_root: entry.repository_root,
        });
        let created_records = created.into_iter().map(|creation| ExitedWorktree {
            path: creation.path,
            branch: Some(creation.branch),
            base_commit: Some(creation.base_commit),
            repository_root: creation.repository_root,
        });
        for record in entered_records.chain(created_records) {
            if path_within(&record.path, &cwd)
                && left
                    .as_ref()
                    .is_none_or(|found| record.path.len() >= found.path.len())
            {
                left = Some(record);
            }
        }
        let Some(left) = left else {
            return Err(WorktreeError::new(
                WORKTREE_NOT_ENTERED,
                format!(
                    "cannot exit a worktree: no recorded worktree contains the working directory {}",
                    json!(&cwd)
                ),
            ));
        };
        operation
            .check_signal()
            .map_err(WorktreeError::command_failed)?;
        self.outbound
            .working_directory_set(agent, &left.repository_root, operation.token)
            .map_err(WorktreeError::command_failed)?;
        Ok(left)
    }

    /// Resolves the request into the branch and local revision (dsh
    /// `resolve`).
    fn resolve(
        &self,
        agent: &str,
        request: &CreateWorktreeRequest,
    ) -> Result<WorktreeSpec, String> {
        let branch = request
            .name
            .clone()
            .unwrap_or_else(|| generated_worktree_name(&self.config.name_prefix, agent));
        if !relative_path(&branch) || branch.starts_with('-') {
            return Err("worktree name must be a relative Git branch name".to_owned());
        }
        let revision = request.from.clone().unwrap_or_else(|| "HEAD".to_owned());
        if revision.is_empty() {
            return Err("worktree from must name a local commit, branch, or tag".to_owned());
        }
        Ok(WorktreeSpec { branch, revision })
    }

    #[expect(
        clippy::too_many_lines,
        reason = "the creation sequence mirrors the dsh source operation for operation"
    )]
    fn create_checkout(
        &self,
        operation: &Operation<'_>,
        agent: &str,
        spec: &WorktreeSpec,
    ) -> Result<CreatedWorktree, String> {
        operation.check_signal()?;
        let cwd = self
            .outbound
            .working_directory_ensure(agent, operation.token)?;
        operation.check_signal()?;
        let policy = self.outbound.sandbox_policy_resolve(agent)?;
        operation.check_signal()?;

        let run =
            |directory: &str, args: &[&str], allowed: &[i32], overrides: &[(String, String)]| {
                let mut argv = vec![
                    self.config.git_command.clone(),
                    "-c".to_owned(),
                    "core.hooksPath=/dev/null".to_owned(),
                    "-c".to_owned(),
                    "core.fsmonitor=false".to_owned(),
                ];
                argv.extend(args.iter().map(|arg| (*arg).to_owned()));
                operation.run_command(&policy, directory, &argv, allowed, overrides)
            };

        let _ = run(
            &cwd,
            &["check-ref-format", &format!("refs/heads/{}", spec.branch)],
            &[0],
            &[],
        )?;
        let root_output = run(&cwd, &["rev-parse", "--show-toplevel"], &[0], &[])?;
        let root_text = strip_line_ending(&root_output.stdout);
        let root_target = self.outbound.fs_resolve(root_text, Some(&cwd))?;
        let repository_root = self.outbound.fs_process_path(&root_target)?;
        let base = run(
            &repository_root,
            &[
                "rev-parse",
                "--verify",
                "--end-of-options",
                &format!("{}^{{commit}}", spec.revision),
            ],
            &[0],
            &[],
        )?;
        let base_commit = base.stdout.trim().to_owned();
        let existing = run(
            &repository_root,
            &[
                "show-ref",
                "--verify",
                "--quiet",
                &format!("refs/heads/{}", spec.branch),
            ],
            &[0, 1],
            &[],
        )?;
        if existing.exit_code == 0 {
            return Err(format!("worktree branch already exists: {}", spec.branch));
        }
        let pool = self
            .outbound
            .fs_resolve(&self.config.directory, Some(&repository_root))?;
        let pool_path = self.outbound.fs_process_path(&pool)?;
        if !self.outbound.fs_contains(&root_target, &pool)? {
            return Err(format!(
                "worktree directory must stay inside the source repository: {pool_path} (repository {repository_root})"
            ));
        }
        let destination = self.outbound.fs_resolve(&spec.branch, Some(&pool_path))?;
        let path = self.outbound.fs_process_path(&destination)?;
        if !self.outbound.fs_contains(&pool, &destination)? {
            return Err(format!(
                "worktree path must stay inside the checkout pool: {} ({path})",
                spec.branch
            ));
        }
        if self.outbound.fs_lstat(&path, None)?.is_some() {
            return Err(format!("worktree path already exists: {path}"));
        }
        let outcome = (|| -> Result<CreatedWorktree, String> {
            operation.check_signal()?;
            let node_argv = vec![
                self.config.node_command.clone(),
                "--input-type=module".to_owned(),
                "-e".to_owned(),
                PREPARE_DIRECTORY.to_owned(),
                pool_path.clone(),
                path.clone(),
            ];
            operation.run_command(&policy, &repository_root, &node_argv, &[0], &[])?;
            let _ = run(
                &repository_root,
                &[
                    "--work-tree",
                    &repository_root,
                    "worktree",
                    "add",
                    "--no-checkout",
                    "-b",
                    &spec.branch,
                    "--",
                    &path,
                    &base_commit,
                ],
                &[0],
                &[],
            )?;
            let configured = run(
                &path,
                &[
                    "config",
                    "--null",
                    "--name-only",
                    "--get-regexp",
                    "^filter\\.",
                ],
                &[0, 1],
                &[],
            )?;
            let drivers = filter_drivers(&configured.stdout);
            let overrides = config_overrides(&drivers);
            let _ = run(
                &path,
                &[
                    "--work-tree",
                    &path,
                    "reset",
                    "--hard",
                    "--no-recurse-submodules",
                    &base_commit,
                ],
                &[0],
                &overrides,
            )?;
            operation.check_signal()?;
            let canonical_path =
                self.outbound
                    .working_directory_set(agent, &path, operation.token)?;
            let created = CreatedWorktree {
                path: canonical_path,
                branch: spec.branch.clone(),
                base_commit: base_commit.clone(),
                repository_root: repository_root.clone(),
            };
            let record = serde_json::to_value(&created)
                .map_err(|error| format!("worktree record encode failed: {error}"))?;
            self.outbound
                .session_append(agent, CREATED_RECORD, &record)?;
            Ok(created)
        })();
        outcome.map_err(|error| {
            format!(
                "Could not finish worktree {} at {path}. Any created checkout and branch are retained. {error}",
                spec.branch
            )
        })
    }
}

/// The operation-scoped execution context: signal probing, cancellation,
/// deadlines, and the subprocess lifecycle.
struct Operation<'a> {
    service: &'a Worktrees,
    token: Option<u64>,
    tool_call: Option<&'a Value>,
}

impl Operation<'_> {
    /// Checks the disposal lifetime and the calling execution's abort
    /// state.
    fn check_signal(&self) -> Result<(), String> {
        if self.service.lifetime.is_aborted() {
            return Err("worktree service disposed".to_owned());
        }
        if let Some(token) = self.token
            && self.service.outbound.tools_abort_state(token)?
        {
            return Err("worktree operation aborted".to_owned());
        }
        Ok(())
    }

    /// The public timeout message (dsh `WORKTREE_TIMEOUT` reason text).
    fn timeout_message(&self) -> String {
        #[expect(
            clippy::cast_precision_loss,
            reason = "the config bound is at most 2^31-1, exactly representable as f64"
        )]
        let timeout_ms = self.service.config.timeout_ms as f64;
        TimeoutReason {
            code: TIMEOUT_CODE,
            timeout_ms,
        }
        .to_string()
    }

    /// Runs one argv without a shell under the unchanged calling policy.
    fn run_command(
        &self,
        policy: &Value,
        cwd: &str,
        argv: &[String],
        allowed_exit_codes: &[i32],
        overrides: &[(String, String)],
    ) -> Result<CommandOutput, String> {
        self.check_signal()?;
        let deadline = Instant::now() + Duration::from_millis(self.service.config.timeout_ms);
        let Some(program_name) = argv.first() else {
            return Err("worktree command argv is empty".to_owned());
        };
        let program = self
            .service
            .outbound
            .subprocess_resolve_executable(program_name)?;
        let mut command = vec![program];
        command.extend(argv.iter().skip(1).cloned());
        let wrapped = if policy.get("mode").and_then(Value::as_str) == Some("danger-full-access") {
            command
        } else {
            self.service.outbound.sandbox_confine(&command, policy)?
        };
        self.check_signal()?;
        if Instant::now() >= deadline {
            return Err(self.timeout_message());
        }
        let mut env = serde_json::Map::new();
        for key in GIT_ENV {
            env.insert((*key).to_owned(), Value::Null);
        }
        env.insert("GIT_TERMINAL_PROMPT".to_owned(), json!("0"));
        env.insert("GIT_LFS_SKIP_SMUDGE".to_owned(), json!("1"));
        env.insert("GIT_NO_LAZY_FETCH".to_owned(), json!("1"));
        for (key, value) in overrides {
            env.insert(key.clone(), json!(value));
        }
        let mut spec = json!({
            "argv": wrapped,
            "cwd": cwd,
            "env": env,
            "grace_ms": self.service.config.grace_ms,
            "stdio": {
                "stdin": "ignore",
                "stdout": { "max_bytes": self.service.config.max_output_bytes },
                "stderr": { "max_bytes": self.service.config.max_output_bytes },
            },
        });
        if let Some(tool_call) = self.tool_call {
            spec["tool_call"] = tool_call.clone();
        }
        let handle = self.service.outbound.subprocess_spawn(&spec)?;
        let child = ChildGuard {
            outbound: self.service.outbound,
            handle,
            grace_ms: self.service.config.grace_ms,
        };
        let outcome = self.wait_child(&child.handle, deadline)?;
        let stdout = self
            .service
            .outbound
            .subprocess_read(&child.handle, "stdout", 0)?;
        let stderr = self
            .service
            .outbound
            .subprocess_read(&child.handle, "stderr", 0)?;
        let exit_code = outcome.get("exit_code").and_then(Value::as_i64);
        let allowed = exit_code.is_some_and(|code| {
            allowed_exit_codes
                .iter()
                .any(|allowed| i64::from(*allowed) == code)
        });
        if !allowed {
            let label = outcome
                .get("signal")
                .and_then(Value::as_str)
                .map(str::to_owned)
                .or_else(|| exit_code.map(|code| code.to_string()))
                .unwrap_or_else(|| "null".to_owned());
            let stderr_text = stderr
                .get("text")
                .and_then(Value::as_str)
                .unwrap_or_default()
                .trim();
            return Err(format!("worktree command failed ({label}): {stderr_text}"));
        }
        if stdout.get("lossy").and_then(Value::as_bool) == Some(true) {
            return Err("worktree command output exceeds maxOutputBytes".to_owned());
        }
        let stdout_text = stdout
            .get("text")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_owned();
        Ok(CommandOutput {
            stdout: stdout_text,
            exit_code: exit_code
                .and_then(|code| i32::try_from(code).ok())
                .unwrap_or_default(),
        })
    }

    /// Awaits the child's settlement in short slices, checking cancellation
    /// and the command deadline between them.
    fn wait_child(&self, handle: &str, deadline: Instant) -> Result<Value, String> {
        loop {
            self.check_signal()?;
            let now = Instant::now();
            if now >= deadline {
                return Err(self.timeout_message());
            }
            let remaining_ms = u64::try_from(deadline.saturating_duration_since(now).as_millis())
                .unwrap_or(WAIT_SLICE_MS);
            let slice = remaining_ms.clamp(1, WAIT_SLICE_MS);
            let reply = self.service.outbound.subprocess_wait(handle, slice)?;
            if reply.get("settled").and_then(Value::as_bool) == Some(true) {
                self.check_signal()?;
                if Instant::now() >= deadline {
                    return Err(self.timeout_message());
                }
                return Ok(reply);
            }
        }
    }
}

/// Quotes one string the way dsh `JSON.stringify` does.
fn quote(value: &str) -> String {
    json!(value).to_string()
}

/// The target key from one `fs.resolve` reply object.
fn target_key_of(target: &Value) -> &str {
    target
        .get("target_key")
        .or_else(|| target.get("targetKey"))
        .and_then(Value::as_str)
        .unwrap_or_default()
}

/// Whether `path` equals `root` or lies beneath it.
/// Generates a branch and checkout name from the Session id (dsh
/// `generatedWorktreeName`): the prefix, the first eight hexadecimal digits
/// of the first UUID in the Session id, a hyphen, and four random
/// hexadecimal digits. A Session id without a UUID gets eight random
/// hexadecimal digits after the prefix instead.
#[must_use]
fn generated_worktree_name(prefix: &str, session_id: &str) -> String {
    let bytes = Uuid::new_v4();
    let random = bytes.as_bytes();
    let hex = |slice: &[u8]| -> String {
        use std::fmt::Write as _;
        let mut text = String::with_capacity(slice.len() * 2);
        for byte in slice {
            let _ = write!(text, "{byte:02x}");
        }
        text
    };
    first_uuid(session_id).map_or_else(
        || format!("{prefix}{}", hex(&random[..4])),
        |uuid| format!("{prefix}{}-{}", &uuid[..8], hex(&random[..2])),
    )
}

/// Finds the first UUID in `text` (case-insensitive, dsh `UUID` regex) and
/// returns its hexadecimal digits without hyphens.
fn first_uuid(text: &str) -> Option<String> {
    let bytes = text.as_bytes();
    let pattern = [8_usize, 4, 4, 4, 12];
    for start in 0..bytes.len().saturating_sub(35) {
        let mut offset = 0;
        let mut valid = true;
        for (part, length) in pattern.iter().enumerate() {
            if part > 0 {
                if bytes.get(start + offset) != Some(&b'-') {
                    valid = false;
                    break;
                }
                offset += 1;
            }
            for index in 0..*length {
                if !bytes
                    .get(start + offset + index)
                    .is_some_and(u8::is_ascii_hexdigit)
                {
                    valid = false;
                    break;
                }
            }
            if !valid {
                break;
            }
            offset += length;
        }
        if valid {
            return Some(
                bytes[start..start + 36]
                    .iter()
                    .filter(|byte| **byte != b'-')
                    .map(|byte| char::from(*byte).to_ascii_lowercase())
                    .collect(),
            );
        }
    }
    None
}

pub(crate) fn path_within(root: &str, path: &str) -> bool {
    path == root
        || path
            .strip_prefix(root)
            .is_some_and(|rest| rest.starts_with('/') || rest.starts_with('\\'))
}

/// Parses `git worktree list --porcelain -z` into `(path, fields)`
/// records (dsh `registration` scan).
pub(crate) fn worktree_records(listing: &str) -> Vec<(String, Vec<String>)> {
    let mut entries: Vec<(String, Vec<String>)> = Vec::new();
    for field in listing.split('\0') {
        if let Some(path) = field.strip_prefix("worktree ") {
            entries.push((path.to_owned(), vec![field.to_owned()]));
        } else if !field.is_empty()
            && let Some((_, fields)) = entries.last_mut()
        {
            fields.push(field.to_owned());
        }
    }
    entries
}

/// Removes one trailing newline (optionally CRLF) from a command line
/// (dsh `replace(/\r?\n$/, '')`).
pub(crate) fn strip_line_ending(text: &str) -> &str {
    text.strip_suffix("\r\n")
        .or_else(|| text.strip_suffix('\n'))
        .unwrap_or(text)
}

/// Extracts the configured filter driver names (dsh `^filter\.` parse over
/// NUL-separated config keys), preserving first-seen order.
fn filter_drivers(stdout: &str) -> Vec<String> {
    let mut drivers: Vec<String> = Vec::new();
    for key in stdout.split('\0') {
        let Some(separator) = key.rfind('.') else {
            continue;
        };
        if separator <= "filter.".len() || !key.starts_with("filter.") {
            continue;
        }
        let attribute = &key[separator + 1..];
        if !matches!(attribute, "clean" | "smudge" | "process" | "required") {
            continue;
        }
        let driver = &key["filter.".len()..separator];
        if !driver.is_empty() && !drivers.iter().any(|seen| seen == driver) {
            drivers.push(driver.to_owned());
        }
    }
    drivers
}

/// Builds the command-local `GIT_CONFIG_*` overrides that disable every
/// configured clean/smudge/process filter (required becomes false; the
/// others become empty).
fn config_overrides(drivers: &[String]) -> Vec<(String, String)> {
    let mut overrides = Vec::with_capacity(drivers.len() * 4 + 1);
    overrides.push((
        "GIT_CONFIG_COUNT".to_owned(),
        (drivers.len() * 4).to_string(),
    ));
    let mut index = 0;
    for driver in drivers {
        for attribute in ["clean", "smudge", "process", "required"] {
            overrides.push((
                format!("GIT_CONFIG_KEY_{index}"),
                format!("filter.{driver}.{attribute}"),
            ));
            overrides.push((
                format!("GIT_CONFIG_VALUE_{index}"),
                if attribute == "required" {
                    "false".to_owned()
                } else {
                    String::new()
                },
            ));
            index += 1;
        }
    }
    overrides
}

/// The spawned child's cleanup guard: terminate and wait for the managed
/// range before retiring the handle (dsh `finally { terminate; waitForExit }`).
struct ChildGuard {
    outbound: Outbound,
    handle: String,
    grace_ms: u64,
}

impl Drop for ChildGuard {
    fn drop(&mut self) {
        if let Err(error) = self.outbound.subprocess_terminate(&self.handle) {
            eprintln!(
                "fr: fr-worktree: subprocess terminate failed for {}: {error}",
                self.handle
            );
        }
        let deadline =
            Instant::now() + Duration::from_millis(self.grace_ms.saturating_add(CLEANUP_SLACK_MS));
        let mut settled = false;
        loop {
            let now = Instant::now();
            if now >= deadline {
                eprintln!(
                    "fr: fr-worktree: subprocess {} did not settle within the cleanup window",
                    self.handle
                );
                break;
            }
            let remaining_ms = u64::try_from(deadline.saturating_duration_since(now).as_millis())
                .unwrap_or(WAIT_SLICE_MS);
            let slice = remaining_ms.clamp(1, WAIT_SLICE_MS);
            match self.outbound.subprocess_wait(&self.handle, slice) {
                Ok(reply) if reply.get("settled").and_then(Value::as_bool) == Some(true) => {
                    settled = true;
                    break;
                }
                Ok(_) => {}
                Err(error) => {
                    eprintln!(
                        "fr: fr-worktree: subprocess wait failed for {}: {error}",
                        self.handle
                    );
                    break;
                }
            }
        }
        if !settled {
            eprintln!(
                "fr: fr-worktree: subprocess {} remains live; keeping its handle for host cleanup",
                self.handle
            );
            return;
        }
        if let Err(error) = self.outbound.subprocess_dispose(&self.handle) {
            eprintln!(
                "fr: fr-worktree: subprocess dispose failed for {}: {error}",
                self.handle
            );
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The filter key parse keeps first-seen driver order and every
    /// attribute family.
    #[test]
    fn filter_drivers_parse_nul_separated_keys() {
        let stdout = "filter.lfs.clean\0filter.lfs.smudge\0filter.lfs.process\0filter.lfs.required\0filter.some.nested.driver.clean\0core.autocrlf\0";
        assert_eq!(
            filter_drivers(stdout),
            vec!["lfs".to_owned(), "some.nested.driver".to_owned()]
        );
        assert_eq!(filter_drivers(""), Vec::<String>::new());
        assert_eq!(filter_drivers("filter..clean\0"), Vec::<String>::new());
    }

    /// The overrides carry one four-attribute block per driver with only
    /// `required` disabled to false.
    #[test]
    fn config_overrides_disable_every_filter_attribute() {
        let overrides = config_overrides(&["lfs".to_owned()]);
        assert!(overrides.contains(&("GIT_CONFIG_COUNT".to_owned(), "4".to_owned())));
        assert!(
            overrides.contains(&("GIT_CONFIG_KEY_0".to_owned(), "filter.lfs.clean".to_owned()))
        );
        assert!(overrides.contains(&("GIT_CONFIG_VALUE_0".to_owned(), String::new())));
        assert!(overrides.contains(&(
            "GIT_CONFIG_KEY_3".to_owned(),
            "filter.lfs.required".to_owned()
        )));
        assert!(overrides.contains(&("GIT_CONFIG_VALUE_3".to_owned(), "false".to_owned())));
        assert!(config_overrides(&[]).contains(&("GIT_CONFIG_COUNT".to_owned(), "0".to_owned())));
    }

    /// The porcelain record scan groups `worktree ` headers with their
    /// trailing fields and ignores record separators.
    #[test]
    fn worktree_records_parse_the_porcelain_stream() {
        let listing = "worktree /repo\0HEAD abc\0branch refs/heads/main\0\0worktree /repo/.agents/worktrees/topic\0HEAD def\0branch refs/heads/topic\0\0";
        let records = worktree_records(listing);
        assert_eq!(records.len(), 2);
        assert_eq!(records[0].0, "/repo");
        assert_eq!(
            records[0].1,
            vec![
                "worktree /repo".to_owned(),
                "HEAD abc".to_owned(),
                "branch refs/heads/main".to_owned()
            ]
        );
        assert_eq!(records[1].0, "/repo/.agents/worktrees/topic");
        assert!(records[1].1.contains(&"branch refs/heads/topic".to_owned()));
        assert_eq!(worktree_records(""), Vec::new());
    }

    /// Containment compares whole path segments and accepts both
    /// separators.
    #[test]
    fn path_within_checks_segment_boundaries() {
        assert!(path_within(
            "/repo/.agents/worktrees/topic",
            "/repo/.agents/worktrees/topic"
        ));
        assert!(path_within(
            "/repo/.agents/worktrees/topic",
            "/repo/.agents/worktrees/topic/src"
        ));
        assert!(!path_within(
            "/repo/.agents/worktrees/topic",
            "/repo/.agents/worktrees/topic2"
        ));
        assert!(path_within("C:\\repo\\wt", "C:\\repo\\wt\\src"));
    }

    /// The line-ending strip removes only one trailing newline pair.
    #[test]
    fn strip_line_ending_matches_the_dsh_regex() {
        assert_eq!(strip_line_ending("/repo\n"), "/repo");
        assert_eq!(strip_line_ending("/repo\r\n"), "/repo");
        assert_eq!(strip_line_ending("/repo\n\n"), "/repo\n");
        assert_eq!(strip_line_ending("/repo\r"), "/repo\r");
        assert_eq!(strip_line_ending("/repo"), "/repo");
    }

    /// Request resolution generates prefixed UUID names and validates the
    /// explicit forms with the dsh texts.
    #[test]
    fn resolve_validates_names_and_revisions() {
        let service = Worktrees::new(
            // Outbound is never called in resolve; an inert vtable suffices.
            Outbound::new(fr_wire::vtable::inert_host_exports()),
            Config::default(),
        );
        let session = "6b1f02c4-1234-4abc-8def-0123456789ab";
        let generated = service
            .resolve(session, &CreateWorktreeRequest::default())
            .expect("default resolves");
        assert!(generated.branch.starts_with("dsh-6b1f02c4-"));
        assert_eq!(generated.branch.len(), "dsh-6b1f02c4-".len() + 4);
        assert!(
            generated
                .branch
                .trim_start_matches("dsh-6b1f02c4-")
                .chars()
                .all(|character| character.is_ascii_hexdigit() && !character.is_ascii_uppercase())
        );
        let random_only = service
            .resolve("session-without-uuid", &CreateWorktreeRequest::default())
            .expect("default resolves");
        assert!(random_only.branch.starts_with("dsh-"));
        assert_eq!(random_only.branch.len(), "dsh-".len() + 8);
        assert_eq!(generated.revision, "HEAD");
        assert_eq!(
            service
                .resolve(
                    session,
                    &CreateWorktreeRequest {
                        name: Some("../escape".to_owned()),
                        from: None,
                    },
                )
                .expect_err("traversal rejects"),
            "worktree name must be a relative Git branch name"
        );
        assert_eq!(
            service
                .resolve(
                    session,
                    &CreateWorktreeRequest {
                        name: Some("-flag".to_owned()),
                        from: None,
                    },
                )
                .expect_err("leading dash rejects"),
            "worktree name must be a relative Git branch name"
        );
        assert_eq!(
            service
                .resolve(
                    session,
                    &CreateWorktreeRequest {
                        name: Some("topic".to_owned()),
                        from: Some(String::new()),
                    },
                )
                .expect_err("empty from rejects"),
            "worktree from must name a local commit, branch, or tag"
        );
    }

    /// A failed abort probe refuses the operation instead of assuming it
    /// was not cancelled.
    #[test]
    fn abort_probe_failure_refuses_operation() {
        let service = Worktrees::new(
            Outbound::new(fr_wire::vtable::inert_host_exports()),
            Config::default(),
        );
        let operation = Operation {
            service: &service,
            token: Some(7),
            tool_call: None,
        };
        assert!(operation.check_signal().is_err());
    }

    /// A wait failure leaves the subprocess row for host cleanup instead of
    /// retiring the service's only handle to a possibly live child.
    #[test]
    fn unsettled_child_keeps_its_handle() {
        use std::sync::atomic::AtomicUsize;

        struct Host {
            disposed: AtomicUsize,
        }

        unsafe extern "C" fn require(
            host: *mut std::ffi::c_void,
            _service: *const u8,
            _service_len: usize,
            method: u32,
            _in_data: *const u8,
            _in_len: usize,
            out: *mut u8,
            cap: usize,
            out_len: *mut usize,
        ) -> i32 {
            // SAFETY: the test host lives for the whole test and the host
            // handle is its leaked pointer.
            let host = unsafe { &*host.cast::<Host>() };
            let body: &[u8] = match method {
                fr_wire::services::subprocess::METHOD_WAIT => br#"{"error":"wait unavailable"}"#,
                fr_wire::services::subprocess::METHOD_TERMINATE => b"{}",
                fr_wire::services::subprocess::METHOD_DISPOSE => {
                    host.disposed
                        .fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                    b"{}"
                }
                _ => return dougong_abi::STATUS_FAILED,
            };
            // SAFETY: the callback receives the host buffer contract
            // (caller-owned out buffer and writable length slot).
            if unsafe { dougong_abi::write_out(body, out, cap, out_len) } {
                if method == fr_wire::services::subprocess::METHOD_WAIT {
                    dougong_abi::STATUS_FAILED
                } else {
                    dougong_abi::STATUS_OK
                }
            } else {
                dougong_abi::STATUS_CAPACITY
            }
        }

        let host = Box::leak(Box::new(Host {
            disposed: AtomicUsize::new(0),
        }));
        let host_exports = dougong_abi::HostExports {
            host_handle: std::ptr::from_ref(host).cast_mut().cast(),
            require,
            ..fr_wire::vtable::inert_host_exports()
        };
        drop(ChildGuard {
            outbound: Outbound::new(host_exports),
            handle: "h1".to_owned(),
            grace_ms: 1,
        });
        assert_eq!(
            host.disposed.load(std::sync::atomic::Ordering::SeqCst),
            0,
            "an unsettled handle is not disposed"
        );
    }

    /// Disposal refuses new operations and wakes waiting teardown.
    #[test]
    fn disposal_refuses_new_operations() {
        let service = Worktrees::new(
            Outbound::new(fr_wire::vtable::inert_host_exports()),
            Config::default(),
        );
        service.dispose();
        let error = service
            .create("agent", &CreateWorktreeRequest::default(), None, None)
            .expect_err("disposed refuses");
        assert_eq!(error, "worktree service disposed");
    }
}
