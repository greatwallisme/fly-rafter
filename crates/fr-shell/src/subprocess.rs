// Rust guideline compliant 2026-10-29
//! Process plumbing for the local subprocess service (dsh
//! `subprocess-local/src/{spawn,output}.ts` + the seam types).
//!
//! Fully specified spawns with per-stream stdio dispositions, tail-keep
//! collection with private spill files, provider-owned managed-range
//! termination, and the platform containment ladder. Q16a-2A tiers the
//! range owner: Linux prefers a user-systemd transient scope, Windows a
//! Job Object, and every platform falls back to the detached process
//! group with a TERM→KILL ladder (the dsh `fallbackOwner`). This module
//! ships the ladder arm and the selector seam; the scope and Job arms
//! join the same selector within this slice. POSIX paths stage TERM
//! before KILL; Windows terminates the tree immediately via
//! `taskkill /T /F`.

use std::collections::HashMap;
use std::io::Write;
#[cfg(unix)]
use std::os::unix::fs::PermissionsExt;
#[cfg(unix)]
use std::os::unix::process::CommandExt;
#[cfg(unix)]
use std::os::unix::process::ExitStatusExt;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::Condvar;
use std::sync::Mutex;
use std::sync::OnceLock;
use std::sync::atomic::AtomicBool;
use std::sync::atomic::AtomicU64;
use std::sync::atomic::Ordering;
use std::time::Duration;
use std::time::Instant;

use fr_timeout::MAX_TIMER_DELAY_MS;

use crate::recover;
use crate::service::js_number;

/// Credential-shaped environment names are NOT forwarded to children
/// (dsh `SENSITIVE_ENV_PATTERN`, case-insensitive).
const SENSITIVE_KEY_WORDS: [&str; 4] = ["KEY", "PASSWORD", "SECRET", "TOKEN"];

/// The managed child environment prefix this harness strips from the
/// ambient base (PRD 19.2 条 25: the dsh `DSH_` scrub under the FR_
/// ruling).
pub const FR_ENV_PREFIX: &str = "FR_";

/// One captured stream: the (possibly truncated) text plus recovery info
/// (dsh `CollectedOutput`).
#[derive(Debug, Clone, Default, serde::Serialize, serde::Deserialize)]
pub struct CollectedOutput {
    /// Collected text — the tail of the stream when truncated.
    pub text: String,
    /// True when bytes were dropped from `text`.
    pub truncated: bool,
    /// Path to a file holding the complete stream, when truncated and
    /// available.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub spill_path: Option<String>,
}

/// stdin disposition (dsh `SubprocessStdinMode`): `/dev/null`, bytes
/// written then closed, or a stream the caller keeps writing.
#[derive(Debug, Clone)]
pub enum StdinMode {
    /// Leave fd 0 on `/dev/null`.
    Ignore,
    /// Write the bytes and close (the batch shape).
    Data(String),
    /// Keep a writable stdin pipe open until the caller closes it or the
    /// handle is terminated (the dsh `'pipe'` disposition; the ACP bridge).
    Stream,
}

/// Spill storage for one collected stream; `None` means tail-only
/// collection (dsh `SubprocessCollect.spill`).
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct SpillCap {
    /// Whole-stream byte cap; a larger stream discards its now-incomplete
    /// spill.
    pub max_bytes: u64,
}

/// Bounded in-memory collection for one output stream (dsh
/// `SubprocessCollect`).
#[derive(Debug, Clone)]
pub struct SubprocessCollect {
    /// In-memory cap in bytes; overflow keeps the tail.
    pub max_bytes: u64,
    /// Full-stream spill file; `None` disables spilling entirely.
    pub spill: Option<SpillCap>,
}

/// stdout/stderr disposition (dsh `SubprocessOutputMode`). The raw
/// `'pipe'` mode is an in-process dsh capability with no M1 consumer —
/// the wire face accepts `inherit` and collect objects only.
#[derive(Debug, Clone)]
pub enum OutputMode {
    /// Pass the parent's descriptor through.
    Inherit,
    /// Buffer boundedly with offset-based reads.
    Collect(SubprocessCollect),
    /// Expose the raw pipe for streaming consumers (the SSH helper's
    /// per-channel forwarder reads it directly).
    Pipe,
}

/// Per-stream stdio dispositions, all explicit (dsh `SubprocessStdio`).
#[derive(Debug, Clone)]
pub struct Stdio {
    /// stdin disposition.
    pub stdin: StdinMode,
    /// stdout disposition.
    pub stdout: OutputMode,
    /// stderr disposition.
    pub stderr: OutputMode,
}

/// A fully-specified spawn request (dsh `SubprocessSpawnSpec`). This seam
/// applies no defaults: every disposition, limit, and directory is
/// explicit.
#[derive(Debug, Clone)]
pub struct SpawnSpec {
    /// Executable and arguments; `argv[0]` is the program. Never
    /// shell-interpreted here.
    pub argv: Vec<String>,
    /// Working directory for the child.
    pub cwd: String,
    /// Per-stream stdio dispositions.
    pub stdio: Stdio,
    /// Positive finite grace period in milliseconds for the termination
    /// ladder and the collected-pipe drain.
    pub grace_ms: f64,
    /// Explicit environment entries merged onto the scrubbed parent base;
    /// `None` is a tombstone that removes an ordinary ambient entry.
    pub env: Option<HashMap<String, Option<String>>>,
}

/// The transport-agnostic process control face the executors' watch and
/// kill paths use (local `SubprocessHandle` and the remote SSH process
/// wrapper implement it).
pub trait ManagedProcess: Send + Sync {
    /// Blocks until the direct process settles (the dsh `done` promise).
    ///
    /// # Errors
    ///
    /// Returns the provider/transport failure text.
    fn done(&self) -> Result<Outcome, String>;
    /// Begins the managed-range termination procedure (idempotent).
    fn terminate(&self);
}

impl ManagedProcess for SubprocessHandle {
    fn done(&self) -> Result<Outcome, String> {
        Self::done(self)
    }

    fn terminate(&self) {
        Self::terminate(self);
    }
}

/// The output-reader abstraction the execution views use (local
/// `OutputCollector` or the SSH remote snapshot mirror).
pub trait OutputSource: Send + Sync {
    /// Reads the retained tail from an absolute whole-stream byte offset.
    fn read_from(&self, from: u64) -> OutputRead;
}

impl OutputSource for OutputCollector {
    fn read_from(&self, from: u64) -> OutputRead {
        Self::read_from(self, from)
    }
}

/// Exit facts of one closed process — the close-event vocabulary (dsh
/// `SubprocessOutcome`).
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct Outcome {
    /// Exit code; `None` when the process died from a signal.
    pub exit_code: Option<i32>,
    /// Terminating signal name (e.g. `SIGTERM`); `None` on normal exit.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub signal: Option<String>,
}

