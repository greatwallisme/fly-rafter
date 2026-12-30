use super::*;
use crate::bindings::ErrorClassDecl;
use crate::testutil::{
    BoolLatch, ChildDouble, CountLatch, ScriptedExit, ScriptedReader, ScriptedSeams,
};
use std::sync::Condvar;

/// One probe binding echoing its argument back.
fn echo_binding() -> BindingNamespace {
    BindingNamespace {
        decl: NamespaceDecl {
            global: "tools".to_owned(),
            names: vec!["probe".to_owned()],
            error_class: None,
        },
        functions: BTreeMap::from([(
            "probe".to_owned(),
            Arc::new(|_id, args| Ok::<BindingValue, String>(BindingValue::new(args))) as BindingFn,
        )]),
    }
}

/// A run spec over the workspace root with the given deadline.
fn spec(bindings: Vec<BindingNamespace>, timeout_ms: Option<f64>) -> RunSpec {
    RunSpec {
        program: "return 1".to_owned(),
        bindings,
        cwd: PathBuf::from("/ws"),
        timeout_ms,
        policy: PolicyRequest {
            mode: "workspace-write".to_owned(),
            workspace_root: "/ws".to_owned(),
            session_id: Some("s1".to_owned()),
        },
        cancel: Cancellation::new(),
        program_format: ProgramFormat::ScopedRepl,
        retains_state: false,
        discard_completion: false,
        disable_node_api: false,
    }
}

#[test]
fn deadline_expires_as_timeout() {
    let config = PtcConfig {
        timeout_ms: 50.0,
        grace_ms: 200.0,
        ..PtcConfig::default()
    };
    let (child, halves) = ChildDouble::new(
        ScriptedReader::held(),
        ScriptedReader::eof(),
        ScriptedExit::on_terminate(Some(0)),
    );
    let seams = ScriptedSeams::with_child(halves);
    let outcome = execute(&spec(vec![], Some(50.0)), &config, seams.as_ref());
    let error = outcome.error.expect("timeout outcome");
    assert_eq!(error.kind, LedgerFailureKind::Timeout);
    assert_eq!(
        error.message,
        "execution timed out before code started (50ms)"
    );
    let _ = child;
}

#[test]
fn premature_exit_is_worker_exit() {
    // Arm one: the child exits before any frame, exit code 1.
    let config = PtcConfig::default();
    let (_child, halves) = ChildDouble::new(
        ScriptedReader::eof(),
        ScriptedReader::eof(),
        ScriptedExit::immediate(Some(1)),
    );
    let seams = ScriptedSeams::with_child(halves);
    let outcome = execute(&spec(vec![], None), &config, seams.as_ref());
    let error = outcome.error.expect("worker-exit outcome");
    assert_eq!(error.kind, LedgerFailureKind::WorkerExit);
    assert_eq!(error.message, "Node process exited before completing (1)");

    // Arm two: the stdout transport fails mid-run.
    let (_child, halves) = ChildDouble::new(
        ScriptedReader::failing("stdout boom"),
        ScriptedReader::eof(),
        ScriptedExit::on_terminate(Some(0)),
    );
    let seams = ScriptedSeams::with_child(halves);
    let outcome = execute(&spec(vec![], None), &config, seams.as_ref());
    let error = outcome.error.expect("worker-exit outcome");
    assert_eq!(error.kind, LedgerFailureKind::WorkerExit);
    assert_eq!(error.message, "stdout boom");

    // Arm three: cleanup fails to drain the held stream.
    let (child, halves) = ChildDouble::new(
        ScriptedReader::failing_after_terminate("cleanup failed"),
        ScriptedReader::eof(),
        ScriptedExit::on_terminate(Some(0)),
    );
    child.send(&json!({ "type": "ready", "version": 6 }));
    child.send(&json!({ "type": "done" }));
    let seams = ScriptedSeams::with_child(halves);
    let outcome = execute(&spec(vec![], None), &config, seams.as_ref());
    let error = outcome.error.expect("cleanup outcome");
    assert_eq!(error.kind, LedgerFailureKind::WorkerExit);
    assert_eq!(error.message, "Node process output did not close cleanly");
}

