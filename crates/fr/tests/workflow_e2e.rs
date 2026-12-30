//! The workflow end-to-end probe (PRD 19.2 entry 134): the real `fr`
//! binary over the real cdylib artifacts runs a scripted workflow with two
//! spawned child agents, records the durable tool-workflow events, and
//! returns the script's value to the parent model.

mod common;

use std::net::TcpListener;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::Duration;

const WORKFLOW_ARTIFACTS: &[&str] = &["fr-workflow-ptc", "fr-tool-workflow"];

static E2E_GATE: std::sync::Mutex<()> = std::sync::Mutex::new(());

fn artifact_dirs() -> Vec<PathBuf> {
    let mut dirs: Vec<PathBuf> = Vec::new();
    if let Some(paths) = std::env::var_os("FR_PLUGIN_PATH") {
        dirs.extend(std::env::split_paths(&paths));
    }
    if let Ok(exe) = std::env::current_exe()
        && let Some(dir) = exe.parent()
    {
        if dir.file_name().is_some_and(|name| name == "deps") {
            if let Some(parent) = dir.parent() {
                dirs.push(parent.to_path_buf());
                if let Some(grandparent) = parent.parent() {
                    dirs.push(grandparent.to_path_buf());
                }
            }
        } else {
            dirs.push(dir.to_path_buf());
            if let Some(parent) = dir.parent() {
                dirs.push(parent.to_path_buf());
            }
        }
    }
    dirs
}

fn require_workflow_artifacts() {
    let dirs = artifact_dirs();
    let missing: Vec<&str> = WORKFLOW_ARTIFACTS
        .iter()
        .filter(|name| {
            let slug = name.replace('-', "_");
            !dirs
                .iter()
                .any(|dir| dir.join(format!("lib{slug}.so")).exists())
        })
        .copied()
        .collect();
    assert!(
        missing.is_empty(),
        "missing cdylib artifacts {missing:?}; run `cargo build --workspace` first"
    );
}

struct TempRoot {
    home: PathBuf,
    workspace: PathBuf,
}

impl TempRoot {
    fn new(label: &str) -> Self {
        let base =
            std::env::temp_dir().join(format!("fr-workflow-e2e-{label}-{}", uuid::Uuid::new_v4()));
        let home = base.join("home");
        let workspace = base.join("workspace");
        std::fs::create_dir_all(&home).expect("temp home");
        std::fs::create_dir_all(&workspace).expect("temp workspace");
        Self { home, workspace }
    }
}

impl Drop for TempRoot {
    fn drop(&mut self) {
        if let Some(base) = self.home.parent() {
            let _ = std::fs::remove_dir_all(base);
        }
    }
}

fn tool_call_body(name: &str, input: &serde_json::Value, id: &str) -> String {
    let events = [
        serde_json::json!({
            "type": "message_start",
            "message": { "usage": { "input_tokens": 5, "output_tokens": 1 } }
        }),
        serde_json::json!({
            "type": "content_block_start",
            "index": 0,
            "content_block": { "type": "tool_use", "id": id, "name": name, "input": {} }
        }),
        serde_json::json!({
            "type": "content_block_delta",
            "index": 0,
            "delta": { "type": "input_json_delta", "partial_json": input.to_string() }
        }),
        serde_json::json!({
            "type": "content_block_stop",
            "index": 0
        }),
        serde_json::json!({
            "type": "message_delta",
            "delta": { "stop_reason": "tool_use" },
            "usage": { "output_tokens": 9 }
        }),
        serde_json::json!({ "type": "message_stop" }),
    ];
    let mut body = String::new();
    for event in &events {
        body.push_str("data: ");
        body.push_str(&event.to_string());
        body.push_str("\n\n");
    }
    body
}

fn final_body(text: &str) -> String {
    let events = [
        serde_json::json!({
            "type": "message_start",
            "message": { "usage": { "input_tokens": 5, "output_tokens": 1 } }
        }),
        serde_json::json!({
            "type": "content_block_start",
            "index": 0,
            "content_block": { "type": "text", "text": "" }
        }),
        serde_json::json!({
            "type": "content_block_delta",
            "index": 0,
            "delta": { "type": "text_delta", "text": text }
        }),
        serde_json::json!({
            "type": "content_block_stop",
            "index": 0
        }),
        serde_json::json!({
            "type": "message_delta",
            "delta": { "stop_reason": "end_turn" },
            "usage": { "output_tokens": 2 }
        }),
        serde_json::json!({ "type": "message_stop" }),
    ];
    let mut body = String::new();
    for event in &events {
        body.push_str("data: ");
        body.push_str(&event.to_string());
        body.push_str("\n\n");
    }
    body
}

