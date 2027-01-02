use std::sync::Arc;
use std::time::Duration;

use serde_json::{Value, json};

use super::{Server, safe_positive_integer};

/// The recorded service calls shared by the scripted-link tests.
type Calls = Arc<std::sync::Mutex<Vec<(String, u32, Value)>>>;
use crate::config::Config;
use crate::engine::Connection;
use crate::link::ScriptedLink;

/// The service faces (the fr-wire vocabulary spellings).
const AGENT: &str = fr_wire::services::agent::SERVICE_NAME;
const LLM: &str = fr_wire::services::llm::SERVICE_NAME;
const WD: &str = fr_wire::services::working_directory::SERVICE_NAME;
const SUBAGENTS: &str = fr_wire::services::subagents::SERVICE_NAME;

/// Builds a scripted link answering the SDK service faces.
fn scripted(
    handler: impl Fn(&str, u32, &Value) -> Result<Value, String> + Send + Sync + 'static,
) -> Arc<ScriptedLink> {
    ScriptedLink::new(handler)
}

/// One initialized server over the scripted link.
fn server_with(link: Arc<ScriptedLink>) -> Arc<Server> {
    server_with_config(link, &Config::default())
}

/// One server over the scripted link and a row config (a sink writer
/// keeps unit-test notifications off the process stdout).
fn server_with_config(link: Arc<ScriptedLink>, config: &Config) -> Arc<Server> {
    let writer: Arc<dyn crate::engine::LineWriter> = Arc::new(SinkWriter);
    let connection = Arc::new(Connection::new(writer));
    Arc::new(Server::new(link, connection, config))
}

#[derive(Debug)]
struct SinkWriter;

impl crate::engine::LineWriter for SinkWriter {
    fn write_line(&self, _line: &str) -> Result<(), String> {
        Ok(())
    }
}

fn initialize(server: &Server, overrides: &Value) -> Result<Value, String> {
    let mut params = json!({
        "cwd": "/work",
        "provider": "deepseek-official",
        "model": "deepseek-flash"
    });
    if let Some(object) = overrides.as_object() {
        for (key, value) in object {
            if value.is_null() {
                params.as_object_mut().expect("object").remove(key);
            } else {
                params[key] = value.clone();
            }
        }
    }
    server.handle_request("initialize", &params)
}

/// Scripts the happy llm faces: the deepseek route listed and
/// resolved, the flash model declaring both efforts.
fn llm_ok(service: &str, method: u32, _payload: &Value) -> Result<Value, String> {
    if service == LLM && method == fr_wire::services::llm::METHOD_LIST_PROVIDERS {
        return Ok(json!({ "providers": [{ "id": "deepseek-official", "name": "DeepSeek" }] }));
    }
    if service == LLM && method == fr_wire::services::llm::METHOD_RESOLVE_MODEL_INFO {
        return Ok(json!({
            "inputModalities": ["text"],
            "reasoning": { "efforts": [{ "id": "low" }, { "id": "high" }], "defaultEffort": "low" }
        }));
    }
    Err(format!("service {service} method {method} is not scripted"))
}

#[test]
fn initialize_answers_the_wire_stable_serverinfo() {
    let server = server_with(scripted(llm_ok));
    let reply = initialize(&server, &json!({})).expect("initialized");
    assert_eq!(reply["serverInfo"]["name"], json!("fly-rafter-sdk-runtime"));
    assert_eq!(
        reply["serverInfo"]["version"],
        json!(env!("CARGO_PKG_VERSION"))
    );
}

#[test]
fn initialize_refuses_an_empty_effort_and_a_non_positive_max_tokens() {
    let server = server_with(scripted(llm_ok));
    let error = initialize(&server, &json!({ "reasoningEffort": "" })).expect_err("empty effort");
    assert!(
        error.contains("reasoningEffort must be a non-empty string"),
        "{error}"
    );
    for bad in [json!(0), json!(-3), json!(1.5), json!("ten")] {
        let error = initialize(&server, &json!({ "maxTokens": bad })).expect_err("bad tokens");
        assert!(
            error.contains("maxTokens must be a positive safe integer"),
            "{bad}: {error}"
        );
    }
    let ok = initialize(
        &server,
        &json!({ "reasoningEffort": "low", "maxTokens": 1024 }),
    )
    .expect("legal route");
    assert_eq!(ok["serverInfo"]["name"], json!("fly-rafter-sdk-runtime"));
}

#[test]
fn initialize_refuses_an_unlisted_provider_with_the_verbatim_wording() {
    let server = server_with(scripted(llm_ok));
    let error = initialize(&server, &json!({ "provider": "openai" })).expect_err("no adapter");
    assert_eq!(error, "no adapter registered for provider \"openai\"");
}

#[test]
fn initialize_refuses_an_effort_the_model_does_not_declare() {
    let server = server_with(scripted(llm_ok));
    let error =
        initialize(&server, &json!({ "reasoningEffort": "max" })).expect_err("unsupported effort");
    assert!(
        error.contains("reasoning effort \"max\" is not supported"),
        "{error}"
    );
}

#[test]
fn initialize_resolves_a_relative_cwd_against_the_process_directory() {
    let server = server_with(scripted(llm_ok));
    initialize(&server, &json!({ "cwd": "relative/dir" })).expect("initialized");
    let facts = server.adopted_cwd().expect("the resolved cwd stored");
    let current = std::env::current_dir().expect("process cwd");
    assert_eq!(
        facts,
        current.join("relative/dir").to_string_lossy().into_owned()
    );
}

#[test]
fn the_three_pre_initialize_families_refuse() {
    let server = server_with(scripted(|_service, _method, _payload| Ok(json!({}))));
    for (method, params) in [
        (
            "session/prompt",
            json!({ "sessionId": "s", "contentBlocks": [] }),
        ),
        ("session/resume", json!({ "sessionId": "s" })),
        ("session/working-directory/get", json!({ "sessionId": "s" })),
    ] {
        let error = server.handle_request(method, &params).expect_err(method);
        assert_eq!(error, "SDK server is not initialized", "{method}");
    }
}

#[test]
fn prompt_lazily_creates_and_queues_a_followup_with_the_route() {
    let calls = Arc::new(std::sync::Mutex::new(Vec::new()));
    let calls_sink = Arc::clone(&calls);
    let link = scripted(move |service, method, payload| {
        if service == LLM {
            return llm_ok(service, method, payload);
        }
        calls_sink
            .lock()
            .expect("calls lock")
            .push((service.to_owned(), method, payload.clone()));
        if service == AGENT && method == fr_wire::services::agent::METHOD_LIVE {
            return Ok(json!({ "live": true }));
        }
        if service == AGENT && method == fr_wire::services::agent::METHOD_CREATE {
            return Ok(json!({ "sessionId": payload["sessionId"] }));
        }
        if service == AGENT && method == fr_wire::services::agent::METHOD_FOLLOWUP {
            return Ok(json!({}));
        }
        Ok(json!({}))
    });
    let server = server_with(link);
    initialize(&server, &json!({ "maxTokens": 512 })).expect("initialized");
    let reply = server
        .handle_request(
            "session/prompt",
            &json!({
                "sessionId": "sdk-session",
                "contentBlocks": [{ "type": "text", "text": "hi" }]
            }),
        )
        .expect("prompt queued");
    assert!(reply["messageId"].as_str().is_some_and(|id| !id.is_empty()));
    let recorded = calls.lock().expect("calls lock").clone();
    let create = recorded
        .iter()
        .find(|(_, method, _)| *method == fr_wire::services::agent::METHOD_CREATE)
        .expect("the create call");
    assert_eq!(create.2["sessionId"], json!("sdk-session"));
    assert_eq!(create.2["cwd"], json!("/work"));
    assert_eq!(create.2["maxTokens"], json!(512));
    let followup = recorded
        .iter()
        .find(|(_, method, _)| *method == fr_wire::services::agent::METHOD_FOLLOWUP)
        .expect("the followup call");
    assert_eq!(followup.2["sessionId"], json!("sdk-session"));
    assert_eq!(followup.2["message"]["source"], json!({ "kind": "user" }));
}

