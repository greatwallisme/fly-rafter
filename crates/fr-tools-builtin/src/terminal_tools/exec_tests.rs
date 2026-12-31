use super::{
    BAKED_MAX_RESULT_BYTES, execute_close, execute_list, execute_open, execute_read, execute_send,
    execute_signal, finalize_terminal_content, present_call_close, present_call_list,
    present_call_open, present_call_read, present_call_send, present_call_signal,
    present_result_send, presentation_meta_send, render_close, render_list_value, render_open,
    render_read_value, render_send_value, render_signal,
};
use crate::tools::Seams;
use serde_json::{Value, json};
use std::sync::Mutex;

/// The scripted terminals band: recorded calls plus canned replies.
#[derive(Default)]
struct FakeTerminals {
    calls: Mutex<Vec<String>>,
    unsettled_waits: std::sync::atomic::AtomicUsize,
    background_limit: Mutex<Option<u64>>,
}

impl FakeTerminals {
    fn record(&self, word: &str) {
        self.calls
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .push(word.to_owned());
    }

    fn call_words(&self) -> Vec<String> {
        self.calls
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clone()
    }
}

impl crate::tools::TerminalSeams for FakeTerminals {
    fn spawn(&self, owner: &str, spec: &Value) -> Result<Value, String> {
        self.record("spawn");
        Ok(json!({
            "sessionId": "pty-1",
            "type": spec.get("type").cloned().unwrap_or(Value::Null),
            "status": { "kind": "running" },
            "motd": "welcome",
            "owner": owner,
            "cwd": spec.get("cwd").cloned().unwrap_or(Value::Null),
        }))
    }

    fn start_send(
        &self,
        _owner: &str,
        _id: &str,
        _text: &str,
        _submit: bool,
    ) -> Result<Value, String> {
        self.record("startSend");
        Ok(json!({}))
    }

    fn send_wait(&self, _owner: &str, _id: &str, _timeout_ms: u64) -> Result<Value, String> {
        let remaining = self
            .unsettled_waits
            .fetch_sub(1, std::sync::atomic::Ordering::SeqCst);
        if remaining <= 1 {
            Ok(json!({
                "settled": true,
                "viewport": "out\n",
                "waitReason": "inferred_idle",
                "sessionStatus": { "kind": "running" },
                "truncated": false,
            }))
        } else {
            Ok(json!({ "settled": false }))
        }
    }

    fn send_cancel(&self, _owner: &str, _id: &str) -> Result<Value, String> {
        self.record("sendCancel");
        Ok(json!({ "cancelled": true }))
    }

    fn send_read(&self, _owner: &str, _id: &str) -> Result<Value, String> {
        self.record("sendRead");
        Ok(json!({ "delta": "delta-text", "truncated": false }))
    }

    fn read(
        &self,
        _owner: &str,
        _id: &str,
        _offset: Option<u64>,
        _count: Option<u64>,
    ) -> Result<Value, String> {
        self.record("read");
        Ok(json!({
            "text": "page",
            "totalLines": 1,
            "lineBegin": 0,
            "lineEnd": 1,
            "truncated": false,
        }))
    }

    fn signal(&self, _owner: &str, _id: &str, signal: &str) -> Result<Value, String> {
        self.record("signal");
        Ok(json!({ "delivered": true, "targetPgid": 4242, "signal": signal }))
    }

    fn kill(&self, _owner: &str, _id: &str, reason: &str) -> Result<Value, String> {
        self.record("kill");
        Ok(json!({ "closed": true, "reason": reason }))
    }

    fn list(&self, owner: &str) -> Result<Value, String> {
        self.record("list");
        Ok(json!({ "sessions": [{
        "sessionId": "pty-1",
        "type": "shell",
        "status": { "kind": "running" },
        "owner": owner,
    }] }))
    }

    fn send_background(&self, payload: &Value) -> Result<Value, String> {
        self.record("sendBackground");
        *self
            .background_limit
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner) =
            payload.get("outputLimitBytes").and_then(Value::as_u64);
        let label = payload
            .get("label")
            .and_then(Value::as_str)
            .unwrap_or_default();
        Ok(json!({ "jobId": format!("job-{label}") }))
    }
}

/// The scripted seam set: the terminals face rides; everything
/// else is the not-reached stub set.
#[derive(Default)]
struct FakeSeams {
    terminals: FakeTerminals,
}

