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

use crate::wire::CHANGE_EVENT;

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

    /// Appends the durable change record (`working-directory/change`).
    ///
    /// # Errors
    ///
    /// The persistence refusal.
    fn append(&self, id: &str, cwd: &str) -> Result<(), String>;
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
            if event.get("type") == Some(&Value::String(CHANGE_EVENT.to_owned()))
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
            default_dir,
        }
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
                self.log.append(agent, &current)?;
                entry.state = Some(ProjectionState::At(current.clone()));
            }
            return Ok(current);
        }
        // The dsh recovery leg: the restore target is the header's own
        // project, resolved against itself and inspected through the
        // same directory leg.
        let restored = self.directory(&original, &original)?;
        self.check_abort(token)?;
        self.commit_locked(agent, &mut entry, &restored, true)?;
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
        self.check_abort(token)?;
        self.commit_locked(agent, &mut entry, &directory, false)?;
        drop(entry);
        Ok(directory)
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
    ) -> Result<(), String> {
        let state = slot.state.clone().unwrap_or(ProjectionState::Null);
        let previous = committed_from(&state, &self.default_dir);
        if previous == directory {
            return Ok(());
        }
        self.log.append(agent, directory)?;
        slot.state = Some(ProjectionState::At(directory.to_owned()));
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
            if event.get("type") == Some(&Value::String(CHANGE_EVENT.to_owned()))
                && let Some(cwd) = event.pointer("/data/cwd").and_then(Value::as_str)
            {
                state = ProjectionState::At(cwd.to_owned());
            }
        }
    }
    state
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
pub(crate) mod test_support {
    //! Shared test seams: one std-fs directory leg plus the fake
    //! log/inject pair (the in-process fakes the fr-tools-builtin arm
    //! carried; the leg stands in for the wire carrier).

    use super::{AgentInject, CHANGE_EVENT, ColdLog, DirectoryLeg, SessionLog};
    use serde_json::Value;
    use std::path::Path;
    use std::sync::Mutex;

    /// The std-fs directory leg (the dsh `resolveLocalTarget` algebra
    /// for the test shapes: absolute inputs pass through, relative
    /// inputs join the cwd; existence is a plain metadata probe).
    #[derive(Debug, Default)]
    pub struct StdLeg;

    impl DirectoryLeg for StdLeg {
        fn resolve(&self, path: &str, cwd: Option<&str>) -> Result<String, String> {
            if Path::new(path).is_absolute() {
                return Ok(path.to_owned());
            }
            let Some(cwd) = cwd else {
                return Err("relative path without a cwd".to_owned());
            };
            Ok(Path::new(cwd).join(path).to_string_lossy().into_owned())
        }

        fn stat_is_directory(&self, target: &str) -> Result<Option<bool>, String> {
            Ok(std::fs::metadata(target)
                .ok()
                .map(|metadata| metadata.is_dir()))
        }

        fn process_path(&self, target: &str) -> String {
            std::fs::canonicalize(target).map_or_else(
                |_| target.to_owned(),
                |path| path.to_string_lossy().into_owned(),
            )
        }
    }

    /// One fake log: a fixed header and an appendable change list.
    #[derive(Debug, Default)]
    pub struct FakeLog {
        header: Mutex<Option<Value>>,
        seed: Mutex<Vec<String>>,
        changes: Mutex<Vec<String>>,
        /// The `from` index of every read, so a test can prove the
        /// committed read asks for the tail instead of the whole log.
        reads: Mutex<Vec<u64>>,
        /// The current incarnation's creation instant (a `reset_to` call
        /// advances it, simulating a re-created session).
        created_at: Mutex<i64>,
    }

    impl FakeLog {
        #[must_use]
        pub fn with_header(cwd: &str) -> Self {
            Self {
                header: Mutex::new(Some(serde_json::json!({ "cwd": cwd }))),
                ..Self::default()
            }
        }

        #[must_use]
        pub fn with_changes(paths: &[&str]) -> Self {
            Self {
                seed: Mutex::new(paths.iter().map(|path| (*path).to_owned()).collect()),
                ..Self::default()
            }
        }