#[test]
fn program_throw_is_exception() {
    let config = PtcConfig::default();
    let (child, halves) = ChildDouble::new(
        ScriptedReader::eof(),
        ScriptedReader::eof(),
        ScriptedExit::on_terminate(Some(0)),
    );
    child.send(&json!({ "type": "ready", "version": 6 }));
    child.send(&json!({ "type": "log", "text": "line1" }));
    child.send(&json!({ "type": "done", "error": { "kind": "exception", "message": "boom" } }));
    let seams = ScriptedSeams::with_child(halves);
    let run = spec(vec![echo_binding()], None);
    let outcome = execute(&run, &config, seams.as_ref());
    assert_eq!(outcome.logs, vec!["line1".to_owned()]);
    let error = outcome.error.expect("exception outcome");
    assert_eq!(error.kind, LedgerFailureKind::Exception);
    assert_eq!(error.message, "boom");
    assert_eq!(outcome.value, None);
    assert_eq!(outcome.sandbox.mode, "workspace-write");
    assert!(!outcome.sandbox.denied);
    // The boot frame carries the raw TypeScript program (D1).
    let boot = child.recv();
    assert_eq!(boot["type"], "boot");
    assert_eq!(boot["data"]["code"], "return 1");
}

#[test]
fn output_limit_frame_is_output_limit() {
    // The program-side capture overflow arrives as its own frame;
    // the host truncates the output, keeps executing, and the later
    // done frame settles a successful truncated result.
    let config = PtcConfig::default();
    let (child, halves) = ChildDouble::new(
        ScriptedReader::eof(),
        ScriptedReader::eof(),
        ScriptedExit::on_terminate(Some(0)),
    );
    child.send(&json!({ "type": "ready", "version": 6 }));
    child.send(&json!({ "type": "log", "text": "prefix" }));
    child.send(&json!({ "type": "output-limit" }));
    child.send(&json!({ "type": "log", "text": "dropped" }));
    child.send(&json!({ "type": "done", "outputTruncated": true }));
    let seams = ScriptedSeams::with_child(halves);
    let outcome = execute(&spec(vec![], None), &config, seams.as_ref());
    assert!(outcome.error.is_none(), "truncation is not a failure");
    assert!(outcome.output_truncated);
    assert_eq!(outcome.logs, vec!["prefix".to_owned()]);
}

#[test]
fn cancel_is_abort() {
    let config = PtcConfig::default();
    let (_child, halves) = ChildDouble::new(
        ScriptedReader::held(),
        ScriptedReader::eof(),
        ScriptedExit::on_terminate(Some(0)),
    );
    let seams = ScriptedSeams::with_child(halves);
    let run = spec(vec![], None);
    let cancel = run.cancel.clone();
    let worker = std::thread::Builder::new()
        .name("fr-ptc-cancel-test".to_owned())
        .spawn(move || execute(&run, &config, seams.as_ref()))
        .expect("execute worker spawns");
    cancel.cancel("user stopped");
    let outcome = worker.join().expect("execute worker joins");
    let error = outcome.error.expect("abort outcome");
    assert_eq!(error.kind, LedgerFailureKind::Abort);
    assert_eq!(error.message, "user stopped");
}

#[test]
fn lossy_completion_is_invalid_output() {
    let config = PtcConfig::default();
    let done_value: Value = serde_json::from_str("[1,-0]").expect("lossy wire value");
    let (child, halves) = ChildDouble::new(
        ScriptedReader::eof(),
        ScriptedReader::eof(),
        ScriptedExit::on_terminate(Some(0)),
    );
    child.send(&json!({ "type": "ready", "version": 6 }));
    child.send(&json!({ "type": "done", "value": done_value }));
    let seams = ScriptedSeams::with_child(halves);
    let outcome = execute(&spec(vec![], None), &config, seams.as_ref());
    let error = outcome.error.expect("invalid-output outcome");
    assert_eq!(error.kind, LedgerFailureKind::InvalidOutput);
    assert_eq!(error.message, "program completion must be lossless JSON");
}

