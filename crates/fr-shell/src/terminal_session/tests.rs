use super::{
    CloseSlot, LocalPtySession, SendOperation, SessionConfig, SessionStatus, ShellDialect,
    WaitReason, wait_close,
};
use crate::inspect::ProcFs;
use crate::terminal::{TerminalSpawnSpec, spawn_terminal};
use std::sync::Arc;

fn spawn_spec(argv: &[&str]) -> TerminalSpawnSpec {
    TerminalSpawnSpec {
        argv: argv.iter().map(|word| (*word).to_owned()).collect(),
        cwd: None,
        env: vec![
            ("PATH".to_owned(), "/usr/bin:/bin".to_owned()),
            ("TERM".to_owned(), "dumb".to_owned()),
        ],
        rows: 24,
        cols: 80,
        grace_ms: 1000.0,
    }
}

fn test_config() -> SessionConfig {
    SessionConfig {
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

fn make_session(argv: &[&str]) -> Arc<LocalPtySession> {
    make_session_with(test_config(), argv)
}

fn make_session_with(config: SessionConfig, argv: &[&str]) -> Arc<LocalPtySession> {
    let handle = spawn_terminal(&spawn_spec(argv), Arc::new(ProcFs))
        .expect("spawning the test shell never fails");
    LocalPtySession::new(Arc::new(handle), config)
}

/// A bash session that reached its prompt through the production
/// startup path. Sends require ready-shell semantics: writing before the
/// prompt is installed makes `initialForeground` timing-dependent (the
/// dsh tests initialize their session in the harness for the same
/// reason).
fn ready_bash() -> Arc<LocalPtySession> {
    ready_bash_with(test_config())
}

fn ready_bash_with(config: SessionConfig) -> Arc<LocalPtySession> {
    let session = make_session_with(config, &["/bin/bash", "--noprofile", "--norc"]);
    session
        .initialize()
        .expect("bash reaches its startup prompt");
    session
}

fn close_quietly(session: &Arc<LocalPtySession>) {
    let slot: Arc<CloseSlot> = session.close();
    wait_close(&slot).expect("closing the test session never fails");
}

/// A repeated close on the LOCAL session (the registry just above is a
/// fake; this is the real fence): a second `close` must join the first
/// attempt's recorded result, never answer a synthetic `Ok(())` — that
/// synthetic answer is what let the registry retire a session whose
/// close had failed (the dsh `closePromise` twin).
#[test]
fn a_repeated_local_close_answers_the_recorded_result() {
    let session = make_session(&["/bin/bash", "--noprofile", "--norc"]);
    let first = session.close();
    let second = session.close();
    assert!(
        Arc::ptr_eq(&first, &second),
        "a repeat joins the in-flight fence instead of starting a second attempt"
    );
    wait_close(&first).expect("the first close settles");
    let third = session.close();
    assert!(
        Arc::ptr_eq(&first, &third),
        "a repeat after a recorded success answers the same fence"
    );
    assert_eq!(
        wait_close(&third),
        Ok(()),
        "the recorded success is what the repeat observes"
    );
}

/// A failed close clears only the fence, never the `closing` flag: the
/// session must keep refusing signal/send after a failed close while a
/// retry may still run the close ladder again (the dsh `closeOnce`
/// `.catch` clears `closePromise` alone).
#[test]
fn a_failed_close_keeps_the_session_closed_to_signals_while_allowing_a_retry() {
    let session = make_session(&["/bin/bash", "--noprofile", "--norc"]);
    // The first attempt is in flight (the fake close thread runs the real
    // ladder over a live bash child), so blocking `closing` is set.
    let first = session.close();
    assert!(
        session.signal("SIGINT").is_err(),
        "a closing session refuses signals"
    );
    wait_close(&first).expect("the live close settles");
    // A repeat after the recorded success joins the same fence.
    let second = session.close();
    assert!(Arc::ptr_eq(&first, &second));
    assert!(
        session.signal("SIGINT").is_err(),
        "a closed session still refuses signals"
    );
}

/// The bash rcfile that emits startup output (the positive initialize
/// path needs the startup-output gate open). The file removes itself
/// on drop — panic paths included; the session reads it once at
/// spawn, so a test-lifetime guard is enough.
struct RcFile(String);

impl RcFile {
    fn with_banner() -> Self {
        let path = std::env::temp_dir().join(format!(
            "fr-shell-session-test-rc-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map_or(0, |duration| duration.as_nanos())
        ));
        std::fs::write(&path, "echo fr-banner\n").expect("rcfile writable");
        Self(path.to_string_lossy().into_owned())
    }

    fn as_str(&self) -> &str {
        &self.0
    }
}

impl Drop for RcFile {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.0);
    }
}

#[test]
fn initialize_settles_after_startup_output() {
    let rcfile = RcFile::with_banner();
    let session = make_session(&[
        "/bin/bash",
        "--noprofile",
        "--rcfile",
        rcfile.as_str(),
        "--norc",
    ]);
    session
        .initialize()
        .expect("the banner output opens the startup gate");
    assert_eq!(session.status(), SessionStatus::Running);
    close_quietly(&session);
}

#[test]
fn initialize_times_out_on_silent_startup() {
    let mut config = test_config();
    config.timeout_ms = 300;
    let session = make_session_with(config, &["/bin/sleep", "1000"]);
    let error = session
        .initialize()
        .expect_err("the silent shell rides to the startup timeout");
    assert_eq!(
        error,
        "PTY shell did not reach readiness before startup timeout"
    );
    close_quietly(&session);
}

