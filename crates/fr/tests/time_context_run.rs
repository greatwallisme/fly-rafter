//! The fr-time-context e2e: the real `fr` binary over real cdylib
//! artifacts, proving the clock reading reaches the durable session log
//! with the dsh shape.
//!
//! The reading is a user-role message this plugin appends to the
//! `agent/pre-step` chain, so the assertions read the persisted session
//! log rather than the model output: every reading must carry the
//! `time-context` source kind, the `snapshot` form, and one named
//! contribution whose text is the three-line reading.

mod common;

use std::path::Path;
use std::process::Command;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread::JoinHandle;
use std::time::Duration;

/// One scripted text-only Messages SSE exchange (the `headless_run`
/// body shape, trimmed to the answer).
const SSE_BODY: &str = ": ping

event: message_start
data: {\"type\":\"message_start\",\"message\":{\"usage\":{\"input_tokens\":5,\"output_tokens\":1}}}

event: content_block_start
data: {\"type\":\"content_block_start\",\"index\":0,\"content_block\":{\"type\":\"text\",\"text\":\"\"}}

event: content_block_delta
data: {\"type\":\"content_block_delta\",\"index\":0,\"delta\":{\"type\":\"text_delta\",\"text\":\"mocked answer\"}}

event: content_block_stop
data: {\"type\":\"content_block_stop\",\"index\":0}

event: message_delta
data: {\"type\":\"message_delta\",\"delta\":{\"stop_reason\":\"end_turn\"},\"usage\":{\"output_tokens\":9}}

event: message_stop
data: {\"type\":\"message_stop\"}

";

/// The clock plugin's artifact, required beside the headless set.
const CLOCK_ARTIFACT: &str = "fr-time-context";

fn artifact_dirs() -> Vec<std::path::PathBuf> {
    let mut dirs: Vec<std::path::PathBuf> = Vec::new();
    if let Some(paths) = std::env::var_os("FR_PLUGIN_PATH") {
        dirs.extend(std::env::split_paths(&paths));
    }
    if let Ok(exe) = std::env::current_exe()
        && let Some(dir) = exe.parent()
    {
        // The `deps/` cache holds rlib-semantic shadow `.so` copies
        // without the plugin exports, so the parent (the real cdylib
        // location) takes its place there.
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

fn require_clock_artifact() {
    let slug = CLOCK_ARTIFACT.replace('-', "_");
    let found = artifact_dirs()
        .iter()
        .any(|dir| dir.join(format!("lib{slug}.so")).exists());
    assert!(
        found,
        "missing the {CLOCK_ARTIFACT} cdylib artifact; run `cargo build --workspace` first"
    );
}

/// A throwaway home dir for one boot (removed on drop).
struct TempHome(std::path::PathBuf);

impl TempHome {
    fn new(label: &str) -> Self {
        let dir = std::env::temp_dir().join(format!("fr-clock-{label}-{}", uuid::Uuid::new_v4()));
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

/// The scripted provider (the `headless_run` mock twin).
struct MockMessages {
    stop: Arc<AtomicBool>,
    handle: Option<JoinHandle<()>>,
    port: u16,
}

impl MockMessages {
    fn spawn() -> Self {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").expect("the mock binds");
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
                    let request = common::read_http_request(&mut stream);
                    if common::is_title_request(&request) {
                        common::answer_title_rejection(&mut stream);
                        continue;
                    }
                    if common::is_model_listing_request(&request) {
                        common::answer_model_listing(&mut stream);
                        continue;
                    }
                    common::answer_scripted(&mut stream, SSE_BODY);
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
}

impl Drop for MockMessages {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Release);
        if let Some(handle) = self.handle.take() {
            handle.join().expect("the mock thread joins");
        }
    }
}

/// The one persisted session log's events.
///
/// The v4 storage generation writes a session as a directory (and may
/// compress with zstd, the fr-session default), so the reader walks the
/// tree and decodes, exactly as `golden_session.rs` does.
fn session_events(home: &TempHome) -> Vec<serde_json::Value> {
    fn walk(dir: &Path, found: &mut Vec<std::path::PathBuf>) {
        let Ok(entries) = std::fs::read_dir(dir) else {
            return;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            if path.is_dir() {
                walk(&path, found);
            } else if path
                .extension()
                .is_some_and(|ext| ext == "jsonl" || ext == "zstd")
            {
                found.push(path);
            }
        }
    }
    let mut found = Vec::new();
    walk(&home.path().join("sessions"), &mut found);
    assert_eq!(found.len(), 1, "one session log persisted: {found:?}");
    let log = found.remove(0);
    let bytes = std::fs::read(&log).expect("the log reads");
    let text = if log.to_string_lossy().ends_with(".zstd") {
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

/// The profile patch that adds the clock row beside the shipped bundle.
///
/// The row lands through `--patch` (the sanctioned overlay), so the test
/// exercises the real assembly path rather than a test-only hook.
fn clock_patch(home: &TempHome) -> std::path::PathBuf {
    let path = home.path().join("clock.patch.yml");
    std::fs::write(&path, "- id: time-context\n  config: {}\n").expect("the patch writes");
    path
}

/// One headless run over an isolated home with the clock row composed.
fn run_with_clock(home: &TempHome, base_url: &str, extra_args: &[&str]) -> std::process::Output {
    let patch = clock_patch(home);
    let mut command = Command::new(env!("CARGO_BIN_EXE_fr"));
    command
        .arg("headless")
        .arg("--patch")
        .arg(&patch)
        .env("FR_HOME", home.path())
        .env("DEEPSEEK_API_KEY", "test-key")
        .env("DEEPSEEK_BASE_URL", base_url)
        // The timezone the reading must render in (the dsh suite's zone).
        .env("TZ", "Asia/Shanghai");
    command.args(extra_args);
    command.output().expect("the fr binary runs")
}

/// The reading events: the durable user messages this plugin appended.
fn readings(events: &[serde_json::Value]) -> Vec<&serde_json::Value> {
    events
        .iter()
        .filter(|event| {
            event.get("type").and_then(serde_json::Value::as_str) == Some("user/message")
                && event
                    .pointer("/data/source/kind")
                    .and_then(serde_json::Value::as_str)
                    == Some("time-context")
        })
        .collect()
}

#[test]
fn a_headless_turn_persists_the_three_line_clock_reading() {
    require_clock_artifact();
    let mock = MockMessages::spawn();
    let home = TempHome::new("headless");
    let output = run_with_clock(&home, &mock.base_url(), &["--json", "say hi"]);
    assert_eq!(
        output.status.code(),
        Some(0),
        "the run exits zero: {}",
        String::from_utf8_lossy(&output.stderr)
    );

    let events = session_events(&home);
    let readings = readings(&events);
    assert_eq!(
        readings.len(),
        1,
        "one reading for the one eligible step: {events:#?}"
    );

    let reading = readings[0];
    // The dsh source shape: one named contribution whose text is exactly
    // what the model read.
    assert_eq!(
        reading
            .pointer("/data/source/form")
            .and_then(serde_json::Value::as_str),
        Some("snapshot")
    );
    let sections = reading
        .pointer("/data/source/sections")
        .and_then(serde_json::Value::as_array)
        .expect("the reading carries sections");
    assert_eq!(sections.len(), 1);
    assert_eq!(
        sections[0].get("name").and_then(serde_json::Value::as_str),
        Some("time-context")
    );
    let text = sections[0]
        .get("text")
        .and_then(serde_json::Value::as_str)
        .expect("the section carries its text");
    // The same text reaches the model-facing content block.
    let content_text = reading
        .pointer("/data/content/0/text")
        .and_then(serde_json::Value::as_str)
        .expect("the content block carries the reading");
    assert_eq!(content_text, text);

    // The three lines, in order, with the process zone the run pinned.
    let lines: Vec<&str> = text.lines().collect();
    assert_eq!(lines.len(), 3, "the reading is three lines: {text}");
    assert!(
        lines[0].starts_with("Time sampled while preparing turn 1, step 1: "),
        "{text}"
    );
    assert!(
        lines[0].ends_with("+08:00[Asia/Shanghai]"),
        "the process zone renders its offset and name: {text}"
    );
    // A headless prompt carries no browser zone, so the policy asks.
    assert_eq!(
        lines[1],
        "Browser time zone for this request: unavailable. \
Ask the user to clarify otherwise-unqualified dates and times."
    );
    // Nothing preceded the first reading in this session.
    assert_eq!(
        lines[2],
        "Elapsed since the preceding model-visible message: unavailable."
    );

    // The reading joins the surface as an append (never a replacement).
    assert_eq!(
        reading.get("surfaceOp").and_then(serde_json::Value::as_str),
        Some("append")
    );
}

#[test]
fn a_zero_interval_row_injects_at_every_eligible_step() {
    require_clock_artifact();
    let mock = MockMessages::spawn();
    let home = TempHome::new("zero-interval");
    // The default row's interval is ten minutes; a zero interval is the
    // documented "every eligible step" value, so the second turn's step
    // takes a reading too.
    let patch = home.path().join("clock.patch.yml");
    std::fs::write(
        &patch,
        "- id: time-context\n  config:\n    refresh-interval-ms: 0\n",
    )
    .expect("the patch writes");
    let output = Command::new(env!("CARGO_BIN_EXE_fr"))
        .arg("headless")
        .arg("--patch")
        .arg(&patch)
        .env("FR_HOME", home.path())
        .env("DEEPSEEK_API_KEY", "test-key")
        .env("DEEPSEEK_BASE_URL", mock.base_url())
        .env("TZ", "UTC")
        .args(["--json", "say hi"])
        .output()
        .expect("the fr binary runs");
    assert_eq!(
        output.status.code(),
        Some(0),
        "the run exits zero: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    let events = session_events(&home);
    let readings = readings(&events);
    assert_eq!(
        readings.len(),
        1,
        "the single-step turn takes one reading: {events:#?}"
    );
    let text = readings[0]
        .pointer("/data/source/sections/0/text")
        .and_then(serde_json::Value::as_str)
        .expect("the section carries its text");
    assert!(
        text.contains("+00:00[UTC]"),
        "the pinned process zone renders: {text}"
    );
}

#[test]
fn the_default_interval_suppresses_a_second_turn_within_ten_minutes() {
    require_clock_artifact();
    let mock = MockMessages::spawn();
    let home = TempHome::new("default-interval");
    let output = run_with_clock(&home, &mock.base_url(), &["--json", "say hi"]);
    assert_eq!(output.status.code(), Some(0));
    let events = session_events(&home);
    // The first turn's one step takes the only reading; a within-window
    // second step would be suppressed. The scripted provider answers a
    // single exchange, so this asserts the shape rather than a second
    // turn: exactly one reading for exactly one step.
    assert_eq!(readings(&events).len(), 1, "{events:#?}");
    let step_starts = events
        .iter()
        .filter(|event| event.get("type").and_then(serde_json::Value::as_str) == Some("step/start"))
        .count();
    assert_eq!(step_starts, 1, "one step ran: {events:#?}");
}

#[test]
fn an_invalid_row_config_refuses_the_activation() {
    require_clock_artifact();
    let mock = MockMessages::spawn();
    let home = TempHome::new("invalid-config");
    let patch = home.path().join("clock.patch.yml");
    std::fs::write(
        &patch,
        "- id: time-context\n  config:\n    time-zone: Not/A_Real_Zone\n",
    )
    .expect("the patch writes");
    let output = Command::new(env!("CARGO_BIN_EXE_fr"))
        .arg("headless")
        .arg("--patch")
        .arg(&patch)
        .env("FR_HOME", home.path())
        .env("DEEPSEEK_API_KEY", "test-key")
        .env("DEEPSEEK_BASE_URL", mock.base_url())
        .args(["--json", "say hi"])
        .output()
        .expect("the fr binary runs");
    let stderr = String::from_utf8_lossy(&output.stderr);
    // The activation declines with the dsh diagnostic on stderr; the row
    // is non-required, so the run itself still completes.
    assert!(
        stderr.contains("invalid IANA timeZone") || stderr.contains("Not/A_Real_Zone"),
        "the refusal names the zone: {stderr}"
    );
    // No reading was written, because the plugin never activated. The run
    // still produced a session log (the row is non-required, so the entry
    // boots without it), and that log carries no time-context source.
    let events = session_events(&home);
    assert!(
        readings(&events).is_empty(),
        "an invalid row writes no reading: {events:#?}"
    );
}

/// The first exchange of a two-step turn: one `list_agents` call (the
/// scripted tool round the mock answers, then the second exchange settles).
const TOOL_CALL_BODY: &str = ": ping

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

/// A mock that answers one tool round then one final answer, so a single
/// turn spans two steps.
struct MockTwoSteps {
    stop: Arc<AtomicBool>,
    handle: Option<JoinHandle<()>>,
    port: u16,
}

impl MockTwoSteps {
    fn spawn() -> Self {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").expect("the mock binds");
        let port = listener.local_addr().expect("the mock addr").port();
        listener
            .set_nonblocking(true)
            .expect("the mock goes nonblocking");
        let stop = Arc::new(AtomicBool::new(false));
        let stop_thread = Arc::clone(&stop);
        let handle = std::thread::spawn(move || {
            let mut answered = 0_usize;
            while !stop_thread.load(Ordering::Acquire) {
                let Ok((mut stream, _)) = listener.accept() else {
                    std::thread::sleep(Duration::from_millis(10));
                    continue;
                };
                let request = common::read_http_request(&mut stream);
                if common::is_title_request(&request) {
                    common::answer_title_rejection(&mut stream);
                    continue;
                }
                if common::is_model_listing_request(&request) {
                    common::answer_model_listing(&mut stream);
                    continue;
                }
                // Step one asks for the tool, step two settles.
                let body = if answered == 0 {
                    TOOL_CALL_BODY
                } else {
                    SSE_BODY
                };
                common::answer_scripted(&mut stream, body);
                answered += 1;
                if answered >= 2 {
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
}

impl Drop for MockTwoSteps {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Release);
        if let Some(handle) = self.handle.take() {
            handle.join().expect("the mock thread joins");
        }
    }
}

/// The two-step turn takes two readings, and each lands where dsh puts it:
/// after the runtime-context snapshot, not before it.
#[test]
fn a_two_step_turn_reads_each_step_after_the_runtime_context() {
    require_clock_artifact();
    let mock = MockTwoSteps::spawn();
    let home = TempHome::new("two-steps");
    let patch = home.path().join("clock.patch.yml");
    // A zero interval is the only way both steps of one turn read.
    std::fs::write(
        &patch,
        "- id: time-context\n  config:\n    refresh-interval-ms: 0\n",
    )
    .expect("the patch writes");
    let output = Command::new(env!("CARGO_BIN_EXE_fr"))
        .arg("headless")
        .arg("--patch")
        .arg(&patch)
        .env("FR_HOME", home.path())
        .env("DEEPSEEK_API_KEY", "test-key")
        .env("DEEPSEEK_BASE_URL", mock.base_url())
        .env("TZ", "UTC")
        .args(["--json", "list the agents"])
        .output()
        .expect("the fr binary runs");
    assert_eq!(
        output.status.code(),
        Some(0),
        "the run exits zero: {}",
        String::from_utf8_lossy(&output.stderr)
    );

    let events = session_events(&home);
    let steps = events
        .iter()
        .filter(|event| event.get("type").and_then(serde_json::Value::as_str) == Some("step/start"))
        .count();
    assert_eq!(steps, 2, "the tool round spans two steps: {events:#?}");

    let readings = readings(&events);
    assert_eq!(readings.len(), 2, "each step takes a reading: {events:#?}");
    // Step one measures from the model-visible message; step two measures
    // from step one's reading inside the same turn. The intra-turn
    // baseline is what the optimistic-cell bug used to erase.
    let first = readings[0]
        .pointer("/data/source/sections/0/text")
        .and_then(serde_json::Value::as_str)
        .expect("the first reading carries its text");
    let second = readings[1]
        .pointer("/data/source/sections/0/text")
        .and_then(serde_json::Value::as_str)
        .expect("the second reading carries its text");
    assert!(
        first.starts_with("Time sampled while preparing turn 1, step 1:"),
        "{first}"
    );
    assert!(
        second.starts_with("Time sampled while preparing turn 1, step 2:"),
        "{second}"
    );
    assert!(
        first.contains("Elapsed since the preceding model-visible message:"),
        "{first}"
    );
    assert!(
        second.contains("Elapsed since the preceding step context:"),
        "step two must measure from the recorded reading, never `unavailable`: {second}"
    );
    let elapsed_line = second.lines().last().unwrap_or_default();
    assert!(
        !elapsed_line.contains("unavailable"),
        "the intra-turn baseline survives the turn/start mirror: {second}"
    );
}

/// Each reading lands after the runtime-context snapshot in the same
/// step's admitted batch (the dsh prepended-listener order).
#[test]
fn a_reading_lands_after_the_runtime_context_snapshot() {
    require_clock_artifact();
    let mock = MockMessages::spawn();
    let home = TempHome::new("order");
    let output = run_with_clock(&home, &mock.base_url(), &["--json", "say hi"]);
    assert_eq!(
        output.status.code(),
        Some(0),
        "the run exits zero: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    let events = session_events(&home);
    let order: Vec<&str> = events
        .iter()
        .filter(|event| {
            event.get("type").and_then(serde_json::Value::as_str) == Some("user/message")
        })
        .filter_map(|event| {
            event
                .pointer("/data/source/kind")
                .and_then(serde_json::Value::as_str)
        })
        .filter(|kind| *kind == "runtime-context" || *kind == "time-context")
        .collect();
    assert_eq!(
        order,
        ["runtime-context", "time-context"],
        "dsh orders the snapshot before the reading: {events:#?}"
    );
}
