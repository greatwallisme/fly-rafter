//! The `create_worktree` end-to-end probe (PRD 19.2 entry 134): the real
//! `fr` binary over the real cdylib artifacts, with the two worktree rows
//! mounted through a patch. The scripted model calls `create_worktree`,
//! then a relative `read` of `.git` to confirm the session entered the new
//! checkout.

mod common;
use std::net::TcpListener;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread::JoinHandle;
use std::time::Duration;

/// The artifacts this composition adds beyond the headless bundle.
const WORKTREE_ARTIFACTS: &[&str] = &["fr-worktree", "fr-tool-worktree"];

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

fn require_worktree_artifacts() {
    let dirs = artifact_dirs();
    let missing: Vec<&str> = WORKTREE_ARTIFACTS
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

/// One throwaway home + git repository workspace, removed on drop.
struct TempRoot {
    home: PathBuf,
    workspace: PathBuf,
}

impl TempRoot {
    fn new(label: &str) -> Self {
        let base =
            std::env::temp_dir().join(format!("fr-worktree-e2e-{label}-{}", uuid::Uuid::new_v4()));
        let home = base.join("home");
        let workspace = base.join("workspace");
        std::fs::create_dir_all(&home).expect("temp home");
        std::fs::create_dir_all(&workspace).expect("temp workspace");
        run_git(&workspace, &["init", "-b", "main"]);
        run_git(&workspace, &["config", "user.name", "Worktree Fixture"]);
        run_git(
            &workspace,
            &["config", "user.email", "worktree@example.invalid"],
        );
        run_git(&workspace, &["config", "core.autocrlf", "false"]);
        run_git(&workspace, &["config", "commit.gpgSign", "false"]);
        std::fs::write(workspace.join("tracked.txt"), "initial\n").expect("tracked file");
        run_git(&workspace, &["add", "tracked.txt"]);
        run_git(&workspace, &["commit", "-m", "initial"]);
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

fn run_git(cwd: &Path, args: &[&str]) -> String {
    let output = Command::new("git")
        .args(args)
        .current_dir(cwd)
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("GIT_CONFIG_GLOBAL", "")
        .output()
        .expect("git runs");
    assert!(
        output.status.success(),
        "git {args:?} failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8_lossy(&output.stdout).trim().to_owned()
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

/// The scripted mock (the title probe errors).
struct MockMessages {
    stop: Arc<AtomicBool>,
    handle: Option<JoinHandle<()>>,
    port: u16,
}

impl MockMessages {
    fn spawn_scripted(bodies: Vec<String>) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").expect("the mock binds");
        let port = listener.local_addr().expect("the mock addr").port();
        listener.set_nonblocking(true).expect("nonblocking");
        let stop = Arc::new(AtomicBool::new(false));
        let stop_thread = Arc::clone(&stop);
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

/// The patch mounting the two worktree rows over the headless bundle.
fn write_patch(root: &TempRoot) -> PathBuf {
    let patch = root.home.join("worktree.patch.yml");
    let yaml = "- insert:\n    - id: worktree-service\n      name: fr-worktree\n    - id: worktree-tool\n      name: fr-tool-worktree\n";
    std::fs::write(&patch, yaml).expect("patch written");
    patch
}

/// The real-assembly probe: `enter_worktree` creates the branch and
/// checkout (no existing worktree of that name), enters it, a relative
/// `read` of `.git` confirms the session cwd changed, and `exit_worktree`
/// returns to the source checkout.
#[test]
#[expect(
    clippy::too_many_lines,
    reason = "the end-to-end probe asserts the filesystem, git, and JSON wire facts in one process run"
)]
fn create_worktree_over_the_real_assembly() {
    require_worktree_artifacts();
    let _gate = common::e2e_gate(&E2E_GATE);
    let mock = MockMessages::spawn_scripted(vec![
        tool_call_body(
            "enter_worktree",
            &serde_json::json!({ "name": "topic" }),
            "toolu_1",
        ),
        tool_call_body(
            "read",
            &serde_json::json!({ "file_path": ".git" }),
            "toolu_2",
        ),
        tool_call_body("exit_worktree", &serde_json::json!({}), "toolu_3"),
        final_body("worktree done"),
    ]);
    let root = TempRoot::new("create");
    let patch = write_patch(&root);
    let output = Command::new(env!("CARGO_BIN_EXE_fr"))
        .arg("--patch")
        .arg(&patch)
        .arg("--profile")
        .arg("headless")
        .arg("--json")
        .arg("create a worktree")
        .env("FR_HOME", &root.home)
        .env("FR_PERMISSION_MODE", "danger-full-access")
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
    let checkout = root.workspace.join(".agents/worktrees/topic");
    assert!(
        checkout.is_dir(),
        "the checkout exists at {}; stdout={stdout} stderr={stderr}",
        checkout.display()
    );
    assert_eq!(
        std::fs::read_to_string(checkout.join("tracked.txt")).expect("tracked file"),
        "initial\n"
    );
    assert_eq!(
        std::fs::read_to_string(root.workspace.join(".agents/worktrees/.gitignore"))
            .expect("pool gitignore"),
        "*\n"
    );
    assert_eq!(
        run_git(&checkout, &["symbolic-ref", "--short", "HEAD"]),
        "topic"
    );
    assert!(
        run_git(&root.workspace, &["branch", "--list", "topic"]).ends_with("topic"),
        "the topic branch exists in the source repository"
    );
    let mut created: Option<serde_json::Value> = None;
    let mut entered: Option<String> = None;
    let mut exited: Option<serde_json::Value> = None;
    for line in stdout.lines() {
        let Ok(frame) = serde_json::from_str::<serde_json::Value>(line) else {
            continue;
        };
        if frame.get("type").and_then(serde_json::Value::as_str) != Some("tool_result") {
            continue;
        }
        let result = frame
            .get("result")
            .and_then(serde_json::Value::as_str)
            .unwrap_or_default();
        match frame.get("callId").and_then(serde_json::Value::as_str) {
            Some("toolu_1") => {
                created = serde_json::from_str(result).ok();
            }
            Some("toolu_2") => entered = Some(result.to_owned()),
            Some("toolu_3") => exited = serde_json::from_str(result).ok(),
            _ => {}
        }
    }
    let created = created.expect("the enter_worktree tool result JSON");
    assert_eq!(created["created"], serde_json::json!(true));
    assert_eq!(
        created["path"],
        serde_json::json!(checkout.display().to_string())
    );
    assert_eq!(created["branch"], serde_json::json!("topic"));
    assert_eq!(
        created["repositoryRoot"],
        serde_json::json!(root.workspace.display().to_string())
    );
    assert!(
        created["baseCommit"]
            .as_str()
            .is_some_and(|commit| commit.len() == 40),
        "baseCommit is the resolved object name: {created}"
    );
    let entered = entered.expect("the read tool result");
    assert!(
        entered.contains("gitdir:"),
        "the relative .git read confirms the session entered the checkout: {entered}"
    );
    let exited = exited.expect("the exit_worktree tool result JSON");
    assert_eq!(
        exited["repositoryRoot"],
        serde_json::json!(root.workspace.display().to_string())
    );
    assert_eq!(exited["branch"], serde_json::json!("topic"));
    assert!(
        stdout.contains("worktree done"),
        "the final answer lands: {stdout}"
    );
    assert!(
        !stderr.contains("fr-worktree:") && !stderr.contains("undefined_dependency"),
        "no wiring failure landed: {stderr}"
    );
}

/// The refusal path over the real assembly: an existing branch name fails
/// with the dsh message through the service error channel.
#[test]
fn create_worktree_refuses_an_existing_branch_over_the_real_assembly() {
    require_worktree_artifacts();
    let _gate = common::e2e_gate(&E2E_GATE);
    let mock = MockMessages::spawn_scripted(vec![
        tool_call_body(
            "enter_worktree",
            &serde_json::json!({ "name": "topic" }),
            "toolu_1",
        ),
        tool_call_body(
            "enter_worktree",
            &serde_json::json!({ "name": "topic", "from": "HEAD" }),
            "toolu_2",
        ),
        final_body("refusal observed"),
    ]);
    let root = TempRoot::new("refuse");
    let patch = write_patch(&root);
    let output = Command::new(env!("CARGO_BIN_EXE_fr"))
        .arg("--patch")
        .arg(&patch)
        .arg("--profile")
        .arg("headless")
        .arg("--json")
        .arg("create a worktree twice")
        .env("FR_HOME", &root.home)
        .env("FR_PERMISSION_MODE", "danger-full-access")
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
    let mut second_result = None;
    for line in stdout.lines() {
        let Ok(frame) = serde_json::from_str::<serde_json::Value>(line) else {
            continue;
        };
        if frame.get("type").and_then(serde_json::Value::as_str) == Some("tool_result")
            && frame.get("callId").and_then(serde_json::Value::as_str) == Some("toolu_2")
        {
            second_result = Some(frame);
        }
    }
    let second = second_result.expect("the second tool_result frame");
    let result = second
        .get("result")
        .and_then(serde_json::Value::as_str)
        .unwrap_or_default();
    assert!(
        result.contains("worktree branch already exists: topic"),
        "the dsh refusal text reaches the model result: {second}"
    );
    assert_eq!(
        second.get("status").and_then(serde_json::Value::as_str),
        Some("error"),
        "the refusal is an error result: {second}"
    );
}