#[test]
fn overlapping_prompts_both_queue_without_blocking_each_other() {
    let followups = Arc::new(std::sync::Mutex::new(0_usize));
    let followups_sink = Arc::clone(&followups);
    let link = scripted(move |service, method, payload| {
        if service == LLM {
            return llm_ok(service, method, payload);
        }
        if service == AGENT && method == fr_wire::services::agent::METHOD_LIVE {
            return Ok(json!({ "live": true }));
        }
        if service == AGENT && method == fr_wire::services::agent::METHOD_CREATE {
            return Ok(json!({ "sessionId": payload["sessionId"] }));
        }
        if service == AGENT && method == fr_wire::services::agent::METHOD_FOLLOWUP {
            *followups_sink.lock().expect("followups lock") += 1;
            return Ok(json!({}));
        }
        Ok(json!({}))
    });
    let server = server_with(link);
    initialize(&server, &json!({})).expect("initialized");
    let params = json!({
        "sessionId": "sdk-session",
        "contentBlocks": [{ "type": "text", "text": "one" }]
    });
    let first = server.handle_request("session/prompt", &params);
    let second = server.handle_request("session/prompt", &params);
    first.expect("first prompt");
    second.expect("second prompt");
    assert_eq!(*followups.lock().expect("followups lock"), 2);
}

#[test]
fn concurrent_first_prompts_share_one_creation() {
    let creates = Arc::new(std::sync::Mutex::new(0_usize));
    let creates_sink = Arc::clone(&creates);
    let link = scripted(move |service, method, payload| {
        if service == LLM {
            return llm_ok(service, method, payload);
        }
        if service == AGENT && method == fr_wire::services::agent::METHOD_LIVE {
            // Hold the liveness probe briefly so both prompts race
            // the creation window.
            std::thread::sleep(Duration::from_millis(20));
            return Ok(json!({ "live": true }));
        }
        if service == AGENT && method == fr_wire::services::agent::METHOD_CREATE {
            *creates_sink.lock().expect("creates lock") += 1;
            std::thread::sleep(Duration::from_millis(30));
            return Ok(json!({ "sessionId": payload["sessionId"] }));
        }
        Ok(json!({}))
    });
    let server = server_with(link);
    initialize(&server, &json!({})).expect("initialized");
    let params = json!({
        "sessionId": "shared",
        "contentBlocks": [{ "type": "text", "text": "x" }]
    });
    let server_a = Arc::clone(&server);
    let server_b = Arc::clone(&server);
    let params_a = params.clone();
    let params_b = params;
    let a = std::thread::spawn(move || server_a.handle_request("session/prompt", &params_a));
    let b = std::thread::spawn(move || server_b.handle_request("session/prompt", &params_b));
    a.join().expect("thread a").expect("prompt a");
    b.join().expect("thread b").expect("prompt b");
    assert_eq!(*creates.lock().expect("creates lock"), 1, "one create");
}

#[test]
fn resume_refuses_an_open_or_occupied_session_and_never_replays() {
    let calls = Arc::new(std::sync::Mutex::new(Vec::new()));
    let calls_sink = Arc::clone(&calls);
    let link = scripted(move |service, method, payload| {
        if service == LLM {
            return llm_ok(service, method, payload);
        }
        calls_sink
            .lock()
            .expect("calls lock")
            .push((service.to_owned(), method, payload.clone()));
        Ok(json!({}))
    });
    let server = server_with(link);
    initialize(&server, &json!({})).expect("initialized");
    server
        .handle_request("session/resume", &json!({ "sessionId": "stored" }))
        .expect("first resume");
    let error = server
        .handle_request("session/resume", &json!({ "sessionId": "stored" }))
        .expect_err("already open");
    assert_eq!(error, "SDK session is already open or opening: stored");
    let error = server
        .handle_request("session/resume", &json!({ "sessionId": "" }))
        .expect_err("empty id");
    assert_eq!(
        error,
        "session/resume requires a non-empty sessionId string"
    );
    // The resume touches the agent face only: the server carries no
    // history-replay machinery, so a resumed session streams only
    // newly committed events (the dsh resume semantics).
    let recorded = calls.lock().expect("calls lock").clone();
    assert!(
        recorded.iter().all(|(service, method, _)| {
            (service == AGENT && *method == fr_wire::services::agent::METHOD_RESUME)
                || (service == "session-persistence"
                    && *method == fr_wire::services::session_persistence::METHOD_PERSISTED_STAT)
        }),
        "resume rides the agent face plus the stored header guard: {recorded:?}"
    );
    let resumes = recorded
        .iter()
        .filter(|(_, method, _)| *method == fr_wire::services::agent::METHOD_RESUME)
        .count();
    assert_eq!(resumes, 1, "one resume");
}

/// A link whose activation liveness probe reports the runtime gone (the
/// host teardown state) while service calls still answer.
#[derive(Debug)]
struct UnloadingLink(Arc<ScriptedLink>);

impl crate::link::Link for UnloadingLink {
    fn require(&self, service: &str, method: u32, payload: &Value) -> Result<Value, String> {
        self.0.require(service, method, payload)
    }

    fn emit(&self, event: &str, payload: &Value) {
        self.0.emit(event, payload);
    }

    fn grant(&self, target: &str, granted: &str) -> Result<(), String> {
        self.0.grant(target, granted)
    }

    fn activation_alive(&self) -> bool {
        false
    }
}

#[test]
fn liveness_failure_reports_the_observed_disposal_context() {
    assert_eq!(
        crate::instant::iso_utc(std::time::UNIX_EPOCH),
        "1970-01-01T00:00:00.000Z",
        "the diagnostic instant uses the dsh toISOString shape"
    );
    assert_unloaded_disposal_context();
    assert_runtime_unloading_context();
}

fn assert_unloaded_disposal_context() {
    let live = Arc::new(std::sync::atomic::AtomicBool::new(true));
    let live_sink = Arc::clone(&live);
    let link = scripted(move |service, method, payload| {
        if service == LLM {
            return llm_ok(service, method, payload);
        }
        if service == AGENT && method == fr_wire::services::agent::METHOD_LIVE {
            return Ok(json!({ "live": live_sink.load(std::sync::atomic::Ordering::Acquire) }));
        }
        if service == fr_wire::services::session_persistence::SERVICE_NAME
            && method == fr_wire::services::session_persistence::METHOD_PERSISTED_STAT
        {
            return Ok(json!({}));
        }
        if service == AGENT && method == fr_wire::services::agent::METHOD_RESUME {
            return Ok(json!({ "sessionId": payload["sessionId"] }));
        }
        Ok(json!({}))
    });
    let server = server_with(link);
    initialize(&server, &json!({})).expect("initialized");
    server
        .handle_request("session/resume", &json!({ "sessionId": "saved" }))
        .expect("resume creates the record");
    live.store(false, std::sync::atomic::Ordering::Release);
    server.mark_session_disposed_now("saved");
    let error = server
        .assert_live_agent("saved")
        .expect_err("disposed record");
    assert!(
        error.starts_with(
            "session agent was disposed outside the server: saved; the agent loop was unloaded at "
        ),
        "{error}"
    );
    assert!(
        error.ends_with("Z while the runtime keeps running"),
        "{error}"
    );
    let stamp = error
        .split("the agent loop was unloaded at ")
        .nth(1)
        .and_then(|rest| rest.split(" while").next())
        .expect("timestamp segment");
    assert_eq!(stamp.len(), 24, "ISO instant shape: {stamp}");
    assert!(stamp.as_bytes()[4] == b'-' && stamp.as_bytes()[10] == b'T');

    let unknown = server
        .assert_live_agent("never-recorded")
        .expect_err("dead");
    assert!(
        unknown.ends_with("; the agent loop was unloaded while the runtime keeps running"),
        "{unknown}"
    );

    server.shutdown().expect("shutdown");
    let shutting = server
        .assert_live_agent("saved")
        .expect_err("shutting down");
    assert!(
        shutting.ends_with("; the SDK server is shutting down"),
        "{shutting}"
    );
}

fn assert_runtime_unloading_context() {
    let base = scripted(move |service, method, payload| {
        if service == AGENT && method == fr_wire::services::agent::METHOD_LIVE {
            return Ok(json!({ "live": false }));
        }
        if service == LLM {
            return llm_ok(service, method, payload);
        }
        Ok(json!({}))
    });
    let writer: Arc<dyn crate::engine::LineWriter> = Arc::new(SinkWriter);
    let connection = Arc::new(Connection::new(writer));
    let unloading = Arc::new(Server::new(
        Arc::new(UnloadingLink(Arc::clone(&base))),
        connection,
        &Config::default(),
    ));
    initialize(&unloading, &json!({})).expect("initialized");
    let no_event = unloading
        .assert_live_agent("s")
        .expect_err("runtime unloading");
    assert!(
        no_event.ends_with(
            "; the runtime is shutting down; no process event was observed before teardown"
        ),
        "{no_event}"
    );
    unloading.note_process_event("stdin closed");
    let with_event = unloading
        .assert_live_agent("s")
        .expect_err("runtime unloading");
    let tail = with_event
        .split(
            "; the runtime is shutting down; last process event before teardown: stdin closed at ",
        )
        .nth(1)
        .expect("process event context");
    assert_eq!(tail.len(), 24, "ISO instant shape: {tail}");
    assert!(tail.ends_with('Z'), "{tail}");
}

