//! The process-level PTC e2e (Phase 21): the real `fr` binary over real
//! cdylib artifacts and a real Node child, driven by a scripted local
//! Messages SSE server plus a profile patch that presents `mode: ptc`
//! (and `danger-full-access` for the arms that must not ask approval).
//! Zero fixture crates; missing artifacts fail loud with the build
//! instruction (the 18a Q1A judgment).

mod common;
use std::net::TcpListener;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread::JoinHandle;
use std::time::Duration;

/// Every first-party plugin crate the composition resolves to a real
/// cdylib artifact (the headless list plus the PTC transport).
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

/// The process-level serialization gate (the integration suite's own
/// harness contract).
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

/// A throwaway home dir for one boot (removed on drop).
struct TempHome(PathBuf);

impl TempHome {
    fn new(label: &str) -> Self {
        let dir = std::env::temp_dir().join(format!("fr-21c-{label}-{}", uuid::Uuid::new_v4()));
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

/// One scripted Messages SSE exchange (the `headless_run` mock twin).
struct MockMessages {
    stop: Arc<AtomicBool>,
    handle: Option<JoinHandle<()>>,
    port: u16,
}

impl MockMessages {
    /// One scripted sequence: connection N receives `bodies[N]`; past
    /// the script the last body repeats.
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

/// Escapes one string for the double nesting the `input_json_delta`
/// partial JSON rides inside the SSE data JSON.
fn nested(text: &str) -> String {
    text.replace('\\', "\\\\").replace('"', "\\\"")
}

/// The fixed SSE prelude/suffix around one `input_json_delta`-carried
/// tool call (the deepseek `tool_use` shape).
const CALL_HEAD: &str = ": ping

event: message_start
data: {\"type\":\"message_start\",\"message\":{\"usage\":{\"input_tokens\":5,\"output_tokens\":1}}}

event: content_block_start
data: {\"type\":\"content_block_start\",\"index\":0,\"content_block\":{\"type\":\"tool_use\",\"id\":\"call_ptc_1\",\"name\":\"run_code\",\"input\":{}}}

event: content_block_delta
data: {\"type\":\"content_block_delta\",\"index\":0,\"delta\":{\"type\":\"input_json_delta\",\"partial_json\":\"";
const CALL_TAIL: &str = "\"}}

event: content_block_stop
data: {\"type\":\"content_block_stop\",\"index\":0}

event: message_delta
data: {\"type\":\"message_delta\",\"delta\":{\"stop_reason\":\"tool_use\"},\"usage\":{\"output_tokens\":12}}

event: message_stop
data: {\"type\":\"message_stop\"}

";

/// The fixed SSE prelude/suffix around one text answer.
const TEXT_HEAD: &str = ": ping

event: message_start
data: {\"type\":\"message_start\",\"message\":{\"usage\":{\"input_tokens\":5,\"output_tokens\":1}}}

event: content_block_start
data: {\"type\":\"content_block_start\",\"index\":0,\"content_block\":{\"type\":\"text\",\"text\":\"";
const TEXT_TAIL: &str = "\"}}

event: content_block_stop
data: {\"type\":\"content_block_stop\",\"index\":0}

event: message_delta
data: {\"type\":\"message_delta\",\"delta\":{\"stop_reason\":\"end_turn\"},\"usage\":{\"output_tokens\":9}}

event: message_stop
data: {\"type\":\"message_stop\"}

";

/// One SSE body whose single turn calls `run_code` with the given
/// code and description.
fn run_code_call_body(code: &str, description: &str) -> String {
    let partial = nested(&format!(
        "{{\"code\": \"{}\", \"description\": \"{}\"}}",
        nested(code),
        nested(description)
    ));
    format!("{CALL_HEAD}{partial}{CALL_TAIL}")
}

/// One SSE body whose single turn answers with `text`.
fn final_text_body(text: &str) -> String {
    format!("{TEXT_HEAD}{}{TEXT_TAIL}", nested(text))
}

/// Writes the PTC presentation patch into one home and returns its
/// path: the tools row presents `mode: ptc`; `danger_full_access`
/// additionally replaces the sandbox row with the fully-open mode (the
/// approval-free arms); `persistent` adds the retained REPL mode.
fn write_patch(home: &TempHome, danger_full_access: bool, persistent: bool) -> PathBuf {
    let mut text = String::from("- id: tools\n  config:\n    mode: ptc\n");
    if danger_full_access {
        text.push_str("- id: sandbox\n  config:\n    mode: danger-full-access\n");
        text.push_str("- id: approval-policy\n  config:\n    policy: never\n");
    }
    if persistent {
        text.push_str("- id: ptc\n  config:\n    execution-mode: persistent-in-memory\n");
    }
    let patch = home.path().join("ptc.patch.yml");
    std::fs::write(&patch, text).expect("the patch writes");
    patch
}

/// Boots one run over the scripted exchange sequence.
fn run_ptc(home: &TempHome, base_url: &str, patch: &Path, prompt: &str) -> std::process::Output {
    let patch_text = std::fs::read_to_string(patch).unwrap_or_default();
    let permission_mode = if patch_text.contains("mode: danger-full-access") {
        "danger-full-access"
    } else {
        "workspace-write"
    };
    Command::new(env!("CARGO_BIN_EXE_fr"))
        .arg("--patch")
        .arg(patch)
        .arg("--profile")
        .arg("headless")
        .arg("--json")
        .arg(prompt)
        .env("FR_HOME", home.path())
        .env("DEEPSEEK_API_KEY", "test-key")
        .env("DEEPSEEK_BASE_URL", base_url)
        .env("FR_PERMISSION_MODE", permission_mode)
        .output()
        .expect("the fr binary runs")
}

/// The last boot's child stderr (the failure triage surface).
fn dump_stderr(output: &std::process::Output) {
    std::fs::write("/tmp/ptc_child_stderr.log", &output.stderr).expect("the dump writes");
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

/// The single session log of one home, decoded (zstd when compressed).
fn session_log(home: &TempHome) -> String {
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

/// Counts one event type across the durable log.
fn count_type(log: &str, type_name: &str) -> usize {
    log.lines()
        .filter_map(|line| serde_json::from_str::<serde_json::Value>(line).ok())
        .filter(|event| event["type"] == type_name)
        .count()
}

/// The scenario: `run_code` happy path — the model's program calls two
/// tools, the sub-dispatches run through the real pipeline, and the
/// durable log carries the dispatch-start and dispatch pair.
#[test]
fn run_code_happy_path() {
    require_artifacts();
    let _gate = common::e2e_gate(&E2E_GATE);
    let code = "await tools.bash({description: 'first echo', command: 'echo one'}); await tools.bash({description: 'second echo', command: 'echo two'}); inspect('done both')";
    let body = Box::leak(run_code_call_body(code, "Echo twice").into_boxed_str());
    let final_body = Box::leak(final_text_body("run complete").into_boxed_str());
    let mock = MockMessages::spawn_scripted(vec![body, final_body]);
    let home = TempHome::new("happy");
    let patch = write_patch(&home, true, false);
    let output = run_ptc(&home, &mock.base_url(), &patch, "echo twice please");
    dump_stderr(&output);
    assert_eq!(
        output.status.code(),
        Some(0),
        "the run exits zero: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    let log = session_log(&home);
    assert_eq!(
        count_type(&log, "tool/ptc-dispatch-start"),
        2,
        "both starts append: {log}"
    );
    assert_eq!(
        count_type(&log, "tool/ptc-dispatch"),
        2,
        "both settles append: {log}"
    );
    assert!(
        count_type(&log, "tool/result") >= 1,
        "the outer run_code result lands: {log}"
    );
}

/// The scenario: strip-only reject — an `enum` declaration fails the
/// child-side type erasure, the run settles exception, and the model
/// still receives the failure and continues.
#[test]
fn non_erasable_syntax_fails_closed() {
    require_artifacts();
    let _gate = common::e2e_gate(&E2E_GATE);
    let code = "enum Shade { Dark }; inspect(Shade.Dark)";
    let body = Box::leak(run_code_call_body(code, "Try an enum").into_boxed_str());
    let final_body = Box::leak(final_text_body("recovered").into_boxed_str());
    let mock = MockMessages::spawn_scripted(vec![body, final_body]);
    let home = TempHome::new("non-erasable");
    let patch = write_patch(&home, true, false);
    let output = run_ptc(&home, &mock.base_url(), &patch, "try the enum");
    assert_eq!(
        output.status.code(),
        Some(0),
        "the tool failure feeds the model, the run completes: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    let stdout = String::from_utf8_lossy(&output.stdout);
    let last = stdout.lines().last().expect("the final frame");
    let frame: serde_json::Value = serde_json::from_str(last).expect("the final decodes");
    assert_eq!(frame["type"], "final");
    assert_eq!(frame["text"], "recovered");
    let log = session_log(&home);
    assert!(
        log.contains("code run failed (exception)"),
        "the exception classification reaches the model: {log}"
    );
}

/// The scenario: a lossy-JSON argument (-0) rejects the binding call
/// with the verbatim message and the program catches it and continues.
#[test]
fn lossy_arguments_reject_call() {
    require_artifacts();
    let _gate = common::e2e_gate(&E2E_GATE);
    let code = "try { await tools.bash({description: -0, command: 'echo x'}); } catch (error) { inspect('caught ' + error.message); } inspect('survived')";
    let body = Box::leak(run_code_call_body(code, "Probe the lossy arm").into_boxed_str());
    let final_body = Box::leak(final_text_body("ok").into_boxed_str());
    let mock = MockMessages::spawn_scripted(vec![body, final_body]);
    let home = TempHome::new("lossy");
    let patch = write_patch(&home, true, false);
    let output = run_ptc(&home, &mock.base_url(), &patch, "probe the lossy arm");
    assert_eq!(
        output.status.code(),
        Some(0),
        "the caught rejection keeps the run alive: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    let log = session_log(&home);
    assert!(
        log.contains("binding arguments must be lossless JSON"),
        "the verbatim refusal reaches the model: {log}"
    );
}

/// The scenario: the sub-dispatch reruns the full pipeline — the bash
/// sub-call re-evaluates against the session's standing `workspace-write`
/// policy, and with no escalation requested the run needs no approval:
/// dsh asks only through `approveEscalation` (a requested mode strictly
/// wider than the effective one), so the `ask` policy alone produces no
/// `approval/asked` pair (the 2026-11-08 adjudication A: fr stays 1:1
/// with dsh escalation.ts; the events exist only for escalation audit).
#[test]
fn subdispatch_reruns_pipeline() {
    require_artifacts();
    let _gate = common::e2e_gate(&E2E_GATE);
    let code = "await tools.bash({description: 'asked echo', command: 'echo asked'}); inspect('after the ask')";
    let body = Box::leak(run_code_call_body(code, "Call bash under ask").into_boxed_str());
    let final_body = Box::leak(final_text_body("pipeline observed").into_boxed_str());
    let mock = MockMessages::spawn_scripted(vec![body, final_body]);
    let home = TempHome::new("subdispatch");
    // The presentation patch only: the sandbox row stays
    // workspace-write, the approval policy stays ask.
    let patch = write_patch(&home, false, false);
    let output = run_ptc(&home, &mock.base_url(), &patch, "call bash under ask");
    assert_eq!(
        output.status.code(),
        Some(0),
        "the un-escalated bash runs under the standing policy: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    let log = session_log(&home);
    assert!(
        count_type(&log, "tool/ptc-dispatch-start") >= 1,
        "the sub-dispatch start appends: {log}"
    );
    assert!(
        count_type(&log, "tool/ptc-dispatch") >= 1,
        "the sub-dispatch settles: {log}"
    );
    assert!(
        count_type(&log, "approval/asked") == 0,
        "no escalation, no ask (dsh escalation.ts, adjudication A): {log}"
    );
}

/// The scenario: persistent-in-memory retains state across two `run_code`
/// calls of one agent — the second program reads the variable the
/// first one set.
#[test]
fn persistent_state_survives() {
    require_artifacts();
    let _gate = common::e2e_gate(&E2E_GATE);
    // Scoped-REPL programs copy top-level declarations between calls for
    // one Agent; the second program reads the variable the first set.
    let set_body = Box::leak(
        run_code_call_body(
            "let retained_value = 41; inspect('set')",
            "Set the variable",
        )
        .into_boxed_str(),
    );
    let read_body = Box::leak(
        run_code_call_body(
            "inspect(typeof retained_value === 'number' ? 'persistent-retained-' + (retained_value + 1) : 'lost')",
            "Read the variable",
        )
        .into_boxed_str(),
    );
    let final_body = Box::leak(final_text_body("both ran").into_boxed_str());
    let mock = MockMessages::spawn_scripted(vec![set_body, read_body, final_body]);
    let home = TempHome::new("persistent");
    let patch = write_patch(&home, true, true);
    let output = run_ptc(&home, &mock.base_url(), &patch, "keep the value alive");
    assert_eq!(
        output.status.code(),
        Some(0),
        "the retained run completes: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    let log = session_log(&home);
    // A program-generated marker (never incidental bytes): the second
    // evaluation read the value the first one retained.
    assert!(
        log.contains("persistent-retained-42"),
        "the second evaluation reads the retained 41: {log}"
    );
}

/// The scenario: program stdout streams into the combined logs and the
/// run completes with the final expression.
#[test]
fn stdout_streams_before_exit() {
    require_artifacts();
    let _gate = common::e2e_gate(&E2E_GATE);
    let code = "for (let index = 0; index < 3; index++) inspect('stream-line-' + index); inspect('streamed')";
    let body = Box::leak(run_code_call_body(code, "Stream three lines").into_boxed_str());
    let final_body = Box::leak(final_text_body("seen").into_boxed_str());
    let mock = MockMessages::spawn_scripted(vec![body, final_body]);
    let home = TempHome::new("stdout");
    let patch = write_patch(&home, true, false);
    let output = run_ptc(&home, &mock.base_url(), &patch, "stream some lines");
    assert_eq!(
        output.status.code(),
        Some(0),
        "the streaming run completes: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    let log = session_log(&home);
    for line in ["stream-line-0", "stream-line-1", "stream-line-2"] {
        assert!(log.contains(line), "the streamed line lands: {line}: {log}");
    }
}

/// The scenario: the program is a wrapped async function body — a
/// top-level await and return work; a strict-only violation (`with`)
/// settles as an exception.
#[test]
fn wrapped_body_runs_strict() {
    require_artifacts();
    let _gate = common::e2e_gate(&E2E_GATE);
    // Arm one: top-level await evaluates and explicit inspect emits.
    let await_code =
        "await new Promise((resolve) => setTimeout(resolve, 10)); inspect('awaited and returned')";
    let await_body =
        Box::leak(run_code_call_body(await_code, "Await then inspect").into_boxed_str());
    let await_final = Box::leak(final_text_body("arm one done").into_boxed_str());
    let mock = MockMessages::spawn_scripted(vec![await_body, await_final]);
    let home = TempHome::new("wrapped-await");
    let patch = write_patch(&home, true, false);
    let output = run_ptc(&home, &mock.base_url(), &patch, "await inside the body");
    assert_eq!(
        output.status.code(),
        Some(0),
        "the await arm completes: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    let log = session_log(&home);
    assert!(
        log.contains("awaited and returned"),
        "the returned value crosses: {log}"
    );

    // Arm two: the strict-mode violation fails as an exception.
    let strict_code = "with (Math) { inspect(round(1)); }";
    let strict_body =
        Box::leak(run_code_call_body(strict_code, "Use a with statement").into_boxed_str());
    let strict_final = Box::leak(final_text_body("arm two done").into_boxed_str());
    let mock = MockMessages::spawn_scripted(vec![strict_body, strict_final]);
    let home = TempHome::new("wrapped-strict");
    let patch = write_patch(&home, true, false);
    let output = run_ptc(&home, &mock.base_url(), &patch, "use a with statement");
    assert_eq!(
        output.status.code(),
        Some(0),
        "the strict violation feeds the model, the run completes: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    let log = session_log(&home);
    assert!(
        log.contains("code run failed (exception)"),
        "the strict violation classifies exception: {log}"
    );
}

/// The scenario: `inspect(...values)` is explicit output and the program's
/// completion value is discarded, so only inspected values reach the log.
#[test]
fn inspect_is_explicit_and_completion_is_discarded() {
    require_artifacts();
    let _gate = common::e2e_gate(&E2E_GATE);
    let code = "inspect('visible-output', { a: 1 }); 'hidden-completion-value'";
    let body = Box::leak(run_code_call_body(code, "Inspect explicit output").into_boxed_str());
    let final_body = Box::leak(final_text_body("inspect done").into_boxed_str());
    let mock = MockMessages::spawn_scripted(vec![body, final_body]);
    let home = TempHome::new("inspect");
    let patch = write_patch(&home, true, false);
    let output = run_ptc(&home, &mock.base_url(), &patch, "inspect please");
    dump_stderr(&output);
    assert_eq!(
        output.status.code(),
        Some(0),
        "the run exits zero: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    let log = session_log(&home);
    let result = log
        .lines()
        .filter_map(|line| serde_json::from_str::<serde_json::Value>(line).ok())
        .find(|event| event["type"] == "tool/result")
        .expect("the tool/result event lands");
    let content = result["data"]["message"]["content"].to_string();
    assert!(
        content.contains("visible-output { a: 1 }"),
        "inspect output reaches the result: {content}"
    );
    assert!(
        !content.contains("hidden-completion-value"),
        "the completion value is not displayed: {content}"
    );
}
