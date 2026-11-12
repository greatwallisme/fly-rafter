//! The M3 delegation-bridge e2e (Q8A): the shipped headless profile plus
//! a `--patch` overlay mounting `fr-subagent-acp`. The parent's scripted
//! model calls the `subagent` tool; the bridge spawns a real `fr acp`
//! child over stdio; the child's answer returns to the parent session as
//! the settlement notice.

use std::io::{Read as _, Write as _};
use std::net::{TcpListener, TcpStream};
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

/// Every first-party plugin crate the patched headless composition
/// resolves to a real cdylib artifact (the acp entry's list plus the
/// bridge row the patch mounts).
const REQUIRED_ARTIFACTS: &[&str] = &[
    "fr_acp",
    "fr_mcp_mount",
    "fr_agent_loop",
    "fr_session",
    "fr_subagent",
    "fr_subagent_acp",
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
    "fr_mcp",
    "fr_mcp_resources",
    "fr_ptc",
    "fr_llm_deepseek",
    "fr_llm_openai",
    "fr_llm_anthropic",
    "fr_llm_retry",
    "fr_working_directory",
    "fr_guard_timeout",
    "fr_guard_repeat_reminder",
    "fr_headless",
];

/// The process-level serialization gate (the headless e2e's contract).
static E2E_GATE: std::sync::Mutex<()> = std::sync::Mutex::new(());

/// The artifact search dirs (the assembly resolver twin).
fn artifact_dirs() -> Vec<PathBuf> {
    let mut dirs: Vec<PathBuf> = Vec::new();
    if let Some(paths) = std::env::var_os("FR_PLUGIN_PATH") {
        dirs.extend(std::env::split_paths(&paths));
    }
    if let Ok(exe) = std::env::current_exe()
        && let Some(dir) = exe.parent()
    {
        dirs.push(dir.to_path_buf());
        if let Some(parent) = dir.parent() {
            dirs.push(parent.to_path_buf());
        }
    }
    dirs
}

/// Fails loud with the build instruction when an artifact is missing.
fn require_artifacts() {
    let dirs = artifact_dirs();
    let missing: Vec<&str> = REQUIRED_ARTIFACTS
        .iter()
        .filter(|name| {
            !dirs
                .iter()
                .any(|dir| dir.join(format!("lib{name}.so")).exists())
        })
        .copied()
        .collect();
    assert!(
        missing.is_empty(),
        "missing cdylib artifacts {missing:?}; run `cargo build --workspace` first"
    );
}

/// A unique scratch directory (home or workspace), removed on drop.
struct TempDir(PathBuf);

impl TempDir {
    fn new(label: &str) -> Self {
        let dir = std::env::temp_dir().join(format!(
            "fr-acp-delegate-{label}-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map_or(0, |duration| duration.as_nanos())
        ));
        std::fs::create_dir_all(&dir).expect("temp dir");
        Self(dir)
    }