struct MockMessages {
    stop: Arc<AtomicBool>,
    handle: Option<JoinHandle<()>>,
    port: u16,
    requests: Arc<Mutex<Vec<String>>>,
}

impl MockMessages {
    fn spawn_with(handler: impl Fn(usize, &str) -> String + Send + Sync + 'static) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").expect("the mock binds");
        let port = listener.local_addr().expect("the mock addr").port();
        listener.set_nonblocking(true).expect("nonblocking");
        let stop = Arc::new(AtomicBool::new(false));
        let stop_thread = Arc::clone(&stop);
        let requests = Arc::new(Mutex::new(Vec::new()));
        let capture = Arc::clone(&requests);
        let handler = Arc::new(handler);
        let handle = std::thread::spawn(move || {
            let mut served = 0_usize;
            while !stop_thread.load(Ordering::Acquire) {
                if let Ok((mut stream, _)) = listener.accept() {
                    let request = common::read_http_request(&mut stream);
                    if common::is_title_request(&request) {
                        common::answer_title_rejection(&mut stream);
                        continue;
                    }
                    if common::is_model_listing_request(&request) {
                        common::answer_model_listing(&mut stream);
                        continue;
                    }
                    capture
                        .lock()
                        .unwrap_or_else(std::sync::PoisonError::into_inner)
                        .push(request.clone());
                    let index = served;
                    served += 1;
                    let handler = Arc::clone(&handler);
                    std::thread::spawn(move || {
                        let body = handler(index, &request);
                        common::answer_scripted(&mut stream, &body);
                    });
                } else {
                    std::thread::sleep(Duration::from_millis(10));
                }
            }
        });
        Self {
            stop,
            handle: Some(handle),
            port,
            requests,
        }
    }

    fn spawn_scripted(bodies: Vec<String>) -> Self {
        let last = bodies.len() - 1;
        Self::spawn_with(move |served, _| bodies[served.min(last)].clone())
    }

    fn base_url(&self) -> String {
        format!("http://127.0.0.1:{}", self.port)
    }

    fn requests(&self) -> Vec<String> {
        self.requests
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clone()
    }
}

impl Drop for MockMessages {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Release);
        if let Some(handle) = self.handle.take() {
            handle.join().expect("the mock thread joins");
        }
    }
}

fn session_logs(home: &Path) -> Vec<PathBuf> {
    fn walk(dir: &Path, found: &mut Vec<PathBuf>) {
        let Ok(entries) = std::fs::read_dir(dir) else {
            return;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            if path.is_dir() {
                walk(&path, found);
            } else if path
                .file_name()
                .is_some_and(|name| name.to_string_lossy().starts_with("session.v4.jsonl"))
            {
                found.push(path);
            }
        }
    }
    let mut found = Vec::new();
    walk(&home.join("sessions"), &mut found);
    found.sort();
    found
}

fn read_log(path: &Path) -> Vec<serde_json::Value> {
    let bytes = std::fs::read(path).expect("the log reads");
    let text = if path.to_string_lossy().ends_with(".zstd") {
        zstd::stream::decode_all(bytes.as_slice()).expect("the log decodes")
    } else {
        bytes
    };
    let text = String::from_utf8(text).expect("the log is utf-8");
    text.lines()
        .skip(1)
        .filter(|line| !line.trim().is_empty())
        .map(|line| serde_json::from_str(line).expect("each line is a session event"))
        .collect()
}

fn run_headless(root: &TempRoot, mock: &MockMessages, prompt: &str) -> std::process::Output {
    Command::new(env!("CARGO_BIN_EXE_fr"))
        .arg("--profile")
        .arg("headless")
        .arg("--json")
        .arg(prompt)
        .env("FR_HOME", &root.home)
        .env("FR_PERMISSION_MODE", "danger-full-access")
        .env("DEEPSEEK_API_KEY", "test-key")
        .env("DEEPSEEK_BASE_URL", mock.base_url())
        .current_dir(&root.workspace)
        .output()
        .expect("the fr binary runs")
}

