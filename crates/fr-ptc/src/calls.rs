// Rust guideline compliant 2026-11-08
//! The complete-call serialization table (dsh `tools/src/ptc-calls.ts`).
//!
//! Calls under one session never overlap their canceled predecessors, a
//! sandbox/mode change aborts the running call, and disposal aborts
//! everything.
//!
//! The dsh table is per Session with `AbortController` handles; this
//! port keys the same table by the session id string (the M1 agent-is-
//! the-session judgment) and cancels through the run's
//! [`Cancellation`] chain, so the runtime loop observes the abort as a
//! channel event — no polling, no lost wake-up.

use std::collections::HashMap;
use std::sync::{Arc, Condvar, Mutex};

use crate::runtime::Cancellation;

/// One admitted call's record (dsh `PtcCalls.Call`).
#[derive(Debug)]
struct Call {
    /// The mode the call was admitted under (a different later mode
    /// aborts it).
    mode: String,
    /// The call's own cancel fuse (the mode-change arm writes here).
    cancel: Cancellation,
    /// Settles once the call's cleanup completed (predecessor wait).
    done: ArcDone,
}

/// The done signal: a one-shot latch.
#[derive(Debug, Clone, Default)]
struct ArcDone(Arc<(Mutex<bool>, Condvar)>);

impl ArcDone {
    /// Signals the latch.
    fn signal(&self) {
        let (settled, condvar) = &*self.0;
        {
            let mut settled = settled
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            *settled = true;
        }
        condvar.notify_all();
    }

    /// Waits for the latch.
    fn wait(&self) {
        let (settled, condvar) = &*self.0;
        let mut guard = settled
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        while !*guard {
            guard = condvar
                .wait(guard)
                .unwrap_or_else(std::sync::PoisonError::into_inner);
        }
        drop(guard);
    }
}

/// The table inner state.
#[derive(Debug, Default)]
struct CallsInner {
    /// The live calls keyed by session id.
    sessions: HashMap<String, Vec<Call>>,
    /// The registry-disposed flag: no new admissions, all aborted.
    disposed: bool,
}

/// Keeps calls under a changed policy from overlapping their canceled
/// predecessors (the dsh `PtcCalls` class).
#[derive(Debug, Default)]
pub struct PtcCalls {
    inner: Arc<Mutex<CallsInner>>,
}

/// Why an admission was refused.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum AdmissionError {
    /// The caller cancelled while waiting for the predecessors.
    #[error("{0}")]
    Cancelled(String),
    /// The registry disposed before the admission.
    #[error("PTC tool registry disposed")]
    Disposed,
}

impl PtcCalls {
    /// Opens an empty table.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// The `session/event` observation arm (the dsh constructor's
    /// listener): a `sandbox/mode` payload with a different mode aborts
    /// every call admitted under that session. Malformed payloads are
    /// ignored, mirroring the dsh early return.
    pub fn on_session_event(&self, payload: &serde_json::Value) {
        if payload.get("type").and_then(serde_json::Value::as_str) != Some("sandbox/mode") {
            return;
        }
        let (Some(session_id), Some(mode)) = (
            payload.get("sessionId").and_then(serde_json::Value::as_str),
            payload
                .get("data")
                .and_then(|data| data.get("mode"))
                .and_then(serde_json::Value::as_str),
        ) else {
            return;
        };
        let inner = self
            .inner
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let calls: Vec<Cancellation> = inner
            .sessions
            .get(session_id)
            .map(|calls| {
                calls
                    .iter()
                    .filter(|call| call.mode != mode)
                    .map(|call| call.cancel.clone())
                    .collect()
            })
            .unwrap_or_default();
        drop(inner);
        for cancel in calls {
            cancel.cancel("sandbox mode changed");
        }
    }

    /// Awaits canceled predecessors before resolving authority and
    /// admitting one complete call (the dsh `PtcCalls.run` prologue).
    ///
    /// # Errors
    ///
    /// The caller's cancellation while draining predecessors, or the
    /// disposed refusal.
    pub fn admit(
        &self,
        session_id: &str,
        caller: &Cancellation,
        mode: &str,
    ) -> Result<GuardedCall, AdmissionError> {
        loop {
            let pending: Vec<ArcDone> = {
                let inner = self
                    .inner
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner);
                let pending = inner
                    .sessions
                    .get(session_id)
                    .map(|calls| {
                        calls
                            .iter()
                            .filter(|call| call.cancel.is_cancelled())
                            .map(|call| call.done.clone())
                            .collect()
                    })
                    .unwrap_or_default();
                drop(inner);
                pending
            };
            if pending.is_empty() {
                break;
            }
            for done in pending {
                done.wait();
            }
            if let Some(reason) = caller.cancellation_reason() {
                return Err(AdmissionError::Cancelled(reason));
            }
        }
        if let Some(reason) = caller.cancellation_reason() {
            return Err(AdmissionError::Cancelled(reason));
        }
        let mut inner = self
            .inner
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if inner.disposed {
            return Err(AdmissionError::Disposed);
        }
        let call = Call {
            mode: mode.to_owned(),
            cancel: Cancellation::new(),
            done: ArcDone::default(),
        };
        let guard = GuardedCall {
            inner: Arc::clone(&self.inner),
            session_id: session_id.to_owned(),
            done: call.done.clone(),
        };
        inner
            .sessions
            .entry(session_id.to_owned())
            .or_default()
            .push(call);
        drop(inner);
        Ok(guard)
    }

    /// Aborts every live call and refuses future admissions (the dsh
    /// disposal effect). Returns after every call's cleanup settled.
    pub fn dispose(&self) {
        let dones: Vec<ArcDone> = {
            let mut inner = self
                .inner
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            inner.disposed = true;
            inner
                .sessions
                .values()
                .flatten()
                .map(|call| {
                    call.cancel.cancel("PTC tool registry disposed");
                    call.done.clone()
                })
                .collect()
        };
        for done in dones {
            done.wait();
        }
    }
}

