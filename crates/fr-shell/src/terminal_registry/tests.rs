use std::sync::atomic::{AtomicBool, Ordering};
use std::thread;

use super::*;
use crate::inspect::ProcFs;
use crate::terminal::{TerminalSpawnSpec, spawn_terminal};
use crate::terminal_session::{LocalPtySession, SendResult, ShellDialect, WaitReason};

type Gate = Arc<(Mutex<bool>, Condvar)>;

fn gate(open: bool) -> Gate {
    Arc::new((Mutex::new(open), Condvar::new()))
}

fn open_gate(gate: &Gate) {
    *recover(&gate.0) = true;
    gate.1.notify_all();
}

fn wait_until(mut predicate: impl FnMut() -> bool, label: &str) {
    let deadline = Instant::now() + Duration::from_millis(2000);
    while !predicate() {
        assert!(Instant::now() < deadline, "timed out waiting: {label}");
        thread::sleep(Duration::from_millis(5));
    }
}

fn live_flag() -> Arc<AtomicBool> {
    Arc::new(AtomicBool::new(true))
}

fn registry_with(flag: &Arc<AtomicBool>) -> Arc<TerminalRegistry> {
    let flag = Arc::clone(flag);
    Arc::new(TerminalRegistry::new(Box::new(move |owner| {
        owner.starts_with('a') && flag.load(Ordering::SeqCst)
    })))
}

fn canned_send_result() -> SendResult {
    SendResult {
        viewport: String::new(),
        wait_reason: WaitReason::InferredIdle,
        session_status: SessionStatus::Running,
        truncated: false,
    }
}

/// A process-unique fake pid. The host-exit registry is a process
/// global shared by every test in this binary, so a constant pid would
/// let two concurrent spawns collide on one registration (the retired
/// registration of one test would then erase the other's). A unique pid
/// per session keeps every `contains`/`retire` exact.
fn next_fake_pid() -> u32 {
    static NEXT: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(1_900_000);
    NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
}

fn fake_session(
    send_op: Option<Arc<SendOperation>>,
    close_gate: Option<Gate>,
    close_error: Option<String>,
) -> Arc<FakeSession> {
    Arc::new(FakeSession {
        pid_value: Some(next_fake_pid()),
        status_value: Mutex::new(SessionStatus::Running),
        motd_text: "ready".to_owned(),
        closed_reasons: Mutex::new(Vec::new()),
        close_gate,
        close_error,
        send_op,
        send_error: None,
        read_text: String::new(),
    })
}

enum FakeSpawnResult {
    Session(Arc<FakeSession>),
    Fail {
        message: String,
        cleanup: Option<String>,
    },
}

struct FakeBackend {
    backend_type: String,
    hold: Option<Gate>,
    live_flag: Option<Arc<AtomicBool>>,
    result: FakeSpawnResult,
}

impl TerminalBackend for FakeBackend {
    fn backend_type(&self) -> &str {
        &self.backend_type
    }

    fn spawn(
        &self,
        _spec: &BackendSpawnSpec,
    ) -> Result<Arc<dyn BackendSession>, BackendSpawnError> {
        if let Some(hold) = &self.hold {
            let mut open = recover(&hold.0);
            while !*open {
                open = hold
                    .1
                    .wait(open)
                    .unwrap_or_else(std::sync::PoisonError::into_inner);
            }
            drop(open);
        }
        if let Some(live_flag) = &self.live_flag {
            live_flag.store(false, Ordering::SeqCst);
        }
        match &self.result {
            FakeSpawnResult::Session(session) => Ok(Arc::clone(session) as Arc<dyn BackendSession>),
            FakeSpawnResult::Fail { message, cleanup } => Err(BackendSpawnError {
                message: message.clone(),
                cleanup: cleanup.clone(),
            }),
        }
    }
}

struct FakeSession {
    pid_value: Option<u32>,
    status_value: Mutex<SessionStatus>,
    motd_text: String,
    closed_reasons: Mutex<Vec<String>>,
    close_gate: Option<Gate>,
    close_error: Option<String>,
    send_op: Option<Arc<SendOperation>>,
    send_error: Option<String>,
    read_text: String,
}

impl crate::host_exit::HostExitTarget for FakeSession {}

impl BackendSession for FakeSession {
    fn pid(&self) -> Option<u32> {
        self.pid_value
    }

