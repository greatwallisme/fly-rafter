// Rust guideline compliant 2026-10-31
//! The owner-scoped persistent PTY registry (the dsh `TerminalSessionService`,
//! `packages/terminal/terminal/src/index.ts`).
//!
//! Backends own terminal mechanics while the registry owns ids, publication,
//! authorization, and awaited cleanup: backend types register into an
//! insertion-order table, sessions mint `pty-<n>` ids, every session is
//! scoped to one owner, and spawn runs behind the strict fence sequence
//! (active check, owner liveness, backend lookup, name reservation, pending
//! reservation, backend setup, disposing/owner re-check, publish-or-rollback).
//!
//! Synchronous-port deviations, all recorded against the dsh source:
//! - The dsh `AbortController` interrupts an in-flight backend setup. The fr
//!   backend spawn is synchronous, so [`TerminalRegistry::dispose_all`] and
//!   [`TerminalRegistry::dispose_owned`] wait for the pending-spawn fence to
//!   settle on a condvar; a late publication is rejected by the
//!   disposing/owner re-checks and rolled back. The backend contract bounds
//!   its own setup (the session startup-readiness timeout).
//! - The dsh backend spawn receives an abort signal. [`BackendSpawnSpec`]
//!   carries none: a synchronous backend could not honor it.
//! - The dsh per-owner cleanup effects run inside `disposeAll`. The fr owner
//!   teardown calls [`TerminalRegistry::dispose_owned`] through the agent
//!   service wiring (Phase 16e batch 3), which is observably identical: at
//!   `disposeAll` time those cleanups are no-ops because sessions and pending
//!   spawns are already swept.
//!
//! [`TerminalRegistry::has_owner_activity`] spans the entire spawn-to-close
//! interval with no publication gap; it is the enforcement criterion for the
//! sandbox-mode fence wired in batch 3.

use std::collections::{HashMap, HashSet};
use std::fmt;
use std::sync::{Arc, Condvar, Mutex, MutexGuard};
use std::time::{Duration, Instant};

use crate::recover;
use crate::terminal_session::{CloseSlot, ReadPage, SendOperation, SessionStatus, wait_close};

/// The bound on awaiting one pending spawn's settlement during a dispose
/// drain. The backend contract bounds its own setup (the session
/// startup-readiness timeout); this outer bound covers the case where even
/// that never reports (a PTY open wedged in the kernel), so the drain can
/// name the runaway spawn and return instead of parking the caller — and
/// the instance lock it holds — forever.
const SETTLE_BUDGET: Duration = Duration::from_secs(30);

/// The machine-routable PTY service failures (the dsh `TerminalErrorCode`;
/// the variants serialize verbatim over the wire).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TerminalErrorCode {
    /// A backend of the requested type is already registered.
    DuplicateBackend,
    /// The requested owner-local session name is taken.
    DuplicateName,
    /// The session belongs to a different owner.
    ForeignSession,
    /// No backend is registered for the requested type.
    NoBackend,
    /// The session id is unknown to the registry.
    NoSession,
    /// The owning agent is not live.
    OwnerNotLive,
    /// The session already carries an interactive send.
    SendActive,
    /// The service is disposing.
    ServiceDisposing,
}

impl TerminalErrorCode {
    /// The verbatim wire code.
    #[must_use]
    pub const fn as_str(&self) -> &'static str {
        match self {
            Self::DuplicateBackend => "DUPLICATE_BACKEND",
            Self::DuplicateName => "DUPLICATE_NAME",
            Self::ForeignSession => "FOREIGN_SESSION",
            Self::NoBackend => "NO_BACKEND",
            Self::NoSession => "NO_SESSION",
            Self::OwnerNotLive => "OWNER_NOT_LIVE",
            Self::SendActive => "SEND_ACTIVE",
            Self::ServiceDisposing => "SERVICE_DISPOSING",
        }
    }
}

/// One registry failure.
///
/// The dsh `TerminalError`, plain errors, and `AggregateError` fold into one
/// shape: a coded failure carries a code, a plain failure carries none, and
/// an aggregated failure lists its causes.
#[derive(Debug, Clone)]
pub struct TerminalFailure {
    /// The failure text.
    pub message: String,
    /// The machine-routable code, absent for plain failures.
    pub code: Option<TerminalErrorCode>,
    /// The nested failure texts of an aggregated failure.
    pub causes: Vec<String>,
}

impl TerminalFailure {
    /// One coded failure.
    #[must_use]
    pub const fn terminal(code: TerminalErrorCode, message: String) -> Self {
        Self {
            message,
            code: Some(code),
            causes: Vec::new(),
        }
    }

    /// One uncoded failure (the dsh plain `Error`).
    #[must_use]
    pub const fn plain(message: String) -> Self {
        Self {
            message,
            code: None,
            causes: Vec::new(),
        }
    }

    /// One aggregated failure (the dsh `AggregateError`).
    #[must_use]
    pub fn aggregate(message: &str, causes: Vec<String>) -> Self {
        Self {
            message: message.to_owned(),
            code: None,
            causes,
        }
    }
}

impl fmt::Display for TerminalFailure {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.message)
    }
}

