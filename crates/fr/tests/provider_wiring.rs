//! Integration tests for the 22h provider composition face: the default
//! headless bundle carries the two dormant provider rows in a stable
//! order, and the dump surface renders them from the real assembly.

use std::fs;
use std::io::{Read as _, Write as _};
use std::net::TcpListener;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Arc;
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread::JoinHandle;
use std::time::Duration;

/// One process-level e2e at a time (the real artifact boot is bounded).
static E2E_GATE: Mutex<()> = Mutex::new(());

/// One scripted provider exchange: the listener answers the first
/// connection with the static SSE body and records the request head.
struct MockProvider {
    stop: Arc<AtomicBool>,
    handle: Option<JoinHandle<()>>,
    port: u16,
    request: Arc<Mutex<Vec<u8>>>,
}

impl MockProvider {
    fn spawn(body: &'static str) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").expect("the mock binds");
        let port = listener.local_addr().expect("the mock addr").port();
        listener
            .set_nonblocking(true)
            .expect("the mock goes nonblocking");
        let stop = Arc::new(AtomicBool::new(false));
        let stop_thread = Arc::clone(&stop);
        let request = Arc::new(Mutex::new(Vec::new()));
        let request_thread = Arc::clone(&request);
        let handle = std::thread::spawn(move || {
            while !stop_thread.load(Ordering::Acquire) {
                if let Ok((mut stream, _)) = listener.accept() {
                    let mut buf = Vec::new();
                    let mut chunk = [0_u8; 8192];
                    while let Ok(read) = stream.read(&mut chunk) {
                        if read == 0 {
                            break;
                        }
                        buf.extend_from_slice(&chunk[..read]);
                        if let Some(head_end) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
                            let head =
                                String::from_utf8_lossy(&buf[..head_end]).to_ascii_lowercase();
                            let content_length = head
                                .split("\r\n")
                                .find_map(|line| line.strip_prefix("content-length:"))
                                .and_then(|value| value.trim().parse::<usize>().ok())
                                .unwrap_or(0);
                            if buf.len() >= head_end + 4 + content_length {
                                break;
                            }
                        }
                    }
                    request_thread
                        .lock()
                        .expect("request lock")
                        .extend_from_slice(&buf);
                    let response = format!(
                        "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nConnection: close\r\n\r\n{body}"
                    );
                    let _ = stream.write_all(response.as_bytes());
                    let _ = stream.shutdown(std::net::Shutdown::Both);
                    return;
                }
                std::thread::sleep(Duration::from_millis(10));
            }
        });
        Self {
            stop,
            handle: Some(handle),
            port,
            request,
        }
    }

    fn base_url(&self) -> String {
        format!("http://127.0.0.1:{}", self.port)
    }

    fn request(&self) -> String {
        String::from_utf8_lossy(&self.request.lock().expect("request lock")).into_owned()
    }
}

impl Drop for MockProvider {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Release);
        if let Some(handle) = self.handle.take() {
            handle.join().expect("the mock thread joins");
        }
    }
}

const OPENAI_SSE: &str = concat!(
    "data: {\"id\":\"c1\",\"choices\":[{\"delta\":{\"content\":\"mocked answer\"}}]}\n\n",
    "data: {\"id\":\"c1\",\"choices\":[{\"delta\":{},\"finish_reason\":\"stop\"}],",
    "\"usage\":{\"prompt_tokens\":5,\"completion_tokens\":4,\"total_tokens\":9}}\n\n",
    "data: [DONE]\n\n",
);

const DEEPSEEK_SSE: &str = concat!(
    "event: message_start\n",
    "data: {\"type\":\"message_start\",\"message\":{\"usage\":{\"input_tokens\":5,\"output_tokens\":1}}}\n\n",
    "event: content_block_start\n",
    "data: {\"type\":\"content_block_start\",\"index\":0,\"content_block\":{\"type\":\"text\",\"text\":\"\"}}\n\n",
    "event: content_block_delta\n",
    "data: {\"type\":\"content_block_delta\",\"index\":0,\"delta\":{\"type\":\"text_delta\",\"text\":\"mocked answer\"}}\n\n",
    "event: content_block_stop\n",
    "data: {\"type\":\"content_block_stop\",\"index\":0}\n\n",
    "event: message_delta\n",
    "data: {\"type\":\"message_delta\",\"delta\":{\"stop_reason\":\"end_turn\"},\"usage\":{\"output_tokens\":4}}\n\n",
    "event: message_stop\n",
    "data: {\"type\":\"message_stop\"}\n\n",
);