/// One incremental read from a collected stream (dsh
/// `SubprocessOutputRead`).
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct OutputRead {
    /// Stream text from the requested offset (the whole retained tail
    /// when lossy).
    pub text: String,
    /// Whole-stream offset to resume from.
    pub next_offset: u64,
    /// True when the requested offset slid out of the in-memory tail
    /// window.
    pub lossy: bool,
    /// Path to the full-stream spill file, when one remains intact.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub spill_path: Option<String>,
}

/// The private spill directory's exit cleanup needs the same cell the
/// accessor fills, so it lives at module scope rather than inside the
/// function body.
static PRIVATE_SPILL_DIR: OnceLock<String> = OnceLock::new();

/// The per-process private spill directory (dsh `privateSpillDir`):
/// created once per process, never recreated; a cleaner removing it while
/// empty only degrades the next spill to the in-memory tail.
fn private_spill_dir() -> &'static str {
    PRIVATE_SPILL_DIR.get_or_init(|| {
        let base = std::env::temp_dir();
        let candidate = loop {
            let suffix = uuid::Uuid::new_v4().simple().to_string()[..12].to_owned();
            let path: PathBuf = base.join(format!("fr-subprocess-{suffix}"));
            match std::fs::create_dir(&path) {
                Ok(()) => break path,
                Err(_) if base.is_dir() => {}
                Err(_) => break base.join(format!("fr-subprocess-fallback-{suffix}")),
            }
        };
        // The private-directory tightening is the POSIX permission model;
        // Windows roots carry no mode bits.
        #[cfg(unix)]
        let _ignored = std::fs::set_permissions(&candidate, std::fs::Permissions::from_mode(0o700));
        let text = candidate.to_string_lossy().into_owned();
        // dsh removes the private spill directory in its `process.once('exit')`
        // arm; without the twin the directory outlives the process on every
        // run that spilled at least once.
        #[cfg(unix)]
        crate::host_exit::register_cleanup(remove_private_spill_dir);
        text
    })
}

/// The exit leg: removes the private spill directory when it is empty
/// (dsh `rmdirSync`, best-effort). A surviving spill file keeps the
/// directory, exactly like dsh.
#[cfg(unix)]
fn remove_private_spill_dir() {
    let Some(dir) = PRIVATE_SPILL_DIR.get() else {
        return;
    };
    let _ignored = std::fs::remove_dir(dir);
}

/// The monotonically increasing spill-file counter (dsh `spillCounter`).
static SPILL_COUNTER: AtomicU64 = AtomicU64::new(0);

/// Collects one stream with a bounded in-memory tail (dsh
/// `OutputCollector`).
///
/// On first overflow a spill file is created and every chunk (including
/// those already collected) is appended there while the full stream
/// remains within the spill cap; spilling is best-effort and a failure
/// degrades to the in-memory tail.
#[derive(Debug)]
pub struct OutputCollector {
    inner: Mutex<CollectorState>,
    /// Wakes slice readers on append and seal (the `wait-output` face).
    signal: std::sync::Condvar,
    /// In-memory tail cap in bytes.
    max_bytes: u64,
    /// Stream label used in spill file names.
    label: &'static str,
    /// Spill storage; `None` disables spilling entirely.
    spill_cap: Option<u64>,
}

#[derive(Debug, Default)]
struct CollectorState {
    chunks: Vec<Vec<u8>>,
    bytes: u64,
    dropped: bool,
    spill_file: Option<String>,
    spill_fd: Option<std::fs::File>,
    spill_disabled: bool,
    total: u64,
    /// The stream ended (the process exited and the drain sealed it).
    sealed: bool,
}

impl OutputCollector {
    /// Creates one collector.
    #[must_use]
    pub fn new(max_bytes: u64, label: &'static str, spill: Option<SpillCap>) -> Self {
        Self {
            inner: Mutex::new(CollectorState::default()),
            signal: std::sync::Condvar::new(),
            max_bytes,
            label,
            spill_cap: spill.map(|spill| spill.max_bytes),
        }
    }

    /// Ingests one stream chunk, counting it toward the whole-stream
    /// total (the dsh `push` semantics: spill on first overflow, tail
    /// keeps the last `max_bytes` byte-exact).
    pub fn push(&self, chunk: &[u8]) {
        let mut state = recover(&self.inner);
        let chunk_len = u64::try_from(chunk.len()).unwrap_or(u64::MAX);
        state.total = state.total.saturating_add(chunk_len);
        let overflows = state.bytes.saturating_add(chunk_len) > self.max_bytes;
        if let Some(spill_max) = self.spill_cap
            && !state.spill_disabled
            && (overflows || state.spill_fd.is_some())
        {
            Self::spill_all(&mut state, spill_max, chunk, self.label);
        }
        state.chunks.push(chunk.to_vec());
        state.bytes = state.bytes.saturating_add(chunk_len);
        while state.bytes > self.max_bytes {
            let Some(head_len) = state.chunks.first().map(Vec::len) else {
                break;
            };
            let head_len = u64::try_from(head_len).unwrap_or(u64::MAX);
            let excess = state.bytes - self.max_bytes;
            if head_len <= excess {
                let head = state.chunks.remove(0);
                state.bytes = state
                    .bytes
                    .saturating_sub(u64::try_from(head.len()).unwrap_or(0));
            } else {
                // Trim the head so the retained window is byte-exact at
                // the cap: keep the tail portion of the head chunk.
                if let Some(head) = state.chunks.first_mut() {
                    let keep = usize::try_from(head_len - excess).unwrap_or(0);
                    let start = head.len().saturating_sub(keep);
                    *head = head[start..].to_vec();
                }
                state.bytes = state.bytes.saturating_sub(excess);
            }
            state.dropped = true;
        }
        drop(state);
        self.signal.notify_all();
    }