/// The spawn request for one owner-scoped session (the dsh
/// `TerminalSpawnRequest`).
#[derive(Debug, Clone)]
pub struct SpawnRequest {
    /// The backend type to spawn under.
    pub backend_type: String,
    /// The optional owner-local session name.
    pub name: Option<String>,
    /// The optional working directory.
    pub cwd: Option<String>,
    /// Whether this is a user-facing interactive terminal (real TERM/pagers).
    pub interactive: bool,
}

/// One published PTY session snapshot (the dsh `TerminalSessionSnapshot`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TerminalSessionSnapshot {
    /// The registry-minted session id.
    pub session_id: String,
    /// The owner-local name, when the session carries one.
    pub name: Option<String>,
    /// The backend type the session spawned under.
    pub backend_type: String,
    /// The provider process id, when the backend reports one.
    pub pid: Option<u32>,
    /// The top-level session status.
    pub status: SessionStatus,
    /// Who can write to the session now, when the backend reports it
    /// (the dsh `TerminalSessionSnapshot.control`).
    pub control: Option<String>,
}

/// The spawn outcome for one newly published session (the dsh
/// `TerminalSpawnResult`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TerminalSpawnResult {
    /// The registry-minted session id.
    pub session_id: String,
    /// The owner-local name, when the request carried one.
    pub name: Option<String>,
    /// The backend type the session spawned under.
    pub backend_type: String,
    /// The provider process id, when the backend reports one.
    pub pid: Option<u32>,
    /// The top-level session status.
    pub status: SessionStatus,
    /// Who can write to the session now, when the backend reports it.
    pub control: Option<String>,
    /// The captured startup output.
    pub motd: String,
}

/// One backend-session error carrying the cleanup secondary error (the dsh
/// `TerminalBackendCleanupError` folds into the same shape).
#[derive(Debug, Clone)]
pub struct BackendSpawnError {
    /// The setup failure text.
    pub message: String,
    /// The cleanup failure text, when the backend's own cleanup also failed.
    pub cleanup: Option<String>,
}

/// The backend-facing spawn request (the dsh `TerminalBackendSpawnSpec`;
/// the dsh abort-signal field is absent — see the module deviations).
#[derive(Debug, Clone)]
pub struct BackendSpawnSpec {
    /// The registry-minted session id.
    pub session_id: String,
    /// The owning agent id.
    pub owner: String,
    /// The backend type the session spawns under.
    pub backend_type: String,
    /// The optional owner-local session name.
    pub name: Option<String>,
    /// The optional working directory.
    pub cwd: Option<String>,
    /// Whether this is a user-facing interactive terminal (real TERM/pagers).
    pub interactive: bool,
}

/// One replaceable PTY backend (the dsh `TerminalBackend`).
pub trait TerminalBackend: Send + Sync {
    /// The unique non-empty backend type.
    #[must_use]
    fn backend_type(&self) -> &str;

    /// Creates one session and completes its startup sequence.
    ///
    /// # Errors
    ///
    /// Returns the setup failure, optionally carrying the cleanup secondary
    /// error.
    fn spawn(&self, spec: &BackendSpawnSpec) -> Result<Arc<dyn BackendSession>, BackendSpawnError>;
}

/// One backend-owned live session (the dsh `TerminalBackendSession`).
///
/// The host-exit supertrait is the dsh `terminateForHostExit` obligation:
/// the process-exit handler needs a synchronous force-stop for every live
/// session, independent of the graceful close ladder.
pub trait BackendSession: Send + Sync + crate::host_exit::HostExitTarget {
    /// The provider process id, when the backend reports one.
    #[must_use]
    fn pid(&self) -> Option<u32>;

    /// Who can write to the session now, when this backend lets the user
    /// take it over from its owner (the dsh `TerminalSessionControl`).
    fn control(&self) -> Option<String> {
        None
    }

    /// The top-level session status.
    #[must_use]
    fn status(&self) -> SessionStatus;

    /// The captured startup output.
    #[must_use]
    fn motd(&self) -> String;

    /// One bounded scrollback page.
    ///
    /// # Errors
    ///
    /// Returns the backend's read validation text.
    fn read(&self, offset: Option<usize>, count: Option<usize>) -> Result<ReadPage, String>;

    /// Returns the retained raw PTY transcript and its total byte count.
    fn raw_snapshot(&self) -> Option<(String, u64)> {
        None
    }

    /// Returns raw PTY bytes after `offset`, flagging buffer eviction.
    fn raw_since(&self, _offset: u64) -> Option<(String, u64, bool)> {
        None
    }

    /// Delivers one allowed signal to the foreground group.
    ///
    /// # Errors
    ///
    /// Returns the backend's delivery failure text.
    fn signal(&self, name: &str) -> Result<i64, String>;

    /// Writes raw interactive input without claiming the prompt-oriented send slot.
    ///
    /// # Errors
    ///
    /// Returns the backend's process-state or PTY input failure text.
    fn write_input(&self, text: &str) -> Result<(), String>;

    /// Starts one exclusive interactive send.
    ///
    /// # Errors
    ///
    /// Returns the backend's rejection text.
    fn start_send(self: Arc<Self>, text: &str, submit: bool) -> Result<Arc<SendOperation>, String>;