#[test]
fn bad_control_traffic_is_protocol() {
    let config = PtcConfig::default();
    let cases: Vec<(Vec<Value>, &str)> = vec![
        (
            vec![json!({ "type": "mystery" })],
            "program frame arrived before bootstrap readiness",
        ),
        (
            vec![
                json!({ "type": "ready", "version": 6 }),
                json!({ "type": "mystery" }),
            ],
            "unknown control message",
        ),
        (
            vec![
                json!({ "type": "ready", "version": 6 }),
                json!({ "type": "log", "text": 7 }),
            ],
            "invalid log frame",
        ),
        (
            vec![
                json!({ "type": "ready", "version": 6 }),
                json!({ "type": "done", "error": { "kind": "weird", "message": "x" } }),
            ],
            "invalid terminal error",
        ),
        (
            vec![
                json!({ "type": "ready", "version": 6 }),
                json!({ "type": "call", "id": 2, "global": "tools", "name": "probe", "args": [1] }),
            ],
            "invalid binding call identity",
        ),
        (
            vec![
                json!({ "type": "ready", "version": 6 }),
                json!({ "type": "call", "id": 1, "global": "ghost", "name": "probe", "args": [1] }),
            ],
            "program requested an undeclared binding",
        ),
        (
            vec![
                json!({ "type": "ready", "version": 6 }),
                json!({ "type": "call", "id": 1, "global": "tools", "name": "probe", "args": "not-wire" }),
            ],
            "binding arguments must be lossless JSON",
        ),
    ];
    for (frames, message) in cases {
        let (child, halves) = ChildDouble::new(
            ScriptedReader::eof(),
            ScriptedReader::eof(),
            ScriptedExit::on_terminate(Some(0)),
        );
        for frame in &frames {
            child.send(frame);
        }
        let seams = ScriptedSeams::with_child(halves);
        let outcome = execute(&spec(vec![echo_binding()], None), &config, seams.as_ref());
        let error = outcome.error.expect("protocol outcome");
        assert_eq!(error.kind, LedgerFailureKind::Protocol, "{message}");
        assert_eq!(error.message, message, "{message}");
    }

    // The over-limit frame arm needs a small frame cap.
    let small = PtcConfig {
        max_message_bytes: 32.0,
        ..PtcConfig::default()
    };
    let (child, halves) = ChildDouble::new(
        ScriptedReader::eof(),
        ScriptedReader::eof(),
        ScriptedExit::on_terminate(Some(0)),
    );
    let mut frame = 33_u32.to_be_bytes().to_vec();
    frame.extend(std::iter::repeat_n(b'x', 33));
    child.to_host.push_bytes(&frame);
    let seams = ScriptedSeams::with_child(halves);
    let outcome = execute(&spec(vec![], None), &small, seams.as_ref());
    let error = outcome.error.expect("protocol outcome");
    assert_eq!(error.kind, LedgerFailureKind::Protocol);
    assert_eq!(error.message, "control frame exceeds 32 bytes or is empty");
}

/// One probe binding that records each invocation and blocks until
/// the release latch flips — the deterministic pile-up behind the
/// pending double cap.
fn blocking_probe_binding(invoked: &CountLatch, release: &BoolLatch) -> BindingNamespace {
    let invoked_fn = Arc::clone(invoked);
    let release_fn = Arc::clone(release);
    BindingNamespace {
        decl: NamespaceDecl {
            global: "tools".to_owned(),
            names: vec!["probe".to_owned()],
            error_class: None,
        },
        functions: BTreeMap::from([(
            "probe".to_owned(),
            Arc::new(move |_id, args| {
                {
                    let (lock, condvar) = &*invoked_fn;
                    let mut count = lock
                        .lock()
                        .unwrap_or_else(std::sync::PoisonError::into_inner);
                    *count += 1;
                    drop(count);
                    condvar.notify_all();
                }
                let (lock, condvar) = &*release_fn;
                let mut released = lock
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner);
                while !*released {
                    released = condvar
                        .wait(released)
                        .unwrap_or_else(std::sync::PoisonError::into_inner);
                }
                drop(released);
                Ok(BindingValue::new(args))
            }) as BindingFn,
        )]),
    }
}

