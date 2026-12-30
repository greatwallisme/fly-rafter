use super::*;
use std::sync::Mutex;

/// The scripted job state one fake registry serves.
#[derive(Debug, Default, Clone)]
struct ScriptJob {
    wait_status: &'static str,
    wait_detail: Option<String>,
    read_chunks: Value,
    read_lossy: bool,
    spill_paths: Vec<String>,
    result: Option<Value>,
    result_error: Option<String>,
}

/// The scripted seams: one policy value, one approval outcome word,
/// one job script, and recorded calls.
struct ScriptSeams {
    policy: Option<Value>,
    approval_word: String,
    job: Mutex<ScriptJob>,
    started: Mutex<Vec<(String, String)>>,
    kills: Mutex<Vec<(String, Option<String>)>>,
    removed: Mutex<Vec<String>>,
    subjects: Mutex<Vec<Option<String>>>,
    existing_dir: &'static str,
    /// The wait-call count at which the scripted job flips to its
    /// killed-abort view (the watcher's kill landing between
    /// slices).
    flip_after: Option<usize>,
    wait_calls: std::sync::atomic::AtomicUsize,
}

impl std::fmt::Debug for ScriptSeams {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ScriptSeams").finish_non_exhaustive()
    }
}

impl ScriptSeams {
    fn settled(result: Value) -> Self {
        Self {
            policy: Some(json!({ "mode": "workspace-write", "workspace_root": "/ws" })),
            approval_word: "allowed-once".to_owned(),
            job: Mutex::new(ScriptJob {
                wait_status: "completed",
                wait_detail: Some("exit code: 0".to_owned()),
                read_chunks: Value::Array(Vec::new()),
                read_lossy: false,
                spill_paths: Vec::new(),
                result: Some(result),
                result_error: None,
            }),
            started: Mutex::new(Vec::new()),
            kills: Mutex::new(Vec::new()),
            removed: Mutex::new(Vec::new()),
            subjects: Mutex::new(Vec::new()),
            existing_dir: "/ws",
            flip_after: None,
            wait_calls: std::sync::atomic::AtomicUsize::new(0),
        }
    }

    fn timed_out_running() -> Self {
        Self {
            policy: Some(json!({ "mode": "workspace-write", "workspace_root": "/ws" })),
            approval_word: "allowed-once".to_owned(),
            job: Mutex::new(ScriptJob {
                wait_status: "running",
                wait_detail: None,
                read_chunks: json!([
                    { "at": 0, "text": "partial ", "channel": "stdout" },
                    { "at": 8, "text": "boom\n", "channel": "stderr" },
                ]),
                read_lossy: true,
                spill_paths: vec!["/spill/out".to_owned()],
                result: None,
                result_error: Some("job bash-x has not settled".to_owned()),
            }),
            started: Mutex::new(Vec::new()),
            kills: Mutex::new(Vec::new()),
            removed: Mutex::new(Vec::new()),
            subjects: Mutex::new(Vec::new()),
            existing_dir: "/ws",
            flip_after: None,
            wait_calls: std::sync::atomic::AtomicUsize::new(0),
        }
    }

    fn preparation_timeout() -> Self {
        let mut seams = Self::timed_out_running();
        seams.job = Mutex::new(ScriptJob {
            wait_status: "running",
            wait_detail: None,
            read_chunks: Value::Array(Vec::new()),
            read_lossy: false,
            spill_paths: Vec::new(),
            result: None,
            result_error: Some("job bash-x process did not start".to_owned()),
        });
        seams
    }

    fn externally_killed() -> Self {
        Self {
            policy: Some(json!({ "mode": "workspace-write", "workspace_root": "/ws" })),
            approval_word: "allowed-once".to_owned(),
            job: Mutex::new(ScriptJob {
                wait_status: "killed",
                wait_detail: Some("signal: SIGTERM; the human stopped it".to_owned()),
                read_chunks: Value::Array(Vec::new()),
                read_lossy: false,
                spill_paths: Vec::new(),
                result: Some(json!({
                    "exitCode": null, "signal": "SIGTERM", "timedOut": false,
                    "aborted": true, "timeoutMs": 50.0,
                    "stdout": { "text": "", "truncated": false },
                    "stderr": { "text": "", "truncated": false },
                })),
                result_error: None,
            }),
            started: Mutex::new(Vec::new()),
            kills: Mutex::new(Vec::new()),
            removed: Mutex::new(Vec::new()),
            subjects: Mutex::new(Vec::new()),
            existing_dir: "/ws",
            flip_after: None,
            wait_calls: std::sync::atomic::AtomicUsize::new(0),
        }
    }
}