const ANTHROPIC_SSE: &str = concat!(
    "event: message_start\n",
    "data: {\"type\":\"message_start\",\"message\":{\"id\":\"msg_1\",\"model\":\"mock-model\",\"usage\":{\"input_tokens\":5,\"output_tokens\":1}}}\n\n",
    "event: content_block_start\n",
    "data: {\"type\":\"content_block_start\",\"index\":0,\"content_block\":{\"type\":\"text\",\"text\":\"\"}}\n\n",
    "event: content_block_delta\n",
    "data: {\"type\":\"content_block_delta\",\"index\":0,\"delta\":{\"type\":\"text_delta\",\"text\":\"mocked answer\"}}\n\n",
    "event: content_block_stop\n",
    "data: {\"type\":\"content_block_stop\",\"index\":0}\n\n",
    "event: message_delta\n",
    "data: {\"type\":\"message_delta\",\"delta\":{\"stop_reason\":\"end_turn\"},\"usage\":{\"output_tokens\":4}}\n\n",
    "event: message_stop\n",
    "data: {\"type\":\"message_stop\"}\n\n",
);

struct TempHome {
    dir: PathBuf,
}

impl TempHome {
    fn new(label: &str) -> Self {
        let dir = std::env::temp_dir().join(format!("fr-provider-{label}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap_or_else(|error| panic!("mkdir failed: {error}"));
        Self { dir }
    }

    fn path(&self) -> &Path {
        &self.dir
    }
}

impl Drop for TempHome {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.dir);
    }
}

fn dump_config(home: &TempHome) -> (i32, String, String) {
    let output = Command::new(env!("CARGO_BIN_EXE_fr"))
        .args(["dump-config", "--profile", "headless"])
        .env("FR_HOME", home.path())
        .output()
        .unwrap_or_else(|error| panic!("spawn failed: {error}"));
    (
        output
            .status
            .code()
            .unwrap_or_else(|| panic!("fr was killed by a signal")),
        String::from_utf8(output.stdout).expect("stdout is utf-8"),
        String::from_utf8(output.stderr).expect("stderr is utf-8"),
    )
}

fn write_home_patch(home: &TempHome, patch: &str) {
    fs::write(home.path().join("fr.patch.yml"), patch)
        .unwrap_or_else(|error| panic!("write patch failed: {error}"));
}

fn openai_patch(port: u16) -> String {
    format!(
        "- id: llm-primary\n  config:\n    provider: openai\n    model: mock-model\n- id: llm-openai\n  config:\n    providers:\n      openai:\n        api: openai-completions\n        base-url: http://127.0.0.1:{port}/v1\n        api-key-env: OPENAI_API_KEY\n        models:\n          - id: mock-model\n"
    )
}

fn anthropic_patch(port: u16) -> String {
    format!(
        "- id: llm-primary\n  config:\n    provider: anthropic\n    model: mock-model\n- id: llm-anthropic\n  config:\n    providers:\n      anthropic:\n        api: anthropic-messages\n        base-url: http://127.0.0.1:{port}\n        api-key-env: ANTHROPIC_API_KEY\n        models:\n          - id: mock-model\n"
    )
}

fn run_headless(home: &TempHome, key: &str) -> (i32, String, String) {
    let output = Command::new(env!("CARGO_BIN_EXE_fr"))
        .args(["headless", "say hi"])
        .env("FR_HOME", home.path())
        .env(key, "test-key")
        .output()
        .unwrap_or_else(|error| panic!("spawn failed: {error}"));
    (
        output
            .status
            .code()
            .unwrap_or_else(|| panic!("fr was killed by a signal")),
        String::from_utf8(output.stdout).expect("stdout is utf-8"),
        String::from_utf8(output.stderr).expect("stderr is utf-8"),
    )
}

#[test]
fn openai_route_serves_a_turn_through_the_real_assembly() {
    let _gate = E2E_GATE.lock().expect("the e2e gate");
    let mock = MockProvider::spawn(OPENAI_SSE);
    let home = TempHome::new("openai-e2e");
    write_home_patch(&home, &openai_patch(mock.port));
    let (status, stdout, stderr) = run_headless(&home, "OPENAI_API_KEY");
    assert_eq!(status, 0, "stderr: {stderr}");
    assert_eq!(stdout, "mocked answer\n", "stderr: {stderr}");
    let request = mock.request();
    assert!(
        request.starts_with("POST /v1/chat/completions"),
        "request head: {request}"
    );
}