#[test]
fn pending_caps_are_protocol() {
    // The count arm: two calls hold their helper threads, the
    // third crosses the cap.
    let config = PtcConfig {
        max_pending_calls: 2.0,
        ..PtcConfig::default()
    };
    let invoked: CountLatch = Arc::new((Mutex::new(0_u32), Condvar::new()));
    let release: BoolLatch = Arc::new((Mutex::new(false), Condvar::new()));
    let binding = blocking_probe_binding(&invoked, &release);
    let (child, halves) = ChildDouble::new(
        ScriptedReader::eof(),
        ScriptedReader::eof(),
        ScriptedExit::on_terminate(Some(0)),
    );
    child.send(&json!({ "type": "ready", "version": 6 }));
    child
        .send(&json!({ "type": "call", "id": 1, "global": "tools", "name": "probe", "args": [1] }));
    child
        .send(&json!({ "type": "call", "id": 2, "global": "tools", "name": "probe", "args": [2] }));
    let seams = ScriptedSeams::with_child(halves);
    let run = spec(vec![binding], None);
    let worker = std::thread::Builder::new()
        .name("fr-ptc-pending-test".to_owned())
        .spawn(move || execute(&run, &config, seams.as_ref()))
        .expect("execute worker spawns");
    {
        let (lock, condvar) = &*invoked;
        let mut count = lock
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        while *count < 2 {
            count = condvar
                .wait(count)
                .unwrap_or_else(std::sync::PoisonError::into_inner);
        }
        drop(count);
    }
    child
        .send(&json!({ "type": "call", "id": 3, "global": "tools", "name": "probe", "args": [3] }));
    let outcome = worker.join().expect("execute worker joins");
    {
        let (lock, condvar) = &*release;
        let mut released = lock
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        *released = true;
        drop(released);
        condvar.notify_all();
    }
    let error = outcome.error.expect("protocol outcome");
    assert_eq!(error.kind, LedgerFailureKind::Protocol);
    assert_eq!(
        error.message,
        "pending binding calls exceed configured limits"
    );

    // The identity arm: a non-consecutive id refuses before any
    // dispatch.
    let config = PtcConfig::default();
    let (child, halves) = ChildDouble::new(
        ScriptedReader::eof(),
        ScriptedReader::eof(),
        ScriptedExit::on_terminate(Some(0)),
    );
    child.send(&json!({ "type": "ready", "version": 6 }));
    child
        .send(&json!({ "type": "call", "id": 1, "global": "tools", "name": "probe", "args": [1] }));
    child
        .send(&json!({ "type": "call", "id": 3, "global": "tools", "name": "probe", "args": [3] }));
    let seams = ScriptedSeams::with_child(halves);
    let outcome = execute(&spec(vec![echo_binding()], None), &config, seams.as_ref());
    let error = outcome.error.expect("protocol outcome");
    assert_eq!(error.kind, LedgerFailureKind::Protocol);
    assert_eq!(error.message, "invalid binding call identity");
}

#[test]
fn confine_failure_is_sandbox_unavailable() {
    let config = PtcConfig::default();
    let (_child, halves) = ChildDouble::new(
        ScriptedReader::eof(),
        ScriptedReader::eof(),
        ScriptedExit::immediate(Some(0)),
    );
    let seams = Arc::new(ScriptedSeams {
        node: Some(Ok(PathBuf::from("/usr/bin/node"))),
        confined: Some(Err(ConfineError::Unavailable("backend gone".to_owned()))),
        halves: Mutex::new(std::collections::VecDeque::from([halves])),
        ..ScriptedSeams::default()
    });
    let outcome = execute(&spec(vec![], None), &config, seams.as_ref());
    let error = outcome.error.expect("sandbox-unavailable outcome");
    assert_eq!(error.kind, LedgerFailureKind::SandboxUnavailable);
    assert_eq!(error.message, "backend gone");
    assert!(
        seams.spawn_calls().is_empty(),
        "no spawn after confine failure"
    );

    // The spawn ENOENT arm classifies through the runner rule.
    let (_child, halves) = ChildDouble::new(
        ScriptedReader::eof(),
        ScriptedReader::eof(),
        ScriptedExit::immediate(Some(0)),
    );
    let seams = Arc::new(ScriptedSeams {
        node: Some(Ok(PathBuf::from("/usr/bin/node"))),
        confined: Some(Ok(ConfinedArgv {
            argv: Vec::new(),
            enforcement: None,
            runner_failure_rules: Vec::new(),
            denial_signatures: Vec::new(),
        })),
        spawn_error: Some(std::io::Error::new(
            std::io::ErrorKind::NotFound,
            "spawn node ENOENT",
        )),
        spawn_failure: true,
        halves: Mutex::new(std::collections::VecDeque::from([halves])),
        ..ScriptedSeams::default()
    });
    let outcome = execute(&spec(vec![], None), &config, seams.as_ref());
    let error = outcome.error.expect("sandbox-unavailable outcome");
    assert_eq!(error.kind, LedgerFailureKind::SandboxUnavailable);
    assert_eq!(error.message, "spawn node ENOENT");
}