impl crate::tools::PolicySeam for FakeSeams {
    fn resolve_policy(&self, _session: Option<&str>) -> Result<Option<Value>, String> {
        Ok(None)
    }
}

impl crate::tools::ApprovalSeam for FakeSeams {
    fn request(&self, _ask: &fr_sandbox::escalation::EscalationAsk) -> Result<String, String> {
        Err("not reached".to_owned())
    }
}

impl Seams for FakeSeams {
    fn terminals(&self) -> Option<&dyn crate::tools::TerminalSeams> {
        Some(&self.terminals)
    }

    fn policy(&self) -> &dyn crate::tools::PolicySeam {
        self
    }

    fn approval(&self) -> &dyn crate::tools::ApprovalSeam {
        self
    }

    fn attachments(&self) -> Option<&dyn crate::tools::AttachmentSeam> {
        None
    }

    fn llm(&self) -> Option<&dyn crate::tools::LlmSeam> {
        None
    }

    fn route_header(&self) -> Option<&dyn crate::tools::RouteHeaderSeam> {
        None
    }

    fn shell_resolve(&self, _shell: &str, _request: &Value) -> Result<Value, String> {
        Err("not reached".to_owned())
    }

    fn shell_start(
        &self,
        _shell: &str,
        _spec: &Value,
        _command: &str,
        _owner: Option<&str>,
        _call_id: &str,
        _root_call_id: &str,
        _escalation_modes: &[&str],
    ) -> Result<(String, String), String> {
        Err("not reached".to_owned())
    }

    fn shell_result(&self, _job_id: &str) -> Result<Value, String> {
        Err("not reached".to_owned())
    }

    fn jobs_wait(
        &self,
        _id: &str,
        _timeout_ms: f64,
        _caller: Option<&str>,
    ) -> Result<Value, String> {
        Err("not reached".to_owned())
    }

    fn jobs_read(&self, _id: &str, _caller: Option<&str>) -> Result<Value, String> {
        Err("not reached".to_owned())
    }

    fn jobs_list(&self, _caller: Option<&str>) -> Result<Value, String> {
        Err("not reached".to_owned())
    }

    fn jobs_get(&self, _id: &str, _caller: Option<&str>) -> Result<Value, String> {
        Err("not reached".to_owned())
    }

    fn jobs_kill(
        &self,
        _id: &str,
        _caller: Option<&str>,
        _reason: Option<&str>,
    ) -> Result<String, String> {
        Err("not reached".to_owned())
    }

    fn jobs_remove(&self, _id: &str, _caller: Option<&str>) -> Result<(), String> {
        Err("not reached".to_owned())
    }

    fn working_directory_ensure(&self, agent: &str) -> Result<String, String> {
        Ok(format!("/ws/{agent}"))
    }

    fn working_directory_set(&self, _agent: &str, _path: &str) -> Result<String, String> {
        Ok("/ws".to_owned())
    }

    fn shell_env_collect(
        &self,
        _agent: Option<&str>,
    ) -> Result<crate::shell_env::FrozenEnv, String> {
        Err("not reached".to_owned())
    }

    fn subprocess_spawn(&self, _spec: &Value) -> Result<String, String> {
        Err("not reached".to_owned())
    }

    fn subprocess_read(&self, _handle: &str, _stream: &str, _from: u64) -> Result<Value, String> {
        Err("not reached".to_owned())
    }

    fn subprocess_wait(&self, _handle: &str, _timeout_ms: f64) -> Result<Value, String> {
        Err("not reached".to_owned())
    }

    fn subprocess_dispose(&self, _handle: &str) -> Result<(), String> {
        Err("not reached".to_owned())
    }

    fn subprocess_resolve_executable(&self, _command: &str) -> Result<String, String> {
        Err("not reached".to_owned())
    }

    fn spill_store_save_text(&self, _save: &Value) -> Result<Option<Value>, String> {
        Err("not reached".to_owned())
    }
}

fn call(arguments: &Value) -> Value {
    json!({
        "agent": "agent-1",
        "arguments": arguments,
        "callId": "call-1",
        "rootCallId": "root-1",
    })
}

