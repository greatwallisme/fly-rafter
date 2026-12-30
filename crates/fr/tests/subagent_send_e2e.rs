//! Real-assembly e2e for parent-to-child subagent messaging: the parent
//! model spawns a child and then calls `send_message` with the activated id
//! while the child is still running. The real `fr headless` process, real
//! cdylib plugins, and the subagents manager must admit and deliver the
//! message into the child's durable log.

use serde_json::{Value, json};
use std::fmt::Write as _;
use std::net::TcpListener;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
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

fn request_json(request: &str) -> Value {
    let body = request
        .split_once("\r\n\r\n")
        .map_or(request, |(_, body)| body);
    serde_json::from_str(body).unwrap_or(Value::Null)
}

fn latest_message_text(request: &Value) -> String {
    request
        .get("messages")
        .and_then(Value::as_array)
        .and_then(|messages| messages.last())
        .map(Value::to_string)
        .unwrap_or_default()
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
        let sent = Arc::new(AtomicBool::new(false));
        let handle = std::thread::spawn(move || {
            let sent = Arc::clone(&sent);
            while !stop_thread.load(Ordering::Acquire) {
                match listener.accept() {
                    Ok((mut stream, _)) => {
                        let sent = Arc::clone(&sent);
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
                            let parsed = request_json(&request);
                            let latest = latest_message_text(&parsed);
                            let sent_child = Arc::clone(&sent);
                            let body = if latest.contains("delegate and steer") {
                                tool_call_sse(
                                    "call_sub_1",
                                    "subagent",
                                    &json!({
                                        "description":"slow child",
                                        "prompt":"work slowly"
                                    }),
                                )
                            } else if latest.contains("work slowly") {
                                // Keep the child resident until the parent's
                                // send_message result has come back.
                                let started = std::time::Instant::now();
                                while !sent_child.load(Ordering::Acquire)
                                    && started.elapsed() < Duration::from_secs(5)
                                {
                                    std::thread::park_timeout(Duration::from_millis(10));
                                }
                                text_sse("child first answer")
                            } else if latest.contains("hello from parent") {
                                text_sse("child got parent message")
                            } else if latest.contains("message delivered to agent")
                                || latest.contains("message delivered")
                            {
                                sent_child.store(true, Ordering::Release);
                                text_sse("parent sent message")
                            } else if let Some(id) = find_subagent_id(&Value::String(request)) {
                                tool_call_sse(
                                    "call_send_1",
                                    "send_message",
                                    &json!({
                                        "agent": id,
                                        "message": "hello from parent"
                                    }),
                                )
                            } else {
                                text_sse("parent fallback")
                            };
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
fn parent_send_message_reaches_a_running_child_through_the_real_assembly() {
    require_artifacts();
    let _gate = common::e2e_gate(&E2E_GATE);
    let mock = DynamicMessages::spawn();
    let home = TempHome::new("parent-send");
    let output = Command::new(env!("CARGO_BIN_EXE_fr"))
        .arg("headless")
        .env("FR_HOME", home.path())
        .env("DEEPSEEK_API_KEY", "test-key")
        .env("DEEPSEEK_BASE_URL", mock.base_url())
        .arg("delegate and steer")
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
        parent.1.contains("message delivered to agent"),
        "the parent tool result confirms delivery: {}",
        parent.1
    );
    assert!(
        child.1.contains("hello from parent"),
        "the child durable log carries the steered message: {}",
        child.1
    );
    assert!(
        child.1.contains("child got parent message") || child.1.contains("child first answer"),
        "the child ran to completion"
    );
}
