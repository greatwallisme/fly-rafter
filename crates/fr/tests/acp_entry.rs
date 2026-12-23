//! Integration tests: the M3 ACP entry over the real cdylib artifacts
//! (`fr acp` profile selection, the help face, the stdin-EOF close, and
//! the acp bundle's layer).

use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

/// A unique scratch `FR_HOME`, removed on drop.
struct TempHome(PathBuf);

impl TempHome {
    fn new(label: &str) -> Self {
        let dir = std::env::temp_dir().join(format!(
            "fr-acp-{label}-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map_or(0, |duration| duration.as_nanos())
        ));
        std::fs::create_dir_all(&dir).expect("temp home");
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

/// Fails loud with the build instruction when the ACP entry's artifacts
/// are missing (the full acp composition must resolve: the entry injects
/// the whole service set).
fn require_artifacts() {
    let dirs = artifact_dirs();
    for name in [
        "fr_acp",
        "fr_mcp_mount",
        "fr_agent_loop",
        "fr_session",
        "fr_subagent",
        "fr_approval",
        "fr_attachment",
        "fr_llm",
        "fr_token_meter",
        "fr_net",
        "fr_storage",
        "fr_session_projection_cache",
        "fr_system_prompt",
        "fr_tools",
        "fr_tools_builtin",
        "fr_shell",
        "fr_sandbox",
        "fr_permission_presets",
        "fr_compaction",
        "fr_mcp",
        "fr_mcp_resources",
        "fr_ptc",
        "fr_llm_deepseek",
        "fr_llm_openai",
        "fr_llm_anthropic",
        "fr_llm_retry",
        "fr_working_directory",
        "fr_guard_timeout",
        "fr_guard_repeat_reminder",
    ] {
        assert!(
            dirs.iter()
                .any(|dir| dir.join(format!("lib{name}.so")).exists()),
            "the {name} cdylib artifact is missing; run `cargo build --workspace` before `cargo test`"
        );
    }
}

#[test]
fn acp_help_prints_usage_and_exits_zero() {
    require_artifacts();
    let home = TempHome::new("help");
    let output = Command::new(env!("CARGO_BIN_EXE_fr"))
        .arg("acp")
        .arg("--help")
        .env("FR_HOME", home.path())
        .output()
        .expect("the fr binary runs");
    assert_eq!(
        output.status.code(),
        Some(0),
        "help exits zero: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(
        stdout.contains("Usage: fr acp [--help]"),
        "the help prints the acp usage: {stdout}"
    );
}

#[test]
fn acp_with_closed_stdin_shuts_down_quietly() {
    require_artifacts();
    let home = TempHome::new("eof");
    let output = Command::new(env!("CARGO_BIN_EXE_fr"))
        .arg("acp")
        .env("FR_HOME", home.path())
        .stdin(Stdio::null())
        .output()
        .expect("the fr binary runs");
    assert_eq!(
        output.status.code(),
        Some(0),
        "stdin EOF exits zero: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(
        stdout.is_empty(),
        "stdout carries no bytes outside the protocol: {stdout:?}"
    );
}

#[test]
fn dump_config_selects_the_acp_bundle() {
    let home = TempHome::new("dump");
    let output = Command::new(env!("CARGO_BIN_EXE_fr"))
        .arg("dump-config")
        .arg("--profile")
        .arg("acp")
        .arg("--default-only")
        .env("FR_HOME", home.path())
        .output()
        .expect("the fr binary runs");
    assert_eq!(
        output.status.code(),
        Some(0),
        "the acp dump succeeds: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(
        stdout.contains("acp-entry"),
        "the acp row is dumped: {stdout}"
    );
    assert!(stdout.contains("fr-acp"), "the acp plugin is dumped");
    assert!(
        stdout.contains("mcp-mount"),
        "the mount manager row is dumped"
    );
    assert!(
        stdout.contains("id: commands")
            && stdout.contains("fr-commands")
            && stdout.contains("fr-workflow-library"),
        "fr-commands mounts internally for the workflow script library; the ACP protocol itself exposes no slash-command methods"
    );
    assert!(
        !stdout.contains("headless-entry"),
        "the headless entry row is absent"
    );
}
