use super::*;
use crate::testutil::{ChildDouble, HostHalves, ScriptedExit, ScriptedReader, ScriptedSeams};
use serde_json::json;
use std::collections::BTreeMap;

/// One connected scripted child with immediately-clean streams and
/// an exit on termination.
fn scripted_child() -> (ChildDouble, HostHalves) {
    ChildDouble::new(
        ScriptedReader::eof(),
        ScriptedReader::eof(),
        ScriptedExit::on_terminate(Some(0)),
    )
}

/// The standing policy under one session.
fn policy(mode: &str) -> PolicyRequest {
    PolicyRequest {
        mode: mode.to_owned(),
        workspace_root: "/ws".to_owned(),
        session_id: Some("s1".to_owned()),
    }
}

/// One resolved run spec over the given policy.
fn run_spec(mode: &str, timeout_ms: Option<f64>) -> RunSpec {
    RunSpec {
        program: "return 1".to_owned(),
        bindings: Vec::new(),
        cwd: std::path::PathBuf::from("/ws"),
        timeout_ms,
        policy: policy(mode),
        cancel: Cancellation::new(),
        program_format: crate::runtime::ProgramFormat::ScopedRepl,
        retains_state: true,
        discard_completion: false,
        disable_node_api: false,
    }
}

/// The happy-path table over one queued child.
fn table(halves: HostHalves) -> (InMemoryExecution, Arc<ScriptedSeams>) {
    let seams = ScriptedSeams::with_child(halves);
    (
        InMemoryExecution::new(
            PtcConfig::default(),
            dyn_seams(&seams),
            Arc::new(PolicyWatch::new()),
        ),
        seams,
    )
}

/// The trait-object seams for the table construction (the
/// concrete clone is pinned first so the unsize coercion applies
/// at the return, where inference cannot unify the target).
fn dyn_seams(seams: &Arc<ScriptedSeams>) -> Arc<dyn ExecSeams> {
    let concrete: Arc<ScriptedSeams> = Arc::clone(seams);
    concrete
}

/// Reads the run frame and asserts the envelope dispatch protocol.
fn expect_run_frame(child: &ChildDouble, id: u64) -> Value {
    let frame = child.recv();
    assert_eq!(frame["type"], json!("run"), "the run frame: {frame}");
    assert_eq!(frame["id"], json!(id), "the evaluation id: {frame}");
    frame
}

/// Sends the ready handshake.
fn ready(child: &ChildDouble) {
    child.send(&json!({ "type": "ready", "version": 6 }));
}

/// Sends one done envelope for the evaluation.
fn done(child: &ChildDouble, id: u64, tokens: &Value) {
    child.send(&json!({ "id": id, "payload": { "type": "done", "value": tokens } }));
}

