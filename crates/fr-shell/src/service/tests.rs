use super::*;
use crate::jobs_local::{RegistryConfig, SessionLogAppend};
use fr_sandbox::seam::{ConfinedArgv, SandboxEnforcement, SandboxExecutionPolicy, SandboxPolicy};

/// One always-live registry for the shell-band tests (the terminals
/// band drives its own assembly).
fn test_terminals() -> Arc<TerminalRegistry> {
    Arc::new(TerminalRegistry::new(Box::new(|_owner: &str| true)))
}

/// One fake session log recording the durable lifecycle records.
#[derive(Debug, Default)]
struct FakeLog {
    records: Mutex<Vec<(String, String, Value)>>,
}

impl SessionLogAppend for FakeLog {
    fn append(&self, session: &str, event_type: &str, data: &Value) -> Result<(), String> {
        recover(&self.records).push((session.to_owned(), event_type.to_owned(), data.clone()));
        Ok(())
    }
}

/// The silent announce double (the `jobs_local` test judgment).
struct QuietAnnounce;

impl crate::jobs_local::SettlementAnnounce for QuietAnnounce {
    fn settled(&self, _payload: &Value) {}
}

/// The danger policy: the executor runs direct and decorates.
#[derive(Debug)]
struct DangerPolicy;

impl PolicyResolve for DangerPolicy {
    fn resolve_policy(&self) -> Result<SandboxExecutionPolicy, String> {
        Ok(SandboxExecutionPolicy {
            mode: fr_sandbox::seam::SandboxMode::DangerFullAccess,
            workspace_root: "/ws".to_owned(),
            session_id: None,
            additional_writable_roots: None,
        })
    }

    fn default_mode(&self) -> Result<SandboxMode, String> {
        Ok(fr_sandbox::seam::SandboxMode::DangerFullAccess)
    }
}

/// The confined policy with a scripted confinement wrap.
#[derive(Debug)]
struct ConfinedPolicy {
    argv: Vec<String>,
    signatures: Vec<String>,
}

impl PolicyResolve for ConfinedPolicy {
    fn resolve_policy(&self) -> Result<SandboxExecutionPolicy, String> {
        Ok(SandboxExecutionPolicy {
            mode: fr_sandbox::seam::SandboxMode::ReadOnly,
            workspace_root: "/ws".to_owned(),
            session_id: None,
            additional_writable_roots: None,
        })
    }

    fn default_mode(&self) -> Result<SandboxMode, String> {
        Ok(fr_sandbox::seam::SandboxMode::ReadOnly)
    }
}

impl SandboxConfine for ConfinedPolicy {
    fn confine(&self, _argv: &[String], _policy: &SandboxPolicy) -> Result<ConfinedArgv, String> {
        Ok(ConfinedArgv {
            argv: self.argv.clone(),
            enforcement: SandboxEnforcement::Full,
            denial_signatures: self.signatures.clone(),
            runner_failure_rules: Vec::new(),
        })
    }
}

/// A standing policy whose mode can be switched between calls (the
/// sandbox-mode change the Agent terminal policy fence observes).
struct TogglePolicy {
    mode: std::sync::Mutex<SandboxMode>,
}

impl TogglePolicy {
    fn new(mode: SandboxMode) -> Self {
        Self {
            mode: std::sync::Mutex::new(mode),
        }
    }

    fn set(&self, mode: SandboxMode) {
        *crate::recover(&self.mode) = mode;
    }
}

impl PolicyResolve for TogglePolicy {
    fn resolve_policy(&self) -> Result<SandboxExecutionPolicy, String> {
        Ok(SandboxExecutionPolicy {
            mode: *crate::recover(&self.mode),
            workspace_root: "/ws".to_owned(),
            session_id: None,
            additional_writable_roots: None,
        })
    }

    fn default_mode(&self) -> Result<SandboxMode, String> {
        Ok(*crate::recover(&self.mode))
    }
}

fn toggle_service(policy: Arc<TogglePolicy>) -> ShellService {
    let registry = LocalJobRegistry::with_config(
        Arc::new(FakeLog::default()),
        Arc::new(QuietAnnounce),
        RegistryConfig::default(),
    );
    ShellService::new(
        registry,
        Arc::new(ConfinedPolicy {
            argv: Vec::new(),
            signatures: Vec::new(),
        }),
        policy,
        executors::ExecutorConfigs::default_configs(),
        test_terminals(),
        &crate::terminal_bash::RawBackendConfig::default(),
        false,
        None,
    )
    .expect("service")
}

pub(super) fn danger_service() -> ShellService {
    let registry = LocalJobRegistry::with_config(
        Arc::new(FakeLog::default()),
        Arc::new(QuietAnnounce),
        RegistryConfig::default(),
    );
    ShellService::new(
        registry,
        Arc::new(ConfinedPolicy {
            argv: Vec::new(),
            signatures: Vec::new(),
        }),
        Arc::new(DangerPolicy),
        executors::ExecutorConfigs::default_configs(),
        test_terminals(),
        &crate::terminal_bash::RawBackendConfig::default(),
        false,
        None,
    )
    .expect("service")
}

fn resolve_request(command: &str) -> Value {
    json!({
        "shell": "bash",
        "request": { "command": command, "workdir": std::env::temp_dir().to_string_lossy() },
    })
}

/// The absorbed start registers a job whose pump drains the process
/// streams; the terminal detail reports the exit and the result leg
/// projects the canonical split.
#[test]
fn start_pumps_and_settles() {
    let service = danger_service();
    let reply: Value = serde_json::from_slice(
        &service
            .serve(
                2002,
                &serde_json::to_vec(&resolve_request("echo out; echo err >&2")).expect("encode"),
            )
            .expect("resolve"),
    )
    .expect("decode");
    let spec = reply["spec"].clone();
    let started: Value = serde_json::from_slice(
        &service
            .serve(
                2003,
                &serde_json::to_vec(&json!({
                    "shell": "bash",
                    "spec": spec,
                    "args": { "command": "echo out; echo err >&2" },
                    "owner": "s1",
                    "tool_call": { "call_id": "c1", "root_call_id": "c1" },
                }))
                .expect("encode"),
            )
            .expect("start"),
    )
    .expect("decode");
    let job_id = started["job_id"].as_str().expect("id").to_owned();
    assert!(started["workdir"].as_str().is_some());

    // The job settles promptly; the consuming read merges the
    // stderr section after stdout.
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        let view: Value = serde_json::from_slice(
            &service
                .serve(
                    1002,
                    &serde_json::to_vec(&json!({ "id": job_id, "caller": "s1" })).expect("encode"),
                )
                .expect("get"),
        )
        .expect("decode");
        if view["status"] == "completed" {
            assert_eq!(view["detail"], "exit code: 0");
            break;
        }
        assert!(Instant::now() < deadline, "the job never settled");
        std::thread::sleep(Duration::from_millis(20));
    }
    let read: Value = serde_json::from_slice(
        &service
            .serve(
                1003,
                &serde_json::to_vec(&json!({ "id": job_id, "caller": "s1" })).expect("encode"),
            )
            .expect("read"),
    )
    .expect("decode");
    let chunks = read["chunks"].as_array().expect("chunks");
    let stdout_text: String = chunks
        .iter()
        .filter(|chunk| chunk["channel"] == "stdout")
        .map(|chunk| chunk["text"].as_str().unwrap_or_default())
        .collect();
    let stderr_text: String = chunks
        .iter()
        .filter(|chunk| chunk["channel"] == "stderr")
        .map(|chunk| chunk["text"].as_str().unwrap_or_default())
        .collect();
    assert!(stdout_text.starts_with("out"), "got {stdout_text:?}");
    assert!(stderr_text.starts_with("err"), "got {stderr_text:?}");
    assert_eq!(read["job"]["detail"], "exit code: 0");

    // The result leg projects the canonical foreground shape.
    let result: Value = serde_json::from_slice(
        &service
            .serve(
                2004,
                &serde_json::to_vec(&json!({ "job_id": job_id })).expect("encode"),
            )
            .expect("result"),
    )
    .expect("decode");
    assert_eq!(result["exitCode"], 0);
    assert_eq!(result["timedOut"], false);
    assert!(
        result["stdout"]["text"]
            .as_str()
            .expect("stdout")
            .starts_with("out")
    );
}

/// A kill settles the job killed and merges the recorded reason
/// behind the process facts.
#[test]
fn kill_merges_the_recorded_reason() {
    let service = danger_service();
    let reply: Value = serde_json::from_slice(
        &service
            .serve(
                2002,
                &serde_json::to_vec(&resolve_request("sleep 30")).expect("encode"),
            )
            .expect("resolve"),
    )
    .expect("decode");
    let started: Value = serde_json::from_slice(
        &service
            .serve(
                2003,
                &serde_json::to_vec(&json!({
                    "shell": "bash",
                    "spec": reply["spec"],
                    "args": { "command": "sleep 30" },
                    "owner": "s1",
                }))
                .expect("encode"),
            )
            .expect("start"),
    )
    .expect("decode");
    let job_id = started["job_id"].as_str().expect("id").to_owned();
    // The kill must land on a live process: wait until the result
    // face stops reporting the not-yet-started refusal (the absorbed
    // process publishes only after the spawn returns; a kill that
    // wins that race settles the job without any signal fact).
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        let live = match service.serve(
            2004,
            &serde_json::to_vec(&json!({ "job_id": job_id })).expect("encode"),
        ) {
            Err(error) => !error.contains("process did not start"),
            Ok(_) => true,
        };
        if live {
            break;
        }
        assert!(Instant::now() < deadline, "the job process never started");
        std::thread::sleep(Duration::from_millis(5));
    }
    let killed: Value = serde_json::from_slice(
        &service
            .serve(
                1005,
                &serde_json::to_vec(&json!({
                    "id": job_id, "caller": "s1", "reason": "tool call aborted",
                }))
                .expect("encode"),
            )
            .expect("kill"),
    )
    .expect("decode");
    assert_eq!(killed["result"], "requested");
    let view: Value = serde_json::from_slice(
        &service
            .serve(
                1006,
                &serde_json::to_vec(&json!({ "id": job_id, "caller": "s1", "timeout_ms": 5000.0 }))
                    .expect("encode"),
            )
            .expect("wait"),
    )
    .expect("decode");
    assert_eq!(view["status"], "killed");
    assert_eq!(view["detail"], "signal: SIGTERM; tool call aborted");
}

