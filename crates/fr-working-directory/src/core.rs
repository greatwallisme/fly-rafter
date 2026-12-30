// Rust guideline compliant 2026-11-05
//! The session working directories (dsh `working-directory` 1:1; PRD
//! decision 47-3A: an independent plugin owning the committed directory
//! and its model-visible changes).
//!
//! The full arm: per-session serialized `ensure`/`set`, the committed
//! change records with their model notices, and the runtime-context
//! text.
//!
//! The directory legs ride the [`DirectoryLeg`] seam (the dsh
//! `ctx.fs.resolve/stat/processPath` isomorph; the plugin shell
//! implements it over the `'fs'` service); the durable changes ride the
//! `'session-persistence'` faces; the notices ride the `'agent'` inject
//! face.
//!
//! The committed-directory read keeps a per-session watermark rather
//! than asking the projections relay: this plugin registers its
//! projection as a fold unit, and a `state-of` read with no cell yet
//! relays the fold back into this same activation — a same-thread
//! re-entry the kernel answers with `STATUS_REENTRANCY`. The owner
//! therefore folds the log tail past its own watermark, which is the
//! dsh `stateOf` cost without the cycle. Entries live exactly as long
//! as their session: the `session/disposed` edge drops them.

use std::collections::HashMap;
use std::sync::Arc;
use std::sync::Mutex;

use serde_json::Value;

use crate::wire::{ExecutionHost, ROOT_CHANGE_EVENT};

/// The projection key (dsh `workingDirectory`).
pub const PROJECTION_KEY: &str = "workingDirectory";

/// Method selector: the `workingDirectory` projection's wire view
/// (`{state}` → `{value}`; dsh `view: state => state`).
pub const METHOD_VIEW: u32 = fr_wire::services::working_directory::METHOD_VIEW;
/// The projection format version (dsh `stateVersion: 1`).
pub const STATE_VERSION: u64 = 1;

/// The session-log seam: cold-reads one session's header plus the
/// event window the self-read folds, and appends the durable change
/// record.
pub trait SessionLog: Send + Sync {
    /// Reads one session's header plus the events from index `from`
    /// onward (the dsh `read` reply shape: header + inherited prefix +
    /// events).
    ///
    /// `from` indexes the stored event list, so a caller that already
    /// folded a prefix asks only for the tail.
    ///
    /// # Errors
    ///
    /// The persistence refusal.
    fn read_from(&self, id: &str, from: u64) -> Result<ColdLog, String>;

    /// Appends the durable change record (`workspace-root/change`).
    ///
    /// # Errors
    ///
    /// The persistence refusal.
    fn append(&self, id: &str, cwd: &str) -> Result<(), String>;

    /// Appends a durable change record carrying an optional execution host.
    ///
    /// # Errors
    ///
    /// The persistence refusal.
    fn append_host(&self, id: &str, cwd: &str, host: Option<&ExecutionHost>) -> Result<(), String> {
        let _ = host;
        self.append(id, cwd)
    }
}

/// The agent-inject seam (the dsh `agent.inject(notice)`): queues one
/// message into the agent's step queue.
pub trait AgentInject: Send + Sync {
    /// Queues the notice message.
    ///
    /// # Errors
    ///
    /// The transport refusal.
    fn inject(&self, agent: &str, message: &Value) -> Result<(), String>;
}

/// The caller-signal probe for callers whose cancellation carrier is a
/// tool execution token (the fr cross-plugin carrier).
pub trait AbortProbe: Send + Sync {
    /// Reports whether the tool execution token has been aborted.
    ///
    /// # Errors
    ///
    /// The probe transport or reply-shape refusal.
    fn is_aborted(&self, token: u64) -> Result<bool, String>;
}

/// The tokenless probe: ordinary `ensure`/`set` callers have no token.
#[derive(Debug)]
struct NoAbortProbe;

impl AbortProbe for NoAbortProbe {
    fn is_aborted(&self, _token: u64) -> Result<bool, String> {
        Ok(false)
    }
}

/// The `working-directory/access` waterfall seam (dsh
/// `ctx.waterfall('working-directory/access', ...)`).
pub trait AccessSeam: Send + Sync {
    /// Runs the access waterfall with one request; a listener refusal
    /// fails the access.
    ///
    /// # Errors
    ///
    /// The listener refusal or transport failure.
    fn check(&self, request: &Value) -> Result<(), String>;
}

/// The host field of one access request (omitted, local, or a host).
#[derive(Debug, Clone, Copy)]
enum AccessHost<'a> {
    Omitted,
    Local,
    Exec(&'a ExecutionHost),
}

