//! The lsp end-to-end probe (REQ-FR-LSP-5): the real `fr` binary over the
//! real cdylib artifacts, with the default lsp service/tool rows plus the
//! stdio provider mounted through a patch and a Python stdio fixture server
//! behind the `subprocess` face. The
//! scripted Messages SSE makes the model call the `lsp` tool; the rendered
//! result must carry the fixture's location through the real dispatch
//! chain.

mod common;
use std::net::TcpListener;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread::JoinHandle;
use std::time::Duration;

/// The artifacts this composition adds beyond the headless bundle.
const LSP_ARTIFACTS: &[&str] = &["fr-lsp", "fr-lsp-stdio", "fr-tool-lsp"];

/// The process-level gate: one real child at a time.
static E2E_GATE: std::sync::Mutex<()> = std::sync::Mutex::new(());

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

fn require_lsp_artifacts() {
    let dirs = artifact_dirs();
    let missing: Vec<&str> = LSP_ARTIFACTS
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
            std::env::temp_dir().join(format!("fr-lsp-e2e-{label}-{}", uuid::Uuid::new_v4()));
        let home = base.join("home");
        let workspace = base.join("workspace");
        std::fs::create_dir_all(&home).expect("temp home");
        std::fs::create_dir_all(workspace.join("src")).expect("temp workspace");
        std::fs::write(workspace.join("src/main.rs"), "fn main() {}\n").expect("source");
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

/// The scripted Messages SSE: turn 1 asks for the `lsp` tool, turn 2
/// answers the final text.
const TOOL_CALL_BODY: &str = ": ping

event: message_start
data: {\"type\":\"message_start\",\"message\":{\"usage\":{\"input_tokens\":5,\"output_tokens\":1}}}

event: content_block_start
data: {\"type\":\"content_block_start\",\"index\":0,\"content_block\":{\"type\":\"tool_use\",\"id\":\"toolu_1\",\"name\":\"lsp\",\"input\":{}}}

event: content_block_delta
data: {\"type\":\"content_block_delta\",\"index\":0,\"delta\":{\"type\":\"input_json_delta\",\"partial_json\":\"{\\\"operation\\\":\\\"goToDefinition\\\",\\\"file_path\\\":\\\"src/main.rs\\\",\\\"line\\\":1,\\\"character\\\":1}\"}}

event: content_block_stop
data: {\"type\":\"content_block_stop\",\"index\":0}

event: message_delta
data: {\"type\":\"message_delta\",\"delta\":{\"stop_reason\":\"tool_use\"},\"usage\":{\"output_tokens\":9}}

event: message_stop
data: {\"type\":\"message_stop\"}

";

const FINAL_BODY: &str = ": ping

event: message_start
data: {\"type\":\"message_start\",\"message\":{\"usage\":{\"input_tokens\":5,\"output_tokens\":1}}}

event: content_block_start
data: {\"type\":\"content_block_start\",\"index\":0,\"content_block\":{\"type\":\"text\",\"text\":\"\"}}

event: content_block_delta
data: {\"type\":\"content_block_delta\",\"index\":0,\"delta\":{\"type\":\"text_delta\",\"text\":\"lsp done\"}}

event: content_block_stop
data: {\"type\":\"content_block_stop\",\"index\":0}

event: message_delta
data: {\"type\":\"message_delta\",\"delta\":{\"stop_reason\":\"end_turn\"},\"usage\":{\"output_tokens\":2}}

event: message_stop
data: {\"type\":\"message_stop\"}

";

/// The scripted two-turn mock (the title probe errors).
struct MockMessages {
    stop: Arc<AtomicBool>,
    handle: Option<JoinHandle<()>>,
    port: u16,
}

impl MockMessages {
    fn spawn_scripted(bodies: Vec<&'static str>) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").expect("the mock binds");
        let port = listener.local_addr().expect("the mock addr").port();
        listener.set_nonblocking(true).expect("nonblocking");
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

/// The patch mounting the stdio provider over the headless bundle (the
/// service and tool ship in the default bundle).
fn write_patch(root: &TempRoot) -> PathBuf {
    let fixture = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../scripts/e2e/scripted-services.py")
        .canonicalize()
        .expect("the fixture script");
    let patch = root.home.join("lsp.patch.yml");
    let yaml = format!(
        r#"- insert:
    - id: lsp-stdio
      name: fr-lsp-stdio
      config:
        servers:
          rust:
            command: python3
            extension-to-language:
              .rs: rust
            args: ["{}", "lsp"]
"#,
        fixture.display()
    );
    std::fs::write(&patch, yaml).expect("patch written");
    patch
}

/// The real-assembly probe: the model calls `lsp`, the tool body reaches
/// the fixture server through the subprocess and fs faces, and the
/// rendered result carries the fixture location.
#[test]
fn lsp_query_over_the_real_assembly() {
    require_lsp_artifacts();
    let _gate = common::e2e_gate(&E2E_GATE);
    let mock = MockMessages::spawn_scripted(vec![TOOL_CALL_BODY, FINAL_BODY]);
    let root = TempRoot::new("query");
    let patch = write_patch(&root);
    let output = Command::new(env!("CARGO_BIN_EXE_fr"))
        .arg("--patch")
        .arg(&patch)
        .arg("--profile")
        .arg("headless")
        .arg("--json")
        .arg("find the definition")
        .env("FR_HOME", &root.home)
        .env("DEEPSEEK_API_KEY", "test-key")
        .env("DEEPSEEK_BASE_URL", mock.base_url())
        .current_dir(&root.workspace)
        .output()
        .expect("the fr binary runs");
    let stdout = String::from_utf8_lossy(&output.stdout);
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert_eq!(
        output.status.code(),
        Some(0),
        "the run exits zero; stdout={stdout} stderr={stderr}"
    );
    // The tool result frame carries the fixture location rendered
    // workspace-relative (`/fixture/answer.rs` is outside the workspace,
    // so the absolute path renders one-based).
    assert!(
        stdout.contains("/fixture/answer.rs:11:3"),
        "the rendered lsp result carries the fixture location: {stdout}\nstderr: {stderr}"
    );
    assert!(
        stdout.contains("lsp done"),
        "the final answer lands: {stdout}"
    );
    assert!(
        !stderr.contains("lsp-stdio:") && !stderr.contains("undefined_dependency"),
        "no wiring failure landed: {stderr}"
    );
}
