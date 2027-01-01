// Rust guideline compliant 2026-12-31
//! Tests for the terminal-panel config validation and sidebar backend.

use std::sync::Arc;

use fr_sandbox::seam::{ConfinedArgv, SandboxExecutionPolicy, SandboxMode, SandboxPolicy};
use serde_json::json;

use crate::executors::{PolicyResolve, SandboxConfine};
use crate::terminal_browser::BrowserTerminals;
use crate::terminal_registry::{BackendSpawnSpec, TerminalBackend};
use crate::terminal_session::{SessionConfig, WaitReason, wait_close};

use super::backend::PanelTerminalBackend;
use super::config::PanelConfig;

struct DangerPolicy;

impl PolicyResolve for DangerPolicy {
    fn resolve_policy(&self) -> Result<SandboxExecutionPolicy, String> {
        Ok(SandboxExecutionPolicy {
            mode: SandboxMode::DangerFullAccess,
            workspace_root: "/ws".to_owned(),
            session_id: None,
            additional_writable_roots: None,
        })
    }

    fn default_mode(&self) -> Result<SandboxMode, String> {
        Ok(SandboxMode::DangerFullAccess)
    }
}

struct WorkspacePolicy;

impl PolicyResolve for WorkspacePolicy {
    fn resolve_policy(&self) -> Result<SandboxExecutionPolicy, String> {
        Ok(SandboxExecutionPolicy {
            mode: SandboxMode::WorkspaceWrite,
            workspace_root: "/ws".to_owned(),
            session_id: None,
            additional_writable_roots: None,
        })
    }

    fn default_mode(&self) -> Result<SandboxMode, String> {
        Ok(SandboxMode::WorkspaceWrite)
    }
}

struct PassConfine;

impl SandboxConfine for PassConfine {
    fn confine(&self, argv: &[String], _policy: &SandboxPolicy) -> Result<ConfinedArgv, String> {
        Ok(ConfinedArgv {
            argv: argv.to_vec(),
            enforcement: fr_sandbox::seam::SandboxEnforcement::Full,
            denial_signatures: Vec::new(),
            runner_failure_rules: Vec::new(),
        })
    }
}

fn spec(owner: &str, name: Option<&str>) -> BackendSpawnSpec {
    BackendSpawnSpec {
        session_id: "pty-1".to_owned(),
        owner: owner.to_owned(),
        backend_type: "shell".to_owned(),
        name: name.map(str::to_owned),
        cwd: Some(std::env::temp_dir().to_string_lossy().into_owned()),
        interactive: false,
    }
}

#[test]
fn config_defaults_match_dsh_and_validate_cross_field_bounds() {
    let defaults = PanelConfig::parse(&json!({})).expect("defaults");
    assert_eq!(defaults.backend_type, "shell");
    assert_eq!(defaults.cols, 160);
    assert_eq!(defaults.rows, 40);
    assert_eq!(defaults.max_read_bytes, 262_144);
    assert_eq!(
        defaults.environment.get("PAGER").map(String::as_str),
        Some("cat")
    );
    assert_eq!(
        defaults.environment.get("GIT_PAGER").map(String::as_str),
        Some("cat")
    );
    let configured = PanelConfig::parse(&json!({
        "backend-type": "pty-other",
        "cols": 80,
        "rows": 24,
        "preferred-shells": ["pwsh"],
        "environment": { "A": "b" },
        "startup-silence-ms": 100,
        "startup-timeout-ms": 2000,
        "prompt-silence-ms": 150,
        "probe-interval-ms": 300,
        "idle-silence-ms": 500,
        "timeout-ms": 1000,
        "max-read-bytes": 1024,
        "read-user-terminals": false,
    }))
    .expect("configured");
    assert_eq!(configured.backend_type, "pty-other");
    assert_eq!(configured.cols, 80);
    assert_eq!(configured.preferred_shells, vec!["pwsh".to_owned()]);
    assert_eq!(configured.environment.len(), 1);
    assert!(!configured.read_user_terminals);
    for bad in [
        json!({ "backend-type": "" }),
        json!({ "cols": 1 }),
        json!({ "rows": 0 }),
        json!({ "max-read-bytes": 63 }),
        json!({ "startup-silence-ms": 0 }),
        json!({ "prompt-silence-ms": 400, "idle-silence-ms": 300 }),
        json!({ "idle-silence-ms": 4000, "timeout-ms": 3000 }),
        json!({ "startup-silence-ms": 400, "startup-timeout-ms": 300 }),
        json!({ "preferred-shells": [""] }),
        json!({ "environment": { "A": 7 } }),
    ] {
        assert!(PanelConfig::parse(&bad).is_err(), "{bad}");
    }
}