    /// Resizes the terminal window (the browser attach band; the dsh
    /// handle resize face).
    ///
    /// # Errors
    ///
    /// Returns the backend's resize failure text.
    fn resize(&self, cols: u16, rows: u16) -> Result<(), String>;

    /// Closes the session idempotently behind its fence.
    ///
    /// Returns the fence promptly; the settle rides the slot, so a slow
    /// backend close never stalls registry callers under the state lock.
    fn close(self: Arc<Self>, reason: &str) -> Arc<CloseSlot>;
}

/// One published session row.
struct SessionRecord {
    id: String,
    owner: String,
    name: Option<String>,
    backend_type: String,
    session: Arc<dyn BackendSession>,
    active: Option<Arc<SendOperation>>,
    closing: Option<Arc<CloseSlot>>,
}

/// One close sweep target (the session id, session, and live close fence).
type CloseTarget = (String, Arc<dyn BackendSession>, Option<Arc<CloseSlot>>);

/// One unpublished spawn row (the dsh `PendingSpawn`; the abort controller
/// folds into the synchronous `aborted` slot).
struct PendingSpawn {
    token: u64,
    owner: String,
    aborted: Option<TerminalFailure>,
    settled: bool,
    cleanup_failure: Option<String>,
}

/// The guarded registry state.
struct RegistryState {
    backends: Vec<(String, Arc<dyn TerminalBackend>)>,
    sessions: Vec<SessionRecord>,
    reserved_names: HashMap<String, HashSet<String>>,
    pending: Vec<PendingSpawn>,
    disposed_owners: HashSet<String>,
    next_id: u64,
    next_token: u64,
    disposing: bool,
}

impl RegistryState {
    fn assert_active(&self) -> Result<(), TerminalFailure> {
        if self.disposing {
            return Err(TerminalFailure::terminal(
                TerminalErrorCode::ServiceDisposing,
                "PTY service is disposing".to_owned(),
            ));
        }
        Ok(())
    }

    fn expect_owned(
        &mut self,
        owner: &str,
        session_id: &str,
    ) -> Result<&mut SessionRecord, TerminalFailure> {
        let Some(record) = self
            .sessions
            .iter_mut()
            .find(|record| record.id == session_id)
        else {
            return Err(TerminalFailure::terminal(
                TerminalErrorCode::NoSession,
                format!("unknown PTY session {session_id}"),
            ));
        };
        if record.owner != owner {
            return Err(TerminalFailure::terminal(
                TerminalErrorCode::ForeignSession,
                format!("PTY session {session_id} belongs to another agent"),
            ));
        }
        Ok(record)
    }

    fn snapshot(record: &SessionRecord) -> TerminalSessionSnapshot {
        TerminalSessionSnapshot {
            session_id: record.id.clone(),
            name: record.name.clone(),
            backend_type: record.backend_type.clone(),
            pid: record.session.pid(),
            status: record.session.status(),
            control: record.session.control(),
        }
    }

    fn reserve_spawn(&mut self, owner: &str) -> u64 {
        self.next_token += 1;
        let token = self.next_token;
        self.pending.push(PendingSpawn {
            token,
            owner: owner.to_owned(),
            aborted: None,
            settled: false,
            cleanup_failure: None,
        });
        token
    }

    fn release_spawn(&mut self, token: u64, cleanup_failure: Option<String>) {
        // A cleanup failure stays enlisted until the next dispose sweep
        // collects it (the dsh release shape).
        let retained = cleanup_failure.is_some();
        if let Some(pending) = self
            .pending
            .iter_mut()
            .find(|pending| pending.token == token)
        {
            pending.cleanup_failure = cleanup_failure;
            pending.settled = true;
        }
        if !retained {
            self.pending.retain(|pending| pending.token != token);
        }
    }

    fn release_name(&mut self, owner: &str, name: Option<&str>) {
        let Some(name) = name else {
            return;
        };
        if let Some(reserved) = self.reserved_names.get_mut(owner) {
            reserved.remove(name);
            if reserved.is_empty() {
                self.reserved_names.remove(owner);
            }
        }
    }
}

/// The in-process registry for replaceable PTY backends and owner-scoped
/// sessions (the dsh `TerminalSessionService`).
pub struct TerminalRegistry {
    /// The injected owner-liveness closure (supplied by the agent service
    /// wiring; the dsh exact-Agent identity check).
    owner_live: Box<dyn Fn(&str) -> bool + Send + Sync>,
    /// The guarded registry state.
    state: Mutex<RegistryState>,
    /// Wakeups for pending-spawn settlement (outside the guarded struct so
    /// the condvar borrow never aliases the guard).
    settled_ready: Condvar,
    /// The operator diagnostic sink for contained lifecycle failures (the
    /// plugin shell installs stderr; tests install a capture).
    warn: Box<dyn Fn(String) + Send + Sync>,
    /// The bound on awaiting one pending spawn's settlement (see
    /// [`SETTLE_BUDGET`]); injectable so a test can prove the bound without
    /// waiting out the production value.
    settle_budget: Duration,
}

impl fmt::Debug for TerminalRegistry {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("TerminalRegistry").finish_non_exhaustive()
    }
}

/// The validated spawn reservation carried across the unlocked backend setup.
struct PreparedSpawn {
    backend: Arc<dyn TerminalBackend>,
    token: u64,
    session_id: String,
}