fn job_id_from_request(request: &str) -> Option<String> {
    let start = request.find("as job ")? + "as job ".len();
    let tail = &request[start..];
    let end = tail
        .find(|ch: char| !(ch.is_ascii_alphanumeric() || ch == '-'))
        .unwrap_or(tail.len());
    let id = &tail[..end];
    id.starts_with("workflow-").then(|| id.to_owned())
}

fn parent_log_for(root: &TempRoot) -> Vec<serde_json::Value> {
    for log in session_logs(&root.home) {
        let events = read_log(&log);
        if events
            .iter()
            .any(|event| event["type"] == "tool-workflow/run-start")
        {
            return events;
        }
    }
    panic!(
        "no parent log carries the workflow records under {}",
        root.home.display()
    );
}

/// Whether any session log under `home` has recorded the background job's
/// settlement (the model's completion-notice trigger).
fn job_settled_under(home: &Path) -> bool {
    for log in session_logs(home) {
        let Ok(bytes) = std::fs::read(&log) else {
            continue;
        };
        let decoded = if log.to_string_lossy().ends_with(".zstd") {
            zstd::stream::decode_all(bytes.as_slice()).unwrap_or_default()
        } else {
            bytes
        };
        for line in String::from_utf8_lossy(&decoded).lines() {
            if let Ok(event) = serde_json::from_str::<serde_json::Value>(line)
                && event["type"] == "job/settled"
            {
                return true;
            }
        }
    }
    false
}

fn workflow_record_types(events: &[serde_json::Value]) -> Vec<String> {
    events
        .iter()
        .filter_map(|event| event["type"].as_str())
        .filter(|event_type| event_type.starts_with("tool-workflow/"))
        .map(str::to_owned)
        .collect()
}

/// A foreground workflow with two sequential spawned children returns the
/// script value, records the four durable event families, and delivers no
/// child settlement notices to the parent model.
#[test]
fn workflow_runs_two_children_and_records_durable_events() {
    require_workflow_artifacts();
    let _gate = common::e2e_gate(&E2E_GATE);
    let root = TempRoot::new("foreground");
    let script =
        "const a = await agent('child one')\nconst b = await agent('child two')\nreturn { a, b }";
    let mock = MockMessages::spawn_scripted(vec![
        tool_call_body(
            "workflow",
            &serde_json::json!({
                "script": script,
                "meta": { "name": "audit", "description": "two child audit" }
            }),
            "toolu_wf_1",
        ),
        final_body("first child answer"),
        final_body("second child answer"),
        final_body("workflow finished"),
    ]);
    let output = run_headless(&root, &mock, "run the workflow");
    let stdout = String::from_utf8_lossy(&output.stdout);
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert_eq!(
        output.status.code(),
        Some(0),
        "the run exits zero; stdout={stdout} stderr={stderr}"
    );
    assert!(
        !stderr.contains("activation refused")
            && !stderr.contains("undefined_dependency")
            && !stderr.contains("workflow-PTc"),
        "no wiring failure landed: {stderr}"
    );
    assert!(
        stdout.contains("workflow finished"),
        "the final model answer lands: {stdout}"
    );
    let logs = session_logs(&root.home);
    assert!(
        logs.len() >= 3,
        "parent plus two child session logs exist: {logs:?}"
    );
    let mut parent_log = None;
    let mut record_types = Vec::new();
    for log in &logs {
        let events = read_log(log);
        if events
            .iter()
            .any(|event| event["type"] == "tool-workflow/run-start")
        {
            parent_log = Some(events);
        }
    }
    let parent = parent_log.expect("one parent log carries the workflow records");
    for event in &parent {
        if let Some(event_type) = event["type"].as_str()
            && event_type.starts_with("tool-workflow/")
        {
            record_types.push(event_type.to_owned());
        }
    }
    assert_eq!(
        record_types,
        vec![
            "tool-workflow/run-start",
            "tool-workflow/agent-start",
            "tool-workflow/agent-end",
            "tool-workflow/agent-start",
            "tool-workflow/agent-end",
            "tool-workflow/run-end",
        ],
        "durable record sequence"
    );
    let result_text = parent
        .iter()
        .find(|event| event["type"] == "tool/result")
        .and_then(|event| serde_json::to_string(event).ok())
        .unwrap_or_default();
    assert!(
        result_text.contains("workflow \\\"audit\\\" completed (2 agents)"),
        "tool result renders the completed envelope: {result_text}"
    );
    assert!(
        result_text.contains("first child answer") && result_text.contains("second child answer"),
        "return value carries both child answers: {result_text}"
    );
    let sources: Vec<String> = parent
        .iter()
        .filter(|event| event["type"] == "user/message")
        .filter_map(|event| event["data"]["source"]["kind"].as_str().map(str::to_owned))
        .collect();
    assert!(
        !sources.iter().any(|kind| kind == "subagent-settled"),
        "workflow children deliver no settlement notices to the parent: {sources:?}"
    );
    let requests = mock.requests();
    assert_eq!(requests.len(), 4, "parent + two children + continuation");
}