    /// Opens the spill file lazily and appends the chunk (and any prior
    /// chunks once); every filesystem failure discards the spill and
    /// collection continues (the dsh contained-failure shape).
    fn spill_all(state: &mut CollectorState, spill_max: u64, chunk: &[u8], label: &'static str) {
        if state.total > spill_max {
            Self::discard_spill(state);
            return;
        }
        let result = (|| -> std::io::Result<()> {
            if state.spill_fd.is_none() {
                let counter = SPILL_COUNTER.fetch_add(1, Ordering::Relaxed) + 1;
                let pid = std::process::id();
                let hex = hex6();
                let file = std::path::Path::new(private_spill_dir())
                    .join(format!("fr-subprocess-{pid}-{counter}-{hex}-{label}.log"));
                // The create-new mode fails on any existing path, symlink
                // or not; the path is published only after the open
                // succeeded.
                let mut fd = std::fs::OpenOptions::new()
                    .write(true)
                    .create_new(true)
                    .open(&file)?;
                // The spill file stays owner-only on POSIX; Windows
                // descriptors carry no mode bits.
                #[cfg(unix)]
                std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o600))?;
                for prior in &state.chunks {
                    fd.write_all(prior)?;
                }
                state.spill_file = Some(file.to_string_lossy().into_owned());
                state.spill_fd = Some(fd);
            }
            if let Some(fd) = state.spill_fd.as_mut() {
                fd.write_all(chunk)?;
            }
            Ok(())
        })();
        if result.is_err() {
            Self::discard_spill(state);
        }
    }

    /// Stops spilling and removes the file once it can no longer hold the
    /// complete stream.
    ///
    /// The file is unlinked, not merely forgotten: dropping the handle alone
    /// leaves an orphan of up to `max-spill-bytes` (64 MiB by default) in the
    /// private directory for the rest of the process's life, and the tool
    /// result hands that path to the model. dsh's `discardSpill` closes and
    /// unlinks for the same reason.
    fn discard_spill(state: &mut CollectorState) {
        let path = state.spill_file.take();
        state.spill_fd = None;
        state.spill_disabled = true;
        if let Some(path) = path {
            // Best-effort, exactly like dsh: a failed unlink must not turn a
            // contained spill failure into a collection failure.
            let _ignored = std::fs::remove_file(path);
        }
    }

    /// Incremental read in whole-stream byte coordinates (the dsh `readFrom`).
    #[must_use]
    pub fn read_from(&self, from_byte: u64) -> OutputRead {
        self.read_from_bounded(from_byte, usize::MAX)
    }

    /// Bounded incremental read; `next_offset` resumes after the raw slice.
    #[must_use]
    pub fn read_from_bounded(&self, from_byte: u64, max_bytes: usize) -> OutputRead {
        let state = recover(&self.inner);
        let window_start = state.total.saturating_sub(state.bytes);
        let lossy = from_byte < window_start;
        let retained = usize::try_from(state.bytes).unwrap_or(usize::MAX);
        let start_byte = from_byte.max(window_start).min(state.total);
        let skip = usize::try_from(start_byte.saturating_sub(window_start))
            .unwrap_or(0)
            .min(retained);
        let end = skip.saturating_add(max_bytes).min(retained);
        let mut slice = Vec::with_capacity(end.saturating_sub(skip));
        let mut position = 0_usize;
        for chunk in &state.chunks {
            let chunk_end = position + chunk.len();
            if chunk_end > skip && position < end {
                slice.extend_from_slice(
                    &chunk[skip.saturating_sub(position)..(end - position).min(chunk.len())],
                );
            }
            position = chunk_end;
            if position >= end {
                break;
            }
        }
        let taken = u64::try_from(slice.len()).unwrap_or(u64::MAX);
        OutputRead {
            text: String::from_utf8_lossy(&slice).into_owned(),
            next_offset: start_byte.saturating_add(taken),
            lossy,
            spill_path: state.spill_file.clone(),
        }
    }

    /// Raw retained tail bytes and whole-stream total (SSH snapshot projection).
    #[must_use]
    pub fn snapshot_bytes(&self) -> (Vec<u8>, u64) {
        let state = recover(&self.inner);
        (state.chunks.concat(), state.total)
    }

    /// Replaces the advertised spill path without touching any local file
    /// (the remote collector's spill lives on the SSH host).
    pub fn set_spill_path(&self, path: Option<String>) {
        let mut state = recover(&self.inner);
        state.spill_file = path;
    }

    /// Closes the spill file once the stream has ended; a failed close
    /// stops advertising the path while every read keeps working.
    pub fn seal(&self) {
        let mut state = recover(&self.inner);
        state.spill_fd = None;
        state.sealed = true;
        drop(state);
        self.signal.notify_all();
    }

    /// Whether the collector sealed (the process ended and the drain
    /// finished): no further growth can arrive.
    #[must_use]
    pub fn is_sealed(&self) -> bool {
        recover(&self.inner).sealed
    }

    /// One bounded slice wait (the `wait-output` face): parks until the
    /// stream grows past `from_byte` or the collector seals, then answers
    /// whether data arrived. Event-driven: appends and seals notify.
    #[must_use]
    pub fn wait_for_growth(&self, from_byte: u64, timeout: std::time::Duration) -> bool {
        let deadline = std::time::Instant::now() + timeout;
        let mut state = recover(&self.inner);
        loop {
            if state.total > from_byte {
                return true;
            }
            if state.sealed {
                return false;
            }
            let remaining = deadline.saturating_duration_since(std::time::Instant::now());
            if remaining.is_zero() {
                return false;
            }
            let (guard, wait) = self
                .signal
                .wait_timeout(state, remaining)
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            state = guard;
            if wait.timed_out() && state.total <= from_byte {
                return false;
            }
        }
    }

    /// Seals and returns the final output (the dsh `finalize`).
    #[must_use]
    pub fn finalize(&self) -> CollectedOutput {
        self.seal();
        let state = recover(&self.inner);
        CollectedOutput {
            text: String::from_utf8_lossy(&state.chunks.concat()).into_owned(),
            truncated: state.dropped,
            spill_path: state.spill_file.clone(),
        }
    }
}

/// Six random hex characters for one spill file name.
fn hex6() -> String {
    uuid::Uuid::new_v4().simple().to_string()[..6].to_owned()
}

/// The ambient parent environment minus credential-shaped names and minus
/// all `FR_*` names — the canonical base every harness child starts from
/// (dsh `scrubbedParentEnv` under the FR_ ruling).
///
/// Both scrubs match case-insensitively.
#[must_use]
pub fn scrubbed_parent_env() -> HashMap<String, String> {
    let mut env = HashMap::new();
    for (key, value) in fr_config::process::vars() {
        let upper = key.to_uppercase();
        let sensitive = SENSITIVE_KEY_WORDS.iter().any(|word| upper.contains(word));
        if !sensitive && !upper.starts_with(FR_ENV_PREFIX) {
            env.insert(key, value);
        }
    }
    env
}

/// Builds a child environment: explicit caller entries override the
/// scrubbed parent base; `None` tombstones remove an ordinary ambient
/// entry (dsh `childEnv`).
#[must_use]
pub fn child_env<S: std::hash::BuildHasher>(
    extra: Option<&HashMap<String, Option<String>, S>>,
) -> HashMap<String, String> {
    let mut env: HashMap<String, String> = scrubbed_parent_env();
    if let Some(extra) = extra {
        for (key, value) in extra {
            match value {
                Some(value) => {
                    env.insert(key.clone(), value.clone());
                }
                None => {
                    env.remove(key);
                }
            }
        }
    }
    env
}

