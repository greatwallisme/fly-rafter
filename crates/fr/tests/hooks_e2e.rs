//! Real-assembly probes for the Hooks bridge domain (PRD 19.2 entry 134):
//! the real `fr` binary over the real cdylib artifacts, with the hook
//! bridge rows mounted through a patch and real shell hook scripts.

mod common;

use std::net::TcpListener;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::Duration;

/// The artifacts this composition adds beyond the headless bundle.
const HOOK_ARTIFACTS: &[&str] = &["fr-hooks-claude-code", "fr-hooks-codex"];

/// The process-level gate: one real child at a time.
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

fn require_hook_artifacts() {
    let dirs = artifact_dirs();
    let missing: Vec<&str> = HOOK_ARTIFACTS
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

/// One throwaway home + workspace, removed on drop.
struct TempRoot {
    home: PathBuf,
    workspace: PathBuf,
}

impl TempRoot {
    fn new(label: &str) -> Self {
        let base =
            std::env::temp_dir().join(format!("fr-hooks-e2e-{label}-{}", uuid::Uuid::new_v4()));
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

fn write_script(root: &TempRoot, name: &str, body: &str) -> PathBuf {
    let path = root.home.join(name);
    std::fs::write(&path, body).expect("script written");
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755))
            .expect("script executable");
    }
    path
}

fn quote_path(path: &Path) -> String {
    serde_json::to_string(&path.to_string_lossy()).expect("path json")
}