#[test]
fn release_before_policy_switch() {
    // First run retains the process under the standing policy.
    let (child, halves) = scripted_child();
    let (table, seams) = table(halves);
    let table = Arc::new(table);
    ready(&child);
    done(&child, 1, &json!(["first"]));
    let first = table
        .run(&run_spec("workspace-write", None), Some("agent-1"), None)
        .expect("the first run");
    assert!(first.error.is_none(), "clean run: {first:?}");
    expect_run_frame(&child, 1);
    assert_eq!(seams.spawn_calls().len(), 1, "one process spawned");

    // While the process lives, a second concurrent run for the same
    // owner is refused (the first evaluation is parked on a silent
    // child riding the retained process).
    let parked_spec = run_spec("workspace-write", None);
    let parked_table = Arc::clone(&table);
    let parked = std::thread::Builder::new()
        .name("fr-ptc-parked-run".to_owned())
        .spawn(move || parked_table.run(&parked_spec, Some("agent-1"), None))
        .expect("the parked run spawns");
    expect_run_frame(&child, 2);
    let second = table
        .run(&run_spec("workspace-write", None), Some("agent-1"), None)
        .expect_err("the concurrent run refuses");
    assert_eq!(second, PersistentRunError::ConcurrentRuns);
    done(&child, 2, &json!(["parked"]));
    let parked_outcome = parked.join().expect("the parked run joins");
    let parked_outcome = parked_outcome.expect("the parked outcome");
    assert!(
        parked_outcome.error.is_none(),
        "parked run settles cleanly: {parked_outcome:?}"
    );

    // A different policy for the live owner retires the previous
    // environment and starts a fresh process.
    let (child_three, halves_three) = scripted_child();
    seams.queue_child(halves_three);
    ready(&child_three);
    done(&child_three, 1, &json!(["third"]));
    let third = table
        .run(&run_spec("danger-full-access", None), Some("agent-1"), None)
        .expect("the policy-switch run");
    assert!(third.error.is_none(), "clean run: {third:?}");
    assert_eq!(
        seams.spawn_calls().len(),
        2,
        "the policy switch starts a fresh process"
    );
    table.dispose();
}
#[test]
fn retained_process_serves_sequential_evaluations() {
    let (child, halves) = scripted_child();
    let (table, seams) = table(halves);
    let table = Arc::new(table);
    // The pipe buffers the first exchange: the ready handshake and
    // the first done envelope precede the run.
    ready(&child);
    done(&child, 1, &json!(["one"]));
    let first = table
        .run(&run_spec("workspace-write", None), Some("agent-1"), None)
        .expect("the first run");
    assert!(first.error.is_none(), "clean run: {first:?}");
    let frame = expect_run_frame(&child, 1);
    assert_eq!(frame["data"]["code"], json!("return 1"));
    // The second evaluation answers its own run frame: a scripted
    // envelope may only cross after the dispatch (a done frame
    // arriving while idle is the dsh protocol violation the drain
    // poisons).
    let second_spec = run_spec("workspace-write", None);
    let thread_table = Arc::clone(&table);
    let second_worker = std::thread::Builder::new()
        .name("fr-ptc-second-run".to_owned())
        .spawn(move || thread_table.run(&second_spec, Some("agent-1"), None))
        .expect("the second run spawns");
    expect_run_frame(&child, 2);
    done(&child, 2, &json!(["two"]));
    let second = second_worker.join().expect("the second run joins");
    let second = second.expect("the second outcome");
    assert!(second.error.is_none(), "clean run: {second:?}");
    assert_eq!(second.value, Some(json!("two")));
    assert_eq!(
        seams.spawn_calls().len(),
        1,
        "no respawn between evaluations"
    );
    table.dispose();
}
#[test]
fn retained_cleared_after_worker_exit() {
    let (child, halves) = scripted_child();
    let exit = Arc::clone(&halves.exit);
    let (table, seams) = table(halves);
    let table = Arc::new(table);
    ready(&child);
    done(&child, 1, &json!(["kept"]));
    let first = table
        .run(&run_spec("workspace-write", None), Some("agent-1"), None)
        .expect("the first run");
    assert!(first.error.is_none(), "clean run: {first:?}");
    expect_run_frame(&child, 1);
    drop(first);

    // The process dies around the next admission: whether the exit
    // observation arms the pre-arm or settles the in-flight
    // evaluation, the verbatim outcome is identical.
    exit.observe_terminated();
    let second = table
        .run(&run_spec("workspace-write", None), Some("agent-1"), None)
        .expect("the post-exit run settles");
    let error = second.error.expect("the retained-cleared outcome");
    assert_eq!(error.kind, LedgerFailureKind::WorkerExit);
    assert_eq!(
        error.message,
        "Node process exited (0, signal null); retained variables were cleared"
    );
    assert_eq!(seams.spawn_calls().len(), 1, "the pre-arm never respawns");
    table.dispose();
}
#[test]
fn timeout_preserves_a_cooperatively_stopped_environment() {
    let config = PtcConfig {
        timeout_ms: 50.0,
        stop_grace_ms: 500.0,
        grace_ms: 200.0,
        ..PtcConfig::default()
    };
    let (child, halves) = scripted_child();
    let seams = ScriptedSeams::with_child(halves);
    let table = Arc::new(InMemoryExecution::new(
        config,
        dyn_seams(&seams),
        Arc::new(PolicyWatch::new()),
    ));
    ready(&child);
    let run = run_spec("workspace-write", Some(50.0));
    let thread_table = Arc::clone(&table);
    let worker = std::thread::Builder::new()
        .name("fr-ptc-timeout-preserve-run".to_owned())
        .spawn(move || thread_table.run(&run, Some("agent-1"), None))
        .expect("the run spawns");
    expect_run_frame(&child, 1);
    // The child acknowledges the cooperative revoke.
    let revoke = child.recv();
    assert_eq!(revoke["type"], json!("revoke"));
    child.send(&json!({ "id": 1, "payload": { "type": "done" } }));
    let outcome = worker.join().expect("the timed-out run joins");
    let outcome = outcome.expect("the outcome");
    let error = outcome.error.expect("the timeout outcome");
    assert_eq!(error.kind, LedgerFailureKind::Timeout);
    assert_eq!(
        error.message,
        "execution timed out during execution (50ms); retained variables were preserved"
    );
    // The retained process is still alive: the next run reuses it.
    let run_after = run_spec("workspace-write", None);
    let thread_table = Arc::clone(&table);
    let worker_after = std::thread::Builder::new()
        .name("fr-ptc-post-timeout-run".to_owned())
        .spawn(move || thread_table.run(&run_after, Some("agent-1"), None))
        .expect("the run spawns");
    expect_run_frame(&child, 2);
    done(&child, 2, &json!(["after"]));
    let after = worker_after.join().expect("the post-timeout run joins");
    let after = after.expect("the post-timeout run");
    assert!(after.error.is_none(), "clean run: {after:?}");
    assert_eq!(seams.spawn_calls().len(), 1, "the process is preserved");
    table.dispose();
}

