// Rust guideline compliant 2026-12-18
//! Bridge-runtime tests over a scripted host vtable.

use std::collections::{HashSet, VecDeque};
use std::ffi::c_void;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, PoisonError};
use std::time::{Duration, Instant};

use dougong_abi::{HostExports, STATUS_FAILED, STATUS_OK};
use fr_hook_protocol::bridge::{
    BridgeState, EV_AGENT_CREATED, EV_PRE_STEP, EV_SESSION_DISPOSED, EV_SUBAGENT_END,
    EV_SUBAGENT_START, EventReply, setup_bridge,
};
use fr_hook_protocol::config::Dialect;
use fr_wire::services::{
    agent, jobs, session_persistence, session_projections, shell, tools, working_directory,
};
use serde_json::{Value, json};

#[derive(Debug, Clone)]
struct RawShellResult {
    exit_code: Option<i32>,
    stdout: String,
    stderr: String,
}

impl Default for RawShellResult {
    fn default() -> Self {
        Self {
            exit_code: Some(0),
            stdout: "{}".to_owned(),
            stderr: String::new(),
        }
    }
}

struct FakeHost {
    calls: Mutex<Vec<(String, u32, Value)>>,
    appends: Mutex<Vec<(String, String, Value)>>,
    grants: Mutex<Vec<(String, String)>>,
    registrations: Mutex<Vec<Value>>,
    unregistrations: Mutex<Vec<u64>>,
    fail_registration_at: std::sync::atomic::AtomicU32,
    fail_wait_once: AtomicBool,
    injected: Mutex<Vec<Value>>,
    steered: Mutex<Vec<Value>>,
    shell_results: Mutex<VecDeque<RawShellResult>>,
    live_children: Mutex<HashSet<String>>,
    alive: AtomicBool,
    tools_aborted: AtomicBool,
}

impl FakeHost {
    fn new() -> &'static Self {
        Box::leak(Box::new(Self {
            calls: Mutex::new(Vec::new()),
            appends: Mutex::new(Vec::new()),
            grants: Mutex::new(Vec::new()),
            registrations: Mutex::new(Vec::new()),
            unregistrations: Mutex::new(Vec::new()),
            fail_registration_at: std::sync::atomic::AtomicU32::new(0),
            fail_wait_once: AtomicBool::new(false),
            injected: Mutex::new(Vec::new()),
            steered: Mutex::new(Vec::new()),
            shell_results: Mutex::new(VecDeque::new()),
            live_children: Mutex::new(HashSet::new()),
            alive: AtomicBool::new(true),
            tools_aborted: AtomicBool::new(false),
        }))
    }

    fn push_shell(&self, result: RawShellResult) {
        self.shell_results
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .push_back(result);
    }

    fn calls(&self) -> Vec<(String, u32, Value)> {
        self.calls
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }

    fn appends(&self) -> Vec<(String, String, Value)> {
        self.appends
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }

    fn shell_resolve_payloads(&self) -> Vec<Value> {
        self.calls()
            .into_iter()
            .filter(|(service, method, _)| {
                service == shell::SERVICE_NAME && *method == shell::METHOD_RESOLVE
            })
            .map(|(_, _, payload)| payload)
            .collect()
    }
}

fn write_reply(bytes: &[u8], out: *mut u8, cap: usize, out_len: *mut usize) -> i32 {
    // SAFETY: the test harness follows the caller-owned out-buffer protocol.
    if unsafe { dougong_abi::write_out(bytes, out, cap, out_len) } {
        STATUS_OK
    } else {
        dougong_abi::STATUS_CAPACITY
    }
}

fn reply_json(value: &Value, out: *mut u8, cap: usize, out_len: *mut usize) -> i32 {
    let bytes = serde_json::to_vec(value).unwrap_or_default();
    write_reply(&bytes, out, cap, out_len)
}

fn fail_reply(message: &str, out: *mut u8, cap: usize, out_len: *mut usize) -> i32 {
    let body = json!({ "error": message });
    let bytes = serde_json::to_vec(&body).unwrap_or_default();
    // SAFETY: the caller-owned buffer contract.
    let _ = unsafe { dougong_abi::write_out(&bytes, out, cap, out_len) };
    STATUS_FAILED
}