/// The no-listener access seam (always allows; tests drive the fake).
#[derive(Debug)]
struct NoAccess;

impl AccessSeam for NoAccess {
    fn check(&self, _request: &Value) -> Result<(), String> {
        Ok(())
    }
}

/// The directory seam (the dsh `ctx.fs.resolve`/`stat`/`processPath`
/// isomorph).
///
/// The target token is opaque: the producer of [`Self`] defines its
/// spelling (the wire carrier carries the fs target JSON; tests carry
/// plain paths).
pub trait DirectoryLeg: Send + Sync {
    /// Resolves `path` against `cwd` into the opaque target token
    /// (pure path algebra; existence is [`Self::stat_is_directory`]'s
    /// question).
    ///
    /// # Errors
    ///
    /// The resolution refusal message.
    fn resolve(&self, path: &str, cwd: Option<&str>) -> Result<String, String>;

    /// Inspects the target: `Some(true)` when it exists and is a
    /// directory, `Some(false)` when it exists as something else, and
    /// `None` when it is missing.
    ///
    /// # Errors
    ///
    /// The inspection failure message.
    fn stat_is_directory(&self, target: &str) -> Result<Option<bool>, String>;

    /// Spells the canonical absolute path a subprocess in this
    /// execution world can open (the dsh `processPath`).
    fn process_path(&self, target: &str) -> String;
}

/// The production directory leg: the dsh `resolveLocalTarget` algebra
/// over the local filesystem.
///
/// A behavior-faithful port of the fr-tools-builtin `fsio` module
/// (which itself ports dsh `localTarget.ts`). The leg is deliberately
/// NOT the wire carrier: this plugin's handlers run inside the
/// provider activation's call chain (the tool bodies ensure this
/// service), and requiring the `'fs'` service back into that same
/// activation would either re-enter its thread guard (the dougong
/// fail-closed refusal) or wait on its held instance lock (a
/// cross-thread deadlock) — the dsh twin is in-process, so no
/// boundary exists there. The token is the plain absolute target
/// path (this leg is the token's only consumer).
#[derive(Debug, Default)]
pub struct LocalDirectoryLeg;

impl LocalDirectoryLeg {
    /// The resolved target for one (cwd, path) pair (the dsh
    /// `resolveLocalTarget`).
    fn resolve_target(cwd: &str, path: &str) -> Result<String, String> {
        if path.trim().is_empty() {
            return Err("file_path must be a non-empty string".to_owned());
        }
        let display = local_display_path(cwd, path);
        match std::fs::canonicalize(&display) {
            Ok(real) => Ok(path_to_string(&real)),
            Err(error) => {
                if error.kind() == std::io::ErrorKind::NotADirectory {
                    return Err(format!(
                        "cannot resolve \"{display}\": a parent path segment is not a directory"
                    ));
                }
                if error.kind() != std::io::ErrorKind::NotFound {
                    return Err(error.to_string());
                }
                // Missing target: canonicalize the nearest existing
                // ancestor and re-append the missing suffix (identity
                // across symlinked ancestors, dsh resolveLocalTarget).
                let mut missing: Vec<String> = vec![basename_of(&display)];
                let mut ancestor = dirname_of(&display);
                loop {
                    match std::fs::canonicalize(&ancestor) {
                        Ok(real_ancestor) => {
                            let real = path_to_string(&real_ancestor);
                            if missing.iter().any(|part| part == "..") {
                                return Err(format!(
                                    "cannot resolve \"{display}\": parent traversal crosses a missing directory"
                                ));
                            }
                            let mut key = real;
                            for part in &missing {
                                if !key.ends_with('/') {
                                    key.push('/');
                                }
                                key.push_str(part);
                            }
                            return Ok(key);
                        }
                        Err(error) => {
                            if error.kind() == std::io::ErrorKind::NotADirectory {
                                return Err(format!(
                                    "cannot resolve \"{display}\": a parent path segment is not a directory"
                                ));
                            }
                            if error.kind() != std::io::ErrorKind::NotFound {
                                return Err(error.to_string());
                            }
                            missing.insert(0, basename_of(&ancestor));
                            ancestor = dirname_of(&ancestor);
                        }
                    }
                }
            }
        }
    }
}

impl DirectoryLeg for LocalDirectoryLeg {
    fn resolve(&self, path: &str, cwd: Option<&str>) -> Result<String, String> {
        // The domain resolves absolute spellings against themselves
        // (the ensure/recovery arms); a missing cwd with a relative
        // spelling has no anchor and refuses.
        let anchor = cwd.unwrap_or("/");
        Self::resolve_target(anchor, path)
    }

