//! The goal-round driver process-level e2e: a real `fr headless` child over
//! real cdylib artifacts creates an armed goal from the first (direct-human)
//! turn, then the driver automatically queues the `<goal_round>` continuation
//! rounds until the configured cap records the `round-limit` blocker.

mod common;

use std::net::{TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;

/// The artifacts the headless composition resolves through (the new driver
/// plus every service it injects).
const REQUIRED_ARTIFACTS: &[&str] = &[
    "fr-goal-round-driver",
    "fr-tools-builtin",
    "fr-subagent",
    "fr-agent-loop",
    "fr-session-store",
    "fr-session-projections",
    "fr-session-folds",
    "fr-session-projection-cache",
    "fr-system-prompt",
    "fr-tools",
    "fr-shell",
    "fr-sandbox",
    "fr-approval",
    "fr-permission-presets",
    "fr-compaction",
    "fr-llm",
    "fr-llm-deepseek",
    "fr-llm-openai",
    "fr-llm-anthropic",
    "fr-headless",
    "fr-net",
    "fr-storage",
    "fr-attachment",
    "fr-token-meter",
    "fr-guard-timeout",
    "fr-guard-repeat-reminder",
    "fr-ptc",
];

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
        let dir =
            std::env::temp_dir().join(format!("fr-goal-e2e-{label}-{}", uuid::Uuid::new_v4()));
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

/// One scripted Messages SSE server capturing every conversation request
/// body (the auxiliary title request is answered with the shared rejection
/// and never consumes a scripted body).
struct ScriptedMock {
    stop: Arc<AtomicBool>,
    handle: Option<JoinHandle<()>>,
    port: u16,
    requests: Arc<Mutex<Vec<String>>>,
}

impl ScriptedMock {
    fn spawn(bodies: Vec<&'static str>) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").expect("the mock binds");
        let port = listener.local_addr().expect("the mock addr").port();
        let stop = Arc::new(AtomicBool::new(false));
        let stop_thread = Arc::clone(&stop);
        let requests = Arc::new(Mutex::new(Vec::new()));
        let captured = Arc::clone(&requests);
        let handle = std::thread::spawn(move || {
            let mut served = 0_usize;
            while let Ok((mut stream, _)) = listener.accept() {
                if stop_thread.load(Ordering::Acquire) {
                    break;
                }
                let request = common::read_http_request(&mut stream);
                if common::is_title_request(&request) {
                    common::answer_title_rejection(&mut stream);
                    continue;
                }
                if common::is_model_listing_request(&request) {
                    common::answer_model_listing(&mut stream);
                    continue;
                }
                captured.lock().expect("requests lock").push(request);
                let body = bodies[served.min(bodies.len() - 1)];
                common::answer_scripted(&mut stream, body);
                served += 1;
            }
        });
        Self {
            stop,
            handle: Some(handle),
            port,
            requests,
        }
    }

    fn base_url(&self) -> String {
        format!("http://127.0.0.1:{}", self.port)
    }

    fn requests(&self) -> Vec<String> {
        self.requests.lock().expect("requests lock").clone()
    }
}

impl Drop for ScriptedMock {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Release);
        let _ = TcpStream::connect(("127.0.0.1", self.port));
        if let Some(handle) = self.handle.take() {
            let _ = handle.join();
        }
    }
}

/// The first exchange: one `create_goal` tool call with a two-round cap (the
/// direct-human turn authorizes creation).
const CREATE_GOAL_CALL_BODY: &str = ": ping

