// Rust guideline compliant 2026-12-18
//! Protocol-level pins for the hook library (dsh hook-protocol tests).

use std::collections::BTreeMap;

use fr_hook_protocol::{
    CommandHook, DEFAULT_HOOK_TIMEOUT_MS, DEFAULT_STDERR_SUMMARY_MAX_CHARS, HookDecision,
    HookInvocation, HookOutput, HookResultRecord, HookShell, HookShellOutcome, HookShellRequest,
    MatcherGroup, MatcherMode, MergedDecision, RunHookOptions, hook_invoked_payload,
    hook_result_payload, matcher_diagnostic, matches_matcher, merge_hook_outputs,
    parse_hook_output, run_hook, select_hook_groups, summarize_stderr,
};
use serde_json::json;

fn group(matcher: Option<&str>, commands: &[&str]) -> MatcherGroup {
    MatcherGroup {
        matcher: matcher.map(str::to_owned),
        hooks: commands
            .iter()
            .map(|command| CommandHook {
                command: (*command).to_owned(),
                timeout_sec: None,
            })
            .collect(),
    }
}

#[test]
fn matcher_modes_follow_the_dialect_contract() {
    assert!(matches_matcher(None, "anything", MatcherMode::ClaudeCode));
    assert!(matches_matcher(Some(""), "anything", MatcherMode::Codex));
    assert!(matches_matcher(Some("*"), "anything", MatcherMode::Codex));
    assert!(matches_matcher(
        Some("Bash|Edit"),
        "Edit",
        MatcherMode::ClaudeCode
    ));
    assert!(!matches_matcher(
        Some("Bash|Edit"),
        "EditX",
        MatcherMode::ClaudeCode
    ));
    assert!(matches_matcher(
        Some("^Edit$"),
        "Edit",
        MatcherMode::ClaudeCode
    ));
    assert!(matches_matcher(
        Some("Bash|Edit"),
        "Edit",
        MatcherMode::Codex
    ));
    assert!(!matches_matcher(
        Some("^Bash$"),
        "BashTool",
        MatcherMode::Codex
    ));
}

#[test]
fn matcher_diagnostics_describe_invalid_patterns() {
    assert_eq!(matcher_diagnostic(None, MatcherMode::Codex), None);
    assert_eq!(
        matcher_diagnostic(Some("Bash|Edit"), MatcherMode::ClaudeCode),
        None
    );
    assert_eq!(
        matcher_diagnostic(Some("("), MatcherMode::ClaudeCode),
        Some("invalid claude-code regex matcher \"(\"".to_owned())
    );
    assert_eq!(
        matcher_diagnostic(Some("["), MatcherMode::Codex),
        Some("invalid codex regex matcher \"[\"".to_owned())
    );
}

#[test]
fn selection_skips_empty_groups_and_preserves_order() {
    let groups = vec![
        group(Some("Bash"), &["first"]),
        group(Some("Bash"), &[]),
        group(None, &["second"]),
        group(Some("Edit"), &["third"]),
    ];
    let selected = select_hook_groups(Some(&groups), "Bash", MatcherMode::ClaudeCode);
    assert_eq!(selected.len(), 2);
    assert_eq!(selected[0].hooks[0].command, "first");
    assert_eq!(selected[1].hooks[0].command, "second");
}

#[test]
fn exit_code_semantics_match_the_protocol() {
    let neutral = parse_hook_output(Some(0), "", "", None);
    assert_eq!(neutral.decision, None);
    assert_eq!(neutral.exit_code, Some(0));

    let blocked = parse_hook_output(Some(2), "", "  not allowed \n", None);
    assert_eq!(blocked.decision, Some(HookDecision::Block));
    assert_eq!(blocked.reason.as_deref(), Some("not allowed"));
    assert_eq!(blocked.stderr, "not allowed");

    let empty_block = parse_hook_output(Some(2), "", "   ", None);
    assert_eq!(empty_block.decision, Some(HookDecision::Block));
    assert_eq!(empty_block.reason, None);

    let non_blocking = parse_hook_output(Some(1), "", "warning", None);
    assert_eq!(non_blocking.decision, None);
    assert_eq!(non_blocking.exit_code, Some(1));
    assert_eq!(non_blocking.stderr, "warning");

    let spawn_failed = parse_hook_output(None, "", "spawn failed", None);
    assert_eq!(spawn_failed.exit_code, None);
    assert_eq!(spawn_failed.decision, None);
}