/// A confined denial carries the marker notes; the escalation hint
/// rides only when the composition advertises targets.
#[test]
fn denial_notes_and_escalation_hint_gate() {
    let registry = LocalJobRegistry::new(Arc::new(FakeLog::default()), Arc::new(QuietAnnounce));
    let service = ShellService::new(
        registry,
        Arc::new(ConfinedPolicy {
            argv: vec![
                "/bin/sh".to_owned(),
                "-c".to_owned(),
                "echo 'permission denied' >&2; exit 1".to_owned(),
            ],
            signatures: vec!["permission denied".to_owned()],
        }),
        Arc::new(ConfinedPolicy {
            argv: Vec::new(),
            signatures: Vec::new(),
        }),
        executors::ExecutorConfigs::default_configs(),
        test_terminals(),
        &crate::terminal_bash::RawBackendConfig::default(),
        false,
        None,
    )
    .expect("service");
    let resolve: Value = serde_json::from_slice(
        &service
            .serve(
                2002,
                &serde_json::to_vec(&resolve_request("echo blocked")).expect("encode"),
            )
            .expect("resolve"),
    )
    .expect("decode");
    let started: Value = serde_json::from_slice(
        &service
            .serve(
                2003,
                &serde_json::to_vec(&json!({
                    "shell": "bash",
                    "spec": resolve["spec"],
                    "args": { "command": "echo blocked" },
                    "escalation_modes": ["workspace-write"],
                }))
                .expect("encode"),
            )
            .expect("start"),
    )
    .expect("decode");
    let job_id = started["job_id"].as_str().expect("id").to_owned();
    let deadline = Instant::now() + Duration::from_secs(5);
    let detail = loop {
        let view: Value = serde_json::from_slice(
            &service
                .serve(
                    1002,
                    &serde_json::to_vec(&json!({ "id": job_id })).expect("encode"),
                )
                .expect("get"),
        )
        .expect("decode");
        if view["status"] == "completed" {
            break view["detail"].as_str().expect("detail").to_owned();
        }
        assert!(Instant::now() < deadline, "the job never settled");
        std::thread::sleep(Duration::from_millis(20));
    };
    assert_eq!(
        detail,
        "exit code: 1; [sandbox: file access denied under read-only mode] [sandbox: escalation available — retry this exact command once with sandbox_permissions (the narrowest wider mode that suffices) + justification; the approval prompt asks the user]"
    );
}

