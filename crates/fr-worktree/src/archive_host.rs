// Rust guideline compliant 2026-12-31
//! The production reclamation host.
//!
//! Binds archive cleanup to the copied outbound vtable (session
//! persistence, fs, subprocess) and runs the inspection's Git commands
//! unconfined, outside any sandbox policy (dsh
//! `archive-worktrees-without-sandbox-policy`).

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use fr_host_link::HostLink;
use fr_timeout::TimeoutReason;
use fr_wire::services::worktrees::CreatedWorktree;
use serde_json::{Value, json};

use crate::archive::{
    CLEANUP_EVENT, ReclamationHost, WorktreeCleanup, WorktreeCreation, fold_creations,
};
use crate::config::Config;
use crate::outbound::Outbound;
use crate::removal::{self, FsOps, GitOps, GitOutput};
use crate::service::{GIT_ENV, TIMEOUT_CODE};

/// The wait slice used to observe cancellation while a command runs
/// (also the read slice of the streamed stdout drain).
const WAIT_SLICE_MS: u64 = 50;
/// The cleanup wait beyond the configured termination grace.
const CLEANUP_SLACK_MS: u64 = 5_000;
/// The event types the cleanup observation needs from a Session log.
const OBSERVED_TYPES: [&str; 2] = [crate::service::CREATED_RECORD, "workspace-root/change"];

/// The production host over one copied host link and resolved config.
#[derive(Debug, Clone)]
pub(crate) struct WireReclamationHost {
    link: HostLink,
    config: Config,
    /// The live `retain-on-archive` switch: the settings `settings/applied`
    /// event flips it without restarting the plugin (dsh Volatile config).
    retain_on_archive: Arc<AtomicBool>,
}

impl WireReclamationHost {
    /// Builds the host over the shared live `retain-on-archive` switch.
    pub(crate) const fn new(
        outbound: Outbound,
        config: Config,
        retain_on_archive: Arc<AtomicBool>,
    ) -> Self {
        Self {
            link: HostLink::new(outbound.host_exports()),
            config,
            retain_on_archive,
        }
    }

    const fn outbound(&self) -> Outbound {
        Outbound::new(self.link.vtable.0)
    }

    fn parse_observed(value: &Value) -> Result<crate::archive::ObservedSession, String> {
        let header = value
            .get("header")
            .cloned()
            .ok_or_else(|| "observed session carries no header".to_owned())?;
        let inherited = value
            .get("inheritedEventCount")
            .and_then(Value::as_u64)
            .ok_or_else(|| "observed session carries no inheritedEventCount".to_owned())?;
        let events = value
            .get("events")
            .and_then(Value::as_array)
            .ok_or_else(|| "observed session carries no events array".to_owned())?
            .clone();
        Ok(crate::archive::ObservedSession {
            header,
            inherited_event_count: inherited,
            events,
        })
    }
}

impl ReclamationHost for WireReclamationHost {
    fn retain_on_archive(&self) -> bool {
        self.retain_on_archive.load(Ordering::Acquire)
    }

    fn list_headers(&self) -> Result<Vec<Value>, String> {
        self.outbound().persisted_list_headers()
    }

    fn live_creations(&self, session_id: &str) -> Result<Option<Vec<WorktreeCreation>>, String> {
        let Some(reply) = self
            .outbound()
            .session_read_filtered(session_id, &OBSERVED_TYPES)?
        else {
            return Ok(None);
        };
        let observed = Self::parse_observed(&reply)?;
        Ok(Some(fold_creations(
            &observed.events,
            observed.inherited_event_count,
        )))
    }

    fn observe(&self, session_id: &str) -> Result<crate::archive::ObservedSession, String> {
        if let Some(reply) = self
            .outbound()
            .session_read_filtered(session_id, &OBSERVED_TYPES)?
        {
            return Self::parse_observed(&reply);
        }
        let Some(log) = self
            .outbound()
            .session_cold_read_filtered(session_id, &OBSERVED_TYPES)?
        else {
            return Err(format!("session \"{session_id}\" not found"));
        };
        Self::parse_observed(&log)
    }