/// The open body: the type gate, the ensure+resolve cwd join, and
/// the spawned snapshot passthrough.
#[test]
fn open_body_resolves_the_cwd_and_spawns() {
    let seams = FakeSeams::default();
    let failure = execute_open(&seams, &call(&json!({ "type": "" }))).unwrap_err();
    assert_eq!(failure.message, "type must be a non-empty string");
    let no_agent = execute_open(&seams, &json!({ "arguments": { "type": "shell" } })).unwrap_err();
    assert_eq!(
        no_agent.message,
        "terminal tools require an initiating agent"
    );
    let value = execute_open(
        &seams,
        &call(&json!({ "type": "shell", "name": "main", "cwd": "sub" })),
    )
    .expect("the spawn lands");
    assert_eq!(value["sessionId"], json!("pty-1"));
    assert_eq!(
        value["cwd"],
        json!("/ws/agent-1/sub"),
        "the relative cwd joins"
    );
    let absolute = execute_open(&seams, &call(&json!({ "type": "shell", "cwd": "/abs" })))
        .expect("the absolute spawn lands");
    assert_eq!(absolute["cwd"], json!("/abs"), "the absolute cwd wins");
    assert!(seams.terminals.call_words().contains(&"spawn".to_owned()));
}

/// The send body: the empty-session gate, the background job
/// acknowledgement, and the sliced foreground wait.
#[test]
fn send_body_runs_both_arms() {
    let seams = FakeSeams::default();
    let failure =
        execute_send(&seams, &call(&json!({ "sessionId": "", "text": "x" }))).unwrap_err();
    assert_eq!(failure.message, "sessionId must be a non-empty string");
    let value = execute_send(
        &seams,
        &call(&json!({
            "sessionId": "pty-1",
            "text": "ls",
            "run_in_background": true,
        })),
    )
    .expect("the background send lands");
    assert_eq!(
        value,
        json!({ "kind": "background", "jobId": "job-pty-1: ls" })
    );
    assert!(
        seams
            .terminals
            .call_words()
            .contains(&"sendBackground".to_owned())
    );
    // The foreground arm: one unsettled slice then the settled one.
    seams
        .terminals
        .unsettled_waits
        .store(2, std::sync::atomic::Ordering::SeqCst);
    let value = execute_send(
        &seams,
        &call(&json!({ "sessionId": "pty-1", "text": "ls" })),
    )
    .expect("the foreground send settles");
    assert_eq!(value["kind"], json!("foreground"));
    assert_eq!(value["viewport"], json!("out\n"));
    assert_eq!(value["waitReason"], json!("inferred_idle"));
}

/// The row config gates the background send arm and drives the
/// background job's output cap.
#[test]
fn send_body_honors_the_terminal_config() {
    use super::{TerminalConfig, execute_send_with_config};
    let seams = FakeSeams::default();
    let background = call(&json!({
        "sessionId": "pty-1",
        "text": "sleep 10",
        "run_in_background": true,
    }));
    let disabled = TerminalConfig {
        enable_run_in_background: false,
        max_result_bytes: 512,
    };
    let failure = execute_send_with_config(&seams, &background, &disabled).unwrap_err();
    assert_eq!(
        failure.message,
        "background terminal sends are disabled by tool-terminal configuration"
    );
    assert!(
        !seams
            .terminals
            .call_words()
            .contains(&"sendBackground".to_owned())
    );
    let enabled = TerminalConfig {
        enable_run_in_background: true,
        max_result_bytes: 512,
    };
    execute_send_with_config(&seams, &background, &enabled).expect("background send lands");
    assert_eq!(
        *seams
            .terminals
            .background_limit
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner),
        Some(512)
    );
}