/// Validates the synchronous portion of one spawn request (the dsh
/// `validateSubprocessSpec` texts verbatim).
///
/// # Errors
///
/// The grace/argv validation, or a signal already aborted before spawn.
pub fn validate_spawn_spec(spec: &SpawnSpec, abort_reason: Option<String>) -> Result<(), String> {
    if !spec.grace_ms.is_finite() || spec.grace_ms <= 0.0 || spec.grace_ms > MAX_TIMER_DELAY_MS {
        return Err(format!(
            "subprocess graceMs must be a positive finite number no greater than {}",
            js_number(MAX_TIMER_DELAY_MS)
        ));
    }
    if let Some(reason) = abort_reason {
        return Err(format!("aborted before spawn: {reason}"));
    }
    match spec.argv.first() {
        Some(program) if !program.is_empty() => Ok(()),
        _ => Err("invalid argv: expected a non-empty program name at argv[0]".to_owned()),
    }
}

/// Sends `sig` to a detached POSIX process group; never fails (delivery
/// races process exit, so a missing pid is a no-op).
pub fn kill_group(pid: i32, sig: i32) {
    #[cfg(target_os = "linux")]
    {
        // SAFETY: a raw libc group-signal call with a validated pid; the
        // failure paths (ESRCH) are the no-op the contract asks for.
        let _ignored = unsafe { libc::kill(-pid, sig) };
    }
    #[cfg(not(target_os = "linux"))]
    {
        let _ = (pid, sig);
    }
}

/// The SIGKILL leg of the synchronous termination (the unix arm of the
/// compile-time dispatch; on Windows the taskkill arm always runs).
#[cfg(unix)]
fn terminate_group_now(group_pid: i32) {
    kill_group(group_pid, SIG_KILL);
}

/// The compile arm of the synchronous termination on Windows: the
/// `is_windows` runtime check always takes the taskkill arm there.
#[cfg(windows)]
fn terminate_group_now(_group_pid: i32) {
    let _ = _group_pid;
}

/// The ladder's single signal leg (the unix arm of the compile-time
/// dispatch).
#[cfg(unix)]
fn terminate_group(group_pid: i32, sig: i32) {
    kill_group(group_pid, sig);
}

/// The POSIX signal words the ladder sends (the libc vocabulary).
#[cfg(unix)]
const SIG_TERM: i32 = libc::SIGTERM;
/// The SIGKILL word (the libc vocabulary).
#[cfg(unix)]
const SIG_KILL: i32 = libc::SIGKILL;

/// The Windows signal-word stand-in values for the compile arm: the
/// `is_windows` runtime check always takes the taskkill arm there, so
/// the words never ride a real call.
#[cfg(windows)]
const SIG_TERM: i32 = 15;
/// The compile-arm SIGKILL word (never sent; see the module note).
#[cfg(windows)]
const SIG_KILL: i32 = 9;

/// The compile arm of the ladder on Windows: the `is_windows` runtime
/// check always takes the taskkill arm there.
#[cfg(windows)]
fn terminate_group(_group_pid: i32, _sig: i32) {
    let _ = (_group_pid, _sig);
}

/// Terminates one Windows process tree with `taskkill /PID <pid> /T /F`
/// (contained like POSIX group signalling).
fn taskkill_process_tree(pid: u32) {
    let _ignored = std::process::Command::new("taskkill")
        .args(["/PID", &pid.to_string(), "/T", "/F"])
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .status();
}

/// Fast process-group emptiness check: `kill(-pgid, 0)` returning `ESRCH`
/// proves the group has no members, avoiding a full `/proc` scan on the
/// normal clean-exit path. A successful probe still uses the `/proc` walk
/// to exclude zombie-only groups.
#[cfg(target_os = "linux")]
fn linux_group_is_empty(process_group_id: i32) -> bool {
    // SAFETY: `kill(-pgid, 0)` is a read-only group liveness probe with no
    // pointer arguments.
    let probe = unsafe { libc::kill(-process_group_id, 0) };
    if probe == 0 {
        return linux_group_has_live_members(process_group_id) == Some(false);
    }
    std::io::Error::last_os_error().raw_os_error() == Some(libc::ESRCH)
}

/// Whether any live process still belongs to the POSIX process group
/// (the dsh `/proc` member probe, Linux only).
///
/// Returns `None` when the process table cannot prove either outcome
/// (unreadable `/proc`, or no entry carries this group id), matching dsh's
/// `boolean | undefined`. Callers compare against `Some(false)`; treating
/// "unobservable" as "empty" is exactly what released the managed range
/// before its survivors were gone. `process_group_id` is the positive POSIX
/// group id (`/proc/<pid>/stat` field 5 is always positive).
#[cfg(target_os = "linux")]
#[must_use]
pub fn linux_group_has_live_members(process_group_id: i32) -> Option<bool> {
    let Ok(proc_dir) = std::fs::read_dir("/proc") else {
        return None;
    };
    let mut matched = false;
    for entry in proc_dir.flatten() {
        let name = entry.file_name();
        let Some(name) = name.to_str() else {
            continue;
        };
        if !name.bytes().all(|byte| byte.is_ascii_digit()) {
            continue;
        }
        let Ok(stat) = fr_fs_util::read_to_string_bounded(
            entry.path().join("stat"),
            fr_fs_util::CONFIG_LIMIT,
            "process inspection read",
        ) else {
            continue;
        };
        // pgrp is field 5; the comm field may contain spaces and parens,
        // so parse from after the last closing paren.
        let Some(rest) = stat.rsplit_once(')').map(|(_, rest)| rest) else {
            continue;
        };
        let fields: Vec<&str> = rest.split_whitespace().collect();
        // fields[0] = state (field 3), fields[2] = pgrp (field 5).
        let Some(pgrp) = fields.get(2).and_then(|value| value.parse::<i32>().ok()) else {
            continue;
        };
        if pgrp != process_group_id {
            continue;
        }
        matched = true;
        // A zombie or dead member still holds the group id but is not an
        // executing one (the dsh `/^[ZXx]$/` exclusion).
        if !matches!(fields.first(), Some(&("Z" | "X" | "x"))) {
            return Some(true);
        }
    }
    matched.then_some(false)
}

/// The settled exit facts of one spawn (guarded publication).
#[derive(Debug, Default)]
struct OutcomeSlot {
    outcome: Option<Outcome>,
    failed: Option<String>,
}

/// The live subprocess and its provider-managed process range (the
/// fallback-tier dsh `LocalSubprocessHandle`).
pub struct SubprocessHandle {
    pid: u32,
    state: Arc<HandleState>,
    collected: Option<(Arc<OutputCollector>, Arc<OutputCollector>)>,
    stdout_pipe: Mutex<Option<std::process::ChildStdout>>,
    stderr_pipe: Mutex<Option<std::process::ChildStderr>>,
}

/// The host-exit face of one managed range (the `atexit` registry's
/// target): the synchronous SIGKILL leg, with no timers and no awaits.
impl crate::host_exit::HostExitTarget for SubprocessHandle {
    fn terminate_for_host_exit(&self) {
        Self::terminate_for_host_exit(self);
    }
}