impl crate::tools::PolicySeam for ScriptSeams {
    fn resolve_policy(&self, _session: Option<&str>) -> Result<Option<Value>, String> {
        Ok(self.policy.clone())
    }
}

impl ApprovalSeam for ScriptSeams {
    fn request(&self, _ask: &fr_sandbox::escalation::EscalationAsk) -> Result<String, String> {
        Ok(self.approval_word.clone())
    }

    fn request_with_subject(
        &self,
        _ask: &fr_sandbox::escalation::EscalationAsk,
        subject: Option<&str>,
    ) -> Result<String, String> {
        self.subjects
            .lock()
            .expect("subjects")
            .push(subject.map(str::to_owned));
        Ok(self.approval_word.clone())
    }
}

impl Seams for ScriptSeams {
    fn terminals(&self) -> Option<&dyn crate::tools::TerminalSeams> {
        None
    }
    fn attachments(&self) -> Option<&dyn crate::tools::AttachmentSeam> {
        None
    }

    fn llm(&self) -> Option<&dyn crate::tools::LlmSeam> {
        None
    }

    fn route_header(&self) -> Option<&dyn crate::tools::RouteHeaderSeam> {
        None
    }

    fn policy(&self) -> &dyn crate::tools::PolicySeam {
        self
    }

    fn approval(&self) -> &dyn ApprovalSeam {
        self
    }

    fn shell_resolve(&self, _shell: &str, request: &Value) -> Result<Value, String> {
        Ok(json!({
            "spec": {
                "command": request["command"],
                "workdir": self.existing_dir,
                "timeout_ms": 50.0,
                "on_expiry": "none",
                "stdout_max_bytes": 64000.0,
            }
        }))
    }

    fn shell_start(
        &self,
        shell: &str,
        _spec: &Value,
        command: &str,
        _owner: Option<&str>,
        call_id: &str,
        _root_call_id: &str,
        _escalation_modes: &[&str],
    ) -> Result<(String, String), String> {
        self.started
            .lock()
            .expect("started")
            .push((format!("{shell}:{command}"), call_id.to_owned()));
        Ok(("bash-1".to_owned(), self.existing_dir.to_owned()))
    }

    fn shell_result(&self, _job_id: &str) -> Result<Value, String> {
        let job = self.job.lock().expect("job");
        if let Some(error) = &job.result_error {
            return Err(error.clone());
        }
        job.result
            .clone()
            .ok_or_else(|| "job bash-x has not settled".to_owned())
    }

    fn jobs_wait(
        &self,
        _id: &str,
        _timeout_ms: f64,
        _caller: Option<&str>,
    ) -> Result<Value, String> {
        let calls = self
            .wait_calls
            .fetch_add(1, std::sync::atomic::Ordering::SeqCst)
            + 1;
        let mut job = self.job.lock().expect("job").clone();
        if job.wait_status == "running"
            && self.flip_after.is_some_and(|threshold| calls >= threshold)
        {
            // The watcher's kill landed between slices.
            job.wait_status = "killed";
            job.wait_detail = Some("signal: SIGTERM; tool call aborted".to_owned());
        }
        Ok(json!({
            "id": "bash-1",
            "status": job.wait_status,
            "detail": job.wait_detail,
            "output": { "total": 0, "earliest": 0 },
        }))
    }

    fn jobs_list(&self, _caller: Option<&str>) -> Result<Value, String> {
        Ok(json!([]))
    }

    fn jobs_get(&self, _id: &str, _caller: Option<&str>) -> Result<Value, String> {
        Err("unknown job".to_owned())
    }

    fn jobs_read(&self, _id: &str, _caller: Option<&str>) -> Result<Value, String> {
        let job = self.job.lock().expect("job");
        Ok(json!({
            "chunks": job.read_chunks,
            "lossy": job.read_lossy,
            "job": {
                "id": "bash-1",
                "output": { "total": 0, "earliest": 0, "spillPaths": job.spill_paths },
            },
        }))
    }

    fn jobs_kill(
        &self,
        id: &str,
        _caller: Option<&str>,
        reason: Option<&str>,
    ) -> Result<String, String> {
        self.kills
            .lock()
            .expect("kills")
            .push((id.to_owned(), reason.map(str::to_owned)));
        Ok("requested".to_owned())
    }

    fn jobs_remove(&self, id: &str, _caller: Option<&str>) -> Result<(), String> {
        self.removed.lock().expect("removed").push(id.to_owned());
        Ok(())
    }