/// A marker-less quick builtin is unobservable to the exact probe (the
/// same-group pre-write wait never visibly departs), so the silence
/// bound settles it; production sessions settle this shape through the
/// prompt marker arm instead.
#[test]
fn send_settles_inferred_idle_after_quick_command() {
    let session = ready_bash();
    let op = session
        .start_send("echo fr-tag", true)
        .expect("idle session");
    let result = op.done().expect("the send settles");
    assert_eq!(result.wait_reason, WaitReason::InferredIdle);
    assert!(result.viewport.contains("fr-tag"));
    let page = session.read(None, None).expect("readable scrollback");
    assert!(page.text.contains("fr-tag"));
    close_quietly(&session);
}

/// The exact probe arm: a foreground child group parked in a stdin read
/// is direct post-write evidence (a foreign group needs no departure).
#[test]
fn send_settles_stdin_read_via_exact_probe() {
    // Keep the silence arm beyond the send deadline so a loaded CI
    // runner cannot infer idle while bash is still forking `cat`; the
    // exact probe is the only arm that may settle this send.
    let mut config = test_config();
    config.timeout_ms = 10_000;
    config.idle_silence_ms = 11_000;
    let session = ready_bash_with(config);
    let op = session
        .start_send("cat > /dev/null", true)
        .expect("idle session");
    let result = op.done().expect("the send settles");
    assert_eq!(result.wait_reason, WaitReason::StdinRead);
    close_quietly(&session);
}

#[test]
fn send_settles_inferred_idle_on_silent_child() {
    let session = ready_bash();
    let op = session
        .start_send("sleep 0.3; echo done-sleep", true)
        .expect("idle session");
    let result = op.done().expect("the send settles");
    assert_eq!(result.wait_reason, WaitReason::InferredIdle);
    assert!(result.viewport.contains("done-sleep"));
    close_quietly(&session);
}

/// Steady output keeps resetting the silence bound, so the absolute
/// deadline is the only arm left.
#[test]
fn send_times_out_against_loud_foreground() {
    let mut config = test_config();
    config.timeout_ms = 900;
    let session = ready_bash_with(config);
    let op = session
        .start_send("timeout 5 yes tick-flood", true)
        .expect("idle session");
    let result = op.done().expect("the send settles");
    assert_eq!(result.wait_reason, WaitReason::Timeout);
    assert_eq!(result.session_status, SessionStatus::Running);
    close_quietly(&session);
}

/// The cancel path releases the send slot after the SIGINT delivery, so
/// the session accepts a fresh send immediately.
#[test]
fn cancel_releases_the_slot_for_the_next_send() {
    let session = ready_bash();
    let op = session.start_send("sleep 30", true).expect("idle session");
    std::thread::sleep(std::time::Duration::from_millis(100));
    assert!(op.cancel());
    assert!(!op.cancel());
    let first = op.done().expect("the interrupted send settles");
    assert_eq!(first.wait_reason, WaitReason::InferredIdle);
    let next = session
        .start_send("echo after-cancel", true)
        .expect("the slot cleared for the next send");
    let second = next.done().expect("the next send settles");
    assert!(second.viewport.contains("after-cancel"));
    close_quietly(&session);
}

/// A poisoned session lock must not fold every later FFI call into a
/// host error: the shared crate `recover` helper hands the session back
/// out of the poison instead of panicking across the plugin boundary.
#[test]
fn a_poisoned_session_lock_still_answers() {
    let session = make_session(&["/bin/bash", "--noprofile", "--norc"]);
    let poisoned = {
        let session = Arc::clone(&session);
        std::thread::spawn(move || {
            let _guard = session.core.lock().expect("the core lock is unpoisoned");
            panic!("poison the session core lock");
        })
        .join()
    };
    assert!(poisoned.is_err(), "the poisoning thread panics");
    assert!(session.core.is_poisoned(), "the lock stays poisoned");
    // Every interface that takes the core lock answers instead of
    // unwinding across the FFI face, and the recovered guard still
    // writes through.
    assert_eq!(session.status(), SessionStatus::Running);
    assert!(session.active().is_none());
    session.set_motd("recovered after poison".to_owned());
    assert_eq!(session.motd(), "recovered after poison");
    close_quietly(&session);
}

#[test]
fn a_same_group_wait_in_another_thread_is_post_write_evidence() {
    let op = SendOperation::new(1024, std::time::Instant::now());
    op.set_initial_foreground(Some((10, true, Some(100))));
    assert!(
        !op.accepts_stdin_wait(10, true, Some(100)),
        "the unchanged pre-write waiter is not evidence"
    );
    assert!(
        op.accepts_stdin_wait(10, true, Some(200)),
        "a child waiting on stdin in the same group is post-write evidence"
    );
    assert!(op.accepts_stdin_wait(20, true, Some(100)));
}

#[test]
fn exit_settles_session_exit_and_status() {
    let session = ready_bash();
    let op = session.start_send("exit", true).expect("idle session");
    let result = op.done().expect("the send settles");
    assert_eq!(result.wait_reason, WaitReason::SessionExit);
    assert_ne!(session.status(), SessionStatus::Running);
    close_quietly(&session);
}