#[test]
fn policy_reaches_confinement() {
    let config = PtcConfig::default();
    let (child, halves) = ChildDouble::new(
        ScriptedReader::eof(),
        ScriptedReader::eof(),
        ScriptedExit::on_terminate(Some(0)),
    );
    child.send(&json!({ "type": "ready", "version": 6 }));
    child.send(&json!({ "type": "done" }));
    let seams = ScriptedSeams::with_child(halves);
    let run = spec(vec![], None);
    let policy = run.policy.clone();
    let outcome = execute(&run, &config, seams.as_ref());
    assert!(outcome.error.is_none(), "clean run: {outcome:?}");
    let calls = seams.confine_calls();
    assert_eq!(calls.len(), 1);
    let (argv, seen_policy) = &calls[0];
    assert_eq!(
        seen_policy, &policy,
        "the resolved policy reaches confine verbatim"
    );
    assert_eq!(argv[0], "/usr/bin/node");
    assert_eq!(argv[1], "--max-old-space-size=512");
    assert_eq!(argv[2], "--experimental-vm-modules");
    assert_eq!(argv[3], "--input-type=module");
    assert_eq!(argv[4], "--eval");
    assert!(argv[5].contains("Ptc.runNodeMain"));
    let spawn_calls = seams.spawn_calls();
    assert_eq!(spawn_calls.len(), 1);
    assert_eq!(
        spawn_calls[0].argv, *argv,
        "confined argv is the launch argv"
    );
    assert_eq!(spawn_calls[0].cwd, PathBuf::from("/ws"));

    // danger-full-access skips confinement and launches the raw argv.
    let (child, halves) = ChildDouble::new(
        ScriptedReader::eof(),
        ScriptedReader::eof(),
        ScriptedExit::on_terminate(Some(0)),
    );
    child.send(&json!({ "type": "ready", "version": 6 }));
    child.send(&json!({ "type": "done" }));
    let seams = ScriptedSeams::with_child(halves);
    let mut run = spec(vec![], None);
    run.policy.mode = "danger-full-access".to_owned();
    let outcome = execute(&run, &config, seams.as_ref());
    assert!(outcome.error.is_none(), "clean run: {outcome:?}");
    assert!(
        seams.confine_calls().is_empty(),
        "danger-full-access is not confined"
    );
    let spawn_calls = seams.spawn_calls();
    assert_eq!(spawn_calls[0].argv[0], "/usr/bin/node");
    assert!(spawn_calls[0].argv[5].contains("Ptc.runNodeMain"));
}