#[test]
fn structured_stdout_is_decoded_with_event_guard() {
    let out = parse_hook_output(
        Some(0),
        &json!({
            "continue": false,
            "stopReason": "budget exceeded",
            "systemMessage": "heads up",
            "hookSpecificOutput": {
                "hookEventName": "PreToolUse",
                "permissionDecision": "deny",
                "permissionDecisionReason": "denied by policy",
                "additionalContext": "extra",
                "updatedInput": { "command": "ls" }
            }
        })
        .to_string(),
        "",
        Some("PreToolUse"),
    );
    assert_eq!(out.continue_run, Some(false));
    assert_eq!(out.stop_reason.as_deref(), Some("budget exceeded"));
    assert_eq!(out.system_message.as_deref(), Some("heads up"));
    assert_eq!(out.decision, Some(HookDecision::Deny));
    assert_eq!(out.reason.as_deref(), Some("denied by policy"));
    assert_eq!(out.additional_context.as_deref(), Some("extra"));
    assert_eq!(
        out.updated_input
            .as_ref()
            .and_then(|map| map.get("command"))
            .and_then(serde_json::Value::as_str),
        Some("ls")
    );

    let mismatched = parse_hook_output(
        Some(0),
        &json!({
            "hookSpecificOutput": {
                "hookEventName": "PreToolUse",
                "permissionDecision": "deny"
            }
        })
        .to_string(),
        "",
        Some("Stop"),
    );
    assert_eq!(mismatched.hook_event_name.as_deref(), Some("PreToolUse"));
    assert_eq!(mismatched.decision, None);

    let legacy_invalid = parse_hook_output(
        Some(0),
        &json!({ "decision": "deny" }).to_string(),
        "",
        None,
    );
    assert_eq!(legacy_invalid.decision, None);

    let legacy_block = parse_hook_output(
        Some(0),
        &json!({ "decision": "block", "reason": "nope" }).to_string(),
        "",
        None,
    );
    assert_eq!(legacy_block.decision, Some(HookDecision::Block));
    assert_eq!(legacy_block.reason.as_deref(), Some("nope"));
}

fn output(decision: Option<HookDecision>, reason: Option<&str>) -> HookOutput {
    HookOutput {
        exit_code: Some(0),
        stderr: String::new(),
        stdout: String::new(),
        continue_run: None,
        stop_reason: None,
        decision,
        reason: reason.map(str::to_owned),
        hook_event_name: None,
        additional_context: None,
        system_message: None,
        updated_input: None,
    }
}

#[test]
fn merge_uses_restrictive_precedence_and_groups_reasons() {
    let mut first = output(Some(HookDecision::Deny), Some("first"));
    first.additional_context = Some("ctx-1".to_owned());
    first.system_message = Some("sys-1".to_owned());
    let mut second = output(Some(HookDecision::Ask), Some("ask"));
    second.additional_context = Some(String::new());
    second.continue_run = Some(false);
    second.stop_reason = Some("stop here".to_owned());
    let mut third = output(Some(HookDecision::Block), Some("third"));
    third.additional_context = Some("ctx-2".to_owned());
    third.continue_run = Some(false);
    third.stop_reason = Some("ignored second stop".to_owned());
    let merged = merge_hook_outputs(&[first, second, third]);
    assert_eq!(merged.decision, MergedDecision::Deny);
    assert_eq!(merged.reason.as_deref(), Some("first\n\nthird"));
    assert!(merged.stop);
    assert_eq!(merged.stop_reason.as_deref(), Some("stop here"));
    assert_eq!(merged.additional_context, vec!["ctx-1", "ctx-2"]);
    assert_eq!(merged.system_messages, vec!["sys-1"]);

    let allow = merge_hook_outputs(&[output(Some(HookDecision::Allow), Some("ignored"))]);
    assert_eq!(allow.decision, MergedDecision::Allow);
    assert_eq!(allow.reason, None);
}