#[test]
fn wait_refuses_an_unknown_session_without_creating_one() {
    let calls = Arc::new(std::sync::Mutex::new(Vec::new()));
    let calls_sink = Arc::clone(&calls);
    let link = scripted(move |service, method, payload| {
        if service == LLM {
            return llm_ok(service, method, payload);
        }
        calls_sink
            .lock()
            .expect("calls lock")
            .push((service.to_owned(), method, payload.clone()));
        Ok(json!({}))
    });
    let server = server_with(link);
    initialize(&server, &json!({})).expect("initialized");
    let error = server
        .handle_request("session/wait", &json!({ "sessionId": "ghost" }))
        .expect_err("unknown");
    assert_eq!(error, "unknown SDK session: ghost");
    let methods: Vec<u32> = {
        let recorded = calls.lock().expect("calls lock");
        recorded.iter().map(|(_, method, _)| *method).collect()
    };
    assert!(
        !methods.contains(&fr_wire::services::agent::METHOD_CREATE),
        "wait never creates: {methods:?}"
    );
}

#[test]
fn wait_rethrows_a_live_failure_and_a_cured_terminal_clears_it() {
    let link = scripted(move |service, method, payload| {
        if service == LLM {
            return llm_ok(service, method, payload);
        }
        if service == AGENT && method == fr_wire::services::agent::METHOD_LIVE {
            return Ok(json!({ "live": true }));
        }
        if service == SUBAGENTS && method == fr_wire::services::subagents::METHOD_WAIT_FOR_CHILDREN
        {
            return Ok(json!({ "progressing": false }));
        }
        Ok(json!({}))
    });
    let server = server_with(link);
    initialize(&server, &json!({})).expect("initialized");
    server
        .handle_request(
            "session/prompt",
            &json!({
                "sessionId": "s", "contentBlocks": []
            }),
        )
        .expect("the session creates");
    let record = server.record("s").expect("the record");
    record.note_failure(crate::session::Failure {
        message: "the model exploded".to_owned(),
        at_seq: 4,
    });
    let error = server
        .handle_request("session/wait", &json!({ "sessionId": "s" }))
        .expect_err("live failure");
    assert_eq!(error, "the model exploded");
    // A committed terminal at or past the failure seq cures it.
    record.cure_failure("turn/end", 5);
    server
        .handle_request("session/wait", &json!({ "sessionId": "s" }))
        .expect("the failure cured");
}

#[test]
fn working_directory_lazily_creates_and_answers_the_directory() {
    let calls = Arc::new(std::sync::Mutex::new(Vec::new()));
    let calls_sink = Arc::clone(&calls);
    let link = scripted(move |service, method, payload| {
        if service == LLM {
            return llm_ok(service, method, payload);
        }
        calls_sink
            .lock()
            .expect("calls lock")
            .push((service.to_owned(), method, payload.clone()));
        if service == AGENT && method == fr_wire::services::agent::METHOD_LIVE {
            return Ok(json!({ "live": true }));
        }
        if service == AGENT && method == fr_wire::services::agent::METHOD_CREATE {
            return Ok(json!({ "sessionId": payload["sessionId"] }));
        }
        if service == WD && method == fr_wire::services::working_directory::METHOD_ENSURE {
            return Ok(json!({ "cwd": "/work/lazy" }));
        }
        if service == WD && method == fr_wire::services::working_directory::METHOD_SET {
            return Ok(json!({ "cwd": "/work/changed" }));
        }
        Ok(json!({}))
    });
    let server = server_with(link);
    initialize(&server, &json!({ "cwd": "/work" })).expect("initialized");
    let reply = server
        .handle_request(
            "session/working-directory/get",
            &json!({ "sessionId": "fresh" }),
        )
        .expect("wd get");
    assert_eq!(reply["cwd"], json!("/work/lazy"));
    let reply = server
        .handle_request(
            "session/working-directory/set",
            &json!({ "sessionId": "fresh", "path": "../elsewhere" }),
        )
        .expect("wd set");
    assert_eq!(reply["cwd"], json!("/work/changed"));
    let error = server
        .handle_request(
            "session/working-directory/set",
            &json!({ "sessionId": "fresh", "path": 7 }),
        )
        .expect_err("bad path");
    assert_eq!(error, "working-directory set requires a path string");
    let recorded = calls.lock().expect("calls lock").clone();
    let ensure = recorded
        .iter()
        .find(|(_, method, _)| *method == fr_wire::services::working_directory::METHOD_ENSURE)
        .expect("the ensure call");
    assert_eq!(ensure.2["agent"], json!("fresh"));
}

#[test]
fn shutdown_runs_one_flight_and_drains_before_disposal() {
    let calls = Arc::new(std::sync::Mutex::new(Vec::new()));
    let calls_sink = Arc::clone(&calls);
    let link = scripted(move |service, method, payload| {
        if service == LLM {
            return llm_ok(service, method, payload);
        }
        if service == AGENT && method == fr_wire::services::agent::METHOD_LIVE {
            return Ok(json!({ "live": true }));
        }
        if service == AGENT && method == fr_wire::services::agent::METHOD_CREATE {
            return Ok(json!({ "sessionId": payload["sessionId"] }));
        }
        calls_sink
            .lock()
            .expect("calls lock")
            .push((service.to_owned(), method, payload.clone()));
        Ok(json!({}))
    });
    let server = server_with(link);
    initialize(&server, &json!({})).expect("initialized");
    server
        .handle_request(
            "session/prompt",
            &json!({
                "sessionId": "s", "contentBlocks": []
            }),
        )
        .expect("the session creates");
    let server_a = Arc::clone(&server);
    let server_b = Arc::clone(&server);
    let a = std::thread::spawn(move || server_a.shutdown());
    let b = std::thread::spawn(move || server_b.shutdown());
    a.join().expect("flight a").expect("shutdown a");
    b.join().expect("flight b").expect("shutdown b");
    let recorded = calls.lock().expect("calls lock").clone();
    let drain_index = recorded
        .iter()
        .position(|(_, method, _)| {
            *method == fr_wire::services::subagents::METHOD_DRAIN_DESCENDANTS
        })
        .expect("the drain call");
    let dispose_index = recorded
        .iter()
        .position(|(_, method, _)| *method == fr_wire::services::agent::METHOD_DISPOSE)
        .expect("the dispose call");
    assert!(
        drain_index < dispose_index,
        "descendants drain before the root handles dispose: {recorded:?}"
    );
    let drain = recorded
        .iter()
        .find(|(_, method, _)| *method == fr_wire::services::subagents::METHOD_DRAIN_DESCENDANTS)
        .expect("the drain payload");
    assert_eq!(drain.2["sessionIds"], json!(["s"]));
    let disposes = recorded
        .iter()
        .filter(|(_, method, _)| *method == fr_wire::services::agent::METHOD_DISPOSE)
        .count();
    assert_eq!(disposes, 1, "exactly one dispose per record");
    // A prompt after shutdown refuses.
    let error = server
        .handle_request(
            "session/prompt",
            &json!({
                "sessionId": "late", "contentBlocks": []
            }),
        )
        .expect_err("shutting down");
    assert_eq!(error, "SDK server is shutting down");
}

#[test]
fn shutdown_aggregates_failures_across_the_drain_and_disposal() {
    let link = scripted(move |service, method, payload| {
        if service == LLM {
            return llm_ok(service, method, payload);
        }
        if service == AGENT && method == fr_wire::services::agent::METHOD_LIVE {
            return Ok(json!({ "live": true }));
        }
        if service == SUBAGENTS && method == fr_wire::services::subagents::METHOD_DRAIN_DESCENDANTS
        {
            return Err("the drain exploded".to_owned());
        }
        if service == AGENT && method == fr_wire::services::agent::METHOD_DISPOSE {
            return Err("the handle refused".to_owned());
        }
        Ok(json!({}))
    });
    let server = server_with(link);
    initialize(&server, &json!({})).expect("initialized");
    server
        .handle_request(
            "session/prompt",
            &json!({
                "sessionId": "s", "contentBlocks": []
            }),
        )
        .expect("the session creates");
    let error = server.shutdown().expect_err("aggregated");
    assert!(
        error.contains("SDK server teardown failed")
            && error.contains("the drain exploded")
            && error.contains("the handle refused"),
        "{error}"
    );
}

