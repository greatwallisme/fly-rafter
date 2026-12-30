//! Real-assembly e2e for parent-to-child subagent interruption: the
//! parent model spawns a child, queues a message to it, then calls
//! `interrupt_agent`. The child's active turn must abort, and
//! `list_agents` must report it `inactive` even though the `keepInbox`
//! cancel preserves the queued message for a later wake.

use serde_json::{Value, json};
use std::fmt::Write as _;
use std::net::TcpListener;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::thread::JoinHandle;
use std::time::Duration;

mod common;

const REQUIRED_ARTIFACTS: &[&str] = &[
    "fr-net",
    "fr-attachment",
    "fr-storage",
    "fr-llm",
    "fr-token-meter",
    "fr-guard-timeout",
    "fr-guard-repeat-reminder",
    "fr-session-store",
    "fr-session-projection-cache",
    "fr-session-folds",
    "fr-system-prompt",
    "fr-tools",
    "fr-shell",
    "fr-sandbox",
    "fr-permission-presets",
    "fr-approval",
    "fr-compaction",
    "fr-tools-builtin",
    "fr-agent-loop",
    "fr-llm-deepseek",
    "fr-llm-openai",
    "fr-llm-anthropic",
    "fr-headless",
    "fr-ptc",
    "fr-subagent",
];

static E2E_GATE: std::sync::Mutex<()> = std::sync::Mutex::new(());

