//! The SDK session records.
//!
//! One retained handle per server-owned session: its event mirror
//! (status word, seq watermark), the live failure latch, and the
//! concurrent-creation slot (the dsh `sessionCreations` shared-promise
//! dedup).

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::time::SystemTime;

use crate::sync;

/// The idle status word (the `agent/status` payload's idle flip; the
/// driver starts idle and only ever publishes flips, so a missing
/// observation reads idle — the fr-headless runner's no-news rule).
pub const STATUS_IDLE: &str = "idle";

/// One live failure not yet cured by a later terminal event (the dsh
/// `record.failure = { error, atOffset }` twin).
#[derive(Debug, Clone)]
pub struct Failure {
    /// The human-readable failure text the wait rethrows.
    pub message: String,
    /// The failure's seq; a committed terminal at or past it cures.
    pub at_seq: u64,
}

/// One session's event mirror: the loop status word and the newest
/// observed event seq (the notify worker writes; the wait handler
/// reads).
#[derive(Debug, Default)]
pub struct Mirror {
    inner: Mutex<MirrorInner>,
    cv: Condvar,
}

#[derive(Debug, Default)]
struct MirrorInner {
    status: Option<String>,
    seq: u64,
}

impl Mirror {
    /// Applies one status flip.
    pub fn apply_status(&self, status: &str) {
        {
            let mut inner = sync::lock(&self.inner);
            inner.status = Some(status.to_owned());
        }
        self.cv.notify_all();
    }

    /// Applies one committed event's seq watermark.
    pub fn apply_seq(&self, seq: u64) {
        {
            let mut inner = sync::lock(&self.inner);
            inner.seq = inner.seq.max(seq);
        }
        self.cv.notify_all();
    }

    /// Observes the mirror state.
    ///
    /// # Panics
    ///
    /// Panics when the mirror mutex is poisoned by a panicking holder.
    pub fn observe(&self) -> (bool, u64) {
        let inner = sync::lock(&self.inner);
        let idle = inner
            .status
            .as_deref()
            .is_none_or(|status| status == STATUS_IDLE);
        (idle, inner.seq)
    }

    /// Parks until the mirror observes idle (the dsh `whenIdle`); a
    /// missing observation counts idle.
    pub fn wait_idle(&self) {
        let mut inner = sync::lock(&self.inner);
        loop {
            let idle = inner
                .status
                .as_deref()
                .is_none_or(|status| status == STATUS_IDLE);
            if idle {
                return;
            }
            inner = sync::wait(&self.cv, inner);
        }
    }

    /// Wakes every parked waiter (the any-event touch: a composition
    /// event may settle a descendant).
    pub fn touch(&self) {
        self.cv.notify_all();
    }
}

/// One concurrent-creation slot: the first caller performs the creation,
/// racers park on the slot and receive the same outcome (the dsh shared
/// pending promise).
#[derive(Debug, Default)]
pub struct CreationSlot {
    inner: Mutex<Option<Result<SessionSlot, String>>>,
    cv: Condvar,
}

impl CreationSlot {
    /// Publishes the slot outcome and wakes every racer.
    pub fn settle(&self, outcome: Result<SessionSlot, String>) {
        {
            let mut inner = sync::lock(&self.inner);
            if inner.is_some() {
                return;
            }
            *inner = Some(outcome);
        }
        self.cv.notify_all();
    }

    /// Parks until the slot settles and returns the shared outcome.
    ///
    /// # Errors
    ///
    /// Returns the creation failure the first caller settled.
    ///
    /// # Panics
    ///
    /// Panics when the slot mutex is poisoned by a panicking holder.
    pub fn wait(&self) -> Result<Arc<SessionRecord>, String> {
        let mut inner = sync::lock(&self.inner);
        loop {
            if let Some(outcome) = inner.as_ref() {
                return outcome.clone();
            }
            inner = sync::wait(&self.cv, inner);
        }
    }
}

/// One server-owned session: the mirror, the live-failure latch, the
/// closing flag, and the session id.
#[derive(Debug, Default)]
pub struct SessionRecord {
    /// The session's id.
    pub session_id: String,
    /// The event mirror.
    pub mirror: Mirror,
    failure: Mutex<Option<Failure>>,
    closing: AtomicBool,
    disposed: AtomicBool,
    disposed_at: Mutex<Option<SystemTime>>,
}

impl SessionRecord {
    /// One fresh record.
    #[must_use]
    pub fn new(session_id: impl Into<String>) -> Arc<Self> {
        Arc::new(Self {
            session_id: session_id.into(),
            mirror: Mirror::default(),
            failure: Mutex::new(None),
            closing: AtomicBool::new(false),
            disposed: AtomicBool::new(false),
            disposed_at: Mutex::new(None),
        })
    }

    /// Marks the record closed (the shutdown clear; a parked wait
    /// refuses instead of parking on a dead bridge).
    pub fn mark_closing(&self) {
        self.closing.store(true, Ordering::Release);
    }

    /// Whether the record closed.
    #[must_use]
    pub fn is_closing(&self) -> bool {
        self.closing.load(Ordering::Acquire)
    }

    /// Marks the record's Agent as disposed (a later external Agent may
    /// reuse the same session id; ownership then no longer trusts this
    /// record) and stamps the first observed disposal instant.
    pub fn mark_disposed(&self) {
        let mut at = sync::lock(&self.disposed_at);
        if at.is_none() {
            *at = Some(SystemTime::now());
        }
        drop(at);
        self.disposed.store(true, Ordering::Release);
    }

    /// Whether the record's Agent was disposed.
    #[must_use]
    pub fn is_disposed(&self) -> bool {
        self.disposed.load(Ordering::Acquire)
    }

    /// The first observed disposal instant, when the record was marked.
    #[must_use]
    pub fn disposed_at(&self) -> Option<SystemTime> {
        *sync::lock(&self.disposed_at)
    }

    /// Latches one live failure (the `agent/error` mirror arm).
    pub fn note_failure(&self, failure: Failure) {
        *sync::lock(&self.failure) = Some(failure);
    }

    /// Cures the live failure when a terminal event at or past its seq
    /// committed (the dsh turn/end cure predicate).
    pub fn cure_failure(&self, event_type: &str, seq: u64) {
        let mut failure = sync::lock(&self.failure);
        if event_type == "turn/end"
            && let Some(live) = failure.as_ref()
            && seq >= live.at_seq
        {
            *failure = None;
        }
    }

    /// Reads the live failure, if any.
    ///
    /// # Panics
    ///
    /// Panics when the failure mutex is poisoned by a panicking holder.
    pub fn live_failure(&self) -> Option<Failure> {
        sync::lock(&self.failure).clone()
    }

    /// Wakes the mirror's parked waiters (the teardown touch).
    pub fn wake(&self) {
        self.mirror.touch();
    }
}

/// The session-record alias the table stores.
pub type SessionSlot = Arc<SessionRecord>;