    fn remove_checkout(
        &self,
        request: &CreatedWorktree,
        admit: &dyn Fn() -> bool,
        stopped: &AtomicBool,
    ) -> Result<bool, String> {
        let outbound = self.outbound();
        let fs = OutboundFs { outbound };
        let git = UnconfinedGit {
            outbound,
            config: &self.config,
            stopped,
        };
        removal::remove_checkout(&fs, &git, &self.config.directory, request, admit)
    }

    fn warn(&self, message: &str) {
        eprintln!("fr: worktree: {message}");
    }

    fn emit_cleanup(&self, session_id: &str, path: &str, cleanup: &WorktreeCleanup) {
        let payload = json!({
            "sessionId": session_id,
            "path": path,
            "cleanup": cleanup,
        });
        if let Ok(bytes) = serde_json::to_vec(&payload) {
            self.outbound().emit_event(CLEANUP_EVENT, &bytes);
        }
    }
}

/// The outbound-backed filesystem operations.
struct OutboundFs {
    outbound: Outbound,
}

impl FsOps for OutboundFs {
    fn resolve(&self, path: &str, cwd: Option<&str>) -> Result<Value, String> {
        self.outbound.fs_resolve(path, cwd)
    }

    fn process_path(&self, target: &Value) -> Result<String, String> {
        self.outbound.fs_process_path(target)
    }

    fn contains(&self, parent: &Value, child: &Value) -> Result<bool, String> {
        self.outbound.fs_contains(parent, child)
    }

    fn lstat(&self, path: &str, cwd: Option<&str>) -> Result<Option<Value>, String> {
        self.outbound.fs_lstat(path, cwd)
    }
}

/// One unconfined Git runner for archive inspection and removal.
pub(crate) struct UnconfinedGit<'a> {
    pub(crate) outbound: Outbound,
    pub(crate) config: &'a Config,
    pub(crate) stopped: &'a AtomicBool,
}

impl UnconfinedGit<'_> {
    fn timeout_message(timeout_ms: u64) -> String {
        #[expect(
            clippy::cast_precision_loss,
            reason = "the config bound is at most 2^31-1, exactly representable as f64"
        )]
        let millis = timeout_ms as f64;
        TimeoutReason {
            code: TIMEOUT_CODE,
            timeout_ms: millis,
        }
        .to_string()
    }

    fn wait_child(&self, handle: &str, deadline: Instant) -> Result<Value, String> {
        loop {
            if self.stopped.load(Ordering::Acquire) {
                return Err("worktree service disposed".to_owned());
            }
            let now = Instant::now();
            if now >= deadline {
                return Err(Self::timeout_message(self.config.timeout_ms));
            }
            let remaining = u64::try_from(deadline.saturating_duration_since(now).as_millis())
                .unwrap_or(WAIT_SLICE_MS);
            let slice = remaining.clamp(1, WAIT_SLICE_MS);
            let reply = self.outbound.subprocess_wait(handle, slice)?;
            if reply.get("settled").and_then(Value::as_bool) == Some(true) {
                if self.stopped.load(Ordering::Acquire) {
                    return Err("worktree service disposed".to_owned());
                }
                if Instant::now() >= deadline {
                    return Err(Self::timeout_message(self.config.timeout_ms));
                }
                return Ok(reply);
            }
        }
    }
}