struct HandleState {
    /// The direct child's exit facts once settled.
    outcome: Mutex<OutcomeSlot>,
    /// Waiters wake on outcome publication.
    outcome_ready: Condvar,
    /// Termination ladder started (idempotent).
    termination_started: AtomicBool,
    /// The managed range confirmed empty.
    range_gone: AtomicBool,
    /// The recorded kill cause (the tool-call kill carrier; the first
    /// writer wins, so a racing settlement still reports the cause).
    kill_reason: Mutex<Option<String>>,
    /// POSIX group leader pid (`-pid` signalling; negative on Windows).
    group_pid: i32,
    grace_ms: f64,
    direct_settled: AtomicBool,
    is_windows: bool,
    /// The root pid (the group leader in the fallback tier).
    pid: u32,
    /// The spawned child's wait thread.
    waiter: Mutex<Option<std::thread::JoinHandle<()>>>,
    /// The streamed stdin writer, when the spawn asked for one; dropping it
    /// sends EOF, and the termination ladder drops it before signalling.
    stream_stdin: Mutex<Option<std::process::ChildStdin>>,
}

impl std::fmt::Debug for SubprocessHandle {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SubprocessHandle")
            .field("pid", &self.pid)
            .finish_non_exhaustive()
    }
}

impl SubprocessHandle {
    /// The collected stdout reader, when stdout was a collect disposition.
    #[must_use]
    pub fn stdout_collector(&self) -> Option<&Arc<OutputCollector>> {
        self.collected.as_ref().map(|(stdout, _)| stdout)
    }

    /// The collected stderr reader, when stderr was a collect disposition.
    #[must_use]
    pub fn stderr_collector(&self) -> Option<&Arc<OutputCollector>> {
        self.collected.as_ref().map(|(_, stderr)| stderr)
    }

    /// Takes the raw stdout pipe when stdout used the stream disposition.
    pub fn take_stdout_pipe(&self) -> Option<std::process::ChildStdout> {
        self.stdout_pipe
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .take()
    }

    /// Takes the raw stderr pipe when stderr used the stream disposition.
    pub fn take_stderr_pipe(&self) -> Option<std::process::ChildStderr> {
        self.stderr_pipe
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .take()
    }

    /// Records the kill cause before the termination starts (the
    /// tool-call kill carrier; the first writer wins so a racing
    /// settlement still reports the cause).
    pub fn record_kill_reason(&self, reason: &str) {
        let mut slot = recover(&self.state.kill_reason);
        if slot.is_none() {
            *slot = Some(reason.to_owned());
        }
    }

    /// The recorded kill cause, when the tool-call carrier killed this
    /// process.
    #[must_use]
    pub fn kill_reason(&self) -> Option<String> {
        recover(&self.state.kill_reason).clone()
    }

    /// Writes one UTF-8 chunk to the streamed stdin pipe and flushes it
    /// (the dsh `child.stdin.write`).
    ///
    /// # Errors
    ///
    /// Returns a text when the spawn did not request a streamed stdin, when
    /// the pipe was closed, or when the child stopped reading (EPIPE).
    pub fn write_stdin(&self, data: &[u8]) -> Result<(), String> {
        let mut slot = recover(&self.state.stream_stdin);
        let Some(stdin) = slot.as_mut() else {
            return Err("subprocess handle has no streamed stdin".to_owned());
        };
        let written = stdin.write_all(data).and_then(|()| stdin.flush());
        drop(slot);
        written.map_err(|error| format!("subprocess stdin write failed: {error}"))
    }

    /// Closes the streamed stdin pipe (EOF) without terminating the child;
    /// a handle without one is a no-op (the dsh `child.stdin?.end()`).
    pub fn close_stdin(&self) {
        let taken = recover(&self.state.stream_stdin).take();
        drop(taken);
    }

    /// Begins the provider's termination procedure on the managed range:
    /// TERM, then a KILL escalation after `graceMs` (Windows terminates
    /// the tree immediately). Idempotent.
    ///
    /// # Panics
    ///
    /// Never in practice: the ladder thread's builder only fails on OS
    /// resource exhaustion, which the plugin contract treats as
    /// unreachable (the dsh thread-spawn expectation).
    pub fn terminate(&self) {
        if self.state.range_gone.load(Ordering::Acquire)
            || self.state.termination_started.swap(true, Ordering::AcqRel)
        {
            return;
        }
        let state = Arc::clone(&self.state);
        std::thread::Builder::new()
            .name("fr-shell-range-kill".to_owned())
            .spawn(move || run_termination_ladder(&state))
            .expect("spawning the termination ladder never fails under the plugin contract");
    }

    /// Synchronous force-termination of the current tree without timers
    /// (the host-exit path).
    pub fn terminate_for_host_exit(&self) {
        if self.state.is_windows {
            taskkill_process_tree(self.pid);
        } else {
            terminate_group_now(self.state.group_pid);
        }
    }

    /// The managed range's process group id (the host-exit registry key).
    #[must_use]
    pub fn group_pid_for_test(&self) -> i32 {
        self.state.group_pid
    }

    /// Whether the managed range still holds a live member.
    #[must_use]
    fn range_alive(&self) -> bool {
        if self.state.range_gone.load(Ordering::Acquire) {
            return false;
        }
        if self.state.is_windows {
            let slot = recover(&self.state.outcome);
            return slot.outcome.is_none() && slot.failed.is_none();
        }
        self.posix_range_alive()
    }

    /// The POSIX liveness probe (the unix arm of the compile-time
    /// dispatch).
    /// The compile arm on Windows: the `is_windows` runtime check
    /// always returns through the taskkill arm above.
    #[cfg(windows)]
    fn posix_range_alive(&self) -> bool {
        let _ = self;
        false
    }

    #[cfg(unix)]
    fn posix_range_alive(&self) -> bool {
        // SAFETY: a raw group liveness probe (`kill(-pid, 0)`) with the
        // group pid recorded at spawn; the negative pid is what makes the
        // probe ask about the whole managed range (the dsh
        // `process.kill(-pid, 0)`), not just the direct child.
        let probe = unsafe { libc::kill(-self.state.group_pid, 0) };
        if probe != 0 {
            // Only ESRCH proves the range empty. Any other errno (EPERM
            // and friends) keeps the range reported alive, so a transient
            // failure cannot make survivors look reaped (the dsh
            // `ESRCH`-only split).
            if std::io::Error::last_os_error().raw_os_error() != Some(libc::ESRCH) {
                return true;
            }
            // The direct child is reaped, but the wait thread still owes
            // the bounded pipe drain and the exit-fact publication: the
            // range is only empty once those facts are on the slot
            // (the dsh waitForExit contract — a released caller finds
            // the outcome already there).
            let slot = recover(&self.state.outcome);
            return slot.outcome.is_none() && slot.failed.is_none();
        }
        if self.state.direct_settled.load(Ordering::Acquire)
            && linux_group_has_live_members(self.state.group_pid) == Some(false)
        {
            return false;
        }
        true
    }