/// The capability fact face reads the mounted executor's default
/// mode; an unknown kind refuses.
#[test]
fn sandbox_mode_face_and_unknown_kind() {
    let service = danger_service();
    let mode: Value = serde_json::from_slice(
        &service
            .serve(
                2001,
                &serde_json::to_vec(&json!({ "shell": "bash" })).expect("encode"),
            )
            .expect("mode"),
    )
    .expect("decode");
    assert_eq!(mode["mode"], "danger-full-access");
    let error = service
        .serve(2001, br#"{"shell": "fish"}"#.as_slice())
        .unwrap_err();
    assert!(error.contains("unknown shell kind"), "got {error}");
}

/// The subprocess low band spawns, waits, and reads one real child.
#[test]
fn subprocess_face_round_trip() {
    let service = danger_service();
    let spawned: Value = serde_json::from_slice(
        &service
            .serve(
                1,
                &serde_json::to_vec(&json!({
                    "argv": ["/bin/sh", "-c", "echo hi"],
                    "cwd": std::env::temp_dir().to_string_lossy(),
                    "stdio": {
                        "stdin": "ignore",
                        "stdout": { "max_bytes": 4096 },
                        "stderr": { "max_bytes": 4096 },
                    },
                    "grace_ms": 1000.0,
                }))
                .expect("encode"),
            )
            .expect("spawn"),
    )
    .expect("decode");
    let handle = spawned["handle"].as_str().expect("handle").to_owned();
    let waited: Value = serde_json::from_slice(
        &service
            .serve(
                3,
                &serde_json::to_vec(&json!({ "handle": handle, "timeout_ms": 5000.0 }))
                    .expect("encode"),
            )
            .expect("wait"),
    )
    .expect("decode");
    assert_eq!(waited["settled"], true);
    assert_eq!(waited["exit_code"], 0);
    let read: Value = serde_json::from_slice(
        &service
            .serve(
                2,
                &serde_json::to_vec(&json!({ "handle": handle, "stream": "stdout", "from": 0 }))
                    .expect("encode"),
            )
            .expect("read"),
    )
    .expect("decode");
    assert_eq!(read["text"], "hi\n");
    let executable: Value = serde_json::from_slice(
        &service
            .serve(5, br#"{"command": "sh"}"#.as_slice())
            .expect("resolve"),
    )
    .expect("decode");
    assert!(executable["path"].as_str().expect("path").ends_with("sh"));
}

/// The streamed stdin arm: the caller writes after spawn, EOF closes
/// the pipe, and the child's echo settles through the collect stream.
#[test]
fn subprocess_streamed_stdin_round_trip() {
    let service = danger_service();
    let spawned: Value = serde_json::from_slice(
        &service
            .serve(
                1,
                &serde_json::to_vec(&json!({
                    "argv": ["/bin/sh", "-c", "cat"],
                    "cwd": std::env::temp_dir().to_string_lossy(),
                    "stdio": {
                        "stdin": { "stream": true },
                        "stdout": { "max_bytes": 4096 },
                        "stderr": { "max_bytes": 4096 },
                    },
                    "grace_ms": 1000.0,
                }))
                .expect("encode"),
            )
            .expect("spawn"),
    )
    .expect("decode");
    let handle = spawned["handle"].as_str().expect("handle").to_owned();
    let write = |data: &str| {
        service.serve(
            6,
            &serde_json::to_vec(&json!({ "handle": handle, "data": data })).expect("encode"),
        )
    };
    write("hello\n").expect("first write");
    service
        .serve(
            7,
            &serde_json::to_vec(&json!({ "handle": handle })).expect("encode"),
        )
        .expect("close stdin");
    write("late\n").expect_err("a closed stream refuses writes");
    let waited: Value = serde_json::from_slice(
        &service
            .serve(
                3,
                &serde_json::to_vec(&json!({ "handle": handle, "timeout_ms": 5000.0 }))
                    .expect("encode"),
            )
            .expect("wait"),
    )
    .expect("decode");
    assert_eq!(waited["settled"], true);
    assert_eq!(waited["exit_code"], 0);
    let read: Value = serde_json::from_slice(
        &service
            .serve(
                2,
                &serde_json::to_vec(&json!({ "handle": handle, "stream": "stdout", "from": 0 }))
                    .expect("encode"),
            )
            .expect("read"),
    )
    .expect("decode");
    assert_eq!(read["text"], "hello\n");
}

/// The slice-wait read arm: data wakes the reader, EOF seals it, and
/// the reply carries both facts (the M3 ACP client's line pump).
#[test]
fn subprocess_wait_output_slices_until_data_or_eof() {
    let service = danger_service();
    let spawned: Value = serde_json::from_slice(
        &service
            .serve(
                1,
                &serde_json::to_vec(&json!({
                    "argv": ["/bin/sh", "-c", "cat"],
                    "cwd": std::env::temp_dir().to_string_lossy(),
                    "stdio": {
                        "stdin": { "stream": true },
                        "stdout": { "max_bytes": 4096 },
                        "stderr": { "max_bytes": 4096 },
                    },
                    "grace_ms": 1000.0,
                }))
                .expect("encode"),
            )
            .expect("spawn"),
    )
    .expect("decode");
    let handle = spawned["handle"].as_str().expect("handle").to_owned();
    service
        .serve(
            6,
            &serde_json::to_vec(&json!({ "handle": handle, "data": "line\n" })).expect("encode"),
        )
        .expect("write");
    let first: Value = serde_json::from_slice(
        &service
            .serve(
                8,
                &serde_json::to_vec(&json!({
                    "handle": handle, "stream": "stdout", "from": 0, "timeout_ms": 5000.0
                }))
                .expect("encode"),
            )
            .expect("wait-output"),
    )
    .expect("decode");
    assert_eq!(first["read"]["text"], "line\n");
    assert_eq!(first["sealed"], false);
    service
        .serve(
            7,
            &serde_json::to_vec(&json!({ "handle": handle })).expect("encode"),
        )
        .expect("close stdin");
    let _ = service.serve(
        3,
        &serde_json::to_vec(&json!({ "handle": handle, "timeout_ms": 5000.0 })).expect("encode"),
    );
    let next = first["read"]["next_offset"].as_u64().expect("offset");
    let second: Value = serde_json::from_slice(
        &service
            .serve(
                8,
                &serde_json::to_vec(&json!({
                    "handle": handle, "stream": "stdout", "from": next, "timeout_ms": 5000.0
                }))
                .expect("encode"),
            )
            .expect("wait-output"),
    )
    .expect("decode");
    assert_eq!(second["sealed"], true);
    assert_eq!(second["read"]["text"], "");
}

/// The bounded read cap: `max_bytes` slices one reply and advances the
/// resume offset, so large listings page under the host reply ceiling.
#[test]
fn subprocess_wait_output_bounds_one_reply_by_max_bytes() {
    let service = danger_service();
    let spawned: Value = serde_json::from_slice(
        &service
            .serve(
                1,
                &serde_json::to_vec(&json!({
                    "argv": ["/bin/sh", "-c", "printf 'abcdef'"],
                    "cwd": std::env::temp_dir().to_string_lossy(),
                    "stdio": {
                        "stdin": "ignore",
                        "stdout": { "max_bytes": 4096 },
                        "stderr": { "max_bytes": 4096 },
                    },
                    "grace_ms": 1000.0,
                }))
                .expect("encode"),
            )
            .expect("spawn"),
    )
    .expect("decode");
    let handle = spawned["handle"].as_str().expect("handle").to_owned();
    let _ = service.serve(
        3,
        &serde_json::to_vec(&json!({ "handle": handle, "timeout_ms": 5000.0 })).expect("encode"),
    );
    let first: Value = serde_json::from_slice(
        &service
            .serve(
                8,
                &serde_json::to_vec(&json!({
                    "handle": handle, "stream": "stdout", "from": 0,
                    "timeout_ms": 5000.0, "max_bytes": 2
                }))
                .expect("encode"),
            )
            .expect("wait-output"),
    )
    .expect("decode");
    assert_eq!(first["read"]["text"], "ab");
    assert_eq!(first["read"]["next_offset"], 2);
    let second: Value = serde_json::from_slice(
        &service
            .serve(
                8,
                &serde_json::to_vec(&json!({
                    "handle": handle, "stream": "stdout", "from": 2,
                    "timeout_ms": 5000.0, "max_bytes": 10
                }))
                .expect("encode"),
            )
            .expect("wait-output"),
    )
    .expect("decode");
    assert_eq!(second["read"]["text"], "cdef");
    assert_eq!(second["read"]["next_offset"], 6);
    assert_eq!(second["sealed"], true);
    let bad = service
        .serve(
            8,
            &serde_json::to_vec(&json!({
                "handle": handle, "stream": "stdout", "from": 0,
                "timeout_ms": 5000.0, "max_bytes": 0
            }))
            .expect("encode"),
        )
        .expect_err("zero max_bytes refuses");
    assert_eq!(
        bad,
        "subprocess waitOutput max_bytes must be a positive integer"
    );
}

/// The single millisecond gate rejects every non-positive or non-finite
/// wire timeout with the caller's verbatim text, and all four wait arms
/// (two subprocess, terminals sendWait, jobs wait) route through it
/// (P2-6: the predicate and the text are no longer repeated per call
/// site).
#[test]
fn the_millisecond_gate_rejects_non_positive_and_non_finite() {
    assert_eq!(ms_checked(1.0, "invalid wait timeout"), Ok(1));
    assert_eq!(ms_checked(5_000.9, "invalid wait timeout"), Ok(5_000));
    for bad in [0.0, -1.0, f64::NAN, f64::INFINITY, f64::NEG_INFINITY] {
        assert_eq!(
            ms_checked(bad, "invalid wait timeout").unwrap_err(),
            format!(
                "invalid wait timeout: expected a positive number of milliseconds, got {}",
                js_number(bad)
            ),
            "the gate rejects {bad}"
        );
    }
    assert_eq!(
        ms_checked(0.0, "invalid waitOutput timeout").unwrap_err(),
        "invalid waitOutput timeout: expected a positive number of milliseconds, got 0"
    );
    // The dsh timer ceiling (`assertTimerDelay` behind `deadline`):
    // an hour over it would truncate and saturate the deadline into a
    // wait that runs to completion.
    assert_eq!(
        ms_checked(fr_timeout::MAX_TIMER_DELAY_MS, "invalid wait timeout"),
        Ok(2_147_483_647)
    );
    assert_eq!(
        ms_checked(fr_timeout::MAX_TIMER_DELAY_MS + 1.0, "invalid wait timeout").unwrap_err(),
        "invalid wait timeout: expected no more than 2147483647 milliseconds, got 2147483648"
    );
    // The Node timer floor: a positive sub-millisecond delay schedules
    // one millisecond, never a zero-length wait.
    assert_eq!(ms_checked(0.5, "invalid wait timeout"), Ok(1));
    assert_eq!(ms_checked(1.0, "invalid wait timeout"), Ok(1));

    // All four wire waits answer the same verbatim text on a
    // non-positive timeout instead of waiting 0 ms (the silent default
    // the old cast allowed): two subprocess arms, terminals sendWait,
    // and the jobs wait inside the registry.
    let service = danger_service();
    let rejections = [
        (
            3_u32,
            "invalid wait timeout",
            json!({ "handle": "nope", "timeout_ms": 0.0 }),
        ),
        (
            1006_u32,
            "invalid wait timeout",
            json!({ "id": "nope", "timeout_ms": 0.0 }),
        ),
        (
            8_u32,
            "invalid waitOutput timeout",
            json!({ "handle": "nope", "stream": "stdout", "timeout_ms": -5.0 }),
        ),
    ];
    for (method, prefix, payload) in rejections {
        let error = service
            .serve(method, &serde_json::to_vec(&payload).expect("encode"))
            .expect_err("the gate rejects the timeout before the handle lookup");
        let got = payload["timeout_ms"].as_f64().expect("numeric timeout");
        assert_eq!(
            error,
            format!(
                "{prefix}: expected a positive number of milliseconds, got {}",
                js_number(got)
            ),
            "method {method} answers with the verbatim gate text"
        );
    }
}

/// A non-streamed spawn refuses the write arm instead of silently
/// dropping the bytes.
#[test]
fn subprocess_write_requires_the_streamed_stdin() {
    let service = danger_service();
    let spawned: Value = serde_json::from_slice(
        &service
            .serve(
                1,
                &serde_json::to_vec(&json!({
                    "argv": ["/bin/sh", "-c", "true"],
                    "cwd": std::env::temp_dir().to_string_lossy(),
                    "stdio": {
                        "stdin": "ignore",
                        "stdout": { "max_bytes": 1024 },
                        "stderr": { "max_bytes": 1024 },
                    },
                    "grace_ms": 1000.0,
                }))
                .expect("encode"),
            )
            .expect("spawn"),
    )
    .expect("decode");
    let handle = spawned["handle"].as_str().expect("handle").to_owned();
    let error = service
        .serve(
            6,
            &serde_json::to_vec(&json!({ "handle": handle, "data": "x" })).expect("encode"),
        )
        .expect_err("write refuses");
    assert!(error.contains("no streamed stdin"), "got {error}");
}

/// A settled subprocess retires its own handle row: the managed range
/// is gone once the wait observes it, so a long session keeps no
/// settled process entries (the dsh `live.delete` after
/// `waitForExit`).
#[test]
fn a_settled_subprocess_retires_its_handle_row() {
    let service = danger_service();
    let spawned: Value = serde_json::from_slice(
        &service
            .serve(
                1,
                &serde_json::to_vec(&json!({
                    "argv": ["/bin/sh", "-c", "true"],
                    "cwd": std::env::temp_dir().to_string_lossy(),
                    "stdio": {
                        "stdin": "ignore",
                        "stdout": { "max_bytes": 4096 },
                        "stderr": { "max_bytes": 4096 },
                    },
                    "grace_ms": 1000.0,
                }))
                .expect("encode"),
            )
            .expect("spawn"),
    )
    .expect("decode");
    let handle = spawned["handle"].as_str().expect("handle").to_owned();
    assert_eq!(
        service
            .subprocesses
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .len(),
        1,
        "the spawn lands one row"
    );
    let waited: Value = serde_json::from_slice(
        &service
            .serve(
                3,
                &serde_json::to_vec(&json!({ "handle": handle, "timeout_ms": 5000.0 }))
                    .expect("encode"),
            )
            .expect("wait settles"),
    )
    .expect("decode");
    assert_eq!(waited["settled"], json!(true));
    // The wait leaves the row in place: the collected streams are
    // still readable after settlement (the dsh handle contract).
    assert_eq!(
        service
            .subprocesses
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .len(),
        1,
        "settlement alone does not retire the row"
    );
    service
        .serve(
            9,
            &serde_json::to_vec(&json!({ "handle": handle })).expect("encode"),
        )
        .expect("dispose retires the row");
    assert!(
        service
            .subprocesses
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .is_empty(),
        "dispose retires the handle row"
    );
    let error = service
        .serve(
            4,
            &serde_json::to_vec(&json!({ "handle": handle })).expect("encode"),
        )
        .expect_err("the retired handle is gone");
    assert!(error.contains("unknown subprocess handle"), "got {error}");
}

/// The kill carrier's subprocess leg (the Q16b-3A ruling): a spawn
/// bound to a tool call dies at the jobs killByToolCall face with the
/// recorded kill cause riding the wait reply; an unbound spawn is
/// untouched by the same sweep.
#[test]
fn kill_by_tool_call_sweeps_bound_subprocesses() {
    let service = danger_service();
    let spawn = |tool_call: Value| {
        let spawned: Value = serde_json::from_slice(
            &service
                .serve(
                    1,
                    &serde_json::to_vec(&json!({
                        "argv": ["/bin/sh", "-c", "sleep 30"],
                        "cwd": std::env::temp_dir().to_string_lossy(),
                        "stdio": {
                            "stdin": "ignore",
                            "stdout": { "max_bytes": 4096 },
                            "stderr": { "max_bytes": 4096 },
                        },
                        "grace_ms": 1000.0,
                        "tool_call": tool_call,
                    }))
                    .expect("encode"),
                )
                .expect("spawn"),
        )
        .expect("decode");
        spawned["handle"].as_str().expect("handle").to_owned()
    };
    let bound = spawn(json!({ "call_id": "c-search", "root_call_id": "c-search" }));
    let unbound = spawn(json!(null));
    let killed: Value = serde_json::from_slice(
        &service
            .serve(
                1008,
                &serde_json::to_vec(&json!({
                    "call_id": "c-search",
                    "reason": "tool call aborted",
                }))
                .expect("encode"),
            )
            .expect("kill by call"),
    )
    .expect("decode");
    assert_eq!(killed["result"], "requested");
    let waited: Value = serde_json::from_slice(
        &service
            .serve(
                3,
                &serde_json::to_vec(&json!({ "handle": bound, "timeout_ms": 5000.0 }))
                    .expect("encode"),
            )
            .expect("wait"),
    )
    .expect("decode");
    assert_eq!(waited["settled"], true);
    assert_eq!(waited["kill_reason"], "tool call aborted");
    // The unbound spawn is invisible to the same call id: one short
    // slice stays unsettled (the sweep never touched it).
    let untouched: Value = serde_json::from_slice(
        &service
            .serve(
                3,
                &serde_json::to_vec(&json!({ "handle": unbound, "timeout_ms": 200.0 }))
                    .expect("encode"),
            )
            .expect("wait"),
    )
    .expect("decode");
    assert_eq!(untouched["settled"], false);
    service.dispose();
}

/// The registry's fence and removal texts ride the jobs face
/// verbatim.
#[test]
fn jobs_face_refusals_pin_the_texts() {
    let service = danger_service();
    assert_eq!(
        service
            .serve(1002, br#"{"id": "bash-nope"}"#.as_slice())
            .unwrap_err(),
        "unknown job bash-nope"
    );
    // A foreign caller cannot read another session's job, and a
    // live job refuses removal.
    let resolve: Value = serde_json::from_slice(
        &service
            .serve(
                2002,
                &serde_json::to_vec(&resolve_request("sleep 30")).expect("encode"),
            )
            .expect("resolve"),
    )
    .expect("decode");
    let started: Value = serde_json::from_slice(
        &service
            .serve(
                2003,
                &serde_json::to_vec(&json!({
                    "shell": "bash",
                    "spec": resolve["spec"],
                    "args": { "command": "sleep 30" },
                    "owner": "s1",
                }))
                .expect("encode"),
            )
            .expect("start"),
    )
    .expect("decode");
    let job_id = started["job_id"].as_str().expect("id").to_owned();
    assert_eq!(
        service
            .serve(
                1002,
                &serde_json::to_vec(&json!({ "id": job_id, "caller": "s2" })).expect("encode")
            )
            .unwrap_err(),
        format!("job {job_id} belongs to another session")
    );
    assert_eq!(
        service
            .serve(
                1007,
                &serde_json::to_vec(&json!({ "id": job_id, "caller": "s1" })).expect("encode")
            )
            .unwrap_err(),
        format!(
            "job {job_id} is still running; kill it and wait for settlement before removing it"
        )
    );
    service.dispose();
}

/// The caller-abort propagation face kills the job created by the
/// named tool invocation; an unknown call id resolves idempotently.
#[test]
fn kill_by_tool_call_reaches_the_live_job() {
    let service = danger_service();
    let resolve: Value = serde_json::from_slice(
        &service
            .serve(
                2002,
                &serde_json::to_vec(&resolve_request("sleep 30")).expect("encode"),
            )
            .expect("resolve"),
    )
    .expect("decode");
    let started: Value = serde_json::from_slice(
        &service
            .serve(
                2003,
                &serde_json::to_vec(&json!({
                    "shell": "bash",
                    "spec": resolve["spec"],
                    "args": { "command": "sleep 30" },
                    "owner": "s1",
                    "tool_call": { "call_id": "c-abort", "root_call_id": "c-abort" },
                }))
                .expect("encode"),
            )
            .expect("start"),
    )
    .expect("decode");
    let job_id = started["job_id"].as_str().expect("id").to_owned();
    // The kill must land on a live process (the absorbed process
    // publishes after the spawn; see kill_merges_the_recorded_reason).
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        let live = match service.serve(
            2004,
            &serde_json::to_vec(&json!({ "job_id": job_id })).expect("encode"),
        ) {
            Err(error) => !error.contains("process did not start"),
            Ok(_) => true,
        };
        if live {
            break;
        }
        assert!(Instant::now() < deadline, "the job process never started");
        std::thread::sleep(Duration::from_millis(5));
    }
    let killed: Value = serde_json::from_slice(
        &service
            .serve(
                1008,
                &serde_json::to_vec(&json!({
                    "call_id": "c-abort",
                    "reason": "tool call aborted",
                }))
                .expect("encode"),
            )
            .expect("kill by call"),
    )
    .expect("decode");
    assert_eq!(killed["result"], "requested");
    let view: Value = serde_json::from_slice(
        &service
            .serve(
                1006,
                &serde_json::to_vec(&json!({ "id": job_id, "caller": "s1", "timeout_ms": 5000.0 }))
                    .expect("encode"),
            )
            .expect("wait"),
    )
    .expect("decode");
    assert_eq!(view["status"], "killed");
    let detail = view["detail"].as_str().expect("detail");
    assert!(detail.ends_with("tool call aborted"), "got {detail}");
    // Repeating the kill after settlement keeps the already-finished word.
    let settled: Value = serde_json::from_slice(
        &service
            .serve(
                1008,
                &serde_json::to_vec(&json!({ "call_id": "c-abort" })).expect("encode"),
            )
            .expect("kill by call"),
    )
    .expect("decode");
    assert_eq!(settled["result"], "already-finished");
    // An unknown call id is the expected lost race, not an error.
    let absent: Value = serde_json::from_slice(
        &service
            .serve(
                1008,
                &serde_json::to_vec(&json!({ "call_id": "c-gone" })).expect("encode"),
            )
            .expect("kill by call"),
    )
    .expect("decode");
    assert_eq!(absent["result"], "absent");
    service.dispose();
}

/// The bundle executor rows: the bash executor carries the
/// `timeoutMs: 60000` config override; pwsh keeps the package
/// default.
#[test]
fn bundle_rows_pin_the_per_kind_timeouts() {
    let service = ShellService::new(
        LocalJobRegistry::new(Arc::new(FakeLog::default()), Arc::new(QuietAnnounce)),
        Arc::new(ConfinedPolicy {
            argv: Vec::new(),
            signatures: Vec::new(),
        }),
        Arc::new(DangerPolicy),
        executors::ExecutorConfigs::bundle(),
        test_terminals(),
        &crate::terminal_bash::RawBackendConfig::default(),
        false,
        None,
    )
    .expect("service");
    let base = json!({ "command": "echo hi", "workdir": std::env::temp_dir().to_string_lossy() });
    let bash_reply: Value = serde_json::from_slice(
        &service
            .serve(
                2002,
                &serde_json::to_vec(&json!({
                    "shell": "bash",
                    "request": base,
                }))
                .expect("encode"),
            )
            .expect("resolve"),
    )
    .expect("decode");
    assert_eq!(bash_reply["spec"]["timeout_ms"], 60_000.0);
    let pwsh: Value = serde_json::from_slice(
        &service
            .serve(
                2002,
                &serde_json::to_vec(&json!({
                    "shell": "pwsh",
                    "request": base,
                }))
                .expect("encode"),
            )
            .expect("resolve"),
    )
    .expect("decode");
    assert_eq!(pwsh["spec"]["timeout_ms"], 120_000.0);
    service.dispose();
}

/// Assembles one terminals-band service over a real fast bash
/// backend (the backend test's configuration, mounted directly).
fn terminal_service() -> ShellService {
    let registry = LocalJobRegistry::new(Arc::new(FakeLog::default()), Arc::new(QuietAnnounce));
    let terminals = Arc::new(TerminalRegistry::new(Box::new(|_owner: &str| true)));
    let raw = crate::terminal_bash::RawBackendConfig {
        rows: Some(24),
        cols: Some(80),
        scrollback_lines: Some(500),
        poll_interval_ms: Some(10),
        exact_probe_after_ms: Some(60),
        // The shared service fixture asserts prompt/exact stdin-read
        // evidence; keep idle inference beyond the send deadline so shell
        // scheduling jitter on a loaded CI runner cannot settle it early.
        idle_silence_ms: Some(11_000),
        handoff_grace_ms: Some(40),
        timeout_ms: Some(10_000),
        dispose_grace_ms: Some(250),
        ..crate::terminal_bash::RawBackendConfig::default()
    };
    let resolved = crate::terminal_bash::resolve_config(&raw).expect("resolve");
    let backend = crate::terminal_bash::BashTerminalBackend::new(
        resolved,
        Arc::new(ConfinedPolicy {
            argv: Vec::new(),
            signatures: Vec::new(),
        }),
        Arc::new(DangerPolicy),
        Arc::clone(&terminals),
    );
    terminals
        .register_backend(Arc::new(backend))
        .expect("the first registration never duplicates");
    ShellService::new(
        registry,
        Arc::new(ConfinedPolicy {
            argv: Vec::new(),
            signatures: Vec::new(),
        }),
        Arc::new(DangerPolicy),
        executors::ExecutorConfigs::default_configs(),
        terminals,
        &crate::terminal_bash::RawBackendConfig::default(),
        false,
        None,
    )
    .expect("service")
}

pub(super) fn terminals_call(service: &ShellService, method: u32, payload: &Value) -> Value {
    serde_json::from_slice(
        &service
            .serve(method, &serde_json::to_vec(payload).expect("encode"))
            .expect("terminals call"),
    )
    .expect("decode")
}

// ---- the W4-c web band pins (the browser-terminal face and the
// jobs observation face; the owner-side local selectors bind the
// fr-wire table by equality) ----

#[test]
fn the_web_band_selectors_bind_the_fr_wire_table() {
    use fr_wire::services::jobs as jobs_wire;
    use fr_wire::services::terminals_browser as wire;
    // The band dispatches exactly the wire table (one wrong selector
    // would strand a web call in the wrong serve arm).
    assert_eq!(wire::METHOD_ENVIRONMENT, 4000);
    assert_eq!(wire::METHOD_SHELLS, 4001);
    assert_eq!(wire::METHOD_LIST, 4002);
    assert_eq!(wire::METHOD_CREATE, 4003);
    assert_eq!(wire::METHOD_RETAIN_OPEN, 4004);
    assert_eq!(wire::METHOD_RETAIN_POLL, 4005);
    assert_eq!(wire::METHOD_ATTACH_OPEN, 4006);
    assert_eq!(wire::METHOD_ATTACH_POLL, 4007);
    assert_eq!(wire::METHOD_RENAME, 4008);
    assert_eq!(wire::METHOD_CLOSE, 4009);
    assert_eq!(wire::METHOD_SCREEN_READ, 4010);
    assert_eq!(wire::METHOD_ACTIVITY, 4011);
    assert_eq!(wire::METHOD_HAND_BACK, 4012);
    assert_eq!(wire::METHOD_WATCH_OPEN, 4013);
    assert_eq!(wire::METHOD_WATCH_POLL, 4014);
    assert_eq!(jobs_wire::METHOD_LIFECYCLE_SUBSCRIBE, 1009);
    assert_eq!(jobs_wire::METHOD_ROWS, 1010);
    assert_eq!(jobs_wire::METHOD_FOLLOW_OPEN, 1011);
    assert_eq!(jobs_wire::METHOD_FOLLOW_POLL, 1012);
    assert_eq!(jobs_wire::METHOD_WEB_KILL, 1013);
}

#[test]
fn the_web_band_refuses_unknown_methods_and_serves_environment() {
    let service = danger_service();
    let environment = terminals_call(
        &service,
        4000,
        &json!({ "sessionId": "s1", "cwd": "/tmp/ws" }),
    );
    assert_eq!(environment["cwd"], "/tmp/ws");
    assert_eq!(environment["maxInputBytes"], 64 * 1024);
    assert_eq!(environment["maxBufferedBytes"], 2 * 1024 * 1024);
    assert_eq!(environment["maxCols"], 500);
    assert_eq!(environment["maxRows"], 200);
    assert_eq!(environment["scrollback"], 1000);
    let error = service
        .serve(4999, &serde_json::to_vec(&json!({})).expect("encode"))
        .unwrap_err();
    assert!(
        error.contains("unknown terminals browser method"),
        "{error}"
    );
    let missing_screen = terminals_call(
        &service,
        4010,
        &json!({ "sessionId": "s1", "id": "absent", "offset": 0, "count": 10 }),
    );
    assert_eq!(missing_screen["error"]["code"], "terminal/unavailable");
    assert_eq!(missing_screen["error"]["message"], "No such terminal");
    let missing_activity = terminals_call(
        &service,
        4011,
        &json!({ "sessionId": "s1", "id": "absent" }),
    );
    assert_eq!(missing_activity["activity"], "unknown");
}

#[test]
fn the_web_band_refuses_a_missing_browser_terminal_before_close() {
    let service = danger_service();
    // attach of an unknown identity answers the dsh unavailable value
    // on the OK channel (the dsh RemoteError projection).
    let reply = terminals_call(&service, 4006, &json!({ "sessionId": "s1", "id": "ghost" }));
    assert_eq!(reply["error"]["code"], "terminal/unavailable", "{reply}");
    // rename of an unknown identity answers the same channel.
    let reply = terminals_call(
        &service,
        4008,
        &json!({ "sessionId": "s1", "id": "ghost", "title": "x" }),
    );
    assert_eq!(reply["error"]["code"], "terminal/unavailable", "{reply}");
    // close of an unknown identity is idempotent success (the dsh
    // repeated-close arm).
    let reply = terminals_call(&service, 4009, &json!({ "sessionId": "s1", "id": "ghost" }));
    assert_eq!(reply["closed"], true, "{reply}");
}

/// The D8-③ pin (the live walk-through defect): the adapter-poll
/// cursor must advance with the frames a drain produced and the
/// deposit-only uplink call must not burn them. Over a real bash
/// session: attach answers cursor-bearing frames, a deposit-only
/// call drains nothing, the next poll delivers the queued write's
/// echo and moves the cursor past the delivered batch.
#[test]
fn the_web_band_attach_cursor_advances_and_a_deposit_only_call_drains_nothing() {
    let service = terminal_service();
    let cwd = std::env::temp_dir().to_string_lossy().into_owned();
    let create = terminals_call(
        &service,
        4003,
        &json!({
            "sessionId": "s-web",
            "cwd": cwd,
            "request": { "id": "t1", "cols": 80, "rows": 24 },
        }),
    );
    assert_eq!(create["terminal"]["state"], "running", "{create}");
    let open = terminals_call(&service, 4006, &json!({ "sessionId": "s-web", "id": "t1" }));
    let stream_id = open["stream"]["streamId"]
        .as_str()
        .expect("the attach stream id")
        .to_owned();
    assert!(stream_id.starts_with("term-attach-"), "{open}");
    // The opening frames ride the open reply, so the first poll can be
    // quiet: the reply cursor still moves past zero once frames land.
    let first = terminals_call(
        &service,
        4007,
        &json!({ "streamId": stream_id, "cursor": 0 }),
    );
    let cursor = first["cursor"].as_u64().expect("the poll cursor");
    assert!(
        first["closed"] == json!(false),
        "a live terminal keeps its generation open: {first}"
    );
    // The deposit-only uplink call (no cursor field — the gateway's
    // fire-and-forget uplink face) queues the write and drains
    // nothing: the reply carries no frames and the observed watermark
    // stays put for the carrier's next poll.
    let deposit = terminals_call(
        &service,
        4007,
        &json!({
            "streamId": stream_id,
            "deposit": { "type": "write", "sequence": 1, "data": "echo fr-d8-echo\n" },
        }),
    );
    assert_eq!(
        deposit["frames"].as_array().map(Vec::len),
        Some(0),
        "{deposit}"
    );
    assert_eq!(deposit["cursor"], 0, "{deposit}");
    // The next real poll delivers the write's effects and advances
    // the cursor past the delivered batch.
    let mut polled = first["cursor"].as_u64().unwrap_or(0);
    let mut echo_seen = false;
    for _ in 0..50 {
        let reply = terminals_call(
            &service,
            4007,
            &json!({ "streamId": stream_id, "cursor": polled }),
        );
        let frames = reply["frames"].as_array().cloned().unwrap_or_default();
        for frame in &frames {
            if frame["type"] == "output"
                && frame["data"]
                    .as_str()
                    .is_some_and(|data| data.contains("fr-d8-echo"))
            {
                echo_seen = true;
            }
        }
        polled = reply["cursor"].as_u64().unwrap_or(polled);
        if echo_seen {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(50));
    }
    assert!(
        echo_seen,
        "the typed echo never reached a poll: cursor={polled}"
    );
    // The cursor strictly advanced past the pre-write position (the
    // stale-reply gate never sees a repeated watermark).
    assert!(
        polled > cursor,
        "cursor {polled} must pass the pre-write {cursor}"
    );
    let close = terminals_call(&service, 4009, &json!({ "sessionId": "s-web", "id": "t1" }));
    assert_eq!(close["closed"], true, "{close}");
    service.dispose();
}

#[test]
fn the_web_band_ansi_projection_streams_raw_pty_bytes() {
    let service = terminal_service();
    let cwd = std::env::temp_dir().to_string_lossy().into_owned();
    let create = terminals_call(
        &service,
        4003,
        &json!({
            "sessionId": "s-ansi",
            "cwd": cwd,
            "request": { "id": "t1", "cols": 80, "rows": 24 },
        }),
    );
    assert_eq!(create["terminal"]["state"], "running", "{create}");
    let open = terminals_call(
        &service,
        4006,
        &json!({ "sessionId": "s-ansi", "id": "t1", "projection": "ansi" }),
    );
    let snapshot = open["stream"]["open"]["screen"]
        .as_str()
        .expect("raw snapshot screen")
        .to_owned();
    assert!(
        snapshot.contains('\u{1b}'),
        "raw projection keeps ANSI bytes: {snapshot:?}"
    );
    let stream_id = open["stream"]["streamId"]
        .as_str()
        .expect("attach stream")
        .to_owned();
    let _ = terminals_call(
        &service,
        4007,
        &json!({
            "streamId": stream_id,
            "deposit": { "type": "write", "sequence": 1, "data": "printf 'A\\bB'\n" },
        }),
    );
    let mut output = String::new();
    for _ in 0..50 {
        let reply = terminals_call(
            &service,
            4007,
            &json!({ "streamId": stream_id, "cursor": 0 }),
        );
        for frame in reply["frames"].as_array().cloned().unwrap_or_default() {
            if frame["type"] == "output" {
                output.push_str(frame["data"].as_str().unwrap_or(""));
            }
        }
        if output.contains("A\u{8}B") {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(50));
    }
    assert!(
        output.contains("A\u{8}B"),
        "raw output keeps the backspace echo: {output:?}"
    );
    let close = terminals_call(
        &service,
        4009,
        &json!({ "sessionId": "s-ansi", "id": "t1" }),
    );
    assert_eq!(close["closed"], true, "{close}");
    service.dispose();
}

/// Plain attach resynchronizes after the bounded scrollback rotates: a
/// byte watermark over the rendered page misses same-length output, so
/// the stream diffs against the last delivered text and resends on a
/// non-prefix change.
#[test]
fn plain_attach_resynchronizes_after_scrollback_rotation() {
    let service = terminal_service();
    let cwd = std::env::temp_dir().to_string_lossy().into_owned();
    let create = terminals_call(
        &service,
        4003,
        &json!({
            "sessionId": "s-rotate",
            "cwd": cwd,
            "request": { "id": "t1", "cols": 80, "rows": 24 },
        }),
    );
    assert_eq!(create["terminal"]["state"], json!("running"), "{create}");
    let open = terminals_call(
        &service,
        4006,
        &json!({ "sessionId": "s-rotate", "id": "t1" }),
    );
    let stream_id = open["stream"]["streamId"]
        .as_str()
        .expect("attach stream")
        .to_owned();
    let _ = terminals_call(
        &service,
        4007,
        &json!({
            "streamId": stream_id,
            "deposit": {
                "type": "write",
                "sequence": 1,
                "data": "seq 1 1400\necho FIRST_DONE\n",
            },
        }),
    );
    let mut cursor = 0_u64;
    let mut seen = String::new();
    for _ in 0..80 {
        let reply = terminals_call(
            &service,
            4007,
            &json!({ "streamId": stream_id, "cursor": cursor }),
        );
        cursor = reply["cursor"].as_u64().unwrap_or(cursor);
        for frame in reply["frames"].as_array().cloned().unwrap_or_default() {
            if frame["type"] == json!("output") {
                seen.push_str(frame["data"].as_str().unwrap_or_default());
            }
        }
        if seen.contains("FIRST_DONE") {
            break;
        }
        let _tick = fr_timeout::WaitToken::new().wait_for(std::time::Duration::from_millis(20));
    }
    assert!(
        seen.contains("FIRST_DONE"),
        "first command output reached the stream"
    );
    let _ = terminals_call(
        &service,
        4007,
        &json!({
            "streamId": stream_id,
            "deposit": { "type": "write", "sequence": 2, "data": "echo ROTATE_MARK\n" },
        }),
    );
    let mut rotated = String::new();
    for _ in 0..80 {
        let reply = terminals_call(
            &service,
            4007,
            &json!({ "streamId": stream_id, "cursor": cursor }),
        );
        cursor = reply["cursor"].as_u64().unwrap_or(cursor);
        for frame in reply["frames"].as_array().cloned().unwrap_or_default() {
            if frame["type"] == json!("output") {
                rotated.push_str(frame["data"].as_str().unwrap_or_default());
            }
        }
        if rotated.contains("ROTATE_MARK") {
            break;
        }
        let _tick = fr_timeout::WaitToken::new().wait_for(std::time::Duration::from_millis(20));
    }
    assert!(
        rotated.contains("ROTATE_MARK"),
        "output after scrollback rotation reaches the plain attach: {rotated:?}"
    );
    let close = terminals_call(
        &service,
        4009,
        &json!({ "sessionId": "s-rotate", "id": "t1" }),
    );
    assert_eq!(close["closed"], json!(true), "{close}");
    service.dispose();
}

#[test]
fn rapid_character_writes_stay_on_one_terminal_attach_generation() {
    let service = terminal_service();
    let cwd = std::env::temp_dir().to_string_lossy().into_owned();
    let create = terminals_call(
        &service,
        4003,
        &json!({
            "sessionId": "s-web",
            "cwd": cwd,
            "request": { "id": "t1", "cols": 80, "rows": 24 },
        }),
    );
    assert_eq!(create["terminal"]["state"], "running", "{create}");
    let open = terminals_call(&service, 4006, &json!({ "sessionId": "s-web", "id": "t1" }));
    let stream_id = open["stream"]["streamId"]
        .as_str()
        .expect("attach stream")
        .to_owned();
    for (sequence, character) in "printf RAPID_INPUT_OK\n".chars().enumerate() {
        let escaped = character.escape_default().to_string();
        let deposit = terminals_call(
            &service,
            4007,
            &json!({
                "streamId": stream_id,
                "deposit": { "type": "write", "sequence": sequence + 1, "data": escaped },
            }),
        );
        assert_eq!(
            deposit["closed"],
            false,
            "sequence {}: {deposit}",
            sequence + 1
        );
    }
    let mut output = String::new();
    for _ in 0..50 {
        let reply = terminals_call(
            &service,
            4007,
            &json!({ "streamId": stream_id, "cursor": 0 }),
        );
        for frame in reply["frames"].as_array().cloned().unwrap_or_default() {
            if frame["type"] == "output" {
                output.push_str(frame["data"].as_str().unwrap_or(""));
            }
        }
        assert_eq!(reply["closed"], false, "{reply}");
        if output.contains("RAPID_INPUT_OK") {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(50));
    }
    assert!(
        output.contains("RAPID_INPUT_OK"),
        "terminal output: {output}"
    );
    service.dispose();
}

/// The sidebar Agent-terminal flow: the `terminal-panel` registration
/// serves `terminal_*` through the Web sidebar backend, the person's
/// first typed input takes control, hand-back returns it, a close of a
/// user-controlled terminal gives it up without killing the shell, and a
/// close of an Agent-controlled terminal kills and removes it.
#[test]
#[expect(
    clippy::too_many_lines,
    reason = "the wire integration scenario exercises the whole spawn/takeover/hand-back/close chain"
)]
fn panel_backend_serves_agent_sidebar_terminals_through_wire() {
    let service = danger_service();
    let cwd = std::env::temp_dir().to_string_lossy().into_owned();
    let registered = terminals_call(
        &service,
        3011,
        &json!({
            "backend-type": "shell",
            "cols": 80,
            "rows": 24,
            "startup-silence-ms": 80,
            "startup-timeout-ms": 5000,
            "prompt-silence-ms": 80,
            "probe-interval-ms": 40,
            "idle-silence-ms": 400,
            "timeout-ms": 3000,
            "max-read-bytes": 65536,
            "read-user-terminals": false,
        }),
    );
    let token = registered["token"]
        .as_str()
        .expect("registration token")
        .to_owned();
    let spawn = terminals_call(
        &service,
        3001,
        &json!({
            "owner": "agent-panel",
            "type": "shell",
            "name": "main",
            "cwd": cwd,
        }),
    );
    let terminal_id = spawn["sessionId"]
        .as_str()
        .expect("terminal session id")
        .to_owned();
    assert_eq!(spawn["control"], json!("agent"), "{spawn}");
    let browser_list = terminals_call(&service, 4002, &json!({ "sessionId": "agent-panel" }));
    let row = &browser_list["terminals"][0];
    assert_eq!(row["origin"], json!("agent"), "{browser_list}");
    assert_eq!(row["control"], json!("agent"), "{browser_list}");
    assert_eq!(
        row["sandboxMode"],
        json!("danger-full-access"),
        "{browser_list}"
    );
    let sidebar_id = row["id"].as_str().expect("browser terminal id").to_owned();
    let tool_list = terminals_call(&service, 3009, &json!({ "owner": "agent-panel" }));
    assert_eq!(tool_list["sessions"][0]["control"], json!("agent"));

    // The sidebar attach takes the person's first typed input as
    // takeover: control flips to user and the Agent send is refused.
    let open = terminals_call(
        &service,
        4006,
        &json!({ "sessionId": "agent-panel", "id": sidebar_id }),
    );
    let stream_id = open["stream"]["streamId"]
        .as_str()
        .expect("attach stream")
        .to_owned();
    let _ = terminals_call(
        &service,
        4007,
        &json!({
            "streamId": stream_id,
            "deposit": { "type": "write", "sequence": 1, "data": "x", "typed": true },
        }),
    );
    let mut taken_over = false;
    let mut cursor = 0_u64;
    for _ in 0..20 {
        let reply = terminals_call(
            &service,
            4007,
            &json!({ "streamId": stream_id, "cursor": cursor }),
        );
        cursor = reply["cursor"].as_u64().unwrap_or(cursor);
        for frame in reply["frames"].as_array().cloned().unwrap_or_default() {
            if frame["type"] == json!("state") && frame["info"]["control"] == json!("user") {
                taken_over = true;
            }
        }
        if taken_over {
            break;
        }
        let _tick = fr_timeout::WaitToken::new().wait_for(std::time::Duration::from_millis(20));
    }
    assert!(taken_over, "typed input publishes control=user");
    let refused = service
        .serve(
            3002,
            &serde_json::to_vec(&json!({
                "owner": "agent-panel",
                "sessionId": terminal_id,
                "text": "echo hi",
                "submit": true,
            }))
            .expect("encode"),
        )
        .expect_err("the taken-over terminal refuses Agent sends");
    assert!(
        refused.contains("The user has taken over this terminal"),
        "{refused}"
    );

    let hand_back = terminals_call(
        &service,
        4012,
        &json!({ "sessionId": "agent-panel", "id": sidebar_id, "confirmed": true }),
    );
    assert_eq!(hand_back["outcome"], json!("returned"), "{hand_back}");
    let send = terminals_call(
        &service,
        3002,
        &json!({
            "owner": "agent-panel",
            "sessionId": terminal_id,
            "text": "echo panel-ok",
            "submit": true,
        }),
    );
    assert_eq!(send, json!({}), "{send}");
    let waited = terminals_call(
        &service,
        3003,
        &json!({
            "owner": "agent-panel",
            "sessionId": terminal_id,
            "timeout_ms": 3000,
        }),
    );
    assert_eq!(waited["settled"], json!(true), "{waited}");

    // Take over again, then terminal_close gives the terminal up to the
    // person instead of killing it.
    let _ = terminals_call(
        &service,
        4007,
        &json!({
            "streamId": stream_id,
            "deposit": { "type": "write", "sequence": 2, "data": "y", "typed": true },
        }),
    );
    for _ in 0..20 {
        let reply = terminals_call(
            &service,
            4007,
            &json!({ "streamId": stream_id, "cursor": cursor }),
        );
        cursor = reply["cursor"].as_u64().unwrap_or(cursor);
        if reply["frames"].as_array().is_some_and(|frames| {
            frames.iter().any(|frame| {
                frame["type"] == json!("state") && frame["info"]["control"] == json!("user")
            })
        }) {
            break;
        }
        let _tick = fr_timeout::WaitToken::new().wait_for(std::time::Duration::from_millis(20));
    }
    let closed = terminals_call(
        &service,
        3008,
        &json!({
            "owner": "agent-panel",
            "sessionId": terminal_id,
            "reason": "model request",
        }),
    );
    assert_eq!(closed["closed"], json!(true), "{closed}");
    let after = terminals_call(&service, 4002, &json!({ "sessionId": "agent-panel" }));
    let remaining = after["terminals"]
        .as_array()
        .and_then(|rows| rows.first())
        .cloned()
        .unwrap_or(Value::Null);
    assert_eq!(remaining["control"], json!("user"), "{after}");
    assert_eq!(remaining["agentReleased"], json!(true), "{after}");
    let sidebar_close = terminals_call(
        &service,
        4009,
        &json!({ "sessionId": "agent-panel", "id": sidebar_id }),
    );
    assert_eq!(sidebar_close["closed"], json!(true), "{sidebar_close}");
    // A fresh Agent terminal closes its sidebar tab and process while the
    // Agent still controls it.
    let second = terminals_call(
        &service,
        3001,
        &json!({
            "owner": "agent-panel",
            "type": "shell",
            "name": "close-me",
            "cwd": cwd,
        }),
    );
    let second_id = second["sessionId"]
        .as_str()
        .expect("second terminal id")
        .to_owned();
    let second_close = terminals_call(
        &service,
        3008,
        &json!({
            "owner": "agent-panel",
            "sessionId": second_id,
            "reason": "model request",
        }),
    );
    assert_eq!(second_close["closed"], json!(true), "{second_close}");
    let empty = terminals_call(&service, 4002, &json!({ "sessionId": "agent-panel" }));
    assert_eq!(empty["terminals"], json!([]), "{empty}");
    let unregistered = terminals_call(&service, 3012, &json!({ "token": token }));
    assert_eq!(unregistered["removed"], json!(true), "{unregistered}");
    service.dispose();
}