#[test]
fn timeout_discards_the_retained_environment() {
    let config = PtcConfig {
        timeout_ms: 50.0,
        stop_grace_ms: 50.0,
        grace_ms: 200.0,
        ..PtcConfig::default()
    };
    let (child, halves) = scripted_child();
    let seams = ScriptedSeams::with_child(halves);
    let table = Arc::new(InMemoryExecution::new(
        config,
        dyn_seams(&seams),
        Arc::new(PolicyWatch::new()),
    ));
    // Only the ready handshake is scripted: the deadline arms the
    // timeout while the child stays silent.
    ready(&child);
    let run = run_spec("workspace-write", Some(50.0));
    let thread_table = Arc::clone(&table);
    let worker = std::thread::Builder::new()
        .name("fr-ptc-timeout-run".to_owned())
        .spawn(move || thread_table.run(&run, Some("agent-1"), None))
        .expect("the run spawns");
    expect_run_frame(&child, 1);
    let outcome = worker.join().expect("the timed-out run joins");
    let outcome = outcome.expect("the outcome");
    let error = outcome.error.expect("the timeout outcome");
    assert_eq!(error.kind, LedgerFailureKind::Timeout);
    assert_eq!(
        error.message,
        "execution timed out during execution (50ms); retained variables were cleared"
    );
    // The discard stopped the process: the next run respawns.
    let (child_two, halves_two) = scripted_child();
    seams.queue_child(halves_two);
    ready(&child_two);
    done(&child_two, 1, &json!(["again"]));
    let again = table
        .run(&run_spec("workspace-write", None), Some("agent-1"), None)
        .expect("the post-timeout run");
    assert!(again.error.is_none(), "clean run: {again:?}");
    expect_run_frame(&child_two, 1);
    assert_eq!(seams.spawn_calls().len(), 2, "the discard respawns");
    table.dispose();
}
#[test]
fn dispose_during_evaluation_settles_verbatim() {
    let (child, halves) = scripted_child();
    let (table, _seams) = table(halves);
    let table = Arc::new(table);
    ready(&child);
    let run = run_spec("workspace-write", None);
    let thread_table = Arc::clone(&table);
    let worker = std::thread::Builder::new()
        .name("fr-ptc-dispose-run".to_owned())
        .spawn(move || thread_table.run(&run, Some("agent-1"), None))
        .expect("the run spawns");
    expect_run_frame(&child, 1);
    let kernel = table.kernel_of("agent-1").expect("the retained kernel");
    kernel.dispose();
    let outcome = worker.join().expect("the disposed run joins");
    let outcome = outcome.expect("the outcome");
    let error = outcome.error.expect("the dispose outcome");
    assert_eq!(error.kind, LedgerFailureKind::Abort);
    assert_eq!(
        error.message,
        "PTC environment disposed; retained variables were cleared"
    );
    assert!(kernel.is_closed());
    table.dispose();
}