/// A background workflow registers an owned job, settles it with the
/// rendered value, and delivers that value through the explicit
/// `job_output` wait call after the completion notice turn.
#[test]
#[expect(
    clippy::too_many_lines,
    reason = "the background scenario owns its scripted mock plus the end-to-end assertions"
)]
fn workflow_background_job_mirrors_progress_and_settles_with_result() {
    require_workflow_artifacts();
    let _gate = common::e2e_gate(&E2E_GATE);
    let root = TempRoot::new("background");
    let home = root.home.clone();
    let script = "phase('Scan')\nlog('scanning')\nconst a = await agent('child one')\nconst b = await agent('child two')\nreturn { a, b }";
    let child_requests = Arc::new(Mutex::new(0_usize));
    let parent_phase = Arc::new(Mutex::new(0_usize));
    let children = Arc::clone(&child_requests);
    let phase = Arc::clone(&parent_phase);
    let mock = MockMessages::spawn_with(move |_served, request| {
        if request.contains("\"text\":\"child one\"") || request.contains("\"text\":\"child two\"")
        {
            let number = {
                let mut count = children
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner);
                *count += 1;
                *count
            };
            return final_body(&format!("background child {number}"));
        }
        let mut phase = phase
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if *phase == 0 {
            *phase = 1;
            return tool_call_body(
                "workflow",
                &serde_json::json!({
                    "script": script,
                    "meta": {
                        "name": "audit",
                        "description": "background audit",
                        "phases": [{"title": "Scan"}],
                    },
                    "run_in_background": true,
                }),
                "toolu_wf_bg",
            );
        }
        if *phase == 1 {
            let job_id =
                job_id_from_request(request).expect("the background job id reaches the model");
            *phase = 2;
            drop(phase);
            // Wait for the background job's settlement record before the
            // model asks for the result (the completion-notice turn shape).
            let deadline = std::time::Instant::now() + Duration::from_secs(20);
            while !job_settled_under(&home) && std::time::Instant::now() < deadline {
                std::thread::sleep(Duration::from_millis(20));
            }
            return tool_call_body(
                "job_output",
                &serde_json::json!({
                    "job_id": job_id,
                    "wait": true,
                    "timeout_ms": 5_000,
                }),
                "toolu_job_output",
            );
        }
        final_body("background workflow finished")
    });
    let output = run_headless(&root, &mock, "run the background workflow");
    let stdout = String::from_utf8_lossy(&output.stdout);
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert_eq!(
        output.status.code(),
        Some(0),
        "the run exits zero; stdout={stdout} stderr={stderr}"
    );
    assert!(
        stdout.contains("background workflow finished"),
        "the final answer lands after job_output: {stdout}"
    );
    let parent = parent_log_for(&root);
    assert_eq!(
        workflow_record_types(&parent),
        vec![
            "tool-workflow/run-start",
            "tool-workflow/agent-start",
            "tool-workflow/agent-end",
            "tool-workflow/agent-start",
            "tool-workflow/agent-end",
            "tool-workflow/run-end",
        ],
        "background runs keep the durable record order"
    );
    let result_text = parent
        .iter()
        .filter(|event| event["type"] == "tool/result")
        .map(|event| serde_json::to_string(event).unwrap_or_default())
        .collect::<Vec<_>>()
        .join("\n");
    assert!(
        result_text.contains("started in the background as job workflow-"),
        "the tool result renders the background acceptance: {result_text}"
    );
    assert!(
        result_text.contains("workflow \\\"audit\\\" completed (2 agents)")
            && result_text.contains("background child 1")
            && result_text.contains("background child 2"),
        "job_output delivers the rendered workflow value: {result_text}"
    );
    let settled = parent
        .iter()
        .find(|event| event["type"] == "job/settled")
        .expect("the background job records its settlement");
    assert_eq!(settled["data"]["status"], "completed");
    assert_eq!(settled["data"]["detail"], "2 agents");
    let sources: Vec<String> = parent
        .iter()
        .filter(|event| event["type"] == "user/message")
        .filter_map(|event| event["data"]["source"]["kind"].as_str().map(str::to_owned))
        .collect();
    assert!(
        !sources.iter().any(|kind| kind == "subagent-settled"),
        "workflow children deliver no settlement notices to the parent: {sources:?}"
    );
}

