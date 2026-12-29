use super::Ask;
use super::AskKind;
use super::BusEvent;
use super::CommandReply;
use super::HostLink;
use super::UiCore;
use super::adopt_session;
use super::clear_session;
use super::create_session_with_preset;
use super::export_session;
use super::fork_session;
use super::read_default_model;
use super::rename_session;
use super::rename_session_for;
use super::resolve_default_agent_preset;
use super::set_session_archive;
use super::set_session_pin;
use super::setup;
use super::switch_session;
use super::teardown;
use super::test_support::*;
use crate::export::export_path_segment;
use crate::keys::ApprovalChoice;
use crate::keys::KeyAction;
use crate::model::Block;
use crate::model::Model;
use crossterm::event::KeyCode;
use serde_json::Value;
use serde_json::json;
use std::sync::mpsc::channel;

#[test]
fn setup_registers_and_teardown_unregisters_the_answerers() {
    let link = FakeLink::default();
    let host = host_exports(&link);
    // SAFETY: the fake vtable stays alive for the activation.
    let handle = unsafe { setup(std::ptr::from_ref(&host), std::ptr::null(), 0) };
    assert!(!handle.is_null(), "activation commits");
    let grants = link.grants.lock().expect("grants").clone();
    assert_eq!(
        grants,
        vec![
            ("approval".to_owned(), "tui-interaction".to_owned()),
            ("user-questions".to_owned(), "tui-interaction".to_owned()),
        ]
    );
    let registers: Vec<(String, u32, Value)> = link
        .calls()
        .into_iter()
        .filter(|(service, method, _)| {
            (service == "approval" && *method == 4)
                || (service == "user-questions" && *method == 1202)
        })
        .collect();
    assert_eq!(registers.len(), 2);
    assert_eq!(
        registers[0].2["endpoint"],
        json!({"service": "tui-interaction", "method": 11})
    );
    assert_eq!(
        registers[1].2["endpoint"],
        json!({"service": "tui-interaction", "method": 12})
    );
    // SAFETY: one activation, one teardown.
    unsafe { teardown(handle) };
    let unregisters: Vec<(String, u32, Value)> = link
        .calls()
        .into_iter()
        .filter(|(service, method, _)| {
            (service == "approval" && *method == 5)
                || (service == "user-questions" && *method == 1203)
        })
        .collect();
    assert_eq!(unregisters.len(), 2);
    assert_eq!(unregisters[0].2["token"], json!(1));
    assert_eq!(unregisters[1].2["token"], json!(2));
}

#[test]
fn ui_core_merges_every_source_through_the_loop_channels() {
    let mut core = UiCore::new("s1", "/work", Some("m".to_owned()), Some("p".to_owned()));
    core.apply_bus(BusEvent::Status {
        session_id: "s1".to_owned(),
        status: "running".to_owned(),
    });
    assert!(core.model.running);
    core.apply_bus(BusEvent::SessionEvent {
        session_id: "s1".to_owned(),
        event: unknown(
            1,
            "command/run",
            json!({"commandId": "c1", "name": "compact"}),
        ),
    });
    assert!(matches!(
        core.model.blocks.last(),
        Some(Block::Command { .. })
    ));
    core.apply_bus(BusEvent::SessionEvent {
        session_id: "s1".to_owned(),
        event: unknown(
            2,
            "command/done",
            json!({"commandId": "c1", "kind": "success", "text": "ok"}),
        ),
    });
    // The done text folds into the command row (the dsh command node
    // outcome), not a trailing notice.
    assert!(matches!(
        core.model.blocks.last(),
        Some(Block::Command { done: Some(notice), .. }) if notice.text == "ok"
    ));
    core.model.input = "/compact".to_owned();
    core.model.caret = 8;
    core.apply_command_reply(CommandReply {
        line: "/compact".to_owned(),
        reply: Ok(json!({"matched": true, "commandId": "c1", "result": {"kind": "success", "text": "ok"}})),
    });
    assert_eq!(core.model.input, "");
    assert_eq!(core.model.history, vec!["/compact".to_owned()]);
    core.apply_bus(BusEvent::Status {
        session_id: "s1".to_owned(),
        status: "idle".to_owned(),
    });
    assert!(!core.model.running);

    let (tx, rx) = channel();
    core.apply_ask(Ask {
        kind: AskKind::Approval {
            agent: "s1".to_owned(),
            tool: "bash".to_owned(),
            kind: "command".to_owned(),
            call_id: None,
            subject: None,
            reason: None,
        },
        reply: tx,
    });
    assert!(core.model.approval.is_some());
    assert_eq!(
        core.apply_key(key(KeyCode::Char('y')), 1_000),
        KeyAction::AnswerApproval(ApprovalChoice::AllowedOnce)
    );
    assert_eq!(
        rx.recv().expect("approval reply"),
        json!({"answer": "allowed-once"})
    );

    assert_eq!(core.apply_key(ctrl('c'), 2_000), KeyAction::ArmExit);
    assert_eq!(core.apply_key(ctrl('c'), 2_000), KeyAction::Exit(0));
    core.tick(2_001);
    assert!(core.model.exit_armed);
}

#[test]
fn double_ctrl_c_within_the_window_exits_and_expiry_rearms() {
    let mut core = UiCore::new("s1", "/work", None, None);
    assert_eq!(core.apply_key(ctrl('c'), 1_000), KeyAction::ArmExit);
    assert!(core.model.exit_armed);
    core.tick(4_001);
    assert!(!core.model.exit_armed, "the three-second window lapses");
    assert_eq!(core.apply_key(ctrl('c'), 4_002), KeyAction::ArmExit);
    assert_eq!(core.apply_key(ctrl('c'), 4_003), KeyAction::Exit(0));
}