#[test]
fn ownerless_runs_stop_the_process() {
    let (child, halves) = scripted_child();
    let (table, seams) = table(halves);
    let table = Arc::new(table);
    ready(&child);
    done(&child, 1, &json!(["one"]));
    let first = table
        .run(&run_spec("workspace-write", None), None, None)
        .expect("the first ownerless run");
    assert!(first.error.is_none(), "clean run: {first:?}");
    expect_run_frame(&child, 1);
    let (child_two, halves_two) = scripted_child();
    seams.queue_child(halves_two);
    ready(&child_two);
    done(&child_two, 1, &json!(["two"]));
    let second = table
        .run(&run_spec("workspace-write", None), None, None)
        .expect("the second ownerless run");
    assert!(second.error.is_none(), "clean run: {second:?}");
    expect_run_frame(&child_two, 1);
    assert_eq!(seams.spawn_calls().len(), 2, "each one-shot run respawns");
    table.dispose();
}
#[test]
fn output_limit_rebuilds_the_retained_message() {
    let config = PtcConfig {
        max_output_bytes: 1024.0,
        ..PtcConfig::default()
    };
    let (child, halves) = scripted_child();
    let seams = ScriptedSeams::with_child(halves);
    let table = Arc::new(InMemoryExecution::new(
        config,
        dyn_seams(&seams),
        Arc::new(PolicyWatch::new()),
    ));
    ready(&child);
    let run = run_spec("workspace-write", None);
    let thread_table = Arc::clone(&table);
    let worker = std::thread::Builder::new()
        .name("fr-ptc-output-limit-run".to_owned())
        .spawn(move || thread_table.run(&run, Some("agent-1"), None))
        .expect("the run spawns");
    expect_run_frame(&child, 1);
    child.send(&json!({ "id": 1, "payload": { "type": "log", "text": "x".repeat(2000) } }));
    let discard = child.recv();
    assert_eq!(discard["type"], json!("discard-output"));
    child.send(&json!({
        "id": 1,
        "payload": { "type": "done", "outputTruncated": true }
    }));
    let outcome = worker.join().expect("the run joins");
    let outcome = outcome.expect("the outcome");
    assert!(outcome.error.is_none(), "truncation is not a failure");
    assert!(outcome.output_truncated);
    assert!(outcome.logs.iter().all(|log| log.len() < 2000));
    table.dispose();
}

#[test]
fn undeclared_binding_replies_and_continues() {
    let (child, halves) = scripted_child();
    let (table, _seams) = table(halves);
    let table = Arc::new(table);
    ready(&child);
    let binding = BindingNamespace {
        decl: NamespaceDecl {
            global: "tools".to_owned(),
            names: vec!["echo".to_owned()],
            error_class: None,
        },
        functions: BTreeMap::from([(
            "echo".to_owned(),
            Arc::new(|_id, args| {
                Ok::<crate::runtime::BindingValue, String>(crate::runtime::BindingValue::new(args))
            }) as crate::runtime::BindingFn,
        )]),
    };
    let mut spec = run_spec("workspace-write", None);
    spec.bindings = vec![binding];
    let run = spec;
    let thread_table = Arc::clone(&table);
    let worker = std::thread::Builder::new()
        .name("fr-ptc-binding-run".to_owned())
        .spawn(move || thread_table.run(&run, Some("agent-1"), None))
        .expect("the run spawns");
    expect_run_frame(&child, 1);
    child.send(&json!({
        "id": 1,
        "payload": { "type": "call", "id": 1, "global": "tools", "name": "ghost", "args": [1] },
    }));
    let reply = child.recv();
    assert_eq!(reply["type"], json!("reply"));
    assert_eq!(reply["id"], json!(1));
    assert_eq!(reply["ok"], json!(false));
    assert_eq!(
        reply["message"],
        json!("binding is unavailable in this evaluation; reacquire the current tool")
    );
    done(&child, 1, &json!(["settled"]));
    let outcome = worker.join().expect("the run joins");
    let outcome = outcome.expect("the outcome");
    assert!(
        outcome.error.is_none(),
        "the program continues: {outcome:?}"
    );
    assert_eq!(outcome.value, Some(json!("settled")));
    table.dispose();
}

#[test]
fn run_after_disposal_refuses_verbatim() {
    let (_child, halves) = scripted_child();
    let (table, _seams) = table(halves);
    let table = Arc::new(table);
    table.dispose();
    let refused = table
        .run(&run_spec("workspace-write", None), Some("agent-1"), None)
        .expect_err("the disposed table refuses");
    assert_eq!(refused, PersistentRunError::RunAfterDisposal);
}