event: message_start
data: {\"type\":\"message_start\",\"message\":{\"usage\":{\"input_tokens\":5,\"output_tokens\":1}}}

event: content_block_start
data: {\"type\":\"content_block_start\",\"index\":0,\"content_block\":{\"type\":\"tool_use\",\"id\":\"call_goal_1\",\"name\":\"create_goal\",\"input\":{}}}

event: content_block_delta
data: {\"type\":\"content_block_delta\",\"index\":0,\"delta\":{\"type\":\"input_json_delta\",\"partial_json\":\"{\\\"objective\\\": \\\"ship verified support\\\", \\\"max_goal_rounds\\\": 2}\"}}

event: content_block_stop
data: {\"type\":\"content_block_stop\",\"index\":0}

event: message_delta
data: {\"type\":\"message_delta\",\"delta\":{\"stop_reason\":\"tool_use\"},\"usage\":{\"output_tokens\":12}}

event: message_stop
data: {\"type\":\"message_stop\"}

";

/// The seed turn's post-tool continuation.
const SEED_TURN_FINAL_BODY: &str = ": ping

event: message_start
data: {\"type\":\"message_start\",\"message\":{\"usage\":{\"input_tokens\":5,\"output_tokens\":1}}}

event: content_block_start
data: {\"type\":\"content_block_start\",\"index\":0,\"content_block\":{\"type\":\"text\",\"text\":\"\"}}

event: content_block_delta
data: {\"type\":\"content_block_delta\",\"index\":0,\"delta\":{\"type\":\"text_delta\",\"text\":\"goal started\"}}

event: content_block_stop
data: {\"type\":\"content_block_stop\",\"index\":0}

event: message_delta
data: {\"type\":\"message_delta\",\"delta\":{\"stop_reason\":\"end_turn\"},\"usage\":{\"output_tokens\":4}}

event: message_stop
data: {\"type\":\"message_stop\"}

";

/// One goal-round turn answer (repeats for round 2).
const ROUND_FINAL_BODY: &str = ": ping

event: message_start
data: {\"type\":\"message_start\",\"message\":{\"usage\":{\"input_tokens\":5,\"output_tokens\":1}}}

event: content_block_start
data: {\"type\":\"content_block_start\",\"index\":0,\"content_block\":{\"type\":\"text\",\"text\":\"\"}}

event: content_block_delta
data: {\"type\":\"content_block_delta\",\"index\":0,\"delta\":{\"type\":\"text_delta\",\"text\":\"round work done\"}}

event: content_block_stop
data: {\"type\":\"content_block_stop\",\"index\":0}

event: message_delta
data: {\"type\":\"message_delta\",\"delta\":{\"stop_reason\":\"end_turn\"},\"usage\":{\"output_tokens\":4}}

event: message_stop
data: {\"type\":\"message_stop\"}

";

#[test]
fn an_armed_goal_continues_rounds_until_the_cap_blocks_it() {
    require_artifacts();
    let mock = ScriptedMock::spawn(vec![
        CREATE_GOAL_CALL_BODY,
        SEED_TURN_FINAL_BODY,
        ROUND_FINAL_BODY,
    ]);
    let home = TempHome::new("rounds");
    let output = Command::new(env!("CARGO_BIN_EXE_fr"))
        .arg("headless")
        .arg("start a goal")
        .env("FR_HOME", home.path())
        .env("DEEPSEEK_API_KEY", "test-key")
        .env("DEEPSEEK_BASE_URL", mock.base_url())
        .output()
        .expect("the fr binary runs");
    let status = output.status;
    let stderr_text = String::from_utf8_lossy(&output.stderr).into_owned();
    let stdout_text = String::from_utf8_lossy(&output.stdout).into_owned();
    assert_eq!(
        status.code(),
        Some(0),
        "stdout={stdout_text:?} stderr={stderr_text}"
    );
    let requests = mock.requests();
    let round_requests: Vec<&String> = requests
        .iter()
        .filter(|request| request.contains("<goal_round>"))
        .collect();
    assert_eq!(
        round_requests.len(),
        2,
        "two goal rounds run under the two-round cap; requests={} stderr={stderr_text}",
        requests.len()
    );
    assert!(
        round_requests[0].contains("Round: 1/2"),
        "{}",
        round_requests[0]
    );
    assert!(
        round_requests[0].contains("ship verified support"),
        "the round prompt names the JSON-quoted objective"
    );
    assert!(
        round_requests[1].contains("Round: 2/2"),
        "{}",
        round_requests[1]
    );
    assert_eq!(
        requests.len(),
        4,
        "the seed turn's two requests plus two rounds; the round cap records a blocker instead of a third round"
    );
}
