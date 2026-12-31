// Rust guideline compliant 2026-12-31
//! Archive-triggered reclamation of checkouts this service created (dsh
//! `packages/experimental/worktree/src/archive.ts` 1:1).
//!
//! A `workspace/session-archived` event schedules one background attempt
//! for the first checkout the archived Session created itself; the
//! attempt is `retained` while any unarchived Session still refers to the
//! checkout or its Git state is ineligible, and `removed` after a
//! non-force `git worktree remove`. The branch and commits remain.
//! Unarchiving cancels an unadmitted removal and waits for an admitted
//! one; directory access into a checkout being removed is blocked until
//! the removal settles.

use std::collections::{HashMap, HashSet};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};

use fr_wire::services::worktrees::CreatedWorktree;
use serde::Serialize;
use serde_json::Value;

use crate::service::{CREATED_RECORD, path_within};

/// The event a cleanup attempt announces at admission and settlement
/// (dsh `worktree/cleanup`).
pub(crate) const CLEANUP_EVENT: &str = "worktree/cleanup";
/// The working-directory change event whose `data.cwd` advances a
/// Session's recorded directory.
const ROOT_CHANGE_EVENT: &str = "workspace-root/change";

/// Process-local state of one archive-triggered cleanup (dsh
/// `WorktreeCleanup`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub(crate) enum CleanupStatus {
    /// The background inspection has not settled yet.
    Scheduled,
    /// A use, policy, or Git state keeps the checkout.
    Retained,
    /// The checkout was removed with `git worktree remove`.
    Removed,
    /// Removal failed and may have left a partial directory.
    Failed,
}

/// One attempt's revision and status.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub(crate) struct WorktreeCleanup {
    /// Monotonic attempt number within this Host lifetime.
    pub(crate) revision: u64,
    /// The attempt's current state.
    pub(crate) status: CleanupStatus,
}

/// One checkout recorded in a Session log and whether the Session
/// created it itself rather than inheriting it in a fork prefix.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct WorktreeCreation {
    /// The recorded checkout.
    pub(crate) worktree: CreatedWorktree,
    /// False when the creation record lies in the inherited prefix.
    pub(crate) owned: bool,
}

/// The observed log facts cleanup reads for one Session.
#[derive(Debug, Clone)]
pub(crate) struct ObservedSession {
    /// The Session header document.
    pub(crate) header: Value,
    /// Exact fork-inherited event count.
    pub(crate) inherited_event_count: u64,
    /// The observed events filtered to the cleanup-relevant types.
    pub(crate) events: Vec<Value>,
}

/// The service operations reclamation needs; production binds them to
/// the outbound vtable and tests script them directly.
pub(crate) trait ReclamationHost: Send + Sync {
    /// Whether the deployment keeps every checkout on archive; read at
    /// each admission.
    fn retain_on_archive(&self) -> bool;

    /// Lists every stored Session header (including live pending ones).
    ///
    /// # Errors
    ///
    /// Returns the persistence refusal text.
    fn list_headers(&self) -> Result<Vec<Value>, String>;

    /// Reads one live Session's creation records only: `Ok(None)` when
    /// the Session is not live in this store.
    ///
    /// # Errors
    ///
    /// Returns the persistence refusal text.
    fn live_creations(&self, session_id: &str) -> Result<Option<Vec<WorktreeCreation>>, String>;

    /// Observes one live or cold Session without attaching or resuming
    /// it.
    ///
    /// # Errors
    ///
    /// Returns the persistence refusal text or the absent-session text.
    fn observe(&self, session_id: &str) -> Result<ObservedSession, String>;

    /// Inspects and, when eligible and admitted, removes the checkout
    /// without force; rejects on Git failure.
    ///
    /// # Errors
    ///
    /// Returns the inspection or removal refusal text.
    fn remove_checkout(
        &self,
        request: &CreatedWorktree,
        admit: &dyn Fn() -> bool,
        stopped: &AtomicBool,
    ) -> Result<bool, String>;

    /// Records one failure warning (the dsh logger.warn arm).
    fn warn(&self, message: &str);

    /// Emits one `worktree/cleanup` event.
    fn emit_cleanup(&self, session_id: &str, path: &str, cleanup: &WorktreeCleanup);
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

fn wait<'a, T>(condvar: &Condvar, guard: MutexGuard<'a, T>) -> MutexGuard<'a, T> {
    condvar.wait(guard).unwrap_or_else(PoisonError::into_inner)
}