#[test]
fn the_status_edges_forward_without_owning_turn_results() {
    // session.status carries only idle|running (the notify edge is
    // pinned in the notify module); the mirror's no-news rule reads
    // idle before any flip.
    let server = server_with(scripted(llm_ok));
    initialize(&server, &json!({})).expect("initialized");
    let record = crate::session::SessionRecord::new("s");
    let (idle, seq) = record.mirror.observe();
    assert!(idle, "the no-news state is idle");
    assert_eq!(seq, 0);
    record.mirror.apply_status("running");
    let (idle, _) = record.mirror.observe();
    assert!(!idle);
    record.mirror.apply_seq(9);
    let (_, seq) = record.mirror.observe();
    assert_eq!(seq, 9);
}

#[test]
fn safe_integer_admission_matches_the_dsh_rule() {
    assert_eq!(safe_positive_integer(&json!(1)), Some(1));
    assert_eq!(safe_positive_integer(&json!(1.0)), Some(1), "1.0 spells 1");
    assert_eq!(
        safe_positive_integer(&json!(9_007_199_254_740_991_u64)),
        Some(9_007_199_254_740_991)
    );
    assert_eq!(safe_positive_integer(&json!(1.5)), None);
    assert_eq!(safe_positive_integer(&json!(0)), None);
    assert_eq!(safe_positive_integer(&json!(-2)), None);
}

/// Scripts the time-context service faces used by the prompt/query path.
fn time_ok(service: &str, method: u32, payload: &Value) -> Option<Value> {
    if service != fr_wire::services::time_context::SERVICE_NAME {
        return None;
    }
    if method == fr_wire::services::time_context::METHOD_PROCESS_ZONE {
        return Some(json!({ "zone": "Asia/Shanghai" }));
    }
    if method == fr_wire::services::time_context::METHOD_CANONICALIZE_ZONE {
        return Some(match payload.get("value").and_then(Value::as_str) {
            Some("US/Eastern") => json!({ "zone": "America/New_York" }),
            Some("Asia/Shanghai") => json!({ "zone": "Asia/Shanghai" }),
            _ => json!({}),
        });
    }
    None
}

#[test]
fn initialize_validates_approval_flags_and_waits_for_mcp_settlement() {
    let calls = Arc::new(std::sync::Mutex::new(Vec::new()));
    let calls_sink = Arc::clone(&calls);
    let link = scripted(move |service, method, payload| {
        if service == LLM {
            return llm_ok(service, method, payload);
        }
        if service == fr_wire::services::mcp_manager::SERVICE_NAME
            && method == fr_wire::services::mcp_manager::METHOD_WHEN_SETTLED
        {
            calls_sink.lock().expect("calls lock").push(payload.clone());
            return Ok(json!({ "pending": [] }));
        }
        Ok(json!({}))
    });
    let server = server_with_config(
        link,
        &Config {
            max_tokens_as_success: false,
            startup_wait_ms: 5_000,
            agent_presets: false,
            profile: "sdk".to_owned(),
        },
    );
    for bad in [json!("yes"), json!(1), json!([]), json!(null)] {
        let params = json!({
            "cwd": "/work",
            "provider": "deepseek-official",
            "model": "deepseek-flash",
            "approvalRequests": bad
        });
        let error = server
            .handle_request("initialize", &params)
            .expect_err("non-boolean approvalRequests");
        assert_eq!(error, "initialize approvalRequests must be a boolean");
    }
    initialize(&server, &json!({ "approvalRequests": true })).expect("initialized");
    let recorded = calls.lock().expect("calls lock").clone();
    assert_eq!(
        recorded,
        vec![json!({ "timeoutMs": 5_000 })],
        "initialize performs one native when-settled wait with the configured budget"
    );

    // An exhausted budget still answers the handshake after the wait; the
    // provider reports the still-pending roster in the single reply.
    let timeout_calls = Arc::new(std::sync::Mutex::new(Vec::new()));
    let timeout_sink = Arc::clone(&timeout_calls);
    let stubborn = scripted(move |service, method, payload| {
        if service == LLM {
            return llm_ok(service, method, payload);
        }
        if service == fr_wire::services::mcp_manager::SERVICE_NAME
            && method == fr_wire::services::mcp_manager::METHOD_WHEN_SETTLED
        {
            timeout_sink
                .lock()
                .expect("calls lock")
                .push(payload.clone());
            return Ok(json!({ "pending": ["slow-server"] }));
        }
        Ok(json!({}))
    });
    let server = server_with_config(
        stubborn,
        &Config {
            max_tokens_as_success: false,
            startup_wait_ms: 20,
            agent_presets: false,
            profile: "sdk".to_owned(),
        },
    );
    initialize(&server, &json!({})).expect("the handshake still answers");
    assert_eq!(
        timeout_calls.lock().expect("calls lock").clone(),
        vec![json!({ "timeoutMs": 20 })],
        "the budget is handed to the provider once"
    );
}

/// Builds the time-zone test server and its recorded service calls.
fn zone_server() -> (Arc<Server>, Calls) {
    let calls = Arc::new(std::sync::Mutex::new(Vec::new()));
    let calls_sink = Arc::clone(&calls);
    let link = scripted(move |service, method, payload| {
        if service == LLM {
            return llm_ok(service, method, payload);
        }
        if let Some(reply) = time_ok(service, method, payload) {
            return Ok(reply);
        }
        calls_sink
            .lock()
            .expect("calls lock")
            .push((service.to_owned(), method, payload.clone()));
        if service == AGENT && method == fr_wire::services::agent::METHOD_LIVE {
            return Ok(json!({ "live": true }));
        }
        if service == AGENT && method == fr_wire::services::agent::METHOD_CREATE {
            return Ok(json!({ "sessionId": payload["sessionId"] }));
        }
        Ok(json!({}))
    });
    let server = server_with(link);
    initialize(&server, &json!({})).expect("initialized");
    (server, calls)
}

#[test]
fn prompt_records_the_canonical_time_zone_and_rejects_invalid_before_creating() {
    let (server, calls) = zone_server();
    for (session, params) in [
        (
            "explicit",
            json!({
                "sessionId": "explicit",
                "contentBlocks": [{ "type": "text", "text": "hi" }],
                "timeZone": "US/Eastern"
            }),
        ),
        (
            "sampled",
            json!({
                "sessionId": "sampled",
                "contentBlocks": [{ "type": "text", "text": "hi" }]
            }),
        ),
    ] {
        let _ = session;
        server
            .handle_request("session/prompt", &params)
            .expect("prompt queues");
    }
    let source_of = |session: &str| {
        let recorded = calls.lock().expect("calls lock").clone();
        recorded
            .iter()
            .find(|(service, method, payload)| {
                service == AGENT
                    && *method == fr_wire::services::agent::METHOD_FOLLOWUP
                    && payload["sessionId"] == json!(session)
            })
            .map(|(_, _, payload)| payload["message"]["source"].clone())
            .expect("followup call")
    };
    assert_eq!(
        source_of("explicit"),
        json!({ "kind": "user", "clientTimeZone": "America/New_York" })
    );
    assert_eq!(
        source_of("sampled"),
        json!({ "kind": "user", "clientTimeZone": "Asia/Shanghai" })
    );
    let before = calls.lock().expect("calls lock").len();
    for (method, params, expected) in [
        (
            "session/prompt",
            json!({
                "sessionId": "bad-zone",
                "contentBlocks": [{ "type": "text", "text": "hi" }],
                "timeZone": "CST"
            }),
            "timeZone must be UTC or a valid IANA Area/Location name: \"CST\"",
        ),
        (
            "session/prompt",
            json!({
                "sessionId": "bad-zone",
                "contentBlocks": [{ "type": "text", "text": "hi" }],
                "timeZone": 8
            }),
            "session/prompt timeZone must be a string",
        ),
        (
            "session/query",
            json!({
                "sessionId": "bad-zone",
                "contentBlocks": [{ "type": "text", "text": "hi" }],
                "timeZone": "CST"
            }),
            "timeZone must be UTC or a valid IANA Area/Location name: \"CST\"",
        ),
    ] {
        let error = server
            .handle_request(method, &params)
            .expect_err("invalid time zone");
        assert_eq!(error, expected);
    }
    let after = calls.lock().expect("calls lock").clone();
    assert_eq!(
        before,
        after.len(),
        "invalid zones refuse before creating or queueing anything"
    );
}