#[test]
fn policy_watch_releases_on_mode_change() {
    let (child, halves) = scripted_child();
    let (table, seams) = table(halves);
    let table = Arc::new(table);
    ready(&child);
    done(&child, 1, &json!(["kept"]));
    let first = table
        .run(&run_spec("workspace-write", None), Some("agent-1"), None)
        .expect("the first run");
    assert!(first.error.is_none(), "clean run: {first:?}");
    expect_run_frame(&child, 1);
    drop(first);
    let kernel = table.kernel_of("agent-1").expect("the retained kernel");
    let watch = table.watch();
    watch.on_mode_event("s1", "danger-full-access");
    watch.wait(Some("s1"));
    assert!(kernel.is_closed(), "the invalidation disposed the kernel");
    let (child_two, halves_two) = scripted_child();
    seams.queue_child(halves_two);
    ready(&child_two);
    done(&child_two, 1, &json!(["fresh"]));
    let second = table
        .run(&run_spec("workspace-write", None), Some("agent-1"), None)
        .expect("the post-invalidation run");
    assert!(second.error.is_none(), "clean run: {second:?}");
    expect_run_frame(&child_two, 1);
    assert_eq!(seams.spawn_calls().len(), 2, "the invalidation respawns");
    table.dispose();
}
#[test]
fn resolve_persistent_verbatim_messages() {
    let config = PtcConfig::default();
    let refused = resolve_persistent(
        "return 1".to_owned(),
        Vec::new(),
        Some(std::path::PathBuf::from("relative/dir")),
        None,
        policy("workspace-write"),
        Cancellation::new(),
        &config,
    )
    .expect_err("the relative cwd refuses");
    assert_eq!(refused, "persistent PTC: cwd must be absolute");

    let clamp = resolve_persistent(
        "return 1".to_owned(),
        Vec::new(),
        None,
        Some(700_000.0),
        policy("workspace-write"),
        Cancellation::new(),
        &config,
    )
    .expect("the clamped deadline resolves");
    assert_eq!(
        clamp.timeout_ms,
        Some(600_000.0),
        "the hint clamps to the maximum"
    );
}

#[test]
fn stray_frame_between_evaluations_fails_closed() {
    let (child, halves) = scripted_child();
    let (table, seams) = table(halves);
    let table = Arc::new(table);
    ready(&child);
    done(&child, 1, &json!(["kept"]));
    let first = table
        .run(&run_spec("workspace-write", None), Some("agent-1"), None)
        .expect("the first run");
    assert!(first.error.is_none(), "clean run: {first:?}");
    expect_run_frame(&child, 1);
    drop(first);
    // A protocol-violating stray envelope arrives while no
    // evaluation runs: the next admission fails closed and the
    // retained environment is discarded. Which dsh-verbatim text
    // fires is an ordering fact (the pump may deliver the stray
    // before the drain runs or after the next dispatch); both arms
    // settle protocol with the retained-cleared suffix.
    child.send(&json!({ "id": 99, "payload": { "type": "log", "text": "late" } }));
    let second = table
        .run(&run_spec("workspace-write", None), Some("agent-1"), None)
        .expect("the poisoned run settles");
    let error = second.error.expect("the protocol outcome");
    assert_eq!(error.kind, LedgerFailureKind::Protocol);
    assert!(
        error.message.contains("active PTC evaluation"),
        "the dsh verbatim family: {error:?}"
    );
    assert!(
        error.message.ends_with("; retained variables were cleared"),
        "the retained-cleared suffix: {error:?}"
    );
    // The poison discarded the environment: the next run respawns.
    let (child_two, halves_two) = scripted_child();
    seams.queue_child(halves_two);
    ready(&child_two);
    done(&child_two, 1, &json!(["fresh"]));
    let third = table
        .run(&run_spec("workspace-write", None), Some("agent-1"), None)
        .expect("the post-poison run");
    assert!(third.error.is_none(), "clean run: {third:?}");
    assert_eq!(seams.spawn_calls().len(), 2, "the poison respawns");
    table.dispose();
}

#[test]
fn state_lost_notifies_once_per_retained_environment() {
    let (child, halves) = scripted_child();
    let (table, _seams) = table(halves);
    let table = Arc::new(table);
    let lost = Arc::new(std::sync::Mutex::new(Vec::new()));
    let lost_sink = Arc::clone(&lost);
    table.set_state_lost(Arc::new(move |owner: &str| {
        lost_sink
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .push(owner.to_owned());
    }));
    ready(&child);
    done(&child, 1, &json!(["first"]));
    let first = table
        .run(&run_spec("workspace-write", None), Some("agent-1"), None)
        .expect("the first run");
    assert!(first.error.is_none());
    expect_run_frame(&child, 1);
    table.release("agent-1");
    table.release("agent-1");
    assert_eq!(
        *lost
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner),
        vec!["agent-1".to_owned()]
    );
    table.dispose();
}