/// The configured result cap reaches the finalize and render faces.
#[test]
fn result_cap_reaches_finalize_and_render() {
    use super::{
        TerminalConfig, finalize_terminal_content_with, render_list_value_with_config,
        render_open_with_config, render_read_value_with_config, render_send_value_with_config,
    };
    let config = TerminalConfig {
        enable_run_in_background: true,
        max_result_bytes: 64,
    };
    let call = json!({ "name": "terminal_read" });
    let result = json!({
        "content": [{ "type": "text", "text": "x".repeat(200) }],
    });
    let content =
        finalize_terminal_content_with(&call, &result, config.max_result_bytes).expect("bounds");
    let text = content[0]["text"].as_str().expect("text");
    assert_eq!(text.len(), 64);
    assert!(text.ends_with("\n[output truncated]"));
    let read = render_read_value_with_config(
        &json!({}),
        &json!({
            "text": "y".repeat(200),
            "totalLines": 1,
            "lineBegin": 0,
            "lineEnd": 1,
            "truncated": false,
        }),
        &config,
    );
    assert!(read[0]["text"].as_str().expect("read text").len() <= 64 + 64);
    let open = render_open_with_config(
        &json!({}),
        &json!({
            "sessionId": "pty-1",
            "type": "shell",
            "status": { "kind": "running" },
            "motd": "z".repeat(200),
        }),
        &config,
    );
    assert!(open[0]["text"].as_str().expect("open text").len() <= 64 + 64);
    let send = render_send_value_with_config(
        &json!({}),
        &json!({
            "kind": "foreground",
            "viewport": "v".repeat(200),
            "waitReason": "inferred_idle",
            "sessionStatus": { "kind": "running" },
            "truncated": false,
        }),
        &config,
    );
    assert!(send[0]["text"].as_str().expect("send text").len() <= 64 + 64);
    let list = render_list_value_with_config(
        &json!({}),
        &json!([{
            "sessionId": "pty-1",
            "type": "shell",
            "status": { "kind": "running" },
            "name": "n".repeat(200),
        }]),
        &config,
    );
    assert!(list[0]["text"].as_str().expect("list text").len() <= 64 + 64);
}

/// The read, signal, close, and list bodies pass the wire reply
/// through with the outcome vocabulary.
#[test]
fn read_signal_close_list_bodies_project_the_replies() {
    let seams = FakeSeams::default();
    let value = execute_read(&seams, &call(&json!({ "sessionId": "pty-1", "count": 5 })))
        .expect("the read lands");
    assert_eq!(value["text"], json!("page"));
    let value = execute_signal(
        &seams,
        &call(&json!({ "sessionId": "pty-1", "signal": "SIGINT" })),
    )
    .expect("the signal lands");
    assert_eq!(value["delivered"], json!(true));
    let value =
        execute_close(&seams, &call(&json!({ "sessionId": "pty-1" }))).expect("the close lands");
    assert_eq!(value, json!({ "sessionId": "pty-1", "outcome": "closed" }));
    let value = execute_list(&seams, &call(&json!({}))).expect("the list lands");
    assert_eq!(value.as_array().map(Vec::len), Some(1));
    assert!(seams.terminals.call_words().contains(&"kill".to_owned()));
}

/// The pending-call cards ride the dsh shapes (all six).
#[test]
fn present_call_cards_match_the_shapes() {
    assert_eq!(
        present_call_open(&json!({ "type": "shell", "name": "main" })),
        json!({ "card": "generic", "title": "Open terminal main", "kind": "execute" })
    );
    assert_eq!(
        present_call_open(&json!({ "type": "shell" })),
        json!({ "card": "generic", "title": "Open terminal shell", "kind": "execute" })
    );
    assert_eq!(
        present_call_send(&json!({
            "sessionId": "pty-1",
            "text": "hi",
            "run_in_background": true,
        })),
        json!({
            "card": "generic",
            "title": "Send to terminal pty-1 in background",
            "kind": "execute",
            "rawInput": "hi",
        })
    );
    assert_eq!(
        present_call_send(&json!({ "sessionId": "pty-1", "text": "" })),
        json!({
            "card": "terminal",
            "title": "(send input)",
            "description": "Terminal pty-1",
        })
    );
    assert_eq!(
        present_call_read(&json!({ "sessionId": "pty-1" }))["title"],
        json!("Read terminal pty-1")
    );
    assert_eq!(
        present_call_signal(&json!({ "sessionId": "pty-1" }))["title"],
        json!("Signal terminal pty-1")
    );
    assert_eq!(
        present_call_close(&json!({ "sessionId": "pty-1" }))["kind"],
        json!("delete")
    );
    assert_eq!(
        present_call_list()["title"],
        json!("List terminal sessions")
    );
}

