use super::tool::*;
use crate::calls::PtcCalls;
use crate::config::PtcConfig;
use crate::escalation::{self};
use crate::kernels::InMemoryExecution;
use crate::lane::Mode;
use crate::runtime::{ExecSeams, PolicyRequest, RunOutcome};
use crate::testutil::{ChildDouble, ScriptedExit, ScriptedReader, ScriptedSeams};
use serde_json::{Value, json};
use std::sync::{Arc, Mutex};

/// The scripted host face: canned replies plus the recorded calls.
#[derive(Debug, Default)]
struct FakeHost {
    policy: Mutex<Option<PolicyRequest>>,
    tools: Mutex<Vec<Value>>,
    prepared: Mutex<Vec<Value>>,
    appended: Mutex<Vec<(String, Value)>>,
}

impl BridgeHost for FakeHost {
    fn prepare(&self, call: &Value) -> Result<Value, String> {
        self.prepared
            .lock()
            .expect("prepared lock")
            .push(call.clone());
        Ok(
            json!({ "kind": "final-result", "exec": { "token": 1 }, "result": {
                "kind": "success", "value": "ok", "content": [], "additionalContexts": [],
            } }),
        )
    }
    fn dispatch_wait(&self, _token: u64) -> Result<Value, String> {
        Err("unused".to_owned())
    }
    fn finalize(&self, _token: u64, result: &Value) -> Result<Value, String> {
        Ok(result.clone())
    }
    fn finish(&self, _token: u64, result: &Value) -> Result<Value, String> {
        Ok(result.clone())
    }
    fn execution_mode(
        &self,
        _agent: Option<&str>,
        _name: &str,
        _arguments: &Value,
        _tool_step: Option<u64>,
    ) -> Mode {
        Mode::Exclusive
    }
    fn cancel(&self, _token: u64) {}
    fn abort_state(&self, _token: u64) -> Result<bool, String> {
        Ok(false)
    }
    fn append_event(&self, session_id: &str, event_type: &str, data: Value) -> Result<(), String> {
        self.appended
            .lock()
            .expect("appended lock")
            .push((format!("{session_id}/{event_type}"), data));
        Ok(())
    }
    fn shape_dispatch_log(&self, _dispatch: &Value) -> Result<Vec<Value>, String> {
        Ok(Vec::new())
    }
    fn defer_contexts(
        &self,
        _token: u64,
        _contexts: Vec<Value>,
        _concludes_turn: bool,
    ) -> Result<(), String> {
        Ok(())
    }
    fn resolve_policy(&self, session: Option<&str>) -> Result<PolicyRequest, String> {
        Ok(self
            .policy
            .lock()
            .expect("policy lock")
            .clone()
            .map_or_else(
                || PolicyRequest {
                    mode: "workspace-write".to_owned(),
                    workspace_root: "/ws".to_owned(),
                    session_id: session.map(str::to_owned),
                },
                |policy| PolicyRequest {
                    session_id: session.map(str::to_owned).or(policy.session_id),
                    ..policy
                },
            ))
    }
    fn working_directory(
        &self,
        _agent: Option<&str>,
    ) -> Result<Option<std::path::PathBuf>, String> {
        Ok(Some(std::path::PathBuf::from("/ws")))
    }
    fn ask_approval(
        &self,
        _ask: &escalation::ApprovalAsk,
    ) -> Result<escalation::EscalationOutcome, String> {
        Ok(escalation::EscalationOutcome::Unavailable)
    }
    fn agent_live(&self, _agent: &str) -> Result<bool, String> {
        Ok(true)
    }
    fn list_tools(
        &self,
        _agent: Option<&str>,
        _tool_step: Option<u64>,
    ) -> Result<Vec<Value>, String> {
        Ok(self.tools.lock().expect("tools lock").clone())
    }
    fn image_path(&self, reference: &Value) -> Result<String, String> {
        Ok(format!(
            "/images/{}",
            reference
                .get("attachmentId")
                .and_then(Value::as_str)
                .unwrap_or("unknown")
        ))
    }
}

