// Rust guideline compliant 2026-12-27
//! The supervisor constructors, the bounded startup wait, the startup
//! settle that wakes it, and the deferred activation's instructions
//! publication (the 2026-12-27 non-blocking activation, PRD 19.2 条 56).
//!
//! dsh's `boot()` waits for the whole tree to settle and its mcp-client
//! `apply` awaits `connection.ready`, so a slow server holds dsh's startup
//! for its whole handshake. fr's loader-row shell keeps the awaiting shape
//! only within a bounded grace: the fail-soft activation waits
//! [`Connection::startup_within`] for the first attempt, then answers
//! anyway, and the supervisor owns the one effect that used to land at
//! activation time — the `mcp:<server>` instructions section is published
//! when a generation first goes live. Callers that await `startup()`
//! unbounded (the `fail-on-startup-error` arm and the runtime mounts)
//! publish the section themselves and keep the dsh activation shape.

use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Condvar, Mutex, PoisonError};
use std::time::{Duration, Instant};

use super::{AttemptOutcome, ConnSeams, Connection, Control, Snapshot, StartupOutcome};
use crate::config::{ResolvedReconnectPolicy, ServerConfig};

impl Connection {
    /// Blocks until the first attempt settles or `grace` elapses,
    /// whichever comes first: `Some(outcome)` once settled (the
    /// [`Connection::startup`] answer, disposal included), `None` while
    /// the first attempt is still in flight (the deferred activation's
    /// bounded wait: a healthy server is fully ready — tools and
    /// instructions in place — when the slot activates, a slow one stops
    /// holding it).
    pub fn startup_within(self: &Arc<Self>, grace: Duration) -> Option<StartupOutcome> {
        let deadline = Instant::now() + grace;
        let mut control = self
            .control
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        loop {
            // Read the settled outcome into a local before judging it: the
            // lock guard must release before the branch arm runs.
            let settled = self
                .snapshot
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .startup
                .clone();
            if settled.is_some() {
                return settled;
            }
            if control.stopping {
                return Some(StartupOutcome {
                    error: Some("mcp-client: disposed during startup".to_owned()),
                });
            }
            let now = Instant::now();
            if now >= deadline {
                return None;
            }
            let (guard, _) = self
                .wakeup
                .wait_timeout(control, deadline - now)
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            control = guard;
        }
    }

    /// Starts the supervised connection: the thread begins its first
    /// attempt immediately; `startup()` reports the first outcome.
    #[must_use]
    pub fn start(
        config: ServerConfig,
        policy: ResolvedReconnectPolicy,
        seams: Arc<dyn ConnSeams>,
    ) -> Arc<Self> {
        Self::start_scoped(config, policy, seams, None)
    }

    /// Starts the supervised connection with one owning session scope (the
    /// M3 ACP runtime mounts); `None` is the static loader-row form.
    #[must_use]
    pub fn start_scoped(
        config: ServerConfig,
        policy: ResolvedReconnectPolicy,
        seams: Arc<dyn ConnSeams>,
        scope: Option<String>,
    ) -> Arc<Self> {
        Self::start_inner(config, policy, seams, scope, false)
    }

    /// Starts the static loader-row connection for a deferred activation:
    /// the supervisor publishes the instructions section when a generation
    /// first goes live, so the shell may return before the first attempt
    /// settles (the fail-soft default; `fail-on-startup-error` keeps the
    /// awaiting form through [`Connection::start`]).
    #[must_use]
    pub fn start_deferred(
        config: ServerConfig,
        policy: ResolvedReconnectPolicy,
        seams: Arc<dyn ConnSeams>,
    ) -> Arc<Self> {
        Self::start_inner(config, policy, seams, None, true)
    }

    /// The constructor body shared by the three entry points.
    fn start_inner(
        config: ServerConfig,
        policy: ResolvedReconnectPolicy,
        seams: Arc<dyn ConnSeams>,
        scope: Option<String>,
        publish_on_live: bool,
    ) -> Arc<Self> {
        let connection = Arc::new(Self {
            config,
            policy,
            seams,
            scope,
            publish_on_live,
            section_published: AtomicBool::new(false),
            snapshot: Mutex::new(Snapshot {
                generation: None,
                instructions: String::new(),
                startup: None,
            }),
            control: Mutex::new(Control {
                stopping: false,
                down: false,
                done: false,
                resync_pending: Arc::new(AtomicBool::new(false)),
            }),
            wakeup: Condvar::new(),
            thread: Mutex::new(None),
            routes: Mutex::new(None),
            canceled: Mutex::new(std::collections::HashMap::new()),
            projections: Mutex::new(std::collections::HashMap::new()),
            degraded_render_reports: AtomicUsize::new(0),
            status: Mutex::new(crate::connection::ConnectionStatus::Connecting { attempt: 0 }),
            status_listener: Mutex::new(None),
        });
        let worker = Arc::clone(&connection);
        let handle = std::thread::spawn(move || worker.run());
        *connection
            .thread
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = Some(handle);
        connection
    }

    /// Publishes the `mcp:<server>` instructions section the first time a
    /// live generation carries instructions (dsh `registerServerContext`
    /// reads the live text through a getter; fr registers a fixed body, so
    /// an empty first generation publishes nothing and a later non-empty
    /// one still lands). A refused registration reaches the diagnostic
    /// sink and does not spend the publication: the connection keeps
    /// serving without its section until a later live generation retries
    /// (a refusal here is a registry- or provider-side condition the next
    /// attempt may no longer hit; a permanent one re-logs per generation,
    /// like a failed tool sync).
    pub(super) fn publish_instructions(&self, instructions: &str) {
        if instructions.is_empty() || self.section_published.swap(true, Ordering::SeqCst) {
            return;
        }
        if let Err(reason) = self.seams.register_section(
            self.config.server_name(),
            instructions,
            self.scope.as_deref(),
        ) {
            self.section_published.store(false, Ordering::SeqCst);
            crate::diagnostics::line(format!(
                "fr: mcp-client({}): instructions section registration was refused: {reason}",
                self.config.server_name()
            ));
        }
    }

    /// Settles the startup await with the first attempt's outcome (the
    /// dsh `ready` semantics): a live generation answers no error, a
    /// failed attempt answers its reason. Wakes every startup waiter.
    ///
    /// The outcome is written under the condvar's own mutex: the settler
    /// and the waiter read the same `stopping` flag there, so a settler
    /// that arrives while a waiter holds the mutex (predicate read as
    /// `None`, not yet parked) waits for it and then wakes it. A notify
    /// from outside that window would be lost — the waiter would sleep
    /// to its deadline ([`Connection::startup_within`]) or until the next
    /// state flip ([`Connection::startup`]).
    pub(super) fn settle_startup(&self, outcome: &AttemptOutcome) {
        let startup = match outcome {
            AttemptOutcome::Live(_) => StartupOutcome { error: None },
            AttemptOutcome::Failed { reason } => StartupOutcome {
                error: Some(reason.clone()),
            },
        };
        {
            let _control = self.control.lock().unwrap_or_else(PoisonError::into_inner);
            self.snapshot
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .startup = Some(startup);
        }
        self.wakeup.notify_all();
    }
}