    fn stat_is_directory(&self, target: &str) -> Result<Option<bool>, String> {
        match std::fs::metadata(target) {
            Ok(metadata) => Ok(Some(metadata.is_dir())),
            Err(error)
                if matches!(
                    error.kind(),
                    std::io::ErrorKind::NotFound | std::io::ErrorKind::NotADirectory
                ) =>
            {
                Ok(None)
            }
            Err(error) => Err(error.to_string()),
        }
    }

    fn process_path(&self, target: &str) -> String {
        std::fs::canonicalize(target)
            .map_or_else(|_| target.to_owned(), |path| path_to_string(&path))
    }
}

/// Whether `character` separates path components in this execution
/// world (Node `path` semantics: POSIX accepts `/` alone, so a backslash
/// is an ordinary name byte; Windows accepts both).
const fn is_separator(character: char) -> bool {
    character == '/' || (cfg!(windows) && character == '\\')
}

/// Lexically resolve `path` against `cwd` (the Node `path.resolve`
/// spelling: collapse `.` and inner `..` without touching the
/// filesystem; a leading `..` at the root has nothing to pop and is
/// kept, matching Node).
#[must_use]
fn lexical_resolve(cwd: &str, path: &str) -> String {
    let joined = if std::path::Path::new(path).is_absolute() {
        path.to_owned()
    } else {
        let mut base = cwd.to_owned();
        while base.chars().next_back().is_some_and(is_separator) {
            base.pop();
        }
        format!("{base}/{path}")
    };
    let mut parts: Vec<&str> = Vec::new();
    for component in joined.split(is_separator).filter(|part| !part.is_empty()) {
        match component {
            "." => {}
            ".." => {
                if parts.last().is_some_and(|last| *last != "..") {
                    parts.pop();
                } else {
                    parts.push(component);
                }
            }
            other => parts.push(other),
        }
    }
    let mut out = String::new();
    if joined.starts_with('/') {
        out.push('/');
    }
    out.push_str(&parts.join("/"));
    if out.is_empty() {
        out.push('.');
    }
    out
}

/// Whether the raw spelling carries a `..` segment (the dsh
/// `hasParentSegment`; the display spelling keeps the physical
/// traversal on the unix arm).
fn has_parent_segment(raw: &str) -> bool {
    raw.split(is_separator).any(|segment| segment == "..")
}

/// The POSIX arm of the display spelling: a raw spelling with a `..`
/// segment keeps its physical traversal; a clean spelling lexically
/// resolves (the dsh `localDisplayPath`).
#[cfg(unix)]
fn local_display_path(cwd: &str, path: &str) -> String {
    if std::path::Path::new(path).is_absolute() {
        if has_parent_segment(path) {
            return path.to_owned();
        }
        return lexical_resolve("/", path);
    }
    let raw = format!("{}/{}", cwd.trim_end_matches('/'), path);
    if has_parent_segment(&raw) {
        raw
    } else {
        lexical_resolve(cwd, path)
    }
}

/// The non-unix arm always lexically resolves (the dsh platform
/// branch's Windows shape).
#[cfg(not(unix))]
fn local_display_path(cwd: &str, path: &str) -> String {
    lexical_resolve(cwd, path)
}

/// The final path segment (the `basename` helper).
fn basename_of(path: &str) -> String {
    let trimmed = path.trim_end_matches(is_separator);
    match trimmed.rsplit(is_separator).next() {
        Some(name) if !name.is_empty() => name.to_owned(),
        _ => trimmed.to_owned(),
    }
}

/// The path minus its final segment (the `dirname` helper).
fn dirname_of(path: &str) -> String {
    let trimmed = path.trim_end_matches(is_separator);
    match trimmed.rfind(is_separator) {
        Some(0) => "/".to_owned(),
        Some(index) => trimmed[..index].to_owned(),
        None => ".".to_owned(),
    }
}

/// Converts a canonicalized path back to its string spelling.
fn path_to_string(path: &std::path::Path) -> String {
    path.to_string_lossy().into_owned()
}

/// The cold log the fold kernel projects (the dsh `read` reply shape:
/// header + inherited prefix + full events).
#[derive(Debug, Clone)]
pub struct ColdLog {
    /// The logical session header.
    pub header: Value,
    /// The exact inherited prefix length.
    pub inherited_event_count: u64,
    /// The preserved events in log order (the JSON array form).
    pub events: Value,
    /// The total stored event count when the source reports one. `None`
    /// means the source sent only the window it was asked for, so the
    /// watermark advances by the window length instead.
    pub total: Option<u64>,
}