/// One scripted child plus the seams and host over it.
fn rig() -> (ChildDouble, Arc<ScriptedSeams>, Arc<FakeHost>, Bridge) {
    let (child, halves) = ChildDouble::new(
        ScriptedReader::eof(),
        ScriptedReader::eof(),
        ScriptedExit::on_terminate(Some(0)),
    );
    let seams = ScriptedSeams::with_child(halves);
    let concrete: Arc<ScriptedSeams> = Arc::clone(&seams);
    let dyn_seams: Arc<dyn ExecSeams> = concrete;
    let host = Arc::new(FakeHost::default());
    let bridge = Bridge::new(
        PtcConfig::default(),
        dyn_seams,
        Arc::new(InMemoryExecution::new(
            PtcConfig::default(),
            Arc::new(LocalSeamsStub),
            Arc::new(crate::kernels::PolicyWatch::new()),
        )),
        Arc::new(PtcCalls::new()),
        Arc::clone(&host) as Arc<dyn BridgeHost>,
        10,
    );
    (child, seams, host, bridge)
}

/// The in-memory table's seams never spawn in these tests.
struct LocalSeamsStub;
impl ExecSeams for LocalSeamsStub {
    fn resolve_executable(
        &self,
        name: &str,
    ) -> Result<std::path::PathBuf, crate::runtime::ResolveExecutableError> {
        Err(crate::runtime::ResolveExecutableError::NotFound(
            name.to_owned(),
        ))
    }
    fn spawn(
        &self,
        _request: &crate::runtime::SpawnRequest,
    ) -> Result<crate::runtime::SpawnedChild, std::io::Error> {
        Err(std::io::Error::from(std::io::ErrorKind::NotFound))
    }
    fn confine(
        &self,
        _argv: Vec<String>,
        _policy: &PolicyRequest,
    ) -> Result<crate::runtime::ConfinedArgv, crate::runtime::ConfineError> {
        Err(crate::runtime::ConfineError::Other("unused".to_owned()))
    }
    fn classify_runner_failure(
        &self,
        _exit_code: Option<i32>,
        _stderr_tail: &str,
        _rules: &[crate::runtime::RunnerFailureRule],
    ) -> Option<String> {
        None
    }
    fn is_spawn_failure(
        &self,
        _error: &std::io::Error,
        _runner: Option<&str>,
        _workdir: &std::path::Path,
    ) -> bool {
        false
    }
}

fn exec_frame(code: &str, description: &str) -> Value {
    json!({
        "call": {
            "token": 7,
            "callId": "call-1",
            "rootCallId": "root-1",
            "name": "run_code",
            "arguments": { "code": code, "description": description },
        }
    })
}

#[test]
fn registration_carries_the_verbatim_definition() {
    let registration = tool_registration(&PtcConfig::default());
    assert_eq!(registration["name"], json!("run_code"));
    let description = registration["description"].as_str().unwrap_or_default();
    assert!(
        description.starts_with("Execute a TypeScript program against the available tools."),
        "the TS function-body flavor: {description}"
    );
    assert!(
        description.contains("Each program starts in the Session's current directory."),
        "the directory sentence: {description}"
    );
    assert!(
        description.contains("A sandbox escalation approves this complete program"),
        "the guidance: {description}"
    );
    assert!(
        description.contains("TypeScript REPL statements"),
        "the scoped-REPL instructions join the description: {description}"
    );
    let parameters = &registration["parameters"];
    assert_eq!(
        parameters["required"],
        json!(["code", "description"]),
        "the two required arguments"
    );
    // Every parameter row pins against the dsh catalog entry
    // (docs/tool-catalog.md `run_code`): type, model-facing
    // description text, and the escalation enum (the bt contract's
    // 形状/约束 scenario pairs).
    let properties = &parameters["properties"];
    assert_eq!(
        properties["code"],
        json!({
            "type": "string",
            "description": "The TypeScript program to execute, following this tool's execution instructions.",
        })
    );
    assert_eq!(
        properties["description"],
        json!({
            "type": "string",
            "description": "Clear, concise description of what this program does in active voice, 5-10 words (shown in the UI). Examples: \"Count TODO markers across packages\"; \"Read failing test and its fixture\"; \"Rename config key in every cordis.yml\".",
        })
    );
    assert_eq!(properties["timeoutMs"]["type"], json!("number"));
    assert_eq!(
        properties["sandbox_permissions"],
        json!({
            "type": "string",
            "enum": ["workspace-write", "danger-full-access"],
            "description": "Wider sandbox mode for this complete program execution; requires justification and approval.",
        })
    );
    assert_eq!(
        properties["justification"],
        json!({
            "type": "string",
            "description": "Reason this complete program needs wider access, shown to the user for approval. Use the language of the user’s current request.",
        })
    );
    for optional in ["timeoutMs", "sandbox_permissions", "justification"] {
        assert!(
            !parameters["required"]
                .as_array()
                .is_some_and(|required| required.iter().any(|name| name == optional)),
            "{optional} stays optional"
        );
    }
    assert_eq!(
        parameters["properties"]["timeoutMs"]["description"],
        json!(
            "Positive elapsed-time budget in milliseconds, including nested tool and approval waits. Default 120000; capped at 600000. Zero does not disable the deadline."
        )
    );
    assert_eq!(
        registration["output"]["schema"]["properties"]["sandbox"]["properties"]["mode"]["enum"],
        json!(["read-only", "workspace-write", "danger-full-access"])
    );
    assert_eq!(
        registration["execute"],
        json!({ "service": "ptc", "method": 1 })
    );
    assert_eq!(
        registration["output"]["render"],
        json!({ "service": "ptc", "method": 2 })
    );
    assert_eq!(
        registration["presentCall"],
        json!({ "service": "ptc", "method": 3 })
    );

    // The scoped-REPL instructions always join the description.
    assert!(
        registration["description"]
            .as_str()
            .unwrap_or_default()
            .contains("TypeScript REPL statements"),
        "the scoped-REPL guidance joins the description"
    );
}

