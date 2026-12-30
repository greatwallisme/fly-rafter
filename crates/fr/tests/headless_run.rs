//! The process-level headless run e2e (the Q3A ruling): the real `fr`
//! binary over real cdylib artifacts, driven by a scripted local Messages
//! SSE server plus a profile patch that points the deepseek adapter's
//! base-url at it. Zero fixture crates; missing artifacts fail loud with
//! the build instruction (the 18a Q1A judgment).

use std::io::Write as _;

mod common;
use std::net::TcpListener;
use std::os::unix::process::ExitStatusExt as _;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread::JoinHandle;
use std::time::Duration;

/// Every first-party plugin crate the composition resolves to a real
/// cdylib artifact (the 18a list).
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
];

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

/// The process-level serialization gate: each test boots a real `fr`
/// child over the real artifact tree; two concurrent children contend
/// for the boot bound under load, so the process-level e2e runs one at a
/// time by design (the integration suite's own harness contract).
static E2E_GATE: std::sync::Mutex<()> = std::sync::Mutex::new(());

/// Fails loud with the build instruction when any cdylib artifact is
/// missing from every search dir (never a silent skip).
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
        "missing cdylib artifacts {missing:?}; run `cargo build --workspace` first (the \
         integration gates consume real artifacts, cargo test alone builds none)"
    );
}

/// A throwaway home dir for one boot (removed on drop; the child process
/// receives it as `FR_HOME`).
struct TempHome(PathBuf);