#[test]
fn anthropic_route_serves_a_turn_through_the_real_assembly() {
    let _gate = E2E_GATE.lock().expect("the e2e gate");
    let mock = MockProvider::spawn(ANTHROPIC_SSE);
    let home = TempHome::new("anthropic-e2e");
    write_home_patch(&home, &anthropic_patch(mock.port));
    let (status, stdout, stderr) = run_headless(&home, "ANTHROPIC_API_KEY");
    assert_eq!(status, 0, "stderr: {stderr}");
    assert_eq!(stdout, "mocked answer\n", "stderr: {stderr}");
    let request = mock.request();
    assert!(
        request.starts_with("POST /v1/messages"),
        "request head: {request}"
    );
}

#[test]
fn skills_grant_breaks_the_declaration_cycle() {
    let _gate = E2E_GATE.lock().expect("the e2e gate");
    let mock = MockProvider::spawn(DEEPSEEK_SSE);
    let home = TempHome::new("skills-cycle");
    let output = Command::new(env!("CARGO_BIN_EXE_fr"))
        .args(["headless", "say hi"])
        .env("FR_HOME", home.path())
        .env("DEEPSEEK_API_KEY", "test-key")
        .env("DEEPSEEK_BASE_URL", mock.base_url())
        .output()
        .unwrap_or_else(|error| panic!("spawn failed: {error}"));
    assert_eq!(
        output.status.code(),
        Some(0),
        "stderr: {}",
        String::from_utf8_lossy(&output.stderr)
    );
}

#[test]
fn skill_catalog_reaches_the_first_request() {
    let _gate = E2E_GATE.lock().expect("the e2e gate");
    let mock = MockProvider::spawn(DEEPSEEK_SSE);
    let home = TempHome::new("skills-home");
    let workspace = TempHome::new("skills-workspace");
    let bundled = TempHome::new("skills-bundled");
    let skill_dir = bundled.path().join("demo");
    fs::create_dir_all(&skill_dir).unwrap_or_else(|error| panic!("mkdir failed: {error}"));
    fs::write(
        skill_dir.join("SKILL.md"),
        "---\nname: demo\ndescription: demo skill\n---\nDemo instructions.\n",
    )
    .unwrap_or_else(|error| panic!("skill write failed: {error}"));
    let output = Command::new(env!("CARGO_BIN_EXE_fr"))
        .args(["headless", "say hi"])
        .current_dir(workspace.path())
        .env("FR_HOME", home.path())
        .env("FR_BUNDLED_SKILL_DIR", bundled.path())
        .env("DEEPSEEK_API_KEY", "test-key")
        .env("DEEPSEEK_BASE_URL", mock.base_url())
        .output()
        .unwrap_or_else(|error| panic!("spawn failed: {error}"));
    assert_eq!(
        output.status.code(),
        Some(0),
        "stderr: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    let request = mock.request();
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        request.contains("available_skills"),
        "the skill catalog reaches the request: {request}\nstderr: {stderr}"
    );
    assert!(
        request.contains("demo"),
        "the skill name reaches the request: {request}\nstderr: {stderr}"
    );
}

#[test]
fn default_bundle_carries_three_provider_rows() {
    let home = TempHome::new("rows");
    let (status, stdout, stderr) = dump_config(&home);
    assert_eq!(status, 0, "stderr: {stderr}");
    for id in ["id: llm-primary", "id: llm-openai", "id: llm-anthropic"] {
        assert!(stdout.contains(id), "missing {id} in:\n{stdout}");
    }
    assert!(
        stdout.contains("name: fr-llm-openai"),
        "missing openai artifact row:\n{stdout}"
    );
    assert!(
        stdout.contains("name: fr-llm-anthropic"),
        "missing anthropic artifact row:\n{stdout}"
    );
}

#[test]
fn dump_config_renders_the_three_provider_rows() {
    let home = TempHome::new("order");
    let (status, stdout, stderr) = dump_config(&home);
    assert_eq!(status, 0, "stderr: {stderr}");
    let primary = stdout.find("id: llm-primary").expect("primary row");
    let openai = stdout.find("id: llm-openai").expect("openai row");
    let anthropic = stdout.find("id: llm-anthropic").expect("anthropic row");
    assert!(
        primary < openai && openai < anthropic,
        "row order:\n{stdout}"
    );
    assert!(
        stdout.matches("providers: {}").count() >= 2,
        "both dormant rows carry an empty providers object:\n{stdout}"
    );
}