    fn status(&self) -> SessionStatus {
        recover(&self.status_value).clone()
    }

    fn motd(&self) -> String {
        self.motd_text.clone()
    }

    fn read(&self, offset: Option<usize>, count: Option<usize>) -> Result<ReadPage, String> {
        let total_lines = usize::from(!self.read_text.is_empty());
        Ok(ReadPage {
            text: self.read_text.clone(),
            total_lines,
            line_begin: offset.unwrap_or(0),
            line_end: offset.unwrap_or(0) + count.unwrap_or(1).min(1),
            truncated: false,
        })
    }

    fn signal(&self, _name: &str) -> Result<i64, String> {
        Ok(4242)
    }

    fn write_input(&self, _text: &str) -> Result<(), String> {
        Ok(())
    }

    fn start_send(
        self: Arc<Self>,
        _text: &str,
        _submit: bool,
    ) -> Result<Arc<SendOperation>, String> {
        if let Some(error) = &self.send_error {
            return Err(error.clone());
        }
        Ok(self
            .send_op
            .clone()
            .expect("the fake session carries a send operation"))
    }

    fn resize(&self, _cols: u16, _rows: u16) -> Result<(), String> {
        Ok(())
    }

    fn close(self: Arc<Self>, reason: &str) -> Arc<CloseSlot> {
        recover(&self.closed_reasons).push(reason.to_owned());
        let slot = Arc::new(CloseSlot::default());
        let error = self.close_error.clone();
        if let Some(close_gate) = &self.close_gate {
            // The fence returns promptly; a settle thread honors the
            // gate (the BackendSession close contract).
            let gate = Arc::clone(close_gate);
            let settled_slot = Arc::clone(&slot);
            thread::spawn(move || {
                let mut open = recover(&gate.0);
                while !*open {
                    open = gate
                        .1
                        .wait(open)
                        .unwrap_or_else(std::sync::PoisonError::into_inner);
                }
                drop(open);
                *recover(&settled_slot.result) = Some(error.map_or(Ok(()), Err));
                settled_slot.ready.notify_all();
            });
        } else {
            *recover(&slot.result) = Some(error.map_or(Ok(()), Err));
            slot.ready.notify_all();
        }
        slot
    }
}

fn request(backend_type: &str, name: Option<&str>) -> SpawnRequest {
    SpawnRequest {
        backend_type: backend_type.to_owned(),
        name: name.map(str::to_owned),
        cwd: None,
        interactive: false,
    }
}

fn registered<B: TerminalBackend + 'static>(
    registry: &TerminalRegistry,
    backend: B,
) -> Arc<dyn TerminalBackend> {
    let backend: Arc<dyn TerminalBackend> = Arc::new(backend);
    registry
        .register_backend(Arc::clone(&backend))
        .expect("the test backend registers");
    backend
}

fn test_session_config() -> crate::terminal_session::SessionConfig {
    crate::terminal_session::SessionConfig {
        shell_dialect: ShellDialect::Bash,
        shell_path: "/bin/bash".to_owned(),
        shell_args: vec!["--noprofile".to_owned(), "--norc".to_owned()],
        rows: 24,
        cols: 80,
        scrollback_lines: 500,
        scrollback_max_bytes: 64 * 1024,
        max_read_bytes: 16 * 1024,
        poll_interval_ms: 10,
        exact_probe_after_ms: 60,
        idle_silence_ms: 250,
        handoff_grace_ms: 40,
        prompt_tail_grace_ms: 0,
        timeout_ms: 4000,
        dispose_grace_ms: 250,
    }
}

/// A real backend that spawns `/bin/cat` in a PTY and completes its
/// startup sequence (the batch 3 bash backend shape).
struct RealCatBackend;

impl TerminalBackend for RealCatBackend {
    fn backend_type(&self) -> &'static str {
        "cat"
    }

    fn spawn(&self, spec: &BackendSpawnSpec) -> Result<Arc<dyn BackendSession>, BackendSpawnError> {
        let handle = spawn_terminal(
            &TerminalSpawnSpec {
                argv: vec![
                    "/bin/sh".to_owned(),
                    "-c".to_owned(),
                    "echo ready; exec cat".to_owned(),
                ],
                cwd: spec.cwd.clone(),
                env: vec![
                    ("PATH".to_owned(), "/usr/bin:/bin".to_owned()),
                    ("TERM".to_owned(), "dumb".to_owned()),
                ],
                rows: 24,
                cols: 80,
                grace_ms: 1000.0,
            },
            Arc::new(ProcFs),
        )
        .map_err(|error| BackendSpawnError {
            message: error,
            cleanup: None,
        })?;
        let session = LocalPtySession::new(Arc::new(handle), test_session_config());
        if let Err(error) = session.initialize() {
            let _ = wait_close(&LocalPtySession::close(&session));
            return Err(BackendSpawnError {
                message: error,
                cleanup: None,
            });
        }
        Ok(session as Arc<dyn BackendSession>)
    }
}