    fn working_directory_ensure(&self, _agent: &str) -> Result<String, String> {
        Ok(self.existing_dir.to_owned())
    }

    fn working_directory_set(&self, _agent: &str, _path: &str) -> Result<String, String> {
        Ok(self.existing_dir.to_owned())
    }

    fn subprocess_spawn(&self, _spec: &Value) -> Result<String, String> {
        Err("unused".to_owned())
    }

    fn subprocess_read(&self, _handle: &str, _stream: &str, _from: u64) -> Result<Value, String> {
        Err("unused".to_owned())
    }

    fn subprocess_wait(&self, _handle: &str, _timeout_ms: f64) -> Result<Value, String> {
        Err("unused".to_owned())
    }

    fn subprocess_dispose(&self, _handle: &str) -> Result<(), String> {
        Err("unused".to_owned())
    }

    fn subprocess_resolve_executable(&self, _command: &str) -> Result<String, String> {
        Err("unused".to_owned())
    }

    fn spill_store_save_text(&self, _save: &Value) -> Result<Option<Value>, String> {
        Err("unused".to_owned())
    }

    fn shell_env_collect(&self, agent: Option<&str>) -> Result<FrozenEnv, String> {
        let registry = ShellEnvRegistry::new(Some("/h")).expect("home");
        registry.collect(&Execution {
            agent: agent.map(str::to_owned),
        })
    }
}

fn arguments() -> Value {
    json!({
        "command": "echo hi",
        "description": "Print hi",
        "timeoutMs": 50,
    })
}

fn registry() -> ShellEnvRegistry {
    ShellEnvRegistry::new(Some("/h")).expect("home")
}

/// The settled foreground round trip: canonical foreground value
/// with the bash kind first, one job registered and removed, and
/// the cwd carried from the resolved spec.
#[test]
fn foreground_settles_canonically_and_removes_the_job() {
    let seams = ScriptSeams::settled(json!({
        "exitCode": 0, "signal": null, "timedOut": false, "aborted": false,
        "timeoutMs": 50.0,
        "stdout": { "text": "hi\n", "truncated": false },
        "stderr": { "text": "", "truncated": false },
    }));
    let value = execute(
        ShellVariant::Bash,
        &seams,
        &registry(),
        &arguments(),
        "c1",
        "c1",
        Some("s1"),
        true,
    )
    .expect("execute");
    assert_eq!(value["kind"], "foreground");
    assert_eq!(value["cwd"], "/ws");
    assert_eq!(value["exitCode"], 0);
    assert_eq!(
        seams.removed.lock().expect("removed").as_slice(),
        ["bash-1"]
    );
    assert_eq!(seams.started.lock().expect("started").len(), 1);
}

/// The timeout promotion hands off the consumed read: loss notice,
/// spill path, the delta with the stderr section, and the job id.
#[test]
fn timeout_promotes_with_the_consumed_read() {
    let seams = ScriptSeams::timed_out_running();
    let value = execute(
        ShellVariant::Bash,
        &seams,
        &registry(),
        &arguments(),
        "c1",
        "c1",
        Some("s1"),
        true,
    )
    .expect("execute");
    assert_eq!(value["kind"], "promoted");
    assert_eq!(value["jobId"], "bash-1");
    assert_eq!(
        value["output"],
        "partial \n[stderr]\nboom\n[some output was dropped from memory; full output: /spill/out]"
    );
    assert!(seams.removed.lock().expect("removed").is_empty());
}

/// The preparation timeout stops the job and returns the settled
/// empty shape.
#[test]
fn preparation_timeout_stops_and_returns_the_empty_shape() {
    let seams = ScriptSeams::preparation_timeout();
    let value = execute(
        ShellVariant::Bash,
        &seams,
        &registry(),
        &arguments(),
        "c1",
        "c1",
        Some("s1"),
        true,
    )
    .expect("execute");
    assert_eq!(value["timedOut"], true);
    assert_eq!(value["exitCode"], Value::Null);
    assert_eq!(value["stdout"]["text"], "");
    assert_eq!(
        seams.kills.lock().expect("kills").as_slice(),
        [(
            "bash-1".to_owned(),
            Some("timed out during preparation".to_owned())
        )]
    );
    assert_eq!(seams.removed.lock().expect("removed").len(), 1);
}

