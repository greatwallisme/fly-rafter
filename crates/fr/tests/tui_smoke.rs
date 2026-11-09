//! The M2 TUI tmux acceptance test: drives `scripts/tui-smoke.sh` over the
//! real `fr tui` binary and the scripted Messages endpoint. Requires the
//! workspace cdylib artifacts and tmux (both fail loud with the build or
//! install instruction rather than skipping silently).

use std::path::{Path, PathBuf};
use std::process::Command;

/// The artifact search dirs (the assembly resolver twin).
fn artifact_dirs() -> Vec<PathBuf> {
    let mut dirs: Vec<PathBuf> = Vec::new();
    if let Some(paths) = std::env::var_os("FR_PLUGIN_PATH") {
        dirs.extend(std::env::split_paths(&paths));
    }
    if let Ok(exe) = std::env::current_exe()
        && let Some(dir) = exe.parent()
    {
        dirs.push(dir.to_path_buf());
        if let Some(parent) = dir.parent() {
            dirs.push(parent.to_path_buf());
        }
    }
    dirs
}

fn require_artifacts() {
    let dirs = artifact_dirs();
    for name in ["fr_tui", "fr_commands"] {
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
/// 25s each; the whole run is normally ~8s).
fn run_smoke() -> Result<(), String> {
    let script = workspace_root().join("scripts/tui-smoke.sh");
    let mut child = Command::new("bash")
        .arg(&script)
        .env("FR_BIN", env!("CARGO_BIN_EXE_fr"))
        .spawn()
        .map_err(|error| format!("the smoke script starts: {error}"))?;
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(180);
    loop {
        match child
            .try_wait()
            .map_err(|error| format!("poll the smoke script: {error}"))?
        {
            Some(status) if status.success() => return Ok(()),
            Some(status) => {
                return Err(format!(
                    "scripts/tui-smoke.sh failed with {status}; rerun it directly for the pane dump"
                ));
            }
            None if std::time::Instant::now() >= deadline => {
                let _ignored = child.kill();
                let _ignored = child.wait();
                return Err("scripts/tui-smoke.sh exceeded the 180s acceptance bound".to_owned());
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
