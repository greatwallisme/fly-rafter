//! The M3 ACP acceptance e2e (Q5A/Q9A): the fr-subagent-acp client
//! engine drives a real `fr acp` process over stdio, and every frame in
//! both directions validates against the frozen
//! `@agentclientprotocol/sdk@1.4.0` schema fixture.
//!
//! The flow: initialize → session/new → session/prompt (a bash tool call
//! whose sandbox escalation asks the client for permission) →
//! session/update notifications → session/close. The mock provider is a
//! scripted Messages SSE server; the session realm, approval answerer and
//! update serialization all run for real.

use std::io::{Read as _, Write as _};

mod common;
use std::net::TcpListener;
use std::path::{Path, PathBuf};
use std::process::{Child as OsChild, Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use fr_subagent_acp::child::{Child, ChildRead};
use fr_subagent_acp::config::PermissionPolicy;
use fr_subagent_acp::engine::{Engine, RunOutcome};
use fr_wire::acp;
use serde_json::{Value, json};
use sha2::Digest as _;

/// Every first-party plugin crate the ACP composition resolves to a real
/// cdylib artifact (the acp entry's list).
const REQUIRED_ARTIFACTS: &[&str] = &[
    "fr_acp",
    "fr_mcp_mount",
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
];

/// The process-level serialization gate (the headless e2e's contract):
/// each process test boots a real `fr` child over the real artifact tree.
static E2E_GATE: std::sync::Mutex<()> = std::sync::Mutex::new(());

/// The artifact search dirs (the assembly resolver twin).
fn artifact_dirs() -> Vec<PathBuf> {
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
            "fr-acp-flow-{label}-{}-{}",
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

/// One scripted Messages SSE exchange (the deepseek adapter shape).
struct MockMessages {
    stop: Arc<AtomicBool>,
    handle: Option<JoinHandle<()>>,
    port: u16,
}

impl MockMessages {
    /// Connection N receives `bodies[N]`; past the script the last body
    /// repeats. The thread idles until the mock drops (the stop flag),
    /// so a run that never connects cannot park the join.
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

/// The first provider exchange: one bash call that asks for a
/// `danger-full-access` escalation (the `sandbox_permissions` pair is what
/// routes the call through the approval service and out to the ACP
/// client as `session/request_permission`).
const TOOL_CALL_BODY: &str = ": ping

event: message_start
data: {\"type\":\"message_start\",\"message\":{\"usage\":{\"input_tokens\":11,\"output_tokens\":1}}}

event: content_block_start
data: {\"type\":\"content_block_start\",\"index\":0,\"content_block\":{\"type\":\"tool_use\",\"id\":\"call_acp_1\",\"name\":\"bash\",\"input\":{}}}

event: content_block_delta
data: {\"type\":\"content_block_delta\",\"index\":0,\"delta\":{\"type\":\"input_json_delta\",\"partial_json\":\"{\\\"command\\\":\\\"printf ACP_PERMISSION_ROUND_TRIP\\\",\\\"description\\\":\\\"Prove the ACP permission bridge.\\\",\\\"sandbox_permissions\\\":\\\"danger-full-access\\\",\\\"justification\\\":\\\"The e2e proves the ACP permission bridge grants one escalated call.\\\"}\"}}

event: content_block_stop
data: {\"type\":\"content_block_stop\",\"index\":0}

event: message_delta
data: {\"type\":\"message_delta\",\"delta\":{\"stop_reason\":\"tool_use\"},\"usage\":{\"output_tokens\":12}}

event: message_stop
data: {\"type\":\"message_stop\"}

";

/// The second provider exchange: the committed answer after the tool
/// result.
const FINAL_BODY: &str = ": ping

event: message_start
data: {\"type\":\"message_start\",\"message\":{\"usage\":{\"input_tokens\":19,\"output_tokens\":1}}}

event: content_block_start
data: {\"type\":\"content_block_start\",\"index\":0,\"content_block\":{\"type\":\"text\",\"text\":\"\"}}

event: content_block_delta
data: {\"type\":\"content_block_delta\",\"index\":0,\"delta\":{\"type\":\"text_delta\",\"text\":\"ACP flow complete.\"}}

event: content_block_stop
data: {\"type\":\"content_block_stop\",\"index\":0}

event: message_delta
data: {\"type\":\"message_delta\",\"delta\":{\"stop_reason\":\"end_turn\"},\"usage\":{\"output_tokens\":5}}

event: message_stop
data: {\"type\":\"message_stop\"}

";

/// One frame's direction on the wire.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Direction {
    /// Client to server (written to the child's stdin).
    Outbound,
    /// Server to client (read from the child's stdout).
    Inbound,
}

/// The shared frame record: every complete wire line plus any stdout
/// line that failed to parse (the protocol-purity failure arm).
#[derive(Debug, Default)]
struct FrameLog {
    frames: Mutex<Vec<(Direction, Value)>>,
    malformed: Mutex<Vec<String>>,
    raw_stdout: Mutex<Vec<u8>>,
}

impl FrameLog {
    fn push(&self, direction: Direction, line: &str) {
        match serde_json::from_str::<Value>(line) {
            Ok(value) => self
                .frames
                .lock()
                .expect("frames lock")
                .push((direction, value)),
            Err(error) => self
                .malformed
                .lock()
                .expect("malformed lock")
                .push(format!("{direction:?} frame is not JSON: {line} ({error})")),
        }
    }

    fn frames(&self) -> Vec<(Direction, Value)> {
        self.frames.lock().expect("frames lock").clone()
    }

    fn malformed(&self) -> Vec<String> {
        self.malformed.lock().expect("malformed lock").clone()
    }

    fn raw_stdout(&self) -> Vec<u8> {
        self.raw_stdout.lock().expect("stdout lock").clone()
    }

    /// The inbound response for one request id, when it arrived.
    fn response(&self, id: &acp::Id) -> Option<Result<Value, acp::RpcError>> {
        self.frames().into_iter().find_map(|(direction, frame)| {
            if direction != Direction::Inbound {
                return None;
            }
            match acp::classify(&frame) {
                Ok(acp::Incoming::Response(response)) if response.id == *id => {
                    Some(response.outcome)
                }
                _ => None,
            }
        })
    }

    /// The outbound frames carrying one method name.
    fn outbound_method(&self, method: &str) -> Vec<Value> {
        self.frames()
            .into_iter()
            .filter(|(direction, frame)| {
                *direction == Direction::Outbound
                    && frame.get("method").and_then(Value::as_str) == Some(method)
            })
            .map(|(_, frame)| frame)
            .collect()
    }

    /// The inbound notifications carrying one method name.
    fn inbound_method(&self, method: &str) -> Vec<Value> {
        self.frames()
            .into_iter()
            .filter(|(direction, frame)| {
                *direction == Direction::Inbound
                    && frame.get("method").and_then(Value::as_str) == Some(method)
            })
            .map(|(_, frame)| frame)
            .collect()
    }
}

/// The stdout growth cell the reader thread publishes.
#[derive(Debug, Default)]
struct StdoutState {
    bytes: Vec<u8>,
    sealed: bool,
}

/// The real `fr acp` child process behind the bridge's `Child` trait.
struct ProcessChild {
    stdin: Mutex<Option<std::process::ChildStdin>>,
    stdout: Mutex<StdoutState>,
    stdout_ready: Condvar,
    child: Mutex<OsChild>,
    log: Arc<FrameLog>,
    partial_lines: Mutex<Vec<(Direction, String)>>,
    last_read: Mutex<u64>,
    stderr: Arc<Mutex<String>>,
    reader: Mutex<Option<JoinHandle<()>>>,
    stderr_reader: Mutex<Option<JoinHandle<()>>>,
}

impl std::fmt::Debug for ProcessChild {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ProcessChild").finish_non_exhaustive()
    }
}

impl ProcessChild {
    fn spawn(mut command: Command) -> Arc<Self> {
        command
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        let mut os = command.spawn().expect("the fr acp child spawns");
        let stdin = os.stdin.take().expect("the child stdin");
        let mut stdout = os.stdout.take().expect("the child stdout");
        let mut stderr = os.stderr.take().expect("the child stderr");
        let child = Arc::new(Self {
            stdin: Mutex::new(Some(stdin)),
            stdout: Mutex::new(StdoutState::default()),
            stdout_ready: Condvar::new(),
            child: Mutex::new(os),
            log: Arc::new(FrameLog::default()),
            partial_lines: Mutex::new(vec![
                (Direction::Outbound, String::new()),
                (Direction::Inbound, String::new()),
            ]),
            last_read: Mutex::new(0),
            stderr: Arc::new(Mutex::new(String::new())),
            reader: Mutex::new(None),
            stderr_reader: Mutex::new(None),
        });
        let reader_child = Arc::clone(&child);
        let reader = std::thread::spawn(move || {
            let mut buffer = [0_u8; 8192];
            loop {
                match stdout.read(&mut buffer) {
                    Ok(0) => break,
                    Ok(read) => {
                        reader_child
                            .log
                            .raw_stdout
                            .lock()
                            .expect("stdout lock")
                            .extend_from_slice(&buffer[..read]);
                        {
                            let mut state = reader_child.stdout.lock().expect("stdout lock");
                            state.bytes.extend_from_slice(&buffer[..read]);
                        }
                        reader_child.record_lines(Direction::Inbound, &buffer[..read]);
                        reader_child.stdout_ready.notify_all();
                    }
                    Err(error) if error.kind() == std::io::ErrorKind::Interrupted => {}
                    Err(_) => break,
                }
            }
            {
                let mut state = reader_child.stdout.lock().expect("stdout lock");
                state.sealed = true;
            }
            reader_child.stdout_ready.notify_all();
        });
        let stderr_child = Arc::clone(&child);
        let stderr_reader = std::thread::spawn(move || {
            let mut buffer = [0_u8; 4096];
            loop {
                match stderr.read(&mut buffer) {
                    Ok(0) | Err(_) => break,
                    Ok(read) => stderr_child
                        .stderr
                        .lock()
                        .expect("stderr lock")
                        .push_str(&String::from_utf8_lossy(&buffer[..read])),
                }
            }
        });
        *child.reader.lock().expect("reader lock") = Some(reader);
        *child.stderr_reader.lock().expect("reader lock") = Some(stderr_reader);
        child
    }

    /// Splits one chunk into complete lines and logs them under the
    /// direction.
    #[expect(
        clippy::significant_drop_tightening,
        reason = "the partial-line buffer borrow spans the whole split loop"
    )]
    fn record_lines(&self, direction: Direction, chunk: &[u8]) {
        let text = String::from_utf8_lossy(chunk);
        let complete = {
            let mut partial_lines = self.partial_lines.lock().expect("partial lock");
            let partial = partial_lines
                .iter_mut()
                .find_map(|(slot, buffer)| (*slot == direction).then_some(buffer))
                .expect("the direction slot exists");
            partial.push_str(&text);
            let mut complete = Vec::new();
            while let Some(index) = partial.find('\n') {
                let line = partial[..index].trim().to_owned();
                partial.drain(..=index);
                if !line.is_empty() {
                    complete.push(line);
                }
            }
            complete
        };
        for line in complete {
            self.log.push(direction, &line);
        }
    }

    /// The stderr transcript (diagnostics on failure).
    fn stderr_text(&self) -> String {
        self.stderr.lock().expect("stderr lock").clone()
    }

    /// Sends one raw request and waits for its response (the close
    /// phase after the engine returns).
    fn request(&self, id: &acp::Id, method: &str, params: &Value) -> Result<Value, String> {
        let frame = acp::request_frame(id, method, params);
        self.write(&acp::encode_line(&frame))?;
        let mut offset = *self.last_read.lock().expect("offset lock");
        let mut buffer = String::new();
        let deadline = Instant::now() + Duration::from_secs(10);
        loop {
            if Instant::now() > deadline {
                return Err(format!(
                    "timed out waiting for the {method} response\nstderr:\n{}",
                    self.stderr_text()
                ));
            }
            let read = self.read(offset, 200.0)?;
            offset = read.next_offset;
            buffer.push_str(&read.text);
            while let Some(index) = buffer.find('\n') {
                let line = buffer[..index].trim().to_owned();
                buffer.drain(..=index);
                if line.is_empty() {
                    continue;
                }
                let value: Value = serde_json::from_str(&line)
                    .map_err(|error| format!("{method} phase frame is not JSON: {error}"))?;
                match acp::classify(&value) {
                    Ok(acp::Incoming::Response(response)) if response.id == *id => {
                        return response
                            .outcome
                            .map_err(|error| format!("{method} failed: {error:?}"));
                    }
                    Ok(_) => {}
                    Err(failure) => return Err(format!("{method} phase frame: {failure:?}")),
                }
            }
            if read.sealed {
                return Err(format!(
                    "the server sealed before answering {method}\nstderr:\n{}",
                    self.stderr_text()
                ));
            }
        }
    }

    /// The child's exit code once waited (the test waits first).
    fn exit_code(&self) -> Option<i32> {
        self.child
            .lock()
            .expect("child lock")
            .try_wait()
            .expect("the child status")
            .and_then(|status| status.code())
    }
}

impl Child for ProcessChild {
    fn write(&self, text: &str) -> Result<(), String> {
        let mut stdin = self.stdin.lock().expect("stdin lock");
        let writer = stdin
            .as_mut()
            .ok_or_else(|| "the child stdin is closed".to_owned())?;
        writer
            .write_all(text.as_bytes())
            .map_err(|error| format!("the child stdin write failed: {error}"))?;
        writer
            .flush()
            .map_err(|error| format!("the child stdin flush failed: {error}"))?;
        drop(stdin);
        self.record_lines(Direction::Outbound, text.as_bytes());
        Ok(())
    }

    fn read(&self, from: u64, timeout_ms: f64) -> Result<ChildRead, String> {
        let deadline =
            Instant::now() + Duration::from_secs_f64((timeout_ms.max(0.0) / 1000.0).min(3600.0));
        let mut state = self.stdout.lock().expect("stdout lock");
        loop {
            let len = state.bytes.len() as u64;
            if len > from || state.sealed {
                let start = usize::try_from(from)
                    .unwrap_or(usize::MAX)
                    .min(state.bytes.len());
                let mut end = state.bytes.len();
                // Never split a UTF-8 scalar across two reads (the JSON
                // text only).
                while end > start && std::str::from_utf8(&state.bytes[start..end]).is_err() {
                    end -= 1;
                }
                let text = String::from_utf8_lossy(&state.bytes[start..end]).into_owned();
                let sealed = state.sealed;
                let next_offset = end as u64;
                *self.last_read.lock().expect("offset lock") = next_offset;
                return Ok(ChildRead {
                    text,
                    next_offset,
                    sealed,
                });
            }
            let now = Instant::now();
            if now >= deadline {
                return Ok(ChildRead {
                    text: String::new(),
                    next_offset: from,
                    sealed: false,
                });
            }
            let (guard, _) = self
                .stdout_ready
                .wait_timeout(state, deadline - now)
                .map_err(|error| format!("the stdout condition variable is poisoned: {error}"))?;
            state = guard;
        }
    }

    fn close_stdin(&self) {
        let _ = self.stdin.lock().expect("stdin lock").take();
    }

    fn wait_exit(&self, timeout_ms: f64) -> bool {
        let deadline =
            Instant::now() + Duration::from_secs_f64((timeout_ms.max(0.0) / 1000.0).min(3600.0));
        loop {
            if self
                .child
                .lock()
                .expect("child lock")
                .try_wait()
                .expect("the child status")
                .is_some()
            {
                return true;
            }
            if Instant::now() >= deadline {
                return false;
            }
            std::thread::sleep(Duration::from_millis(20));
        }
    }

    fn terminate(&self) {
        let _ = self.child.lock().expect("child lock").kill();
    }
}

impl Drop for ProcessChild {
    fn drop(&mut self) {
        if let Ok(mut child) = self.child.lock() {
            let _ = child.kill();
            let _ = child.wait();
        }
        let reader = self.reader.lock().expect("reader lock").take();
        if let Some(reader) = reader {
            let _ = reader.join();
        }
        let stderr_reader = self.stderr_reader.lock().expect("reader lock").take();
        if let Some(reader) = stderr_reader {
            let _ = reader.join();
        }
    }
}

/// The frozen schema fixture's path.
fn fixture_path() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests")
        .join("fixtures")
        .join("acp")
        .join("schema.json")
}

/// The fixture's recorded provenance document.
fn source_path() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests")
        .join("fixtures")
        .join("acp")
        .join("source.json")
}

/// Loads the fixture as JSON.
fn load_schema() -> Value {
    let bytes = std::fs::read(fixture_path()).expect("the ACP schema fixture reads");
    serde_json::from_slice(&bytes).expect("the ACP schema fixture decodes")
}

/// The SHA-256 hex digest of one byte slice.
fn sha256_hex(bytes: &[u8]) -> String {
    use std::fmt::Write as _;
    let digest = sha2::Sha256::digest(bytes);
    let mut hex = String::with_capacity(digest.len() * 2);
    for byte in digest {
        let _ = write!(hex, "{byte:02x}");
    }
    hex
}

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

/// The one session log of a home, decoded when it reads.
fn session_log(home: &TempDir) -> String {
    let mut found = Vec::new();
    walk_session_logs(&home.path().join("sessions"), &mut found);
    let Some(path) = found.first() else {
        return String::new();
    };
    let bytes = std::fs::read(path).unwrap_or_default();
    let text = if path.to_string_lossy().ends_with(".zstd") {
        zstd::stream::decode_all(bytes.as_slice()).unwrap_or_default()
    } else {
        bytes
    };
    String::from_utf8_lossy(&text).into_owned()
}

/// The failure diagnostics: the bridge outcome, the child stderr, the
/// recorded frames, and the session log.
fn diagnostics(home: &TempDir, child: &ProcessChild, outcome: &RunOutcome) -> String {
    format!(
        "outcome: {outcome:?}\nstderr:\n{}\nframes:\n{:#?}\nsession log:\n{}",
        child.stderr_text(),
        child.log.frames(),
        session_log(home)
    )
}

/// The fixture integrity pin: the bytes must match the recorded digest
/// and size, and the schema dialect must stay the SDK's 2020-12.
#[test]
fn acp_schema_fixture_matches_its_provenance() {
    let bytes = std::fs::read(fixture_path()).expect("the ACP schema fixture reads");
    let source: Value =
        serde_json::from_slice(&std::fs::read(source_path()).expect("the ACP schema source reads"))
            .expect("the ACP schema source decodes");
    assert_eq!(source["package"].as_str(), Some("@agentclientprotocol/sdk"));
    assert_eq!(source["version"].as_str(), Some("1.4.0"));
    assert_eq!(source["file"].as_str(), Some("schema/schema.json"));
    assert_eq!(
        source["sha256"].as_str(),
        Some(sha256_hex(&bytes).as_str()),
        "the fixture bytes drifted from the recorded SDK artifact"
    );
    assert_eq!(
        source["bytes"].as_u64(),
        Some(u64::try_from(bytes.len()).expect("the fixture size fits"))
    );
    let schema: Value = serde_json::from_slice(&bytes).expect("the fixture decodes");
    assert_eq!(
        schema["$schema"].as_str(),
        Some("https://json-schema.org/draft/2020-12/schema")
    );
    assert!(schema["$defs"].is_object(), "the fixture carries $defs");
}

/// The acceptance flow: initialize, session/new, prompt (a permission
/// round trip inside), session/close; every frame in both directions
/// validates against the SDK schema and stdout carries nothing else.
#[test]
#[expect(
    clippy::too_many_lines,
    reason = "one end-to-end acceptance flow runs the whole protocol surface"
)]
fn the_client_engine_drives_a_real_acp_session_with_schema_valid_frames() {
    require_artifacts();
    let _gate = common::e2e_gate(&E2E_GATE);
    let validator = jsonschema::validator_for(&load_schema()).expect("the ACP schema compiles");
    let mock = MockMessages::spawn_scripted(vec![TOOL_CALL_BODY, FINAL_BODY]);
    let home = TempDir::new("home");
    let workspace = TempDir::new("work");

    let mut command = Command::new(env!("CARGO_BIN_EXE_fr"));
    command
        .arg("acp")
        .env("FR_HOME", home.path())
        .env("DEEPSEEK_API_KEY", "test-key")
        .env("DEEPSEEK_BASE_URL", mock.base_url());
    let child = ProcessChild::spawn(command);

    let engine_child: Arc<dyn Child> = Arc::clone(&child) as Arc<dyn Child>;
    let engine = Engine::new(
        engine_child,
        PermissionPolicy::Allow,
        Arc::new(AtomicBool::new(false)),
    );
    let workspace_text = workspace
        .path()
        .to_str()
        .expect("the workspace path is UTF-8");
    let outcome = engine.run(
        workspace_text,
        &[json!({ "type": "text", "text": "Prove the ACP permission bridge." })],
    );
    assert_eq!(
        outcome.stop_reason,
        "completed",
        "the prompt settles end_turn\n{}",
        diagnostics(&home, &child, &outcome)
    );
    assert_eq!(outcome.output, "ACP flow complete.");

    // `session/new` records the canonical workspace spelling in the
    // Session header (the real fs service resolution).
    let log = session_log(&home);
    let header: Value = serde_json::from_str(log.lines().next().expect("the session header line"))
        .expect("the session header decodes");
    let canonical = std::fs::canonicalize(workspace.path()).expect("the workspace canonicalizes");
    assert_eq!(
        header["cwd"],
        json!(canonical.to_string_lossy()),
        "session/new records the canonical workspace path"
    );

    // The created session id comes from the session/new response.
    let created = child
        .log
        .response(&acp::Id::String("req-2".to_owned()))
        .expect("the session/new response arrived")
        .expect("session/new succeeded");
    let session_id = created
        .get("sessionId")
        .and_then(Value::as_str)
        .expect("the new session id")
        .to_owned();

    // The close phase runs on the same connection after the engine
    // returns (the engine owns only initialize/new/prompt).
    let close = child
        .request(
            &acp::Id::String("close-1".to_owned()),
            acp::methods::AGENT_SESSION_CLOSE,
            &json!({ "sessionId": session_id }),
        )
        .expect("session/close succeeds");
    assert_eq!(close, json!({}));

    child.close_stdin();
    assert!(
        child.wait_exit(10_000.0),
        "the server exits after stdin EOF\nstderr:\n{}",
        child.stderr_text()
    );
    assert_eq!(
        child.exit_code(),
        Some(0),
        "stdin EOF shuts the server down cleanly\nstderr:\n{}",
        child.stderr_text()
    );

    // stdout is protocol-only: no malformed line, no trailing bytes.
    let malformed = child.log.malformed();
    assert!(
        malformed.is_empty(),
        "stdout carries only protocol frames: {malformed:?}"
    );
    let raw = child.log.raw_stdout();
    assert!(
        raw.is_empty() || raw.ends_with(b"\n"),
        "stdout ends on a frame boundary: {:?}",
        String::from_utf8_lossy(&raw)
    );
    assert!(!raw.contains(&b'\r'), "stdout carries no carriage returns");

    // Every frame in both directions validates against the SDK 1.4.0
    // schema fixture.
    let frames = child.log.frames();
    assert!(!frames.is_empty(), "the wire recorded frames");
    for (direction, frame) in &frames {
        let errors: Vec<String> = validator
            .iter_errors(frame)
            .map(|error| format!("{} at {}", error, error.instance_path()))
            .collect();
        assert!(
            errors.is_empty(),
            "a {direction:?} frame fails the SDK schema: {frame}\n{errors:?}"
        );
    }

    // The flow's required exchanges are all present.
    for method in [
        "initialize",
        "session/new",
        "session/prompt",
        "session/close",
    ] {
        assert_eq!(
            child.log.outbound_method(method).len(),
            1,
            "the client sent one {method} request"
        );
    }
    let updates = child
        .log
        .inbound_method(acp::methods::CLIENT_SESSION_UPDATE);
    assert!(
        updates.len() >= 3,
        "the committed updates arrived: {updates:?}"
    );
    let permission = child
        .log
        .inbound_method(acp::methods::CLIENT_SESSION_REQUEST_PERMISSION);
    assert_eq!(
        permission.len(),
        1,
        "one permission request went down (the bash escalation): {permission:?}"
    );
    let permission_id = permission[0]["id"].clone();
    // The permission answer: selected allow-once (the engine's Allow
    // policy against the server's advertised pair).
    let answered = frames.iter().any(|(direction, frame)| {
        *direction == Direction::Outbound
            && frame.get("id") == Some(&permission_id)
            && frame["result"]["outcome"] == "selected"
            && frame["result"]["optionId"] == "allow-once"
    });
    assert!(answered, "the client answered allow-once: {frames:?}");

    // The tool lifecycle and the committed assistant text are on the
    // update stream.
    let kinds: Vec<&str> = updates
        .iter()
        .filter_map(|frame| frame["params"]["update"]["sessionUpdate"].as_str())
        .collect();
    assert!(
        kinds.contains(&"tool_call"),
        "a tool_call update: {kinds:?}"
    );
    assert!(
        kinds.contains(&"tool_call_update"),
        "a tool_call_update: {kinds:?}"
    );
    assert!(
        kinds.contains(&"agent_message_chunk"),
        "the committed answer chunk: {kinds:?}"
    );
    let prompt_response = child
        .log
        .response(&acp::Id::String("req-3".to_owned()))
        .expect("the prompt response arrived")
        .expect("the prompt succeeded");
    assert_eq!(prompt_response["stopReason"], json!("end_turn"));
}