/// A workflow agent carrying `schema` receives the scoped
/// `structured_output` tool, captures the model's tool call, concludes
/// its turn without a second model round, and returns the structured
/// value through the workflow result.
#[test]
#[expect(
    clippy::too_many_lines,
    reason = "one scenario owns the scripted mock, log assertions, and child checks"
)]
fn workflow_agent_schema_returns_the_structured_capture() {
    require_workflow_artifacts();
    let _gate = common::e2e_gate(&E2E_GATE);
    let root = TempRoot::new("structured");
    let parent_calls = Arc::new(Mutex::new(0_usize));
    let calls = Arc::clone(&parent_calls);
    let mock = MockMessages::spawn_with(move |_served, request| {
        if request.contains("\"name\":\"structured_output\"") {
            return tool_call_body(
                "structured_output",
                &serde_json::json!({ "answer": 7 }),
                "toolu_structured_1",
            );
        }
        let mut count = calls
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        *count += 1;
        if *count == 1 {
            tool_call_body(
                "workflow",
                &serde_json::json!({
                    "meta": {
                        "name": "structured audit",
                        "description": "one structured child probe",
                    },
                    "script": "const out = await agent('report the structured answer', { label: 'structured', schema: { type: 'object', properties: { answer: { type: 'integer' } }, required: ['answer'], additionalProperties: false } })\nreturn { out }",
                }),
                "toolu_wf_schema",
            )
        } else {
            final_body("structured workflow finished")
        }
    });
    let output = run_headless(&root, &mock, "run the structured workflow");
    let stdout = String::from_utf8_lossy(&output.stdout);
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert_eq!(
        output.status.code(),
        Some(0),
        "the run exits zero; stdout={stdout} stderr={stderr}"
    );
    assert!(
        stdout.contains("structured workflow finished"),
        "the final answer lands: {stdout}"
    );
    assert!(
        !stderr.contains("activation refused") && !stderr.contains("undefined_dependency"),
        "no wiring failure landed: {stderr}"
    );
    let parent = parent_log_for(&root);
    assert_eq!(
        workflow_record_types(&parent),
        vec![
            "tool-workflow/run-start",
            "tool-workflow/agent-start",
            "tool-workflow/agent-end",
            "tool-workflow/run-end",
        ],
        "the schema child records its workflow lifecycle"
    );
    let result_text = parent
        .iter()
        .filter(|event| event["type"] == "tool/result")
        .filter_map(|event| event["data"]["message"]["content"][0]["text"].as_str())
        .collect::<Vec<_>>()
        .join("\n");
    assert!(
        result_text.contains("\"answer\": 7"),
        "the workflow result carries the captured structured value: {result_text}"
    );
    let logs = session_logs(&root.home);
    let mut child_header = false;
    let mut child_tool_result = false;
    for log in &logs {
        let events = read_log(log);
        if events
            .iter()
            .any(|event| event["type"] == "subagent/descriptor")
        {
            child_header = events.iter().any(|event| {
                event["type"] == "request/header" && event.to_string().contains("structured_output")
            });
            child_tool_result = events.iter().any(|event| {
                event["type"] == "tool/result"
                    && event.to_string().contains("Structured output recorded.")
            });
        }
    }
    assert!(
        child_header,
        "the child request header carries the structured_output tool schema"
    );
    assert!(
        child_tool_result,
        "the structured_output tool call produced its recorded result"
    );
    assert_eq!(
        mock.requests().len(),
        3,
        "parent workflow call, one child structured call, parent continuation"
    );
}