#[expect(
    clippy::too_many_lines,
    reason = "the scripted vtable serves every service face the bridge exercises in one dispatch"
)]
unsafe extern "C" fn fake_require(
    host: *mut c_void,
    service: *const u8,
    service_len: usize,
    method: u32,
    in_data: *const u8,
    in_len: usize,
    out: *mut u8,
    cap: usize,
    out_len: *mut usize,
) -> i32 {
    // SAFETY: host aliases the leaked FakeHost for the test process lifetime.
    let fake = unsafe { &*host.cast::<FakeHost>() };
    // SAFETY: slices follow the vtable contract.
    let service_name =
        unsafe { String::from_utf8_lossy(fr_host_link::read_host_slice(service, service_len)) }
            .into_owned();
    let payload: Value = if in_len == 0 || in_data.is_null() {
        json!({})
    } else {
        // SAFETY: in_len is nonzero and in_data is readable for in_len bytes.
        let bytes = unsafe { fr_host_link::read_host_slice(in_data, in_len) };
        serde_json::from_slice(bytes).unwrap_or(Value::Null)
    };
    fake.calls
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .push((service_name.clone(), method, payload.clone()));
    let (service_tag, service_methods) = match service_name.as_str() {
        "session-persistence" => ("persistence", 0_u8),
        "session-projections" => ("projections", 0),
        "working-directory" => ("workdir", 0),
        "shell" => ("shell", 0),
        "jobs" => ("jobs", 0),
        "tools" => ("tools", 0),
        "agent" => ("agent", 0),
        other => {
            return fail_reply(&format!("unexpected service {other}"), out, cap, out_len);
        }
    };
    let _ = service_methods;
    match service_tag {
        "persistence" => {
            if method == session_persistence::METHOD_DECLARE_EVENT_TYPES_ENSURE {
                return reply_json(&json!({ "declared": 2 }), out, cap, out_len);
            }
            if method == session_persistence::METHOD_SESSION_APPEND {
                let id = payload
                    .get("id")
                    .and_then(Value::as_str)
                    .unwrap_or_default()
                    .to_owned();
                let kind = payload
                    .get("type")
                    .and_then(Value::as_str)
                    .unwrap_or_default()
                    .to_owned();
                let data = payload.get("data").cloned().unwrap_or(Value::Null);
                fake.appends
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner)
                    .push((id, kind, data));
                return reply_json(&json!({ "event": {} }), out, cap, out_len);
            }
        }
        "projections" => {
            if method == session_projections::METHOD_STATE_OF {
                return reply_json(&json!({ "state": { "lastTurn": 1 } }), out, cap, out_len);
            }
        }
        "workdir" => {
            if method == working_directory::METHOD_GET || method == working_directory::METHOD_ENSURE
            {
                return reply_json(&json!({ "cwd": "/repo" }), out, cap, out_len);
            }
        }
        "shell" => {
            if method == shell::METHOD_RESOLVE {
                return reply_json(
                    &json!({
                        "spec": {
                            "command": payload.pointer("/request/command").and_then(Value::as_str).unwrap_or_default(),
                            "workdir": "/repo",
                            "timeout_ms": 1000.0,
                            "on_expiry": "kill",
                            "stdout_max_bytes": 65536.0,
                        }
                    }),
                    out,
                    cap,
                    out_len,
                );
            }
            if method == shell::METHOD_START {
                return reply_json(
                    &json!({ "job_id": "job-1", "workdir": "/repo" }),
                    out,
                    cap,
                    out_len,
                );
            }
            if method == shell::METHOD_RESULT {
                let result = fake
                    .shell_results
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner)
                    .pop_front()
                    .unwrap_or_default();
                let exit_code = result.exit_code.map_or(Value::Null, |code| json!(code));
                return reply_json(
                    &json!({
                        "exitCode": exit_code,
                        "signal": null,
                        "timedOut": false,
                        "aborted": false,
                        "timeoutMs": 1000.0,
                        "stdout": { "text": result.stdout, "truncated": false },
                        "stderr": { "text": result.stderr, "truncated": false },
                    }),
                    out,
                    cap,
                    out_len,
                );
            }
        }
        "jobs" => {
            if method == jobs::METHOD_WAIT {
                if fake.fail_wait_once.swap(false, Ordering::AcqRel) {
                    return fail_reply("jobs wait fault", out, cap, out_len);
                }
                return reply_json(
                    &json!({ "id": "job-1", "status": "completed" }),
                    out,
                    cap,
                    out_len,
                );
            }
            if method == jobs::METHOD_KILL || method == jobs::METHOD_REMOVE {
                return reply_json(&json!({}), out, cap, out_len);
            }
        }
        "tools" => {
            if method == tools::METHOD_ABORT_STATE {
                return reply_json(
                    &json!({ "aborted": fake.tools_aborted.load(Ordering::Acquire) }),
                    out,
                    cap,
                    out_len,
                );
            }
            if method == tools::METHOD_REGISTER_LISTENER {
                let count = u32::try_from(
                    fake.registrations
                        .lock()
                        .unwrap_or_else(PoisonError::into_inner)
                        .len(),
                )
                .unwrap_or(u32::MAX);
                if fake.fail_registration_at.load(Ordering::Acquire) == count + 1 {
                    return fail_reply("registration refused", out, cap, out_len);
                }
                fake.registrations
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner)
                    .push(payload);
                return reply_json(&json!({ "id": 101 + count }), out, cap, out_len);
            }
            if method == tools::METHOD_UNREGISTER_LISTENER {
                let id = payload
                    .get("id")
                    .and_then(Value::as_u64)
                    .unwrap_or_default();
                fake.unregistrations
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner)
                    .push(id);
                return reply_json(&json!({}), out, cap, out_len);
            }
        }
        "agent" => {
            if method == agent::METHOD_STATUS {
                return reply_json(
                    &json!({ "cancelPending": false, "status": "running" }),
                    out,
                    cap,
                    out_len,
                );
            }
            if method == agent::METHOD_LIVE {
                let id = payload
                    .get("sessionId")
                    .and_then(Value::as_str)
                    .unwrap_or_default();
                let live = fake
                    .live_children
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner)
                    .contains(id);
                return reply_json(&json!({ "live": live }), out, cap, out_len);
            }
            if method == agent::METHOD_INJECT {
                fake.injected
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner)
                    .push(payload);
                return reply_json(&json!({}), out, cap, out_len);
            }
            if method == agent::METHOD_STEER {
                fake.steered
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner)
                    .push(payload);
                return reply_json(&json!({}), out, cap, out_len);
            }
        }
        _ => {}
    }
    fail_reply(
        &format!("unexpected {service_name}.{method}"),
        out,
        cap,
        out_len,
    )
}