/// Policy changes refuse Agent sends with the verbatim message, and a
/// hand-back asks for confirmation when a foreground program (not the
/// shell) would receive the Agent's input.
#[test]
#[expect(
    clippy::too_many_lines,
    reason = "the wire integration scenario exercises policy refusal and foreground hand-back confirmation"
)]
fn panel_policy_change_refuses_and_hand_back_confirms_foreground_program() {
    let policy = Arc::new(TogglePolicy::new(SandboxMode::DangerFullAccess));
    let service = toggle_service(Arc::clone(&policy));
    let cwd = std::env::temp_dir().to_string_lossy().into_owned();
    let _ = terminals_call(
        &service,
        3011,
        &json!({
            "backend-type": "shell",
            "cols": 80,
            "rows": 24,
            "startup-silence-ms": 80,
            "startup-timeout-ms": 5000,
            "prompt-silence-ms": 80,
            "probe-interval-ms": 40,
            "idle-silence-ms": 5000,
            "timeout-ms": 8000,
        }),
    );
    let spawn = terminals_call(
        &service,
        3001,
        &json!({
            "owner": "agent-policy",
            "type": "shell",
            "name": "main",
            "cwd": cwd,
        }),
    );
    let terminal_id = spawn["sessionId"]
        .as_str()
        .expect("terminal session id")
        .to_owned();
    // No foreground program yet: policy change refuses the next send.
    policy.set(SandboxMode::WorkspaceWrite);
    let refused = service
        .serve(
            3002,
            &serde_json::to_vec(&json!({
                "owner": "agent-policy",
                "sessionId": terminal_id,
                "text": "echo hi",
                "submit": true,
            }))
            .expect("encode"),
        )
        .expect_err("a changed policy refuses the send");
    assert!(
        refused.contains("The session sandbox settings changed after this terminal opened"),
        "{refused}"
    );
    policy.set(SandboxMode::DangerFullAccess);
    // Start a foreground program (the send stays unsettled while it
    // runs), then take over through a typed sidebar write.
    let _ = terminals_call(
        &service,
        3002,
        &json!({
            "owner": "agent-policy",
            "sessionId": terminal_id,
            "text": "sleep 5",
            "submit": true,
        }),
    );
    let browser = terminals_call(&service, 4002, &json!({ "sessionId": "agent-policy" }));
    let sidebar_id = browser["terminals"][0]["id"]
        .as_str()
        .expect("sidebar id")
        .to_owned();
    let open = terminals_call(
        &service,
        4006,
        &json!({ "sessionId": "agent-policy", "id": sidebar_id }),
    );
    let stream_id = open["stream"]["streamId"]
        .as_str()
        .expect("attach stream")
        .to_owned();
    let _ = terminals_call(
        &service,
        4007,
        &json!({
            "streamId": stream_id,
            "deposit": { "type": "write", "sequence": 1, "data": "x", "typed": true },
        }),
    );
    let mut cursor = 0_u64;
    let mut taken_over = false;
    for _ in 0..30 {
        let reply = terminals_call(
            &service,
            4007,
            &json!({ "streamId": stream_id, "cursor": cursor }),
        );
        cursor = reply["cursor"].as_u64().unwrap_or(cursor);
        for frame in reply["frames"].as_array().cloned().unwrap_or_default() {
            if frame["type"] == json!("state") && frame["info"]["control"] == json!("user") {
                taken_over = true;
            }
        }
        if taken_over {
            break;
        }
        let _tick = fr_timeout::WaitToken::new().wait_for(std::time::Duration::from_millis(20));
    }
    assert!(taken_over, "typed input takes over");
    // `sleep` owns the foreground: an unconfirmed hand-back asks first.
    let unconfirmed = terminals_call(
        &service,
        4012,
        &json!({ "sessionId": "agent-policy", "id": sidebar_id, "confirmed": false }),
    );
    assert_eq!(
        unconfirmed["outcome"],
        json!("needs-confirmation"),
        "{unconfirmed}"
    );
    let confirmed = terminals_call(
        &service,
        4012,
        &json!({ "sessionId": "agent-policy", "id": sidebar_id, "confirmed": true }),
    );
    assert_eq!(confirmed["outcome"], json!("returned"), "{confirmed}");
    let closed = terminals_call(
        &service,
        3008,
        &json!({
            "owner": "agent-policy",
            "sessionId": terminal_id,
            "reason": "model request",
        }),
    );
    assert_eq!(closed["closed"], json!(true), "{closed}");
    service.dispose();
}

