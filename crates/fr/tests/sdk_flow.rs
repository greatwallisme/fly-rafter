//! Integration tests: the M4 SDK entry over the real cdylib artifacts
//! (`fr sdk` profile selection, the protocol flow over stdio ndjson, the
//! notification ordering, and the descendant-covering wait). The SDK
//! protocol has no schema fixture (the recon ruling: hand-pinned
//! frames), so the pins are literal.
//!
//! The flow: initialize → session/prompt (the mock provider answers
//! text) → the session.event/status notifications stream → session/wait
//! (notifications precede the response) → shutdown → exit 0. The
//! descendant case drives a real local `subagent` tool call through the
//! same mock.

use std::io::{BufRead as _, BufWriter, Write as _};

mod common;
use std::net::TcpListener;
use std::path::{Path, PathBuf};
use std::process::{Child as OsChild, Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use serde_json::{Value, json};

/// The fr-sdk artifact joins the composition's first-party set (the sdk
/// bundle's rows plus the manifest facility rows).
const REQUIRED_ARTIFACTS: &[&str] = &[
    "fr_sdk",
    "fr_sdk_answerer",
    "fr_agent_loop",
    "fr_session",
    "fr_subagent",
    "fr_approval",
    "fr_attachment",
    "fr_llm",
    "fr_token_meter",
    "fr_net",
    "fr_storage",
    "fr_session_projection_cache",
    "fr_system_prompt",
    "fr_tools",
    "fr_tools_builtin",
    "fr_shell",
    "fr_sandbox",
    "fr_permission_presets",
    "fr_compaction",
    "fr_mcp_resources",
    "fr_ptc",
    "fr_llm_deepseek",
    "fr_llm_openai",
    "fr_llm_anthropic",
    "fr_llm_retry",
    "fr_working_directory",
    "fr_guard_timeout",
    "fr_guard_repeat_reminder",
];

/// A unique scratch `FR_HOME`, removed on drop.
struct TempHome(PathBuf);

impl TempHome {
    fn new(label: &str) -> Self {
        let dir = std::env::temp_dir().join(format!(
            "fr-sdk-{label}-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map_or(0, |duration| duration.as_nanos())
        ));
        std::fs::create_dir_all(&dir).expect("temp home");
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

/// Fails loud with the build instruction when any composition artifact
/// is missing.
fn require_artifacts() {
    let mut dirs: Vec<PathBuf> = Vec::new();
    if let Some(paths) = std::env::var_os("FR_PLUGIN_PATH") {
        dirs.extend(std::env::split_paths(&paths));
    }
    // The cargo `deps/` cache holds rlib-semantic shadow `.so` copies
    // without the plugin exports (the 2026-11-25 clippy judgment): when the
    // executable sits in deps/, the parent (`target/debug`, the real cdylib
    // location) takes its place on the search list.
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
    for name in REQUIRED_ARTIFACTS {
        assert!(
            dirs.iter()
                .any(|dir| dir.join(format!("lib{name}.so")).exists()),
            "the {name} cdylib artifact is missing; run `cargo build --workspace` before `cargo test`"
        );
    }
}

/// One scripted Messages SSE exchange list (the deepseek adapter's
/// wire): connection N receives `bodies[N]`, past the script the last
/// body repeats.
struct MockMessages {
    stop: Arc<AtomicBool>,
    handle: Option<JoinHandle<()>>,
    port: u16,
    requests: Arc<Mutex<Vec<String>>>,
}

impl MockMessages {
    fn spawn_scripted(bodies: Vec<&'static str>) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").expect("the mock binds");
        let port = listener.local_addr().expect("the mock addr").port();
        listener
            .set_nonblocking(true)
            .expect("the mock goes nonblocking");
        let stop = Arc::new(AtomicBool::new(false));
        let stop_thread = Arc::clone(&stop);
        let requests = Arc::new(Mutex::new(Vec::new()));
        let requests_sink = Arc::clone(&requests);
        let handle = std::thread::spawn(move || {
            let mut served = 0_usize;
            while !stop_thread.load(Ordering::Acquire) {
                if let Ok((mut stream, _)) = listener.accept() {
                    // The shared reader (not a single `read`) is what keeps
                    // a segmented body from shifting the script.
                    let request = common::read_http_request(&mut stream);
                    // The auxiliary title request errors: its record stays
                    // logged, the provider work cancels, and no scripted
                    // body is consumed (the default assembly carries the
                    // title face on every session).
                    if common::is_title_request(&request) {
                        common::answer_title_rejection(&mut stream);
                        continue;
                    }
                    if common::is_model_listing_request(&request) {
                        common::answer_model_listing(&mut stream);
                        continue;
                    }
                    requests_sink
                        .lock()
                        .expect("requests lock")
                        .push(request.clone());
                    let body = bodies[served.min(bodies.len() - 1)];
                    common::answer_scripted(&mut stream, body);
                    served += 1;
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

    /// The model request bodies received so far.
    fn requests(&self) -> Vec<String> {
        self.requests.lock().expect("requests lock").clone()
    }

    fn base_url(&self) -> String {
        format!("http://127.0.0.1:{}", self.port)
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

/// The parent's first exchange: a plain answer (the flow case).
const TEXT_BODY: &str = ": ping

event: message_start
data: {\"type\":\"message_start\",\"message\":{\"usage\":{\"input_tokens\":5,\"output_tokens\":1}}}

event: content_block_start
data: {\"type\":\"content_block_start\",\"index\":0,\"content_block\":{\"type\":\"thinking\",\"thinking\":\"\"}}

event: content_block_delta
data: {\"type\":\"content_block_delta\",\"index\":0,\"delta\":{\"type\":\"thinking_delta\",\"thinking\":\"pondering\"}}

event: content_block_stop
data: {\"type\":\"content_block_stop\",\"index\":0}

event: content_block_start
data: {\"type\":\"content_block_start\",\"index\":1,\"content_block\":{\"type\":\"text\",\"text\":\"\"}}

event: content_block_delta
data: {\"type\":\"content_block_delta\",\"index\":1,\"delta\":{\"type\":\"text_delta\",\"text\":\"mocked answer\"}}

event: content_block_stop
data: {\"type\":\"content_block_stop\",\"index\":1}

event: message_delta
data: {\"type\":\"message_delta\",\"delta\":{\"stop_reason\":\"end_turn\"},\"usage\":{\"output_tokens\":9}}

event: message_stop
data: {\"type\":\"message_stop\"}

";

/// The child's turn: its own short answer.
const CHILD_BODY: &str = ": ping

event: message_start
data: {\"type\":\"message_start\",\"message\":{\"usage\":{\"input_tokens\":4,\"output_tokens\":1}}}

event: content_block_start
data: {\"type\":\"content_block_start\",\"index\":0,\"content_block\":{\"type\":\"text\",\"text\":\"\"}}

event: content_block_delta
data: {\"type\":\"content_block_delta\",\"index\":0,\"delta\":{\"type\":\"text_delta\",\"text\":\"child answer\"}}

event: content_block_stop
data: {\"type\":\"content_block_stop\",\"index\":0}

event: message_delta
data: {\"type\":\"message_delta\",\"delta\":{\"stop_reason\":\"end_turn\"},\"usage\":{\"output_tokens\":6}}

event: message_stop
data: {\"type\":\"message_stop\"}

";

/// The parent's second exchange: the final answer after the tool result.
const FINAL_BODY: &str = ": ping

event: message_start
data: {\"type\":\"message_start\",\"message\":{\"usage\":{\"input_tokens\":9,\"output_tokens\":1}}}

event: content_block_start
data: {\"type\":\"content_block_start\",\"index\":0,\"content_block\":{\"type\":\"text\",\"text\":\"\"}}

event: content_block_delta
data: {\"type\":\"content_block_delta\",\"index\":0,\"delta\":{\"type\":\"text_delta\",\"text\":\"final answer\"}}

event: content_block_stop
data: {\"type\": \"content_block_stop\",\"index\":0}

event: message_delta
data: {\"type\":\"message_delta\",\"delta\":{\"stop_reason\":\"end_turn\"},\"usage\":{\"output_tokens\":4}}

event: message_stop
data: {\"type\":\"message_stop\"}

";

/// The interactive SDK client harness: spawns `fr sdk`, a reader thread
/// collects the outbound frames in wire order, and the case reads them
/// with a deadline.
struct SdkClient {
    child: OsChild,
    stdin: BufWriter<std::process::ChildStdin>,
    frames: Arc<FrameLog>,
    reader: Option<JoinHandle<()>>,
}

/// The frame log the reader thread publishes.
struct FrameLog {
    lines: Mutex<Vec<String>>,
    cv: Condvar,
}

impl FrameLog {
    fn new() -> Arc<Self> {
        Arc::new(Self {
            lines: Mutex::new(Vec::new()),
            cv: Condvar::new(),
        })
    }

    /// Waits until a frame matching the predicate arrives; returns the
    /// log up to and including it.
    fn wait_for(&self, describe: &str, predicate: impl Fn(&Value) -> bool) -> Vec<String> {
        let mut lines = self.lines.lock().expect("lines lock");
        let deadline = Instant::now() + Duration::from_secs(20);
        loop {
            for line in lines.iter() {
                if let Ok(frame) = serde_json::from_str::<Value>(line)
                    && predicate(&frame)
                {
                    return lines.clone();
                }
            }
            assert!(
                Instant::now() < deadline,
                "timeout waiting for {describe}; got: {lines:?}"
            );
            let now = Instant::now();
            let (guard, _) = self
                .cv
                .wait_timeout(lines, deadline.saturating_duration_since(now))
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            lines = guard;
        }
    }

    fn snapshot(&self) -> Vec<String> {
        self.lines.lock().expect("lines lock").clone()
    }
}

impl SdkClient {
    /// Spawns the entry over the isolated home and the mock endpoint.
    fn spawn(home: &TempHome, base_url: &str) -> Self {
        Self::spawn_profile(home, base_url, "sdk")
    }

    /// Spawns one named profile (the sdk-preset twin) over the mock.
    fn spawn_profile(home: &TempHome, base_url: &str, profile: &str) -> Self {
        let mut command = Command::new(env!("CARGO_BIN_EXE_fr"));
        command
            .arg(profile)
            .env("FR_HOME", home.path())
            .env("DEEPSEEK_API_KEY", "test-key")
            .env("DEEPSEEK_BASE_URL", base_url)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::inherit());
        let mut child = command.spawn().expect("the fr sdk child spawns");
        let stdin = child.stdin.take().expect("the child stdin");
        let stdout = child.stdout.take().expect("the child stdout");
        let frames = FrameLog::new();
        let frames_reader = Arc::clone(&frames);
        let reader = std::thread::spawn(move || {
            let buffered = std::io::BufReader::new(stdout);
            for line in buffered.lines() {
                match line {
                    Ok(line) if !line.trim().is_empty() => {
                        frames_reader.lines.lock().expect("lines lock").push(line);
                        frames_reader.cv.notify_all();
                    }
                    Ok(_) => {}
                    Err(_) => break,
                }
            }
        });
        Self {
            child,
            stdin: BufWriter::new(stdin),
            frames,
            reader: Some(reader),
        }
    }

    /// Writes one request line.
    fn send(&mut self, frame: &Value) {
        let line = serde_json::to_string(frame).expect("frame encode");
        self.stdin
            .write_all(line.as_bytes())
            .and_then(|()| self.stdin.write_all(b"\n"))
            .and_then(|()| self.stdin.flush())
            .expect("the request writes");
    }

    fn request(&mut self, id: &str, method: &str, params: &Value) {
        self.send(&json!({
            "jsonrpc": "2.0",
            "id": id,
            "method": method,
            "params": params,
        }));
    }

    /// Finds the response for one id in the log (present by construction
    /// after `wait_for`).
    fn response_of(log: &[String], id: &str) -> Value {
        log.iter()
            .find_map(|line| {
                serde_json::from_str::<Value>(line)
                    .ok()
                    .filter(|frame| frame["id"] == json!(id) && frame.get("error").is_none())
            })
            .unwrap_or_else(|| panic!("the {id} response is missing from: {log:?}"))
    }
}

impl Drop for SdkClient {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
        if let Some(reader) = self.reader.take() {
            let _ = reader.join();
        }
    }
}

/// The stdout purity gate: no non-JSON bytes ever reach stdout.
fn assert_frames_only(log: &[String]) {
    for line in log {
        let parse = serde_json::from_str::<Value>(line);
        assert!(parse.is_ok(), "stdout carries a non-frame line: {line:?}");
    }
}

/// The protocol flow: initialize → prompt → notifications → wait → the
/// notification-before-response order → shutdown → exit 0. One scripted
/// scenario end to end, hence the length.
#[test]
fn sdk_flow_initializes_prompts_waits_and_shuts_down() {
    require_artifacts();
    let mock = MockMessages::spawn_scripted(vec![TEXT_BODY]);
    let home = TempHome::new("flow");
    let mut client = SdkClient::spawn(&home, &mock.base_url());

    // initialize: the wire-stable serverInfo.
    client.request(
        "r1",
        "initialize",
        &json!({
            "cwd": home.path(),
            "provider": "deepseek-official",
            "model": "deepseek-flash"
        }),
    );
    let log = client.frames.wait_for("the initialize response", |frame| {
        frame["id"] == json!("r1") && frame.get("result").is_some()
    });
    let response = SdkClient::response_of(&log, "r1");
    assert_eq!(
        response["result"]["serverInfo"]["name"],
        json!("fly-rafter-sdk-runtime")
    );
    assert_eq!(
        response["result"]["serverInfo"]["version"],
        json!(env!("CARGO_PKG_VERSION"))
    );

    // prompt: the enqueue receipt.
    client.request(
        "r2",
        "session/prompt",
        &json!({
            "sessionId": "sdk-e2e",
            "contentBlocks": [{ "type": "text", "text": "say hi" }]
        }),
    );
    let log = client
        .frames
        .wait_for("the prompt response", |frame| frame["id"] == json!("r2"));
    let response = SdkClient::response_of(&log, "r2");
    assert!(
        response["result"]["messageId"]
            .as_str()
            .is_some_and(|id| !id.is_empty()),
        "{response}"
    );

    // The turn settles: the final answer text event and the idle flip
    // stream before the wait response. The wait request leaves only
    // after the turn's activity streamed (the dsh client pattern: the
    // wait observes a live turn).
    client.frames.wait_for("the assistant text event", |frame| {
        frame["method"] == json!("session.event")
            && serde_json::to_string(&frame["params"]["event"]["data"])
                .is_ok_and(|data| data.contains("mocked answer"))
    });
    client.request("r3", "session/wait", &json!({ "sessionId": "sdk-e2e" }));
    let log = client
        .frames
        .wait_for("the wait response", |frame| frame["id"] == json!("r3"));
    SdkClient::response_of(&log, "r3");
    let is_text_event = |line: &str| {
        serde_json::from_str::<Value>(line).is_ok_and(|frame| {
            frame["method"] == json!("session.event")
                && serde_json::to_string(&frame["params"]["event"]["data"])
                    .is_ok_and(|data| data.contains("mocked answer"))
        })
    };
    let text_events: Vec<usize> = log
        .iter()
        .enumerate()
        .filter(|(_, line)| is_text_event(line))
        .map(|(index, _)| index)
        .collect();
    assert!(
        !text_events.is_empty(),
        "the assistant text event streamed: {log:?}"
    );
    let wait_index = log
        .iter()
        .position(|line| {
            serde_json::from_str::<Value>(line).is_ok_and(|frame| frame["id"] == json!("r3"))
        })
        .expect("the wait response position");
    assert!(
        text_events.iter().all(|index| *index < wait_index),
        "notifications precede the wait response: {log:?}"
    );
    let status_events = log
        .iter()
        .filter(|line| {
            serde_json::from_str::<Value>(line)
                .is_ok_and(|frame| frame["method"] == json!("session.status"))
        })
        .count();
    assert!(status_events >= 2, "the status flips streamed: {log:?}");

    // shutdown: the response, then exit 0.
    client.request("r4", "shutdown", &json!({}));
    let log = client
        .frames
        .wait_for("the shutdown response", |frame| frame["id"] == json!("r4"));
    SdkClient::response_of(&log, "r4");
    let status = client.child.wait().expect("the child exits");
    assert_eq!(status.code(), Some(0), "the process exits zero");
    let final_log = client.frames.snapshot();
    assert_frames_only(&final_log);
}

/// The protocol edges over the wire: wait on an unknown id refuses
/// without creating, malformed lines and unknown methods behave, and the
/// frames stay JSON-only.
#[test]
fn sdk_protocol_edges_refuse_and_ignore_over_the_wire() {
    require_artifacts();
    let mock = MockMessages::spawn_scripted(vec![TEXT_BODY]);
    let home = TempHome::new("edges");
    let mut client = SdkClient::spawn(&home, &mock.base_url());

    client.request(
        "r1",
        "initialize",
        &json!({
            "cwd": home.path(),
            "provider": "deepseek-official",
            "model": "deepseek-flash"
        }),
    );
    let _ = client.frames.wait_for("the initialize response", |frame| {
        frame["id"] == json!("r1") && frame.get("result").is_some()
    });

    // wait on a never-existing session refuses and creates nothing.
    client.request("r2", "session/wait", &json!({ "sessionId": "ghost" }));
    let log = client.frames.wait_for("the wait refusal", |frame| {
        frame["id"] == json!("r2") && frame.get("error").is_some()
    });
    let error = log
        .iter()
        .find_map(|line| {
            serde_json::from_str::<Value>(line)
                .ok()
                .filter(|frame| frame["id"] == json!("r2"))
        })
        .expect("the refusal frame");
    assert!(
        error["error"]["message"]
            .as_str()
            .is_some_and(|text| text.contains("unknown SDK session: ghost")),
        "{error}"
    );

    // An unknown method answers -32603 (the default handler face).
    client.request("r3", "session/load", &json!({}));
    let _ = client
        .frames
        .wait_for("the unknown-method refusal", |frame| {
            frame["id"] == json!("r3")
        });
    let error = client
        .frames
        .snapshot()
        .iter()
        .find_map(|line| {
            serde_json::from_str::<Value>(line)
                .ok()
                .filter(|frame| frame["id"] == json!("r3"))
        })
        .expect("the unknown-method frame");
    assert_eq!(error["error"]["code"], json!(-32_603), "{error}");

    // Malformed lines are ignored (no error frame for them).
    client
        .stdin
        .write_all(b"this is not json\n")
        .and_then(|()| client.stdin.flush())
        .expect("the malformed line writes");
    client.request("r4", "shutdown", &json!({}));
    let log = client
        .frames
        .wait_for("the shutdown response", |frame| frame["id"] == json!("r4"));
    SdkClient::response_of(&log, "r4");
    let status = client.child.wait().expect("the child exits");
    assert_eq!(status.code(), Some(0), "the process exits zero");
    let final_log = client.frames.snapshot();
    assert_frames_only(&final_log);
    assert!(
        !final_log.iter().any(|line| line.contains("not json")),
        "the malformed line produced no frame: {final_log:?}"
    );
}

/// The descendant-covering wait: the parent's model calls the `subagent`
/// tool, the local child runs its own turn on the same mock, and the
/// root's wait returns only after the child settles.
#[test]
fn sdk_wait_covers_managed_descendants() {
    require_artifacts();
    // Connection 1: the parent's tool_use turn; connection 2: the
    // child's answer turn; connection 3: the parent's final turn.
    let subagent_call = r#": ping

event: message_start
data: {"type":"message_start","message":{"usage":{"input_tokens":5,"output_tokens":1}}}

event: content_block_start
data: {"type":"content_block_start","index":0,"content_block":{"type":"tool_use","id":"call_sub_1","name":"subagent","input":{"prompt":"research the thing","description":"research"}}}

event: content_block_stop
data: {"type":"content_block_stop","index":0}

event: message_delta
data: {"type":"message_delta","delta":{"stop_reason":"tool_use"},"usage":{"output_tokens":12}}

event: message_stop
data: {"type":"message_stop"}

"#;
    let mock = MockMessages::spawn_scripted(vec![subagent_call, CHILD_BODY, FINAL_BODY]);
    let home = TempHome::new("descendants");
    let mut client = SdkClient::spawn(&home, &mock.base_url());

    client.request(
        "r1",
        "initialize",
        &json!({
            "cwd": home.path(),
            "provider": "deepseek-official",
            "model": "deepseek-flash"
        }),
    );
    let _ = client.frames.wait_for("the initialize response", |frame| {
        frame["id"] == json!("r1") && frame.get("result").is_some()
    });

    client.request(
        "r2",
        "session/prompt",
        &json!({
            "sessionId": "sdk-parent",
            "contentBlocks": [{ "type": "text", "text": "delegate the research" }]
        }),
    );
    let _ = client
        .frames
        .wait_for("the prompt response", |frame| frame["id"] == json!("r2"));

    // The subagent edges stream (the started edge from the manager's
    // creation emission, the finished edge from the settlement).
    let log = client.frames.wait_for("the started notification", |frame| {
        frame["method"] == json!("subagent.started")
    });
    assert!(
        log.iter().any(|line| {
            serde_json::from_str::<Value>(line).is_ok_and(|frame| {
                frame["method"] == json!("subagent.started")
                    && frame["params"]["parentSessionId"].as_str().is_some()
                    && frame["params"]["childSessionId"].as_str().is_some()
            })
        }),
        "the started edge carries the session ids: {log:?}"
    );

    // The wait covers the whole tree: the parent's final turn lands and
    // the response follows the child's events.
    client.request("r3", "session/wait", &json!({ "sessionId": "sdk-parent" }));
    let log = client
        .frames
        .wait_for("the wait response", |frame| frame["id"] == json!("r3"));
    SdkClient::response_of(&log, "r3");
    let wait_index = log
        .iter()
        .position(|line| {
            serde_json::from_str::<Value>(line).is_ok_and(|frame| frame["id"] == json!("r3"))
        })
        .expect("the wait response position");
    assert!(
        log.iter().any(|line| {
            serde_json::from_str::<Value>(line).is_ok_and(|frame| {
                frame["method"] == json!("subagent.finished")
                    && frame["params"]["status"] == json!("ok")
                    && frame["params"]["stopReason"] == json!("completed")
            })
        }),
        "the finished edge streamed ok: {log:?}"
    );
    let finished_index = log
        .iter()
        .position(|line| {
            serde_json::from_str::<Value>(line)
                .is_ok_and(|frame| frame["method"] == json!("subagent.finished"))
        })
        .expect("the finished position");
    assert!(
        finished_index < wait_index,
        "the finished edge precedes the wait response: {log:?}"
    );

    client.request("r4", "shutdown", &json!({}));
    let _ = client
        .frames
        .wait_for("the shutdown response", |frame| frame["id"] == json!("r4"));
    let status = client.child.wait().expect("the child exits");
    assert_eq!(status.code(), Some(0), "the process exits zero");
}

/// While the answerer waits for the client's decision, the server
/// plugin's instance lock stays free: another client request answers
/// before the question is settled (the independent answerer activation
/// owns the waiting endpoint call).
fn assert_working_directory_answers_while_question_pending(client: &mut SdkClient) {
    client.request(
        "r-concurrent",
        "session/working-directory/get",
        &json!({ "sessionId": "sdk-ask" }),
    );
    let concurrent = client
        .frames
        .wait_for("the concurrent client response", |frame| {
            frame["id"] == json!("r-concurrent") && frame.get("result").is_some()
        });
    let concurrent_response = SdkClient::response_of(&concurrent, "r-concurrent");
    assert!(
        concurrent_response["result"]["cwd"]
            .as_str()
            .is_some_and(|cwd| !cwd.is_empty()),
        "{concurrent_response}"
    );
}

/// The bidirectional answerer bridge over the real assembly: the model
/// calls `ask_user_question`, the SDK server sends `user-question/ask`
/// to the client, the client answers, and the tool result completes the
/// turn.
#[test]
fn sdk_flow_bridges_user_questions_over_the_wire() {
    require_artifacts();
    let ask_call = r#": ping

event: message_start
data: {"type":"message_start","message":{"usage":{"input_tokens":5,"output_tokens":1}}}

event: content_block_start
data: {"type":"content_block_start","index":0,"content_block":{"type":"tool_use","id":"call_ask_1","name":"ask_user_question","input":{"questions":[{"id":"format","question":"Which format?","options":[{"label":"CSV"},{"label":"JSON"}]}]}}}

event: content_block_stop
data: {"type":"content_block_stop","index":0}

event: message_delta
data: {"type":"message_delta","delta":{"stop_reason":"tool_use"},"usage":{"output_tokens":12}}

event: message_stop
data: {"type":"message_stop"}

"#;
    let mock = MockMessages::spawn_scripted(vec![ask_call, FINAL_BODY]);
    let home = TempHome::new("ask");
    let mut client = SdkClient::spawn(&home, &mock.base_url());

    client.request(
        "r1",
        "initialize",
        &json!({
            "cwd": home.path(),
            "provider": "deepseek-official",
            "model": "deepseek-flash",
            "capabilities": { "userQuestions": true }
        }),
    );
    let _ = client.frames.wait_for("the initialize response", |frame| {
        frame["id"] == json!("r1") && frame.get("result").is_some()
    });
    client.request(
        "r2",
        "session/prompt",
        &json!({
            "sessionId": "sdk-ask",
            "contentBlocks": [{ "type": "text", "text": "ask me" }]
        }),
    );
    let _ = client
        .frames
        .wait_for("the prompt response", |frame| frame["id"] == json!("r2"));

    let log = client
        .frames
        .wait_for("the user-question request", |frame| {
            frame["method"] == json!("user-question/ask")
        });
    let request = log
        .iter()
        .find_map(|line| {
            serde_json::from_str::<Value>(line)
                .ok()
                .filter(|frame| frame["method"] == json!("user-question/ask"))
        })
        .expect("the outbound user-question request");
    assert_eq!(request["params"]["sessionId"], json!("sdk-ask"));
    assert!(
        request["params"]["requestId"]
            .as_str()
            .is_some_and(|id| !id.is_empty()),
        "{request}"
    );
    assert_eq!(
        request["params"]["questions"][0]["id"],
        json!("format"),
        "{request}"
    );
    assert_eq!(
        request["params"]["questions"][0]["options"][0]["label"],
        json!("CSV"),
        "{request}"
    );
    // While the answerer waits for the client's decision, the server
    // plugin's instance lock stays free: another client request answers
    // before the question is settled (the independent answerer
    // activation owns the waiting endpoint call).
    assert_working_directory_answers_while_question_pending(&mut client);
    client.send(&json!({
        "jsonrpc": "2.0",
        "id": request["id"],
        "result": {
            "answers": [
                { "id": "format", "selected": ["CSV"], "custom": "include a header" }
            ]
        }
    }));

    client.request("r3", "session/wait", &json!({ "sessionId": "sdk-ask" }));
    let log = client
        .frames
        .wait_for("the wait response", |frame| frame["id"] == json!("r3"));
    let wait = SdkClient::response_of(&log, "r3");
    assert_eq!(wait["result"], json!({}), "{wait}");

    client.request("r4", "shutdown", &json!({}));
    let log = client
        .frames
        .wait_for("the shutdown response", |frame| frame["id"] == json!("r4"));
    SdkClient::response_of(&log, "r4");
    let status = client.child.wait().expect("the child exits");
    assert_eq!(status.code(), Some(0), "the process exits zero");
    let final_log = client.frames.snapshot();
    assert_frames_only(&final_log);
}

/// The entry faces: help prints the usage, stdin EOF exits zero without
/// stdout noise, and the dump selects the sdk bundle.
#[test]
fn sdk_entry_help_eof_and_dump() {
    require_artifacts();
    let home = TempHome::new("entry");

    let output = Command::new(env!("CARGO_BIN_EXE_fr"))
        .arg("sdk")
        .arg("--help")
        .env("FR_HOME", home.path())
        .output()
        .expect("the fr binary runs");
    assert_eq!(output.status.code(), Some(0), "help exits zero");
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(
        stdout.contains("Usage: fr sdk [--help]"),
        "the help prints the sdk usage: {stdout}"
    );

    let output = Command::new(env!("CARGO_BIN_EXE_fr"))
        .arg("sdk")
        .env("FR_HOME", home.path())
        .stdin(Stdio::null())
        .output()
        .expect("the fr binary runs");
    assert_eq!(
        output.status.code(),
        Some(0),
        "stdin EOF exits zero: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(
        stdout.is_empty(),
        "stdout carries no bytes outside the protocol: {stdout:?}"
    );

    let output = Command::new(env!("CARGO_BIN_EXE_fr"))
        .arg("dump-config")
        .arg("--profile")
        .arg("sdk")
        .arg("--default-only")
        .env("FR_HOME", home.path())
        .output()
        .expect("the fr binary runs");
    assert_eq!(
        output.status.code(),
        Some(0),
        "the sdk dump succeeds: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(
        stdout.contains("sdk-entry"),
        "the sdk row is dumped: {stdout}"
    );
    assert!(stdout.contains("fr-sdk"), "the sdk plugin is dumped");
    assert!(
        !stdout.contains("headless-entry") && !stdout.contains("acp-entry"),
        "only the sdk entry row mounts: {stdout}"
    );
}

/// The sdk-preset profile: help prints the SDK usage and the default dump
/// carries the preset-enabled SDK entry row.
#[test]
fn sdk_preset_profile_help_and_dump() {
    require_artifacts();
    let home = TempHome::new("entry-preset");

    let output = Command::new(env!("CARGO_BIN_EXE_fr"))
        .arg("sdk-preset")
        .arg("--help")
        .env("FR_HOME", home.path())
        .output()
        .expect("the fr binary runs");
    assert_eq!(output.status.code(), Some(0), "help exits zero");
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(
        stdout.contains("Usage: fr sdk-preset [--help]"),
        "the help prints the sdk-preset profile usage: {stdout}"
    );

    let output = Command::new(env!("CARGO_BIN_EXE_fr"))
        .arg("dump-config")
        .arg("--profile")
        .arg("sdk-preset")
        .arg("--default-only")
        .env("FR_HOME", home.path())
        .output()
        .expect("the fr binary runs");
    assert_eq!(
        output.status.code(),
        Some(0),
        "the sdk-preset dump succeeds: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(
        stdout.contains("sdk-entry"),
        "the sdk row is dumped: {stdout}"
    );
    assert!(
        stdout.contains("fr-sdk"),
        "the sdk plugin is dumped: {stdout}"
    );
    assert!(
        stdout.contains("agent-presets: true"),
        "the sdk-preset layer enables agent presets: {stdout}"
    );
    assert!(
        stdout.contains("profile: sdk-preset"),
        "the sdk-preset layer declares its profile name: {stdout}"
    );
    assert!(
        !stdout.contains("headless-entry") && !stdout.contains("acp-entry"),
        "only the sdk entry row mounts: {stdout}"
    );
}

/// The first model request's tool names (parsed from the captured body).
fn first_model_request_tools(mock: &MockMessages) -> Vec<String> {
    let requests = mock.requests();
    let request = requests
        .first()
        .expect("the first model request was captured");
    let body = request
        .split_once("\r\n\r\n")
        .map_or(request.as_str(), |(_, body)| body);
    let parsed: Value = serde_json::from_str(body).expect("the model request body is JSON");
    parsed["tools"]
        .as_array()
        .expect("the model request lists tools")
        .iter()
        .filter_map(|tool| tool["name"].as_str().map(str::to_owned))
        .collect()
}

/// Recursively collects one home's `session.v4.jsonl` artifacts.
fn collect_session_logs(dir: &std::path::Path, found: &mut Vec<std::path::PathBuf>) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_dir() {
            collect_session_logs(&path, found);
        } else if path
            .file_name()
            .is_some_and(|name| name.to_string_lossy().starts_with("session.v4.jsonl"))
        {
            found.push(path);
        }
    }
}

/// The sdk-preset profile over the real composition: a session created by
/// the SDK server records the registry default preset in its header.
#[test]
fn sdk_preset_profile_composes_sessions_from_the_preset_registry() {
    require_artifacts();
    let mock = MockMessages::spawn_scripted(vec![TEXT_BODY]);
    let home = TempHome::new("preset-flow");
    let mut client = SdkClient::spawn_profile(&home, &mock.base_url(), "sdk-preset");
    client.request(
        "r1",
        "initialize",
        &json!({
            "cwd": home.path(),
            "provider": "deepseek-official",
            "model": "deepseek-flash"
        }),
    );
    let log = client.frames.wait_for("the initialize response", |frame| {
        frame["id"] == json!("r1") && frame.get("result").is_some()
    });
    SdkClient::response_of(&log, "r1");
    client.request(
        "r2",
        "session/prompt",
        &json!({
            "sessionId": "sdk-preset-e2e",
            "contentBlocks": [{ "type": "text", "text": "say hi" }]
        }),
    );
    client
        .frames
        .wait_for("the prompt response", |frame| frame["id"] == json!("r2"));
    client.frames.wait_for("the assistant text event", |frame| {
        frame["method"] == json!("session.event")
            && serde_json::to_string(&frame["params"]["event"]["data"])
                .is_ok_and(|data| data.contains("mocked answer"))
    });
    client.request(
        "r3",
        "session/wait",
        &json!({ "sessionId": "sdk-preset-e2e" }),
    );
    let log = client
        .frames
        .wait_for("the wait response", |frame| frame["id"] == json!("r3"));
    SdkClient::response_of(&log, "r3");
    client.request("r4", "shutdown", &json!({}));
    let log = client
        .frames
        .wait_for("the shutdown response", |frame| frame["id"] == json!("r4"));
    SdkClient::response_of(&log, "r4");
    let status = client.child.wait().expect("the child exits");
    assert_eq!(status.code(), Some(0), "the process exits zero");
    let final_log = client.frames.snapshot();
    assert_frames_only(&final_log);

    // The standard preset's tool restriction applied to the first model
    // request: hosted tools outside the allow list are masked, and the
    // subagent model list is present.
    let tool_names = first_model_request_tools(&mock);
    assert!(
        tool_names.iter().any(|name| name == "bash"),
        "the standard preset exposes bash: {tool_names:?}"
    );
    assert!(
        tool_names.iter().any(|name| name == "list_subagent_models"),
        "the standard preset exposes the subagent model list: {tool_names:?}"
    );
    assert!(
        !tool_names.iter().any(|name| name == "terminal_open"),
        "the standard preset masks tools outside its allow list: {tool_names:?}"
    );

    let mut logs = Vec::new();
    collect_session_logs(&home.path().join("sessions"), &mut logs);
    assert_eq!(logs.len(), 1, "exactly one session log: {logs:?}");
    let bytes = std::fs::read(&logs[0]).expect("the log reads");
    let text = if logs[0].to_string_lossy().ends_with(".zstd") {
        zstd::stream::decode_all(bytes.as_slice()).expect("the log decodes")
    } else {
        bytes
    };
    let text = String::from_utf8(text).expect("the log is utf-8");
    let header: Value =
        serde_json::from_str(text.lines().next().expect("the header line")).expect("header json");
    assert_eq!(
        header["agentPreset"],
        json!("standard"),
        "the SDK preset profile records the registry default: {header}"
    );
}