/// The projection state (dsh `workingDirectory` state:
/// `header.cwd ?? null` advanced by change events).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ProjectionState {
    /// No committed directory.
    Null,
    /// The committed absolute directory.
    At(String),
}

/// Projects the cold log onto the committed directory (the dsh fold:
/// `init: header.cwd ?? null`, `apply: change events`).
#[must_use]
pub fn fold(log: &ColdLog) -> ProjectionState {
    fold_from(None, None, log)
}

/// Projects a stored checkpoint seed plus the events after its watermark.
///
/// The seeded-tail face (REQ-FR-SESSION-23): an absent seed starts from
/// the header cwd; an absent `from_seq` folds every supplied event.
#[must_use]
pub fn fold_from(seed: Option<&Value>, from_seq: Option<i64>, log: &ColdLog) -> ProjectionState {
    let mut state = match seed {
        Some(Value::String(cwd)) => ProjectionState::At(cwd.clone()),
        Some(_) => ProjectionState::Null,
        None => log
            .header
            .get("cwd")
            .and_then(Value::as_str)
            .map_or(ProjectionState::Null, |cwd| {
                ProjectionState::At(cwd.to_owned())
            }),
    };
    if let Value::Array(items) = &log.events {
        for event in items {
            if from_seq.is_some_and(|from| {
                event
                    .get("seq")
                    .and_then(Value::as_i64)
                    .is_some_and(|seq| seq <= from)
            }) {
                continue;
            }
            // A new reader sets the directory from `workspace-root/change`
            // and ignores the retired `working-directory/change` (dsh
            // 2026-11-13-workspace-root-change).
            if event.get("type") == Some(&Value::String(ROOT_CHANGE_EVENT.to_owned()))
                && let Some(cwd) = event.pointer("/data/cwd").and_then(Value::as_str)
            {
                state = ProjectionState::At(cwd.to_owned());
            }
        }
    }
    state
}

/// One session's live entry: the folded state plus its watermark (the
/// number of stored events already folded in). The entry is created on
/// first use and dropped with the session (`session/disposed`), so the
/// table is bounded by the live session count (dsh keys the same
/// bookkeeping on the Session object, whose `WeakMap` entries die with
/// it). Holding the entry's lock is the per-session serialization the
/// dsh `serialize` promise chain provides.
#[derive(Default)]
struct SessionSlot {
    /// The folded state, `None` until the first read.
    state: Option<ProjectionState>,
    /// How many stored events `state` already accounts for.
    folded: u64,
    /// The immutable header's `cwd` (the dsh `agent.session.header.cwd`),
    /// captured on the first read and reused as the recovery target.
    origin: Option<String>,
    /// The identity of the incarnation whose log `folded` counts: the
    /// header id plus its creation instant. A session re-created under the
    /// same id starts a different log, and continuing from the old
    /// watermark would fold its unrelated tail onto the previous
    /// incarnation's state.
    incarnation: Option<(String, i64)>,
    /// The execution host selected by the last `workspace-root/change`
    /// (`None` while the local host is selected).
    host: Option<ExecutionHost>,
}

/// The working-directory domain (dsh `working-directory` full arm):
/// per-session serialized `ensure`/`set`, the committed read, the
/// model notices, and the runtime-context text.
pub struct WorkingDirectories {
    /// One entry per live session (the gate and the fold watermark).
    sessions: Mutex<HashMap<String, Arc<Mutex<SessionSlot>>>>,
    log: Arc<dyn SessionLog>,
    leg: Arc<dyn DirectoryLeg>,
    inject: Arc<dyn AgentInject>,
    abort: Arc<dyn AbortProbe>,
    access: Arc<dyn AccessSeam>,
    default_dir: String,
}

impl std::fmt::Debug for WorkingDirectories {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("WorkingDirectories")
            .field("default_dir", &self.default_dir)
            .finish_non_exhaustive()
    }
}

impl WorkingDirectories {
    /// Assembles the domain over the log/inject seams, the directory
    /// leg, and the launch directory (dsh `defaultDirectory`).
    #[must_use]
    pub fn new(
        log: Arc<dyn SessionLog>,
        leg: Arc<dyn DirectoryLeg>,
        inject: Arc<dyn AgentInject>,
        default_dir: String,
    ) -> Self {
        Self {
            sessions: Mutex::new(HashMap::new()),
            log,
            leg,
            inject,
            abort: Arc::new(NoAbortProbe),
            access: Arc::new(NoAccess),
            default_dir,
        }
    }

    /// Installs the `working-directory/access` waterfall seam.
    #[must_use]
    pub fn with_access(mut self, access: Arc<dyn AccessSeam>) -> Self {
        self.access = access;
        self
    }