/// Validates one `plugin:worktree/created` payload with the dsh strict
/// schema (exactly four non-empty strings, no extra keys).
fn parse_created(data: &Value) -> Option<CreatedWorktree> {
    let object = data.as_object()?;
    if object.len() != 4
        || ["path", "branch", "baseCommit", "repositoryRoot"]
            .iter()
            .any(|key| !object.contains_key(*key))
    {
        return None;
    }
    let field = |key: &str| -> Option<String> {
        object
            .get(key)
            .and_then(Value::as_str)
            .filter(|value| !value.is_empty())
            .map(str::to_owned)
    };
    Some(CreatedWorktree {
        path: field("path")?,
        branch: field("branch")?,
        base_commit: field("baseCommit")?,
        repository_root: field("repositoryRoot")?,
    })
}

/// Folds `plugin:worktree/created` records in log order; a record whose
/// payload fails validation is skipped, and records within the
/// fork-inherited prefix are references (`owned=false`), not creations
/// of this Session.
pub(crate) fn fold_creations(
    events: &[Value],
    inherited_event_count: u64,
) -> Vec<WorktreeCreation> {
    let mut creations = Vec::new();
    for event in events {
        if event.get("type").and_then(Value::as_str) != Some(CREATED_RECORD) {
            continue;
        }
        let Some(data) = event.get("data") else {
            continue;
        };
        let Some(worktree) = parse_created(data) else {
            continue;
        };
        let Some(seq) = event.get("seq").and_then(Value::as_u64) else {
            continue;
        };
        creations.push(WorktreeCreation {
            worktree,
            owned: seq >= inherited_event_count,
        });
    }
    creations
}

/// Folds the Session's committed directory: `header.cwd ?? null`
/// advanced by `workspace-root/change` events; the retired
/// `working-directory/change` is ignored. A Session with no recorded
/// directory works nowhere (never the deployment default).
pub(crate) fn fold_working_directory(header: &Value, events: &[Value]) -> Option<String> {
    let mut cwd = header.get("cwd").and_then(Value::as_str).map(str::to_owned);
    for event in events {
        if event.get("type").and_then(Value::as_str) != Some(ROOT_CHANGE_EVENT) {
            continue;
        }
        if let Some(next) = event.pointer("/data/cwd").and_then(Value::as_str) {
            cwd = Some(next.to_owned());
        }
    }
    cwd
}

/// Whether any subagent ancestor of `header`, followed through the
/// listed headers, is archived (visited guard terminates cycles; an
/// unknown parent is unarchived).
pub(crate) fn ancestor_archived(
    header: &Value,
    headers: &HashMap<String, Value>,
    archived: &HashSet<String>,
) -> bool {
    let Some(id) = header.get("id").and_then(Value::as_str) else {
        return false;
    };
    let mut visited = HashSet::new();
    visited.insert(id.to_owned());
    let mut current = header;
    loop {
        if current.get("origin").and_then(Value::as_str) != Some("subagent") {
            return false;
        }
        let Some(parent) = current
            .get("parentSession")
            .and_then(Value::as_str)
            .map(str::to_owned)
        else {
            return false;
        };
        if !visited.insert(parent.clone()) {
            return false;
        }
        if archived.contains(&parent) {
            return true;
        }
        let Some(next) = headers.get(&parent) else {
            return false;
        };
        current = next;
    }
}

/// One attempt's shared state.
#[derive(Debug)]
struct Attempt {
    revision: u64,
    status: Mutex<CleanupStatus>,
    cancelled: AtomicBool,
    worktree: Mutex<CreatedWorktree>,
    done: Mutex<bool>,
    done_cv: Condvar,
}

impl Attempt {
    const fn new(revision: u64) -> Self {
        Self {
            revision,
            status: Mutex::new(CleanupStatus::Scheduled),
            cancelled: AtomicBool::new(false),
            worktree: Mutex::new(empty_worktree()),
            done: Mutex::new(false),
            done_cv: Condvar::new(),
        }
    }

    fn set_candidate(&self, worktree: &CreatedWorktree) {
        *lock(&self.worktree) = worktree.clone();
    }

    fn path(&self) -> String {
        lock(&self.worktree).path.clone()
    }

    fn finish(&self, status: CleanupStatus) {
        *lock(&self.status) = status;
        Self::mark_done(self);
    }

    fn mark_done(&self) {
        *lock(&self.done) = true;
        self.done_cv.notify_all();
    }