impl TempHome {
    fn new(label: &str) -> Self {
        let dir = std::env::temp_dir().join(format!("fr-18b-{label}-{}", uuid::Uuid::new_v4()));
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

/// One scripted Messages SSE exchange: the listener answers the first
/// connection with `body` (the deepseek adapter's POST lands there), and
/// the thread stops when the case drops the mock (a run that never
/// connects must not park the join).
struct MockMessages {
    stop: Arc<AtomicBool>,
    handle: Option<JoinHandle<()>>,
    port: u16,
}

impl MockMessages {
    fn spawn(body: &'static str) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").expect("the mock binds");
        let port = listener.local_addr().expect("the mock addr").port();
        listener
            .set_nonblocking(true)
            .expect("the mock goes nonblocking");
        let stop = Arc::new(AtomicBool::new(false));
        let stop_thread = Arc::clone(&stop);
        let handle = std::thread::spawn(move || {
            let mut served = false;
            while !stop_thread.load(Ordering::Acquire) {
                if let Ok((mut stream, _)) = listener.accept() {
                    // A single read can stop inside the body under TCP
                    // segmentation, which served a scripted body to the
                    // auxiliary title request (the shared reader owns that
                    // discipline; see `common`).
                    let request = common::read_http_request(&mut stream);
                    if common::is_title_request(&request) {
                        common::answer_title_rejection(&mut stream);
                        continue;
                    }
                    if common::is_model_listing_request(&request) {
                        common::answer_model_listing(&mut stream);
                        continue;
                    }
                    common::answer_scripted(&mut stream, body);
                    served = true;
                } else {
                    std::thread::sleep(Duration::from_millis(10));
                }
                if served {
                    return;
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

    /// One scripted sequence: connection N receives `bodies[N]` (the
    /// retry scenarios replay the provider until the script advances);
    /// past the script the last body repeats.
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
}

impl Drop for MockMessages {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Release);
        if let Some(handle) = self.handle.take() {
            handle.join().expect("the mock thread joins");
        }
    }
}

/// One text-only Messages SSE exchange with a reasoning burst ahead of
/// the answer (the deepseek native-thinking shape).
const SSE_BODY: &str = ": ping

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

/// The boot command twin: the child gets an isolated home, the test key,
/// and the adapter's trusted-layer endpoint override (the env IS the
/// sanctioned channel: dougong dylib activations receive no slot config,
/// so the row config cannot carry the endpoint — the 18a ruling).
fn boot_command(home: &TempHome, base_url: &str) -> Command {
    let mut command = Command::new(env!("CARGO_BIN_EXE_fr"));
    command
        .arg("headless")
        .env("FR_HOME", home.path())
        .env("DEEPSEEK_API_KEY", "test-key")
        .env("DEEPSEEK_BASE_URL", base_url);
    command
}

#[test]
fn json_run_completes_with_the_first_and_last_frames_pinned() {
    require_artifacts();
    let _gate = common::e2e_gate(&E2E_GATE);
    let mock = MockMessages::spawn(SSE_BODY);
    let home = TempHome::new("json-run");
    let output = boot_command(&home, &mock.base_url())
        .args(["--json", "say hi"])
        .output()
        .expect("the fr binary runs");
    assert_eq!(output.status.code(), Some(0), "the run exits zero");
    let stdout = String::from_utf8_lossy(&output.stdout);
    let stderr = String::from_utf8_lossy(&output.stderr);
    let lines: Vec<serde_json::Value> = stdout
        .lines()
        .map(|line| serde_json::from_str(line).expect(line))
        .collect();
    assert!(
        lines.len() >= 3,
        "session + text + final at minimum: {stdout}"
    );
    // The first event: the session frame with the workspace root (the
    // PRD 18.1 first-event contract).
    assert_eq!(lines[0]["type"], "session");
    assert!(lines[0]["sessionId"].as_str().is_some(), "{}", lines[0]);
    assert!(lines[0]["cwd"].as_str().is_some(), "{}", lines[0]);
    // The committed text projects; the reasoning does not (the `--json`
    // mode carries no stderr reasoning stream).
    let texts: Vec<&str> = lines
        .iter()
        .filter_map(|frame| frame["text"].as_str().filter(|_| frame["type"] == "text"))
        .collect();
    assert_eq!(texts, ["mocked answer"]);
    assert!(
        !stderr.contains("fr: reasoning:"),
        "json mode streams no reasoning: {stderr}"
    );
    // The last event: the lossless final answer.
    let last = lines.last().expect("frames");
    assert_eq!(last["type"], "final");
    assert_eq!(last["text"], "mocked answer");
    // Every line validates against the fr-schema json-stream contract
    // (the Q5A artifact).
    for line in stdout.lines() {
        let frame: serde_json::Value = serde_json::from_str(line).expect("json line");
        // The expect message names the offending line; the payload carries
        // the violation list.
        fr_schema::validate_line(&frame).expect(line);
    }
    // A v4 session persisted under the isolated home.
    let sessions = std::fs::read_dir(home.path().join("sessions")).expect("sessions root");
    assert!(sessions.count() >= 1, "one session file persisted");
    assert!(!stderr.contains("fr: reasoning:"), "json mode carries none");
}

/// The primary documented invocation (`echo "..." | fr headless`): a task
/// arrives on a piped stdin with no TASK operand and no bare `-`. The TTY
/// probe used to be negated, so this shape was refused as a missing task
/// while a real TTY hung on the stdin read.
#[test]
fn piped_stdin_supplies_the_task_without_an_operand() {
    require_artifacts();
    let _gate = common::e2e_gate(&E2E_GATE);
    let mock = MockMessages::spawn(SSE_BODY);
    let home = TempHome::new("piped-task");
    let mut child = boot_command(&home, &mock.base_url())
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .spawn()
        .expect("the fr binary spawns");
    {
        let mut stdin = child.stdin.take().expect("the piped stdin");
        stdin
            .write_all(b"please run the tests")
            .expect("the task is written");
    }
    let output = child.wait_with_output().expect("the run finishes");
    assert_eq!(
        output.status.code(),
        Some(0),
        "stdout={:?} stderr={:?}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert_eq!(stdout, "mocked answer\n", "the piped task drives the run");
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        !stderr.contains("a task is required"),
        "a piped task must not be read as an absent one: {stderr:?}"
    );
}

#[test]
fn default_mode_prints_the_answer_and_streams_reasoning_to_stderr() {
    require_artifacts();
    let _gate = common::e2e_gate(&E2E_GATE);
    let mock = MockMessages::spawn(SSE_BODY);
    let home = TempHome::new("default-run");
    let output = boot_command(&home, &mock.base_url())
        .arg("say hi")
        .output()
        .expect("the fr binary runs");
    assert_eq!(output.status.code(), Some(0));
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert_eq!(stdout, "mocked answer\n", "only the final answer prints");
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        stderr.contains("fr: reasoning:\n") && stderr.contains("pondering"),
        "reasoning streams under its fr heading: {stderr:?}"
    );
    assert!(!stdout.contains("pondering"), "stdout carries no reasoning");
}

#[test]
fn the_projection_cache_writes_a_checkpoint() {
    require_artifacts();
    let _gate = common::e2e_gate(&E2E_GATE);
    let mock = MockMessages::spawn(SSE_BODY);
    let home = TempHome::new("projection-cache");
    let output = boot_command(&home, &mock.base_url())
        .arg("say hi")
        .output()
        .expect("the fr binary runs");
    assert_eq!(output.status.code(), Some(0));
    let id = session_id_of(&home);
    let path = home
        .path()
        .join("storages")
        .join("session_projcache")
        .join("sessions")
        .join(format!("{id}.json"));
    assert!(
        path.exists(),
        "the checkpoint document {} must exist (stderr: {})",
        path.display(),
        String::from_utf8_lossy(&output.stderr)
    );
    let text = std::fs::read_to_string(&path).expect("the checkpoint document reads");
    let document: serde_json::Value = serde_json::from_str(&text).expect("the document decodes");
    let record = &document["record"];
    assert_eq!(record["identity"]["formatVersion"], 4);
    assert!(record["identity"]["createdAt"].is_i64());
    assert!(record["identity"]["inheritedEventCount"].is_u64());
    for key in ["todos", "goal", "userQuestions", "plan"] {
        assert!(
            record["rows"].get(key).is_some(),
            "the pushed unit {key} is checkpointed: {record}\nstderr:\n{}",
            String::from_utf8_lossy(&output.stderr)
        );
    }
}

#[test]
fn missing_session_id_fails_with_the_omission_refusal() {
    require_artifacts();
    let _gate = common::e2e_gate(&E2E_GATE);
    let home = TempHome::new("missing-session");
    // No mock: the refusal precedes any generation.
    let output = boot_command(&home, "http://127.0.0.1:1")
        .args(["--session-id", "ghost", "say hi"])
        .output()
        .expect("the fr binary runs");
    assert_eq!(output.status.code(), Some(1));
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        stderr.contains(
            "fr: session \"ghost\" does not exist; omit --session-id to start a new Session"
        ),
        "{stderr:?}"
    );
}

#[test]
fn provider_error_fails_with_the_fr_prefixed_line_and_exit_one() {
    require_artifacts();
    let _gate = common::e2e_gate(&E2E_GATE);
    // Nothing listens on port 1: the connection refusal is the provider
    // failure (the transport error path).
    let home = TempHome::new("provider-error");
    let output = boot_command(&home, "http://127.0.0.1:1")
        .arg("say hi")
        .output()
        .expect("the fr binary runs");
    assert_eq!(output.status.code(), Some(1));
    // The dsh order: the (empty) answer text prints first, then the
    // error reason line, then exit 1.
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert_eq!(stdout, "\n", "the empty answer line prints");
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        stderr.contains("fr: "),
        "an fr-prefixed error line: {stderr:?}"
    );
}

/// One provider failure exchange: a plain HTTP 500 status line with a
/// minimal error document (the transport's SERVER classification — the
/// default policy's retryable code).
const FAILURE_BODY: &str = "";

/// The final session logs under an isolated home (the layout nests under
/// the project key; the v4 generation compresses with zstd; atomic-write
/// temp siblings are excluded so a live poll never reads a half-written
/// copy).
fn session_logs(home: &TempHome) -> Vec<std::path::PathBuf> {
    fn walk(dir: &std::path::Path, found: &mut Vec<std::path::PathBuf>) {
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

/// Decodes one session log to its event text.
fn read_session_log(log: &std::path::Path) -> String {
    let bytes = std::fs::read(log).expect("the log reads");
    let text = if log.to_string_lossy().ends_with(".zstd") {
        zstd::stream::decode_all(bytes.as_slice()).expect("the log decodes")
    } else {
        bytes
    };
    String::from_utf8(text).expect("the log is utf-8")
}

/// Finds the session log of an isolated home and returns the decoded
/// event text (exactly one log per e2e home).
fn find_session_log(home: &TempHome) -> String {
    let mut found = session_logs(home);
    assert_eq!(found.len(), 1, "one session log per e2e home");
    read_session_log(&found.remove(0))
}

/// Waits until the open turn is durable (`turn/start` landed in the session
/// log): the signal then interrupts a live turn instead of landing in a boot
/// still converging — the fixed 1500ms sleep assumed a load-independent boot
/// (the 2026-11-14 36h sigint family). A live poll tolerates an in-flight
/// zstd frame (the append is not atomic against readers).
fn wait_for_open_turn(home: &TempHome) {
    let started = std::time::Instant::now();
    loop {
        let mut found = session_logs(home);
        if found.len() == 1 {
            if let Some(text) = session_log_text_if_readable(&found.remove(0))
                && count_type(&text, "turn/start") > 0
            {
                return;
            }
        } else {
            assert!(found.is_empty(), "one session log per e2e home");
        }
        assert!(
            started.elapsed() < Duration::from_secs(30),
            "the serve window must open within the boot bound"
        );
        std::thread::sleep(Duration::from_millis(20));
    }
}

/// The decoded log text, or `None` while a live writer's trailing frame is
/// still incomplete.
fn session_log_text_if_readable(log: &std::path::Path) -> Option<String> {
    let bytes = std::fs::read(log).ok()?;
    let text = if log.to_string_lossy().ends_with(".zstd") {
        zstd::stream::decode_all(bytes.as_slice()).ok()?
    } else {
        bytes
    };
    String::from_utf8(text).ok()
}

/// Counts one event type across the durable log.
fn count_type(log: &str, type_name: &str) -> usize {
    log.lines()
        .filter_map(|line| serde_json::from_str::<serde_json::Value>(line).ok())
        .filter(|event| event["type"] == type_name)
        .count()
}

/// A provider failure followed by a healthy exchange: the fr-llm-retry
/// plugin schedules one durable retry, the loop parks and appends the
/// transition, and the step re-enters to completion (the 18c carrier
/// end to end over real artifacts).
#[test]
fn provider_retry_reruns_the_step_after_a_failed_attempt() {
    require_artifacts();
    let _gate = common::e2e_gate(&E2E_GATE);
    let mock = MockMessages::spawn_scripted(vec![FAILURE_BODY, SSE_BODY]);
    let home = TempHome::new("provider-retry");
    let output = boot_command(&home, &mock.base_url())
        .arg("say hi")
        .output()
        .expect("the fr binary runs");
    assert_eq!(output.status.code(), Some(0));
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(stdout.contains("mocked answer"), "{stdout:?}");
    let log = find_session_log(&home);
    assert_eq!(count_type(&log, "llm/retry"), 1, "one durable retry");
    assert_eq!(count_type(&log, "llm/retry-started"), 1, "one transition");
    assert_eq!(
        count_type(&log, "assistant/attempt"),
        1,
        "one failed attempt"
    );
    assert_eq!(
        count_type(&log, "assistant/message"),
        1,
        "the retry commits"
    );
}

/// The default policy exhausts (five retries, ~15.5s of backoff) and the
/// sixth failure passes through to the loop's `LlmError`: exit 1, the
/// fr-prefixed line, five durable retries and transitions, six attempts.
#[test]
fn provider_retry_retries_within_the_policy_and_throws_past_the_limit() {
    require_artifacts();
    let _gate = common::e2e_gate(&E2E_GATE);
    let mock = MockMessages::spawn_scripted(vec![FAILURE_BODY; 6]);
    let home = TempHome::new("provider-retry-exhausted");
    let output = boot_command(&home, &mock.base_url())
        .arg("say hi")
        .output()
        .expect("the fr binary runs");
    assert_eq!(output.status.code(), Some(1));
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        stderr.contains("fr: "),
        "an fr-prefixed error line: {stderr:?}"
    );
    let log = find_session_log(&home);
    assert_eq!(count_type(&log, "llm/retry"), 5, "the default cap is five");
    assert_eq!(count_type(&log, "llm/retry-started"), 5, "each wait lands");
    assert_eq!(count_type(&log, "assistant/attempt"), 6, "six failures");
    assert_eq!(count_type(&log, "assistant/message"), 0, "no commit");
}

/// A real TTY with no TASK is the dsh usage error, not a stdin read.
#[test]
fn a_real_tty_without_a_task_reports_the_usage_error() {
    require_artifacts();
    let _gate = common::e2e_gate(&E2E_GATE);
    let home = TempHome::new("tty-usage");
    // `script` gives the child a controlling terminal on its stdin. A
    // negated TTY probe made this shape hang on the stdin read instead of
    // answering the usage error.
    let output = Command::new("script")
        .args(["-qec", "exec \"$FR_BIN\" headless --json", "/dev/null"])
        .env("FR_BIN", env!("CARGO_BIN_EXE_fr"))
        .env("FR_HOME", home.path())
        .stdin(std::process::Stdio::null())
        .output()
        .expect("script runs");
    assert_eq!(
        output.status.code(),
        Some(1),
        "a TTY without a task is a usage error, never a hang"
    );
    let combined = format!(
        "{}{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(
        combined.contains("a task is required"),
        "the usage error names the missing task: {combined:?}"
    );
}

/// The profile selection face: `--profile <name>` and the positional
/// shorthand select the same profile (dsh args.ts:205-208 twin).
#[test]
fn profile_flag_and_shorthand_select_the_same_profile() {
    require_artifacts();
    let _gate = common::e2e_gate(&E2E_GATE);
    let home = TempHome::new("profile-select");
    let dir = home.path().join("profiles/work");
    std::fs::create_dir_all(&dir).expect("profile dir");
    std::fs::write(dir.join("profile.yml"), "bundles: []\n").expect("manifest");
    std::fs::write(
        dir.join("fr.patch.yml"),
        "- id: llm-primary\n  config:\n    model: from-work\n",
    )
    .expect("profile patch");

    // The flag form: dump-config loads the named profile's patch.
    let dump = Command::new(env!("CARGO_BIN_EXE_fr"))
        .args(["dump-config", "--profile", "work"])
        .env("FR_HOME", home.path())
        .output()
        .expect("the dump runs");
    assert_eq!(dump.status.code(), Some(0));
    let stdout = String::from_utf8_lossy(&dump.stdout);
    assert!(
        stdout.contains("from-work"),
        "the work profile patch applies: {stdout}"
    );

    // The shorthand form: `fr work` expands to `--profile work` and boots
    // the headless composition far enough to answer the entry help.
    let output = Command::new(env!("CARGO_BIN_EXE_fr"))
        .args(["work", "--help"])
        .env("FR_HOME", home.path())
        .output()
        .expect("the boot runs");
    assert_eq!(output.status.code(), Some(0));
    assert!(
        String::from_utf8_lossy(&output.stdout).starts_with("Usage:"),
        "the shorthand reaches the entry"
    );
}

#[test]
fn help_prints_the_usage_and_exits_zero() {
    require_artifacts();
    let _gate = common::e2e_gate(&E2E_GATE);
    let home = TempHome::new("help");
    let output = Command::new(env!("CARGO_BIN_EXE_fr"))
        .arg("headless")
        .arg("--help")
        .env("FR_HOME", home.path())
        .output()
        .expect("the fr binary runs");
    assert_eq!(output.status.code(), Some(0));
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(stdout.starts_with("Usage:"), "{stdout:?}");
    assert!(stdout.contains("--session-id"), "{stdout:?}");
}

/// The abort-compensation integration scenario (M1 acceptance 4, 18f
/// Q1A): a run parked mid-turn on a held provider stream takes SIGKILL
/// (a hard crash — no graceful shutdown, so the loop never writes a
/// closer: `interrupted` is reserved for exactly this orphan shape),
/// leaving the open turn on disk; the `--session-id` resume repairs the
/// orphan with the synthesized `step/end` + `turn/end{kind:
/// interrupted}` closers and drives the conversation to completion.
#[test]
fn sigint_mid_run_repairs_the_orphan_on_resume() {
    require_artifacts();
    let _gate = common::e2e_gate(&E2E_GATE);
    // The drip-hold mock: the stream answers the request head and then
    // stays open with ping frames, so the run parks inside the turn
    // (the host_boot signals-test pattern).
    let hold = TcpListener::bind("127.0.0.1:0").expect("the hold binds");
    let hold_port = hold.local_addr().expect("hold addr").port();
    let _hold_thread = std::thread::spawn(move || {
        if let Ok((mut stream, _)) = hold.accept() {
            let head = "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nConnection: close\r\n\r\n: ping\n\n";
            let _ = stream.write_all(head.as_bytes());
            loop {
                std::thread::sleep(Duration::from_millis(50));
                if stream.write_all(b": ping\n\n").is_err() {
                    return;
                }
            }
        }
    });
    let home = TempHome::new("abort-resume");
    let mut child = boot_command(&home, &format!("http://127.0.0.1:{hold_port}"))
        .arg("--json")
        .arg("say hi")
        .spawn()
        .expect("the fr binary spawns");
    // The serve window: boot settles and the generation holds on the
    // dripping stream; the kill lands inside the open turn (a condition
    // wait, not a load-dependent fixed sleep).
    wait_for_open_turn(&home);
    let delivery = Command::new("kill")
        .arg("-s")
        .arg("SIGKILL")
        .arg(child.id().to_string())
        .status()
        .expect("kill runs");
    assert!(delivery.success(), "SIGKILL delivered");
    let status = child.wait().expect("the child exits after the signal");
    assert_eq!(
        status.signal(),
        Some(9),
        "SIGKILL crashes the child (no graceful shutdown)"
    );
    // The interrupted turn is a crash orphan: open on disk, no closer.
    let log = find_session_log(&home);
    assert!(
        !log.lines().any(|line| {
            serde_json::from_str::<serde_json::Value>(line)
                .is_ok_and(|event| event["type"] == "turn/end")
        }),
        "the orphaned turn carries no turn/end yet: {log}"
    );
    let session_id = session_id_of(&home);
    // The resume: a completing exchange, adopted and repaired.
    let mock = MockMessages::spawn(SSE_BODY);
    let output = boot_command(&home, &mock.base_url())
        .args(["--json", "--session-id", &session_id, "say hi again"])
        .output()
        .expect("the fr binary runs");
    assert_eq!(output.status.code(), Some(0), "the resume completes");
    let stdout = String::from_utf8_lossy(&output.stdout);
    let last = stdout.lines().last().expect("the final frame");
    let frame: serde_json::Value = serde_json::from_str(last).expect("the final frame decodes");
    assert_eq!(frame["type"], "final");
    assert_eq!(frame["text"], "mocked answer");
    // The repair landed: the orphan closed with the interrupted reason
    // before the resumed turn ran (the resume itself proves replay
    // legality — the restore gate would refuse a malformed log).
    let log = find_session_log(&home);
    let closers: Vec<serde_json::Value> = log
        .lines()
        .filter_map(|line| serde_json::from_str::<serde_json::Value>(line).ok())
        .filter(|event| event["type"] == "turn/end")
        .collect();
    assert_eq!(
        closers.len(),
        2,
        "the orphan closer plus the completed turn"
    );
    assert_eq!(
        closers[0]["data"]["reason"],
        serde_json::json!({ "kind": "interrupted" }),
        "the orphan closes with interrupted: {}",
        closers[0]
    );
    assert_eq!(
        closers[1]["data"],
        serde_json::json!({ "turn": 2, "reason": { "kind": "completed" } }),
        "the resumed turn completes: {}",
        closers[1]
    );
}

/// Walks every session-log path under one root (the single-log e2e
/// contract's shared traversal).
fn walk_session_logs(dir: &std::path::Path, found: &mut Vec<std::path::PathBuf>) {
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

/// The session id of the single session under one home (the directory
/// name below the encoded project segment; the v4 layout encodes the id
/// as one path segment and headless ids are segment-safe).
fn session_id_of(home: &TempHome) -> String {
    let sessions = home.path().join("sessions");
    let mut found = Vec::new();
    walk_session_logs(&sessions, &mut found);
    assert_eq!(found.len(), 1, "one session log per e2e home");
    found
        .remove(0)
        .parent()
        .expect("the log lives in the session dir")
        .file_name()
        .expect("the session dir names the id")
        .to_string_lossy()
        .into_owned()
}

/// The parent's first exchange: one `subagent` tool call (the input
/// rides `input_json_delta` chunks after an empty `tool_use` block, the
/// deepseek SSE shape).
const SUBAGENT_CALL_BODY: &str = ": ping

event: message_start
data: {\"type\":\"message_start\",\"message\":{\"usage\":{\"input_tokens\":5,\"output_tokens\":1}}}

event: content_block_start
data: {\"type\":\"content_block_start\",\"index\":0,\"content_block\":{\"type\":\"tool_use\",\"id\":\"call_sub_1\",\"name\":\"subagent\",\"input\":{}}}

event: content_block_delta
data: {\"type\":\"content_block_delta\",\"index\":0,\"delta\":{\"type\":\"input_json_delta\",\"partial_json\":\"{\\\"description\\\": \\\"research\\\", \\\"prompt\\\": \\\"count the widgets\\\"}\"}}

event: content_block_stop
data: {\"type\":\"content_block_stop\",\"index\":0}

event: message_delta
data: {\"type\":\"message_delta\",\"delta\":{\"stop_reason\":\"tool_use\"},\"usage\":{\"output_tokens\":12}}

event: message_stop
data: {\"type\":\"message_stop\"}

";

/// The parent's first exchange: two parallel-safe `subagent` calls in
/// one assistant message. The subagent tool is concurrency-safe, so the
/// loop's parallel tool group starts both child creations concurrently —
/// the exact shape that used to close the session-projections/subagents/
/// agent-loop realm-spawn wait cycle.
const TWO_SUBAGENT_CALLS_BODY: &str = ": ping

event: message_start
data: {\"type\":\"message_start\",\"message\":{\"usage\":{\"input_tokens\":5,\"output_tokens\":1}}}

event: content_block_start
data: {\"type\":\"content_block_start\",\"index\":0,\"content_block\":{\"type\":\"tool_use\",\"id\":\"call_sub_a\",\"name\":\"subagent\",\"input\":{}}}

event: content_block_delta
data: {\"type\":\"content_block_delta\",\"index\":0,\"delta\":{\"type\":\"input_json_delta\",\"partial_json\":\"{\\\"description\\\": \\\"research a\\\", \\\"prompt\\\": \\\"count the red widgets\\\"}\"}}

event: content_block_stop
data: {\"type\":\"content_block_stop\",\"index\":0}

event: content_block_start
data: {\"type\":\"content_block_start\",\"index\":1,\"content_block\":{\"type\":\"tool_use\",\"id\":\"call_sub_b\",\"name\":\"subagent\",\"input\":{}}}

event: content_block_delta
data: {\"type\":\"content_block_delta\",\"index\":1,\"delta\":{\"type\":\"input_json_delta\",\"partial_json\":\"{\\\"description\\\": \\\"research b\\\", \\\"prompt\\\": \\\"count the blue widgets\\\"}\"}}

event: content_block_stop
data: {\"type\":\"content_block_stop\",\"index\":1}

event: message_delta
data: {\"type\":\"message_delta\",\"delta\":{\"stop_reason\":\"tool_use\"},\"usage\":{\"output_tokens\":20}}

event: message_stop
data: {\"type\":\"message_stop\"}

";

/// The parent's first exchange: one `list_agents` tool call with no
/// children (the empty-state arm; the input rides the SSE `tool_use`
/// shape verbatim).
const LIST_AGENTS_CALL_BODY: &str = ": ping

event: message_start
data: {\"type\":\"message_start\",\"message\":{\"usage\":{\"input_tokens\":5,\"output_tokens\":1}}}

event: content_block_start
data: {\"type\":\"content_block_start\",\"index\":0,\"content_block\":{\"type\":\"tool_use\",\"id\":\"call_list_1\",\"name\":\"list_agents\",\"input\":{}}}

event: content_block_delta
data: {\"type\":\"content_block_delta\",\"index\":0,\"delta\":{\"type\":\"input_json_delta\",\"partial_json\":\"{}\"}}

event: content_block_stop
data: {\"type\":\"content_block_stop\",\"index\":0}

event: message_delta
data: {\"type\":\"message_delta\",\"delta\":{\"stop_reason\":\"tool_use\"},\"usage\":{\"output_tokens\":5}}

event: message_stop
data: {\"type\":\"message_stop\"}

";

/// The parent's post-tool continuation and the settlement-turn answer.
const PARENT_FINAL_BODY: &str = ": ping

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
data: {\"type\":\"content_block_delta\",\"index\":1,\"delta\":{\"type\":\"text_delta\",\"text\":\"delegation complete\"}}

event: content_block_stop
data: {\"type\":\"content_block_stop\",\"index\":1}

event: message_delta
data: {\"type\":\"message_delta\",\"delta\":{\"stop_reason\":\"end_turn\"},\"usage\":{\"output_tokens\":9}}

event: message_stop
data: {\"type\":\"message_stop\"}

";

/// Phase 19 e2e: the parent's `subagent` tool call spawns a real child
/// session in its own realm; the run completes and the home ends with
/// two session logs — the child's header carries the delegation facts
/// (parentSession, origin, delegationDepth) and its log carries the
/// durable descriptor, while the parent's log carries the catalog row.
#[test]
fn headless_spawn_places_the_child_session_in_its_own_realm() {
    require_artifacts();
    let _gate = common::e2e_gate(&E2E_GATE);
    let mock = MockMessages::spawn_scripted(vec![SUBAGENT_CALL_BODY, SSE_BODY, PARENT_FINAL_BODY]);
    let home = TempHome::new("subagent-spawn");
    let output = boot_command(&home, &mock.base_url())
        .arg("delegate the research")
        .output()
        .expect("the fr binary runs");
    assert_eq!(
        output.status.code(),
        Some(0),
        "the run exits zero: {}",
        String::from_utf8_lossy(&output.stderr)
    );

    let sessions = home.path().join("sessions");
    let mut logs = Vec::new();
    walk_session_logs(&sessions, &mut logs);
    assert_eq!(
        logs.len(),
        2,
        "the parent plus the child session logs: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    let decoded: Vec<(std::path::PathBuf, String)> = logs
        .into_iter()
        .map(|path| {
            let bytes = std::fs::read(&path).expect("the log reads");
            let text = if path.to_string_lossy().ends_with(".zstd") {
                zstd::stream::decode_all(bytes.as_slice()).expect("the log decodes")
            } else {
                bytes
            };
            (path, String::from_utf8(text).expect("the log is utf-8"))
        })
        .collect();
    let header_of = |text: &str| {
        serde_json::from_str::<serde_json::Value>(text.lines().next().expect("the header line"))
            .expect("the header decodes")
    };
    let child = decoded
        .iter()
        .find(|(_, text)| header_of(text)["origin"] == "subagent")
        .expect("one child session log");
    let parent = decoded
        .iter()
        .find(|(path, _)| path != &child.0)
        .expect("the parent session log");
    let parent_header = header_of(&parent.1);
    let parent_id = parent_header["id"].as_str().expect("the parent id");
    let child_header = header_of(&child.1);
    assert_eq!(
        child_header["parentSession"],
        serde_json::json!(parent_id),
        "the child names its durable parent"
    );
    assert_eq!(
        child_header["delegationDepth"],
        serde_json::json!(1),
        "the child advances the persisted depth"
    );
    assert_eq!(
        count_type(&child.1, "subagent/descriptor"),
        1,
        "the child log carries its durable descriptor"
    );
    assert!(
        count_type(&parent.1, "subagent/catalog") >= 1,
        "the parent log carries the catalog row"
    );
}

/// Parallel subagent creation must complete without the projection/
/// subagent/agent-loop lane deadlock. Both children run in their own
/// realms; the parent log carries both catalog rows, and the run exits
/// zero within the outer test harness timeout.
#[test]
fn headless_parallel_subagent_spawns_complete() {
    require_artifacts();
    let _gate = common::e2e_gate(&E2E_GATE);
    let mock = MockMessages::spawn_scripted(vec![TWO_SUBAGENT_CALLS_BODY, PARENT_FINAL_BODY]);
    let home = TempHome::new("parallel-subagent-spawn");
    let output = boot_command(&home, &mock.base_url())
        .arg("delegate both research tasks")
        .output()
        .expect("the fr binary runs");
    assert_eq!(
        output.status.code(),
        Some(0),
        "the parallel subagent run exits zero: {}",
        String::from_utf8_lossy(&output.stderr)
    );

    let sessions = home.path().join("sessions");
    let mut logs = Vec::new();
    walk_session_logs(&sessions, &mut logs);
    assert_eq!(
        logs.len(),
        3,
        "the parent plus two child session logs: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    let decoded: Vec<(std::path::PathBuf, String)> = logs
        .into_iter()
        .map(|path| {
            let bytes = std::fs::read(&path).expect("the log reads");
            let text = if path.to_string_lossy().ends_with(".zstd") {
                zstd::stream::decode_all(bytes.as_slice()).expect("the log decodes")
            } else {
                bytes
            };
            (path, String::from_utf8(text).expect("the log is utf-8"))
        })
        .collect();
    let header_of = |text: &str| {
        serde_json::from_str::<serde_json::Value>(text.lines().next().expect("the header line"))
            .expect("the header decodes")
    };
    let children: Vec<_> = decoded
        .iter()
        .filter(|(_, text)| header_of(text)["origin"] == "subagent")
        .collect();
    assert_eq!(
        children.len(),
        2,
        "both children have their own session logs"
    );
    for child in &children {
        assert_eq!(
            count_type(&child.1, "subagent/descriptor"),
            1,
            "each child log carries its durable descriptor"
        );
    }
    let parent = decoded
        .iter()
        .find(|(_, text)| header_of(text)["origin"] != "subagent")
        .expect("the parent session log");
    assert!(
        count_type(&parent.1, "subagent/catalog") >= 2,
        "the parent log carries a catalog row for each child"
    );
}

/// The `list_agents` e2e: the execute frame crosses the real tools
/// pipeline (`WireBodyReply` decode included) and the render endpoint
/// projects the dsh empty-state text into the durable tool result.
#[test]
fn headless_list_agents_crosses_the_real_tools_pipeline() {
    require_artifacts();
    let _gate = common::e2e_gate(&E2E_GATE);
    let mock = MockMessages::spawn_scripted(vec![LIST_AGENTS_CALL_BODY, SSE_BODY]);
    let home = TempHome::new("list-agents");
    let output = boot_command(&home, &mock.base_url())
        .arg("list the agents")
        .output()
        .expect("the fr binary runs");
    assert_eq!(
        output.status.code(),
        Some(0),
        "the run exits zero: {}",
        String::from_utf8_lossy(&output.stderr)
    );

    let sessions = home.path().join("sessions");
    let mut logs = Vec::new();
    walk_session_logs(&sessions, &mut logs);
    assert_eq!(logs.len(), 1, "one parent session log");
    let bytes = std::fs::read(&logs[0]).expect("the log reads");
    let text = if logs[0].to_string_lossy().ends_with(".zstd") {
        zstd::stream::decode_all(bytes.as_slice()).expect("the log decodes")
    } else {
        bytes
    };
    let text = String::from_utf8(text).expect("the log is utf-8");
    let result = text
        .lines()
        .filter_map(|line| serde_json::from_str::<serde_json::Value>(line).ok())
        .find(|event| event["type"] == "tool/result")
        .expect("the tool result event is logged");
    let body = result
        .pointer("/data/message/content/0/text")
        .and_then(serde_json::Value::as_str)
        .unwrap_or_default();
    assert_eq!(
        body, "Subagent capacity: running=0, limit=8\nlead [running] — root agent",
        "the render endpoint's dsh 0.4 capacity + root row reaches the model"
    );
}

/// A capturing Messages mock: answers `body`, and records the request body
/// of every non-title request into the shared handle so a test can assert
/// what reached the provider.
struct CapturingMessages {
    stop: Arc<AtomicBool>,
    handle: Option<JoinHandle<()>>,
    port: u16,
    captured: Arc<std::sync::Mutex<Vec<String>>>,
}

impl CapturingMessages {
    fn spawn(body: &'static str) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").expect("the mock binds");
        let port = listener.local_addr().expect("the mock addr").port();
        listener
            .set_nonblocking(true)
            .expect("the mock goes nonblocking");
        let stop = Arc::new(AtomicBool::new(false));
        let stop_thread = Arc::clone(&stop);
        let captured = Arc::new(std::sync::Mutex::new(Vec::new()));
        let captured_thread = Arc::clone(&captured);
        let handle = std::thread::spawn(move || {
            let mut served = false;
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
                    captured_thread.lock().expect("capture lock").push(request);
                    common::answer_scripted(&mut stream, body);
                    served = true;
                } else {
                    std::thread::sleep(Duration::from_millis(10));
                }
                if served {
                    return;
                }
            }
        });
        Self {
            stop,
            handle: Some(handle),
            port,
            captured,
        }
    }

    fn base_url(&self) -> String {
        format!("http://127.0.0.1:{}", self.port)
    }
}

impl Drop for CapturingMessages {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Release);
        if let Some(handle) = self.handle.take() {
            let _ = handle.join();
        }
    }
}

/// Asserts every `type` keyword in one JSON subtree is a valid JSON Schema
/// type. The `json` author spelling (an invalid wire type) is the exact
/// 2026-11-29 `cordis_inspect_query` defect that made the provider reject the
/// whole tools array.
fn assert_no_bogus_schema_types(node: &serde_json::Value, path: &str) {
    match node {
        serde_json::Value::Object(map) => {
            if let Some(serde_json::Value::String(word)) = map.get("type") {
                assert!(
                    matches!(
                        word.as_str(),
                        "object" | "array" | "string" | "number" | "integer" | "boolean" | "null"
                    ),
                    "invalid JSON Schema type \"{word}\" at {path} (the provider rejects the \
                     whole tools array for one bad schema)"
                );
            }
            for (key, child) in map {
                assert_no_bogus_schema_types(child, &format!("{path}.{key}"));
            }
        }
        serde_json::Value::Array(items) => {
            for (index, child) in items.iter().enumerate() {
                assert_no_bogus_schema_types(child, &format!("{path}[{index}]"));
            }
        }
        _ => {}
    }
}

/// The real-wire guard for the 2026-11-29 `cordis_inspect_query` defect: a
/// plain-native session's first turn must ship a tool list the provider
/// accepts — every tool's `input_schema` (every `type` keyword) is valid
/// JSON Schema. Before the fix, `cordis_inspect_query.input` carried
/// `"type": "json"` and the provider failed the entire turn with
/// "Invalid schema for function '`cordis_inspect_query`'".
#[test]
fn the_provider_request_carries_only_valid_tool_schemas() {
    require_artifacts();
    let _gate = common::e2e_gate(&E2E_GATE);
    let mock = CapturingMessages::spawn(SSE_BODY);
    let home = TempHome::new("valid-tool-schemas");
    let output = boot_command(&home, &mock.base_url())
        .arg("say hi")
        .output()
        .expect("the fr binary runs");
    assert_eq!(
        output.status.code(),
        Some(0),
        "the run exits zero: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    let bodies = mock.captured.lock().expect("capture lock").clone();
    assert!(
        !bodies.is_empty(),
        "the provider received at least one request"
    );
    let mut checked = false;
    for request in &bodies {
        let Some((_, body)) = request.split_once("\r\n\r\n") else {
            continue;
        };
        let Ok(parsed) = serde_json::from_str::<serde_json::Value>(body) else {
            continue;
        };
        let Some(tools) = parsed.get("tools").and_then(serde_json::Value::as_array) else {
            continue;
        };
        checked = true;
        for tool in tools {
            let name = tool
                .get("name")
                .and_then(serde_json::Value::as_str)
                .unwrap_or("<unnamed>");
            if let Some(schema) = tool.get("input_schema") {
                assert_no_bogus_schema_types(schema, &format!("tools[{name}].input_schema"));
            }
        }
        // The merged inspect tool is present in the plain-native tool set,
        // so this request also exercises the fixed schema end to end.
        let names: Vec<&str> = tools
            .iter()
            .filter_map(|tool| tool.get("name").and_then(serde_json::Value::as_str))
            .collect();
        assert!(
            names.contains(&"cordis_inspect"),
            "the plain-native tool set carries cordis_inspect: {names:?}"
        );
    }
    assert!(
        checked,
        "at least one captured request carried a tools array: {} bodies",
        bodies.len()
    );
}