#[test]
fn backend_registration_shape() {
    let flag = live_flag();
    let registry = registry_with(&flag);
    let empty = Arc::new(EmptyBackend);
    let error = registry.register_backend(empty).unwrap_err();
    assert_eq!(error.message, "pty backend type must be non-empty");
    assert_eq!(error.code, None);

    let first = registered(
        &registry,
        FakeBackend {
            backend_type: "bash".to_owned(),
            hold: None,
            live_flag: None,
            result: FakeSpawnResult::Session(fake_session(None, None, None)),
        },
    );
    registered(
        &registry,
        FakeBackend {
            backend_type: "pwsh".to_owned(),
            hold: None,
            live_flag: None,
            result: FakeSpawnResult::Session(fake_session(None, None, None)),
        },
    );
    assert_eq!(registry.list_backends(), vec!["bash", "pwsh"]);

    let duplicate = Arc::new(FakeBackend {
        backend_type: "bash".to_owned(),
        hold: None,
        live_flag: None,
        result: FakeSpawnResult::Session(fake_session(None, None, None)),
    });
    let error = registry.register_backend(duplicate).unwrap_err();
    assert_eq!(
        error.message,
        "a PTY backend named \"bash\" is already registered"
    );
    assert_eq!(error.code, Some(TerminalErrorCode::DuplicateBackend));

    registry.unregister_backend(&first);
    assert_eq!(registry.list_backends(), vec!["pwsh"]);
}

struct EmptyBackend;

impl TerminalBackend for EmptyBackend {
    fn backend_type(&self) -> &'static str {
        ""
    }

    fn spawn(
        &self,
        _spec: &BackendSpawnSpec,
    ) -> Result<Arc<dyn BackendSession>, BackendSpawnError> {
        unreachable!("the empty-type backend never spawns")
    }
}

#[test]
fn spawn_validates_backend_and_name() {
    let flag = live_flag();
    let registry = registry_with(&flag);
    let missing = registry.spawn("a1", &request("bash", None)).unwrap_err();
    assert_eq!(missing.message, "no PTY backend registered for \"bash\"");
    assert_eq!(missing.code, Some(TerminalErrorCode::NoBackend));

    registered(
        &registry,
        FakeBackend {
            backend_type: "bash".to_owned(),
            hold: None,
            live_flag: None,
            result: FakeSpawnResult::Session(fake_session(None, None, None)),
        },
    );
    let empty_name = registry
        .spawn("a1", &request("bash", Some("")))
        .unwrap_err();
    assert_eq!(empty_name.message, "PTY session name must be non-empty");
    assert_eq!(empty_name.code, None);
}

#[test]
fn spawn_rejects_duplicate_names() {
    let flag = live_flag();
    let registry = registry_with(&flag);
    registered(
        &registry,
        FakeBackend {
            backend_type: "bash".to_owned(),
            hold: None,
            live_flag: None,
            result: FakeSpawnResult::Session(fake_session(None, None, None)),
        },
    );
    registry
        .spawn("a1", &request("bash", Some("main")))
        .expect("the first named spawn publishes");
    let published = registry
        .spawn("a1", &request("bash", Some("main")))
        .unwrap_err();
    assert_eq!(
        published.message,
        "PTY session name \"main\" already exists for this owner"
    );
    assert_eq!(published.code, Some(TerminalErrorCode::DuplicateName));

    let held = gate(false);
    registered(
        &registry,
        FakeBackend {
            backend_type: "pwsh".to_owned(),
            hold: Some(Arc::clone(&held)),
            live_flag: None,
            result: FakeSpawnResult::Session(fake_session(None, None, None)),
        },
    );
    let spawner = Arc::clone(&registry);
    let in_flight = thread::spawn(move || {
        spawner.spawn(
            "a1",
            &SpawnRequest {
                backend_type: "pwsh".to_owned(),
                name: Some("held".to_owned()),
                cwd: None,
                interactive: false,
            },
        )
    });
    wait_until(
        || registry.pending_len_for_test() == 1,
        "the held spawn to enlist its pending fence",
    );
    // The in-flight spawn already reserved the name, so the duplicate
    // surfaces the reserved-name text from the second call.
    let reserved = registry
        .spawn("a1", &request("bash", Some("held")))
        .unwrap_err();
    assert_eq!(
        reserved.message,
        "PTY session name \"held\" is already being created"
    );
    assert_eq!(reserved.code, Some(TerminalErrorCode::DuplicateName));

    open_gate(&held);
    let spawn = in_flight
        .join()
        .expect("the held spawn thread joins")
        .expect("the released spawn publishes");
    assert_eq!(spawn.session_id, "pty-2");
}