fn artifact_dirs() -> Vec<PathBuf> {
    let mut dirs = Vec::new();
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

fn require_artifacts() {
    let dirs = artifact_dirs();
    let missing: Vec<&str> = REQUIRED_ARTIFACTS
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

struct TempHome(PathBuf);

impl TempHome {
    fn new(label: &str) -> Self {
        let dir = std::env::temp_dir().join(format!("fr-send-{label}-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).expect("temp home created");
        Self(dir)
    }

    fn path(&self) -> &Path {
        &self.0
    }
}

impl Drop for TempHome {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn preamble() -> String {
    concat!(
        ": ping\n\n",
        "event: message_start\n",
        "data: {\"type\":\"message_start\",\"message\":{\"usage\":{\"input_tokens\":5,\"output_tokens\":1}}}\n\n"
    )
    .to_owned()
}

fn text_sse(text: &str) -> String {
    let mut body = preamble();
    body.push_str(
        "event: content_block_start\ndata: {\"type\":\"content_block_start\",\"index\":0,\"content_block\":{\"type\":\"text\",\"text\":\"\"}}\n\n",
    );
    let delta =
        json!({"type":"content_block_delta","index":0,"delta":{"type":"text_delta","text":text}});
    let _ = write!(body, "event: content_block_delta\ndata: {delta}\n\n");
    body.push_str(
        "event: content_block_stop\ndata: {\"type\":\"content_block_stop\",\"index\":0}\n\n",
    );
    let delta = json!({"type":"message_delta","delta":{"stop_reason":"end_turn"},"usage":{"output_tokens":9}});
    let _ = write!(body, "event: message_delta\ndata: {delta}\n\n");
    body.push_str("event: message_stop\ndata: {\"type\":\"message_stop\"}\n\n");
    body
}

fn tool_call_sse(call_id: &str, name: &str, arguments: &Value) -> String {
    let mut body = preamble();
    let start = json!({
        "type":"content_block_start",
        "index":0,
        "content_block":{"type":"tool_use","id":call_id,"name":name,"input":{}}
    });
    let _ = write!(body, "event: content_block_start\ndata: {start}\n\n");
    let args = json!({
        "type":"content_block_delta",
        "index":0,
        "delta":{"type":"input_json_delta","partial_json":arguments.to_string()}
    });
    let _ = write!(body, "event: content_block_delta\ndata: {args}\n\n");
    body.push_str(
        "event: content_block_stop\ndata: {\"type\":\"content_block_stop\",\"index\":0}\n\n",
    );
    let delta = json!({"type":"message_delta","delta":{"stop_reason":"tool_use"},"usage":{"output_tokens":9}});
    let _ = write!(body, "event: message_delta\ndata: {delta}\n\n");
    body.push_str("event: message_stop\ndata: {\"type\":\"message_stop\"}\n\n");
    body
}

fn find_subagent_id(value: &Value) -> Option<String> {
    match value {
        Value::Object(map) => {
            if let Some(id) = map.get("subagentId").and_then(Value::as_str) {
                return Some(id.to_owned());
            }
            map.values().find_map(find_subagent_id)
        }
        Value::Array(items) => items.iter().find_map(find_subagent_id),
        Value::String(text) => text.find("started subagent ").and_then(|start| {
            text[start + "started subagent ".len()..]
                .split(|ch: char| !(ch.is_ascii_alphanumeric() || ch == '-' || ch == '_'))
                .next()
                .filter(|id| !id.is_empty())
                .map(str::to_owned)
        }),
        _ => None,
    }
}

/// One scripted LLM response for the parent/child request sequence.
fn scripted_body(
    request: &str,
    interrupted: &AtomicBool,
    child_stream_done: &AtomicBool,
    parent_step: &AtomicUsize,
) -> String {
    let is_parent = request.contains("delegate and stop");
    if !is_parent && request.contains("work slowly") {
        let started = std::time::Instant::now();
        while !interrupted.load(Ordering::Acquire) && started.elapsed() < Duration::from_secs(5) {
            std::thread::park_timeout(Duration::from_millis(10));
        }
        child_stream_done.store(true, Ordering::Release);
        return text_sse("child first answer");
    }
    if !is_parent {
        return text_sse("child fallback");
    }
    let request_index = parent_step.fetch_add(1, Ordering::AcqRel);
    match request_index {
        0 => tool_call_sse(
            "call_sub_1",
            "subagent",
            &json!({
                "description":"slow child",
                "prompt":"work slowly"
            }),
        ),
        1 => tool_call_sse(
            "call_send_1",
            "send_message",
            &json!({
                "agent": find_subagent_id(&Value::String(request.to_owned()))
                    .unwrap_or_default(),
                "message": "wrap up now"
            }),
        ),
        2 => tool_call_sse(
            "call_interrupt_1",
            "interrupt_agent",
            &json!({
                "agent": find_subagent_id(&Value::String(request.to_owned()))
                    .unwrap_or_default()
            }),
        ),
        3 => {
            interrupted.store(true, Ordering::Release);
            let started = std::time::Instant::now();
            while !child_stream_done.load(Ordering::Acquire)
                && started.elapsed() < Duration::from_secs(2)
            {
                std::thread::park_timeout(Duration::from_millis(10));
            }
            // Let the child driver apply the cancel and converge idle.
            std::thread::park_timeout(Duration::from_millis(200));
            tool_call_sse("call_list_1", "list_agents", &json!({}))
        }
        4 => {
            if request.contains("[inactive]") {
                text_sse("parent saw inactive")
            } else {
                text_sse("parent saw running")
            }
        }
        _ => text_sse("parent fallback"),
    }
}

struct DynamicMessages {
    stop: Arc<AtomicBool>,
    handle: Option<JoinHandle<()>>,
    port: u16,
}

impl DynamicMessages {
    fn spawn() -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").expect("the mock binds");
        let port = listener.local_addr().expect("the mock addr").port();
        listener
            .set_nonblocking(true)
            .expect("the mock goes nonblocking");
        let stop = Arc::new(AtomicBool::new(false));
        let stop_thread = Arc::clone(&stop);
        let interrupted = Arc::new(AtomicBool::new(false));
        let child_stream_done = Arc::new(AtomicBool::new(false));
        let parent_step = Arc::new(AtomicUsize::new(0));
        let handle = std::thread::spawn(move || {
            let interrupted_thread = Arc::clone(&interrupted);
            let child_stream_done_thread = Arc::clone(&child_stream_done);
            let parent_step_thread = Arc::clone(&parent_step);
            while !stop_thread.load(Ordering::Acquire) {
                match listener.accept() {
                    Ok((mut stream, _)) => {
                        let interrupted = Arc::clone(&interrupted_thread);
                        let child_stream_done = Arc::clone(&child_stream_done_thread);
                        let parent_step = Arc::clone(&parent_step_thread);
                        std::thread::spawn(move || {
                            let request = common::read_http_request(&mut stream);
                            if common::is_title_request(&request) {
                                common::answer_title_rejection(&mut stream);
                                return;
                            }
                            if common::is_model_listing_request(&request) {
                                common::answer_model_listing(&mut stream);
                                return;
                            }
                            let body = scripted_body(
                                &request,
                                &interrupted,
                                &child_stream_done,
                                &parent_step,
                            );
                            common::answer_scripted(&mut stream, &body);
                        });
                    }
                    Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {
                        std::thread::park_timeout(Duration::from_millis(10));
                    }
                    Err(_) => std::thread::park_timeout(Duration::from_millis(10)),
                }
            }
        });
        Self {
            stop,
            handle: Some(handle),
            port,
        }
    }

    fn base_url(&self) -> String {
        format!("http://127.0.0.1:{}", self.port)
    }
}

impl Drop for DynamicMessages {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Release);
        if let Some(handle) = self.handle.take() {
            handle.join().expect("the mock thread joins");
        }
    }
}

fn session_logs(home: &TempHome) -> Vec<PathBuf> {
    fn walk(dir: &Path, found: &mut Vec<PathBuf>) {
        let Ok(entries) = std::fs::read_dir(dir) else {
            return;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            if path.is_dir() {
                walk(&path, found);
            } else if path.file_name().is_some_and(|name| {
                let name = name.to_string_lossy();
                name.starts_with("session.v4.jsonl")
                    && (name.ends_with(".jsonl") || name.ends_with(".jsonl.zstd"))
            }) {
                found.push(path);
            }
        }
    }
    let mut found = Vec::new();
    walk(home.path(), &mut found);
    found
}

fn read_log(path: &Path) -> String {
    let bytes = std::fs::read(path).expect("the log reads");
    let text = if path.to_string_lossy().ends_with(".zstd") {
        zstd::stream::decode_all(bytes.as_slice()).expect("the log decodes")
    } else {
        bytes
    };
    String::from_utf8(text).expect("the log is utf-8")
}

fn header_of(text: &str) -> Value {
    serde_json::from_str(text.lines().next().expect("header line")).expect("header decodes")
}

#[test]
fn parent_interrupt_agent_stops_a_child_through_the_real_assembly() {
    require_artifacts();
    let _gate = common::e2e_gate(&E2E_GATE);
    let mock = DynamicMessages::spawn();
    let home = TempHome::new("parent-interrupt");
    // The shipped base disables interrupt_agent (dsh
    // `subagent-interrupt-default`); this e2e exercises the tool, so it
    // re-enables it through the home patch (a row config replaces the
    // whole row config).
    std::fs::write(
        home.path().join("fr.patch.yml"),
        "- id: subagent\n  config:\n    provider: spawn\n    interrupt: true\n",
    )
    .expect("the patch writes");
    let output = Command::new(env!("CARGO_BIN_EXE_fr"))
        .arg("headless")
        .env("FR_HOME", home.path())
        .env("DEEPSEEK_API_KEY", "test-key")
        .env("DEEPSEEK_BASE_URL", mock.base_url())
        .arg("delegate and stop")
        .output()
        .expect("the fr binary runs");
    assert_eq!(
        output.status.code(),
        Some(0),
        "the run exits zero: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    let logs: Vec<(PathBuf, String)> = session_logs(&home)
        .into_iter()
        .map(|path| {
            let text = read_log(&path);
            (path, text)
        })
        .collect();
    assert_eq!(logs.len(), 2, "the parent plus the child session logs");
    let child = logs
        .iter()
        .find(|(_, text)| header_of(text)["origin"] == "subagent")
        .expect("one child session log");
    let parent = logs
        .iter()
        .find(|(path, _)| path != &child.0)
        .expect("the parent session log");
    assert!(
        parent.1.contains("interrupt requested for agent"),
        "the parent tool result confirms interrupt: {}",
        parent.1
    );
    assert!(
        parent.1.contains("[inactive] — slow child"),
        "list_agents reports the interrupted child inactive despite the parked inbox: {}",
        parent.1
    );
    assert!(
        !parent.1.contains("[running] — slow child"),
        "the parked inbox must not keep the child reported running: {}",
        parent.1
    );
    assert!(
        child
            .1
            .contains(r#""reason":{"kind":"aborted","reason":{"kind":"parent"}}"#),
        "the child turn aborted under the ancestor cancel: {}",
        child.1
    );
}
