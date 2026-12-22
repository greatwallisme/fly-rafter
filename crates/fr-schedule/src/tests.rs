// Rust guideline compliant 2026-12-21
//! The delivery runtime's timer-wait regression: an active future deadline
//! must park the timer thread until the deadline instead of poll-spinning.

use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

use serde_json::{Value, json};

use crate::runtime::{RuntimeSignal, spawn};
use crate::service::{ScheduleSeams, Schedules};

/// Seams whose task table holds one active recurring reminder due far in the
/// future; `table_entries` counts every runtime scan.
struct CountingSeams {
    entries_calls: AtomicUsize,
}

impl CountingSeams {
    fn new() -> Self {
        Self {
            entries_calls: AtomicUsize::new(0),
        }
    }
}

impl std::fmt::Debug for CountingSeams {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("CountingSeams").finish_non_exhaustive()
    }
}

/// The alias handle sharing one counting seam between the test and the
/// service.
struct SharedSeams(Arc<CountingSeams>);

impl std::fmt::Debug for SharedSeams {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SharedSeams").finish_non_exhaustive()
    }
}

impl ScheduleSeams for SharedSeams {
    fn table_entries(&self) -> Result<Vec<(String, Value)>, String> {
        self.0.entries_calls.fetch_add(1, Ordering::Relaxed);
        let id = "schedule-future";
        Ok(vec![(
            id.to_owned(),
            json!({
                "sessionId": "s1",
                "record": {
                    "id": id,
                    "kind": "every",
                    "title": "Future",
                    "prompt": "check later",
                    "everySeconds": 600,
                    "scheduledAt": "2099-01-01T00:00:00.000Z",
                },
                "status": "active",
            }),
        )])
    }

    fn put_task(&self, _id: &str, _task: &Value) -> Result<(), String> {
        Ok(())
    }

    fn delete_task(&self, _id: &str) -> Result<(), String> {
        Ok(())
    }

    fn emit_changed(&self) {}

    fn delegation_depth(&self, _session: &str) -> u32 {
        0
    }

    fn followup(&self, _session: &str, _message: &Value) -> Result<(), String> {
        Ok(())
    }

    fn flush(&self, _session: &str) -> Result<(), String> {
        Ok(())
    }
}

/// The wait timeout was inverted (`now - deadline`, which clamped to zero for
/// future deadlines), so the timer thread reran `drive` in a tight loop and
/// saturated a CPU core whenever an active reminder existed.
#[test]
fn future_deadline_parks_the_runtime_thread() {
    let seams = Arc::new(CountingSeams::new());
    let schedules = Arc::new(Schedules::new(Box::new(SharedSeams(Arc::clone(&seams)))));
    let signal = Arc::new(RuntimeSignal::default());
    schedules.bind_signal(Arc::clone(&signal));
    let worker = spawn(Arc::clone(&schedules), Arc::clone(&signal));
    std::thread::sleep(Duration::from_millis(100));
    let calls_while_idle = seams.entries_calls.load(Ordering::Relaxed);
    signal.shutdown();
    let joined = worker.join();
    assert!(joined.is_ok(), "the runtime thread joins on shutdown");
    assert!(
        calls_while_idle <= 5,
        "the timer thread must park on a future deadline, scanned {calls_while_idle} times in 100ms"
    );
}

/// Seams whose one active reminder is overdue and whose Session cannot
/// receive it: the live failure shape (an old TUI session is not registered).
struct FailingDueSeams {
    entries_calls: AtomicUsize,
    followup_calls: AtomicUsize,
}

impl FailingDueSeams {
    fn new() -> Self {
        Self {
            entries_calls: AtomicUsize::new(0),
            followup_calls: AtomicUsize::new(0),
        }
    }
}

impl std::fmt::Debug for FailingDueSeams {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("FailingDueSeams").finish_non_exhaustive()
    }
}

struct SharedFailingSeams(Arc<FailingDueSeams>);

impl std::fmt::Debug for SharedFailingSeams {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SharedFailingSeams").finish_non_exhaustive()
    }
}

impl ScheduleSeams for SharedFailingSeams {
    fn table_entries(&self) -> Result<Vec<(String, Value)>, String> {
        self.0.entries_calls.fetch_add(1, Ordering::Relaxed);
        let id = "schedule-overdue";
        Ok(vec![(
            id.to_owned(),
            json!({
                "sessionId": "missing-session",
                "record": {
                    "id": id,
                    "kind": "every",
                    "title": "Overdue",
                    "prompt": "check later",
                    "everySeconds": 600,
                    "scheduledAt": "2020-01-01T00:00:00.000Z",
                },
                "status": "active",
            }),
        )])
    }

    fn put_task(&self, _id: &str, _task: &Value) -> Result<(), String> {
        Ok(())
    }

    fn delete_task(&self, _id: &str) -> Result<(), String> {
        Ok(())
    }

    fn emit_changed(&self) {}

    fn delegation_depth(&self, _session: &str) -> u32 {
        0
    }

    fn followup(&self, _session: &str, _message: &Value) -> Result<(), String> {
        self.0.followup_calls.fetch_add(1, Ordering::Relaxed);
        Err("agent \"missing-session\" is not registered".to_owned())
    }

    fn flush(&self, _session: &str) -> Result<(), String> {
        Ok(())
    }
}

/// A failed due delivery must be excluded from the timer re-arm (dsh's
/// `failed` set), otherwise the overdue row drives the timer thread in a
/// tight loop and re-logging forever. A later management request retries it
/// once and then parks again.
#[test]
fn failed_due_delivery_parks_instead_of_spinning() {
    let seams = Arc::new(FailingDueSeams::new());
    let schedules = Arc::new(Schedules::new(Box::new(SharedFailingSeams(Arc::clone(
        &seams,
    )))));
    let signal = Arc::new(RuntimeSignal::default());
    schedules.bind_signal(Arc::clone(&signal));
    let worker = spawn(Arc::clone(&schedules), Arc::clone(&signal));
    std::thread::park_timeout(Duration::from_millis(100));
    let entries = seams.entries_calls.load(Ordering::Relaxed);
    let followups = seams.followup_calls.load(Ordering::Relaxed);
    assert!(
        entries <= 5,
        "the timer thread must park after a failed delivery, scanned {entries} times in 100ms"
    );
    assert_eq!(followups, 1, "the overdue task is attempted once");
    signal.request();
    std::thread::park_timeout(Duration::from_millis(100));
    let entries_after_request = seams.entries_calls.load(Ordering::Relaxed);
    let followups_after_request = seams.followup_calls.load(Ordering::Relaxed);
    assert!(
        entries_after_request <= entries + 3,
        "one management request retries once and parks again ({entries} -> {entries_after_request})"
    );
    assert_eq!(
        followups_after_request, 2,
        "the management request retries the failed task once"
    );
    signal.shutdown();
    assert!(
        worker.join().is_ok(),
        "the runtime thread joins on shutdown"
    );
}