#[test]
fn spawn_rejects_dead_owner_at_entry() {
    let flag = live_flag();
    flag.store(false, Ordering::SeqCst);
    let registry = registry_with(&flag);
    let error = registry.spawn("a1", &request("bash", None)).unwrap_err();
    assert_eq!(
        error.message,
        "agent \"a1\" is not the registered PTY owner"
    );
    assert_eq!(error.code, Some(TerminalErrorCode::OwnerNotLive));
    assert!(!registry.has_owner_activity("a1"));
}

#[test]
fn spawn_owner_death_rolls_back() {
    let flag = live_flag();
    let registry = registry_with(&flag);
    let session = fake_session(None, None, None);
    registered(
        &registry,
        FakeBackend {
            backend_type: "bash".to_owned(),
            hold: None,
            live_flag: Some(Arc::clone(&flag)),
            result: FakeSpawnResult::Session(Arc::clone(&session)),
        },
    );
    let error = registry.spawn("a1", &request("bash", None)).unwrap_err();
    assert_eq!(error.message, "PTY owner is no longer live");
    assert_eq!(error.code, Some(TerminalErrorCode::OwnerNotLive));
    assert_eq!(
        recover(&session.closed_reasons).as_slice(),
        ["PTY spawn rolled back"]
    );
    assert_eq!(registry.list("a1"), Vec::new());
    assert!(!registry.has_owner_activity("a1"));
}

#[test]
fn spawn_service_disposing_mid_flight() {
    let flag = live_flag();
    let registry = registry_with(&flag);
    let held = gate(false);
    let session = fake_session(None, None, None);
    registered(
        &registry,
        FakeBackend {
            backend_type: "bash".to_owned(),
            hold: Some(Arc::clone(&held)),
            live_flag: None,
            result: FakeSpawnResult::Session(Arc::clone(&session)),
        },
    );
    let spawner = Arc::clone(&registry);
    let in_flight = thread::spawn(move || spawner.spawn("a1", &request("bash", None)));
    wait_until(
        || registry.has_owner_activity("a1"),
        "the held spawn to enlist its pending fence",
    );
    let disposer = Arc::clone(&registry);
    let disposing = thread::spawn(move || disposer.dispose_all());
    wait_until(
        || registry.lock_disposing_for_test(),
        "the dispose sweep to mark the service disposing",
    );
    open_gate(&held);
    let spawn = in_flight.join().expect("the spawn thread joins");
    let error = spawn.unwrap_err();
    assert_eq!(error.message, "PTY service is disposing");
    assert_eq!(error.code, Some(TerminalErrorCode::ServiceDisposing));
    assert_eq!(
        recover(&session.closed_reasons).as_slice(),
        ["PTY spawn rolled back"]
    );
    disposing
        .join()
        .expect("the dispose thread joins")
        .expect("the dispose sweep succeeds");

    let after = registry.spawn("a1", &request("bash", None)).unwrap_err();
    assert_eq!(after.message, "PTY service is disposing");
    assert_eq!(after.code, Some(TerminalErrorCode::ServiceDisposing));
    assert_eq!(registry.list_backends(), Vec::<String>::new());
}