    /// Waits until the managed range is empty (the dsh `waitForExit`
    /// 15 ms poll cadence; the deadline bounds the wait).
    #[must_use]
    pub fn wait_for_exit(&self, deadline: Option<Instant>) -> bool {
        loop {
            if !self.range_alive() {
                // The range is observed empty: drop the host-exit
                // registration so the registry neither pins this handle nor
                // lets a later spawn reuse the group id.
                crate::host_exit::retire(self.state.group_pid);
                return true;
            }
            if let Some(deadline) = deadline
                && Instant::now() >= deadline
            {
                return false;
            }
            let _outcome = fr_timeout::WaitToken::new().wait_for(Duration::from_millis(15));
        }
    }

    /// The settled exit facts without blocking (the wire wait face's
    /// non-blocking read once the range confirmed empty).
    #[must_use]
    pub fn settled_outcome(&self) -> Option<Outcome> {
        recover(&self.state.outcome).outcome.clone()
    }

    /// Blocks until the spawned command's exit facts settle (the direct
    /// child, not the whole range).
    ///
    /// # Errors
    ///
    /// The spawn failure (the dsh `done` rejection).
    pub fn done(&self) -> Result<Outcome, String> {
        let mut slot = recover(&self.state.outcome);
        loop {
            if let Some(outcome) = slot.outcome.clone() {
                return Ok(outcome);
            }
            if let Some(failure) = slot.failed.clone() {
                return Err(failure);
            }
            slot = self
                .state
                .outcome_ready
                .wait(slot)
                .unwrap_or_else(std::sync::PoisonError::into_inner);
        }
    }

    /// Seals both collectors (reads after exit never point at a
    /// still-open file).
    pub fn seal_collectors(&self) {
        if let Some((stdout, stderr)) = &self.collected {
            stdout.seal();
            stderr.seal();
        }
    }
}

/// The TERM→KILL ladder against one range (the dsh
/// `terminateWithReason` shape; the shared timer clears when the range
/// exit is observed).
fn run_termination_ladder(state: &Arc<HandleState>) {
    if state.range_gone.load(Ordering::Acquire) {
        return;
    }
    // The cooperative EOF leg first: a child that exits on stdin closure
    // never needs the signals below (the dsh dispose ladder ordering).
    let stdin = recover(&state.stream_stdin).take();
    drop(stdin);
    if state.is_windows {
        taskkill_process_tree(state.pid);
    } else {
        terminate_group(state.group_pid, SIG_TERM);
    }
    let grace = Duration::from_millis(crate::jobs_local::ms_u64(state.grace_ms));
    let deadline = Instant::now() + grace;
    while Instant::now() < deadline && !state.range_gone.load(Ordering::Acquire) {
        let _outcome = fr_timeout::WaitToken::new().wait_for(Duration::from_millis(15));
    }
    if state.range_gone.load(Ordering::Acquire) {
        return;
    }
    if state.is_windows {
        taskkill_process_tree(state.pid);
    } else {
        terminate_group(state.group_pid, SIG_KILL);
    }
}

/// Maps a raw Unix signal number to the Node signal name vocabulary.
#[cfg(unix)]
#[must_use]
pub fn signal_name(signal: i32) -> String {
    match signal {
        1 => "SIGHUP".to_owned(),
        2 => "SIGINT".to_owned(),
        3 => "SIGQUIT".to_owned(),
        4 => "SIGILL".to_owned(),
        5 => "SIGTRAP".to_owned(),
        6 => "SIGABRT".to_owned(),
        7 => "SIGBUS".to_owned(),
        8 => "SIGFPE".to_owned(),
        9 => "SIGKILL".to_owned(),
        10 => "SIGUSR1".to_owned(),
        11 => "SIGSEGV".to_owned(),
        12 => "SIGUSR2".to_owned(),
        13 => "SIGPIPE".to_owned(),
        14 => "SIGALRM".to_owned(),
        15 => "SIGTERM".to_owned(),
        16 => "SIGSTKFLT".to_owned(),
        17 => "SIGCHLD".to_owned(),
        18 => "SIGCONT".to_owned(),
        19 => "SIGSTOP".to_owned(),
        20 => "SIGTSTP".to_owned(),
        21 => "SIGTTIN".to_owned(),
        22 => "SIGTTOU".to_owned(),
        23 => "SIGURG".to_owned(),
        24 => "SIGXCPU".to_owned(),
        25 => "SIGXFSZ".to_owned(),
        26 => "SIGVTALRM".to_owned(),
        27 => "SIGPROF".to_owned(),
        28 => "SIGWINCH".to_owned(),
        29 => "SIGIO".to_owned(),
        30 => "SIGPWR".to_owned(),
        31 => "SIGSYS".to_owned(),
        other => other.to_string(),
    }
}

/// The containment tier selected for one launch (Q16a-2A; the scope and
/// Job arms join this selector within the slice).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ContainmentTier {
    /// The detached process group with a TERM→KILL ladder (the dsh
    /// `fallbackOwner`).
    ProcessGroup,
}

/// Selects the containment tier for one launch (the dsh
/// `selectContainmentMode` position; the Linux scope probe and the
/// Windows Job probe land with their arms).
#[must_use]
pub const fn select_containment_tier() -> ContainmentTier {
    ContainmentTier::ProcessGroup
}

/// Builds the detached launch command for one spawn spec: the scrubbed
/// environment, the per-stream stdio dispositions, and (POSIX) the own
/// process group.
fn prepare_command(spec: &SpawnSpec) -> std::process::Command {
    let program = spec.argv[0].clone();
    let mut command = std::process::Command::new(&program);
    command
        .args(&spec.argv[1..])
        .current_dir(&spec.cwd)
        .env_clear();
    for (key, value) in child_env(spec.env.as_ref()) {
        command.env(key, value);
    }
    #[cfg(unix)]
    command.process_group(0);
    match &spec.stdio.stdin {
        StdinMode::Ignore => {
            command.stdin(std::process::Stdio::null());
        }
        StdinMode::Data(_) | StdinMode::Stream => {
            command.stdin(std::process::Stdio::piped());
        }
    }
    match &spec.stdio.stdout {
        OutputMode::Inherit => {
            command.stdout(std::process::Stdio::inherit());
        }
        OutputMode::Collect(_) | OutputMode::Pipe => {
            command.stdout(std::process::Stdio::piped());
        }
    }
    match &spec.stdio.stderr {
        OutputMode::Inherit => {
            command.stderr(std::process::Stdio::inherit());
        }
        OutputMode::Collect(_) | OutputMode::Pipe => {
            command.stderr(std::process::Stdio::piped());
        }
    }
    command
}