/// Builds the resume test server over its recording link.
fn resume_server() -> (Arc<Server>, Calls) {
    let calls = Arc::new(std::sync::Mutex::new(Vec::new()));
    let calls_sink = Arc::clone(&calls);
    let link = scripted(move |service, method, payload| {
        if service == LLM {
            return llm_ok(service, method, payload);
        }
        calls_sink
            .lock()
            .expect("calls lock")
            .push((service.to_owned(), method, payload.clone()));
        if service == fr_wire::services::session_persistence::SERVICE_NAME
            && method == fr_wire::services::session_persistence::METHOD_PERSISTED_STAT
        {
            return Ok(match payload["id"].as_str() {
                Some("child") => json!({
                    "header": { "id": "child", "origin": "subagent" }
                }),
                Some("saved") => json!({
                    "header": { "id": "saved", "origin": "user" }
                }),
                _ => json!({}),
            });
        }
        if service == fr_wire::services::session_persistence::SERVICE_NAME
            && method == fr_wire::services::session_persistence::METHOD_SESSION_RESUME
        {
            return Ok(json!({ "sessionId": payload["id"], "cwd": "/repo" }));
        }
        if service == fr_wire::services::session_persistence::SERVICE_NAME
            && method == fr_wire::services::session_persistence::METHOD_SESSION_DISPOSE
        {
            return Ok(json!({ "disposed": true }));
        }
        if service == fr_wire::services::permission_presets::SERVICE_NAME
            && method == fr_wire::services::permission_presets::METHOD_SET
        {
            if payload["name"] == json!("denied") {
                return Err("permission preset write failed".to_owned());
            }
            return Ok(json!({}));
        }
        if service == fr_wire::services::permission_presets::SERVICE_NAME
            && method == fr_wire::services::permission_presets::METHOD_RESOLVE
        {
            if payload["name"] == json!("unknown") {
                return Err("unknown permission preset \"unknown\"".to_owned());
            }
            return Ok(
                json!({ "name": payload["name"], "sandbox": "danger-full-access", "approval": "never" }),
            );
        }
        if service == AGENT && method == fr_wire::services::agent::METHOD_RESUME {
            return Ok(json!({ "sessionId": payload["sessionId"] }));
        }
        Ok(json!({}))
    });
    let server = server_with(link);
    initialize(&server, &json!({})).expect("initialized");
    (server, calls)
}

#[test]
fn resume_applies_permission_mode_and_validates_wire_params() {
    let (server, calls) = resume_server();
    assert_resume_wire_refusals(&server, &calls);
    assert_failed_preset_write_is_retryable(&server, &calls);
    server
        .handle_request(
            "session/resume",
            &json!({ "sessionId": "saved", "permissionMode": "danger-full-access" }),
        )
        .expect("resume with permission mode");
    let recorded = calls.lock().expect("calls lock").clone();
    let position = |service: &str, method: u32, session_key: &str, session: &str| {
        recorded
            .iter()
            .position(|(seen, seen_method, payload)| {
                seen == service && *seen_method == method && payload[session_key] == json!(session)
            })
            .unwrap_or_else(|| panic!("missing {service}#{method} for {session}: {recorded:?}"))
    };
    let resolve = position(
        fr_wire::services::permission_presets::SERVICE_NAME,
        fr_wire::services::permission_presets::METHOD_RESOLVE,
        "name",
        "danger-full-access",
    );
    let open = position(
        fr_wire::services::session_persistence::SERVICE_NAME,
        fr_wire::services::session_persistence::METHOD_SESSION_RESUME,
        "id",
        "saved",
    );
    let set = position(
        fr_wire::services::permission_presets::SERVICE_NAME,
        fr_wire::services::permission_presets::METHOD_SET,
        "session",
        "saved",
    );
    let resume = position(
        AGENT,
        fr_wire::services::agent::METHOD_RESUME,
        "sessionId",
        "saved",
    );
    assert!(
        resolve < open && open < set && set < resume,
        "resolve, preopen, set, then resume-attach: {recorded:?}"
    );
    assert_eq!(recorded[open].2["id"], json!("saved"));
    assert_eq!(recorded[set].2["name"], json!("danger-full-access"));
    assert_eq!(recorded[resume].2["preopened"], json!(true));
}

/// A composition without `permission-presets` keeps the SDK server alive
/// (descriptor `optional`, ABI v11): resume without `permissionMode` works,
/// while an explicit mode answers the dsh missing-service error.
#[test]
fn resume_permission_mode_requires_the_permission_presets_service() {
    let calls: Calls = Arc::new(std::sync::Mutex::new(Vec::new()));
    let sink = Arc::clone(&calls);
    let link = scripted(move |service, method, payload| {
        if service == LLM {
            return llm_ok(service, method, payload);
        }
        sink.lock()
            .expect("calls lock")
            .push((service.to_owned(), method, payload.clone()));
        if service == fr_wire::services::permission_presets::SERVICE_NAME
            && method == fr_wire::services::permission_presets::METHOD_RESOLVE
        {
            return Err(
                "require permission-presets.5 failed with host status -4: {\"class\":\"logic\",\"code\":\"inactive_dependency\",\"message\":\"cannot get required service \\\"permission-presets\\\" in inactive context\"}"
                    .to_owned(),
            );
        }
        if service == fr_wire::services::session_persistence::SERVICE_NAME
            && method == fr_wire::services::session_persistence::METHOD_PERSISTED_STAT
        {
            return Ok(json!({ "header": { "id": "saved", "origin": "user" } }));
        }
        if service == fr_wire::services::session_persistence::SERVICE_NAME
            && method == fr_wire::services::session_persistence::METHOD_SESSION_RESUME
        {
            return Ok(json!({ "sessionId": payload["id"], "cwd": "/repo" }));
        }
        if service == AGENT && method == fr_wire::services::agent::METHOD_RESUME {
            return Ok(json!({ "sessionId": payload["sessionId"] }));
        }
        Ok(json!({}))
    });
    let server = server_with(link);
    initialize(&server, &json!({})).expect("initialized");
    let error = server
        .handle_request(
            "session/resume",
            &json!({ "sessionId": "saved", "permissionMode": "read-only" }),
        )
        .expect_err("missing permission-presets");
    assert_eq!(
        error,
        "session/resume permissionMode requires the permission-presets service"
    );
    let recorded = calls.lock().expect("calls lock").clone();
    assert!(
        !recorded.iter().any(|(service, method, _)| {
            service == fr_wire::services::session_persistence::SERVICE_NAME
                && *method == fr_wire::services::session_persistence::METHOD_SESSION_RESUME
        }),
        "the missing service refuses before opening history: {recorded:?}"
    );
    server
        .handle_request("session/resume", &json!({ "sessionId": "saved" }))
        .expect("resume without permissionMode needs no permission-presets service");
}

