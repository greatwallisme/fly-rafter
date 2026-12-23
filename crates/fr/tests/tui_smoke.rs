//! The M2 TUI tmux acceptance test: drives `scripts/e2e/tui-smoke.sh` over the
//! real `fr tui` binary and the scripted Messages endpoint. Requires the
//! workspace cdylib artifacts and tmux (both fail loud with the build or
//! install instruction rather than skipping silently).

use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Mutex;
use std::sync::PoisonError;

/// The tmux scripts each spawn a real `fr tui`, a tmux server, and a
/// scripted endpoint; running all four in parallel starves CI runners and
/// turns UI waits into timeouts. Serialize the scripts inside this test
/// binary so each run gets the full machine.
static SMOKE_LOCK: Mutex<()> = Mutex::new(());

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

fn require_artifacts() {
    let dirs = artifact_dirs();
    for name in [
        "fr_tui",
        "fr_commands",
        "fr_workflow_library",
        "fr_workflow_studio",
        "fr_workflow_ptc",
        "fr_tool_workflow",
    ] {
        assert!(
            dirs.iter()
                .any(|dir| dir.join(format!("lib{name}.so")).exists()),
            "the {name} cdylib artifact is missing; run `cargo build --workspace` before `cargo test`"
        );
    }
}

fn require_tool(tool: &str) {
    let found = Command::new("sh")
        .arg("-c")
        .arg(format!("command -v {tool}"))
        .output()
        .is_ok_and(|output| output.status.success());
    assert!(
        found,
        "`{tool}` is required by the TUI tmux acceptance test"
    );
}

fn workspace_root() -> &'static Path {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .and_then(Path::parent)
        .expect("the workspace root")
}

/// Runs the script with a bounded wall clock (the script's own waits are
/// 60s each; the whole run is normally ~8s).
fn run_smoke() -> Result<(), String> {
    run_script("scripts/e2e/tui-smoke.sh", 180)
}

/// Runs one tmux smoke script with the debug binary and a bounded clock.
fn run_script(name: &str, bound_secs: u64) -> Result<(), String> {
    run_script_with_bin(name, bound_secs, Path::new(env!("CARGO_BIN_EXE_fr")))
}

/// Runs one tmux smoke script with an explicit binary and bounded clock.
fn run_script_with_bin(name: &str, bound_secs: u64, binary: &Path) -> Result<(), String> {
    let _serial = SMOKE_LOCK.lock().unwrap_or_else(PoisonError::into_inner);
    let script = workspace_root().join(name);
    let mut child = Command::new("bash")
        .arg(&script)
        .env("FR_BIN", binary)
        .spawn()
        .map_err(|error| format!("the smoke script starts: {error}"))?;
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(bound_secs);
    loop {
        match child
            .try_wait()
            .map_err(|error| format!("poll the smoke script: {error}"))?
        {
            Some(status) if status.success() => return Ok(()),
            Some(status) => {
                return Err(format!(
                    "{name} failed with {status}; rerun it directly for the pane dump"
                ));
            }
            None if std::time::Instant::now() >= deadline => {
                let _ignored = child.kill();
                let _ignored = child.wait();
                return Err(format!(
                    "{name} exceeded the {bound_secs}s acceptance bound"
                ));
            }
            None => std::thread::sleep(std::time::Duration::from_millis(100)),
        }
    }
}

#[test]
fn tmux_smoke_covers_approvals_questions_holdback_and_exit() {
    require_artifacts();
    require_tool("tmux");
    require_tool("python3");
    run_smoke().expect("the TUI tmux acceptance run");
}

/// The `/terminal` tmux smoke: line editing (backspace), screen clearing,
/// resize propagation, Ctrl+C forwarding, detach, and clean exit.
#[test]
fn tmux_smoke_covers_the_terminal_page() {
    require_artifacts();
    require_tool("tmux");
    run_script("scripts/e2e/tui-terminal-smoke.sh", 180).expect("the TUI terminal acceptance run");
}

/// The TUI `/` skill face (bug.md acceptance): the menu lists a real
/// `<FR_HOME>/skills` row, a prefix narrows it, and both the picked row and
/// the hand-typed `/name` line start a turn whose request carries the skill
/// body.
#[test]
fn tmux_smoke_covers_the_slash_skill_face() {
    require_artifacts();
    require_tool("tmux");
    require_tool("python3");
    run_script("scripts/e2e/tui-skill-smoke.sh", 240).expect("the TUI skill acceptance run");
}

/// The per-preset real chain: checks the `/preset` roster overlay, then runs
/// each preset on a real turn against a provider-faithful endpoint and
/// asserts the model-facing tool set EACH preset actually ships — standard's
/// row-driven face (no `web_search`/inspect/`run_code`), minimal
/// `{read_image, bash}` (the persistent-shell twin in its session overlay),
/// ptc exactly `{run_code}`, cordis standard plus the inspect
/// pair. Runs WITHOUT `FR_HOME` (the real user path) and with a schema-
/// validating endpoint, so the blank-mode and cordis-schema regressions both
/// fail it at the wire.
#[test]
fn tmux_smoke_covers_each_preset_tool_set() {
    require_artifacts();
    require_tool("tmux");
    require_tool("python3");
    run_script("scripts/e2e/tui-preset-tools-smoke.sh", 300).expect("the per-preset tool-set run");
}

/// The Workflow Studio plugin surface: `/workflows` opens the TUI-hosted
/// surface, pause/restart/stop/save controls run through the services,
/// the saved script executes as `/<name>`, and a cold session reopen
/// replays the durable observation records into the same Studio.
#[test]
fn tmux_smoke_covers_workflow_studio_plugin_surface() {
    require_artifacts();
    require_tool("tmux");
    require_tool("python3");
    run_script("scripts/e2e/tui-workflow-studio-smoke.sh", 240)
        .expect("the Workflow Studio tmux acceptance run");
}

/// The `/proc` CPU/RSS budget for a live Workflow Studio surface. Release
/// artifacts are required: debug cdylibs map far more text than the budget.
/// Run with:
/// `cargo build --workspace --release && cargo test -p fr --test tui_smoke -- --ignored`.
#[test]
#[ignore = "requires a release workspace build for the /proc CPU/RSS budget"]
fn tmux_smoke_workflow_studio_stays_within_cpu_and_memory_budget() {
    require_artifacts();
    require_tool("tmux");
    require_tool("python3");
    let binary = std::env::var("FR_STUDIO_PERF_BIN").map_or_else(
        |_| workspace_root().join("target/release/fr"),
        std::path::PathBuf::from,
    );
    assert!(
        binary.is_file(),
        "missing release binary {}; run `cargo build --workspace --release`",
        binary.display()
    );
    let run = run_script_with_bin("scripts/e2e/tui-workflow-studio-perf.sh", 180, &binary);
    if let Err(error) = run {
        eprintln!("{error}");
        panic!("the Workflow Studio /proc budget run failed");
    }
}