    fn access_request(
        &self,
        agent: &str,
        path: Option<&str>,
        host: AccessHost<'_>,
        token: Option<u64>,
    ) -> Result<(), String> {
        let mut request = serde_json::json!({
            "agent": agent,
            "path": path,
        });
        match host {
            AccessHost::Omitted => {}
            AccessHost::Local => request["host"] = Value::Null,
            AccessHost::Exec(host) => {
                request["host"] = serde_json::to_value(host).unwrap_or(Value::Null);
            }
        }
        if let Some(token) = token {
            request["token"] = Value::from(token);
        }
        self.access.check(&request)
    }

    /// Installs the cancellation probe used by token-bearing callers.
    #[must_use]
    pub fn with_abort_probe(mut self, abort: Arc<dyn AbortProbe>) -> Self {
        self.abort = abort;
        self
    }

    /// Checks the optional caller token before a durable commit.
    fn check_abort(&self, token: Option<u64>) -> Result<(), String> {
        if let Some(token) = token
            && self.abort.is_aborted(token)?
        {
            return Err("working-directory: operation aborted".to_owned());
        }
        Ok(())
    }

    /// The live entry for one session, created on first use.
    fn slot(&self, agent: &str) -> Arc<Mutex<SessionSlot>> {
        Arc::clone(
            self.sessions
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .entry(agent.to_owned())
                .or_default(),
        )
    }

    /// The number of live session entries (the table-bound pin).
    #[cfg(test)]
    pub(crate) fn session_count(&self) -> usize {
        self.sessions
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .len()
    }

    /// Forgets one session (the `session/disposed` edge): its gate and
    /// watermark leave with the session, so a long-lived process does
    /// not accumulate one entry per session ever seen.
    ///
    /// A concurrent `ensure`/`set` holding the slot keeps it alive until
    /// it returns; the table forgets the name either way, so the next
    /// use starts from a fresh fold.
    ///
    /// # Panics
    ///
    /// Panics when the session table lock is poisoned.
    pub fn forget_session(&self, session: &str) {
        self.sessions
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .remove(session);
    }

    /// Reads the committed directory without filesystem I/O (dsh
    /// `get`: the projection state, else the default).
    ///
    /// # Errors
    ///
    /// The log read failure.
    ///
    /// # Panics
    ///
    /// Panics when the session table or session-entry lock is poisoned.
    pub fn get(&self, agent: &str) -> Result<String, String> {
        let slot = self.slot(agent);
        let mut entry = slot
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        self.refresh(agent, &mut entry)?;
        let state = entry.state.clone().unwrap_or(ProjectionState::Null);
        drop(entry);
        Ok(committed_from(&state, &self.default_dir))
    }

    /// Validates the current directory and restores the original
    /// project when it disappeared (dsh `ensure` full arm): serialized
    /// per session, the existing directory returns as-is (committing a
    /// change record when the projection was null), a vanished
    /// directory restores `header.cwd ?? default` with the recovered
    /// commit, and an also-vanished original refuses.
    ///
    /// # Errors
    ///
    /// The log read or append failure, a failing inspection, or the
    /// dsh recovery refusal when the original is unavailable too.
    ///
    /// # Panics
    ///
    /// Panics when the session table or session-entry lock is poisoned.
    pub fn ensure(&self, agent: &str) -> Result<String, String> {
        self.ensure_with_token(agent, None)
    }

    /// Validates and recovers like [`Self::ensure`], checking an optional
    /// tool-execution cancellation token before any durable commit.
    ///
    /// # Errors
    ///
    /// The [`Self::ensure`] refusal family, the abort probe refusal, or
    /// the worktree cancellation refusal.
    ///
    /// # Panics
    ///
    /// Panics when the session table or session-entry lock is poisoned.
    pub fn ensure_with_token(&self, agent: &str, token: Option<u64>) -> Result<String, String> {
        self.check_abort(token)?;
        self.access_request(agent, None, AccessHost::Omitted, token)?;
        let slot = self.slot(agent);
        let mut entry = slot
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        self.refresh(agent, &mut entry)?;
        let state = entry.state.clone().unwrap_or(ProjectionState::Null);
        let original = entry
            .origin
            .clone()
            .unwrap_or_else(|| self.default_dir.clone());
        let current = committed_from(&state, &self.default_dir);
        let exists = self.directory_exists(current.as_str())?;
        self.check_abort(token)?;
        if exists {
            // The dsh commit arm: a null projection is backfilled with
            // a change record so third-party relays converge.
            if state == ProjectionState::Null {
                self.log.append_host(agent, &current, None)?;
                entry.state = Some(ProjectionState::At(current.clone()));
                entry.host = None;
            }
            return Ok(current);
        }
        // The dsh recovery leg: the restore target is the header's own
        // project, resolved against itself and inspected through the
        // same directory leg.
        let restored = self.directory(&original, &original)?;
        self.check_abort(token)?;
        let host = entry.host.clone();
        self.commit_locked(agent, &mut entry, &restored, true, host, true)?;
        drop(entry);
        Ok(restored)
    }