/// The preset write (the setup-window `#set`) also maps an inactive provider
/// to the dsh missing-service error and releases the preopened session.
#[test]
fn resume_permission_mode_set_inactive_disposes_the_preopened_session() {
    let calls: Calls = Arc::new(std::sync::Mutex::new(Vec::new()));
    let sink = Arc::clone(&calls);
    let link = scripted(move |service, method, payload| {
        if service == LLM {
            return llm_ok(service, method, payload);
        }
        sink.lock()
            .expect("calls lock")
            .push((service.to_owned(), method, payload.clone()));
        if service == fr_wire::services::session_persistence::SERVICE_NAME
            && method == fr_wire::services::session_persistence::METHOD_PERSISTED_STAT
        {
            return Ok(json!({ "header": { "id": "saved", "origin": "user" } }));
        }
        if service == fr_wire::services::session_persistence::SERVICE_NAME
            && method == fr_wire::services::session_persistence::METHOD_SESSION_RESUME
        {
            return Ok(json!({ "sessionId": payload["id"], "cwd": "/repo" }));
        }
        if service == fr_wire::services::session_persistence::SERVICE_NAME
            && method == fr_wire::services::session_persistence::METHOD_SESSION_DISPOSE
        {
            return Ok(json!({ "disposed": true }));
        }
        if service == fr_wire::services::permission_presets::SERVICE_NAME
            && method == fr_wire::services::permission_presets::METHOD_RESOLVE
        {
            return Ok(
                json!({ "name": payload["name"], "sandbox": "read-only", "approval": "ask" }),
            );
        }
        if service == fr_wire::services::permission_presets::SERVICE_NAME
            && method == fr_wire::services::permission_presets::METHOD_SET
        {
            return Err(
                "require permission-presets.6 failed with host status -4: {\"class\":\"logic\",\"code\":\"inactive_dependency\",\"message\":\"cannot get required service \\\"permission-presets\\\" in inactive context\"}"
                    .to_owned(),
            );
        }
        Ok(json!({}))
    });
    let server = server_with(link);
    initialize(&server, &json!({})).expect("initialized");
    let error = server
        .handle_request(
            "session/resume",
            &json!({ "sessionId": "saved", "permissionMode": "read-only" }),
        )
        .expect_err("withdrawn permission-presets at set");
    assert_eq!(
        error,
        "session/resume permissionMode requires the permission-presets service"
    );
    let recorded = calls.lock().expect("calls lock").clone();
    assert!(
        recorded.iter().any(|(service, method, payload)| {
            service == fr_wire::services::session_persistence::SERVICE_NAME
                && *method == fr_wire::services::session_persistence::METHOD_SESSION_DISPOSE
                && payload["id"] == json!("saved")
        }),
        "the preopened session is released: {recorded:?}"
    );
    assert!(
        !recorded
            .iter()
            .any(|(_, method, _)| *method == fr_wire::services::agent::METHOD_RESUME),
        "the failed write never attaches the agent: {recorded:?}"
    );
}

/// The wire-boundary refusals never open history.
fn assert_resume_wire_refusals(server: &Server, calls: &Calls) {
    for (params, expected) in [
        (
            json!({ "sessionId": "saved", "permission_mode": "read-only" }),
            "unknown session/resume parameter \"permission_mode\"; expected sessionId and optional permissionMode",
        ),
        (
            json!({ "sessionId": "saved", "permissionMode": "" }),
            "session/resume permissionMode must be a non-empty string",
        ),
        (
            json!({ "sessionId": "saved", "permissionMode": null }),
            "session/resume permissionMode must be a non-empty string",
        ),
        (
            json!({ "sessionId": "saved", "permissionMode": 17 }),
            "session/resume permissionMode must be a non-empty string",
        ),
        (
            json!({ "sessionId": "child" }),
            "subagent session \"child\" cannot be resumed directly; resume its root session instead",
        ),
    ] {
        let error = server
            .handle_request("session/resume", &params)
            .expect_err("refusal");
        assert_eq!(error, expected);
    }
    let error = server
        .handle_request(
            "session/resume",
            &json!({ "sessionId": "saved", "permissionMode": "unknown" }),
        )
        .expect_err("unknown preset");
    assert!(error.contains("unknown permission preset"), "{error}");
    let recorded = calls.lock().expect("calls lock");
    let resumed = recorded
        .iter()
        .any(|(_, method, _)| *method == fr_wire::services::agent::METHOD_RESUME);
    let snapshot = recorded.clone();
    drop(recorded);
    assert!(!resumed, "refusals never open history: {snapshot:?}");
}

/// A failed preset write during resume disposes the restored Agent and
/// leaves the session retryable.
fn assert_failed_preset_write_is_retryable(server: &Server, calls: &Calls) {
    let error = server
        .handle_request(
            "session/resume",
            &json!({ "sessionId": "broken", "permissionMode": "denied" }),
        )
        .expect_err("preset write failure");
    assert!(error.contains("permission preset write failed"), "{error}");
    server
        .handle_request("session/resume", &json!({ "sessionId": "broken" }))
        .expect("a failed preset write leaves the session retryable");
    let recorded = calls.lock().expect("calls lock").clone();
    let disposed = recorded.iter().any(|(service, method, payload)| {
        service == fr_wire::services::session_persistence::SERVICE_NAME
            && *method == fr_wire::services::session_persistence::METHOD_SESSION_DISPOSE
            && payload["id"] == json!("broken")
    });
    assert!(
        disposed,
        "the failed setup disposes its preopened session: {recorded:?}"
    );
    let resumes = recorded
        .iter()
        .filter(|(_, method, payload)| {
            *method == fr_wire::services::agent::METHOD_RESUME
                && payload["sessionId"] == json!("broken")
        })
        .count();
    assert_eq!(
        resumes, 1,
        "the failed setup never reaches agent resume; the retry opens once"
    );
}

/// The agentPresets service name and its selectors used by the
/// preset-profile tests.
const AGENT_PRESETS: &str = fr_wire::services::agent_presets::SERVICE_NAME;
const PRESET_RESOLVE: u32 = fr_wire::services::agent_presets::METHOD_RESOLVE;
const PRESET_MOUNT: u32 = fr_wire::services::agent_presets::METHOD_MOUNT;
const SESSION_READ: u32 = fr_wire::services::session_persistence::METHOD_SESSION_READ;

/// One preset-profile server config.
fn preset_config(agent_presets: bool) -> Config {
    Config {
        max_tokens_as_success: false,
        startup_wait_ms: 0,
        agent_presets,
        profile: "sdk".to_owned(),
    }
}

/// The first recorded call position for one service method.
fn call_index(calls: &[(String, u32, Value)], service: &str, method: u32) -> usize {
    calls
        .iter()
        .position(|(seen, selector, _)| seen == service && *selector == method)
        .unwrap_or_else(|| panic!("missing {service}#{method}: {calls:?}"))
}

#[test]
fn preset_profile_create_resolves_and_mounts_the_default() {
    let calls = Arc::new(std::sync::Mutex::new(Vec::new()));
    let sink = Arc::clone(&calls);
    let link = scripted(move |service, method, payload| {
        if service == LLM {
            return llm_ok(service, method, payload);
        }
        sink.lock()
            .expect("calls lock")
            .push((service.to_owned(), method, payload.clone()));
        if service == AGENT_PRESETS && method == PRESET_RESOLVE {
            return Ok(json!({ "agentPreset": "standard" }));
        }
        if service == AGENT_PRESETS && method == PRESET_MOUNT {
            return Ok(json!({ "mounted": true, "agentPreset": payload["agentPreset"] }));
        }
        if service == AGENT && method == fr_wire::services::agent::METHOD_LIVE {
            return Ok(json!({ "live": true }));
        }
        if service == AGENT && method == fr_wire::services::agent::METHOD_CREATE {
            return Ok(json!({ "sessionId": payload["sessionId"] }));
        }
        if service == AGENT && method == fr_wire::services::agent::METHOD_FOLLOWUP {
            return Ok(json!({}));
        }
        Ok(json!({}))
    });
    let server = server_with_config(link, &preset_config(true));
    initialize(&server, &json!({})).expect("initialized");
    server
        .handle_request(
            "session/prompt",
            &json!({
                "sessionId": "preset-session",
                "contentBlocks": [{ "type": "text", "text": "hi" }]
            }),
        )
        .expect("prompt queued");
    let recorded = calls.lock().expect("calls lock").clone();
    let resolve = call_index(&recorded, AGENT_PRESETS, PRESET_RESOLVE);
    let create = call_index(&recorded, AGENT, fr_wire::services::agent::METHOD_CREATE);
    let mount = call_index(&recorded, AGENT_PRESETS, PRESET_MOUNT);
    let followup = call_index(&recorded, AGENT, fr_wire::services::agent::METHOD_FOLLOWUP);
    assert!(
        resolve < create && create < mount && mount < followup,
        "resolve, create, mount, followup: {recorded:?}"
    );
    assert_eq!(recorded[resolve].2, json!({}));
    assert_eq!(
        recorded[create].2["meta"],
        json!({ "cwd": "/work", "agentPreset": "standard" })
    );
    assert_eq!(
        recorded[mount].2,
        json!({ "sessionId": "preset-session", "agentPreset": "standard" })
    );
    assert!(
        !recorded.iter().any(|(service, method, _)| {
            service == fr_wire::services::session_persistence::SERVICE_NAME
                && *method == fr_wire::services::session_persistence::METHOD_SESSION_APPEND
        }),
        "the SDK never appends the selection record: {recorded:?}"
    );
}

