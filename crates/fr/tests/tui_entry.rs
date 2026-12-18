//! Integration tests: the M2 TUI entry over the real cdylib artifacts
//! (`fr tui` profile selection, the help face, the non-TTY refusal, and
//! the tui bundle's layer).

use std::path::{Path, PathBuf};
use std::process::Command;

/// A unique scratch `FR_HOME`, removed on drop.
struct TempHome(PathBuf);

impl TempHome {
    fn new(label: &str) -> Self {
        let dir = std::env::temp_dir().join(format!(
            "fr-tui-{label}-{}-{}",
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

/// Fails loud with the build instruction when the two M2 artifacts are
/// missing.
fn require_artifacts() {
    let dirs = artifact_dirs();
    for name in [
        "fr_tui",
        "fr_mcp",
        "fr_commands",
        "fr_settings",
        "fr_plugin_inventory",
        "fr_changes",
    ] {
        assert!(
            dirs.iter()
                .any(|dir| dir.join(format!("lib{name}.so")).exists()),
            "the {name} cdylib artifact is missing; run `cargo build --workspace` before `cargo test`"
        );
    }
}

#[test]
fn tui_help_prints_usage_and_exits_zero() {
    require_artifacts();
    let home = TempHome::new("help");
    let output = Command::new(env!("CARGO_BIN_EXE_fr"))
        .arg("tui")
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
        stdout.contains("Usage: fr tui [TASK] [--session-id <id>] [--help]"),
        "the help prints the tui usage: {stdout}"
    );
}

#[test]
fn tui_without_a_tty_fails_closed() {
    require_artifacts();
    let home = TempHome::new("no-tty");
    let output = Command::new(env!("CARGO_BIN_EXE_fr"))
        .arg("tui")
        .env("FR_HOME", home.path())
        .output()
        .expect("the fr binary runs");
    assert_eq!(
        output.status.code(),
        Some(1),
        "a piped terminal refuses the TUI"
    );
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        stderr.contains("fr: tui requires an interactive terminal"),
        "the refusal is explicit: {stderr}"
    );
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(stdout.is_empty(), "stdout stays data-only: {stdout}");
}

#[test]
fn tui_boot_redirects_child_stderr_into_the_diagnostics_log() {
    require_artifacts();
    let home = TempHome::new("child-stderr");
    let marker = "NOISY_CHILD_STDERR_MARKER";
    let script = home.path().join("noisy_mcp.sh");
    std::fs::write(
        &script,
        r#"printf 'NOISY_CHILD_STDERR_MARKER\n' >&2
while IFS= read -r line; do
  id=$(printf '%s' "$line" | sed -n 's/.*"id":\([0-9][0-9]*\).*/\1/p')
  case "$line" in
    *'"method":"initialize"'*)
      printf '{"jsonrpc":"2.0","id":%s,"result":{"protocolVersion":"2025-11-25","capabilities":{"tools":{}},"serverInfo":{"name":"noisy","version":"1"}}}\n' "$id" ;;
    *'"method":"tools/list"'*)
      printf '{"jsonrpc":"2.0","id":%s,"result":{"tools":[]}}\n' "$id" ;;
    *'"id":'*)
      printf '{"jsonrpc":"2.0","id":%s,"result":{}}\n' "$id" ;;
  esac
done
"#,
    )
    .expect("the noisy MCP script writes");
    let patch = format!(
        "- insert:\n    - id: mcp-noisy\n      name: fr-mcp\n      config:\n        transport: stdio\n        server-name: noisy\n        command: sh\n        args: [\"{}\"]\n        fail-on-startup-error: false\n",
        script.display()
    );
    std::fs::write(home.path().join("fr.patch.yml"), patch).expect("the patch writes");
    let output = Command::new(env!("CARGO_BIN_EXE_fr"))
        .arg("tui")
        .env("FR_HOME", home.path())
        .output()
        .expect("the fr binary runs");
    assert_eq!(
        output.status.code(),
        Some(1),
        "the non-TTY run still refuses the TUI"
    );
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        stderr.contains("fr: tui requires an interactive terminal"),
        "the visibility error still reaches the original stderr: {stderr}"
    );
    assert!(
        !stderr.contains(marker),
        "the boot-time child stderr must not reach the shell: {stderr}"
    );
    let log_dir = home.path().join("logs");
    let mut found = String::new();
    for entry in std::fs::read_dir(&log_dir)
        .expect("the diagnostics log directory exists")
        .flatten()
    {
        let log_path = entry.path();
        if log_path
            .file_name()
            .and_then(std::ffi::OsStr::to_str)
            .is_some_and(|name| {
                name.starts_with("tui-")
                    && std::path::Path::new(name)
                        .extension()
                        .is_some_and(|extension| extension.eq_ignore_ascii_case("log"))
            })
        {
            found.push_str(&std::fs::read_to_string(&log_path).unwrap_or_default());
        }
    }
    assert!(
        found.contains(marker),
        "the child stderr lands in the per-boot diagnostics log: {found:?}"
    );
}

#[test]
fn dump_config_selects_the_tui_bundle() {
    let home = TempHome::new("dump");
    let output = Command::new(env!("CARGO_BIN_EXE_fr"))
        .arg("dump-config")
        .arg("--profile")
        .arg("tui")
        .arg("--default-only")
        .env("FR_HOME", home.path())
        .output()
        .expect("the fr binary runs");
    assert_eq!(
        output.status.code(),
        Some(0),
        "the tui dump succeeds: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(
        stdout.contains("tui-entry"),
        "the tui row is dumped: {stdout}"
    );
    assert!(stdout.contains("fr-commands"), "the commands row is dumped");
    assert!(
        stdout.contains("fr-settings") && stdout.contains("fr-plugin-inventory"),
        "the P2 management rows are dumped"
    );
    assert!(
        stdout.contains("fr-changes") && stdout.contains("workspace-changes"),
        "the P2 changes row is dumped"
    );
    assert!(
        !stdout.contains("headless-entry"),
        "the headless entry row is absent"
    );
}