/// The whole crate now shares one poison-recovery policy (`recover`), so
/// the `Condvar` waits must recover too: a notify on a poisoned state
/// lock must still wake the waiter and hand back the mutated state, not
/// hang until the timeout (the `Condvar` poison arm returns the guard, so
/// `into_inner` recovers the wait exactly like the plain lock).
#[test]
fn a_notified_wait_recovers_a_poisoned_state_lock() {
    let flag = live_flag();
    let registry = registry_with(&flag);
    let poisoned = {
        let registry = Arc::clone(&registry);
        std::thread::spawn(move || {
            let _guard = registry.state.lock().expect("the state lock starts clean");
            panic!("poison the registry state lock");
        })
        .join()
    };
    assert!(poisoned.is_err(), "the poisoning thread panics");
    assert!(
        registry.state.is_poisoned(),
        "the registry state lock stays poisoned"
    );

    // A waiter parks on the (poisoned) lock and is woken by a notify.
    let moving = Arc::clone(&registry);
    let waiter = std::thread::spawn(move || {
        // One expression so the guard is consumed by the wait rather
        // than dropped first (the `significant_drop_tightening` read).
        let (state, _timeout) = moving
            .settled_ready
            .wait_timeout(recover(&moving.state), std::time::Duration::from_secs(5))
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        state.next_token
    });
    std::thread::sleep(std::time::Duration::from_millis(50));
    {
        let mut state = recover(&registry.state);
        state.next_token = 77;
    }
    registry.settled_ready.notify_all();
    let seen = waiter.join().expect("the waiter joins");
    assert_eq!(
        seen, 77,
        "the waiter saw the mutation, not a hang or a stale 0"
    );
}

#[test]
fn owned_lookup_errors() {
    let flag = live_flag();
    let registry = registry_with(&flag);
    registered(
        &registry,
        FakeBackend {
            backend_type: "bash".to_owned(),
            hold: None,
            live_flag: None,
            result: FakeSpawnResult::Session(fake_session(None, None, None)),
        },
    );
    let missing = registry.read("a1", "pty-9", None, None).unwrap_err();
    assert_eq!(missing.message, "unknown PTY session pty-9");
    assert_eq!(missing.code, Some(TerminalErrorCode::NoSession));

    let spawned = registry
        .spawn("a1", &request("bash", None))
        .expect("the owned spawn publishes");
    let foreign = registry
        .read("a2", &spawned.session_id, None, None)
        .unwrap_err();
    assert_eq!(
        foreign.message,
        format!(
            "PTY session {} belongs to another agent",
            spawned.session_id
        )
    );
    assert_eq!(foreign.code, Some(TerminalErrorCode::ForeignSession));
}

#[test]
fn start_send_exclusive_and_settled_release() {
    let flag = live_flag();
    let registry = registry_with(&flag);
    let operation = SendOperation::new(4 * 1024, Instant::now());
    let close_gate = gate(false);
    registered(
        &registry,
        FakeBackend {
            backend_type: "bash".to_owned(),
            hold: None,
            live_flag: None,
            result: FakeSpawnResult::Session(fake_session(
                Some(Arc::clone(&operation)),
                Some(Arc::clone(&close_gate)),
                None,
            )),
        },
    );
    let spawned = registry
        .spawn("a1", &request("bash", None))
        .expect("the owned spawn publishes");
    let first = registry
        .start_send("a1", &spawned.session_id, "echo hi", true)
        .expect("the first send starts");
    let second = registry
        .start_send("a1", &spawned.session_id, "echo again", true)
        .unwrap_err();
    assert_eq!(
        second.message,
        format!(
            "PTY session {} already has an active send",
            spawned.session_id
        )
    );
    assert_eq!(second.code, Some(TerminalErrorCode::SendActive));

    first.test_settle(canned_send_result());
    wait_until(|| first.is_settled(), "the canned settle to land");
    registry
        .start_send("a1", &spawned.session_id, "echo third", true)
        .expect("the settled send releases the exclusive slot");

    // During the gated close the send faces the closing fence.
    let closer = Arc::clone(&registry);
    let kill_id = spawned.session_id.clone();
    let closer_thread = thread::spawn(move || closer.kill("a1", &kill_id, "test done"));
    let mut closing = None;
    wait_until(
        || {
            closing = registry
                .start_send("a1", &spawned.session_id, "echo late", true)
                .err();
            closing
                .as_ref()
                .is_some_and(|failure| failure.message.ends_with("is closing"))
        },
        "the closing fence to face the send",
    );
    assert_eq!(closing.expect("the closing failure reads").code, None);
    open_gate(&close_gate);
    assert!(
        closer_thread
            .join()
            .expect("the fenced close joins")
            .expect("the close settles")
    );
    // After the quiescent close the session is removed (dsh semantics).
    let gone = registry
        .start_send("a1", &spawned.session_id, "echo late", true)
        .unwrap_err();
    assert_eq!(
        gone.message,
        format!("unknown PTY session {}", spawned.session_id)
    );
}