#[test]
fn durable_event_payloads_match_the_wire_shape() {
    assert_eq!(DEFAULT_STDERR_SUMMARY_MAX_CHARS, 500);
    assert_eq!(DEFAULT_HOOK_TIMEOUT_MS, 600_000.0);
    let invocation = HookInvocation {
        turn: 2,
        point: "PreToolUse".to_owned(),
        dialect: fr_hook_protocol::HookDialect::ClaudeCode,
        handler_id: "claude-code:PreToolUse:1".to_owned(),
        matcher: Some("Bash".to_owned()),
    };
    assert_eq!(
        hook_invoked_payload(&invocation),
        json!({
            "turn": 2,
            "point": "PreToolUse",
            "dialect": "claude-code",
            "handlerId": "claude-code:PreToolUse:1",
            "matcher": "Bash",
        })
    );
    let without_matcher = HookInvocation {
        matcher: None,
        ..invocation
    };
    assert!(
        hook_invoked_payload(&without_matcher)
            .get("matcher")
            .is_none()
    );

    let mut stopped = output(None, None);
    stopped.exit_code = None;
    stopped.continue_run = Some(false);
    stopped.stderr = "  boom  ".to_owned();
    let record = HookResultRecord {
        turn: 1,
        point: "Stop".to_owned(),
        handler_id: "claude-code:Stop:2".to_owned(),
        output: stopped,
        stderr_summary_max_chars: 500,
        duration_ms: 5,
    };
    assert_eq!(
        hook_result_payload(&record),
        json!({
            "turn": 1,
            "point": "Stop",
            "handlerId": "claude-code:Stop:2",
            "decision": "stop",
            "stderrSummary": "boom",
            "durationMs": 5,
        })
    );
    assert_eq!(summarize_stderr("   ", 10), None);
    assert_eq!(summarize_stderr("abcdef", 3).as_deref(), Some("abc…"));
    assert_eq!(
        summarize_stderr("😀😀😀", 3).as_deref(),
        Some("😀…"),
        "the cap counts UTF-16 units and cuts on a char boundary"
    );
}

struct RecordingShell {
    outcome: Result<HookShellOutcome, String>,
    requests: std::sync::Mutex<Vec<HookShellRequest>>,
}

impl HookShell for RecordingShell {
    fn execute(
        &self,
        request: &HookShellRequest,
        _cancelled: &dyn Fn() -> bool,
    ) -> Result<HookShellOutcome, String> {
        self.requests
            .lock()
            .expect("requests lock")
            .push(request.clone());
        self.outcome.clone()
    }
}

#[test]
fn run_hook_frames_stdin_timeout_and_infra_errors() {
    let shell = RecordingShell {
        outcome: Ok(HookShellOutcome {
            exit_code: Some(0),
            stdout: "{}".to_owned(),
            stderr: String::new(),
        }),
        requests: std::sync::Mutex::new(Vec::new()),
    };
    let payload = json!({ "hook_event_name": "PreToolUse" });
    let env = BTreeMap::from([("CLAUDE_PROJECT_DIR".to_owned(), "/repo".to_owned())]);
    let cancelled = || false;
    let now_values = std::sync::Mutex::new(vec![100_u64, 105_u64].into_iter());
    let now = || now_values.lock().expect("clock lock").next().unwrap_or(105);
    let options = RunHookOptions {
        payload: &payload,
        env: Some(&env),
        cwd: Some("/repo"),
        cancelled: &cancelled,
        trailing_newline: true,
        default_timeout_ms: 1000.0,
        expected_event_name: Some("PreToolUse"),
    };
    let hook = CommandHook {
        command: "echo '{}'".to_owned(),
        timeout_sec: None,
    };
    let result = run_hook(&shell, &hook, &options, &now);
    assert_eq!(result.duration_ms, 5);
    assert_eq!(result.output.exit_code, Some(0));
    let requests = shell.requests.lock().expect("requests lock");
    assert_eq!(requests.len(), 1);
    assert_eq!(
        requests[0].stdin.as_deref(),
        Some("{\"hook_event_name\":\"PreToolUse\"}\n")
    );
    assert_eq!(requests[0].workdir.as_deref(), Some("/repo"));
    assert_eq!(requests[0].timeout_ms, 1000.0);
    assert_eq!(
        requests[0]
            .env
            .as_ref()
            .and_then(|env| env.get("CLAUDE_PROJECT_DIR"))
            .map(String::as_str),
        Some("/repo")
    );
    drop(requests);

    let failing = RecordingShell {
        outcome: Err("shell unavailable".to_owned()),
        requests: std::sync::Mutex::new(Vec::new()),
    };
    let result = run_hook(&failing, &hook, &options, &now);
    assert_eq!(result.output.exit_code, None);
    assert_eq!(result.output.stderr, "shell unavailable");
    assert_eq!(result.output.decision, None);
}