unsafe extern "C" fn fake_grant(
    host: *mut c_void,
    target: *const u8,
    target_len: usize,
    granted: *const u8,
    granted_len: usize,
) -> i32 {
    // SAFETY: host aliases the leaked FakeHost.
    let fake = unsafe { &*host.cast::<FakeHost>() };
    // SAFETY: both names follow the vtable contract.
    let target =
        unsafe { String::from_utf8_lossy(fr_host_link::read_host_slice(target, target_len)) }
            .into_owned();
    // SAFETY: granted is readable for granted_len bytes per the vtable contract.
    let granted =
        unsafe { String::from_utf8_lossy(fr_host_link::read_host_slice(granted, granted_len)) }
            .into_owned();
    fake.grants
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .push((target, granted));
    STATUS_OK
}

unsafe extern "C" fn fake_self_activation(
    _host: *mut c_void,
    out: *mut u8,
    cap: usize,
    out_len: *mut usize,
) -> i32 {
    reply_json(&json!({ "activation": 7 }), out, cap, out_len)
}

unsafe extern "C" fn fake_activation_alive(host: *mut c_void, _id: u64) -> i32 {
    // SAFETY: host aliases the leaked FakeHost.
    let fake = unsafe { &*host.cast::<FakeHost>() };
    if fake.alive.load(Ordering::Acquire) {
        STATUS_OK
    } else {
        dougong_abi::STATUS_INACTIVE
    }
}

fn host_exports(fake: &'static FakeHost) -> HostExports {
    HostExports {
        host_handle: std::ptr::from_ref(fake).cast_mut().cast::<c_void>(),
        require: fake_require,
        grant: fake_grant,
        self_activation: fake_self_activation,
        activation_alive: fake_activation_alive,
        ..fr_wire::vtable::inert_host_exports()
    }
}

fn temp_config(label: &str, value: &Value) -> PathBuf {
    let dir =
        std::env::temp_dir().join(format!("fr-hooks-bridge-{label}-{}", uuid::Uuid::new_v4()));
    std::fs::create_dir_all(&dir).expect("temp dir");
    let path = dir.join("hooks.json");
    std::fs::write(&path, value.to_string()).expect("hooks config written");
    path
}

fn setup_claude(fake: &'static FakeHost, hooks: &Value) -> BridgeState {
    let path = temp_config("claude", &json!({ "hooks": hooks }));
    let config = json!({ "config-path": path.to_string_lossy() });
    *setup_bridge(Dialect::ClaudeCode, host_exports(fake), &config).expect("bridge activates")
}

fn setup_codex(fake: &'static FakeHost, hooks: &Value) -> BridgeState {
    let path = temp_config("codex", &json!({ "hooks": hooks }));
    let config = json!({
        "config-path": path.to_string_lossy(),
        "model": "test-model"
    });
    *setup_bridge(Dialect::Codex, host_exports(fake), &config).expect("bridge activates")
}

fn shell_json(exit_code: i32, stdout: &str, stderr: &str) -> RawShellResult {
    RawShellResult {
        exit_code: Some(exit_code),
        stdout: stdout.to_owned(),
        stderr: stderr.to_owned(),
    }
}