#[test]
fn the_web_jobs_band_mints_feeds_and_answers_kill_values() {
    let service = danger_service();
    // An empty session's rows feed opens at the live watermark and
    // observes no change until a commit lands.
    let opened = terminals_call(&service, 1009, &json!({ "sessionId": "s-web" }));
    let token = opened["token"].as_u64().expect("token");
    let rows = terminals_call(&service, 1010, &json!({ "token": token }));
    assert_eq!(rows["changed"], false, "{rows}");
    // The human kill of an unknown job answers the job/not-found
    // value (the dsh one-story arm).
    let reply = terminals_call(
        &service,
        1013,
        &json!({ "sessionId": "s-web", "jobId": "bash-ghost" }),
    );
    assert_eq!(reply["error"]["code"], "job/not-found", "{reply}");
    // The follow poll of an unknown token refuses (the bookkeeping
    // refusal face).
    let error = service
        .serve(
            1012,
            &serde_json::to_vec(&json!({ "token": 999_999 })).expect("encode"),
        )
        .unwrap_err();
    assert!(error.contains("is not open"), "{error}");
}

#[test]
fn terminals_band_describes_and_refuses_verbatim() {
    let service = danger_service();
    let reply = terminals_call(&service, 3000, &json!({}));
    assert_eq!(reply["service"], "terminals");
    let error = service
        .serve(
            3001,
            &serde_json::to_vec(&json!({ "owner": "a", "type": "shell" })).expect("e"),
        )
        .expect_err("no backend under the baked-off composition");
    assert_eq!(error, "no PTY backend registered for \"shell\"");
    let error = service
        .serve(3999, &serde_json::to_vec(&json!({})).expect("e"))
        .expect_err("unknown method");
    assert_eq!(error, "unknown terminals method 3999");
    service.dispose();
}