    fn wait_done(&self) {
        let mut done = lock(&self.done);
        while !*done {
            done = wait(&self.done_cv, done);
        }
        drop(done);
    }
}

const fn empty_worktree() -> CreatedWorktree {
    CreatedWorktree {
        path: String::new(),
        branch: String::new(),
        base_commit: String::new(),
        repository_root: String::new(),
    }
}

/// Tracks one cleanup thread for disposal drain.
struct ActiveGuard {
    reclamation: Arc<Reclamation>,
}

impl Drop for ActiveGuard {
    fn drop(&mut self) {
        let mut active = lock(&self.reclamation.active);
        *active = active.saturating_sub(1);
        if *active == 0 {
            self.reclamation.active_cv.notify_all();
        }
    }
}

/// Owns pending cleanup, gates directory entry into a checkout being
/// removed, and drains before the service is released (dsh
/// `WorktreeReclamation`).
pub(crate) struct Reclamation {
    host: Arc<dyn ReclamationHost>,
    attempts: Mutex<HashMap<String, Arc<Attempt>>>,
    revision: AtomicU64,
    stopped: AtomicBool,
    active: Mutex<usize>,
    active_cv: Condvar,
    removing: Mutex<HashSet<String>>,
    removing_cv: Condvar,
    archived: Mutex<HashSet<String>>,
}

impl std::fmt::Debug for Reclamation {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Reclamation")
            .field("stopped", &self.stopped.load(Ordering::Acquire))
            .finish_non_exhaustive()
    }
}

impl Reclamation {
    /// Builds the reclamation over one host.
    pub(crate) fn new(host: Arc<dyn ReclamationHost>) -> Self {
        Self {
            host,
            attempts: Mutex::new(HashMap::new()),
            revision: AtomicU64::new(0),
            stopped: AtomicBool::new(false),
            active: Mutex::new(0),
            active_cv: Condvar::new(),
            removing: Mutex::new(HashSet::new()),
            removing_cv: Condvar::new(),
            archived: Mutex::new(HashSet::new()),
        }
    }

    /// Admits one durable archive: refreshes the local archive set from
    /// the event's snapshot (or the single id), then registers one
    /// background attempt for the Session's first own creation.
    pub(crate) fn on_archived(
        self: &Arc<Self>,
        session_id: &str,
        archived_session_ids: Option<&[String]>,
    ) {
        {
            let mut archived = lock(&self.archived);
            if let Some(ids) = archived_session_ids {
                archived.clear();
                archived.extend(ids.iter().cloned());
            }
            archived.insert(session_id.to_owned());
        }
        if self.stopped.load(Ordering::Acquire) || self.host.retain_on_archive() {
            return;
        }
        let known_owned: Option<Vec<WorktreeCreation>> = match self.host.live_creations(session_id)
        {
            Ok(Some(creations)) => {
                let owned: Vec<WorktreeCreation> = creations
                    .into_iter()
                    .filter(|creation| creation.owned)
                    .collect();
                if owned.is_empty() {
                    return;
                }
                Some(owned)
            }
            Ok(None) | Err(_) => None,
        };
        let revision = self.revision.fetch_add(1, Ordering::AcqRel) + 1;
        let attempt = Arc::new(Attempt::new(revision));
        let candidate = known_owned
            .as_ref()
            .and_then(|owned| owned.first())
            .map(|creation| creation.worktree.clone());
        if let Some(candidate) = &candidate {
            attempt.set_candidate(candidate);
        }
        lock(&self.attempts).insert(session_id.to_owned(), Arc::clone(&attempt));
        if let Some(candidate) = &candidate {
            self.emit_cleanup(
                session_id,
                &candidate.path,
                WorktreeCleanup {
                    revision,
                    status: CleanupStatus::Scheduled,
                },
            );
        }
        let guard = {
            let mut active = lock(&self.active);
            *active += 1;
            drop(active);
            ActiveGuard {
                reclamation: Arc::clone(self),
            }
        };
        let this = Arc::clone(self);
        let session = session_id.to_owned();
        let thread_attempt = Arc::clone(&attempt);
        let spawn = std::thread::Builder::new()
            .name("fr-worktree-archive".to_owned())
            .spawn(move || {
                let _guard = guard;
                this.run(&session, &thread_attempt, candidate);
            });
        if let Err(error) = spawn {
            let path = attempt.path();
            let message = format!(
                "Session {session_id} archived; cleanup of its worktree {path} failed and its branch was retained: {error}"
            );
            self.host.warn(&message);
            self.emit_cleanup(
                session_id,
                &path,
                WorktreeCleanup {
                    revision,
                    status: CleanupStatus::Failed,
                },
            );
            attempt.finish(CleanupStatus::Failed);
        }
    }