impl TerminalRegistry {
    /// Builds one registry over the injected owner-liveness closure.
    #[must_use]
    pub fn new(owner_live: Box<dyn Fn(&str) -> bool + Send + Sync>) -> Self {
        Self {
            owner_live,
            state: Mutex::new(RegistryState {
                backends: Vec::new(),
                sessions: Vec::new(),
                reserved_names: HashMap::new(),
                pending: Vec::new(),
                disposed_owners: HashSet::new(),
                next_id: 0,
                next_token: 0,
                disposing: false,
            }),
            settled_ready: Condvar::new(),
            warn: Box::new(|message| eprintln!("{message}")),
            settle_budget: SETTLE_BUDGET,
        }
    }

    /// Installs the diagnostic sink for contained lifecycle failures.
    #[must_use]
    pub fn with_warn(mut self, warn: Box<dyn Fn(String) + Send + Sync>) -> Self {
        self.warn = warn;
        self
    }

    /// Overrides the pending-spawn settlement bound (test support).
    #[cfg(test)]
    pub(crate) const fn with_settle_budget(mut self, budget: Duration) -> Self {
        self.settle_budget = budget;
        self
    }

    fn lock(&self) -> MutexGuard<'_, RegistryState> {
        recover(&self.state)
    }

    /// Reads the disposing flag (test support for the mid-flight dispose).
    #[cfg(test)]
    pub(crate) fn lock_disposing_for_test(&self) -> bool {
        self.lock().disposing
    }

    /// Counts the enlisted pending spawns (test support).
    #[cfg(test)]
    pub(crate) fn pending_len_for_test(&self) -> usize {
        self.lock().pending.len()
    }

    /// Reads whether one session's closing fence is armed (test support).
    #[cfg(test)]
    pub(crate) fn closing_fence_for_test(&self, owner: &str, session_id: &str) -> bool {
        self.lock()
            .sessions
            .iter()
            .find(|record| record.id == session_id && record.owner == owner)
            .is_some_and(|record| record.closing.is_some())
    }

    fn owner_is_live(&self, state: &RegistryState, owner: &str) -> bool {
        !state.disposed_owners.contains(owner) && (self.owner_live)(owner)
    }

    fn ensure_owner_live(&self, state: &RegistryState, owner: &str) -> Result<(), TerminalFailure> {
        if !self.owner_is_live(state, owner) {
            return Err(TerminalFailure::terminal(
                TerminalErrorCode::OwnerNotLive,
                format!("agent \"{owner}\" is not the registered PTY owner"),
            ));
        }
        Ok(())
    }

    fn reserve_name(
        state: &mut RegistryState,
        owner: &str,
        name: Option<&str>,
    ) -> Result<(), TerminalFailure> {
        let Some(name) = name else {
            return Ok(());
        };
        if state
            .sessions
            .iter()
            .any(|record| record.owner == owner && record.name.as_deref() == Some(name))
        {
            return Err(TerminalFailure::terminal(
                TerminalErrorCode::DuplicateName,
                format!("PTY session name \"{name}\" already exists for this owner"),
            ));
        }
        let reserved = state.reserved_names.entry(owner.to_owned()).or_default();
        if reserved.contains(name) {
            return Err(TerminalFailure::terminal(
                TerminalErrorCode::DuplicateName,
                format!("PTY session name \"{name}\" is already being created"),
            ));
        }
        reserved.insert(name.to_owned());
        Ok(())
    }

    /// Registers one backend type for this effect scope.
    ///
    /// # Errors
    ///
    /// Returns the plain empty-type text and the coded duplicate-backend
    /// text.
    pub fn register_backend(
        &self,
        backend: Arc<dyn TerminalBackend>,
    ) -> Result<(), TerminalFailure> {
        if backend.backend_type().is_empty() {
            return Err(TerminalFailure::plain(
                "pty backend type must be non-empty".to_owned(),
            ));
        }
        let backend_type = backend.backend_type().to_owned();
        {
            let mut state = self.lock();
            if state
                .backends
                .iter()
                .any(|(existing, _)| existing == &backend_type)
            {
                return Err(TerminalFailure::terminal(
                    TerminalErrorCode::DuplicateBackend,
                    format!("a PTY backend named \"{backend_type}\" is already registered"),
                ));
            }
            state.backends.push((backend_type, backend));
        }
        Ok(())
    }

    /// Removes exactly this backend contribution (the dsh disposer).
    pub fn unregister_backend(&self, backend: &Arc<dyn TerminalBackend>) {
        let mut state = self.lock();
        if let Some(position) = state
            .backends
            .iter()
            .position(|(_, registered)| Arc::ptr_eq(registered, backend))
        {
            state.backends.remove(position);
        }
    }

    /// Lists registered backend types in registration order.
    #[must_use]
    pub fn list_backends(&self) -> Vec<String> {
        self.lock()
            .backends
            .iter()
            .map(|(backend_type, _)| backend_type.clone())
            .collect()
    }

    /// Creates and publishes one owner-scoped session after backend setup
    /// succeeds.
    ///
    /// # Errors
    ///
    /// Returns the coded registry failures and the rollback aggregates.
    pub fn spawn(
        &self,
        owner: &str,
        request: &SpawnRequest,
    ) -> Result<TerminalSpawnResult, TerminalFailure> {
        let prepared = self.prepare_spawn(owner, request)?;
        let spawned = prepared.backend.spawn(&BackendSpawnSpec {
            session_id: prepared.session_id.clone(),
            owner: owner.to_owned(),
            backend_type: request.backend_type.clone(),
            name: request.name.clone(),
            cwd: request.cwd.clone(),
            interactive: request.interactive,
        });
        match spawned {
            Ok(session) => {
                // The host-exit registration: if the graceful shutdown grace
                // expires before this PTY closes, the process-exit handler
                // SIGKILLs the session's tree (the dsh terminal
                // `terminateForHostExit`). The close sweep retires it.
                let target: Arc<dyn crate::host_exit::HostExitTarget> =
                    Arc::<dyn BackendSession>::clone(&session);
                if let Some(pid) = session.pid() {
                    #[expect(
                        clippy::cast_possible_wrap,
                        reason = "the shell pid fits i32 on every kernel that hands out pids"
                    )]
                    crate::host_exit::register(pid as i32, target);
                }
                self.publish_spawn(owner, request, &prepared, session)
            }
            Err(error) => Err(self.fail_spawn(owner, request, &prepared, &error)),
        }
    }

    /// Validates the request and takes the name and pending-spawn
    /// reservations under the state lock (the dsh pre-setup sequence).
    fn prepare_spawn(
        &self,
        owner: &str,
        request: &SpawnRequest,
    ) -> Result<PreparedSpawn, TerminalFailure> {
        let backend_type = request.backend_type.clone();
        let empty_name = request.name.as_ref().is_some_and(String::is_empty);
        let mut state = self.lock();
        state.assert_active()?;
        self.ensure_owner_live(&state, owner)?;
        let backend = state
            .backends
            .iter()
            .find_map(|(existing, provider)| {
                (existing == &backend_type).then(|| Arc::clone(provider))
            })
            .ok_or_else(|| {
                TerminalFailure::terminal(
                    TerminalErrorCode::NoBackend,
                    format!("no PTY backend registered for \"{backend_type}\""),
                )
            })?;
        if empty_name {
            return Err(TerminalFailure::plain(
                "PTY session name must be non-empty".to_owned(),
            ));
        }
        Self::reserve_name(&mut state, owner, request.name.as_deref())?;
        let token = state.reserve_spawn(owner);
        state.next_id += 1;
        let session_id = format!("pty-{}", state.next_id);
        drop(state);
        Ok(PreparedSpawn {
            backend,
            token,
            session_id,
        })
    }

    /// Re-checks the fences and publishes the session, or rolls the
    /// unpublished session back (the dsh post-setup sequence).
    fn publish_spawn(
        &self,
        owner: &str,
        request: &SpawnRequest,
        prepared: &PreparedSpawn,
        session: Arc<dyn BackendSession>,
    ) -> Result<TerminalSpawnResult, TerminalFailure> {
        let failure = {
            let state = self.lock();
            state
                .pending
                .iter()
                .find(|pending| pending.token == prepared.token)
                .and_then(|pending| pending.aborted.clone())
                .or_else(|| {
                    state.disposing.then(|| {
                        TerminalFailure::terminal(
                            TerminalErrorCode::ServiceDisposing,
                            "PTY service is disposing".to_owned(),
                        )
                    })
                })
                .or_else(|| {
                    (!self.owner_is_live(&state, owner)).then(|| {
                        TerminalFailure::terminal(
                            TerminalErrorCode::OwnerNotLive,
                            "PTY owner is no longer live".to_owned(),
                        )
                    })
                })
        };
        let Some(failure) = failure else {
            let result = TerminalSpawnResult {
                session_id: prepared.session_id.clone(),
                name: request.name.clone(),
                backend_type: request.backend_type.clone(),
                pid: session.pid(),
                status: session.status(),
                control: session.control(),
                motd: session.motd(),
            };
            {
                let mut state = self.lock();
                state.sessions.push(SessionRecord {
                    id: prepared.session_id.clone(),
                    owner: owner.to_owned(),
                    name: request.name.clone(),
                    backend_type: request.backend_type.clone(),
                    session,
                    active: None,
                    closing: None,
                });
                state.release_spawn(prepared.token, None);
                state.release_name(owner, request.name.as_deref());
            }
            self.settled_ready.notify_all();
            return Ok(result);
        };
        let rollback = rollback_session(&session);
        {
            let mut state = self.lock();
            state.release_spawn(prepared.token, rollback.clone());
            state.release_name(owner, request.name.as_deref());
        }
        self.settled_ready.notify_all();
        match rollback {
            Some(close_error) => Err(TerminalFailure::aggregate(
                "PTY spawn and rollback both failed",
                vec![failure.message, close_error],
            )),
            None => Err(failure),
        }
    }

    /// Releases the reservations after a failed backend setup, with the
    /// reservation-abort reason taking failure priority (the dsh catch).
    fn fail_spawn(
        &self,
        owner: &str,
        request: &SpawnRequest,
        prepared: &PreparedSpawn,
        error: &BackendSpawnError,
    ) -> TerminalFailure {
        let failure = {
            let mut state = self.lock();
            let failure = state
                .pending
                .iter()
                .find(|pending| pending.token == prepared.token)
                .and_then(|pending| pending.aborted.clone())
                .unwrap_or_else(|| TerminalFailure::plain(error.message.clone()));
            state.release_spawn(prepared.token, error.cleanup.clone());
            state.release_name(owner, request.name.as_deref());
            failure
        };
        self.settled_ready.notify_all();
        failure
    }

    /// Tests whether an owner holds a published session or an unpublished
    /// spawn (the sandbox-mode fence enforcement criterion).
    #[must_use]
    pub fn has_owner_activity(&self, owner: &str) -> bool {
        let state = self.lock();
        state.pending.iter().any(|pending| pending.owner == owner)
            || state.sessions.iter().any(|record| record.owner == owner)
    }

    /// Starts one exclusive interactive send.
    ///
    /// # Errors
    ///
    /// Returns the ownership, closing-fence, and exclusive-send failures.
    pub fn start_send(
        &self,
        owner: &str,
        session_id: &str,
        text: &str,
        submit: bool,
    ) -> Result<Arc<SendOperation>, TerminalFailure> {
        let operation = {
            let mut state = self.lock();
            let record = state.expect_owned(owner, session_id)?;
            if record.closing.is_some() {
                return Err(TerminalFailure::plain(format!(
                    "PTY session {session_id} is closing"
                )));
            }
            if record
                .active
                .as_ref()
                .is_some_and(|operation| !operation.is_settled())
            {
                return Err(TerminalFailure::terminal(
                    TerminalErrorCode::SendActive,
                    format!("PTY session {session_id} already has an active send"),
                ));
            }
            let operation = Arc::clone(&record.session)
                .start_send(text, submit)
                .map_err(TerminalFailure::plain)?;
            record.active = Some(Arc::clone(&operation));
            drop(state);
            operation
        };
        Ok(operation)
    }

    /// Reads the current operation from the PTY registry. The registry
    /// retains a settled operation until the next send, which is the
    /// persistent shell's `sendWait` → `sendRead` contract.
    ///
    /// # Errors
    ///
    /// Returns the ownership refusal or the missing-active-send text.
    pub fn send_operation(
        &self,
        owner: &str,
        session_id: &str,
    ) -> Result<Arc<SendOperation>, TerminalFailure> {
        let mut state = self.lock();
        let operation = state.expect_owned(owner, session_id)?.active.clone();
        drop(state);
        operation.ok_or_else(|| {
            TerminalFailure::plain(format!("PTY session {session_id} has no active send"))
        })
    }

    /// Delivers bytes as raw terminal input (the browser attach page).
    ///
    /// # Errors
    ///
    /// Returns the ownership failure or the backend's PTY input text.
    pub fn write_input(
        &self,
        owner: &str,
        session_id: &str,
        text: &str,
    ) -> Result<(), TerminalFailure> {
        let session = {
            let mut state = self.lock();
            Arc::clone(&state.expect_owned(owner, session_id)?.session)
        };
        session.write_input(text).map_err(TerminalFailure::plain)
    }

    /// Resizes one owned session's window (the browser attach band;
    /// the registry face keeps the ownership fence).
    ///
    /// # Errors
    ///
    /// Returns the ownership failure or the backend's resize text.
    pub fn resize(
        &self,
        owner: &str,
        session_id: &str,
        cols: u16,
        rows: u16,
    ) -> Result<(), TerminalFailure> {
        let session = {
            let mut state = self.lock();
            Arc::clone(&state.expect_owned(owner, session_id)?.session)
        };
        session.resize(cols, rows).map_err(TerminalFailure::plain)
    }

    /// Reads one bounded scrollback page from an owned session.
    ///
    /// # Errors
    ///
    /// Returns the ownership failure and the backend's read validation text.
    pub fn read(
        &self,
        owner: &str,
        session_id: &str,
        offset: Option<usize>,
        count: Option<usize>,
    ) -> Result<ReadPage, TerminalFailure> {
        let session = {
            let mut state = self.lock();
            Arc::clone(&state.expect_owned(owner, session_id)?.session)
        };
        session.read(offset, count).map_err(TerminalFailure::plain)
    }

    /// Reads the retained raw PTY transcript for screen-aware attach clients.
    ///
    /// # Errors
    ///
    /// Returns the ownership failure.
    pub fn raw_snapshot(
        &self,
        owner: &str,
        session_id: &str,
    ) -> Result<Option<(String, u64)>, TerminalFailure> {
        let session = {
            let mut state = self.lock();
            Arc::clone(&state.expect_owned(owner, session_id)?.session)
        };
        Ok(session.raw_snapshot())
    }

    /// Reads raw PTY bytes after `offset` and reports buffer eviction.
    ///
    /// # Errors
    ///
    /// Returns the ownership failure.
    pub fn raw_since(
        &self,
        owner: &str,
        session_id: &str,
        offset: u64,
    ) -> Result<Option<(String, u64, bool)>, TerminalFailure> {
        let session = {
            let mut state = self.lock();
            Arc::clone(&state.expect_owned(owner, session_id)?.session)
        };
        Ok(session.raw_since(offset))
    }

    /// Delivers an allowed signal through an owned backend session.
    ///
    /// # Errors
    ///
    /// Returns the ownership failure and the backend's delivery failure.
    pub fn signal(
        &self,
        owner: &str,
        session_id: &str,
        name: &str,
    ) -> Result<i64, TerminalFailure> {
        let session = {
            let mut state = self.lock();
            Arc::clone(&state.expect_owned(owner, session_id)?.session)
        };
        session.signal(name).map_err(TerminalFailure::plain)
    }

    /// Closes one owned session behind the closing fence, removing it only
    /// after quiescent backend cleanup.
    ///
    /// # Errors
    ///
    /// Returns the ownership failure and the close failure.
    pub fn kill(
        &self,
        owner: &str,
        session_id: &str,
        reason: &str,
    ) -> Result<bool, TerminalFailure> {
        let slot = {
            let mut state = self.lock();
            let record = state.expect_owned(owner, session_id)?;
            if let Some(existing) = record.closing.clone() {
                drop(state);
                wait_close(&existing).map_err(TerminalFailure::plain)?;
                return Ok(false);
            }
            let slot = Arc::clone(&record.session).close(reason);
            record.closing = Some(Arc::clone(&slot));
            slot
        };
        match wait_close(&slot) {
            Ok(()) => {
                self.retire_closed_session(session_id);
                Ok(true)
            }
            Err(error) => {
                {
                    let mut state = self.lock();
                    if let Some(record) = state
                        .sessions
                        .iter_mut()
                        .find(|record| record.id == session_id)
                    {
                        // A concurrent retry may already own a newer fence;
                        // never clear it (the dsh closeRecords guard).
                        if record
                            .closing
                            .as_ref()
                            .is_some_and(|closing| Arc::ptr_eq(closing, &slot))
                        {
                            record.closing = None;
                        }
                    }
                }
                Err(TerminalFailure::plain(error))
            }
        }
    }

    /// Lists fresh snapshots for exactly one owner in publication order.
    #[must_use]
    pub fn list(&self, owner: &str) -> Vec<TerminalSessionSnapshot> {
        let state = self.lock();
        state
            .sessions
            .iter()
            .filter(|record| record.owner == owner)
            .map(RegistryState::snapshot)
            .collect()
    }

    /// Marks the owner disposed and closes its sessions and pending spawns
    /// (the dsh owner-cleanup effect body; wired by the agent service
    /// teardown in batch 3).
    ///
    /// # Errors
    ///
    /// Returns the aggregated lifecycle cleanup failure.
    pub fn dispose_owned(&self, owner: &str) -> Result<(), TerminalFailure> {
        self.lock().disposed_owners.insert(owner.to_owned());
        let outcome = self.abort_and_close(
            Some(owner),
            &TerminalFailure::terminal(
                TerminalErrorCode::OwnerNotLive,
                "PTY owner is no longer live".to_owned(),
            ),
            "PTY owner disposed",
        );
        self.lock().reserved_names.remove(owner);
        outcome
    }

    /// Disposes the whole service: aborts unpublished spawns, closes every
    /// session, and clears the backend, reservation, and pending tables.
    ///
    /// # Errors
    ///
    /// Returns the aggregated lifecycle cleanup failure.
    pub fn dispose_all(&self) -> Result<(), TerminalFailure> {
        self.lock().disposing = true;
        let outcome = self.abort_and_close(
            None,
            &TerminalFailure::terminal(
                TerminalErrorCode::ServiceDisposing,
                "PTY service is disposing".to_owned(),
            ),
            "PTY service disposed",
        );
        {
            let mut state = self.lock();
            state.backends.clear();
            state.reserved_names.clear();
            state.pending.clear();
        }
        self.settled_ready.notify_all();
        outcome
    }

    /// Aborts one owner's (or every) pending spawn and closes its sessions,
    /// aggregating both failure families (the dsh `abortAndClose`).
    fn abort_and_close(
        &self,
        owner: Option<&str>,
        abort_reason: &TerminalFailure,
        close_reason: &str,
    ) -> Result<(), TerminalFailure> {
        let mut causes = Vec::new();
        if let Err(error) = self.abort_pending_spawns(owner, abort_reason) {
            causes.push(error.message);
        }
        if let Err(error) = self.close_records(owner, close_reason) {
            causes.push(error.message);
        }
        if causes.is_empty() {
            Ok(())
        } else {
            Err(TerminalFailure::aggregate(
                "failed to clean up PTY lifecycle",
                causes,
            ))
        }
    }

    /// Drops one closed session's row, and with it the session's
    /// process-exit registration.
    ///
    /// Retirement is the session's last-known use: once the row is gone no
    /// registry caller can address the session again, so a still-registered
    /// group id could only ever be force-stopped in place of an unrelated
    /// later spawn that reused it.
    fn retire_closed_session(&self, session_id: &str) {
        let pid = {
            let mut state = self.lock();
            let pid = state
                .sessions
                .iter()
                .find(|record| record.id == session_id)
                .and_then(|record| record.session.pid());
            state.sessions.retain(|record| record.id != session_id);
            pid
        };
        if let Some(pid) = pid {
            #[expect(
                clippy::cast_possible_wrap,
                reason = "the shell pid fits i32 on every kernel that hands out pids"
            )]
            crate::host_exit::retire(pid as i32);
        }
    }

    /// Aborts the pending spawns and waits for their settlement, collecting
    /// the retained cleanup failures (the dsh `abortPendingSpawns`).
    fn abort_pending_spawns(
        &self,
        owner: Option<&str>,
        abort_reason: &TerminalFailure,
    ) -> Result<(), TerminalFailure> {
        let tokens: Vec<u64> = {
            let mut state = self.lock();
            let tokens: Vec<u64> = state
                .pending
                .iter()
                .filter(|pending| owner.is_none_or(|target| pending.owner == target))
                .map(|pending| pending.token)
                .collect();
            for pending in state
                .pending
                .iter_mut()
                .filter(|pending| tokens.contains(&pending.token))
            {
                // controller.abort keeps the first reason (idempotent).
                if pending.aborted.is_none() {
                    pending.aborted = Some(abort_reason.clone());
                }
            }
            drop(state);
            tokens
        };
        {
            // The settlement wait is bounded. A backend whose spawn never
            // settles (a PTY open wedged in the kernel) would otherwise park
            // this call forever while it holds the caller's instance lock,
            // dragging every other session down with it. The dsh twin awaits
            // `Promise.all` with no bound; the bound here is the same ladder
            // judgment the disposal budgets follow: the caller gets control
            // back with a diagnostic naming the runaway spawn, and the row
            // still leaves the table.
            let mut state = self.lock();
            let deadline = Instant::now() + self.settle_budget;
            loop {
                if !state
                    .pending
                    .iter()
                    .any(|pending| tokens.contains(&pending.token) && !pending.settled)
                {
                    break;
                }
                let now = Instant::now();
                if now >= deadline {
                    let aborted: Vec<u64> = state
                        .pending
                        .iter()
                        .filter(|pending| tokens.contains(&pending.token) && !pending.settled)
                        .map(|pending| pending.token)
                        .collect();
                    (self.warn)(format!(
                        "fr: shell: PTY spawn settlement did not arrive within {:?} \
                         for {aborted:?}; abandoning the wait (the unpublished session may still \
                         be opening)",
                        self.settle_budget
                    ));
                    break;
                }
                state = self
                    .settled_ready
                    .wait_timeout(state, deadline - now)
                    .unwrap_or_else(std::sync::PoisonError::into_inner)
                    .0;
            }
            drop(state);
        }
        let mut failures = Vec::new();
        {
            let mut state = self.lock();
            for token in &tokens {
                if let Some(cleanup_failure) = state
                    .pending
                    .iter()
                    .find(|pending| pending.token == *token)
                    .and_then(|pending| pending.cleanup_failure.clone())
                {
                    failures.push(cleanup_failure);
                }
            }
            state
                .pending
                .retain(|pending| !tokens.contains(&pending.token));
        }
        if failures.is_empty() {
            Ok(())
        } else {
            Err(TerminalFailure::aggregate(
                "failed to roll back unpublished PTY setup",
                failures,
            ))
        }
    }

    /// Closes the matching sessions behind their fences and removes the
    /// settled records, aggregating close failures (the dsh `closeRecords`).
    fn close_records(&self, owner: Option<&str>, reason: &str) -> Result<(), TerminalFailure> {
        let targets: Vec<CloseTarget> = {
            let state = self.lock();
            state
                .sessions
                .iter()
                .filter(|record| owner.is_none_or(|target| record.owner == target))
                .map(|record| {
                    (
                        record.id.clone(),
                        Arc::clone(&record.session),
                        record.closing.clone(),
                    )
                })
                .collect()
        };
        let mut failures = Vec::new();
        for (session_id, session, existing) in targets {
            let slot = existing.unwrap_or_else(|| {
                let slot = Arc::clone(&session).close(reason);
                {
                    if let Some(record) = self
                        .lock()
                        .sessions
                        .iter_mut()
                        .find(|record| record.id == session_id)
                    {
                        record.closing = Some(Arc::clone(&slot));
                    }
                }
                slot
            });
            match wait_close(&slot) {
                Ok(()) => self.retire_closed_session(&session_id),
                Err(error) => {
                    {
                        let mut state = self.lock();
                        if let Some(record) = state
                            .sessions
                            .iter_mut()
                            .find(|record| record.id == session_id)
                        {
                            // A concurrent retry may already own a newer
                            // fence; never clear it (the dsh closeRecords
                            // guard).
                            if record
                                .closing
                                .as_ref()
                                .is_some_and(|closing| Arc::ptr_eq(closing, &slot))
                            {
                                record.closing = None;
                            }
                        }
                    }
                    failures.push(error);
                }
            }
        }
        if failures.is_empty() {
            Ok(())
        } else {
            Err(TerminalFailure::aggregate(
                &format!("failed to close {} PTY session(s)", failures.len()),
                failures,
            ))
        }
    }
}

/// Closes an unpublished session for the spawn rollback, returning the close
/// failure text if any (the dsh `PTY spawn rolled back` cleanup).
fn rollback_session(session: &Arc<dyn BackendSession>) -> Option<String> {
    let slot = Arc::clone(session).close("PTY spawn rolled back");
    wait_close(&slot).err()
}

#[cfg(test)]
mod tests;