    /// Changes one session's directory without changing existing
    /// processes or permissions (dsh `set`): the empty refusal, the
    /// directory leg resolved against the current directory, and the
    /// changed commit.
    ///
    /// # Errors
    ///
    /// The empty refusal, the dsh not-a-directory refusal, or the log
    /// read/append failure.
    ///
    /// # Panics
    ///
    /// Panics when the session table or session-entry lock is poisoned.
    pub fn set(&self, agent: &str, path: &str) -> Result<String, String> {
        self.set_with_token(agent, path, None)
    }

    /// Changes a directory like [`Self::set`], checking an optional
    /// tool-execution cancellation token before any durable commit.
    ///
    /// # Errors
    ///
    /// The [`Self::set`] refusal family, the abort probe refusal, or
    /// the worktree cancellation refusal.
    ///
    /// # Panics
    ///
    /// Panics when the session table or session-entry lock is poisoned.
    pub fn set_with_token(
        &self,
        agent: &str,
        path: &str,
        token: Option<u64>,
    ) -> Result<String, String> {
        self.check_abort(token)?;
        self.access_request(agent, Some(path), AccessHost::Omitted, token)?;
        let slot = self.slot(agent);
        let mut entry = slot
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if path.is_empty() {
            return Err("working-directory: cd must not be empty".to_owned());
        }
        self.refresh(agent, &mut entry)?;
        let state = entry.state.clone().unwrap_or(ProjectionState::Null);
        let current = committed_from(&state, &self.default_dir);
        let directory = self.directory(path, &current)?;
        let move_dir = if current == directory {
            false
        } else {
            self.directory(&current, &current)
                .map_or(true, |canonical| canonical != directory)
        };
        self.check_abort(token)?;
        self.commit_locked(agent, &mut entry, &directory, false, None, move_dir)?;
        drop(entry);
        Ok(directory)
    }

    /// Reads the execution host the Session's last `workspace-root/change`
    /// selected (`None` while the local host is selected; the dsh `host`).
    ///
    /// # Errors
    ///
    /// The log read failure.
    ///
    /// # Panics
    ///
    /// Panics when the session table or session-entry lock is poisoned.
    pub fn host(&self, agent: &str) -> Result<Option<ExecutionHost>, String> {
        let slot = self.slot(agent);
        let mut entry = slot
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        self.refresh(agent, &mut entry)?;
        Ok(entry.host.clone())
    }

    /// Selects the execution host for the Session's following tool calls
    /// without moving its local directory (the dsh `setHost`).
    ///
    /// # Errors
    ///
    /// The access waterfall refusal, the abort probe refusal, or the log
    /// read/append failure.
    ///
    /// # Panics
    ///
    /// Panics when the session table or session-entry lock is poisoned.
    pub fn set_host(
        &self,
        agent: &str,
        host: Option<ExecutionHost>,
        token: Option<u64>,
    ) -> Result<(), String> {
        self.check_abort(token)?;
        let access_host = host.as_ref().map_or(AccessHost::Local, AccessHost::Exec);
        self.access_request(agent, None, access_host, token)?;
        let slot = self.slot(agent);
        let mut entry = slot
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        self.refresh(agent, &mut entry)?;
        if entry.host == host {
            return Ok(());
        }
        let state = entry.state.clone().unwrap_or(ProjectionState::Null);
        let current = committed_from(&state, &self.default_dir);
        self.log.append_host(agent, &current, host.as_ref())?;
        entry.host = host;
        drop(entry);
        Ok(())
    }

    /// The runtime-context text for one agent (the dsh
    /// `systemPrompt.context` text plus its assemble prepend listener
    /// reduced to the single resolve: the ensure leg runs first, then
    /// the text reflects the ensured directory).
    ///
    /// # Errors
    ///
    /// The ensure or log-read failure.
    ///
    /// # Panics
    ///
    /// Panics when the session table or session-entry lock is poisoned.
    pub fn context_text(&self, agent: Option<&str>) -> Result<String, String> {
        let Some(agent) = agent else {
            return Ok(String::new());
        };
        self.ensure(agent)?;
        let cwd = self.get(agent)?;
        Ok(format!("Current working directory: {}.", quote(&cwd)))
    }