/// The group-leader pid cast with its platform reason (attributes
/// cannot ride expressions).
#[expect(
    clippy::cast_possible_wrap,
    reason = "the group leader pid fits i32 on every kernel that hands out pids"
)]
const fn group_pid_of(pid: u32) -> i32 {
    pid as i32
}

/// Spawns one collector drain thread over a piped stream (the dsh
/// collector wiring; the heap buffer keeps the stack small).
fn spawn_collector<R: std::io::Read + Send + 'static>(
    label: &'static str,
    thread_name: &str,
    max_bytes: u64,
    spill: Option<SpillCap>,
    mut stream: R,
) -> Arc<OutputCollector> {
    let collector = Arc::new(OutputCollector::new(max_bytes, label, spill));
    let sink = Arc::clone(&collector);
    std::thread::Builder::new()
        .name(thread_name.to_owned())
        .spawn(move || {
            let mut buffer = vec![0_u8; 65_536];
            loop {
                match stream.read(&mut buffer) {
                    Ok(0) | Err(_) => break,
                    Ok(read) => sink.push(&buffer[..read]),
                }
            }
        })
        .expect("spawning a collector thread never fails under the plugin contract");
    collector
}

/// Spawns one fully-specified subprocess in the selected containment tier
/// and binds the common lifecycle.
///
/// # Errors
///
/// The synchronous validation texts, or the spawn failure itself.
pub fn spawn(spec: &SpawnSpec, abort_reason: Option<String>) -> Result<SubprocessHandle, String> {
    spawn_detailed(spec, abort_reason).map_err(|failure| failure.to_string())
}

/// The spawn-step failure (dsh's rejection-value split).
///
/// A validation refusal is a plain text, while the OS spawn error keeps
/// its typed shape so the sandbox executor can attribute it to the
/// confinement runner (dsh `isRunnerSpawnFailure` reads
/// `error.path`/`syscall`).
#[derive(Debug)]
pub enum SpawnFailure {
    /// The synchronous validation texts, or the pre-spawn abort refusal.
    Invalid(String),
    /// The OS refused to start the program.
    Io(std::io::Error),
}

impl std::fmt::Display for SpawnFailure {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Invalid(text) => f.write_str(text),
            Self::Io(error) => write!(f, "{error}"),
        }
    }
}

/// Spawns one fully-specified subprocess, preserving the spawn-step error
/// kind for the executor's runner-failure attribution.
///
/// # Errors
///
/// The synchronous validation texts, or the OS spawn error itself.
pub fn spawn_detailed(
    spec: &SpawnSpec,
    abort_reason: Option<String>,
) -> Result<SubprocessHandle, SpawnFailure> {
    validate_spawn_spec(spec, abort_reason).map_err(SpawnFailure::Invalid)?;
    let tier = select_containment_tier();
    debug_assert_eq!(tier, ContainmentTier::ProcessGroup);
    let mut child = prepare_command(spec).spawn().map_err(SpawnFailure::Io)?;
    let pid = child.id();
    let drained = drain_stdin_and_wire_collectors(spec, &mut child);
    let collected = drained.collected;
    let state = Arc::new(new_handle_state(pid, spec.grace_ms));
    // The host-exit registration: the process-exit handler SIGKILLs this
    // range if the graceful teardown outlives the shutdown grace (the dsh
    // `process 'exit'` listener). The wait thread retires it once the range
    // is observed gone.
    let registered: Arc<dyn crate::host_exit::HostExitTarget> = Arc::new(SubprocessHandle {
        pid,
        state: Arc::clone(&state),
        collected: collected.clone(),
        stdout_pipe: Mutex::new(None),
        stderr_pipe: Mutex::new(None),
    });
    crate::host_exit::register(group_pid_of(pid), Arc::clone(&registered));
    if matches!(spec.stdio.stdin, StdinMode::Stream) {
        *recover(&state.stream_stdin) = child.stdin.take();
    }

    // The direct-outcome thread: waits the child, then the bounded pipe
    // drain (the dsh `pipeDrainTimer`), then publishes the outcome.
    let waiter = spawn_waiter(&state, child, collected.clone(), Arc::clone(&registered));
    if let Some(waiter) = waiter {
        *recover(&state.waiter) = Some(waiter);
    }

    Ok(SubprocessHandle {
        pid,
        state,
        collected,
        stdout_pipe: Mutex::new(drained.stdout_pipe),
        stderr_pipe: Mutex::new(drained.stderr_pipe),
    })
}

/// Writes the batch stdin (best-effort, EPIPE contained) and spawns the
/// two collector drain threads for collect-mode streams.
struct DrainedStreams {
    collected: Option<(Arc<OutputCollector>, Arc<OutputCollector>)>,
    stdout_pipe: Option<std::process::ChildStdout>,
    stderr_pipe: Option<std::process::ChildStderr>,
}

fn drain_stdin_and_wire_collectors(
    spec: &SpawnSpec,
    child: &mut std::process::Child,
) -> DrainedStreams {
    // Batch stdin is written and closed up front; write errors (EPIPE)
    // are best-effort. The take happens only in the Data arm: a tuple
    // pattern would evaluate `child.stdin.take()` for every disposition
    // and drop the pipe a streamed spawn still needs.
    if let StdinMode::Data(data) = &spec.stdio.stdin
        && let Some(mut stdin) = child.stdin.take()
    {
        let _ignored = stdin.write_all(data.as_bytes());
        drop(stdin);
    }

    // Reader threads push stream bytes into the collectors; the two
    // sides share one drain helper.
    let stdout_pipe = child.stdout.take();
    let (stdout_collector, stdout_stream) = match (&spec.stdio.stdout, stdout_pipe) {
        (OutputMode::Collect(collect), Some(stream)) => (
            Some(spawn_collector(
                "stdout",
                "fr-shell-collect-stdout",
                collect.max_bytes,
                collect.spill.clone(),
                stream,
            )),
            None,
        ),
        (OutputMode::Pipe, Some(stream)) => (None, Some(stream)),
        _ => (None, None),
    };
    let stderr_pipe = child.stderr.take();
    let (stderr_collector, stderr_stream) = match (&spec.stdio.stderr, stderr_pipe) {
        (OutputMode::Collect(collect), Some(stream)) => (
            Some(spawn_collector(
                "stderr",
                "fr-shell-collect-stderr",
                collect.max_bytes,
                collect.spill.clone(),
                stream,
            )),
            None,
        ),
        (OutputMode::Pipe, Some(stream)) => (None, Some(stream)),
        _ => (None, None),
    };
    let collected = match (stdout_collector, stderr_collector) {
        (Some(stdout), Some(stderr)) => Some((stdout, stderr)),
        (Some(stdout), None) => Some((stdout, Arc::new(OutputCollector::new(1, "stderr", None)))),
        (None, Some(stderr)) => Some((Arc::new(OutputCollector::new(1, "stdout", None)), stderr)),
        (None, None) => None,
    };
    DrainedStreams {
        collected,
        stdout_pipe: stdout_stream,
        stderr_pipe: stderr_stream,
    }
}