#[test]
fn terminals_band_roundtrips_one_real_session() {
    let service = terminal_service();
    let cwd = std::env::temp_dir().to_string_lossy().into_owned();
    let spawn = terminals_call(
        &service,
        3001,
        &json!({ "owner": "agent-1", "type": "shell", "cwd": cwd }),
    );
    let session_id = spawn["sessionId"].as_str().expect("session id").to_owned();
    assert_eq!(spawn["type"], "shell");
    assert_eq!(spawn["status"]["kind"], "running");
    assert!(spawn["motd"].is_string());
    let list = terminals_call(&service, 3009, &json!({ "owner": "agent-1" }));
    assert_eq!(list["sessions"].as_array().map(Vec::len), Some(1));
    // The send slice face: start, wait, incremental read.
    terminals_call(
        &service,
        3002,
        &json!({ "owner": "agent-1", "sessionId": session_id, "text": "echo fr-band-ok\n" }),
    );
    let wait = terminals_call(
        &service,
        3003,
        &json!({ "owner": "agent-1", "sessionId": session_id, "timeout_ms": 4000.0 }),
    );
    assert_eq!(wait["settled"], json!(true));
    assert_eq!(wait["waitReason"], "stdin_read");
    assert_eq!(wait["sessionStatus"]["kind"], "running");
    let read = terminals_call(
        &service,
        3006,
        &json!({ "owner": "agent-1", "sessionId": session_id }),
    );
    assert!(read["totalLines"].as_u64().expect("lines") >= 1);
    // A settled send may expire before its `sendRead`; a subsequent
    // sendStart must mint a fresh handle, not inherit the stale one.
    for text in [
        "printf '__TEST_START__\\n'; export FR_SEND_PERSIST=kept; __test_status=$?; printf '__TEST_END__:%s\\n' \"$__test_status\"\n",
        "printf '__TEST_START__\\n'; printf '%s' \"$FR_SEND_PERSIST\"; __test_status=$?; printf '__TEST_END__:%s\\n' \"$__test_status\"\n",
    ] {
        terminals_call(
            &service,
            3002,
            &json!({ "owner": "agent-1", "sessionId": session_id, "text": text }),
        );
        let waited = terminals_call(
            &service,
            3003,
            &json!({ "owner": "agent-1", "sessionId": session_id, "timeout_ms": 4000.0 }),
        );
        assert_eq!(waited["waitReason"], "stdin_read", "{waited}");
        let _read = terminals_call(
            &service,
            3005,
            &json!({ "owner": "agent-1", "sessionId": session_id }),
        );
    }
    let page = terminals_call(
        &service,
        3006,
        &json!({ "owner": "agent-1", "sessionId": session_id, "count": 100 }),
    );
    assert!(
        page["text"].as_str().unwrap_or_default().contains("kept"),
        "{page}"
    );
    let signal = terminals_call(
        &service,
        3007,
        &json!({ "owner": "agent-1", "sessionId": session_id, "signal": "SIGINT" }),
    );
    assert_eq!(signal["delivered"], true);
    assert!(signal["targetPgid"].as_i64().is_some());
    let kill = terminals_call(
        &service,
        3008,
        &json!({ "owner": "agent-1", "sessionId": session_id, "reason": "test done" }),
    );
    assert_eq!(kill["closed"], true);
    let list = terminals_call(&service, 3009, &json!({ "owner": "agent-1" }));
    assert_eq!(list["sessions"].as_array().map(Vec::len), Some(0));
    service.dispose();
}