#[test]
fn adopt_session_preflight_rejections() {
    let link = FakeLink::default();
    let host = HostLink::new(host_exports(&link));

    link.script(
        fr_wire::services::agent::SERVICE_NAME,
        fr_wire::services::agent::METHOD_LIVE,
        json!({"live": true}),
    );
    let error = adopt_session(&host, "s1", "/work", None, None, None).expect_err("live");
    assert!(error.contains("live in this process"), "{error}");

    let error = adopt_session(&host, "s1", "/work", None, None, None).expect_err("missing");
    assert!(error.contains("does not exist"), "{error}");

    let header = |extra: Value| {
        let mut value = json!({
            "version": 4,
            "id": "s1",
            "createdAt": 0,
            "cwd": "/work",
            "isSeeded": false,
        });
        value
            .as_object_mut()
            .expect("object")
            .extend(extra.as_object().expect("object").clone());
        value
    };
    let observe = (
        fr_wire::services::session_persistence::SERVICE_NAME,
        fr_wire::services::session_persistence::METHOD_SESSION_READ,
    );
    link.script(
        observe.0,
        observe.1,
        json!({"header": header(json!({"agentPreset": "custom"}))}),
    );
    // A preset-carrying header adopts (Phase 9f): the registry row
    // ships in every entry bundle and the driver mount re-applies the
    // recorded preset's faces on attach, so the former "the TUI runner
    // does not compose" refusal guarded a fact that no longer holds.
    // The header's preset rides back out so the footer names it from
    // the first frame (Phase 9h).
    let preset = adopt_session(&host, "s1", "/work", None, None, None).expect("preset adopts");
    assert_eq!(preset.as_deref(), Some("custom"));
    assert!(link.calls().iter().any(|(service, method, _)| {
        service == fr_wire::services::agent::SERVICE_NAME
            && *method == fr_wire::services::agent::METHOD_RESUME
    }));

    link.script(
        observe.0,
        observe.1,
        json!({"header": header(json!({"origin": "subagent"}))}),
    );
    let error = adopt_session(&host, "s1", "/work", None, None, None).expect_err("subagent");
    assert!(error.contains("subagent session"), "{error}");

    // A seeded fork is a user-visible conversation, not a subagent
    // child: the web `session.fork` opens it for prompting, so the TUI
    // preflight must admit it too (only a subagent origin is refused).
    link.script(
        observe.0,
        observe.1,
        json!({"header": header(json!({"parentSession": "s0", "isSeeded": true}))}),
    );
    adopt_session(&host, "s1", "/work", None, None, None).expect("fork adopts");

    let mut no_cwd = header(json!({}));
    no_cwd.as_object_mut().expect("object").remove("cwd");
    link.script(observe.0, observe.1, json!({"header": no_cwd}));
    let error = adopt_session(&host, "s1", "/work", None, None, None).expect_err("cwd missing");
    assert!(error.contains("recorded no working directory"), "{error}");

    link.script(
        observe.0,
        observe.1,
        json!({"header": header(json!({"cwd": "/other"}))}),
    );
    let error = adopt_session(&host, "s1", "/work", None, None, None).expect_err("cwd mismatch");
    assert!(error.contains(r#"was recorded in "/other""#), "{error}");

    link.script(observe.0, observe.1, json!({"header": header(json!({}))}));
    adopt_session(&host, "s1", "/work", None, None, None).expect("adopted");
    assert!(link.calls().iter().any(|(service, method, _)| {
        service == fr_wire::services::agent::SERVICE_NAME
            && *method == fr_wire::services::agent::METHOD_RESUME
    }));
}

/// The adopted-session resume carries the configured route — the dsh
/// resumer obligation: the driver seeds its first request from
/// `AgentOptions` only, so a route-less resume fails the first turn
/// with `has no provider/model` before any request is made (the TUI
/// followup that never started a turn). Pins the resume payload
/// fields against the headless runner's shape.
#[test]
fn adopt_session_resumes_with_the_configured_route() {
    let link = FakeLink::default();
    let host = HostLink::new(host_exports(&link));
    link.script(
        fr_wire::services::session_persistence::SERVICE_NAME,
        fr_wire::services::session_persistence::METHOD_SESSION_READ,
        json!({"header": {
            "version": 4,
            "id": "s1",
            "createdAt": 0,
            "cwd": "/work",
            "isSeeded": false,
        }}),
    );
    adopt_session(
        &host,
        "s1",
        "/work",
        Some("deepseek-official"),
        Some("deepseek-flash"),
        Some("high"),
    )
    .expect("adopted");
    let resume = link
        .calls()
        .into_iter()
        .find(|(service, method, _)| {
            service == fr_wire::services::agent::SERVICE_NAME
                && *method == fr_wire::services::agent::METHOD_RESUME
        })
        .expect("the resume call");
    assert_eq!(resume.2["provider"], "deepseek-official");
    assert_eq!(resume.2["model"], "deepseek-flash");
    assert_eq!(resume.2["reasoningEffort"], "high");
}

/// The TUI reads the default model selection through the
/// `agent-default-model` service (the dsh `agentDefaultModel`), so a
/// fresh session's create carries the row's route rather than no route at
/// all (the W6-f defect).
#[test]
fn create_session_carries_the_default_model_selection() {
    let link = FakeLink::default();
    let host = HostLink::new(host_exports(&link));
    link.script(
        fr_wire::services::agent_default_model::SERVICE_NAME,
        fr_wire::services::agent_default_model::METHOD_CURRENT_SELECTION,
        json!({"provider": "deepseek-official", "model": "deepseek-flash", "reasoningEffort": "high"}),
    );
    link.script(
        fr_wire::services::agent::SERVICE_NAME,
        fr_wire::services::agent::METHOD_CREATE,
        json!({"sessionId": "s-new"}),
    );
    let selection = read_default_model(&host);
    let provider = selection.get("provider").and_then(Value::as_str);
    let model_name = selection.get("model").and_then(Value::as_str);
    let effort = selection
        .get("reasoningEffort")
        .and_then(Value::as_str)
        .map(str::to_owned);
    create_session_with_preset(
        &host,
        "s-new",
        "/work",
        provider,
        model_name,
        effort.as_deref(),
        None,
    )
    .expect("created");
    let create = link
        .calls()
        .into_iter()
        .find(|(service, method, _)| {
            service == fr_wire::services::agent::SERVICE_NAME
                && *method == fr_wire::services::agent::METHOD_CREATE
        })
        .expect("the create call");
    assert_eq!(create.2["provider"], "deepseek-official");
    assert_eq!(create.2["model"], "deepseek-flash");
    assert_eq!(create.2["reasoningEffort"], "high");
}

/// A fresh session carries the resolved default Agent preset in
/// `meta.agentPreset` (the dsh `createAgent` meta arm), and the
/// resolve call reads the registry's default with no id.
#[test]
fn create_session_carries_the_resolved_default_preset() {
    let link = FakeLink::default();
    let host = HostLink::new(host_exports(&link));
    link.script(
        fr_wire::services::agent_presets::SERVICE_NAME,
        fr_wire::services::agent_presets::METHOD_RESOLVE,
        json!({ "agentPreset": "standard" }),
    );
    link.script(
        fr_wire::services::agent::SERVICE_NAME,
        fr_wire::services::agent::METHOD_CREATE,
        json!({ "sessionId": "s-new" }),
    );
    let preset = resolve_default_agent_preset(&host).expect("resolved");
    assert_eq!(preset, "standard");
    create_session_with_preset(&host, "s-new", "/work", None, None, None, Some(&preset))
        .expect("created");
    let calls = link.calls();
    let resolve = calls
        .iter()
        .find(|(service, method, _)| {
            service == fr_wire::services::agent_presets::SERVICE_NAME
                && *method == fr_wire::services::agent_presets::METHOD_RESOLVE
        })
        .expect("the resolve call");
    assert_eq!(resolve.2, json!({}), "the default arm names no id");
    let create = calls
        .iter()
        .find(|(service, method, _)| {
            service == fr_wire::services::agent::SERVICE_NAME
                && *method == fr_wire::services::agent::METHOD_CREATE
        })
        .expect("the create call");
    assert_eq!(create.2["meta"]["agentPreset"], "standard");
    assert_eq!(create.2["meta"]["cwd"], "/work");
}

/// A refused resolve leaves the session plain native: the create
/// payload names no preset at all.
#[test]
fn create_session_without_a_preset_omits_the_meta_key() {
    let link = FakeLink::default();
    let host = HostLink::new(host_exports(&link));
    link.failures.lock().expect("failures").push((
        fr_wire::services::agent_presets::SERVICE_NAME.to_owned(),
        fr_wire::services::agent_presets::METHOD_RESOLVE,
    ));
    link.script(
        fr_wire::services::agent::SERVICE_NAME,
        fr_wire::services::agent::METHOD_CREATE,
        json!({ "sessionId": "s-new" }),
    );
    assert!(resolve_default_agent_preset(&host).is_none());
    create_session_with_preset(&host, "s-new", "/work", None, None, None, None).expect("created");
    let create = link
        .calls()
        .into_iter()
        .find(|(service, method, _)| {
            service == fr_wire::services::agent::SERVICE_NAME
                && *method == fr_wire::services::agent::METHOD_CREATE
        })
        .expect("the create call");
    assert!(
        create.2["meta"].get("agentPreset").is_none(),
        "a plain session carries no preset key"
    );
}

/// `/clear` keeps the active route facts on the fresh view, so the
/// composer border and footer do not fall back to the colourless
/// `reasoning_effort = None` state.
#[test]
fn clear_session_keeps_the_active_route_and_effort() {
    let link = FakeLink::default();
    let host = HostLink::new(host_exports(&link));
    link.script(
        fr_wire::services::agent_presets::SERVICE_NAME,
        fr_wire::services::agent_presets::METHOD_RESOLVE,
        json!({ "agentPreset": "standard" }),
    );
    let mut model = Model::new("old", "/work");
    let mut session_id = "old".to_owned();
    clear_session(
        &host,
        &mut model,
        "/work",
        Some("deepseek-official"),
        Some("deepseek-flash"),
        Some("high"),
        &mut session_id,
    )
    .expect("cleared");
    assert_eq!(model.provider.as_deref(), Some("deepseek-official"));
    assert_eq!(model.model.as_deref(), Some("deepseek-flash"));
    assert_eq!(model.reasoning_effort.as_deref(), Some("high"));
}

/// `/clear` starts the same kind of session the boot create does: it
/// re-resolves the default preset and carries it, rather than
/// silently dropping to plain native.
#[test]
fn clear_session_carries_the_resolved_default_preset() {
    let link = FakeLink::default();
    let host = HostLink::new(host_exports(&link));
    link.script(
        fr_wire::services::agent_presets::SERVICE_NAME,
        fr_wire::services::agent_presets::METHOD_RESOLVE,
        json!({ "agentPreset": "standard" }),
    );
    // The create reply also rides the default echo (the freshly
    // minted id), so only the resolve is scripted.
    let mut model = Model::new("old", "/work");
    let mut session_id = "old".to_owned();
    clear_session(
        &host,
        &mut model,
        "/work",
        None,
        None,
        None,
        &mut session_id,
    )
    .expect("cleared");
    assert_ne!(session_id, "old", "a fresh session id");
    assert_eq!(model.agent_preset.as_deref(), Some("standard"));
    let calls = link.calls();
    let create = calls
        .iter()
        .find(|(service, method, _)| {
            service == fr_wire::services::agent::SERVICE_NAME
                && *method == fr_wire::services::agent::METHOD_CREATE
        })
        .expect("the create call");
    assert_eq!(create.2["meta"]["agentPreset"], "standard");
    assert!(
        calls.iter().any(|(service, method, body)| {
            service == fr_wire::services::agent::SERVICE_NAME
                && *method == fr_wire::services::agent::METHOD_DISPOSE
                && body["sessionId"] == "old"
        }),
        "the abandoned agent scope is disposed"
    );
    assert!(
        calls.iter().any(|(service, method, body)| {
            service == fr_wire::services::session_persistence::SERVICE_NAME
                && *method == fr_wire::services::session_persistence::METHOD_SESSION_DISPOSE
                && body["id"] == "old"
        }),
        "the abandoned session handle is disposed"
    );
}

/// Absent route facts stay absent in the resume payload: the driver
/// then fails the first request with the dsh error text instead of a
/// fabricated route.
#[test]
fn adopt_session_omits_an_absent_route() {
    let link = FakeLink::default();
    let host = HostLink::new(host_exports(&link));
    link.script(
        fr_wire::services::session_persistence::SERVICE_NAME,
        fr_wire::services::session_persistence::METHOD_SESSION_READ,
        json!({"header": {
            "version": 4,
            "id": "s1",
            "createdAt": 0,
            "cwd": "/work",
            "isSeeded": false,
        }}),
    );
    adopt_session(&host, "s1", "/work", None, None, None).expect("adopted");
    let resume = link
        .calls()
        .into_iter()
        .find(|(service, method, _)| {
            service == fr_wire::services::agent::SERVICE_NAME
                && *method == fr_wire::services::agent::METHOD_RESUME
        })
        .expect("the resume call");
    assert!(resume.2.get("provider").is_none());
    assert!(resume.2.get("model").is_none());
    assert!(resume.2.get("reasoningEffort").is_none());
}

#[test]
fn backfill_pages_a_long_live_log() {
    let link = FakeLink::default();
    let host = HostLink::new(host_exports(&link));
    let event = json!({
        "type": "user/message",
        "seq": 0,
        "time": 0,
        "data": {
            "id": "m1",
            "role": "user",
            "content": [{"type": "text", "text": "paged"}],
            "source": {"kind": "user"},
        },
        "surfaceOp": "append",
    });
    link.script(
        fr_wire::services::session_persistence::SERVICE_NAME,
        fr_wire::services::session_persistence::METHOD_SESSION_READ,
        json!({
            "header": {"id": "s1"},
            "inheritedEventCount": 0,
            "total": 1,
            "events": [],
        }),
    );
    link.script(
        fr_wire::services::session_persistence::SERVICE_NAME,
        fr_wire::services::session_persistence::METHOD_SESSION_READ,
        json!({"events": [event], "total": 1}),
    );
    let events = crate::backfill::read_session_log(&host, "s1").expect("paged log read");
    assert_eq!(events.len(), 1);
    let reads: Vec<Value> = link
        .calls()
        .into_iter()
        .filter_map(|(service, method, payload)| {
            (service == fr_wire::services::session_persistence::SERVICE_NAME
                && method == fr_wire::services::session_persistence::METHOD_SESSION_READ)
                .then_some(payload)
        })
        .collect();
    assert_eq!(reads.len(), 2, "probe plus one event page");
    assert_eq!(reads[0]["includeEvents"], json!(false));
    assert_eq!(reads[0]["includeSurface"], json!(false));
    assert_eq!(reads[1]["from"], json!(0));
    assert_eq!(reads[1]["to"], json!(1));
}

#[test]
fn backfill_read_failure_fails_the_launch() {
    let link = FakeLink::default();
    let host = HostLink::new(host_exports(&link));
    link.failures.lock().expect("failures").push((
        fr_wire::services::session_persistence::SERVICE_NAME.to_owned(),
        fr_wire::services::session_persistence::METHOD_SESSION_READ,
    ));
    let mut model = Model::new("s1", "/work");
    let error = crate::backfill::boot_backfill(&host, &mut model, Some("s1"))
        .expect_err("read failure must fail closed");
    assert!(error.contains("session cannot be loaded"), "{error}");
}

#[test]
fn backfill_non_liveness_read_failure_does_not_fall_back_to_cold_read() {
    let link = FakeLink::default();
    let host = HostLink::new(host_exports(&link));
    link.fail_with(
        fr_wire::services::session_persistence::SERVICE_NAME,
        fr_wire::services::session_persistence::METHOD_SESSION_READ,
        "session store busy",
    );
    let mut model = Model::new("s1", "/work");
    let error = crate::backfill::boot_backfill(&host, &mut model, Some("s1"))
        .expect_err("non-liveness read failure must fail closed");
    assert!(error.contains("session cannot be loaded"), "{error}");
    assert!(link.calls().iter().all(|(service, method, _)| !(service
        == fr_wire::services::session_persistence::SERVICE_NAME
        && *method == fr_wire::services::session_persistence::METHOD_PERSISTED_COLD_READ)));
}

#[test]
fn fresh_session_boot_skips_the_backfill_read() {
    let link = FakeLink::default();
    let host = HostLink::new(host_exports(&link));
    let mut model = Model::new("s1", "/work");
    crate::backfill::boot_backfill(&host, &mut model, None).expect("no read for a fresh boot");
    assert!(
        link.calls().iter().all(|(service, method, _)| !(service
            == fr_wire::services::session_persistence::SERVICE_NAME
            && *method == fr_wire::services::session_persistence::METHOD_SESSION_READ)),
        "a fresh boot must not touch the persistence read face"
    );
}

#[test]
fn empty_adopted_log_boots_an_empty_timeline() {
    let link = FakeLink::default();
    let host = HostLink::new(host_exports(&link));
    link.script(
        fr_wire::services::session_persistence::SERVICE_NAME,
        fr_wire::services::session_persistence::METHOD_SESSION_READ,
        json!({"events": [], "total": 0}),
    );
    let mut model = Model::new("s1", "/work");
    crate::backfill::boot_backfill(&host, &mut model, Some("s1"))
        .expect("an empty log boots cleanly");
    assert_eq!(model.blocks.len(), 0);
}

#[test]
fn route_preflight_rejects_unknown_provider() {
    let link = FakeLink::default();
    let host = HostLink::new(host_exports(&link));
    link.script(
        fr_wire::services::session_persistence::SERVICE_NAME,
        fr_wire::services::session_persistence::METHOD_SESSION_READ,
        json!({"events": [
            {
                "type": "request/header",
                "seq": 1,
                "time": 0,
                "data": {
                    "header": {
                        "config": {
                            "provider": "ghost-official",
                            "model": "ghost-model",
                        },
                    },
                    "reason": "initial",
                },
            },
        ]}),
    );
    link.script(
        fr_wire::services::llm::SERVICE_NAME,
        fr_wire::services::llm::METHOD_LIST_PROVIDERS,
        json!({"providers": [{"id": "deepseek-official", "name": "DeepSeek"}]}),
    );
    let mut model = Model::new("s1", "/work");
    let error = crate::backfill::boot_backfill(&host, &mut model, Some("s1"))
        .expect_err("unregistered route must fail the launch");
    assert!(
        error.contains(
            "session is complete, but route is currently unavailable (ghost-official/ghost-model)"
        ),
        "{error}"
    );
}

#[test]
fn route_preflight_skips_without_a_recorded_route() {
    let link = FakeLink::default();
    let host = HostLink::new(host_exports(&link));
    link.script(
        fr_wire::services::session_persistence::SERVICE_NAME,
        fr_wire::services::session_persistence::METHOD_SESSION_READ,
        json!({"events": [{
            "type": "user/message",
            "seq": 1,
            "time": 0,
            "data": {
                "id": "m1",
                "role": "user",
                "content": [{"type": "text", "text": "hi"}],
                "source": {"kind": "user"},
            },
            "surfaceOp": "append",
        }]}),
    );
    let mut model = Model::new("s1", "/work");
    crate::backfill::boot_backfill(&host, &mut model, Some("s1"))
        .expect("no recorded route skips the preflight");
    assert!(
        !link.calls().iter().any(|(service, method, _)| {
            service == fr_wire::services::llm::SERVICE_NAME
                && *method == fr_wire::services::llm::METHOD_LIST_PROVIDERS
        }),
        "no route must not query the provider registry"
    );
}

#[test]
fn header_shows_the_title_when_present() {
    let link = FakeLink::default();
    let host = HostLink::new(host_exports(&link));
    link.fail_with(
        fr_wire::services::session_persistence::SERVICE_NAME,
        fr_wire::services::session_persistence::METHOD_SESSION_READ,
        "dylib call(method=9) failed: {\"error\":\"session \\\"s2\\\" is not live in this store\"}",
    );
    link.script(
        fr_wire::services::session_persistence::SERVICE_NAME,
        fr_wire::services::session_persistence::METHOD_PERSISTED_COLD_READ,
        json!({"log": {"header": {"id": "s2"}, "inheritedEventCount": 0, "events": []}}),
    );
    link.script(
        fr_wire::services::session_title::SERVICE_NAME,
        fr_wire::services::session_title::METHOD_GET,
        json!({"snapshot": {"title": "my session", "messageSeqs": [1], "eventSeq": 2}}),
    );
    let mut model = Model::new("s1", "/work");
    crate::backfill::boot_backfill(&host, &mut model, Some("s1")).expect("title backfill");
    assert_eq!(model.title.as_deref(), Some("my session"));
}

#[test]
fn header_stays_two_lines_without_a_title() {
    let link = FakeLink::default();
    let host = HostLink::new(host_exports(&link));
    link.fail_with(
        fr_wire::services::session_persistence::SERVICE_NAME,
        fr_wire::services::session_persistence::METHOD_SESSION_READ,
        "dylib call(method=9) failed: {\"error\":\"session \\\"s2\\\" is not live in this store\"}",
    );
    link.script(
        fr_wire::services::session_persistence::SERVICE_NAME,
        fr_wire::services::session_persistence::METHOD_PERSISTED_COLD_READ,
        json!({"log": {"header": {"id": "s2"}, "inheritedEventCount": 0, "events": []}}),
    );
    link.script(
        fr_wire::services::session_title::SERVICE_NAME,
        fr_wire::services::session_title::METHOD_GET,
        json!({}),
    );
    let mut model = Model::new("s1", "/work");
    crate::backfill::boot_backfill(&host, &mut model, Some("s1")).expect("empty title");
    assert!(model.title.is_none());
}

#[test]
fn export_writes_the_canonical_log_the_persistence_owner_renders() {
    let link = FakeLink::default();
    let canonical = "{\"type\":\"session\",\"version\":4,\"id\":\"s-export\"}TRAILING";
    link.script(
        fr_wire::services::session_persistence::SERVICE_NAME,
        fr_wire::services::session_persistence::METHOD_PERSISTED_EXPORT_TEXT,
        json!({ "text": canonical.replace("TRAILING", "\n") }),
    );
    let exports = host_exports(&link);
    let host = HostLink::new(exports);
    let model = Model::new("s-export", "/work");
    let (notice, ok) = export_session(&host, &model);
    let root = std::env::temp_dir().join("fr-session-s-export");
    let path = root.join("session.v4.jsonl");
    let text = std::fs::read_to_string(&path).expect("the export file exists");
    let _ = std::fs::remove_dir_all(&root);
    assert!(ok, "{notice}");
    assert_eq!(
        text,
        canonical.replace("TRAILING", "\n"),
        "the written bytes are exactly the persistence owner's canonical text"
    );
    // The TUI never rebuilds the header itself: it must ask the
    // persistence owner for the export selector, not the cold read. The
    // lineage walk is the only other call an attachment-free export makes.
    assert_eq!(
        link.calls(),
        vec![
            (
                fr_wire::services::session_persistence::SERVICE_NAME.to_owned(),
                fr_wire::services::session_persistence::METHOD_PERSISTED_EXPORT_TEXT,
                json!({ "id": "s-export" }),
            ),
            (
                fr_wire::services::subagents::SERVICE_NAME.to_owned(),
                fr_wire::services::subagents::METHOD_LIST_DESCENDANTS,
                json!({ "rootSessionId": "s-export" }),
            ),
        ],
        "the export rides the canonical-text selector and the lineage walk"
    );
}

/// The sanitized segment is what the directory actually lands under: an
/// id carrying `../` never writes outside the temp directory.
#[test]
fn export_lands_under_the_sanitized_segment() {
    let link = FakeLink::default();
    link.script(
        fr_wire::services::session_persistence::SERVICE_NAME,
        fr_wire::services::session_persistence::METHOD_PERSISTED_EXPORT_TEXT,
        json!({ "text": "{\"type\":\"session\"}\n" }),
    );
    let exports = host_exports(&link);
    let host = HostLink::new(exports);
    let model = Model::new("../../escape", "/work");
    let (notice, ok) = export_session(&host, &model);
    let sanitized = std::env::temp_dir().join("fr-session-______escape");
    let escaped = std::env::temp_dir().join("../../escape");
    let landed =
        std::fs::read_to_string(sanitized.join("session.v4.jsonl")).expect("sanitized log");
    let _ = std::fs::remove_dir_all(&sanitized);
    assert!(ok, "{notice}");
    assert_eq!(landed, "{\"type\":\"session\"}\n");
    assert!(
        !escaped.exists(),
        "an id carrying dot segments never writes outside the temp directory"
    );
}

#[test]
fn export_keeps_the_session_when_the_persistence_face_refuses() {
    let link = FakeLink::default();
    link.failures.lock().expect("failures").push((
        fr_wire::services::session_persistence::SERVICE_NAME.to_owned(),
        fr_wire::services::session_persistence::METHOD_PERSISTED_EXPORT_TEXT,
    ));
    let exports = host_exports(&link);
    let host = HostLink::new(exports);
    let model = Model::new("s-nolog", "/work");
    let (notice, ok) = export_session(&host, &model);
    assert!(!ok, "{notice}");
    assert!(notice.contains("Export failed"), "{notice}");
    assert!(
        !std::env::temp_dir().join("fr-session-s-nolog").exists(),
        "a refused export must not leave a partial tree"
    );
}

/// The archive is the dsh layout: descendant logs under
/// `subagents/<id>/`, referenced images under `media/`, and referenced
/// files under `files/<prefix>/<digest>/`.
#[test]
fn export_writes_descendant_logs_under_their_own_directories() {
    let link = FakeLink::default();
    link.script(
        fr_wire::services::session_persistence::SERVICE_NAME,
        fr_wire::services::session_persistence::METHOD_PERSISTED_EXPORT_TEXT,
        json!({ "text": "{\"type\":\"session\",\"version\":4,\"id\":\"s-tree\"}\n" }),
    );
    link.script(
        fr_wire::services::subagents::SERVICE_NAME,
        fr_wire::services::subagents::METHOD_LIST_DESCENDANTS,
        json!({ "entries": [
            { "kind": "child", "id": "child-1", "label": "c", "status": "inactive" },
            { "kind": "diagnostic", "id": "broken", "reason": "unavailable" },
            { "kind": "child", "id": "child-2", "label": "d", "status": "inactive" },
        ] }),
    );
    for id in ["child-1", "child-2"] {
        link.script(
            fr_wire::services::session_persistence::SERVICE_NAME,
            fr_wire::services::session_persistence::METHOD_PERSISTED_EXPORT_TEXT,
            json!({ "text": format!("{{\"type\":\"session\",\"id\":\"{id}\"}}\n") }),
        );
    }
    let exports = host_exports(&link);
    let host = HostLink::new(exports);
    let model = Model::new("s-tree", "/work");
    let (notice, ok) = export_session(&host, &model);
    let root = std::env::temp_dir().join("fr-session-s-tree");
    let child_log = std::fs::read_to_string(
        root.join("subagents")
            .join("child-1")
            .join("session.v4.jsonl"),
    )
    .expect("the descendant log lands under its own directory");
    let second = root
        .join("subagents")
        .join("child-2")
        .join("session.v4.jsonl");
    let second_exists = second.is_file();
    let diagnostic_exists = root.join("subagents").join("broken").exists();
    let _ = std::fs::remove_dir_all(&root);
    assert!(ok, "{notice}");
    assert_eq!(
        child_log, "{\"type\":\"session\",\"id\":\"child-1\"}\n",
        "the descendant log is the canonical text"
    );
    assert!(second_exists, "every child row exports its own log");
    assert!(notice.contains("3 log(s)"), "{notice}");
    assert!(
        !diagnostic_exists,
        "a diagnostic row is not a session and exports no log"
    );
}

/// Every attachment a log references lands under its dsh path, read
/// through the attachments face with integrity verification.
#[test]
fn export_writes_referenced_images_and_files() {
    let link = FakeLink::default();
    let image_id = "sha256:aa11";
    let file_digest = "ab".repeat(32);
    let file_id = format!("sha256:{file_digest}");
    let user_event = json!({
        "type": "user/message",
        "seq": 0,
        "time": 1,
        "data": {
            "content": [
                { "type": "text", "text": "look" },
                {
                    "type": "image",
                    "attachment": {
                        "attachmentId": image_id,
                        "mediaType": "image/png",
                        "bytes": 4,
                        "width": 1,
                        "height": 1,
                    },
                },
                {
                    "type": "file",
                    "attachment": {
                        "attachmentId": file_id,
                        "name": "notes.txt",
                        "bytes": 7,
                    },
                },
            ],
        },
    });
    link.script(
        fr_wire::services::session_persistence::SERVICE_NAME,
        fr_wire::services::session_persistence::METHOD_PERSISTED_EXPORT_TEXT,
        json!({ "text": format!(
            "{{\"type\":\"session\",\"version\":4,\"id\":\"s-att\"}}\n{}\n",
            serde_json::to_string(&user_event).expect("json")
        ) }),
    );
    link.script(
        fr_wire::services::attachments::SERVICE_NAME,
        fr_wire::services::attachments::METHOD_READ_IMAGE,
        json!({
            "ref": {
                "attachmentId": image_id,
                "mediaType": "image/png",
                "bytes": 4,
                "width": 1,
                "height": 1,
            },
            "data": fr_wire::base64::encode_base64(b"\x89PNG"),
        }),
    );
    link.script(
        fr_wire::services::attachments::SERVICE_NAME,
        fr_wire::services::attachments::METHOD_READ_FILE,
        json!({
            "ref": { "attachmentId": file_id, "name": "notes.txt", "bytes": 7 },
            "data": fr_wire::base64::encode_base64(b"payload"),
        }),
    );
    let exports = host_exports(&link);
    let host = HostLink::new(exports);
    let model = Model::new("s-att", "/work");
    let (notice, ok) = export_session(&host, &model);
    let root = std::env::temp_dir().join("fr-session-s-att");
    let image = std::fs::read(root.join("media").join(format!("{image_id}.png")))
        .expect("the referenced image lands under media");
    let file = std::fs::read(
        root.join("files")
            .join("ab")
            .join(&file_digest)
            .join("notes.txt"),
    )
    .expect("the referenced file lands under files");
    let _ = std::fs::remove_dir_all(&root);
    assert!(ok, "{notice}");
    assert_eq!(image, b"\x89PNG");
    assert_eq!(file, b"payload");
    assert!(notice.contains("1 image(s)"), "{notice}");
    assert!(notice.contains("1 file(s)"), "{notice}");
}

/// A descendant whose log cannot be read aborts the export: a silent
/// hole in an archive is worse than a refusal.
#[test]
fn export_refuses_when_a_descendant_log_is_unreadable() {
    let link = FakeLink::default();
    link.script(
        fr_wire::services::session_persistence::SERVICE_NAME,
        fr_wire::services::session_persistence::METHOD_PERSISTED_EXPORT_TEXT,
        json!({ "text": "{\"type\":\"session\"}\n" }),
    );
    link.script(
        fr_wire::services::subagents::SERVICE_NAME,
        fr_wire::services::subagents::METHOD_LIST_DESCENDANTS,
        json!({ "entries": [{ "kind": "child", "id": "gone", "label": "g", "status": "inactive" }] }),
    );
    link.script(
        fr_wire::services::session_persistence::SERVICE_NAME,
        fr_wire::services::session_persistence::METHOD_PERSISTED_EXPORT_TEXT,
        json!({}),
    );
    let exports = host_exports(&link);
    let host = HostLink::new(exports);
    let model = Model::new("s-hole", "/work");
    let (notice, ok) = export_session(&host, &model);
    let root = std::env::temp_dir().join("fr-session-s-hole");
    let _ = std::fs::remove_dir_all(&root);
    assert!(!ok, "{notice}");
    assert!(notice.contains("subagent \"gone\""), "{notice}");
}

/// A referenced attachment the store refuses never exports forged bytes:
/// the archive fails loudly instead of writing a short or empty entry.
#[test]
fn export_refuses_when_a_referenced_attachment_is_unreadable() {
    let link = FakeLink::default();
    let file_id = format!("sha256:{}", "cd".repeat(32));
    let user_event = json!({
        "type": "user/message",
        "seq": 0,
        "time": 1,
        "data": {
            "content": [{
                "type": "file",
                "attachment": { "attachmentId": file_id, "name": "gone.bin", "bytes": 3 },
            }],
        },
    });
    link.script(
        fr_wire::services::session_persistence::SERVICE_NAME,
        fr_wire::services::session_persistence::METHOD_PERSISTED_EXPORT_TEXT,
        json!({ "text": format!(
            "{{\"type\":\"session\"}}\n{}\n",
            serde_json::to_string(&user_event).expect("json")
        ) }),
    );
    // No script for METHOD_READ_FILE: the fake answers `{}`, which has
    // no `data` field, so the read is a refusal.
    let exports = host_exports(&link);
    let host = HostLink::new(exports);
    let model = Model::new("s-badfile", "/work");
    let (notice, ok) = export_session(&host, &model);
    let root = std::env::temp_dir().join("fr-session-s-badfile");
    let _ = std::fs::remove_dir_all(&root);
    assert!(!ok, "{notice}");
    assert!(notice.contains("could not be read"), "{notice}");
}

/// A host-controlled session id cannot shape the export path: every
/// character outside `[A-Za-z0-9_-]` becomes `_`, so `../` and
/// separators stay inside the temp directory (the dsh
/// `safeSessionIdSegment` rule).
#[test]
fn export_path_segment_neutralizes_untrusted_ids() {
    assert_eq!(export_path_segment("s-export"), "s-export");
    assert_eq!(export_path_segment("abc_123-XYZ"), "abc_123-XYZ");
    // Dots and separators are both neutralized: `..` cannot survive as
    // a parent-directory hop.
    assert_eq!(export_path_segment("../../etc/passwd"), "______etc_passwd");
    assert_eq!(export_path_segment("a/b\\c"), "a_b_c");
    assert_eq!(export_path_segment(""), "");
}

#[test]
fn rename_session_for_targets_other_session_without_touching_current_title() {
    let link = FakeLink::default();
    let host = HostLink::new(host_exports(&link));
    link.script(
        fr_wire::services::session_title::SERVICE_NAME,
        fr_wire::services::session_title::METHOD_RENAME,
        json!({"snapshot": {"title": "New child"}}),
    );
    let mut model = Model::new("s1", "/work");
    model.title = Some("Current".to_owned());
    let accepted = rename_session_for(&host, &mut model, "child-1", "New child").expect("renamed");
    assert_eq!(accepted, "New child");
    assert_eq!(model.title.as_deref(), Some("Current"));
    let calls = link.calls();
    let (_, method, payload) = calls.last().expect("rename call");
    assert_eq!(*method, fr_wire::services::session_title::METHOD_RENAME);
    assert_eq!(payload["id"], json!("child-1"));
    assert_eq!(payload["title"], json!("New child"));
}

#[test]
fn switch_session_replays_the_target_before_disposing_the_current_one() {
    let link = FakeLink::default();
    let host = HostLink::new(host_exports(&link));
    link.fail_with(
        fr_wire::services::session_persistence::SERVICE_NAME,
        fr_wire::services::session_persistence::METHOD_SESSION_READ,
        "dylib call(method=9) failed: {\"error\":\"session \\\"s2\\\" is not live in this store\"}",
    );
    let cold_reply = json!({"log": {"header": {
        "version": 4, "id": "s2", "createdAt": 1,
        "cwd": "/work", "isSeeded": false, "agentPreset": "minimal",
    }, "inheritedEventCount": 0, "events": []}});
    link.script(
        fr_wire::services::session_persistence::SERVICE_NAME,
        fr_wire::services::session_persistence::METHOD_PERSISTED_COLD_READ,
        cold_reply.clone(),
    );
    link.script(
        fr_wire::services::session_persistence::SERVICE_NAME,
        fr_wire::services::session_persistence::METHOD_PERSISTED_COLD_READ,
        cold_reply,
    );
    link.script(
        fr_wire::services::session_title::SERVICE_NAME,
        fr_wire::services::session_title::METHOD_GET,
        json!({"snapshot": {"title": "Target title"}}),
    );
    let mut model = Model::new("s1", "/work");
    model.show_reasoning = false;
    model.provider = Some("deepseek-official".to_owned());
    model.model = Some("deepseek-flash".to_owned());
    model.reasoning_effort = Some("high".to_owned());
    model.agent_preset = Some("standard".to_owned());
    switch_session(
        &host,
        &mut model,
        "s2",
        "/work",
        Some("deepseek-official"),
        Some("deepseek-flash"),
        Some("high"),
    )
    .expect("switch succeeds");
    assert_eq!(model.session_id, "s2");
    assert_eq!(model.title.as_deref(), Some("Target title"));
    assert_eq!(model.agent_preset.as_deref(), Some("minimal"));
    assert!(!model.show_reasoning, "the UI gate survives the switch");
    let calls = link.calls();
    assert!(calls.iter().any(|(service, method, _)| {
        service == fr_wire::services::session_persistence::SERVICE_NAME
            && *method == fr_wire::services::session_persistence::METHOD_SESSION_READ
    }));
    assert!(calls.iter().any(|(service, method, payload)| {
        service == fr_wire::services::session_persistence::SERVICE_NAME
            && *method == fr_wire::services::session_persistence::METHOD_PERSISTED_COLD_READ
            && payload["id"] == json!("s2")
    }));
    assert!(calls.iter().any(|(service, method, payload)| {
        service == fr_wire::services::agent::SERVICE_NAME
            && *method == fr_wire::services::agent::METHOD_RESUME
            && payload["sessionId"] == json!("s2")
            && payload["provider"] == json!("deepseek-official")
    }));
    assert!(calls.iter().any(|(service, method, payload)| {
        service == fr_wire::services::agent::SERVICE_NAME
            && *method == fr_wire::services::agent::METHOD_DISPOSE
            && payload["sessionId"] == json!("s1")
    }));
}

#[test]
fn rename_updates_the_header_title() {
    let link = FakeLink::default();
    let host = HostLink::new(host_exports(&link));
    link.script(
        fr_wire::services::session_title::SERVICE_NAME,
        fr_wire::services::session_title::METHOD_RENAME,
        json!({"snapshot": {"title": "New title"}}),
    );
    let mut model = Model::new("s1", "/work");
    let title = rename_session(&host, &mut model, "New title").expect("rename");
    assert_eq!(title, "New title");
    assert_eq!(model.title.as_deref(), Some("New title"));
}

#[test]
fn fork_creates_a_seeded_child_and_switches_to_it() {
    let link = FakeLink::default();
    let host = HostLink::new(host_exports(&link));
    link.script(
        fr_wire::services::session_persistence::SERVICE_NAME,
        fr_wire::services::session_persistence::METHOD_SESSION_FORK_SEED,
        json!({
            "seed": [],
            "inheritedEventCount": 0,
            "cwd": "/stale-header-cwd",
            "agentPreset": "minimal",
        }),
    );
    link.script(
        fr_wire::services::session_persistence::SERVICE_NAME,
        fr_wire::services::session_persistence::METHOD_SESSION_READ,
        json!({"events": []}),
    );
    let mut model = Model::new("s1", "/work");
    model.provider = Some("deepseek-official".to_owned());
    model.model = Some("deepseek-flash".to_owned());
    let child = fork_session(
        &host,
        &mut model,
        Some(7),
        "/current-cwd",
        Some("deepseek-official"),
        Some("deepseek-flash"),
        Some("high"),
    )
    .expect("fork succeeds");
    assert_eq!(model.session_id, child);
    assert_eq!(model.cwd, "/current-cwd");
    assert_eq!(model.agent_preset.as_deref(), Some("minimal"));
    let calls = link.calls();
    assert!(calls.iter().any(|(service, method, payload)| {
        service == fr_wire::services::session_persistence::SERVICE_NAME
            && *method == fr_wire::services::session_persistence::METHOD_SESSION_FORK_SEED
            && payload["source"] == json!("s1")
            && payload["boundary"] == json!(7)
    }));
    assert!(calls.iter().any(|(service, method, payload)| {
        service == fr_wire::services::agent::SERVICE_NAME
            && *method == fr_wire::services::agent::METHOD_CREATE_FROM_DATA
            && payload["sessionId"] == json!(child)
            && payload["cwd"] == json!("/current-cwd")
            && payload["meta"]["cwd"] == json!("/current-cwd")
            && payload["meta"].get("parentSession").is_none()
            && payload["meta"]["isSeeded"] == json!(true)
            && payload["inheritedEventCount"] == json!(0)
    }));
    assert!(calls.iter().any(|(service, method, payload)| {
        service == fr_wire::services::agent::SERVICE_NAME
            && *method == fr_wire::services::agent::METHOD_DISPOSE
            && payload["sessionId"] == json!("s1")
    }));
}

#[test]
fn pin_and_archive_call_the_workspace_registry() {
    let link = FakeLink::default();
    let host = HostLink::new(host_exports(&link));
    set_session_pin(&host, "s1", true).expect("pin");
    set_session_pin(&host, "s1", false).expect("unpin");
    set_session_archive(&host, "s1", true).expect("archive");
    set_session_archive(&host, "s1", false).expect("unarchive");
    let calls = link.calls();
    for expected in [
        fr_wire::services::workspace::METHOD_PIN_SESSION,
        fr_wire::services::workspace::METHOD_UNPIN_SESSION,
        fr_wire::services::workspace::METHOD_ARCHIVE_SESSION,
        fr_wire::services::workspace::METHOD_UNARCHIVE_SESSION,
    ] {
        assert!(
            calls.iter().any(|(service, method, payload)| {
                service == fr_wire::services::workspace::SERVICE_NAME
                    && *method == expected
                    && payload["sessionId"] == json!("s1")
            }),
            "missing workspace method {expected}: {calls:?}"
        );
    }
    link.failures.lock().expect("failures").push((
        fr_wire::services::workspace::SERVICE_NAME.to_owned(),
        fr_wire::services::workspace::METHOD_PIN_SESSION,
    ));
    assert!(set_session_pin(&host, "s1", true).is_err());
}

#[test]
fn leaving_a_session_abandons_its_interaction_lanes() {
    let mut core = UiCore::new("s1", "/work", None, None);
    let (approval_tx, approval_rx) = channel();
    core.pending_approval = Some(approval_tx);
    let (question_tx, question_rx) = channel();
    core.pending_question = Some(question_tx);
    let (queued_tx, queued_rx) = channel();
    let mut deferred = vec![Ask {
        kind: AskKind::Approval {
            agent: "s1".to_owned(),
            tool: "bash".to_owned(),
            kind: "command".to_owned(),
            call_id: None,
            subject: None,
            reason: None,
        },
        reply: queued_tx,
    }];
    core.abandon_session_interactions(&mut deferred);
    assert_eq!(
        approval_rx.recv().expect("approval lane replies")["answer"],
        json!("delegate")
    );
    assert_eq!(
        question_rx.recv().expect("question lane replies")["delegate"],
        json!(true)
    );
    assert!(
        queued_rx.recv().is_err(),
        "an unapplied ask is dropped so its parked serve arm delegates"
    );
    assert!(deferred.is_empty());
}