impl GitOps for UnconfinedGit<'_> {
    fn run(&self, directory: &str, args: &[&str]) -> Result<GitOutput, String> {
        if self.stopped.load(Ordering::Acquire) {
            return Err("worktree service disposed".to_owned());
        }
        let deadline = Instant::now() + Duration::from_millis(self.config.timeout_ms);
        let program = self
            .outbound
            .subprocess_resolve_executable(&self.config.git_command)?;
        let mut command = vec![
            program,
            "-c".to_owned(),
            "core.hooksPath=/dev/null".to_owned(),
            "-c".to_owned(),
            "core.fsmonitor=false".to_owned(),
        ];
        command.extend(args.iter().map(|arg| (*arg).to_owned()));
        let mut env = serde_json::Map::new();
        for key in GIT_ENV {
            env.insert((*key).to_owned(), Value::Null);
        }
        env.insert("GIT_TERMINAL_PROMPT".to_owned(), json!("0"));
        env.insert("GIT_LFS_SKIP_SMUDGE".to_owned(), json!("1"));
        env.insert("GIT_NO_LAZY_FETCH".to_owned(), json!("1"));
        let spec = json!({
            "argv": command,
            "cwd": directory,
            "env": env,
            "grace_ms": self.config.grace_ms,
            "stdio": {
                "stdin": "ignore",
                "stdout": "pipe",
                "stderr": { "max_bytes": self.config.max_output_bytes },
            },
        });
        let handle = self.outbound.subprocess_spawn(&spec)?;
        let guard = ChildGuard {
            outbound: self.outbound,
            handle,
            grace_ms: self.config.grace_ms,
        };
        // Stream stdout until EOF (the dsh unbounded streaming read): the
        // deadline and disposal probes ride the bounded read slices.
        let mut bytes: Vec<u8> = Vec::new();
        loop {
            if self.stopped.load(Ordering::Acquire) {
                return Err("worktree service disposed".to_owned());
            }
            let now = Instant::now();
            if now >= deadline {
                return Err(Self::timeout_message(self.config.timeout_ms));
            }
            let remaining = u64::try_from(deadline.saturating_duration_since(now).as_millis())
                .unwrap_or(WAIT_SLICE_MS);
            let slice = remaining.clamp(1, WAIT_SLICE_MS);
            let reply = self
                .outbound
                .subprocess_read_stream(&guard.handle, "stdout", slice)?;
            if let Some(encoded) = reply.get("data").and_then(Value::as_str) {
                let chunk = fr_wire::base64::decode_base64(encoded)
                    .map_err(|_error| "worktree stdout chunk carries invalid base64".to_owned())?;
                bytes.extend_from_slice(&chunk);
            }
            if reply.get("eof").and_then(Value::as_bool) == Some(true) {
                break;
            }
        }
        let outcome = self.wait_child(&guard.handle, deadline)?;
        let stderr = self.outbound.subprocess_read(&guard.handle, "stderr", 0)?;
        let exit_code = outcome.get("exit_code").and_then(Value::as_i64);
        if exit_code != Some(0) {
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
        Ok(GitOutput {
            stdout: String::from_utf8_lossy(&bytes).into_owned(),
            exit_code: 0,
            lossy: false,
        })
    }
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
                "fr: worktree: subprocess terminate failed for {}: {error}",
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
                    "fr: worktree: subprocess {} did not settle within the cleanup window",
                    self.handle
                );
                break;
            }
            let remaining = u64::try_from(deadline.saturating_duration_since(now).as_millis())
                .unwrap_or(WAIT_SLICE_MS);
            let slice = remaining.clamp(1, WAIT_SLICE_MS);
            match self.outbound.subprocess_wait(&self.handle, slice) {
                Ok(reply) if reply.get("settled").and_then(Value::as_bool) == Some(true) => {
                    settled = true;
                    break;
                }
                Ok(_) => {}
                Err(error) => {
                    eprintln!(
                        "fr: worktree: subprocess wait failed for {}: {error}",
                        self.handle
                    );
                    break;
                }
            }
        }
        if !settled {
            eprintln!(
                "fr: worktree: subprocess {} remains live; keeping its handle for host cleanup",
                self.handle
            );
            return;
        }
        if let Err(error) = self.outbound.subprocess_dispose(&self.handle) {
            eprintln!(
                "fr: worktree: subprocess dispose failed for {}: {error}",
                self.handle
            );
        }
    }
}