/// An external kill merges the recorded reason behind the canonical
/// facts; a caller-abort kill maps to the structured abort.
#[test]
fn external_kill_merges_stopped_and_abort_maps_to_the_error() {
    let seams = ScriptSeams::externally_killed();
    let value = execute(
        ShellVariant::Bash,
        &seams,
        &registry(),
        &arguments(),
        "c1",
        "c1",
        Some("s1"),
        true,
    )
    .expect("execute");
    assert_eq!(value["stopped"], "the human stopped it");
    assert_eq!(value["signal"], "SIGTERM");

    let mut killed = ScriptSeams::externally_killed();
    let mut job = killed.job.lock().expect("job").clone();
    job.wait_detail = Some("signal: SIGTERM; tool call aborted".to_owned());
    killed.job = Mutex::new(job);
    let error = execute(
        ShellVariant::Bash,
        &killed,
        &registry(),
        &arguments(),
        "c1",
        "c1",
        Some("s1"),
        true,
    )
    .expect_err("aborted");
    assert_eq!(error.code.as_deref(), Some(TOOL_ABORTED));
    assert_eq!(error.name, "AbortError");
    assert_eq!(error.message, "tool call aborted");
}

/// The watcher's kill landing between slices surfaces as the
/// structured abort: running slices until the scripted kill flips
/// the job, then the settled killed view maps to the abort error and
/// the record leaves the registry (the sliced-wait carrier chain).
#[test]
fn sliced_wait_maps_the_landing_abort_kill_to_the_abort_error() {
    let mut seams = ScriptSeams::timed_out_running();
    seams.flip_after = Some(3);
    let error = execute(
        ShellVariant::Bash,
        &seams,
        &registry(),
        &arguments(),
        "c1",
        "c1",
        Some("s1"),
        true,
    )
    .expect_err("aborted");
    assert_eq!(error.code.as_deref(), Some(TOOL_ABORTED));
    assert!(
        seams.wait_calls.load(std::sync::atomic::Ordering::SeqCst) > 1,
        "the wait sliced across several calls"
    );
    assert_eq!(
        seams.removed.lock().expect("removed").as_slice(),
        ["bash-1"],
        "the abort arm removes the record"
    );
}

/// The background arm resolves without a deadline and returns the
/// handle at once; the escalation pair rides the approval seam and
/// lands in the merged policy mode.
#[test]
fn background_returns_the_handle_and_escalation_approves() {
    let seams = ScriptSeams::settled(json!({
        "exitCode": 0, "signal": null, "timedOut": false, "aborted": false,
        "timeoutMs": 50.0,
        "stdout": { "text": "", "truncated": false },
        "stderr": { "text": "", "truncated": false },
    }));
    let args = json!({
        "command": "make",
        "description": "Build",
        "run_in_background": true,
        "sandbox_permissions": "danger-full-access",
        "justification": "the build needs the network",
    });
    let value = execute(
        ShellVariant::Bash,
        &seams,
        &registry(),
        &args,
        "c9",
        "c9",
        Some("s1"),
        true,
    )
    .expect("execute");
    assert_eq!(
        value,
        json!({ "kind": "background", "jobId": "bash-1", "cwd": "/ws" })
    );
    let (started, call) = &seams.started.lock().expect("started")[0];
    assert!(started.starts_with("bash:make"), "got {started}");
    assert_eq!(call, "c9");
    assert_eq!(
        seams.subjects.lock().expect("subjects").clone(),
        vec![Some("make".to_owned())],
        "the escalation ask carries the evaluated command as its subject"
    );
}

/// The value validation refusals ride the dsh texts verbatim.
#[test]
fn validation_refusals_pin_the_texts() {
    let seams = ScriptSeams::settled(Value::Null);
    let empty = json!({ "command": "  ", "description": "ok" });
    assert_eq!(
        execute(
            ShellVariant::Bash,
            &seams,
            &registry(),
            &empty,
            "c",
            "c",
            None,
            true
        )
        .expect_err("refused")
        .message,
        "invalid arguments: invalid command: expected a non-empty string"
    );
    let bad_timeout = json!({ "command": "x", "description": "ok", "timeoutMs": 0 });
    assert_eq!(
        execute(
            ShellVariant::Bash,
            &seams,
            &registry(),
            &bad_timeout,
            "c",
            "c",
            None,
            true
        )
        .expect_err("refused")
        .message,
        "invalid arguments: invalid timeoutMs: expected a positive number, got 0"
    );
    let orphan =
        json!({ "command": "x", "description": "ok", "sandbox_permissions": "danger-full-access" });
    assert_eq!(
        execute(
            ShellVariant::Bash,
            &seams,
            &registry(),
            &orphan,
            "c",
            "c",
            Some("s1"),
            true
        )
        .expect_err("refused")
        .message,
        "invalid escalation: sandbox_permissions requires a justification"
    );
}