#[test]
fn render_covers_the_value_and_notice_arms() {
    // Text logs concatenate without separators.
    let blocks = render_result(&json!({
        "logs": ["line1", "line2"],
        "sandbox": { "mode": "workspace-write", "denied": false },
    }));
    assert_eq!(
        blocks,
        vec![json!({ "type": "text", "text": "line1line2" })]
    );

    // Truncation appends the recovery notice.
    let blocks = render_result(&json!({
        "logs": ["kept"],
        "outputTruncated": true,
        "sandbox": { "mode": "workspace-write", "denied": false },
    }));
    let text = blocks[0]["text"].as_str().unwrap_or_default();
    assert!(text.starts_with("kept\n"));
    assert!(text.contains("Program completed. Output was truncated"));

    // Partial enforcement and denial notices append; the denied arm
    // carries the escalation guidance.
    let blocks = render_result(&json!({
        "logs": ["x"],
        "sandbox": { "mode": "workspace-write", "denied": true, "enforcement": "partial" },
    }));
    let text = blocks[0]["text"].as_str().unwrap_or_default();
    assert!(text.contains("File sandbox enforcement is partial on this host."));
    assert!(text.contains("The workspace-write file sandbox denied an operation."));
    assert!(text.contains("A sandbox escalation approves this complete program"));

    // Nothing at all prints the fixed empty-output sentence.
    let blocks = render_result(&json!({
        "logs": [],
        "sandbox": { "mode": "read-only", "denied": false },
    }));
    assert_eq!(
        blocks,
        vec![json!({ "type": "text", "text": "(run_code completed with no output)" })]
    );
}

#[test]
fn present_call_titles_the_description() {
    let view = present_call(&json!({
        "code": "return 1",
        "description": "Add two numbers",
    }));
    assert_eq!(view["card"], json!("generic"));
    assert_eq!(view["title"], json!("Add two numbers"));
    assert_eq!(view["kind"], json!("execute"));
    assert_eq!(view["rawInput"], json!("return 1"));
}