fn backend(
    policy: Arc<dyn PolicyResolve>,
    subagent: bool,
    config: PanelConfig,
) -> PanelTerminalBackend {
    let resolver = Arc::new(move |_session: Option<&str>| policy.resolve_policy());
    PanelTerminalBackend::new(
        config,
        Arc::new(BrowserTerminals::new()),
        resolver,
        Arc::new(PassConfine),
        Arc::new(|_owner: &str| Ok(std::env::temp_dir().to_string_lossy().into_owned())),
        Arc::new(move |_owner: &str| Ok(subagent)),
    )
}

#[test]
fn backend_refuses_subagents_and_invalid_titles_before_spawning() {
    let config = PanelConfig::parse(&json!({})).expect("config");
    let subagent = backend(Arc::new(DangerPolicy), true, config.clone());
    let refusal = subagent
        .spawn(&spec("agent-sub", Some("main")))
        .err()
        .expect("subagent refused");
    assert_eq!(refusal.message, super::backend::SUBAGENT_REFUSAL);
    let long_title = "x".repeat(121);
    let invalid = backend(Arc::new(DangerPolicy), false, config);
    let refusal = invalid
        .spawn(&spec("agent-1", Some(&long_title)))
        .err()
        .expect("long title refused");
    assert_eq!(
        refusal.message,
        "Terminal title must contain 1–120 characters"
    );
}

#[test]
fn backend_honors_environment_workspace_history_and_send_thresholds() {
    let config = PanelConfig::parse(&json!({
        "cols": 80,
        "rows": 24,
        "preferred-shells": ["bash"],
        "environment": { "FR_PANEL_TEST": "configured" },
        "startup-silence-ms": 80,
        "startup-timeout-ms": 5000,
        "prompt-silence-ms": 80,
        "probe-interval-ms": 40,
        "idle-silence-ms": 800,
        "timeout-ms": 4000,
        "max-read-bytes": 65536,
    }))
    .expect("config");
    let backend = backend(Arc::new(WorkspacePolicy), false, config);
    let session = backend
        .spawn(&spec("agent-env", Some("env")))
        .expect("spawn");
    assert_eq!(session.control().as_deref(), Some("agent"));
    assert!(session.pid().is_some());
    let operation = Arc::clone(&session)
        .start_send(
            "printf 'ENV:%s HIST:%s\\n' \"$FR_PANEL_TEST\" \"$HISTFILE\"",
            true,
        )
        .expect("send starts");
    let result = operation.done().expect("send settles");
    assert!(
        result
            .viewport
            .contains("ENV:configured HIST:/tmp/fr-agent-history-"),
        "{result:?}"
    );
    let expected = matches!(
        result.wait_reason,
        WaitReason::StdinRead | WaitReason::InferredIdle | WaitReason::Timeout
    );
    assert!(expected, "{result:?}");
    let slot = session.close("test");
    wait_close(&slot).expect("close settles");
}

#[test]
fn session_config_defaults_are_bounded() {
    let config = PanelConfig::parse(&json!({ "cols": 2, "rows": 1 })).expect("min dimensions");
    assert_eq!(config.cols, 2);
    assert_eq!(config.rows, 1);
    let default = SessionConfig {
        shell_dialect: crate::terminal_session::ShellDialect::Bash,
        shell_path: String::new(),
        shell_args: Vec::new(),
        rows: 24,
        cols: 80,
        scrollback_lines: 1000,
        scrollback_max_bytes: 2 * 1024 * 1024,
        max_read_bytes: 65536,
        poll_interval_ms: 50,
        exact_probe_after_ms: 150,
        idle_silence_ms: 3000,
        handoff_grace_ms: 500,
        prompt_tail_grace_ms: 0,
        timeout_ms: 30_000,
        dispose_grace_ms: 1000,
    };
    assert_eq!(
        default.scrollback_lines,
        super::super::terminal_browser::SCROLLBACK_ROWS
    );
}

#[test]
fn a_failed_close_thread_spawn_still_closes_the_terminal_synchronously() {
    use std::sync::atomic::{AtomicBool, Ordering};
    let slot = crate::terminal_session::CloseSlot::default();
    let called = AtomicBool::new(false);
    super::session::settle_failed_close_spawn(
        &slot,
        &std::io::Error::other("spawn denied"),
        || {
            called.store(true, Ordering::Release);
            Ok(())
        },
    );
    assert!(called.load(Ordering::Acquire), "the fallback closer ran");
    wait_close(&slot).expect("the synchronous close settles");

    let slot = crate::terminal_session::CloseSlot::default();
    super::session::settle_failed_close_spawn(
        &slot,
        &std::io::Error::other("spawn denied"),
        || Err("close failed".to_owned()),
    );
    let error = wait_close(&slot).expect_err("the cleanup failure is reported");
    assert!(error.contains("panel close thread spawn failed: spawn denied"));
    assert!(error.contains("close failed"));
}