/// Unadvertised escalation fields without a sandboxing executor and a
/// disabled background request are typed argument errors (dsh
/// `rejectUnadvertisedArgs`).
#[test]
fn unadvertised_escalation_and_disabled_background_are_invalid_args() {
    let mut seams = ScriptSeams::settled(Value::Null);
    seams.policy = None;
    let escalation = json!({
        "command": "x",
        "description": "ok",
        "sandbox_permissions": "danger-full-access",
        "justification": "need it",
    });
    let error = execute(
        ShellVariant::Bash,
        &seams,
        &registry(),
        &escalation,
        "c",
        "c",
        Some("s1"),
        true,
    )
    .expect_err("no sandboxing executor");
    assert_eq!(error.code.as_deref(), Some("INVALID_ARGS"));
    assert_eq!(error.name, "ToolArgsError");
    assert_eq!(
        error.message,
        "invalid arguments: sandbox_permissions and justification are not available in \
this composition (no sandboxing executor to escalate)"
    );
    // A lone justification is rejected the same way before pairing.
    let lone = json!({ "command": "x", "description": "ok", "justification": "need it" });
    let error = execute(
        ShellVariant::Bash,
        &seams,
        &registry(),
        &lone,
        "c",
        "c",
        Some("s1"),
        true,
    )
    .expect_err("no sandboxing executor");
    assert_eq!(error.code.as_deref(), Some("INVALID_ARGS"));

    let seams = ScriptSeams::settled(Value::Null);
    let background = json!({
        "command": "x",
        "description": "ok",
        "run_in_background": true,
    });
    let error = execute(
        ShellVariant::Bash,
        &seams,
        &registry(),
        &background,
        "c",
        "c",
        Some("s1"),
        false,
    )
    .expect_err("background disabled");
    assert_eq!(error.code.as_deref(), Some("INVALID_ARGS"));
    assert_eq!(error.name, "ToolArgsError");
    assert_eq!(
        error.message,
        "invalid arguments: run_in_background is disabled for this deployment \
(enableRunInBackground: false)"
    );
}

/// The twin presentations: the pending call cards and the completed
/// result cards.
#[test]
fn presentations_pin_the_card_shapes() {
    let foreground_args = json!({ "command": "ls", "description": "List", "workdir": "/w" });
    assert_eq!(
        present_call(&foreground_args),
        json!({ "card": "terminal", "title": "ls", "description": "List", "cwd": "/w" })
    );
    let background_args =
        json!({ "command": "make", "description": "Build", "run_in_background": true });
    assert_eq!(
        present_call(&background_args),
        json!({
            "card": "generic",
            "title": "make",
            "kind": "execute",
            "rawInput": "make",
            "content": [{ "type": "text", "text": "Build" }],
        })
    );

    let done = json!({
        "isError": false,
        "content": [{ "type": "text", "text": "out\n[exit code: 3]" }],
    });
    assert_eq!(
        present_result(&foreground_args, &done),
        Some(json!({ "card": "terminal", "output": "out", "exitCode": 3 }))
    );
    let clean = json!({
        "isError": false,
        "content": [{ "type": "text", "text": "out\n" }],
    });
    assert_eq!(
        present_result(&foreground_args, &clean),
        Some(json!({ "card": "terminal", "output": "out\n" }))
    );
    let signal_done = json!({
        "isError": false,
        "content": [{ "type": "text", "text": "\n[killed by signal: SIGTERM]" }],
    });
    assert_eq!(
        present_result(&foreground_args, &signal_done),
        Some(json!({ "card": "terminal", "output": "", "signal": "SIGTERM" }))
    );
    let background_done = json!({
        "isError": false,
        "content": [{ "type": "text", "text": "started background job bash-1" }],
    });
    assert_eq!(
        present_result(&background_args, &background_done),
        Some(json!({
            "card": "generic",
            "content": [{ "type": "text", "text": "```console\nstarted background job bash-1\n```" }],
        }))
    );
    let promoted_done = json!({
        "isError": false,
        "value": { "kind": "promoted" },
        "content": [{ "type": "text", "text": "body" }],
    });
    assert_eq!(
        present_result(&foreground_args, &promoted_done).and_then(|view| view.get("card").cloned()),
        Some(json!("generic"))
    );
    // A multi-block result declines the projection.
    let multi = json!({
        "isError": false,
        "content": [
            { "type": "text", "text": "a" },
            { "type": "text", "text": "b" },
        ],
    });
    assert_eq!(present_result(&foreground_args, &multi), None);
}