#[test]
fn kill_fence_shares_one_close_under_concurrency() {
    let flag = live_flag();
    let registry = registry_with(&flag);
    let settle_gate = gate(false);
    registered(
        &registry,
        FakeBackend {
            backend_type: "bash".to_owned(),
            hold: None,
            live_flag: None,
            result: FakeSpawnResult::Session(fake_session(
                None,
                Some(Arc::clone(&settle_gate)),
                Some("boom".to_owned()),
            )),
        },
    );
    let spawned = registry
        .spawn("a1", &request("bash", None))
        .expect("the owned spawn publishes");
    let closer = Arc::clone(&registry);
    let session_id = spawned.session_id.clone();
    let first = thread::spawn(move || closer.kill("a1", &session_id, "done"));
    let fence_id = spawned.session_id.clone();
    wait_until(
        || registry.closing_fence_for_test("a1", &fence_id),
        "the closing fence to arm",
    );
    let second_caller = Arc::clone(&registry);
    let second_id = spawned.session_id.clone();
    let second = thread::spawn(move || second_caller.kill("a1", &second_id, "again"));
    open_gate(&settle_gate);
    let first_error = first
        .join()
        .expect("the first kill joins")
        .expect_err("the failing close reports");
    assert_eq!(first_error.message, "boom");
    // The concurrent killer shares one fence and one failure under every
    // interleaving: it either awaits the same fence or retries the close
    // after the fence cleared.
    let second_error = second
        .join()
        .expect("the second kill joins")
        .expect_err("the shared close failure reports");
    assert_eq!(second_error.message, "boom");
    // A failed close keeps its record enlisted with a cleared fence.
    let listed = registry.list("a1");
    assert_eq!(listed.len(), 1);
    assert_eq!(listed[0].session_id, spawned.session_id);
    assert!(!registry.closing_fence_for_test("a1", &fence_id));
}

/// A retried close after a recorded failure must start a FRESH attempt
/// and report that attempt's real outcome, never answer a synthetic
/// `Ok(())`: the old shell filled every repeat with `Ok(())`, which let
/// `kill` retire a session whose close had failed.
#[test]
fn a_retried_close_runs_again_and_reports_the_real_outcome() {
    let flag = live_flag();
    let registry = registry_with(&flag);
    registered(
        &registry,
        FakeBackend {
            backend_type: "bash".to_owned(),
            hold: None,
            live_flag: None,
            result: FakeSpawnResult::Session(fake_session(None, None, Some("boom".to_owned()))),
        },
    );
    let spawned = registry
        .spawn("a1", &request("bash", None))
        .expect("the owned spawn publishes");
    let first = registry
        .kill("a1", &spawned.session_id, "first")
        .expect_err("the first close fails");
    assert_eq!(first.message, "boom");
    // The failing fence clears on `kill`'s retry arm; a second close
    // must actually run again (so it fails again with the same reason,
    // not succeed out of a cached answer).
    let second = registry
        .kill("a1", &spawned.session_id, "retry")
        .expect_err("the retried close reports its own failure");
    assert_eq!(
        second.message, "boom",
        "the retry reran the close instead of answering a synthetic Ok"
    );
    assert_eq!(
        registry.list("a1").len(),
        1,
        "a still-failing close keeps the session enlisted"
    );
    // A third close with the same shape still fails: nothing about the
    // failed attempts ever reads as success.
    let third = registry
        .kill("a1", &spawned.session_id, "again")
        .expect_err("a still-failing close keeps failing");
    assert_eq!(third.message, "boom");
}