#[test]
fn execute_refuses_bad_arguments_before_anything_runs() {
    let (_child, _seams, _host, bridge) = rig();
    let reply = bridge.execute(&exec_frame("return 1", "   "));
    match reply {
        ExecuteReply::Error { code, message } => {
            assert!(code.is_none(), "argument refusals carry no code");
            assert_eq!(message, "invalid description: expected a non-empty string");
        }
        other @ ExecuteReply::Value(_) => {
            panic!("expected the description refusal, got {other:?}")
        }
    }
    let frame = json!({ "call": {
        "token": 7, "callId": "call-1", "name": "run_code", "agent": "agent-1",
        "arguments": { "code": "return 1", "description": "ok", "timeoutMs": -1 },
    }});
    match bridge.execute(&frame) {
        ExecuteReply::Error { message, .. } => {
            assert_eq!(
                message,
                "invalid timeoutMs: expected a positive finite number"
            );
        }
        other @ ExecuteReply::Value(_) => panic!("expected the timeout refusal, got {other:?}"),
    }
    let frame = json!({ "call": {
        "token": 7, "callId": "call-1", "name": "run_code", "agent": "agent-1",
        "arguments": { "code": "return 1", "description": "ok", "sandbox_permissions": "workspace-write" },
    }});
    match bridge.execute(&frame) {
        ExecuteReply::Error { message, .. } => {
            assert_eq!(
                message,
                "invalid escalation: sandbox_permissions requires a justification"
            );
        }
        other @ ExecuteReply::Value(_) => panic!("expected the pairing refusal, got {other:?}"),
    }
}

#[test]
fn execute_happy_path_runs_the_program_and_shapes_the_output() {
    let (child, _seams, _host, bridge) = rig();
    child.send(&json!({ "type": "ready", "version": 6 }));
    child.send(&json!({ "type": "log", "text": "hello" }));
    child.send(&json!({ "type": "done", "value": ["ok"] }));
    let reply = bridge.execute(&exec_frame("return 1", "Add two numbers"));
    let value = match reply {
        ExecuteReply::Value(value) => value,
        other @ ExecuteReply::Error { .. } => {
            panic!("expected the canonical value, got {other:?}")
        }
    };
    assert_eq!(value["logs"], json!(["hello"]));
    assert_eq!(
        value["sandbox"],
        json!({ "mode": "workspace-write", "denied": false })
    );
}

#[test]
fn execute_failure_carries_the_code_run_failed_text() {
    let (child, _seams, _host, bridge) = rig();
    child.send(&json!({ "type": "ready", "version": 6 }));
    child.send(&json!({ "type": "log", "text": "partial" }));
    child.send(&json!({
        "type": "done",
        "error": { "kind": "exception", "message": "boom" },
    }));
    let reply = bridge.execute(&exec_frame("throw new Error('boom')", "Fail on purpose"));
    match reply {
        ExecuteReply::Error { code, message } => {
            assert_eq!(code, Some("CODE_RUN_FAILED"));
            assert!(
                message.starts_with("code run failed (exception): boom\nCaptured output:\npartial"),
                "the failure text: {message}"
            );
            assert!(
                message.contains("\nFile sandbox: workspace-write."),
                "the sandbox line: {message}"
            );
            assert!(
                !message.contains("A sandbox escalation approves"),
                "no guidance without a denial: {message}"
            );
        }
        other @ ExecuteReply::Value(_) => panic!("expected the coded failure, got {other:?}"),
    }
}

#[test]
fn caller_cancellation_maps_to_aborted() {
    let outcome = RunOutcome {
        logs: Vec::new(),
        output: Vec::new(),
        output_truncated: false,
        value: None,
        error: Some(crate::ledger::LedgerFailure {
            kind: crate::ledger::LedgerFailureKind::Abort,
            message: "execution canceled".to_owned(),
        }),
        sandbox: crate::runtime::RunSandbox {
            mode: "workspace-write".to_owned(),
            denied: false,
            enforcement: None,
        },
    };
    match map_run_outcome(outcome, true) {
        Err(ExecuteReply::Error { code, message }) => {
            assert_eq!(code, Some("ABORTED"));
            assert_eq!(message, "tool call aborted: execution canceled");
        }
        other => panic!("expected ABORTED, got {other:?}"),
    }
}

#[test]
fn sub_call_budget_follows_the_timeout_rate() {
    assert_eq!(max_sub_calls(None, 1_024.0), u64::MAX);
    assert_eq!(max_sub_calls(Some(120_000.0), 1_024.0), 2_048);
    assert_eq!(max_sub_calls(Some(60_000.0), 10.0), 10);
    assert_eq!(max_sub_calls(Some(50.0), 1_024.0), 0);
}