#[test]
fn terminals_band_wait_requires_an_active_send() {
    let service = terminal_service();
    let cwd = std::env::temp_dir().to_string_lossy().into_owned();
    let spawn = terminals_call(
        &service,
        3001,
        &json!({ "owner": "agent-1", "type": "shell", "cwd": cwd }),
    );
    let session_id = spawn["sessionId"].as_str().expect("session id").to_owned();
    let error = service
        .serve(
            3003,
            &serde_json::to_vec(&json!({
                "owner": "agent-1",
                "sessionId": session_id,
                "timeout_ms": 50.0,
            }))
            .expect("encode"),
        )
        .expect_err("no active send");
    assert_eq!(
        error,
        format!("PTY session {session_id} has no active send")
    );
    let kill = terminals_call(
        &service,
        3008,
        &json!({ "owner": "agent-1", "sessionId": session_id, "reason": "test done" }),
    );
    assert_eq!(kill["closed"], true);
    service.dispose();
}

#[test]
fn terminals_band_background_send_registers_a_pty_send_job() {
    let service = terminal_service();
    let cwd = std::env::temp_dir().to_string_lossy().into_owned();
    let spawn = terminals_call(
        &service,
        3001,
        &json!({ "owner": "agent-1", "type": "shell", "cwd": cwd }),
    );
    let session_id = spawn["sessionId"].as_str().expect("session id").to_owned();
    let started = terminals_call(
        &service,
        3010,
        &json!({
            "owner": "agent-1",
            "sessionId": session_id,
            "text": "echo fr-bg",
            "label": format!("{session_id}: echo fr-bg"),
            "callId": "call-1",
            "outputLimitBytes": 262_144.0,
        }),
    );
    let job_id = started["jobId"].as_str().expect("job id").to_owned();
    let mut view: Value = serde_json::from_slice(
        &service
            .serve(
                1002,
                &serde_json::to_vec(&json!({ "id": job_id, "caller": "agent-1" })).expect("encode"),
            )
            .expect("jobs call"),
    )
    .expect("decode");
    let mut waited = 0;
    while view["status"] == "running" && waited < 300 {
        std::thread::sleep(std::time::Duration::from_millis(50));
        waited += 1;
        view = serde_json::from_slice(
            &service
                .serve(
                    1002,
                    &serde_json::to_vec(&json!({ "id": job_id, "caller": "agent-1" }))
                        .expect("encode"),
                )
                .expect("jobs call"),
        )
        .expect("decode");
    }
    assert_eq!(view["kind"], "pty-send");
    assert_eq!(view["status"], "completed");
    assert_eq!(view["detail"], "wait: stdin_read");
    let kill = terminals_call(
        &service,
        3008,
        &json!({ "owner": "agent-1", "sessionId": session_id, "reason": "test done" }),
    );
    assert_eq!(kill["closed"], true);
    service.dispose();
}