/// The send result presentation: the background arm and errors
/// stay unpresented; the text rides the terminal card.
#[test]
fn send_present_result_and_meta_dual_arms() {
    let result = json!({
        "content": [{ "type": "text", "text": "rendered" }],
    });
    assert_eq!(
        present_result_send(&json!({ "run_in_background": true }), &result),
        None
    );
    assert_eq!(
        present_result_send(&json!({}), &json!({ "isError": true })),
        None
    );
    assert_eq!(
        present_result_send(&json!({}), &result),
        Some(json!({ "card": "terminal", "output": "rendered" }))
    );
    let foreground = json!({
        "kind": "foreground",
        "viewport": "v",
        "waitReason": "timeout",
        "sessionStatus": { "kind": "running" },
        "truncated": false,
    });
    assert_eq!(
        presentation_meta_send(&json!({}), &foreground),
        json!({
            "viewport": "v",
            "waitReason": "timeout",
            "sessionStatus": { "kind": "running" },
            "truncated": false,
        })
    );
    assert_eq!(
        presentation_meta_send(&json!({}), &json!({ "kind": "background", "jobId": "j" })),
        Value::Null
    );
}

/// The renders compose over the shared bounding vocabulary.
#[test]
fn renders_compose_the_dsh_templates() {
    let spawn = json!({
        "sessionId": "pty-1",
        "type": "shell",
        "status": { "kind": "running" },
        "motd": "hi",
    });
    let blocks = render_open(&json!({}), &spawn);
    assert!(
        blocks[0]["text"]
            .as_str()
            .expect("text")
            .starts_with("started terminal session pty-1 [type: shell]\nhi")
    );
    let foreground = json!({
        "kind": "foreground",
        "viewport": "",
        "waitReason": "stdin_read",
        "sessionStatus": { "kind": "running" },
        "truncated": false,
    });
    let blocks = render_send_value(&json!({}), &foreground);
    assert_eq!(
        blocks[0]["text"],
        json!("(no new output)\n[wait: stdin_read]\n[session: running]")
    );
    let background = json!({ "kind": "background", "jobId": "job-1" });
    let blocks = render_send_value(&json!({}), &background);
    assert_eq!(blocks[0]["text"], json!("started background job job-1"));
    let page = json!({
        "text": "body",
        "totalLines": 3,
        "lineBegin": 1,
        "lineEnd": 2,
        "truncated": false,
    });
    let blocks = render_read_value(&json!({}), &page);
    assert_eq!(blocks[0]["text"], json!("body\n[lines: 1-2 of 3]"));
    let blocks = render_signal(&json!({ "signal": "SIGINT" }), &json!({ "targetPgid": 9 }));
    assert_eq!(
        blocks[0]["text"],
        json!("delivered SIGINT to foreground process group 9")
    );
    let blocks = render_close(
        &json!({}),
        &json!({ "sessionId": "pty-1", "outcome": "closed" }),
    );
    assert_eq!(blocks[0]["text"], json!("closed terminal session pty-1"));
    let blocks = render_close(
        &json!({}),
        &json!({ "sessionId": "pty-1", "outcome": "already-closing" }),
    );
    assert_eq!(
        blocks[0]["text"],
        json!("terminal session pty-1 was already closing")
    );
    let blocks = render_list_value(
        &json!({}),
        &json!([{
            "sessionId": "pty-1",
            "type": "shell",
            "status": { "kind": "running" },
        }]),
    );
    assert!(
        blocks[0]["text"]
            .as_str()
            .expect("text")
            .starts_with("pty-1 [shell] running")
    );
}

/// The shared finalize bounds one complete text block for the six
/// names and passes everything else through.
#[test]
fn finalize_bounds_only_the_family() {
    let call = json!({ "name": "terminal_read" });
    let result = json!({
        "content": [{ "type": "text", "text": "x".repeat(BAKED_MAX_RESULT_BYTES + 10) }],
    });
    let content = finalize_terminal_content(&call, &result).expect("the family bounds");
    let text = content[0]["text"].as_str().expect("text");
    assert_eq!(text.len(), BAKED_MAX_RESULT_BYTES);
    assert!(text.ends_with("\n[output truncated]"));
    assert_eq!(
        finalize_terminal_content(&json!({ "name": "bash" }), &result),
        None,
        "the plain shell tool rides its own cap family"
    );
    let multi = json!({
        "content": [
            { "type": "text", "text": "a" },
            { "type": "text", "text": "b" },
        ],
    });
    assert_eq!(finalize_terminal_content(&call, &multi), None);
}
