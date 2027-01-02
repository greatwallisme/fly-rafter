// Rust guideline compliant 2027-01-02
//! Per-RPC-call cancellation registry for the HTTP carrier.
//!
//! The browser's `AbortSignal` cannot close a synchronous host call by itself:
//! when an aborted `fetch` request closes its connection the `/api` worker
//! thread is still inside the aggregate adapter's call. The Web transport
//! therefore announces the abort on `POST /api/rpc-cancel` with the request's
//! `rpcId`, the carrier records it here, and long-running adapter calls (the
//! workspace search) poll [`webServer#call-cancelled`](crate) from their own
//! loop and stop their work. The registry keeps only recorded cancellations
//! and expires them after 300 seconds so a stale cancel cannot outlive its
//! call.

use std::collections::HashMap;
use std::sync::Mutex;
use std::sync::MutexGuard;
use std::time::Duration;
use std::time::Instant;

/// How long one recorded cancellation stays observable (an RPC call's own
/// deadline is far shorter, so this only bounds stale entries).
const CANCEL_TTL: Duration = Duration::from_secs(300);

/// The recorded cancellations keyed by the client's request correlation id.
#[derive(Debug, Default)]
pub struct CallCancellation {
    /// `rpcId` → the instant the client announced its abort.
    inner: Mutex<HashMap<String, Instant>>,
}

impl CallCancellation {
    /// A fresh, empty registry.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Records one call's cancellation (pruning expired entries first).
    pub fn cancel(&self, rpc_id: &str) {
        let now = Instant::now();
        let mut inner = self.lock();
        prune(&mut inner, now);
        inner.insert(rpc_id.to_owned(), now);
    }

    /// Whether the client announced a cancellation for one call (pruning
    /// expired entries first).
    #[must_use]
    pub fn is_cancelled(&self, rpc_id: &str) -> bool {
        let now = Instant::now();
        let mut inner = self.lock();
        prune(&mut inner, now);
        inner.contains_key(rpc_id)
    }

    /// The registry guard (poison-tolerant: a poisoned lock still carries the
    /// recorded cancellations and cancellation must stay observable).
    fn lock(&self) -> MutexGuard<'_, HashMap<String, Instant>> {
        self.inner
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }
}

/// Drops entries older than [`CANCEL_TTL`].
fn prune(inner: &mut HashMap<String, Instant>, now: Instant) {
    inner.retain(|_, at| now.saturating_duration_since(*at) < CANCEL_TTL);
}