/// The shared per-handle state for one launch.
fn new_handle_state(pid: u32, grace_ms: f64) -> HandleState {
    let is_windows = cfg!(windows);
    HandleState {
        outcome: Mutex::new(OutcomeSlot::default()),
        outcome_ready: Condvar::new(),
        termination_started: AtomicBool::new(false),
        range_gone: AtomicBool::new(false),
        kill_reason: Mutex::new(None),
        group_pid: if is_windows { -1 } else { group_pid_of(pid) },
        grace_ms,
        direct_settled: AtomicBool::new(false),
        is_windows,
        pid,
        waiter: Mutex::new(None),
        stream_stdin: Mutex::new(None),
    }
}

/// Spawns the direct-outcome thread: waits the child, then the bounded
/// pipe drain (the dsh `pipeDrainTimer`), then publishes the outcome.
/// Projects the waited status onto the outcome (the unix arm keeps the
/// signal projection; the Windows arm reads the exit code — taskkill
/// settles as an exit code there, matching the dsh note that a
/// force-kill settles as an exit code without a signal marker).
#[cfg(unix)]
fn settle_status(status: std::process::ExitStatus) -> Outcome {
    status.signal().map_or_else(
        || Outcome {
            exit_code: status.code(),
            signal: None,
        },
        |signal| Outcome {
            exit_code: None,
            signal: Some(signal_name(signal)),
        },
    )
}

/// The Windows arm of the status projection.
#[cfg(windows)]
fn settle_status(status: std::process::ExitStatus) -> Outcome {
    Outcome {
        exit_code: status.code(),
        signal: None,
    }
}

fn spawn_waiter(
    state: &Arc<HandleState>,
    mut child: std::process::Child,
    collected: Option<(Arc<OutputCollector>, Arc<OutputCollector>)>,
    registered: Arc<dyn crate::host_exit::HostExitTarget>,
) -> Option<std::thread::JoinHandle<()>> {
    let wait_state = Arc::clone(state);
    std::thread::Builder::new()
        .name("fr-shell-child-wait".to_owned())
        .spawn(move || {
            let outcome = match child.wait() {
                Ok(status) => settle_status(status),
                Err(error) => {
                    let mut slot = recover(&wait_state.outcome);
                    slot.failed = Some(error.to_string());
                    drop(slot);
                    wait_state.outcome_ready.notify_all();
                    return;
                }
            };
            // Bounded pipe drain: give the collectors the grace period to
            // finish reading, then seal (the dsh drain boundary).
            let deadline = Instant::now()
                + Duration::from_millis(crate::jobs_local::ms_u64(wait_state.grace_ms));
            if let Some((stdout, stderr)) = &collected {
                while Instant::now() < deadline {
                    let stdout_done = reader_idle(stdout);
                    let stderr_done = reader_idle(stderr);
                    if stdout_done && stderr_done {
                        break;
                    }
                    let _outcome = fr_timeout::WaitToken::new().wait_for(Duration::from_millis(5));
                }
                stdout.seal();
                stderr.seal();
            }
            // Publish the exit facts BEFORE the liveness observations:
            // a caller the range probe releases must find the outcome
            // already on the slot (the dsh waitForExit contract).
            let mut slot = recover(&wait_state.outcome);
            slot.outcome = Some(outcome);
            drop(slot);
            wait_state.outcome_ready.notify_all();
            wait_state.direct_settled.store(true, Ordering::Release);
            // Observe the range exit once the direct child settled: an
            // empty POSIX group ends the managed range (the dsh
            // shared-timer-clears-on-exit judgment); the Windows tier
            // keeps the outcome-slot liveness check.
            #[cfg(target_os = "linux")]
            if linux_group_is_empty(wait_state.group_pid) {
                wait_state.range_gone.store(true, Ordering::Release);
            }
            // The range is gone: drop the host-exit registration so the
            // registry neither pins this handle nor lets a later spawn reuse
            // the group id. The observation can also land later through
            // `wait_for_exit` (the survivor case), which retires then.
            if wait_state.range_gone.load(Ordering::Acquire) {
                // `registered` keeps this handle alive for the exit handler
                // until the range is observed gone; dropping the entry here
                // releases that reference.
                let _held = &registered;
                crate::host_exit::retire(wait_state.group_pid);
            }
        })
        .expect("spawning the child wait thread never fails under the plugin contract")
        .into()
}

/// Whether one collector's reader thread finished (the tail stopped
/// growing across a poll window).
fn reader_idle(collector: &Arc<OutputCollector>) -> bool {
    let first = collector.read_from(0).next_offset;
    let _outcome = fr_timeout::WaitToken::new().wait_for(Duration::from_millis(5));
    collector.read_from(0).next_offset == first
}

/// Resolves a bare PATH name or an absolute path to an executable (the
/// dsh `resolveExecutable` texts verbatim).
///
/// # Errors
///
/// The four refusal texts: the empty name, a relative path with a
/// separator, an absolute miss, and a bare PATH miss.
pub fn resolve_executable(command: &str) -> Result<String, String> {
    if command.is_empty() {
        return Err("subprocess-local: executable must be non-empty".to_owned());
    }
    let path = std::path::Path::new(command);
    let absolute = path.is_absolute();
    if !absolute && command.contains('/') {
        return Err(format!(
            "subprocess-local: command \"{command}\" is a relative path; use an absolute path or a bare PATH name"
        ));
    }
    if absolute {
        if is_executable_file(path) {
            return Ok(command.to_owned());
        }
        return Err(format!(
            "subprocess-local: command \"{command}\" is not an executable file"
        ));
    }
    if let Some(search_path) = fr_config::process::var_os("PATH") {
        for directory in std::env::split_paths(&search_path) {
            let candidate = directory.join(command);
            if is_executable_file(&candidate) {
                return Ok(candidate.to_string_lossy().into_owned());
            }
        }
    }
    Err(format!(
        "subprocess-local: command \"{command}\" was not found on PATH"
    ))
}

/// Whether the path is a file its permission bits let this process
/// execute (the dsh `X_OK` texts verbatim; the Unix permission-bit
/// spelling).
#[cfg(unix)]
fn is_executable_file(path: &std::path::Path) -> bool {
    std::fs::metadata(path)
        .is_ok_and(|metadata| metadata.is_file() && metadata.permissions().mode() & 0o111 != 0)
}

/// Whether the path is an existing file (the Windows spelling: CreateProcess
/// checks ACLs at spawn time, so existence is the only cheap probe).
#[cfg(not(unix))]
fn is_executable_file(path: &std::path::Path) -> bool {
    std::fs::metadata(path).is_ok_and(|metadata| metadata.is_file())
}