#[test]
fn launch_variants_shape_the_spawn_argv_and_env() {
    let run_case = |launch: crate::config::LaunchConfig| {
        let config = PtcConfig {
            launch,
            ..PtcConfig::default()
        };
        let (child, halves) = ChildDouble::new(
            ScriptedReader::eof(),
            ScriptedReader::eof(),
            ScriptedExit::on_terminate(Some(0)),
        );
        child.send(&json!({ "type": "ready", "version": 6 }));
        child.send(&json!({ "type": "done" }));
        let seams = ScriptedSeams::with_child(halves);
        let outcome = execute(&spec(vec![], None), &config, seams.as_ref());
        assert!(outcome.error.is_none(), "clean run: {outcome:?}");
        let mut calls = seams.spawn_calls();
        let spawn = calls.remove(0);
        (spawn.argv, spawn.env)
    };

    // node-script with an explicit preinstalled bootstrap: the heap
    // flag stays in argv and the bootstrap path precedes the frame
    // limit (dsh launch.ts:59 + index.ts:217).
    let (argv, env) = run_case(crate::config::LaunchConfig {
        kind: LaunchKind::NodeScript,
        executable: "node".to_owned(),
        bootstrap_path: Some("/opt/ptc/process.js".to_owned()),
    });
    assert_eq!(
        argv,
        vec![
            "/usr/bin/node",
            "--max-old-space-size=512",
            "/opt/ptc/process.js",
            "134217728",
        ]
    );
    assert!(
        env.iter().all(|(key, _)| key != "DSH_PTC_RUNTIME_NODE"),
        "the script carrier does not select the embedded worker"
    );

    // embedded: one argv carrying the frame limit; the heap flag and
    // the worker selector ride the environment.
    let (argv, env) = run_case(crate::config::LaunchConfig {
        kind: LaunchKind::Embedded,
        executable: "node".to_owned(),
        bootstrap_path: None,
    });
    assert_eq!(argv, vec!["/usr/bin/node", "134217728"]);
    assert!(env.contains(&("DSH_PTC_RUNTIME_NODE".to_owned(), "1".to_owned())));
    assert!(env.contains(&(
        "NODE_OPTIONS".to_owned(),
        "--max-old-space-size=512".to_owned()
    )));
}

#[test]
fn missing_node_fails_call() {
    let config = PtcConfig::default();
    let (_child, halves) = ChildDouble::new(
        ScriptedReader::eof(),
        ScriptedReader::eof(),
        ScriptedExit::immediate(Some(0)),
    );
    let seams = Arc::new(ScriptedSeams {
        node: Some(Err(ResolveExecutableError::NotFound("node".to_owned()))),
        halves: Mutex::new(std::collections::VecDeque::from([halves])),
        ..ScriptedSeams::default()
    });
    let outcome = execute(&spec(vec![], None), &config, seams.as_ref());
    let error = outcome.error.expect("missing-node outcome");
    assert_eq!(error.kind, LedgerFailureKind::SandboxUnavailable);
    assert_eq!(error.message, "executable \"node\" not found on PATH");
    assert!(seams.spawn_calls().is_empty(), "fail-closed before spawn");
}

#[test]
fn proto_member_is_own_key() {
    let decl = NamespaceDecl {
        global: "tools".to_owned(),
        names: vec!["__proto__".to_owned(), "constructor".to_owned()],
        error_class: Some(ErrorClassDecl {
            name: "ToolCallError".to_owned(),
            member_name_property: "toolName".to_owned(),
        }),
    };
    let payload = boot_payload(
        "return 1",
        std::slice::from_ref(&decl),
        67_108_864,
        ProgramFormat::ScopedRepl,
        false,
        false,
        false,
    );
    assert_eq!(
        payload["namespaces"][0]["names"],
        json!(["__proto__", "constructor"]),
        "member names cross the boot payload verbatim"
    );
    assert_eq!(
        payload["namespaces"][0]["errorClass"],
        json!({ "name": "ToolCallError", "memberNameProperty": "toolName" })
    );

    // The live handshake carries the same payload shape; the done
    // value crosses as the flat wire token array (the child's
    // encodePtcJsonWire spelling).
    let config = PtcConfig::default();
    let binding = BindingNamespace {
        decl,
        functions: BTreeMap::new(),
    };
    let (child, halves) = ChildDouble::new(
        ScriptedReader::eof(),
        ScriptedReader::eof(),
        ScriptedExit::on_terminate(Some(0)),
    );
    child.send(&json!({ "type": "ready", "version": 6 }));
    child.send(&json!({ "type": "done", "value": ["ok"] }));
    let seams = ScriptedSeams::with_child(halves);
    let outcome = execute(&spec(vec![binding], None), &config, seams.as_ref());
    assert!(outcome.error.is_none(), "clean run: {outcome:?}");
    assert_eq!(outcome.value, Some(Value::String("ok".to_owned())));
    let boot = child.recv();
    assert_eq!(
        boot["data"]["namespaces"][0]["names"],
        json!(["__proto__", "constructor"])
    );
}