        /// The committed change count (the append assertions).
        ///
        /// # Panics
        ///
        /// Panics when the change lock is poisoned.
        pub fn change_count(&self) -> usize {
            self.changes.lock().expect("changes").len()
        }

        /// Replaces the header (a re-created incarnation can record a
        /// different original project).
        pub fn set_header_cwd(&self, cwd: &str) {
            *self.header.lock().expect("header") =
                Some(serde_json::json!({ "cwd": cwd.to_owned() }));
        }

        /// Replaces the seeded history and appends with a fresh one (the
        /// resume-over-a-fresh-log case).
        ///
        /// # Panics
        ///
        /// Panics when either log lock is poisoned.
        pub fn reset_to(&self, paths: &[&str]) {
            *self.seed.lock().expect("seed") =
                paths.iter().map(|path| (*path).to_owned()).collect();
            self.changes.lock().expect("changes").clear();
            // A re-created session is a different incarnation, so its
            // header differs even when its id and shape do not.
            *self.created_at.lock().expect("created_at") += 1;
        }

        /// The `from` index of every read so far (the tail-read pin).
        ///
        /// # Panics
        ///
        /// Panics when the read-log lock is poisoned.
        pub fn reads(&self) -> Vec<u64> {
            self.reads.lock().expect("reads").clone()
        }
    }

    impl SessionLog for FakeLog {
        fn read_from(&self, _id: &str, from: u64) -> Result<ColdLog, String> {
            self.reads.lock().expect("reads").push(from);
            let mut header = self
                .header
                .lock()
                .expect("header")
                .clone()
                .unwrap_or_else(|| serde_json::json!({}));
            if let Value::Object(fields) = &mut header {
                let created_at = *self.created_at.lock().expect("created_at");
                fields
                    .entry("id")
                    .or_insert_with(|| Value::String("s1".to_owned()));
                fields
                    .entry("createdAt")
                    .or_insert_with(|| Value::from(created_at));
            }
            // Chronology: the seeded history precedes every append.
            let mut changes = self.seed.lock().expect("seed").clone();
            changes.extend(self.changes.lock().expect("changes").iter().cloned());
            let total = u64::try_from(changes.len()).unwrap_or(u64::MAX);
            if from > total {
                // The session face refuses an out-of-range window; the
                // fake mirrors that contract so the restart arm is pinned
                // against the real refusal shape.
                return Err(format!(
                    "session read range {from}..{total} is outside the log (0..{total})"
                ));
            }
            let skip = usize::try_from(from).unwrap_or(usize::MAX);
            let events = Value::Array(
                changes
                    .into_iter()
                    .skip(skip)
                    .map(|cwd| serde_json::json!({ "type": CHANGE_EVENT, "data": { "cwd": cwd } }))
                    .collect(),
            );
            Ok(ColdLog {
                header,
                inherited_event_count: 0,
                events,
                total: Some(total),
            })
        }

        fn append(&self, _id: &str, cwd: &str) -> Result<(), String> {
            self.changes.lock().expect("changes").push(cwd.to_owned());
            Ok(())
        }
    }

    /// One fake inject: records the queued notice messages and can be
    /// armed to refuse.
    #[derive(Debug, Default)]
    pub struct FakeInject {
        refused: std::sync::atomic::AtomicBool,
        notices: Mutex<Vec<String>>,
    }

    impl FakeInject {
        /// Arms the transport refusal.
        #[must_use]
        pub fn refusing() -> Self {
            Self {
                refused: std::sync::atomic::AtomicBool::new(true),
                notices: Mutex::new(Vec::new()),
            }
        }