/// A pending spawn whose backend never settles must not park the
/// dispose drain forever: the settlement wait is bounded and names the
/// runaway spawn on the diagnostic sink, while the row still leaves the
/// pending table.
#[test]
fn an_unsettled_pending_spawn_is_abandoned_with_a_diagnostic() {
    let flag = live_flag();
    let messages: Arc<Mutex<Vec<String>>> = Arc::new(Mutex::new(Vec::new()));
    let sink = Arc::clone(&messages);
    let registry = Arc::new(
        TerminalRegistry::new(Box::new(move |owner| {
            owner.starts_with('a') && flag.load(Ordering::SeqCst)
        }))
        .with_warn(Box::new(move |message| recover(&sink).push(message)))
        // A short budget keeps the test fast; the production value is
        // the same mechanism.
        .with_settle_budget(Duration::from_millis(30)),
    );
    registered(
        &registry,
        FakeBackend {
            backend_type: "bash".to_owned(),
            hold: Some(gate(false)),
            live_flag: None,
            result: FakeSpawnResult::Session(fake_session(None, None, None)),
        },
    );
    // The spawn blocks inside the backend setup (the hold gate never
    // opens): the pending row never settles.
    let holder = Arc::clone(&registry);
    std::thread::spawn(move || holder.spawn("a1", &request("bash", None)));
    wait_until(
        || registry.has_owner_activity("a1"),
        "the unpublished spawn to enlist",
    );
    let started = Instant::now();
    let outcome = registry.dispose_owned("a1");
    assert!(
        started.elapsed() < Duration::from_secs(2),
        "the settlement wait is bounded instead of parking forever (elapsed {:?})",
        started.elapsed()
    );
    let _ = outcome;
    let named = {
        let lines = recover(&messages);
        lines
            .iter()
            .any(|line| line.contains("PTY spawn settlement did not arrive"))
    };
    assert!(named, "the abandoned spawn is named on the sink");
}

#[test]
fn has_owner_activity_spans_spawn_to_close() {
    let flag = live_flag();
    let registry = registry_with(&flag);
    assert!(!registry.has_owner_activity("a1"));
    let held = gate(false);
    registered(
        &registry,
        FakeBackend {
            backend_type: "bash".to_owned(),
            hold: Some(Arc::clone(&held)),
            live_flag: None,
            result: FakeSpawnResult::Session(fake_session(None, None, None)),
        },
    );
    let holder = Arc::clone(&registry);
    let in_flight = thread::spawn(move || holder.spawn("a1", &request("bash", None)));
    wait_until(
        || registry.has_owner_activity("a1"),
        "the unpublished spawn to count as activity",
    );
    open_gate(&held);
    let spawned = in_flight
        .join()
        .expect("the held spawn joins")
        .expect("the held spawn publishes");
    assert!(registry.has_owner_activity("a1"));
    registry
        .kill("a1", &spawned.session_id, "done")
        .expect("the close settles");
    assert!(!registry.has_owner_activity("a1"));
}

/// A published PTY session registers its shell group for the
/// process-exit force-stop, and closing it retires that registration.
///
/// The defect this pins: the host-exit leg had no caller, so a the
/// shutdown grace expiring mid-teardown orphaned every PTY descendant.
#[test]
fn a_published_terminal_registers_and_retires_its_host_exit_group() {
    let flag = live_flag();
    let registry = registry_with(&flag);
    let session = fake_session(None, None, None);
    let pid = session.pid().expect("the fake carries a pid").cast_signed();
    // The per-pid predicates are exact even though the registry is a
    // process global: a sibling test's registrations have other pids.
    assert!(
        !crate::host_exit::contains(pid),
        "the fake pid starts unregistered"
    );
    registered(
        &registry,
        FakeBackend {
            backend_type: "bash".to_owned(),
            hold: None,
            live_flag: None,
            result: FakeSpawnResult::Session(Arc::clone(&session)),
        },
    );
    let spawned = registry
        .spawn("a1", &request("bash", Some("main")))
        .expect("the spawn publishes");
    assert!(
        crate::host_exit::contains(pid),
        "the spawned PTY group is registered for the host-exit force-stop"
    );
    registry
        .kill("a1", &spawned.session_id, "test close")
        .expect("the session closes");
    assert!(
        !crate::host_exit::contains(pid),
        "a closed PTY session leaves no host-exit registration behind"
    );
}