    /// Cancels an unadmitted cleanup of the Session and waits for the
    /// current attempt to settle; removes the attempt and the archived
    /// id. A missing attempt still removes the archived id.
    pub(crate) fn on_unarchiving(&self, session_id: &str) {
        let attempt = lock(&self.attempts).get(session_id).cloned();
        if let Some(attempt) = &attempt {
            attempt.cancelled.store(true, Ordering::Release);
            attempt.wait_done();
            let mut attempts = lock(&self.attempts);
            if attempts
                .get(session_id)
                .is_some_and(|current| Arc::ptr_eq(current, attempt))
            {
                attempts.remove(session_id);
            }
        }
        lock(&self.archived).remove(session_id);
    }

    /// Reads the most recent attempt, optionally waiting for one exact
    /// revision to settle (dsh `cleanupOf`). Waiting never starts an
    /// attempt.
    pub(crate) fn cleanup_of(
        &self,
        session_id: &str,
        revision: Option<u64>,
    ) -> Option<WorktreeCleanup> {
        let attempt = lock(&self.attempts).get(session_id).cloned()?;
        if let Some(wanted) = revision
            && wanted != attempt.revision
        {
            return None;
        }
        if revision.is_some() {
            attempt.wait_done();
        }
        if self.stopped.load(Ordering::Acquire)
            || !lock(&self.attempts)
                .get(session_id)
                .is_some_and(|current| Arc::ptr_eq(current, &attempt))
        {
            return None;
        }
        Some(WorktreeCleanup {
            revision: attempt.revision,
            status: *lock(&attempt.status),
        })
    }

    /// Aborts every attempt, wakes waiters, and waits for every cleanup
    /// thread to leave the vtable (dsh disposal effect).
    pub(crate) fn dispose(&self) {
        self.stopped.store(true, Ordering::Release);
        let attempts: Vec<Arc<Attempt>> = lock(&self.attempts).values().cloned().collect();
        for attempt in &attempts {
            attempt.cancelled.store(true, Ordering::Release);
        }
        self.removing_cv.notify_all();
        {
            let mut active = lock(&self.active);
            while *active > 0 {
                active = wait(&self.active_cv, active);
            }
            drop(active);
        }
        lock(&self.attempts).clear();
        for attempt in &attempts {
            attempt.mark_done();
        }
        lock(&self.archived).clear();
        lock(&self.removing).clear();
        self.removing_cv.notify_all();
    }

    /// The local archive-set snapshot (test inspection only).
    #[cfg(test)]
    pub(crate) fn archived_ids(&self) -> Vec<String> {
        let mut ids: Vec<String> = lock(&self.archived).iter().cloned().collect();
        ids.sort();
        ids
    }

    fn emit_cleanup(&self, session_id: &str, path: &str, cleanup: WorktreeCleanup) {
        self.host.emit_cleanup(session_id, path, &cleanup);
    }

    fn run(&self, session_id: &str, attempt: &Attempt, known: Option<CreatedWorktree>) {
        if self.stopped.load(Ordering::Acquire) {
            attempt.finish(CleanupStatus::Retained);
            return;
        }
        let candidate = if let Some(candidate) = known {
            candidate
        } else {
            let observed = match self.host.observe(session_id) {
                Ok(observed) => observed,
                Err(error) => {
                    let path = attempt.path();
                    self.warn_failure(session_id, &path, &error);
                    self.emit_cleanup(
                        session_id,
                        &path,
                        WorktreeCleanup {
                            revision: attempt.revision,
                            status: CleanupStatus::Failed,
                        },
                    );
                    attempt.finish(CleanupStatus::Failed);
                    return;
                }
            };
            let owned: Vec<WorktreeCreation> =
                fold_creations(&observed.events, observed.inherited_event_count)
                    .into_iter()
                    .filter(|creation| creation.owned)
                    .collect();
            let Some(first) = owned.first() else {
                self.remove_attempt(session_id, attempt);
                attempt.mark_done();
                return;
            };
            attempt.set_candidate(&first.worktree);
            self.emit_cleanup(
                session_id,
                &first.worktree.path,
                WorktreeCleanup {
                    revision: attempt.revision,
                    status: CleanupStatus::Scheduled,
                },
            );
            first.worktree.clone()
        };
        let status =
            if attempt.cancelled.load(Ordering::Acquire) || self.stopped.load(Ordering::Acquire) {
                CleanupStatus::Retained
            } else {
                match self.unused(&candidate, Some(session_id)) {
                    Ok(false) => CleanupStatus::Retained,
                    Ok(true) => match self.remove_locked(&candidate, attempt) {
                        Ok(true) => CleanupStatus::Removed,
                        Ok(false) => CleanupStatus::Retained,
                        Err(error) => {
                            self.warn_failure(session_id, &candidate.path, &error);
                            CleanupStatus::Failed
                        }
                    },
                    Err(error) => {
                        self.warn_failure(session_id, &candidate.path, &error);
                        CleanupStatus::Failed
                    }
                }
            };
        self.emit_cleanup(
            session_id,
            &candidate.path,
            WorktreeCleanup {
                revision: attempt.revision,
                status,
            },
        );
        attempt.finish(status);
    }