#[test]
fn config_parsers_apply_dialect_rules() {
    let claude = json!({
        "hooks": {
            "PreToolUse": [
                {
                    "matcher": "Bash|Edit",
                    "hooks": [
                        { "type": "command", "command": "${CLAUDE_PROJECT_DIR}/hook.sh", "timeout": 3 },
                        { "type": "http", "url": "https://example.invalid" }
                    ]
                }
            ],
            "UserPromptSubmit": [
                { "matcher": "ignored", "hooks": [{ "command": "echo hi" }] }
            ],
            "Unknown": [
                { "hooks": [{ "command": "never" }] }
            ]
        }
    });
    let parsed =
        fr_hook_protocol::config::parse_claude_code_config(&claude, Some("/plugin"), Some("/repo"))
            .expect("config parses");
    assert_eq!(
        parsed.warnings,
        vec!["skipping unsupported \"http\" hook on PreToolUse (only command hooks run)"]
    );
    let pre = &parsed.config["PreToolUse"];
    assert_eq!(pre.len(), 1);
    assert_eq!(pre[0].matcher.as_deref(), Some("Bash|Edit"));
    assert_eq!(pre[0].hooks.len(), 1);
    assert_eq!(pre[0].hooks[0].command, "/repo/hook.sh");
    assert_eq!(pre[0].hooks[0].timeout_sec, Some(3.0));
    let prompt = &parsed.config["UserPromptSubmit"];
    assert_eq!(prompt[0].matcher, None);
    assert!(!parsed.config.contains_key("Unknown"));

    let invalid = json!({
        "PreToolUse": [
            { "matcher": "(", "hooks": [{ "command": "exit 2" }] }
        ]
    });
    let error = fr_hook_protocol::config::parse_claude_code_config(&invalid, None, None)
        .expect_err("invalid regex refuses the config");
    assert_eq!(
        error,
        "invalid claude-code regex matcher \"(\" on event \"PreToolUse\""
    );

    let codex = json!({
        "PreToolUse": [
            {
                "matcher": "^Bash$",
                "hooks": [
                    { "type": "command", "command": "exit 2", "timeoutSec": 4 },
                    { "type": "command", "command": "echo async", "async": true },
                    { "type": "prompt", "prompt": "x" }
                ]
            }
        ],
        "SessionStart": [
            { "hooks": [{ "command": "echo plain" }] }
        ]
    });
    let parsed = fr_hook_protocol::config::parse_codex_config(&codex).expect("codex parses");
    assert_eq!(
        parsed.warnings,
        vec![
            "skipping async hook on PreToolUse (only sync command hooks run)",
            "skipping unsupported \"prompt\" hook on PreToolUse (only sync command hooks run)"
        ]
    );
    assert_eq!(parsed.config["PreToolUse"][0].hooks.len(), 1);
    assert_eq!(
        parsed.config["PreToolUse"][0].hooks[0].timeout_sec,
        Some(4.0)
    );
    assert_eq!(parsed.config["SessionStart"][0].matcher, None);
}