fn wait_until(label: &str, predicate: impl Fn() -> bool) {
    let deadline = Instant::now() + Duration::from_secs(5);
    while Instant::now() < deadline {
        if predicate() {
            return;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    panic!("wait_until timed out: {label}");
}

#[test]
#[expect(
    clippy::too_many_lines,
    reason = "one scenario exercises the staged context, downstream decision, stdin payloads, and durable events"
)]
fn bridge_stages_session_start_context_and_appends_user_prompt_context() {
    let fake = FakeHost::new();
    fake.push_shell(shell_json(
        0,
        &json!({
            "hookSpecificOutput": {
                "hookEventName": "SessionStart",
                "additionalContext": "project uses tabs"
            }
        })
        .to_string(),
        "",
    ));
    fake.push_shell(shell_json(
        0,
        &json!({
            "hookSpecificOutput": {
                "hookEventName": "UserPromptSubmit",
                "additionalContext": "prompt note"
            }
        })
        .to_string(),
        "",
    ));
    let state = setup_claude(
        fake,
        &json!({
            "SessionStart": [{
                "matcher": "startup",
                "hooks": [{ "type": "command", "command": "start-hook" }]
            }],
            "UserPromptSubmit": [{
                "hooks": [{ "type": "command", "command": "prompt-hook" }]
            }]
        }),
    );
    let created = state
        .on_event(
            EV_AGENT_CREATED,
            json!({ "sessionId": "s1", "source": "startup" })
                .to_string()
                .as_bytes(),
            0,
        )
        .expect("agent/created handles");
    assert_eq!(created, EventReply::Reply(b"null".to_vec()));
    let pre_step = json!({
        "sessionId": "s1",
        "messages": [{
            "role": "user",
            "id": "m1",
            "content": [{ "type": "text", "text": "go" }],
            "source": { "kind": "user" }
        }],
        "turn": 1,
        "step": 1,
    });
    let reply = state
        .on_event(EV_PRE_STEP, pre_step.to_string().as_bytes(), 1)
        .expect("pre-step handles");
    let EventReply::Deferred(Some(effective)) = reply else {
        panic!("expected a transformed deferred payload: {reply:?}");
    };
    let effective_bytes = effective;
    let effective: Value =
        serde_json::from_slice(&effective_bytes).expect("effective payload json");
    let messages = effective["messages"].as_array().expect("messages array");
    assert_eq!(messages.len(), 2);
    assert_eq!(messages[0]["source"]["kind"], "hooks-claude-code");
    assert_eq!(messages[0]["content"][0]["text"], "project uses tabs");
    let decision_bytes = state
        .on_next(STATUS_OK, &effective_bytes)
        .expect("continuation builds the decision");
    let decision: Value = serde_json::from_slice(&decision_bytes).expect("decision json");
    assert_eq!(decision["kind"], "enter");
    let messages = decision["messages"].as_array().expect("decision messages");
    assert_eq!(messages.len(), 3);
    assert_eq!(messages[2]["source"]["kind"], "hooks-claude-code");
    assert_eq!(messages[2]["content"][0]["text"], "prompt note");

    let resolves = fake.shell_resolve_payloads();
    assert_eq!(resolves.len(), 2, "two hook commands ran");
    let start_stdin = resolves[0]["request"]["stdin"].as_str().expect("stdin");
    assert!(
        start_stdin.ends_with('\n'),
        "Claude stdin has a trailing newline"
    );
    let start_input: Value = serde_json::from_str(start_stdin.trim()).expect("start stdin json");
    assert_eq!(start_input["hook_event_name"], "SessionStart");
    assert_eq!(start_input["source"], "startup");
    assert_eq!(start_input["cwd"], "/repo");
    let prompt_stdin = resolves[1]["request"]["stdin"].as_str().expect("stdin");
    let prompt_input: Value = serde_json::from_str(prompt_stdin.trim()).expect("prompt stdin json");
    assert_eq!(prompt_input["hook_event_name"], "UserPromptSubmit");
    assert_eq!(prompt_input["turn_id"], Value::Null);
    assert!(
        prompt_input["prompt"]
            .as_str()
            .is_some_and(|text| text.contains("project uses tabs") && text.contains("go")),
        "UserPromptSubmit sees the staged context batch: {prompt_input}"
    );
    let appends = fake.appends();
    let kinds: Vec<&str> = appends.iter().map(|(_, kind, _)| kind.as_str()).collect();
    assert_eq!(kinds, vec!["hook/invoked", "hook/result"]);
    assert_eq!(appends[0].2["point"], "UserPromptSubmit");
    assert_eq!(appends[0].2["turn"], 1);
    assert_eq!(appends[1].2["decision"], "pass");
}