    fn path(&self) -> &Path {
        &self.0
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// One scripted Messages SSE server (connection N receives `bodies[N]`,
/// then the last body repeats).
struct MockMessages {
    stop: Arc<AtomicBool>,
    handle: Option<JoinHandle<()>>,
    port: u16,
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
        let handle = std::thread::spawn(move || {
            let mut served = 0_usize;
            while !stop_thread.load(Ordering::Acquire) {
                if let Ok((mut stream, _)) = listener.accept() {
                    // The full request must be read before answering: a
                    // single read can return mid-request (TCP segment
                    // splits under load), which silently dropped the
                    // `"purpose":"session-title"` marker (the 500 branch
                    // never fired) and raced an RST against a still-open
                    // client write once the request outgrew one read
                    // window.
                    let peer = stream
                        .peer_addr()
                        .map(|addr| addr.to_string())
                        .unwrap_or_default();
                    eprintln!("[mock] accepted {peer}");
                    let Some(bytes) = read_request(&mut stream) else {
                        eprintln!("[mock] {peer} request read failed");
                        continue;
                    };
                    // The auxiliary title request errors: its record stays
                    // logged, the provider work cancels, and no scripted
                    // body is consumed (the default assembly carries the
                    // title face on every session). The M1 assembly mounts
                    // no extensions service, so the `purpose` marker never
                    // serializes into the body — match the verbatim title
                    // system prompt instead.
                    let request = String::from_utf8_lossy(&bytes).into_owned();
                    if request.contains("\"purpose\":\"session-title\"")
                        || request
                            .contains("Create a concise title for an AI coding-assistant session")
                    {
                        let response = "HTTP/1.1 500 Internal Server Error\r\nContent-Length: 0\r\nConnection: close\r\n\r\n";
                        let _ = stream.write_all(response.as_bytes());
                        let _ = stream.shutdown(std::net::Shutdown::Both);
                        continue;
                    }
                    let body = bodies[served.min(bodies.len() - 1)];
                    let response = format!(
                        "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nConnection: close\r\n\r\n{body}"
                    );
                    let _ = stream.write_all(response.as_bytes());
                    let _ = stream.shutdown(std::net::Shutdown::Both);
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
        }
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

/// Reads one full HTTP request: the header block, then exactly the
/// Content-Length body bytes. Returns none when the connection dies
/// mid-read.
fn read_request(stream: &mut TcpStream) -> Option<Vec<u8>> {
    let mut buf: Vec<u8> = Vec::new();
    let mut chunk = [0_u8; 4096];
    let header_end = loop {
        match stream.read(&mut chunk) {
            Ok(0) | Err(_) => return None,
            Ok(n) => {
                if std::env::var_os("FR_KERNEL_DEBUG").is_some() {
                    eprintln!(
                        "[mock] read {} bytes total {} (head: {:?})",
                        n,
                        buf.len() + n,
                        String::from_utf8_lossy(&chunk[..n.min(64)])
                    );
                }
                buf.extend_from_slice(&chunk[..n]);
                if let Some(end) = buf.windows(4).position(|window| window == b"\r\n\r\n") {
                    break end + 4;
                }
                if buf.len() > 1024 * 1024 {
                    return None;
                }
            }
        }
    };
    let headers = String::from_utf8_lossy(&buf[..header_end]).into_owned();
    let content_length: usize = headers
        .lines()
        .find(|line| line.to_ascii_lowercase().starts_with("content-length:"))
        .and_then(|line| line.split(':').nth(1))
        .and_then(|value| value.trim().parse().ok())
        .unwrap_or(0);
    while buf.len() < header_end + content_length {
        match stream.read(&mut chunk) {
            Ok(0) | Err(_) => break,
            Ok(n) => buf.extend_from_slice(&chunk[..n]),
        }
    }
    Some(buf)
}

/// Runs one command with a hard wall-clock cap: a lost settlement wakeup
/// must fail the test instead of hanging the gate. The command gets its
/// own process group so the timeout path can kill the whole tree: the
/// bridge's `fr acp` grandchild inherits the stderr pipe (`stderr:
/// inherit` in the subprocess spawn), and killing the fr process alone
/// would leave that pipe open past the cap while `wait_with_output`
/// blocks on EOF.
fn run_with_watchdog(mut command: Command, timeout: Duration) -> (std::process::Output, bool) {
    command
        .process_group(0)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    let mut child = command.spawn().expect("the fr binary spawns");
    let deadline = Instant::now() + timeout;
    loop {
        match child.try_wait().expect("the child status") {
            Some(_) => {
                return (child.wait_with_output().expect("the child output"), false);
            }
            None if Instant::now() >= deadline => {
                // The grandchild holds inherited pipe fds; killing the
                // whole group is the only way they all close.
                //
                // SAFETY: killpg only delivers a signal to the child's own
                // process group; no pointers are involved and a stale group
                // id merely fails with ESRCH.
                let _ = unsafe { libc::killpg(child.id() as libc::pid_t, libc::SIGKILL) };
                return (child.wait_with_output().expect("the child output"), true);
            }
            None => std::thread::sleep(Duration::from_millis(50)),
        }
    }
}

/// The parent's first exchange: the `subagent` tool call (the delegation
/// binding the patch points at the ACP provider).
const PARENT_TOOL_CALL_BODY: &str = ": ping

event: message_start
data: {\"type\":\"message_start\",\"message\":{\"usage\":{\"input_tokens\":11,\"output_tokens\":1}}}

event: content_block_start
data: {\"type\":\"content_block_start\",\"index\":0,\"content_block\":{\"type\":\"tool_use\",\"id\":\"call_sub_1\",\"name\":\"subagent\",\"input\":{}}}

event: content_block_delta
data: {\"type\":\"content_block_delta\",\"index\":0,\"delta\":{\"type\":\"input_json_delta\",\"partial_json\":\"{\\\"description\\\": \\\"prove the bridge\\\", \\\"prompt\\\": \\\"Prove the ACP delegation bridge.\\\"}\"}}

event: content_block_stop
data: {\"type\":\"content_block_stop\",\"index\":0}

event: message_delta
data: {\"type\":\"message_delta\",\"delta\":{\"stop_reason\":\"tool_use\"},\"usage\":{\"output_tokens\":12}}

event: message_stop
data: {\"type\":\"message_stop\"}

";

/// The parent's closing text after the tool result.
const PARENT_FINAL_BODY: &str = ": ping

event: message_start
data: {\"type\":\"message_start\",\"message\":{\"usage\":{\"input_tokens\":21,\"output_tokens\":1}}}

event: content_block_start
data: {\"type\":\"content_block_start\",\"index\":0,\"content_block\":{\"type\":\"text\",\"text\":\"\"}}

event: content_block_delta
data: {\"type\":\"content_block_delta\",\"index\":0,\"delta\":{\"type\":\"text_delta\",\"text\":\"parent finished.\"}}

event: content_block_stop
data: {\"type\":\"content_block_stop\",\"index\":0}

event: message_delta
data: {\"type\":\"message_delta\",\"delta\":{\"stop_reason\":\"end_turn\"},\"usage\":{\"output_tokens\":4}}

event: message_stop
data: {\"type\":\"message_stop\"}

";

/// The child ACP agent's provider exchange: the answer the bridge folds
/// from `agent_message_chunk` text.
const CHILD_ANSWER_BODY: &str = ": ping

event: message_start
data: {\"type\":\"message_start\",\"message\":{\"usage\":{\"input_tokens\":9,\"output_tokens\":1}}}

event: content_block_start
data: {\"type\":\"content_block_start\",\"index\":0,\"content_block\":{\"type\":\"text\",\"text\":\"\"}}

event: content_block_delta
data: {\"type\":\"content_block_delta\",\"index\":0,\"delta\":{\"type\":\"text_delta\",\"text\":\"child bridge answer.\"}}

event: content_block_stop
data: {\"type\":\"content_block_stop\",\"index\":0}

event: message_delta
data: {\"type\":\"message_delta\",\"delta\":{\"stop_reason\":\"end_turn\"},\"usage\":{\"output_tokens\":4}}

event: message_stop
data: {\"type\":\"message_stop\"}

";

/// Walks every session-log path under one root.
fn walk_session_logs(dir: &Path, found: &mut Vec<PathBuf>) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_dir() {
            walk_session_logs(&path, found);
        } else if path
            .file_name()
            .is_some_and(|name| name.to_string_lossy().starts_with("session.v4.jsonl"))
        {
            found.push(path);
        }
    }
}

/// The single session log of one home, decoded (zstd when compressed).
fn session_log(home: &TempDir) -> String {
    let mut found = Vec::new();
    walk_session_logs(&home.path().join("sessions"), &mut found);
    assert_eq!(found.len(), 1, "one session log per e2e home");
    let log = found.remove(0);
    let bytes = std::fs::read(&log).expect("the log reads");
    let text = if log.to_string_lossy().ends_with(".zstd") {
        zstd::stream::decode_all(bytes.as_slice()).expect("the log decodes")
    } else {
        bytes
    };
    String::from_utf8(text).expect("the log is utf-8")
}

/// Every `assistant/message` event of one decoded session log.
fn assistant_messages(log: &str) -> Vec<serde_json::Value> {
    log.lines()
        .filter_map(|line| serde_json::from_str::<serde_json::Value>(line).ok())
        .filter(|value| value["type"] == "assistant/message")
        .collect()
}

/// The closing message of the first settlement notice in one decoded
/// session log.
fn settlement_closing_message(log: &str) -> Option<String> {
    for line in log.lines() {
        let Ok(value) = serde_json::from_str::<serde_json::Value>(line) else {
            continue;
        };
        if value["type"] != "user/message" {
            continue;
        }
        let texts: Vec<&str> = value["data"]["content"]
            .as_array()?
            .iter()
            .filter_map(|block| block["text"].as_str())
            .collect();
        let Some(index) = texts
            .iter()
            .position(|text| text.starts_with("Background subagent "))
        else {
            continue;
        };
        if texts.get(index + 1) != Some(&"Its closing message:") {
            continue;
        }
        return texts.get(index + 2).map(|text| (*text).to_owned());
    }
    None
}

/// The delegation bridge round trip: the parent's `subagent` call runs on
/// the patched-in ACP provider, the child `fr acp` process answers, and
/// the settlement returns to the parent session.
#[test]
fn the_patched_acp_provider_delegates_to_a_real_child_agent() {
    require_artifacts();
    let _gate = E2E_GATE.lock().expect("the e2e gate");
    let parent_mock = MockMessages::spawn_scripted(vec![PARENT_TOOL_CALL_BODY, PARENT_FINAL_BODY]);
    let child_mock = MockMessages::spawn_scripted(vec![CHILD_ANSWER_BODY]);
    let parent_home = TempDir::new("parent-home");
    let child_home = TempDir::new("child-home");
    let workspace = TempDir::new("work");

    let patch = parent_home.path().join("acp-delegate.patch.yml");
    let patch_text = format!(
        "- id: subagent\n  config:\n    provider: acp\n    max-depth: provider-managed\n- insert:\n    - id: subagent-acp\n      name: fr-subagent-acp\n      config:\n        command: '{fr}'\n        args:\n          - acp\n        permission: reject\n        env:\n          DEEPSEEK_API_KEY: test-key\n          DEEPSEEK_BASE_URL: '{child_url}'\n          FR_HOME: '{child_home}'\n          FR_KERNEL_DEBUG: '1'\n",
        fr = env!("CARGO_BIN_EXE_fr"),
        child_url = child_mock.base_url(),
        child_home = child_home.path().display(),
    );
    std::fs::write(&patch, patch_text).expect("the patch writes");

    let mut command = Command::new(env!("CARGO_BIN_EXE_fr"));
    command
        .arg("--patch")
        .arg(&patch)
        .arg("--profile")
        .arg("headless")
        .arg("--json")
        .arg("Delegate the proof to the ACP bridge.")
        .env("FR_HOME", parent_home.path())
        .env("DEEPSEEK_API_KEY", "test-key")
        .env("DEEPSEEK_BASE_URL", parent_mock.base_url())
        .current_dir(workspace.path());
    let (output, timed_out) = run_with_watchdog(command, Duration::from_secs(120));
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        !timed_out,
        "the delegation run completes without hanging\nstderr:\n{stderr}\nparent log:\n{}",
        session_log(&parent_home)
    );
    assert_eq!(
        output.status.code(),
        Some(0),
        "the patched run exits zero\nstderr:\n{stderr}"
    );

    // The parent durable log records the external catalog row and the
    // child's closing message delivered as the settlement notice. The
    // `subagent/start`/`subagent/end` lifecycle edges are host events
    // (dsh's scoped dispatch), not durable session events; their payloads
    // are pinned by the manager unit tests.
    let parent_log = session_log(&parent_home);
    let child_log = session_log(&child_home);
    let failure_context =
        format!("parent log:\n{parent_log}\nchild log:\n{child_log}\nstderr:\n{stderr}");
    // One delegated turn commits exactly one assistant message (duplicate
    // chunks would mean the client re-read the child's stdout), and the
    // settlement notice carries its text verbatim.
    let messages = assistant_messages(&child_log);
    assert_eq!(
        messages.len(),
        1,
        "the child committed one answer: {failure_context}"
    );
    assert_eq!(
        messages[0]["data"]["message"]["content"][0]["text"],
        serde_json::json!("child bridge answer."),
        "the committed text is the provider answer: {failure_context}"
    );
    assert_eq!(
        settlement_closing_message(&parent_log).as_deref(),
        Some("child bridge answer."),
        "the closing message is delivered verbatim: {failure_context}"
    );
    assert!(
        parent_log.contains("subagent/catalog") && parent_log.contains("\"mode\":\"external\""),
        "the external catalog row lands: {failure_context}"
    );
    assert!(
        parent_log.contains("child bridge answer."),
        "the child's closing message returns to the parent: {failure_context}"
    );

    // The child ran as a real `fr acp` process with its own home and
    // provider endpoint.
    assert!(
        child_log.contains("Prove the ACP delegation bridge."),
        "the delegated prompt reached the child session: {failure_context}"
    );
    assert!(
        child_log.contains("child bridge answer."),
        "the child session committed its answer: {failure_context}"
    );

    // The parent's own answer prints through the json stream.
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(
        stdout.contains("parent finished."),
        "the parent answer projects: {stdout}"
    );
}

/// The mount-time depth gate: the ACP provider advertises no
/// `depthLimit`, so the numeric host default refuses the registration
/// and names the `provider-managed` remedy.
#[test]
fn the_acp_bridge_refuses_a_numeric_depth_at_mount() {
    require_artifacts();
    let _gate = E2E_GATE.lock().expect("the e2e gate");
    let mock = MockMessages::spawn_scripted(vec![PARENT_FINAL_BODY]);
    let parent_home = TempDir::new("depth-parent");
    let child_home = TempDir::new("depth-child");
    let workspace = TempDir::new("depth-work");
    let patch = parent_home.path().join("depth.patch.yml");
    let patch_text = format!(
        "- id: subagent\n  config:\n    provider: acp\n- insert:\n    - id: subagent-acp\n      name: fr-subagent-acp\n      config:\n        command: '{fr}'\n        args:\n          - acp\n        env:\n          DEEPSEEK_API_KEY: test-key\n          DEEPSEEK_BASE_URL: '{child_url}'\n          FR_HOME: '{child_home}'\n",
        fr = env!("CARGO_BIN_EXE_fr"),
        child_url = mock.base_url(),
        child_home = child_home.path().display(),
    );
    std::fs::write(&patch, patch_text).expect("the patch writes");
    let mut command = Command::new(env!("CARGO_BIN_EXE_fr"));
    command
        .arg("--patch")
        .arg(&patch)
        .arg("--profile")
        .arg("headless")
        .arg("--json")
        .arg("say hi")
        .env("FR_HOME", parent_home.path())
        .env("DEEPSEEK_API_KEY", "test-key")
        .env("DEEPSEEK_BASE_URL", mock.base_url())
        .current_dir(workspace.path());
    let (output, timed_out) = run_with_watchdog(command, Duration::from_secs(120));
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        !timed_out,
        "the patched run completes without hanging\nstderr:\n{stderr}"
    );
    assert_eq!(
        output.status.code(),
        Some(0),
        "the non-required bridge row declines without failing the boot\nstderr:\n{stderr}"
    );
    assert!(
        stderr.contains("cannot enforce maxDepth"),
        "the mount refusal names the cap: {stderr}"
    );
    assert!(
        stderr.contains("provider-managed"),
        "the refusal names the remedy: {stderr}"
    );
}