/// One resume-profile server over the scripted preset responses.
fn resume_preset_server(
    recorded_log: Value,
    resolve: Result<Value, String>,
) -> (Arc<Server>, Calls) {
    let calls = Arc::new(std::sync::Mutex::new(Vec::new()));
    let sink = Arc::clone(&calls);
    let recorded_log = Arc::new(recorded_log);
    let resolve = Arc::new(std::sync::Mutex::new(resolve));
    let link = scripted(move |service, method, payload| {
        if service == LLM {
            return llm_ok(service, method, payload);
        }
        sink.lock()
            .expect("calls lock")
            .push((service.to_owned(), method, payload.clone()));
        if service == fr_wire::services::session_persistence::SERVICE_NAME
            && method == fr_wire::services::session_persistence::METHOD_PERSISTED_LIST
        {
            return Ok(json!({ "sessions": [
                { "header": { "id": "saved", "origin": "user" } }
            ] }));
        }
        if service == fr_wire::services::session_persistence::SERVICE_NAME && method == SESSION_READ
        {
            return Ok((*recorded_log).clone());
        }
        if service == AGENT_PRESETS && method == PRESET_RESOLVE {
            let outcome = resolve.lock().expect("resolve lock").clone();
            return outcome.map(|reply| {
                if let Some(wanted) = payload.get("agentPreset").and_then(Value::as_str) {
                    let mut reply = reply;
                    reply["agentPreset"] = json!(wanted);
                    reply
                } else {
                    reply
                }
            });
        }
        if service == AGENT_PRESETS && method == PRESET_MOUNT {
            return Ok(json!({ "mounted": true, "agentPreset": payload["agentPreset"] }));
        }
        if service == AGENT && method == fr_wire::services::agent::METHOD_RESUME {
            return Ok(json!({ "sessionId": payload["sessionId"] }));
        }
        Ok(json!({}))
    });
    let server = server_with_config(link, &preset_config(true));
    initialize(&server, &json!({})).expect("initialized");
    (server, calls)
}

#[test]
fn preset_profile_resume_mounts_the_recorded_preset() {
    let (server, calls) = resume_preset_server(
        json!({
            "header": { "id": "saved", "origin": "user", "agentPreset": "ptc" },
            "events": [],
            "total": 0,
            "inheritedEventCount": 0,
        }),
        Ok(json!({ "agentPreset": "ptc" })),
    );
    server
        .handle_request("session/resume", &json!({ "sessionId": "saved" }))
        .expect("resume succeeds");
    let recorded = calls.lock().expect("calls lock").clone();
    let resume = call_index(&recorded, AGENT, fr_wire::services::agent::METHOD_RESUME);
    let read = call_index(
        &recorded,
        fr_wire::services::session_persistence::SERVICE_NAME,
        SESSION_READ,
    );
    let resolve = call_index(&recorded, AGENT_PRESETS, PRESET_RESOLVE);
    let mount = call_index(&recorded, AGENT_PRESETS, PRESET_MOUNT);
    assert!(
        resume < read && read < resolve && resolve < mount,
        "resume, read, resolve, mount: {recorded:?}"
    );
    assert_eq!(recorded[resolve].2, json!({ "agentPreset": "ptc" }));
    assert_eq!(
        recorded[mount].2,
        json!({ "sessionId": "saved", "agentPreset": "ptc" })
    );
    assert_eq!(recorded[read].2["types"], json!(["agent-preset/selected"]));
}

#[test]
fn preset_profile_resume_of_unrecorded_session_mounts_the_default() {
    let (server, calls) = resume_preset_server(
        json!({
            "header": { "id": "saved", "origin": "user", "cwd": "/work" },
            "events": [],
            "total": 0,
            "inheritedEventCount": 0,
        }),
        Ok(json!({ "agentPreset": "standard" })),
    );
    server
        .handle_request("session/resume", &json!({ "sessionId": "saved" }))
        .expect("resume succeeds");
    let recorded = calls.lock().expect("calls lock").clone();
    let resolve = call_index(&recorded, AGENT_PRESETS, PRESET_RESOLVE);
    let mount = call_index(&recorded, AGENT_PRESETS, PRESET_MOUNT);
    assert_eq!(recorded[resolve].2, json!({}));
    assert_eq!(
        recorded[mount].2,
        json!({ "sessionId": "saved", "agentPreset": "standard" })
    );
    assert!(
        !recorded.iter().any(|(service, method, _)| {
            service == fr_wire::services::session_persistence::SERVICE_NAME
                && *method == fr_wire::services::session_persistence::METHOD_SESSION_APPEND
        }),
        "SDK does not record the default; the running hook does: {recorded:?}"
    );
}

#[test]
fn preset_profile_rejects_an_unknown_recorded_preset_and_disposes() {
    let (server, calls) = resume_preset_server(
        json!({
            "header": { "id": "saved", "origin": "user", "agentPreset": "retired" },
            "events": [],
            "total": 0,
            "inheritedEventCount": 0,
        }),
        Err(json!({
            "error": {
                "code": "agent-preset/not-found",
                "message": "Unknown agent preset: retired",
                "details": {}
            }
        })
        .to_string()),
    );
    let error = server
        .handle_request("session/resume", &json!({ "sessionId": "saved" }))
        .expect_err("unknown preset refuses resume");
    assert_eq!(error, "Unknown agent preset: retired");
    let recorded = calls.lock().expect("calls lock").clone();
    let dispose = recorded
        .iter()
        .find(|(service, method, payload)| {
            service == AGENT
                && *method == fr_wire::services::agent::METHOD_DISPOSE
                && payload["sessionId"] == json!("saved")
        })
        .expect("the failed restore disposes its Agent");
    assert_eq!(dispose.2, json!({ "sessionId": "saved" }));
}

#[test]
fn preset_profile_create_refuses_a_missing_default_before_create() {
    let calls = Arc::new(std::sync::Mutex::new(Vec::new()));
    let sink = Arc::clone(&calls);
    let link = scripted(move |service, method, payload| {
        if service == LLM {
            return llm_ok(service, method, payload);
        }
        sink.lock()
            .expect("calls lock")
            .push((service.to_owned(), method, payload.clone()));
        if service == AGENT_PRESETS && method == PRESET_RESOLVE {
            return Err(json!({
                "error": {
                    "code": "agent-preset/not-found",
                    "message": "Unknown agent preset: missing",
                    "details": {}
                }
            })
            .to_string());
        }
        if service == AGENT && method == fr_wire::services::agent::METHOD_LIVE {
            return Ok(json!({ "live": true }));
        }
        if service == AGENT && method == fr_wire::services::agent::METHOD_CREATE {
            return Ok(json!({ "sessionId": payload["sessionId"] }));
        }
        Ok(json!({}))
    });
    let server = server_with_config(link, &preset_config(true));
    initialize(&server, &json!({})).expect("initialized");
    let error = server
        .handle_request(
            "session/prompt",
            &json!({
                "sessionId": "fresh",
                "contentBlocks": [{ "type": "text", "text": "hi" }]
            }),
        )
        .expect_err("missing default refuses create");
    assert_eq!(error, "Unknown agent preset: missing");
    let recorded = calls.lock().expect("calls lock").clone();
    assert!(
        !recorded.iter().any(|(service, method, _)| service == AGENT
            && *method == fr_wire::services::agent::METHOD_CREATE),
        "no Agent is created before the default resolves: {recorded:?}"
    );
}

#[test]
fn sdk_profile_without_presets_keeps_the_host_plane_composition() {
    let calls = Arc::new(std::sync::Mutex::new(Vec::new()));
    let sink = Arc::clone(&calls);
    let link = scripted(move |service, method, payload| {
        if service == LLM {
            return llm_ok(service, method, payload);
        }
        sink.lock()
            .expect("calls lock")
            .push((service.to_owned(), method, payload.clone()));
        if service == AGENT && method == fr_wire::services::agent::METHOD_LIVE {
            return Ok(json!({ "live": true }));
        }
        if service == AGENT && method == fr_wire::services::agent::METHOD_CREATE {
            return Ok(json!({ "sessionId": payload["sessionId"] }));
        }
        if service == AGENT && method == fr_wire::services::agent::METHOD_FOLLOWUP {
            return Ok(json!({}));
        }
        Ok(json!({}))
    });
    let server = server_with_config(link, &preset_config(false));
    initialize(&server, &json!({})).expect("initialized");
    server
        .handle_request(
            "session/prompt",
            &json!({
                "sessionId": "plain-session",
                "contentBlocks": [{ "type": "text", "text": "hi" }]
            }),
        )
        .expect("prompt queued");
    let recorded = calls.lock().expect("calls lock").clone();
    let create = call_index(&recorded, AGENT, fr_wire::services::agent::METHOD_CREATE);
    assert!(
        recorded[create].2.get("meta").is_none(),
        "plain sdk keeps the host plane: {:?}",
        recorded[create].2
    );
    assert!(
        !recorded
            .iter()
            .any(|(service, _, _)| service == AGENT_PRESETS),
        "no preset service call without the profile: {recorded:?}"
    );
}