/// One admitted call's handles; dropping it removes the call from the
/// table and releases the predecessor wait.
#[derive(Debug)]
pub struct GuardedCall {
    /// The shared table (removal on drop).
    inner: Arc<Mutex<CallsInner>>,
    /// The owning session.
    session_id: String,
    /// This call's identity: the Arc pointer of its done latch.
    done: ArcDone,
}

impl GuardedCall {
    /// The fused cancellation the run observes: fires when either the
    /// mode changes (this call's own fuse) or the caller cancels,
    /// carrying the first reason (the chain propagates synchronously,
    /// so a fire racing the fuse construction cannot be lost).
    #[must_use]
    pub fn fuse(&self, caller: &Cancellation) -> Cancellation {
        let fused = Cancellation::new();
        caller.chain_to(&fused);
        let call = self
            .inner
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .sessions
            .get(&self.session_id)
            .and_then(|calls| {
                calls
                    .iter()
                    .find(|call| Arc::ptr_eq(&call.done.0, &self.done.0))
            })
            .map(|call| call.cancel.clone());
        if let Some(call) = call {
            call.chain_to(&fused);
        }
        fused
    }

    /// The call's own cancellation (the admission record's fuse).
    #[must_use]
    pub fn cancellation(&self) -> Cancellation {
        self.inner
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .sessions
            .get(&self.session_id)
            .and_then(|calls| {
                calls
                    .iter()
                    .find(|call| Arc::ptr_eq(&call.done.0, &self.done.0))
            })
            .map_or_else(Cancellation::new, |call| call.cancel.clone())
    }
}

impl Drop for GuardedCall {
    fn drop(&mut self) {
        {
            let mut inner = self
                .inner
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            if let Some(calls) = inner.sessions.get_mut(&self.session_id) {
                calls.retain(|call| !Arc::ptr_eq(&call.done.0, &self.done.0));
                if calls.is_empty() {
                    inner.sessions.remove(&self.session_id);
                }
            }
        }
        self.done.signal();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::time::Duration;

    fn mode_event(session: &str, mode: &str) -> serde_json::Value {
        serde_json::json!({
            "type": "sandbox/mode",
            "sessionId": session,
            "data": { "mode": mode },
        })
    }

    #[test]
    fn mode_change_aborts_program() {
        let calls = PtcCalls::new();
        let guard = calls
            .admit("s1", &Cancellation::new(), "workspace-write")
            .expect("the first call admits");

        // The running program parks on its fused cancellation, the
        // fake child standing in for the scripted subprocess.
        let fused = guard.fuse(&Cancellation::new());
        let program = std::thread::spawn(move || {
            loop {
                if let Some(reason) = fused.cancellation_reason() {
                    return reason;
                }
                std::thread::sleep(Duration::from_millis(2));
            }
        });

        // A mode change for the session aborts the in-flight call with
        // the dsh reason; unrelated sessions stay untouched.
        calls.on_session_event(&mode_event("s2", "danger-full-access"));
        assert!(
            !guard.cancellation().is_cancelled(),
            "other sessions never abort this call"
        );
        calls.on_session_event(&mode_event("s1", "read-only"));
        let reason = program.join().expect("the program thread joins");
        assert_eq!(reason, "sandbox mode changed");
        drop(guard);

        // The same-mode event is a no-op for a fresh call.
        let guard_two = calls
            .admit("s1", &Cancellation::new(), "read-only")
            .expect("the second call admits");
        calls.on_session_event(&mode_event("s1", "read-only"));
        assert!(!guard_two.cancellation().is_cancelled());
        drop(guard_two);

        // Disposal aborts everything and refuses new admissions.
        let guard_three = calls
            .admit("s3", &Cancellation::new(), "read-only")
            .expect("the third call admits");
        std::thread::scope(|scope| {
            let disposed_probe = scope.spawn(|| calls.dispose());
            for _ in 0..100 {
                if guard_three.cancellation().is_cancelled() {
                    break;
                }
                std::thread::sleep(Duration::from_millis(2));
            }
            assert!(
                guard_three.cancellation().is_cancelled(),
                "disposal aborts the live call"
            );
            drop(guard_three);
            disposed_probe.join().expect("dispose joins");
        });
        match calls.admit("s4", &Cancellation::new(), "read-only") {
            Err(AdmissionError::Disposed) => {}
            other => panic!("admission after disposal must refuse: {other:?}"),
        }
    }

    #[test]
    fn admission_waits_for_canceled_predecessors() {
        let calls = PtcCalls::new();
        let predecessor = calls
            .admit("s1", &Cancellation::new(), "workspace-write")
            .expect("first");
        // The predecessor is cancelled but its cleanup (the guard drop)
        // has not run: the next admission must park on the done latch.
        calls.on_session_event(&mode_event("s1", "read-only"));
        let admitted = AtomicUsize::new(0);
        std::thread::scope(|scope| {
            let waiting = scope.spawn(|| {
                calls
                    .admit("s1", &Cancellation::new(), "read-only")
                    .expect("admission completes");
                admitted.fetch_add(1, Ordering::SeqCst);
            });
            std::thread::sleep(Duration::from_millis(30));
            assert_eq!(
                admitted.load(Ordering::SeqCst),
                0,
                "the successor waits for the predecessor cleanup"
            );
            drop(predecessor);
            waiting.join().expect("the waiting admission joins");
        });
        assert_eq!(admitted.load(Ordering::SeqCst), 1);
    }
}