        /// The recorded notice texts (the variant assertions).
        ///
        /// # Panics
        ///
        /// Panics when the notice lock is poisoned.
        pub fn notices(&self) -> std::sync::MutexGuard<'_, Vec<String>> {
            self.notices.lock().expect("notices")
        }
    }

    impl AgentInject for FakeInject {
        fn inject(&self, _agent: &str, message: &Value) -> Result<(), String> {
            if self.refused.load(std::sync::atomic::Ordering::SeqCst) {
                return Err("inject transport down".to_owned());
            }
            let text = message
                .pointer("/content/0/text")
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_owned();
            self.notices.lock().expect("notices").push(text);
            Ok(())
        }
    }

    /// One unique scratch root per test (cleaned on drop); the
    /// scripted directory set becomes real directories under it.
    pub struct Scratch(std::path::PathBuf);

    impl Scratch {
        #[must_use]
        pub fn new(tag: &str) -> Self {
            let dir = std::env::temp_dir().join(format!(
                "fr-wd-{tag}-{}-{}",
                std::process::id(),
                uuid::Uuid::new_v4().simple()
            ));
            std::fs::create_dir_all(&dir).expect("scratch dir creates");
            Self(dir)
        }

        #[must_use]
        pub fn path(&self, name: &str) -> String {
            self.0.join(name).to_string_lossy().into_owned()
        }

        #[must_use]
        pub fn make(&self, name: &str) -> String {
            std::fs::create_dir_all(self.0.join(name)).expect("scratch subdir creates");
            self.path(name)
        }
    }

    impl Drop for Scratch {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use test_support::{FakeInject, FakeLog, Scratch, StdLeg};

    /// Assembles the domain over a fake log/inject pair and the std-fs
    /// leg rooted at the scratch.
    fn domain(
        log: FakeLog,
        inject: FakeInject,
        existing: &[&str],
    ) -> (WorkingDirectories, Arc<FakeLog>, Arc<FakeInject>, Scratch) {
        let scratch = Scratch::new("domain");
        for name in existing {
            let _ = scratch.make(name);
        }
        let log: Arc<FakeLog> = Arc::new(log);
        let inject: Arc<FakeInject> = Arc::new(inject);
        let wd = WorkingDirectories::new(
            Arc::clone(&log) as Arc<dyn SessionLog>,
            Arc::new(StdLeg),
            Arc::clone(&inject) as Arc<dyn AgentInject>,
            scratch.path("launch"),
        );
        (wd, log, inject, scratch)
    }

    /// The fold kernel: header init, then change events in log order.
    #[test]
    fn fold_inits_from_header_and_applies_changes() {
        let log = ColdLog {
            header: serde_json::json!({ "cwd": "/repo" }),
            inherited_event_count: 0,
            events: Value::Array(vec![
                serde_json::json!({ "type": "other/event", "data": { "cwd": "/x" } }),
                serde_json::json!({ "type": CHANGE_EVENT, "data": { "cwd": "/b" } }),
                serde_json::json!({ "type": CHANGE_EVENT, "data": { "cwd": "/c" } }),
            ]),
            total: Some(3),
        };
        assert_eq!(fold(&log), ProjectionState::At("/c".to_owned()));
        let bare = ColdLog {
            header: serde_json::json!({}),
            inherited_event_count: 0,
            events: Value::Array(Vec::new()),
            total: Some(0),
        };
        assert_eq!(fold(&bare), ProjectionState::Null);
    }

    #[test]
    fn fold_from_seeds_and_skips_the_checkpoint_prefix() {
        let log = ColdLog {
            header: serde_json::json!({ "cwd": "/repo" }),
            inherited_event_count: 0,
            events: Value::Array(vec![
                serde_json::json!({ "type": CHANGE_EVENT, "seq": 1, "data": { "cwd": "/a" } }),
                serde_json::json!({ "type": CHANGE_EVENT, "seq": 2, "data": { "cwd": "/b" } }),
            ]),
            total: Some(2),
        };
        assert_eq!(
            fold_from(Some(&serde_json::json!("/seeded")), Some(1), &log),
            ProjectionState::At("/b".to_owned())
        );
        assert_eq!(
            fold_from(Some(&serde_json::json!("/seeded")), Some(2), &log),
            ProjectionState::At("/seeded".to_owned()),
            "the tail is empty, so the seed survives"
        );
        assert_eq!(
            fold_from(None, Some(2), &log),
            ProjectionState::At("/repo".to_owned()),
            "without a seed the header is the start"
        );
    }

    /// An existing directory returns as-is; a null projection is
    /// backfilled with one change record.
    #[test]
    fn ensure_returns_existing_and_backfills_null_projection() {
        let (wd, log, _inject, scratch) =
            domain(FakeLog::default(), FakeInject::default(), &["launch"]);
        let got = wd.ensure("s1").expect("ensure");
        assert_eq!(got, scratch.path("launch"));
        // The null projection was backfilled exactly once.
        assert_eq!(log.change_count(), 1);
        let second = wd.ensure("s1").expect("second ensure");
        assert_eq!(second, scratch.path("launch"));
        assert_eq!(log.change_count(), 1);
    }

    /// A vanished committed directory restores the original with the
    /// recovered commit; an also-vanished original refuses with the
    /// dsh text.
    #[test]
    fn ensure_restores_the_original_and_refuses_when_it_is_gone_too() {
        // A committed /gone (the change log), no header cwd, default
        // launch exists: restore + recovered commit + recovered notice.
        let (wd, log, inject, scratch) = domain(
            FakeLog::with_changes(&["/gone"]),
            FakeInject::default(),
            &["launch"],
        );
        assert_eq!(wd.ensure("s1").expect("ensure"), scratch.path("launch"));
        assert_eq!(log.change_count(), 1);
        assert_eq!(inject.notices().len(), 1);
        assert!(inject.notices()[0].contains(&format!(
            "is unavailable. The working directory is now {}.",
            quote(&scratch.path("launch"))
        )));
        // A vanished header cwd is also-unavailable: the dsh recovery
        // refusal (the header's own project is the restore target; the
        // default launch dir exists but the committed state is the
        // vanished header project).
        let (wd, _log, _inject, _scratch) = domain(
            FakeLog::with_header("/nonexistent-repo"),
            FakeInject::default(),
            &["launch"],
        );
        assert_eq!(
            wd.ensure("s1").unwrap_err(),
            "working-directory: directory does not exist: \"/nonexistent-repo\""
        );
        // Neither exists: the dsh recovery refusal.
        let (wd, _log, _inject, _scratch) = domain(
            FakeLog::with_header("/nonexistent-repo-2"),
            FakeInject::default(),
            &[],
        );
        assert_eq!(
            wd.ensure("s1").unwrap_err(),
            "working-directory: directory does not exist: \"/nonexistent-repo-2\""
        );
    }

    /// `set` resolves against the current directory, commits once, and
    /// queues the changed-variant notice.
    #[test]
    fn set_commits_and_notifies_the_changed_variant() {
        let (wd, log, inject, scratch) = domain(
            FakeLog::default(),
            FakeInject::default(),
            &["launch", "target"],
        );
        let got = wd.set("s1", &scratch.path("target")).expect("set");
        assert_eq!(got, scratch.path("target"));
        assert_eq!(log.change_count(), 1);
        let notices = inject.notices();
        assert_eq!(notices.len(), 1);
        assert_eq!(
            notices[0],
            format!(
                "The working directory changed from {} to {}.",
                quote(&scratch.path("launch")),
                quote(&scratch.path("target"))
            )
        );
    }

    struct FixedAbort(bool);

    impl AbortProbe for FixedAbort {
        fn is_aborted(&self, _token: u64) -> Result<bool, String> {
            Ok(self.0)
        }
    }

    /// A cancelled token refuses both legs before any durable commit.
    #[test]
    fn token_abort_refuses_set_and_ensure_before_commit() {
        let scratch = Scratch::new("abort");
        let _ = scratch.make("target");
        let log: Arc<FakeLog> = Arc::new(FakeLog::default());
        let inject: Arc<FakeInject> = Arc::new(FakeInject::default());
        let wd = WorkingDirectories::new(
            Arc::clone(&log) as Arc<dyn SessionLog>,
            Arc::new(StdLeg),
            Arc::clone(&inject) as Arc<dyn AgentInject>,
            scratch.path("launch"),
        )
        .with_abort_probe(Arc::new(FixedAbort(true)));
        assert_eq!(
            wd.set_with_token("s1", &scratch.path("target"), Some(7))
                .unwrap_err(),
            "working-directory: operation aborted"
        );
        assert_eq!(
            wd.ensure_with_token("s1", Some(7)).unwrap_err(),
            "working-directory: operation aborted"
        );
        assert_eq!(log.change_count(), 0);
        assert_eq!(inject.notices().len(), 0);
    }

    /// The empty and not-a-directory refusals carry the dsh texts and
    /// commit nothing.
    #[test]
    fn set_refuses_empty_and_nonexistent_without_committing() {
        let (wd, log, inject, _scratch) =
            domain(FakeLog::default(), FakeInject::default(), &["launch"]);
        assert_eq!(
            wd.set("s1", "").unwrap_err(),
            "working-directory: cd must not be empty"
        );
        assert_eq!(
            wd.set("s1", "/nonexistent-target-dir").unwrap_err(),
            "working-directory: directory does not exist: \"/nonexistent-target-dir\""
        );
        assert_eq!(log.change_count(), 0);
        assert_eq!(inject.notices().len(), 0);
    }

    /// Setting the directory that is already current short-circuits:
    /// no append and no notice, still resolving the canonical form.
    #[test]
    fn set_same_directory_short_circuits() {
        let (wd, log, inject, scratch) = domain(
            FakeLog::default(),
            FakeInject::default(),
            &["launch", "target"],
        );
        wd.set("s1", &scratch.path("target")).expect("first set");
        wd.set("s1", &scratch.path("target")).expect("second set");
        assert_eq!(log.change_count(), 1);
        assert_eq!(inject.notices().len(), 1);
    }

    /// A notice refusal is contained: the commit stands (the dsh
    /// warn-not-rollback judgment).
    #[test]
    fn set_commits_when_the_notice_refuses() {
        let (wd, log, _inject, scratch) = domain(
            FakeLog::default(),
            FakeInject::refusing(),
            &["launch", "target"],
        );
        let got = wd.set("s1", &scratch.path("target")).expect("set");
        assert_eq!(got, scratch.path("target"));
        assert_eq!(log.change_count(), 1);
    }

    /// The context text is empty without an agent and reflects the
    /// ensured directory with one (the PROMPT contract's
    /// working-directory context clause).
    #[test]
    fn context_tracks_the_working_directory() {
        let (wd, _log, _inject, scratch) = domain(
            FakeLog::default(),
            FakeInject::default(),
            &["launch", "target"],
        );
        assert_eq!(wd.context_text(None).expect("empty context"), "");
        let first = wd.context_text(Some("s1")).expect("context");
        assert_eq!(
            first,
            format!(
                "Current working directory: {}.",
                quote(&scratch.path("launch"))
            )
        );
        wd.set("s1", &scratch.path("target")).expect("set");
        let second = wd.context_text(Some("s1")).expect("context");
        assert_eq!(
            second,
            format!(
                "Current working directory: {}.",
                quote(&scratch.path("target"))
            )
        );
    }

    /// The set leg never moves the process directory or the session
    /// origin (the dsh shell/process isolation and origin-permanence
    /// clauses): the launch world and the header stay untouched.
    #[test]
    fn set_leaves_the_process_and_origin_untouched() {
        let before_process = std::env::current_dir().expect("process cwd");
        let (wd, log, _inject, scratch) = domain(
            FakeLog::with_header("/origin-repo"),
            FakeInject::default(),
            &["launch", "target"],
        );
        wd.set("s1", &scratch.path("target")).expect("set");
        assert_eq!(
            std::env::current_dir().expect("process cwd"),
            before_process
        );
        // The origin metadata rides the immutable header: no header
        // write face exists, and the log holds only the one change
        // record.
        assert_eq!(log.change_count(), 1);
    }

    /// The committed read folds once and then asks only for the tail:
    /// the second and third reads start at the watermark, so a long log
    /// is not re-serialized on every filesystem tool call (session.md
    /// item 5). The relay fallback would be a fold-unit `stateOf`, which
    /// re-enters this activation on the same thread.
    #[test]
    fn committed_read_walks_the_tail_only() {
        let (wd, log, _inject, _scratch) = domain(
            FakeLog::with_changes(&["/a", "/b"]),
            FakeInject::default(),
            &[],
        );
        assert_eq!(wd.get("s1").expect("first get"), "/b");
        assert_eq!(log.reads(), vec![0], "the first read folds from the start");
        assert_eq!(wd.get("s1").expect("second get"), "/b");
        assert_eq!(
            log.reads(),
            vec![0, 2],
            "the second read starts past the two folded events"
        );
        // A forward change is folded from its own single-event tail.
        wd.log.append("s1", "/c").expect("append");
        assert_eq!(wd.get("s1").expect("third get"), "/c");
        assert_eq!(log.reads(), vec![0, 2, 2]);
    }

    /// The session-disposed edge drops the entry (gate and watermark):
    /// a detached session starts from a fresh fold, and the table does
    /// not keep one entry per session ever seen (session.md items 5/7).
    #[test]
    fn forget_session_drops_the_entry() {
        let (wd, log, _inject, _scratch) = domain(
            FakeLog::with_changes(&["/a", "/b"]),
            FakeInject::default(),
            &[],
        );
        assert_eq!(wd.get("s1").expect("get"), "/b");
        assert_eq!(log.reads(), vec![0]);
        wd.forget_session("s1");
        assert_eq!(wd.get("s1").expect("after forget"), "/b");
        assert_eq!(
            log.reads(),
            vec![0, 0],
            "a forgotten session folds from the start again"
        );
    }

    /// A separator is platform-specific: on POSIX a backslash is an
    /// ordinary name byte, so the production leg resolves a directory
    /// named `a\\b` to itself instead of a two-level path (session.md
    /// item 6; the probe-verified divergence from Node `path`). The
    /// test drives the production leg, not the std-fs stand-in — the
    /// stand-in never ran the lexical algebra the defect lived in.
    #[cfg(unix)]
    #[test]
    fn a_backslash_is_an_ordinary_name_byte_on_unix() {
        let scratch = Scratch::new("backslash");
        let real = scratch.make("a\\b");
        let leg = LocalDirectoryLeg;
        let resolved = leg
            .resolve(&real, Some("/"))
            .expect("the production leg resolves");
        assert_eq!(
            resolved, real,
            "a backslash name byte must not be split into path segments"
        );
        assert_eq!(leg.stat_is_directory(&resolved).expect("stat"), Some(true));
    }

    /// A header cwd that vanished restores through the captured origin:
    /// the origin rides the first read, so the recovery never needs a
    /// second whole-log read.
    #[test]
    fn recovery_target_survives_the_tail_only_reads() {
        let (wd, log, _inject, _scratch) = domain(
            FakeLog::with_header("/nonexistent-origin-dir"),
            FakeInject::default(),
            &["launch"],
        );
        assert_eq!(
            wd.ensure("s1").unwrap_err(),
            "working-directory: directory does not exist: \"/nonexistent-origin-dir\"",
            "the refusal names the header origin, not the launch directory"
        );
        assert_eq!(log.reads(), vec![0], "the origin came from the first read");
        assert_eq!(log.change_count(), 0);
        // The projection state stays the header cwd (the dsh
        // `init: header.cwd ?? null` fold); the launch directory is the
        // fallback only where no header cwd exists.
        assert_eq!(
            wd.get("s1").expect("get"),
            "/nonexistent-origin-dir",
            "the failed recovery does not silently commit the launch fallback"
        );
    }

    /// A source that reports only the requested window (no stored count)
    /// advances the watermark by that window: assuming a total there would
    /// rewind it and re-fold the prefix forever.
    #[test]
    fn a_window_only_source_advances_by_the_window() {
        /// A log that answers with at most a two-event window and reports
        /// no stored count (the shape whose watermark must come from the
        /// window length).
        struct WindowedLog {
            events: Vec<&'static str>,
        }

        impl SessionLog for WindowedLog {
            fn read_from(&self, _id: &str, from: u64) -> Result<ColdLog, String> {
                let skip = usize::try_from(from).unwrap_or(usize::MAX);
                Ok(ColdLog {
                    header: serde_json::json!({}),
                    inherited_event_count: 0,
                    events: Value::Array(
                        self.events
                            .iter()
                            .skip(skip)
                            .take(2)
                            .map(|cwd| {
                                serde_json::json!({ "type": CHANGE_EVENT, "data": { "cwd": cwd } })
                            })
                            .collect(),
                    ),
                    total: None,
                })
            }

            fn append(&self, _id: &str, _cwd: &str) -> Result<(), String> {
                Ok(())
            }
        }

        let wd = WorkingDirectories::new(
            Arc::new(WindowedLog {
                events: vec!["/a", "/b", "/c"],
            }),
            Arc::new(LocalDirectoryLeg),
            Arc::new(FakeInject::default()),
            "/launch".to_owned(),
        );
        assert_eq!(wd.get("s1").expect("first"), "/b", "the first window");
        assert_eq!(
            wd.get("s1").expect("second"),
            "/c",
            "the watermark advanced by the window, so the third event arrives"
        );
        assert_eq!(wd.get("s1").expect("third"), "/c");
    }

    /// A session re-created under the same id starts a different log even
    /// when it is exactly as long as the one folded here: the previous
    /// incarnation's watermark must not be continued, or the new log's
    /// prefix would never be folded (the length-only check could not see
    /// this case).
    #[test]
    fn a_reincarnated_log_resets_the_fold_at_equal_length() {
        let (wd, log, _inject, _scratch) = domain(
            FakeLog::with_changes(&["/a", "/b"]),
            FakeInject::default(),
            &[],
        );
        assert_eq!(wd.get("s1").expect("first get"), "/b");
        // A different incarnation, same id, same length, different
        // content: the tail read past the old watermark would come back
        // empty and quietly keep "/b".
        log.reset_to(&["/x", "/y"]);
        assert_eq!(
            wd.get("s1").expect("after re-creation"),
            "/y",
            "the new incarnation's own events win over the old fold"
        );
    }

    /// A re-created session stores a different header `cwd` (the immutable
    /// header carries the original project). The recovery target must follow
    /// the NEW incarnation's header: a stale origin from the log that went
    /// away would refuse a recovery the new incarnation could complete.
    #[test]
    fn a_reincarnation_recovers_from_its_own_header_origin() {
        let (wd, log, _inject, scratch) =
            domain(FakeLog::default(), FakeInject::default(), &["here"]);
        // The first incarnation: header cwd is missing, and its log moved to
        // another missing directory, so the recovery target (the header
        // origin) is the only candidate and it is missing too -> refuse.
        log.set_header_cwd("/gone-one");
        log.reset_to(&["/gone-two"]);
        assert_eq!(
            wd.ensure("s1").unwrap_err(),
            "working-directory: directory does not exist: \"/gone-one\"",
            "the first incarnation refuses through its own origin"
        );
        // A re-created session under the same id: a NEW header cwd that
        // exists, and a fresh log whose latest value does not.
        log.set_header_cwd(&scratch.path("here"));
        log.reset_to(&["/gone-three"]);
        let ensured = wd
            .ensure("s1")
            .expect("the new incarnation's origin exists");
        assert_eq!(
            ensured,
            std::fs::canonicalize(scratch.path("here")).map_or_else(
                |_| scratch.path("here"),
                |path| path.to_string_lossy().into_owned()
            ),
            "the recovery follows the new incarnation's header origin, not the stale one"
        );
    }

    /// A resumed session over a fresh, shorter log restarts the fold
    /// instead of trusting the stale watermark: without the restart the
    /// owner would fold a tail that no longer lines up with its prefix.
    #[test]
    fn a_shorter_log_restarts_the_fold() {
        let (wd, log, _inject, _scratch) = domain(
            FakeLog::with_changes(&["/a", "/b"]),
            FakeInject::default(),
            &[],
        );
        assert_eq!(wd.get("s1").expect("first get"), "/b");
        assert_eq!(log.reads(), vec![0]);
        // The resume publishes a fresh one-event log under the same id.
        log.reset_to(&["/fresh"]);
        assert_eq!(
            wd.get("s1").expect("after resume"),
            "/fresh",
            "the fresh log's own state wins over the stale watermark"
        );
        assert_eq!(
            log.reads(),
            vec![0, 2, 0],
            "the reader detects the short log and re-reads from the start"
        );
    }
}