/// Writes a patch mounting one hook bridge row with the given config path.
fn write_patch(root: &TempRoot, label: &str, plugin: &str, config_path: &Path) -> PathBuf {
    let patch = root.home.join(format!("{label}.patch.yml"));
    let yaml = format!(
        "- insert:\n    - id: hooks-bridge\n      name: {plugin}\n      config:\n        config-path: {}\n",
        quote_path(config_path)
    );
    std::fs::write(&patch, yaml).expect("patch written");
    patch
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

/// The scripted mock (the title probe errors); captures conversation bodies.
struct MockMessages {
    stop: Arc<AtomicBool>,
    handle: Option<JoinHandle<()>>,
    port: u16,
    requests: Arc<Mutex<Vec<String>>>,
}

impl MockMessages {
    fn spawn_scripted(bodies: Vec<String>) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").expect("the mock binds");
        let port = listener.local_addr().expect("the mock addr").port();
        listener.set_nonblocking(true).expect("nonblocking");
        let stop = Arc::new(AtomicBool::new(false));
        let stop_thread = Arc::clone(&stop);
        let requests = Arc::new(Mutex::new(Vec::new()));
        let capture = Arc::clone(&requests);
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
                        .push(request);
                    let body = &bodies[served.min(bodies.len() - 1)];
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

/// Reads the single session log of one home as decoded JSON events.
fn session_events(home: &Path) -> Vec<serde_json::Value> {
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
    assert_eq!(found.len(), 1, "one session log per e2e home: {found:?}");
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

fn run_headless(
    root: &TempRoot,
    patch: &Path,
    mock: &MockMessages,
    prompt: &str,
) -> std::process::Output {
    Command::new(env!("CARGO_BIN_EXE_fr"))
        .arg("--patch")
        .arg(patch)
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

fn assert_clean_run(output: &std::process::Output) {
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
            && !stderr.contains("hook failed"),
        "no wiring or hook failure landed: {stderr}"
    );
}

/// Claude Code `SessionStart` context reaches the first request and a
/// `PreToolUse` deny blocks the real tool call while leaving hook events in
/// the durable session log.
#[test]
fn claude_code_start_context_and_pre_tool_use_deny_over_the_real_assembly() {
    require_hook_artifacts();
    let _gate = common::e2e_gate(&E2E_GATE);
    let root = TempRoot::new("claude-deny");
    let start_script = write_script(
        &root,
        "session_start.sh",
        "#!/usr/bin/env bash\nprintf '%s' '{\"hookSpecificOutput\":{\"hookEventName\":\"SessionStart\",\"additionalContext\":\"project uses tabs\"}}'\n",
    );
    let deny_script = write_script(
        &root,
        "pre_tool.sh",
        "#!/usr/bin/env bash\nprintf 'no bash\\n' >&2\nexit 2\n",
    );
    let post_script = write_script(
        &root,
        "post_tool.sh",
        "#!/usr/bin/env bash\nprintf '%s' '{\"hookSpecificOutput\":{\"hookEventName\":\"PostToolUse\",\"additionalContext\":\"post hook note\"}}'\n",
    );
    let hooks_json = root.home.join("hooks.json");
    let config = serde_json::json!({
        "hooks": {
            "SessionStart": [{
                "matcher": "startup",
                "hooks": [{ "type": "command", "command": quote_path(&start_script) }]
            }],
            "PreToolUse": [{
                "matcher": "bash",
                "hooks": [{ "type": "command", "command": quote_path(&deny_script) }]
            }],
            "PostToolUse": [{
                "matcher": "bash",
                "hooks": [{ "type": "command", "command": quote_path(&post_script) }]
            }]
        }
    });
    std::fs::write(&hooks_json, config.to_string()).expect("hooks config written");
    let patch = write_patch(&root, "claude", "fr-hooks-claude-code", &hooks_json);
    let marker = root.workspace.join("tool-ran");
    let mock = MockMessages::spawn_scripted(vec![
        tool_call_body(
            "bash",
            &serde_json::json!({ "command": format!("touch {}", marker.display()) }),
            "toolu_1",
        ),
        final_body("done after deny"),
    ]);
    let output = run_headless(&root, &patch, &mock, "hello hooks");
    assert_clean_run(&output);
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(
        stdout.contains("done after deny"),
        "final answer lands: {stdout}"
    );
    assert!(
        stdout.contains("no bash"),
        "denial reason reaches the model: {stdout}"
    );
    assert!(!marker.exists(), "the denied bash call never executed");
    let requests = mock.requests();
    assert_eq!(requests.len(), 2, "two model requests: {requests:?}");
    assert!(
        requests[0].contains("project uses tabs"),
        "SessionStart context is in the first request: {}",
        requests[0]
    );
    assert!(
        requests[1].contains("post hook note"),
        "PostToolUse additionalContext reaches the next request: {}",
        requests[1]
    );
    let events = session_events(&root.home);
    let user_kinds: Vec<String> = events
        .iter()
        .filter(|event| event["type"] == "user/message")
        .filter_map(|event| event["data"]["source"]["kind"].as_str().map(str::to_owned))
        .collect();
    assert_eq!(
        user_kinds.first().map(String::as_str),
        Some("hooks-claude-code"),
        "SessionStart context precedes the prompt: {user_kinds:?}"
    );
    let invoked = events
        .iter()
        .find(|event| event["type"] == "hook/invoked" && event["data"]["point"] == "PreToolUse")
        .expect("a PreToolUse hook/invoked event landed");
    assert_eq!(invoked["data"]["point"], "PreToolUse");
    assert_eq!(invoked["data"]["dialect"], "claude-code");
    assert_eq!(invoked["data"]["matcher"], "bash");
    assert_eq!(invoked["data"]["turn"], 1);
    let result = events
        .iter()
        .find(|event| event["type"] == "hook/result" && event["data"]["point"] == "PreToolUse")
        .expect("a PreToolUse hook/result event landed");
    assert_eq!(result["data"]["decision"], "block");
    assert_eq!(result["data"]["exitCode"], 2);
    assert_eq!(result["data"]["stderrSummary"], "no bash");
    assert_eq!(
        result["data"]["handlerId"], invoked["data"]["handlerId"],
        "invoked/result pair by handlerId"
    );
}

/// Claude Code `UserPromptSubmit` exit 2 rejects the turn before any model
/// call and records the hook pair in the durable log.
#[test]
fn claude_code_user_prompt_submit_blocks_before_the_model_call() {
    require_hook_artifacts();
    let _gate = common::e2e_gate(&E2E_GATE);
    let root = TempRoot::new("claude-block");
    let block_script = write_script(
        &root,
        "block_prompt.sh",
        "#!/usr/bin/env bash\nprintf 'blocked prompt\\n' >&2\nexit 2\n",
    );
    let hooks_json = root.home.join("hooks.json");
    let config = serde_json::json!({
        "hooks": {
            "UserPromptSubmit": [{
                "hooks": [{ "type": "command", "command": quote_path(&block_script) }]
            }]
        }
    });
    std::fs::write(&hooks_json, config.to_string()).expect("hooks config written");
    let patch = write_patch(&root, "claude-block", "fr-hooks-claude-code", &hooks_json);
    let mock = MockMessages::spawn_scripted(vec![final_body("must not be called")]);
    let output = run_headless(&root, &patch, &mock, "blocked task");
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert_eq!(
        output.status.code(),
        Some(1),
        "a blocked turn exits non-zero; stderr={stderr}"
    );
    assert!(
        !stderr.contains("activation refused")
            && !stderr.contains("undefined_dependency")
            && !stderr.contains("hook failed"),
        "no wiring or hook failure landed: {stderr}"
    );
    let events = session_events(&root.home);
    assert!(
        mock.requests().is_empty(),
        "a blocked turn spends no model call: {:?}; events={events:?}",
        mock.requests()
    );
    let types: Vec<String> = events
        .iter()
        .filter_map(|event| event["type"].as_str().map(str::to_owned))
        .collect();
    let start = types
        .iter()
        .position(|kind| kind == "turn/start")
        .expect("turn/start");
    let invoked = types
        .iter()
        .position(|kind| kind == "hook/invoked")
        .expect("hook/invoked");
    let result = types
        .iter()
        .position(|kind| kind == "hook/result")
        .expect("hook/result");
    let end = types
        .iter()
        .position(|kind| kind == "turn/end")
        .expect("turn/end");
    assert!(
        start < invoked && invoked < result && result < end,
        "event order is turn/start, invoked, result, turn/end: {types:?}"
    );
    let invoked_event = &events[invoked];
    assert_eq!(invoked_event["data"]["point"], "UserPromptSubmit");
    assert_eq!(invoked_event["data"]["dialect"], "claude-code");
    assert!(
        invoked_event["data"].get("matcher").is_none(),
        "UserPromptSubmit carries no matcher: {invoked_event}"
    );
    let result_event = &events[result];
    assert_eq!(result_event["data"]["decision"], "block");
    assert_eq!(result_event["data"]["exitCode"], 2);
    let end_event = &events[end];
    assert_eq!(end_event["data"]["reason"]["kind"], "blocked");
}

/// Codex `SessionStart` plain stdout becomes context, and a blocking `Stop`
/// hook steers the loop into another model step before ending.
#[test]
fn codex_start_plain_context_and_stop_continue_over_the_real_assembly() {
    require_hook_artifacts();
    let _gate = common::e2e_gate(&E2E_GATE);
    let root = TempRoot::new("codex-stop");
    let start_script = write_script(
        &root,
        "codex_start.sh",
        "#!/usr/bin/env bash\nprintf 'session preamble'\n",
    );
    let marker = root.home.join("stop-ran");
    let stop_script = write_script(
        &root,
        "codex_stop.sh",
        &format!(
            "#!/usr/bin/env bash\nif [ ! -f {marker} ]; then touch {marker}; printf 'keep going\\n' >&2; exit 2; fi\nexit 0\n",
            marker = marker.display()
        ),
    );
    let hooks_json = root.home.join("hooks.json");
    let config = serde_json::json!({
        "hooks": {
            "SessionStart": [{
                "hooks": [{ "type": "command", "command": quote_path(&start_script) }]
            }],
            "Stop": [{
                "hooks": [{ "type": "command", "command": quote_path(&stop_script) }]
            }]
        }
    });
    std::fs::write(&hooks_json, config.to_string()).expect("hooks config written");
    let patch = write_patch(&root, "codex", "fr-hooks-codex", &hooks_json);
    let mock = MockMessages::spawn_scripted(vec![
        final_body("first answer"),
        final_body("second answer"),
    ]);
    let output = run_headless(&root, &patch, &mock, "hello codex");
    assert_clean_run(&output);
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(
        stdout.contains("second answer"),
        "the continued turn lands: {stdout}"
    );
    let requests = mock.requests();
    assert_eq!(
        requests.len(),
        2,
        "the Stop hook forced a second request: {requests:?}"
    );
    assert!(
        requests[0].contains("session preamble"),
        "SessionStart plain stdout is context: {}",
        requests[0]
    );
    assert!(
        requests[1].contains("keep going"),
        "the Stop reason steers the next step: {}",
        requests[1]
    );
    let events = session_events(&root.home);
    let codex_users: Vec<&serde_json::Value> = events
        .iter()
        .filter(|event| {
            event["type"] == "user/message" && event["data"]["source"]["kind"] == "hooks-codex"
        })
        .collect();
    assert_eq!(
        codex_users.len(),
        2,
        "start context plus stop steer: {codex_users:?}"
    );
    let invoked: Vec<&serde_json::Value> = events
        .iter()
        .filter(|event| event["type"] == "hook/invoked" && event["data"]["point"] == "Stop")
        .collect();
    assert_eq!(invoked.len(), 2, "two Stop hook invocations");
    assert_eq!(invoked[0]["data"]["dialect"], "codex");
    assert_eq!(invoked[1]["data"]["dialect"], "codex");
    let results: Vec<&serde_json::Value> = events
        .iter()
        .filter(|event| event["type"] == "hook/result" && event["data"]["point"] == "Stop")
        .collect();
    assert_eq!(results[0]["data"]["decision"], "block");
    assert_eq!(results[1]["data"]["decision"], "pass");
}