#[test]
fn dispose_owned_closes_and_marks_owner_gone() {
    let flag = live_flag();
    let registry = registry_with(&flag);
    let session = fake_session(None, None, None);
    registered(
        &registry,
        FakeBackend {
            backend_type: "bash".to_owned(),
            hold: None,
            live_flag: None,
            result: FakeSpawnResult::Session(Arc::clone(&session)),
        },
    );
    let spawned = registry
        .spawn("a1", &request("bash", Some("main")))
        .expect("the named spawn publishes");
    registry
        .dispose_owned("a1")
        .expect("the owner dispose succeeds");
    assert_eq!(
        recover(&session.closed_reasons).as_slice(),
        ["PTY owner disposed"]
    );
    assert_eq!(registry.list("a1"), Vec::new());
    assert_ne!(spawned.session_id, String::new());

    let gone = registry.spawn("a1", &request("bash", None)).unwrap_err();
    assert_eq!(gone.message, "agent \"a1\" is not the registered PTY owner");
    // The freed name reservation no longer blocks another owner.
    registered(
        &registry,
        FakeBackend {
            backend_type: "pwsh".to_owned(),
            hold: None,
            live_flag: None,
            result: FakeSpawnResult::Session(fake_session(None, None, None)),
        },
    );
    registry
        .spawn("a2", &request("pwsh", Some("main")))
        .expect("the freed name reservation releases");
}

#[test]
fn dispose_all_aggregates_close_failures() {
    let flag = live_flag();
    let registry = registry_with(&flag);
    registered(
        &registry,
        FakeBackend {
            backend_type: "bash".to_owned(),
            hold: None,
            live_flag: None,
            result: FakeSpawnResult::Session(fake_session(
                None,
                None,
                Some("close boom".to_owned()),
            )),
        },
    );
    registered(
        &registry,
        FakeBackend {
            backend_type: "pwsh".to_owned(),
            hold: None,
            live_flag: None,
            result: FakeSpawnResult::Session(fake_session(None, None, None)),
        },
    );
    registry
        .spawn("a1", &request("bash", None))
        .expect("the failing-close spawn publishes");
    registry
        .spawn("a2", &request("pwsh", None))
        .expect("the clean spawn publishes");
    let error = registry.dispose_all().unwrap_err();
    assert_eq!(error.message, "failed to clean up PTY lifecycle");
    assert!(
        error
            .causes
            .contains(&"failed to close 1 PTY session(s)".to_owned())
    );
    // A failed close leaves its record enlisted (the dsh shape).
    assert_eq!(registry.list("a1").len(), 1);
    assert_eq!(registry.list("a2"), Vec::new());

    let after = registry.spawn("a2", &request("pwsh", None)).unwrap_err();
    assert_eq!(after.message, "PTY service is disposing");
}

#[test]
fn backend_cleanup_failure_rolls_into_dispose() {
    let flag = live_flag();
    let registry = registry_with(&flag);
    registered(
        &registry,
        FakeBackend {
            backend_type: "bash".to_owned(),
            hold: None,
            live_flag: None,
            result: FakeSpawnResult::Fail {
                message: "boom".to_owned(),
                cleanup: Some("cleanup boom".to_owned()),
            },
        },
    );
    let error = registry.spawn("a1", &request("bash", None)).unwrap_err();
    assert_eq!(error.message, "boom");
    assert_eq!(error.code, None);
    // The retained cleanup failure keeps the owner visibly active.
    assert!(registry.has_owner_activity("a1"));

    let dispose_error = registry.dispose_all().unwrap_err();
    assert_eq!(dispose_error.message, "failed to clean up PTY lifecycle");
    assert!(
        dispose_error
            .causes
            .contains(&"failed to roll back unpublished PTY setup".to_owned())
    );
    assert!(!registry.has_owner_activity("a1"));
}

#[test]
fn registry_publishes_real_local_session() {
    let flag = live_flag();
    let registry = registry_with(&flag);
    registered(&registry, RealCatBackend);
    let spawned = registry
        .spawn("a1", &request("cat", None))
        .expect("the real local session publishes");
    assert_eq!(spawned.session_id, "pty-1");
    assert_eq!(spawned.backend_type, "cat");
    assert!(spawned.pid.is_some());
    assert_eq!(spawned.status, SessionStatus::Running);
    assert!(spawned.motd.contains("ready"));

    let listed = registry.list("a1");
    assert_eq!(listed.len(), 1);
    assert_eq!(listed[0].session_id, spawned.session_id);
    assert!(registry.has_owner_activity("a1"));

    assert!(
        registry
            .kill("a1", &spawned.session_id, "test done")
            .expect("the real close settles")
    );
    assert_eq!(registry.list("a1"), Vec::new());
    assert!(!registry.has_owner_activity("a1"));
}