/// The preset failure text unwraps both the host transport prefix and the
/// `service_error` envelope to the registry's dsh message.
#[test]
fn preset_error_message_unwraps_transport_envelopes() {
    let document = r#"{"error":{"code":"agent-preset/not-found","message":"Unknown agent preset: retired","details":{}}}"#;
    assert_eq!(
        crate::presets::preset_error_message(document),
        "Unknown agent preset: retired"
    );
    let host_prefix = format!(
        "require agentPresets.6 failed with host status -2: {}",
        serde_json::json!({ "error": format!("dylib call(method=6) failed: {document}") })
    );
    assert_eq!(
        crate::presets::preset_error_message(&host_prefix),
        "Unknown agent preset: retired"
    );
    let service_error = format!(
        "require agentPresets.6 failed with host status -2: {}",
        serde_json::json!({
            "code": "service_error",
            "class": "logic",
            "message": format!("dylib call(method=6) failed: {document}"),
        })
    );
    assert_eq!(
        crate::presets::preset_error_message(&service_error),
        "Unknown agent preset: retired"
    );
    assert_eq!(
        crate::presets::preset_error_message("plain refusal"),
        "plain refusal"
    );
}

/// Builds the query test server over its recording link.
fn query_server() -> (Arc<Server>, Calls) {
    let calls = Arc::new(std::sync::Mutex::new(Vec::new()));
    let calls_sink = Arc::clone(&calls);
    let link = scripted(move |service, method, payload| {
        if service == LLM {
            return llm_ok(service, method, payload);
        }
        if let Some(reply) = time_ok(service, method, payload) {
            return Ok(reply);
        }
        calls_sink
            .lock()
            .expect("calls lock")
            .push((service.to_owned(), method, payload.clone()));
        if service == AGENT && method == fr_wire::services::agent::METHOD_LIVE {
            return Ok(json!({ "live": true }));
        }
        if service == AGENT && method == fr_wire::services::agent::METHOD_CREATE {
            return Ok(json!({ "sessionId": payload["sessionId"] }));
        }
        if service == fr_wire::services::attachments::SERVICE_NAME
            && method == fr_wire::services::attachments::METHOD_SAVE_IMAGES
        {
            return Ok(json!({ "refs": [{ "id": "r1" }] }));
        }
        if service == fr_wire::services::commands::SERVICE_NAME
            && method == fr_wire::services::commands::METHOD_LIST
        {
            return Ok(json!({ "commands": [
                { "name": "plan", "definitionId": "fr-command-plan", "description": "Plan" },
                { "name": "permission", "definitionId": "fr-command-permission", "description": "Permission" },
                { "name": "compact", "definitionId": "fr-command-compact", "description": "Compact" }
            ] }));
        }
        if service == fr_wire::services::commands::SERVICE_NAME
            && method == fr_wire::services::commands::METHOD_EXECUTE
        {
            if payload["rawInput"] == json!("/permission ghost") {
                return Ok(json!({ "matched": false }));
            }
            return Ok(json!({
                "matched": true,
                "commandId": "cmd-1",
                "result": { "kind": "success", "text": "mode enabled" }
            }));
        }
        Ok(json!({}))
    });
    let server = server_with(link);
    initialize(&server, &json!({})).expect("initialized");
    (server, calls)
}

#[test]
fn query_runs_native_commands_and_preserves_prompt_blocks() {
    let (server, calls) = query_server();
    assert_query_command_branch(&server, &calls);
    assert_query_prompt_branch(&server, &calls);
    assert_query_validation_errors(&server);
}

/// One `/plan` query with an encoded image runs through the command branch.
fn assert_query_command_branch(server: &Server, calls: &Calls) {
    let reply = server
        .handle_request(
            "session/query",
            &json!({
                "sessionId": "s",
                "contentBlocks": [
                    { "type": "text", "text": "/plan Design" },
                    { "type": "image", "data": "AA", "mimeType": "image/png", "name": "p.png" }
                ]
            }),
        )
        .expect("command query");
    assert_eq!(reply["kind"], json!("command"));
    assert_eq!(reply["execution"]["commandId"], json!("cmd-1"));
    assert_eq!(reply["execution"]["result"]["kind"], json!("success"));
    let recorded = calls.lock().expect("calls lock").clone();
    let execute = recorded
        .iter()
        .find(|(service, method, _)| {
            service == fr_wire::services::commands::SERVICE_NAME
                && *method == fr_wire::services::commands::METHOD_EXECUTE
        })
        .expect("execute call");
    assert_eq!(execute.2["agent"], json!("s"));
    assert_eq!(execute.2["rawInput"], json!("/plan Design"));
    assert_eq!(
        execute.2["attachments"],
        json!([{
            "type": "image",
            "data": "AA",
            "mediaType": "image/png",
            "name": "p.png"
        }])
    );
    assert!(
        !recorded.iter().any(|(service, method, _)| {
            service == fr_wire::services::attachments::SERVICE_NAME
                && *method == fr_wire::services::attachments::METHOD_SAVE_IMAGES
        }),
        "the SDK leaves command image admission to the commands executor"
    );
    let followed = recorded.iter().any(|(service, method, _)| {
        service == AGENT && *method == fr_wire::services::agent::METHOD_FOLLOWUP
    });
    assert!(!followed, "the command branch never queues a prompt");
}

/// Ordinary input keeps its order, zone, and unknown-command prompt path.
fn assert_query_prompt_branch(server: &Server, calls: &Calls) {
    server
        .handle_request(
            "session/query",
            &json!({
                "sessionId": "p",
                "contentBlocks": [
                    { "type": "text", "text": "first" },
                    { "type": "text", "text": "second" }
                ],
                "timeZone": "US/Eastern"
            }),
        )
        .expect("prompt query");
    server
        .handle_request(
            "session/query",
            &json!({
                "sessionId": "u",
                "contentBlocks": [{ "type": "text", "text": "/unknown" }]
            }),
        )
        .expect("unknown command stays a prompt");
    let recorded = calls.lock().expect("calls lock").clone();
    let followup = |session: &str| {
        recorded
            .iter()
            .find(|(service, method, payload)| {
                service == AGENT
                    && *method == fr_wire::services::agent::METHOD_FOLLOWUP
                    && payload["sessionId"] == json!(session)
            })
            .map(|(_, _, payload)| payload["message"].clone())
            .expect("followup")
    };
    let message = followup("p");
    assert_eq!(
        message["content"],
        json!([{ "type": "text", "text": "first" }, { "type": "text", "text": "second" }])
    );
    assert_eq!(
        message["source"],
        json!({ "kind": "user", "clientTimeZone": "America/New_York" })
    );
    assert_eq!(
        followup("u")["content"],
        json!([{ "type": "text", "text": "/unknown" }])
    );
}

/// Dispatch-level refusals stay verbatim.
fn assert_query_validation_errors(server: &Server) {
    for (params, expected) in [
        (
            json!({ "sessionId": "s", "contentBlocks": [] }),
            "session/query requires a non-empty contentBlocks array",
        ),
        (
            json!({ "sessionId": "", "contentBlocks": [{ "type": "text", "text": "x" }] }),
            "session/query requires a non-empty sessionId and contentBlocks, with an optional timeZone",
        ),
        (
            json!({ "sessionId": "s", "contentBlocks": [{ "type": "text", "text": "x" }], "extra": 1 }),
            "session/query requires a non-empty sessionId and contentBlocks, with an optional timeZone",
        ),
        (
            json!({ "sessionId": "s", "contentBlocks": [{ "type": "text", "text": "x" }], "timeZone": 8 }),
            "session/query timeZone must be a string",
        ),
        (
            json!({ "sessionId": "s", "contentBlocks": [{ "type": "text", "text": "  " }] }),
            "session/query requires non-blank text or non-text content",
        ),
        (
            json!({ "sessionId": "s", "contentBlocks": [{ "type": "text", "text": "/permission ghost" }] }),
            "The selected command is unavailable in this SDK profile",
        ),
    ] {
        let error = server
            .handle_request("session/query", &params)
            .expect_err("invalid query");
        assert_eq!(error, expected);
    }
}