    fn warn_failure(&self, session_id: &str, path: &str, error: &str) {
        self.host.warn(&format!(
            "Session {session_id} archived; cleanup of its worktree {path} failed and its branch was retained: {error}"
        ));
    }

    fn remove_attempt(&self, session_id: &str, attempt: &Attempt) {
        let mut attempts = lock(&self.attempts);
        if attempts
            .get(session_id)
            .is_some_and(|current| std::ptr::eq(Arc::as_ptr(current), attempt))
        {
            attempts.remove(session_id);
        }
    }

    /// Whether no unarchived Session still refers to the checkout: by a
    /// recorded creation (inherited or own) or by a working directory
    /// inside it. A Session beneath an archived subagent ancestor counts
    /// as archived.
    fn unused(
        &self,
        worktree: &CreatedWorktree,
        archiving_id: Option<&str>,
    ) -> Result<bool, String> {
        if self.stopped.load(Ordering::Acquire) {
            return Ok(false);
        }
        let headers = self.host.list_headers()?;
        let mut by_id: HashMap<String, Value> = HashMap::new();
        for header in &headers {
            if let Some(id) = header.get("id").and_then(Value::as_str) {
                by_id.insert(id.to_owned(), header.clone());
            }
        }
        let mut archived = lock(&self.archived).clone();
        if let Some(id) = archiving_id {
            archived.insert(id.to_owned());
        }
        for header in &headers {
            let Some(id) = header.get("id").and_then(Value::as_str) else {
                continue;
            };
            if archived.contains(id) || ancestor_archived(header, &by_id, &archived) {
                continue;
            }
            let observed = self.host.observe(id)?;
            if let Some(cwd) = fold_working_directory(&observed.header, &observed.events)
                && path_within(&worktree.path, &cwd)
            {
                return Ok(false);
            }
            let creations = fold_creations(&observed.events, observed.inherited_event_count);
            if creations
                .iter()
                .any(|creation| creation.worktree.path == worktree.path)
            {
                return Ok(false);
            }
            if self.stopped.load(Ordering::Acquire) {
                return Ok(false);
            }
        }
        Ok(true)
    }

    /// Removes under the checkout's path lock after a second use check.
    ///
    /// Concurrent cleanups of the same path serialize on the path set;
    /// the entry is released when the removal operation settles.
    fn remove_locked(&self, worktree: &CreatedWorktree, attempt: &Attempt) -> Result<bool, String> {
        {
            let mut removing = lock(&self.removing);
            while removing.contains(&worktree.path) {
                removing = wait(&self.removing_cv, removing);
                if self.stopped.load(Ordering::Acquire) {
                    return Ok(false);
                }
            }
            removing.insert(worktree.path.clone());
        }
        let outcome = (|| -> Result<bool, String> {
            if attempt.cancelled.load(Ordering::Acquire) || self.stopped.load(Ordering::Acquire) {
                return Ok(false);
            }
            if !self.unused(worktree, None)? {
                return Ok(false);
            }
            self.host.remove_checkout(
                worktree,
                &|| {
                    !attempt.cancelled.load(Ordering::Acquire)
                        && !self.stopped.load(Ordering::Acquire)
                },
                &self.stopped,
            )
        })();
        {
            let mut removing = lock(&self.removing);
            removing.remove(&worktree.path);
            self.removing_cv.notify_all();
            drop(removing);
        }
        outcome
    }
}