/// The external-producer jobs band (1014-1017): register an owned job
/// with a cancel endpoint, append/progress while live, kill, then
/// settle and read the terminal facts and result.
#[test]
#[expect(
    clippy::too_many_lines,
    reason = "the test walks register/append/progress/kill/settle/read as one wire exchange"
)]
fn external_producer_jobs_band_roundtrips() {
    let service = danger_service();
    let registered: Value = serde_json::from_slice(
        &service
            .serve(
                1014,
                &serde_json::to_vec(&json!({
                    "kind": "workflow",
                    "label": "audit",
                    "owner": "s1",
                    "toolCall": { "callId": "call-1", "rootCallId": "call-1" },
                    "cancel": {
                        "service": "workflowEngine",
                        "method": 3,
                        "payload": { "runId": "run-1" },
                    },
                }))
                .expect("encode"),
            )
            .expect("register"),
    )
    .expect("decode");
    let job_id = registered["jobId"].as_str().expect("job id").to_owned();
    assert!(job_id.starts_with("workflow-"));
    for payload in [
        json!({ "jobId": job_id, "text": "line\n", "channel": "log" }),
        json!({ "jobId": job_id, "text": "out\n" }),
    ] {
        let _: Value = serde_json::from_slice(
            &service
                .serve(1015, &serde_json::to_vec(&payload).expect("encode"))
                .expect("append"),
        )
        .expect("decode");
    }
    let _: Value = serde_json::from_slice(
        &service
            .serve(
                1016,
                &serde_json::to_vec(&json!({ "jobId": job_id, "line": "Scan" })).expect("encode"),
            )
            .expect("progress"),
    )
    .expect("decode");
    let live: Value = serde_json::from_slice(
        &service
            .serve(
                1002,
                &serde_json::to_vec(&json!({ "id": job_id, "caller": "s1" })).expect("encode"),
            )
            .expect("get"),
    )
    .expect("decode");
    assert_eq!(live["status"], "running");
    assert_eq!(live["progress"], "Scan");
    let kill: Value = serde_json::from_slice(
        &service
            .serve(
                1005,
                &serde_json::to_vec(&json!({ "id": job_id, "caller": "s1" })).expect("encode"),
            )
            .expect("kill"),
    )
    .expect("decode");
    assert_eq!(kill["result"], "requested");
    let _: Value = serde_json::from_slice(
        &service
            .serve(
                1017,
                &serde_json::to_vec(&json!({
                    "jobId": job_id,
                    "outcome": {
                        "status": "completed",
                        "detail": "2 agents",
                        "result": "rendered value",
                    },
                }))
                .expect("encode"),
            )
            .expect("settle"),
    )
    .expect("decode");
    let read: Value = serde_json::from_slice(
        &service
            .serve(
                1003,
                &serde_json::to_vec(&json!({ "id": job_id, "caller": "s1" })).expect("encode"),
            )
            .expect("read"),
    )
    .expect("decode");
    assert_eq!(read["job"]["status"], "completed");
    assert_eq!(read["job"]["detail"], "2 agents");
    assert_eq!(read["result"], "rendered value");
    assert!(
        read["chunks"]
            .as_array()
            .expect("chunks")
            .iter()
            .filter_map(|chunk| chunk["channel"].as_str())
            .any(|channel| channel == "log")
    );
    let text: String = read["chunks"]
        .as_array()
        .expect("chunks")
        .iter()
        .filter_map(|chunk| chunk["text"].as_str())
        .collect();
    assert!(text.contains("line\n") && text.contains("out\n"));
    service.dispose();
}