#[test]
#[expect(
    clippy::too_many_lines,
    reason = "one scenario binds the pre ask/deny and post context enter/exit frames end to end"
)]
fn bridge_maps_pre_tool_ask_deny_and_post_tool_context() {
    let fake = FakeHost::new();
    fake.push_shell(shell_json(
        0,
        &json!({
            "hookSpecificOutput": {
                "hookEventName": "PreToolUse",
                "permissionDecision": "ask",
                "permissionDecisionReason": "confirm"
            }
        })
        .to_string(),
        "",
    ));
    fake.push_shell(shell_json(2, "", ""));
    fake.push_shell(shell_json(
        0,
        &json!({
            "hookSpecificOutput": {
                "hookEventName": "PostToolUse",
                "additionalContext": "post note"
            }
        })
        .to_string(),
        "",
    ));
    let state = setup_claude(
        fake,
        &json!({
            "PreToolUse": [{
                "matcher": "bash",
                "hooks": [{ "type": "command", "command": "pre-hook" }]
            }],
            "PostToolUse": [{
                "matcher": "bash",
                "hooks": [{ "type": "command", "command": "post-hook" }]
            }]
        }),
    );
    let pre_enter = json!({
        "stage": "pre-execute",
        "leg": "enter",
        "token": 1,
        "call": {
            "token": 11,
            "call_id": "c1",
            "name": "bash",
            "arguments": { "command": "ls" },
            "agent": "s1"
        }
    });
    let ask = state
        .call(1, pre_enter.to_string().as_bytes())
        .expect("pre callback");
    let ask: Value = serde_json::from_slice(&ask).expect("ask reply");
    assert_eq!(ask["kind"], "final");
    assert_eq!(ask["decision"]["kind"], "ask");
    assert_eq!(ask["decision"]["reason"], "confirm");

    let deny = state
        .call(1, pre_enter.to_string().as_bytes())
        .expect("pre callback deny");
    let deny: Value = serde_json::from_slice(&deny).expect("deny reply");
    assert_eq!(deny["decision"]["kind"], "deny");
    assert_eq!(deny["decision"]["reason"], "blocked by PreToolUse hook");

    let post_enter = json!({
        "stage": "post-execute",
        "leg": "enter",
        "token": 5,
        "call": {
            "token": 11,
            "call_id": "c1",
            "name": "bash",
            "arguments": { "command": "ls" },
            "agent": "s1"
        },
        "result": {
            "kind": "success",
            "content": [{ "type": "text", "text": "ok" }]
        }
    });
    let delegate = state
        .call(2, post_enter.to_string().as_bytes())
        .expect("post callback");
    assert_eq!(delegate, br#"{"kind":"delegate"}"#);
    let post_exit = json!({
        "stage": "post-execute",
        "leg": "exit",
        "token": 5,
        "decision": {
            "kind": "accept",
            "content": null,
            "value": null,
            "additionalContexts": []
        }
    });
    let final_reply = state
        .call(2, post_exit.to_string().as_bytes())
        .expect("post exit callback");
    let final_reply: Value = serde_json::from_slice(&final_reply).expect("post reply");
    assert_eq!(final_reply["kind"], "final");
    let contexts = final_reply["decision"]["additionalContexts"]
        .as_array()
        .expect("context array");
    assert_eq!(contexts.len(), 1);
    assert_eq!(contexts[0]["source"]["kind"], "hooks-claude-code");
    assert_eq!(contexts[0]["content"][0]["text"], "post note");

    fake.push_shell(shell_json(2, "", ""));
    let post_block_enter = json!({
        "stage": "post-execute",
        "leg": "enter",
        "token": 6,
        "call": {
            "token": 12,
            "call_id": "c2",
            "name": "bash",
            "arguments": { "command": "pwd" },
            "agent": "s1"
        },
        "result": {
            "kind": "success",
            "content": [{ "type": "text", "text": "/repo" }]
        }
    });
    let block_reply = state
        .call(2, post_block_enter.to_string().as_bytes())
        .expect("post block callback");
    let block_reply: Value = serde_json::from_slice(&block_reply).expect("block reply json");
    assert_eq!(block_reply["kind"], "final");
    assert_eq!(block_reply["decision"]["kind"], "block");
    assert_eq!(
        block_reply["decision"]["feedback"][0]["text"],
        "blocked by PostToolUse hook"
    );
    assert_eq!(block_reply["decision"]["additionalContexts"], json!([]));

    let resolves = fake.shell_resolve_payloads();
    assert_eq!(resolves.len(), 4);
    let post_input: Value = serde_json::from_str(
        resolves[2]["request"]["stdin"]
            .as_str()
            .expect("stdin")
            .trim(),
    )
    .expect("post stdin json");
    assert_eq!(post_input["hook_event_name"], "PostToolUse");
    assert_eq!(post_input["tool_input"]["command"], "ls");
    assert_eq!(post_input["tool_response"], "ok");
    let appends = fake.appends();
    let pre_events: Vec<&Value> = appends
        .iter()
        .filter(|(_, kind, data)| kind == "hook/invoked" && data["point"] == "PreToolUse")
        .map(|(_, _, data)| data)
        .collect();
    assert_eq!(pre_events.len(), 2);
    assert_eq!(pre_events[0]["matcher"], "bash");
    assert_eq!(pre_events[0]["turn"], 1);
    let post_results: Vec<&Value> = appends
        .iter()
        .filter(|(_, kind, data)| kind == "hook/result" && data["point"] == "PostToolUse")
        .map(|(_, _, data)| data)
        .collect();
    assert_eq!(post_results.len(), 2);
    assert_eq!(post_results[0]["decision"], "pass");
    assert_eq!(post_results[1]["decision"], "block");
}

#[test]
fn bridge_subagent_start_injects_context_and_stop_runs_detached() {
    let fake = FakeHost::new();
    fake.live_children
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .insert("child-1".to_owned());
    fake.push_shell(shell_json(
        0,
        &json!({
            "hookSpecificOutput": {
                "hookEventName": "SubagentStart",
                "additionalContext": "child guidance"
            }
        })
        .to_string(),
        "",
    ));
    fake.push_shell(shell_json(0, "", ""));
    let state = setup_claude(
        fake,
        &json!({
            "SubagentStart": [{
                "hooks": [{ "type": "command", "command": "sub-start" }]
            }],
            "SubagentStop": [{
                "hooks": [{ "type": "command", "command": "sub-stop" }]
            }]
        }),
    );
    let start_reply = state
        .on_event(
            EV_SUBAGENT_START,
            json!({ "runId": "r1", "id": "child-1", "provider": "inproc", "local": true, "parent": "parent-1" })
                .to_string()
                .as_bytes(),
            0,
        )
        .expect("subagent start handles");
    assert_eq!(start_reply, EventReply::Reply(b"null".to_vec()));
    wait_until("SubagentStart inject lands", || {
        !fake
            .injected
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .is_empty()
    });
    let injected = fake
        .injected
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .clone();
    assert_eq!(injected[0]["sessionId"], "child-1");
    assert_eq!(
        injected[0]["message"]["source"]["kind"],
        "hooks-claude-code"
    );
    assert_eq!(
        injected[0]["message"]["content"][0]["text"],
        "child guidance"
    );

    let end_reply = state
        .on_event(
            EV_SUBAGENT_END,
            json!({ "runId": "r2", "id": "child-1", "provider": "inproc", "local": true, "parent": "parent-1", "stopReason": "completed" })
                .to_string()
                .as_bytes(),
            0,
        )
        .expect("subagent end handles");
    assert_eq!(end_reply, EventReply::Reply(b"null".to_vec()));
    wait_until("SubagentStop hook executes", || {
        fake.calls().into_iter().any(|(service, method, payload)| {
            service == shell::SERVICE_NAME
                && method == shell::METHOD_RESOLVE
                && payload
                    .pointer("/request/stdin")
                    .and_then(Value::as_str)
                    .is_some_and(|stdin| stdin.contains("SubagentStop"))
        })
    });
    let resolves = fake.shell_resolve_payloads();
    let stop_input: Value = serde_json::from_str(
        resolves
            .last()
            .and_then(|payload| payload.pointer("/request/stdin"))
            .and_then(Value::as_str)
            .expect("stop stdin")
            .trim(),
    )
    .expect("stop stdin json");
    assert_eq!(stop_input["hook_event_name"], "SubagentStop");
    assert_eq!(stop_input["session_id"], "child-1");
    assert_eq!(stop_input["agent_id"], "child-1");
    assert_eq!(stop_input["agent_type"], "general-purpose");
    assert_eq!(stop_input["stop_hook_active"], false);
    assert_eq!(stop_input["cwd"], "/repo");
    state.shutdown();
}

#[test]
fn bridge_codex_payloads_stamp_model_turn_and_plain_stdout_context() {
    let fake = FakeHost::new();
    fake.push_shell(shell_json(0, "session preamble\n", ""));
    fake.push_shell(shell_json(0, "{}", ""));
    let state = setup_codex(
        fake,
        &json!({
            "SessionStart": [{
                "hooks": [{ "type": "command", "command": "codex-start" }]
            }],
            "PreToolUse": [{
                "matcher": "bash",
                "hooks": [{ "type": "command", "command": "codex-pre" }]
            }]
        }),
    );
    state
        .on_event(
            EV_AGENT_CREATED,
            json!({ "sessionId": "s1", "source": "resume" })
                .to_string()
                .as_bytes(),
            0,
        )
        .expect("agent/created handles");
    let pre_step = json!({
        "sessionId": "s1",
        "messages": [{
            "role": "user",
            "id": "m1",
            "content": [{ "type": "text", "text": "go" }],
            "source": { "kind": "user" }
        }],
        "turn": 1,
        "step": 1,
    });
    let reply = state
        .on_event(EV_PRE_STEP, pre_step.to_string().as_bytes(), 1)
        .expect("pre-step handles");
    let EventReply::Deferred(Some(effective_bytes)) = reply else {
        panic!("expected transformed deferred payload: {reply:?}");
    };
    let decision = state
        .on_next(STATUS_OK, &effective_bytes)
        .expect("continuation");
    let decision: Value = serde_json::from_slice(&decision).expect("decision json");
    assert_eq!(
        decision["messages"][0]["content"][0]["text"],
        "session preamble"
    );
    assert_eq!(decision["messages"][0]["source"]["kind"], "hooks-codex");

    let pre_enter = json!({
        "stage": "pre-execute",
        "leg": "enter",
        "token": 1,
        "call": {
            "token": 11,
            "call_id": "c1",
            "name": "bash",
            "arguments": { "command": "ls" },
            "agent": "s1"
        }
    });
    let reply = state
        .call(1, pre_enter.to_string().as_bytes())
        .expect("pre callback");
    assert_eq!(reply, br#"{"kind":"delegate"}"#);
    let resolves = fake.shell_resolve_payloads();
    assert_eq!(resolves.len(), 2);
    let start_stdin = resolves[0]["request"]["stdin"].as_str().expect("stdin");
    assert!(
        !start_stdin.ends_with('\n'),
        "Codex stdin has no trailing newline"
    );
    let start_input: Value = serde_json::from_str(start_stdin).expect("start stdin json");
    assert_eq!(start_input["source"], "resume");
    assert_eq!(start_input["model"], "test-model");
    assert_eq!(start_input["permission_mode"], "default");
    assert_eq!(start_input["transcript_path"], Value::Null);
    let pre_input: Value =
        serde_json::from_str(resolves[1]["request"]["stdin"].as_str().expect("stdin"))
            .expect("pre stdin json");
    assert_eq!(pre_input["hook_event_name"], "PreToolUse");
    assert_eq!(pre_input["turn_id"], "1");
    assert_eq!(pre_input["tool_input"], json!({ "command": "ls" }));
    assert_eq!(pre_input["model"], "test-model");
}

#[test]
fn bridge_cancellation_probe_kills_and_removes_the_hook_job() {
    let fake = FakeHost::new();
    fake.push_shell(shell_json(0, "{}", ""));
    let state = setup_claude(
        fake,
        &json!({
            "PreToolUse": [{
                "matcher": "bash",
                "hooks": [{ "type": "command", "command": "pre-hook" }]
            }]
        }),
    );
    fake.tools_aborted.store(true, Ordering::Release);
    let pre_enter = json!({
        "stage": "pre-execute",
        "leg": "enter",
        "token": 1,
        "call": {
            "token": 11,
            "call_id": "c1",
            "name": "bash",
            "arguments": { "command": "ls" },
            "agent": "s1"
        }
    });
    let reply = state
        .call(1, pre_enter.to_string().as_bytes())
        .expect("cancelled hook still answers");
    assert_eq!(reply, br#"{"kind":"delegate"}"#);
    let calls = fake.calls();
    assert!(
        calls.iter().any(|(service, method, _)| {
            service == jobs::SERVICE_NAME && *method == jobs::METHOD_KILL
        }),
        "the cancellation probe kills the running job: {calls:?}"
    );
    assert!(
        calls.iter().any(|(service, method, _)| {
            service == jobs::SERVICE_NAME && *method == jobs::METHOD_REMOVE
        }),
        "the settled hook job is removed: {calls:?}"
    );
}

#[test]
fn bridge_load_failure_is_inactive_and_preserves_the_waterfall_identity() {
    let fake = FakeHost::new();
    let config = json!({ "config-path": "/nonexistent/fr-hooks/hooks.json" });
    let state = setup_bridge(Dialect::Codex, host_exports(fake), &config).expect("activates");
    assert!(
        fake.registrations
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .is_empty(),
        "inactive config registers no tools callbacks"
    );
    let payload = json!({
        "sessionId": "s1",
        "messages": [{
            "role": "user",
            "id": "m1",
            "content": [{ "type": "text", "text": "go" }],
            "source": { "kind": "user" }
        }],
        "turn": 1,
        "step": 1,
    });
    let bytes = payload.to_string().into_bytes();
    let deferred = state
        .on_event(EV_PRE_STEP, &bytes, 1)
        .expect("inactive pre-step passes through");
    assert_eq!(deferred, EventReply::Deferred(None));
    assert_eq!(state.on_next(STATUS_OK, &bytes).expect("echo"), bytes);
    let direct = state
        .on_event(EV_PRE_STEP, &bytes, 0)
        .expect("inactive pre-step with no continuation");
    assert_eq!(direct, EventReply::Reply(bytes));
    assert!(
        fake.appends().is_empty(),
        "inactive bridge appends no hook events"
    );
}

#[test]
fn bridge_disposal_of_stale_pending_pre_step_does_not_deadlock() {
    let fake = FakeHost::new();
    fake.push_shell(shell_json(
        0,
        &json!({
            "hookSpecificOutput": {
                "hookEventName": "UserPromptSubmit",
                "additionalContext": "prompt note"
            }
        })
        .to_string(),
        "",
    ));
    let state = setup_claude(
        fake,
        &json!({
            "UserPromptSubmit": [{
                "hooks": [{ "type": "command", "command": "prompt-hook" }]
            }]
        }),
    );
    let pre_step = json!({
        "sessionId": "s1",
        "messages": [{
            "role": "user",
            "id": "m1",
            "content": [{ "type": "text", "text": "go" }],
            "source": { "kind": "user" }
        }],
        "turn": 1,
        "step": 1,
    });
    let bytes = pre_step.to_string().into_bytes();
    let reply = state
        .on_event(EV_PRE_STEP, &bytes, 1)
        .expect("pre-step handles");
    assert_eq!(reply, EventReply::Deferred(None));
    // The downstream chain never settled: disposal must not deadlock on the
    // stale pending continuation and must drop its context.
    let disposed = state
        .on_event(EV_SESSION_DISPOSED, br#"{"sessionId":"s1"}"#, 0)
        .expect("disposal handles");
    assert_eq!(disposed, EventReply::Reply(b"null".to_vec()));
    let settled = state
        .on_next(STATUS_OK, &bytes)
        .expect("continuation settles");
    assert_eq!(settled, bytes, "the stale context is dropped");
}

#[test]
fn bridge_stale_pre_step_context_does_not_leak_into_the_next_invocation() {
    let fake = FakeHost::new();
    fake.push_shell(shell_json(
        0,
        &json!({
            "hookSpecificOutput": {
                "hookEventName": "UserPromptSubmit",
                "additionalContext": "session-a note"
            }
        })
        .to_string(),
        "",
    ));
    fake.push_shell(shell_json(0, "{}", ""));
    let state = setup_claude(
        fake,
        &json!({
            "UserPromptSubmit": [{
                "hooks": [{ "type": "command", "command": "prompt-hook" }]
            }]
        }),
    );
    let first = json!({
        "sessionId": "a",
        "messages": [{
            "role": "user",
            "id": "m1",
            "content": [{ "type": "text", "text": "go" }],
            "source": { "kind": "user" }
        }],
        "turn": 1,
        "step": 1,
    });
    let first_bytes = first.to_string().into_bytes();
    let reply = state
        .on_event(EV_PRE_STEP, &first_bytes, 1)
        .expect("first pre-step handles");
    assert_eq!(reply, EventReply::Deferred(None));

    // The first downstream chain failed, so its continuation never ran.
    let second = json!({
        "sessionId": "b",
        "messages": [{
            "role": "user",
            "id": "m2",
            "content": [{ "type": "text", "text": "again" }],
            "source": { "kind": "user" }
        }],
        "turn": 1,
        "step": 1,
    });
    let second_bytes = second.to_string().into_bytes();
    let reply = state
        .on_event(EV_PRE_STEP, &second_bytes, 1)
        .expect("second pre-step handles");
    assert_eq!(reply, EventReply::Deferred(None));
    let settled = state
        .on_next(STATUS_OK, &second_bytes)
        .expect("second continuation settles");
    assert_eq!(
        settled, second_bytes,
        "session A's context is not injected into session B"
    );
}

#[test]
fn bridge_setup_failure_unregisters_registered_tools_listeners() {
    let fake = FakeHost::new();
    fake.fail_registration_at.store(2, Ordering::Release);
    let path = temp_config("rollback", &json!({ "hooks": {} }));
    let config = json!({ "config-path": path.to_string_lossy() });
    assert!(
        setup_bridge(Dialect::ClaudeCode, host_exports(fake), &config).is_none(),
        "the second registration failure refuses activation"
    );
    let unregistered = fake
        .unregistrations
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .clone();
    assert_eq!(unregistered, vec![101], "the first listener is rolled back");
}

#[test]
fn bridge_wait_fault_cancels_the_running_hook_job() {
    let fake = FakeHost::new();
    fake.push_shell(shell_json(0, "{}", ""));
    let state = setup_claude(
        fake,
        &json!({
            "PreToolUse": [{
                "matcher": "bash",
                "hooks": [{ "type": "command", "command": "pre-hook" }]
            }]
        }),
    );
    fake.fail_wait_once.store(true, Ordering::Release);
    let pre_enter = json!({
        "stage": "pre-execute",
        "leg": "enter",
        "token": 1,
        "call": {
            "token": 11,
            "call_id": "c1",
            "name": "bash",
            "arguments": { "command": "ls" },
            "agent": "s1"
        }
    });
    let reply = state
        .call(1, pre_enter.to_string().as_bytes())
        .expect("a wait fault degrades to a non-blocking outcome");
    assert_eq!(reply, br#"{"kind":"delegate"}"#);
    let calls = fake.calls();
    assert!(
        calls.iter().any(|(service, method, payload)| {
            service == jobs::SERVICE_NAME
                && *method == jobs::METHOD_KILL
                && payload["reason"] == "hook aborted"
        }),
        "the wait fault cancels the running job: {calls:?}"
    );
}