    /// The existence probe behind the dsh `fs.resolve+stat` pair for
    /// the ensure's current-directory leg (absolute input, no cwd).
    fn directory_exists(&self, path: &str) -> Result<bool, String> {
        let target = self.leg.resolve(path, None)?;
        Ok(self.leg.stat_is_directory(&target)?.unwrap_or(false))
    }

    /// The dsh `directory` helper: resolves `path` against `cwd`,
    /// refuses anything that is not an existing directory (the text
    /// carries the raw input spelling), and returns the canonical
    /// absolute path.
    fn directory(&self, path: &str, cwd: &str) -> Result<String, String> {
        let target = self.leg.resolve(path, Some(cwd))?;
        let is_dir = self.leg.stat_is_directory(&target)?.unwrap_or(false);
        if !is_dir {
            return Err(format!(
                "working-directory: directory does not exist: {}",
                quote(path)
            ));
        }
        Ok(self.leg.process_path(&target))
    }

    /// The dsh `commit`: no-op when the directory did not move, the
    /// durable change append, and the model notice with its
    /// recovered/changed variant. A notice refusal never reverts the
    /// commit (the dsh warn-not-rollback judgment; the fr carrier has
    /// no logger face, so the refusal stays contained).
    fn commit_locked(
        &self,
        agent: &str,
        slot: &mut SessionSlot,
        directory: &str,
        recovered: bool,
        host: Option<ExecutionHost>,
        move_dir: bool,
    ) -> Result<(), String> {
        let state = slot.state.clone().unwrap_or(ProjectionState::Null);
        let previous = committed_from(&state, &self.default_dir);
        if !move_dir && host.is_none() {
            return Ok(());
        }
        if !move_dir && slot.host == host {
            return Ok(());
        }
        if move_dir && previous == directory && slot.host == host {
            return Ok(());
        }
        let cwd = if move_dir {
            directory
        } else {
            previous.as_str()
        };
        self.log.append_host(agent, cwd, host.as_ref())?;
        if move_dir {
            slot.state = Some(ProjectionState::At(directory.to_owned()));
        }
        slot.host = host;
        if !move_dir || slot.host.is_some() {
            return Ok(());
        }
        let notice = notice_message(&previous, directory, recovered);
        // The dsh warn-not-rollback arm: the notice refusal is
        // contained and the committed state stands.
        let _ = self.inject.inject(agent, &notice);
        Ok(())
    }

    /// Advances one session's entry to the stored log tail: the first
    /// read folds the whole log (header plus events), later reads ask
    /// only for the events past the entry's watermark (the dsh
    /// `stateOf` cost without the relay round trip).
    ///
    /// A shorter log than the watermark means the session was resumed
    /// over a fresh log; the entry then folds from the start again
    /// rather than trusting a stale watermark.
    fn refresh(&self, agent: &str, slot: &mut SessionSlot) -> Result<(), String> {
        let from = if slot.state.is_some() { slot.folded } else { 0 };
        let first = self.log.read_from(agent, from);
        // A read carries the current header, so a session re-created under
        // the same id is visible even when its log is no shorter than the
        // one folded here: the watermark, origin and folded prefix all
        // belong to the log that went away (dsh never reuses a Session
        // object, so no in-process state can go stale this way).
        let relogged = first
            .as_ref()
            .is_ok_and(|log| Self::reincarnated(slot, &log.header));
        if relogged {
            Self::reset(slot);
        }
        let from = if relogged { 0 } else { from };
        let log = match first {
            // A tail read can also fail because the session was reattached
            // to a log shorter than the one folded here. One read from the
            // start settles both cases without depending on the
            // persistence layer's error wording: the raise is either a
            // stale watermark (recovered here) or a genuine refusal, which
            // the restart repeats and this call then reports.
            Err(error) if from > 0 => {
                Self::reset(slot);
                self.log.read_from(agent, 0).map_err(|_restart| error)?
            }
            Ok(log) if !relogged => log,
            Ok(_) => self.log.read_from(agent, 0)?,
            Err(error) => return Err(error),
        };
        if slot.incarnation.is_none() {
            slot.incarnation = incarnation_of(&log.header);
        }
        if slot.origin.is_none() {
            slot.origin = log
                .header
                .get("cwd")
                .and_then(Value::as_str)
                .map(str::to_owned);
        }
        // A reported total is the log's stored length, so the next read
        // starts exactly past everything folded. Without one, the window
        // length is the only safe advance (a reported total is never
        // assumed, since a bare window would otherwise rewind the
        // watermark to a value that no longer covers the folded prefix).
        let state = fold_tail(slot.state.clone(), &log);
        slot.state = Some(state);
        slot.host = fold_host_tail(slot.host.take(), &log);
        slot.folded = log.total.unwrap_or_else(|| {
            let window = log
                .events
                .as_array()
                .and_then(|items| u64::try_from(items.len()).ok())
                .unwrap_or_default();
            slot.folded.saturating_add(window)
        });
        Ok(())
    }

