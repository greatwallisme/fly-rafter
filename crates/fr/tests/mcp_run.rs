// Rust guideline compliant 2026-11-07
//! Phase 20 e2e: the two-crate MCP split over a real headless boot.
//!
//! `mcp_hub_row_resolves_in_headless_assembly` pins the D1=1A bundle
//! row (the `fr-mcp-resources` hub loads from the constant row and, with
//! no MCP server configured, the three resource tools and the
//! `mcp-resource-servers` section stay silently absent).
//!
//! `mcp_stdio_tool_round_trips` inserts one stdio MCP server row through
//! a user patch, runs one model turn whose scripted tool call names the
//! `mcp__` public name, and pins the durable log plus the child's
//! scrubbed-plus-configured environment.

use std::io::{Read as _, Write as _};
use std::net::TcpListener;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread::JoinHandle;
use std::time::Duration;

/// The artifacts this file's boots resolve (the 18a list plus the Phase
/// 20 pair; `fr-ptc` joined the manifest with Phase 21).
const REQUIRED_ARTIFACTS: &[&str] = &[
    "fr-net",
    "fr-mcp-resources",
    "fr-mcp",
    "fr-attachment",
    "fr-storage",
    "fr-llm",
    "fr-token-meter",
    "fr-guard-timeout",
    "fr-guard-repeat-reminder",
    "fr-session",
    "fr-session-projection-cache",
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

static E2E_GATE: std::sync::Mutex<()> = std::sync::Mutex::new(());

/// The fake stdio MCP server (JSON-RPC 2.0 newline frames, the MCP
/// transport contract): it echoes the negotiated protocol version,
/// lists one `echo` tool, answers `tools/call` with one text block, and
/// records its environment at initialize time (the scrubbed-plus-config
/// child environment assertion).
const FAKE_SERVER_PY: &str = r#"
import json
import os
import sys

out_path = sys.argv[1]


def reply(ident, result):
    sys.stdout.write(json.dumps({"jsonrpc": "2.0", "id": ident, "result": result}) + "\n")
    sys.stdout.flush()


for line in sys.stdin:
    line = line.strip()
    if not line:
        continue
    frame = json.loads(line)
    method = frame.get("method")
    if method == "initialize":
        with open(out_path, "w", encoding="utf-8") as handle:
            json.dump(dict(os.environ), handle)
        reply(
            frame.get("id"),
            {
                "protocolVersion": frame["params"]["protocolVersion"],
                "capabilities": {"tools": {"listChanged": False}},
                "serverInfo": {"name": "fake-demo", "version": "0.1.0"},
                "instructions": "Fake MCP server instructions.",
            },
        )
    elif method == "notifications/initialized":
        continue
    elif method == "tools/list":
        reply(
            frame.get("id"),
            {
                "tools": [
                    {
                        "name": "echo",
                        "description": "Echo the text back.",
                        "inputSchema": {
                            "type": "object",
                            "properties": {"text": {"type": "string"}},
                            "required": ["text"],
                        },
                    }
                ]
            },
        )
    elif method == "tools/call":
        reply(
            frame.get("id"),
            {"content": [{"type": "text", "text": "mcp mocked answer"}]},
        )
"#;

/// The first exchange: one `mcp__demo__echo` tool call (the deepseek SSE
/// `tool_use` shape, an empty `input` block plus `input_json_delta`).
const TOOL_CALL_BODY: &str = ": ping

event: message_start
data: {\"type\":\"message_start\",\"message\":{\"usage\":{\"input_tokens\":5,\"output_tokens\":1}}}

event: content_block_start
data: {\"type\":\"content_block_start\",\"index\":0,\"content_block\":{\"type\":\"tool_use\",\"id\":\"call_mcp_1\",\"name\":\"mcp__demo__echo\",\"input\":{}}}

event: content_block_delta
data: {\"type\":\"content_block_delta\",\"index\":0,\"delta\":{\"type\":\"input_json_delta\",\"partial_json\":\"{\\\"text\\\": \\\"hello\\\"}\"}}

event: content_block_stop
data: {\"type\":\"content_block_stop\",\"index\":0}

event: message_delta
data: {\"type\":\"message_delta\",\"delta\":{\"stop_reason\":\"tool_use\"},\"usage\":{\"output_tokens\":10}}

event: message_stop
data: {\"type\":\"message_stop\"}

";

/// The post-tool continuation and settlement-turn answer.
const FINAL_BODY: &str = ": ping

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
data: {\"type\":\"content_block_delta\",\"index\":1,\"delta\":{\"type\":\"text_delta\",\"text\":\"mcp done\"}}

event: content_block_stop
data: {\"type\":\"content_block_stop\",\"index\":1}

event: message_delta
data: {\"type\":\"message_delta\",\"delta\":{\"stop_reason\":\"end_turn\"},\"usage\":{\"output_tokens\":9}}

event: message_stop
data: {\"type\":\"message_stop\"}

";

/// One plain answer exchange (no tool call) for the hub-row boot.
const ANSWER_BODY: &str = ": ping

event: message_start
data: {\"type\":\"message_start\",\"message\":{\"usage\":{\"input_tokens\":5,\"output_tokens\":1}}}

event: content_block_start
data: {\"type\":\"content_block_start\",\"index\":0,\"content_block\":{\"type\":\"text\",\"text\":\"\"}}

event: content_block_delta
data: {\"type\":\"content_block_delta\",\"index\":0,\"delta\":{\"type\":\"text_delta\",\"text\":\"mocked answer\"}}

event: content_block_stop
data: {\"type\":\"content_block_stop\",\"index\":0}

event: message_delta
data: {\"type\":\"message_delta\",\"delta\":{\"stop_reason\":\"end_turn\"},\"usage\":{\"output_tokens\":3}}

event: message_stop
data: {\"type\":\"message_stop\"}

";

/// A throwaway home dir for one boot (removed on drop; the child
/// process receives it as `FR_HOME`).
struct TempHome(PathBuf);

impl TempHome {
    fn new(label: &str) -> Self {
        let dir = std::env::temp_dir().join(format!("fr-20mcp-{label}-{}", uuid::Uuid::new_v4()));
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

/// One scripted Messages SSE exchange: connection N receives
/// `bodies[N]` (past the script the last body repeats).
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
                    let mut buf = [0_u8; 16 * 1024];
                    let _ = stream.read(&mut buf);
                    // The auxiliary title request errors: its record stays
                    // logged, the provider work cancels, and no scripted
                    // body is consumed (the default assembly carries the
                    // title face on every session).
                    let request = String::from_utf8_lossy(&buf).into_owned();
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
                    served += 1;
                    let response = format!(
                        "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nConnection: close\r\n\r\n{body}"
                    );
                    let _ = stream.write_all(response.as_bytes());
                    let _ = stream.shutdown(std::net::Shutdown::Both);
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
            let () = handle.join().unwrap_or(());
        }
    }
}

/// The artifact dirs the loader searches (next to the binary and
/// alongside the test executable's deps).
fn artifact_dirs() -> Vec<PathBuf> {
    let mut dirs = Vec::new();
    if let Some(paths) = std::env::var_os("FR_PLUGIN_PATH") {
        dirs.extend(std::env::split_paths(&paths));
    }
    if let Ok(exe) = std::env::current_exe()
        && let Some(dir) = exe.parent()
    {
        dirs.push(dir.to_path_buf());
        if let Some(debug) = dir.parent() {
            dirs.push(debug.to_path_buf());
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
        "missing cdylib artifacts {missing:?}; run `cargo build --workspace` first (the \
         integration gates consume real artifacts, cargo test alone builds none)"
    );
}

fn boot_command(home: &TempHome, base_url: &str) -> Command {
    let mut command = Command::new(env!("CARGO_BIN_EXE_fr"));
    command
        .arg("headless")
        .env("FR_HOME", home.path())
        .env("DEEPSEEK_API_KEY", "test-key")
        .env("DEEPSEEK_BASE_URL", base_url);
    command
}

/// Finds the session log of an isolated home and returns the decoded
/// event text (exactly one log per e2e home; the v4 generation
/// compresses with zstd).
fn find_session_log(home: &TempHome) -> String {
    fn walk(dir: &std::path::Path, found: &mut Vec<std::path::PathBuf>) {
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
    walk(home.path(), &mut found);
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

/// The hub row resolves at boot and stays silent without servers.
#[test]
fn mcp_hub_row_resolves_in_headless_assembly() {
    require_artifacts();
    let _gate = E2E_GATE.lock().expect("the e2e gate");
    let mock = MockMessages::spawn_scripted(vec![ANSWER_BODY]);
    let home = TempHome::new("hub-row");
    let output = boot_command(&home, &mock.base_url())
        .arg("say hi")
        .output()
        .expect("the fr binary runs");
    assert_eq!(output.status.code(), Some(0), "the hub row boots");
    let log = find_session_log(&home);
    assert!(
        !log.contains("mcp__"),
        "no MCP tools without servers: {log}"
    );
    assert!(
        !log.contains("mcp-resource"),
        "no resource routing without servers: {log}"
    );
}

/// One patched-in stdio server round-trips a tool call end to end.
#[test]
fn mcp_stdio_tool_round_trips() {
    require_artifacts();
    let _gate = E2E_GATE.lock().expect("the e2e gate");
    let home = TempHome::new("stdio-round-trip");
    let server_py = home.path().join("fake_mcp_server.py");
    std::fs::write(&server_py, FAKE_SERVER_PY).expect("the fake server writes");
    let env_out = home.path().join("child-env.json");

    let patch = home.path().join("mcp.patch.yml");
    let patch_text = format!(
        "- insert:\n    - id: mcp-demo\n      name: fr-mcp\n      config:\n        \
         transport: stdio\n        server-name: demo\n        command: python3\n        \
         args:\n          - {}\n          - {}\n        env:\n          MCP_MARKER: present\n",
        server_py.display(),
        env_out.display()
    );
    std::fs::write(&patch, patch_text).expect("the patch writes");

    let mock = MockMessages::spawn_scripted(vec![TOOL_CALL_BODY, FINAL_BODY]);
    let output = Command::new(env!("CARGO_BIN_EXE_fr"))
        .arg("--patch")
        .arg(&patch)
        .arg("--profile")
        .arg("headless")
        .arg("--json")
        .arg("say hi")
        .env("FR_HOME", home.path())
        .env("DEEPSEEK_API_KEY", "test-key")
        .env("DEEPSEEK_BASE_URL", mock.base_url())
        .env("FR_E2E_SCRUB", "must-not-reach-the-child")
        .output()
        .expect("the fr binary runs");
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert_eq!(
        output.status.code(),
        Some(0),
        "the run exits zero: {stderr}"
    );

    // The durable log carries the public-name call and its result.
    let log = find_session_log(&home);
    assert!(log.contains("\"type\":\"tool/call\""), "call frame: {log}");
    assert!(
        log.contains("\"type\":\"tool/result\""),
        "result frame: {log}"
    );
    assert!(
        log.contains("mcp__demo__echo"),
        "the mcp__ public name is recorded: {log}"
    );
    // The result settles without an error arm, and the per-server
    // render route projects the MCP result text into the recorded
    // model-visible content.
    let result_line = log
        .lines()
        .find(|line| line.contains("\"type\":\"tool/result\""))
        .expect("the tool result frame");
    assert!(
        !result_line.contains("\"isError\":true"),
        "the MCP tool settles clean: {result_line}"
    );
    assert!(
        result_line.contains("mcp mocked answer"),
        "the render route projects the MCP text into the result: {result_line}"
    );

    // The child environment: the configured env rides, the FR_-prefixed
    // ambient variable was scrubbed (dsh buildChildEnv semantics).
    let child_env: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(&env_out).expect("the child env record"))
            .expect("the child env decodes");
    assert_eq!(
        child_env["MCP_MARKER"].as_str(),
        Some("present"),
        "the config env reaches the child: {child_env}"
    );
    assert!(
        child_env["FR_E2E_SCRUB"].is_null(),
        "the FR_-prefixed ambient var is scrubbed: {child_env}"
    );
}