    /// Whether `header` names a different incarnation than the one the
    /// entry folded: the id always matches (it arrived for this key), so
    /// the creation instant is the discriminator.
    fn reincarnated(slot: &SessionSlot, header: &Value) -> bool {
        match (&slot.incarnation, incarnation_of(header)) {
            (Some((_, seen)), Some((_, current))) => *seen != current,
            _ => false,
        }
    }

    /// Forgets everything the entry derived from one log.
    fn reset(slot: &mut SessionSlot) {
        slot.state = None;
        slot.folded = 0;
        slot.origin = None;
        slot.incarnation = None;
        slot.host = None;
    }
}

/// The header's incarnation identity: the id plus its creation instant
/// (both immutable for the life of one log).
fn incarnation_of(header: &Value) -> Option<(String, i64)> {
    let id = header.get("id").and_then(Value::as_str)?;
    let created_at = header.get("createdAt").and_then(Value::as_i64)?;
    Some((id.to_owned(), created_at))
}

/// The committed directory the state spells (the dsh
/// `stateOf(...) ?? defaultDirectory` pair).
fn committed_from(state: &ProjectionState, default_dir: &str) -> String {
    match state {
        ProjectionState::At(cwd) => cwd.clone(),
        ProjectionState::Null => default_dir.to_owned(),
    }
}

/// Folds `log`'s events onto an optional already-folded prefix state.
fn fold_tail(base: Option<ProjectionState>, log: &ColdLog) -> ProjectionState {
    let mut state = base.unwrap_or_else(|| {
        log.header
            .get("cwd")
            .and_then(Value::as_str)
            .map_or(ProjectionState::Null, |cwd| {
                ProjectionState::At(cwd.to_owned())
            })
    });
    if let Value::Array(items) = &log.events {
        for event in items {
            if event.get("type") == Some(&Value::String(ROOT_CHANGE_EVENT.to_owned()))
                && let Some(cwd) = event.pointer("/data/cwd").and_then(Value::as_str)
            {
                state = ProjectionState::At(cwd.to_owned());
            }
        }
    }
    state
}

/// Folds the execution host selection from `log`'s events onto an
/// optional already-folded selection (the dsh `workingDirectoryHost`
/// projection apply).
fn fold_host_tail(base: Option<ExecutionHost>, log: &ColdLog) -> Option<ExecutionHost> {
    let mut host = base;
    if let Value::Array(items) = &log.events {
        for event in items {
            if event.get("type") != Some(&Value::String(ROOT_CHANGE_EVENT.to_owned())) {
                continue;
            }
            host = match event.pointer("/data/host") {
                Some(Value::Object(object)) => {
                    let id = object.get("id").and_then(Value::as_str);
                    let cwd = object.get("cwd").and_then(Value::as_str);
                    id.zip(cwd).map(|(id, cwd)| ExecutionHost {
                        id: id.to_owned(),
                        cwd: cwd.to_owned(),
                    })
                }
                _ => None,
            };
        }
    }
    host
}

/// Builds the model notice (the dsh `createUserMessage` pair).
///
/// The recovered/changed variants carry one text block, a fresh UUID
/// v4 identity, and the `working-directory` source (the `job_tools`
/// notice judgment).
#[must_use]
pub fn notice_message(previous: &str, directory: &str, recovered: bool) -> Value {
    let text = if recovered {
        format!(
            "The working directory {} is unavailable. The working directory is now {}.",
            quote(previous),
            quote(directory)
        )
    } else {
        format!(
            "The working directory changed from {} to {}.",
            quote(previous),
            quote(directory)
        )
    };
    serde_json::json!({
        "role": "user",
        "id": uuid::Uuid::new_v4().to_string(),
        "content": [{ "type": "text", "text": text }],
        "source": { "kind": "working-directory" },
    })
}

/// The dsh `JSON.stringify` quoting for refusal and notice texts.
#[must_use]
fn quote(text: &str) -> String {
    Value::String(text.to_owned()).to_string()
}

#[cfg(test)]
pub(crate) mod test_support;

#[cfg(test)]
mod tests;
