// Rust guideline compliant 2026-12-31
//! Phase 10 slice 2a session list/create parity: the summary projection
//! block (`projections` + `blank` + `lastPromptAt` recency) and the named
//! blank reuse placement rule.

use serde_json::json;

use fr_wire::services::{
    agent, agent_default_model, agent_presets, session_persistence, session_projections,
};

use super::tests::{Scripted, code, failure_of, run, value};

#[test]
fn list_attaches_projection_hints_and_blank_metadata() {
    let services = Scripted::default()
        .with(
            session_persistence::SERVICE_NAME,
            session_persistence::METHOD_PERSISTED_LIST,
            Ok(json!({
                "sessions": [
                    {"header": {"id": "live", "createdAt": 100, "cwd": "/a"}},
                    {"header": {"id": "cold", "createdAt": 200, "cwd": "/a"}}
                ]
            })),
        )
        .with(
            agent::SERVICE_NAME,
            agent::METHOD_LIVE_SET,
            Ok(json!({ "live": { "live": true, "cold": false } })),
        )
        .with(
            agent::SERVICE_NAME,
            agent::METHOD_STATUS,
            Ok(json!({ "status": "idle" })),
        )
        .with(
            session_projections::SERVICE_NAME,
            session_projections::METHOD_CHECKPOINT,
            Ok(json!({ "rows": { "sessionListMetadata": { "ver": 1, "seq": 7, "val": {} } } })),
        )
        .with(
            session_projections::SERVICE_NAME,
            session_projections::METHOD_VIEW,
            Ok(json!({
                "asOfSeq": 7,
                "values": {
                    "title": "Live",
                    "sessionListMetadata": { "blank": true, "lastPromptAt": 150 }
                }
            })),
        )
        .with(
            "session-projection-cache",
            0,
            Ok(json!({
                "snapshot": {
                    "asOfSeq": 9,
                    "values": {
                        "title": "Cold",
                        "sessionListMetadata": { "blank": false, "lastPromptAt": 400 }
                    }
                }
            })),
        );
    let items = value(run(&services, "list", &json!({})))["items"]
        .as_array()
        .cloned()
        .expect("items");
    let of = |id: &str| {
        items
            .iter()
            .find(|row| row["sessionId"] == json!(id))
            .expect("row")
    };
    let live = of("live");
    assert_eq!(live["blank"], json!(true));
    assert_eq!(
        live["updatedAt"],
        json!(150),
        "lastPromptAt wins over createdAt"
    );
    assert_eq!(live["projections"]["kind"], json!("sequenced"));
    assert_eq!(live["projections"]["asOfSeq"], json!(7));
    assert_eq!(
        live["projections"]["values"]["sessionListMetadata"]["blank"],
        json!(true)
    );

    let cold = of("cold");
    assert_eq!(cold["blank"], json!(false));
    assert_eq!(cold["updatedAt"], json!(400));
    assert_eq!(cold["projections"]["kind"], json!("cached"));
    assert_eq!(cold["projections"]["asOfSeq"], json!(9));

    // A cache miss leaves the row without hints and with the header facts:
    // blank defaults to false and updatedAt stays createdAt.
    let miss = Scripted::default()
        .with(
            session_persistence::SERVICE_NAME,
            session_persistence::METHOD_PERSISTED_LIST,
            Ok(json!({
                "sessions": [{"header": {"id": "bare", "createdAt": 300, "cwd": "/a"}}]
            })),
        )
        .with(
            agent::SERVICE_NAME,
            agent::METHOD_LIVE_SET,
            Ok(json!({ "live": { "bare": false } })),
        );
    let items = value(run(&miss, "list", &json!({})))["items"]
        .as_array()
        .cloned()
        .expect("items");
    let bare = &items[0];
    assert_eq!(bare["blank"], json!(false));
    assert_eq!(bare["updatedAt"], json!(300));
    assert!(bare.get("projections").is_none());
}

#[test]
#[expect(
    clippy::too_many_lines,
    reason = "one placement scenario pinning archived, foreign-workspace, and reusable member arms"
)]
fn create_ignores_an_archived_or_foreign_named_blank() {
    let baseline = |sessions: &[&str], archived: &[&str]| {
        Ok(json!({
            "items": [{
                "workspaceId": "w1",
                "path": "/work/ws",
                "sessionIds": sessions,
            }],
            "archivedSessionIds": archived,
            "pinnedSessionIds": [],
        }))
    };
    let forwarded_id = |services: &Scripted| -> String {
        services
            .calls()
            .into_iter()
            .find(|(service, method, _)| {
                service == agent::SERVICE_NAME && *method == agent::METHOD_CREATE
            })
            .map(|(_, _, payload)| {
                payload["sessionId"]
                    .as_str()
                    .expect("create carries a sessionId")
                    .to_owned()
            })
            .expect("create forwarded")
    };

    // Archived: never reused, even when it is a workspace member.
    let stored = |id: &str| {
        Ok(json!({ "sessions": [
            { "header": { "id": id, "createdAt": 1, "cwd": "/work/ws" } }
        ] }))
    };
    let archived = Scripted::default()
        .with(
            session_persistence::SERVICE_NAME,
            session_persistence::METHOD_PERSISTED_LIST,
            stored("archived"),
        )
        .with(
            agent::SERVICE_NAME,
            agent::METHOD_LIVE_SET,
            Ok(json!({ "live": {} })),
        )
        .with(
            fr_wire::services::workspace::SERVICE_NAME,
            fr_wire::services::workspace::METHOD_BASELINE,
            baseline(&["archived"], &["archived"]),
        )
        .with(
            agent::SERVICE_NAME,
            agent::METHOD_CREATE,
            Ok(json!({ "sessionId": "created" })),
        )
        .with(
            fr_wire::services::workspace::SERVICE_NAME,
            fr_wire::services::workspace::METHOD_ATTACH_SESSION,
            Ok(json!({ "workspace": { "workspaceId": "w1" } })),
        );
    let created = value(run(
        &archived,
        "create",
        &json!({ "workspaceId": "w1", "sessionId": "archived" }),
    ));
    assert_eq!(created["sessionId"], "created");
    assert_ne!(forwarded_id(&archived), "archived");

    // A member of another Workspace: not reusable under the requested one.
    let foreign = Scripted::default()
        .with(
            session_persistence::SERVICE_NAME,
            session_persistence::METHOD_PERSISTED_LIST,
            stored("foreign"),
        )
        .with(
            agent::SERVICE_NAME,
            agent::METHOD_LIVE_SET,
            Ok(json!({ "live": {} })),
        )
        .with(
            fr_wire::services::workspace::SERVICE_NAME,
            fr_wire::services::workspace::METHOD_BASELINE,
            baseline(&["member"], &[]),
        )
        .with(
            agent::SERVICE_NAME,
            agent::METHOD_CREATE,
            Ok(json!({ "sessionId": "created" })),
        )
        .with(
            fr_wire::services::workspace::SERVICE_NAME,
            fr_wire::services::workspace::METHOD_ATTACH_SESSION,
            Ok(json!({ "workspace": { "workspaceId": "w1" } })),
        );
    let created = value(run(
        &foreign,
        "create",
        &json!({ "workspaceId": "w1", "sessionId": "foreign" }),
    ));
    assert_eq!(created["sessionId"], "created");
    assert_ne!(forwarded_id(&foreign), "foreign");

    // A stored Session recorded under another directory: refused as
    // `session/conflict` (the dsh `namesDirectory` arm) instead of minted.
    let elsewhere = Scripted::default()
        .with(
            session_persistence::SERVICE_NAME,
            session_persistence::METHOD_PERSISTED_LIST,
            Ok(json!({ "sessions": [
                { "header": { "id": "elsewhere", "createdAt": 1, "cwd": "/other" } }
            ] })),
        )
        .with(
            agent::SERVICE_NAME,
            agent::METHOD_LIVE_SET,
            Ok(json!({ "live": {} })),
        )
        .with(
            fr_wire::services::workspace::SERVICE_NAME,
            fr_wire::services::workspace::METHOD_BASELINE,
            baseline(&["elsewhere"], &[]),
        );
    let failure = failure_of(run(
        &elsewhere,
        "create",
        &json!({ "workspaceId": "w1", "sessionId": "elsewhere" }),
    ));
    assert_eq!(failure.error.code, "session/conflict");
    assert_eq!(
        failure.error.message,
        "session \"elsewhere\" belongs to \"/other\", not \"/work/ws\""
    );
    assert_eq!(
        failure.error.details,
        json!({ "sessionId": "elsewhere", "requestedCwd": "/work/ws", "existingCwd": "/other" })
    );
    assert!(
        !elsewhere.calls().iter().any(|(service, method, _)| {
            service == agent::SERVICE_NAME
                && (*method == agent::METHOD_CREATE || *method == agent::METHOD_RESUME)
        }),
        "a cwd conflict refuses before any Agent create or resume"
    );

    // An unarchived member of the requested Workspace: reused as named.
    let member = Scripted::default()
        .with(
            session_persistence::SERVICE_NAME,
            session_persistence::METHOD_PERSISTED_LIST,
            stored("member"),
        )
        .with(
            agent::SERVICE_NAME,
            agent::METHOD_LIVE_SET,
            Ok(json!({ "live": {} })),
        )
        .with(
            session_persistence::SERVICE_NAME,
            session_persistence::METHOD_PERSISTED_COLD_READ,
            Ok(json!({ "log": { "events": [] } })),
        )
        .with(
            fr_wire::services::workspace::SERVICE_NAME,
            fr_wire::services::workspace::METHOD_BASELINE,
            baseline(&["member"], &[]),
        )
        .with(
            agent::SERVICE_NAME,
            agent::METHOD_RESUME,
            Ok(json!({ "sessionId": "member" })),
        )
        .with(
            session_projections::SERVICE_NAME,
            session_projections::METHOD_STATE_OF,
            Ok(json!({ "state": { "openTurnStartSeq": null, "lastTurn": 0 } })),
        )
        .with(
            fr_wire::services::workspace::SERVICE_NAME,
            fr_wire::services::workspace::METHOD_ATTACH_SESSION,
            Ok(json!({ "workspace": { "workspaceId": "w1" } })),
        );
    let created = value(run(
        &member,
        "create",
        &json!({ "workspaceId": "w1", "sessionId": "member" }),
    ));
    assert_eq!(created["sessionId"], "member");
    assert!(
        !member.calls().iter().any(|(service, method, _)| {
            service == agent::SERVICE_NAME && *method == agent::METHOD_CREATE
        }),
        "an existing reusable blank is resumed, never created again"
    );
    assert!(member.calls().iter().any(|(service, method, _)| {
        service == agent::SERVICE_NAME && *method == agent::METHOD_RESUME
    }));
}

#[test]
fn create_rejects_workspace_and_cwd_together_and_forwards_a_create() {
    assert_eq!(
        code(&run(
            &Scripted::default()
                .with(
                    session_persistence::SERVICE_NAME,
                    session_persistence::METHOD_PERSISTED_LIST,
                    Ok(json!({ "sessions": [] })),
                )
                .with(
                    agent::SERVICE_NAME,
                    agent::METHOD_LIVE_SET,
                    Ok(json!({ "live": {} })),
                ),
            "create",
            &json!({ "workspaceId": "w1", "cwd": "/x" })
        )),
        "gateway/bad-request"
    );

    // The composeAgent chain resolves the named preset through the
    // registry (the readDocument resolve face) before the create (W3-b).
    let services = Scripted::default()
        .with(
            fr_wire::services::workspace::SERVICE_NAME,
            fr_wire::services::workspace::METHOD_BASELINE,
            Ok(json!({
                "items": [],
                "archivedSessionIds": [],
                "pinnedSessionIds": [],
            })),
        )
        .with(
            session_persistence::SERVICE_NAME,
            session_persistence::METHOD_PERSISTED_LIST,
            Ok(json!({ "sessions": [] })),
        )
        .with(
            agent::SERVICE_NAME,
            agent::METHOD_LIVE_SET,
            Ok(json!({ "live": {} })),
        )
        .with(
            agent_presets::SERVICE_NAME,
            agent_presets::METHOD_READ_DOCUMENT,
            Ok(json!({"agentPreset": "p", "content": "plugins: []"})),
        )
        .with(
            agent::SERVICE_NAME,
            agent::METHOD_CREATE,
            Ok(json!({ "sessionId": "session-fixed" })),
        )
        .with(
            session_persistence::SERVICE_NAME,
            session_persistence::METHOD_SESSION_APPEND,
            Ok(json!({})),
        );
    let created = value(run(
        &services,
        "create",
        &json!({ "sessionId": "session-fixed", "cwd": "/work", "agentPreset": "p" }),
    ));
    assert_eq!(created["sessionId"], "session-fixed");
    assert_eq!(created["agentPreset"], "p");
    let (_, _, payload) = services
        .calls()
        .into_iter()
        .find(|(service, method, _)| {
            service == agent::SERVICE_NAME && *method == agent::METHOD_CREATE
        })
        .expect("create forwarded");
    assert_eq!(payload["cwd"], "/work");
    assert_eq!(payload["meta"]["cwd"], "/work");
}

#[test]
fn create_carries_the_default_model_selection() {
    // The W6-f defect: a web-created session carried no route, so its first
    // turn died on the driver's `has no provider/model` diagnostic. The
    // create arm now spreads the composition's default selection, exactly as
    // the dsh `agents.createSession` spreads `agentOptions`.
    let services = Scripted::default()
        .with(
            session_persistence::SERVICE_NAME,
            session_persistence::METHOD_PERSISTED_LIST,
            Ok(json!({ "items": [] })),
        )
        .with(
            agent::SERVICE_NAME,
            agent::METHOD_LIVE_SET,
            Ok(json!({ "live": {} })),
        )
        .with(
            agent_default_model::SERVICE_NAME,
            agent_default_model::METHOD_CURRENT_SELECTION,
            Ok(json!({ "provider": "deepseek-official", "model": "deepseek-flash" })),
        )
        .with(
            agent::SERVICE_NAME,
            agent::METHOD_CREATE,
            Ok(json!({ "sessionId": "session-new" })),
        );
    value(run(
        &services,
        "create",
        &json!({ "sessionId": "session-new", "cwd": "/tmp" }),
    ));
    let (_, _, create) = services
        .calls()
        .into_iter()
        .find(|(service, method, _)| {
            service == agent::SERVICE_NAME && *method == agent::METHOD_CREATE
        })
        .expect("create");
    assert_eq!(create["provider"], "deepseek-official");
    assert_eq!(create["model"], "deepseek-flash");
}

#[test]
fn create_reuses_a_live_blank_without_create_or_resume() {
    let services = Scripted::default()
        .with(
            session_persistence::SERVICE_NAME,
            session_persistence::METHOD_PERSISTED_LIST,
            Ok(json!({ "sessions": [
                { "header": { "id": "live-blank", "createdAt": 1, "cwd": "/work/ws" } }
            ] })),
        )
        .with(
            agent::SERVICE_NAME,
            agent::METHOD_LIVE_SET,
            Ok(json!({ "live": { "live-blank": true } })),
        )
        .with(
            session_projections::SERVICE_NAME,
            session_projections::METHOD_STATE_OF,
            Ok(json!({ "state": { "openTurnStartSeq": null, "lastTurn": 0 } })),
        )
        .with(
            fr_wire::services::workspace::SERVICE_NAME,
            fr_wire::services::workspace::METHOD_BASELINE,
            Ok(json!({
                "items": [{
                    "workspaceId": "w1",
                    "path": "/work/ws",
                    "sessionIds": ["live-blank"],
                }],
                "archivedSessionIds": [],
                "pinnedSessionIds": [],
            })),
        )
        .with(
            fr_wire::services::workspace::SERVICE_NAME,
            fr_wire::services::workspace::METHOD_ATTACH_SESSION,
            Ok(json!({ "workspace": { "workspaceId": "w1" } })),
        );
    let created = value(run(
        &services,
        "create",
        &json!({ "workspaceId": "w1", "sessionId": "live-blank" }),
    ));
    assert_eq!(created["sessionId"], "live-blank");
    let calls = services.calls();
    assert!(
        !calls.iter().any(|(service, method, _)| {
            service == agent::SERVICE_NAME
                && (*method == agent::METHOD_CREATE || *method == agent::METHOD_RESUME)
        }),
        "a live reusable blank is neither created nor resumed"
    );
}

#[test]
fn a_started_named_session_is_not_reused_and_a_fresh_one_is_minted() {
    let services = Scripted::default()
        .with(
            session_persistence::SERVICE_NAME,
            session_persistence::METHOD_PERSISTED_LIST,
            Ok(json!({ "sessions": [
                { "header": { "id": "session-started", "createdAt": 1, "cwd": "/work" } }
            ] })),
        )
        .with(
            agent::SERVICE_NAME,
            agent::METHOD_LIVE_SET,
            Ok(json!({ "live": {} })),
        )
        .with(
            session_persistence::SERVICE_NAME,
            session_persistence::METHOD_PERSISTED_COLD_READ,
            Ok(json!({ "log": { "events": [{ "type": "turn/start" }] } })),
        )
        .with(
            agent_presets::SERVICE_NAME,
            agent_presets::METHOD_READ_DOCUMENT,
            Ok(json!({"agentPreset": "ptc", "content": "plugins: []"})),
        )
        .with(
            session_projections::SERVICE_NAME,
            session_projections::METHOD_STATE_OF,
            Ok(json!({"state": {"openTurnStartSeq": 4, "lastTurn": 1}})),
        )
        .with(
            fr_wire::services::workspace::SERVICE_NAME,
            fr_wire::services::workspace::METHOD_BASELINE,
            Ok(json!({
                "items": [],
                "archivedSessionIds": [],
                "pinnedSessionIds": [],
            })),
        )
        .with(
            agent::SERVICE_NAME,
            agent::METHOD_CREATE,
            Ok(json!({ "sessionId": "session-minted" })),
        )
        .with(
            session_persistence::SERVICE_NAME,
            session_persistence::METHOD_SESSION_APPEND,
            Ok(json!({})),
        );
    let created = value(run(
        &services,
        "create",
        &json!({ "sessionId": "session-started", "cwd": "/work", "agentPreset": "ptc" }),
    ));
    assert_ne!(created["sessionId"], "session-started");
    let payload = services
        .calls()
        .into_iter()
        .find(|(service, method, _)| {
            service == agent::SERVICE_NAME && *method == agent::METHOD_CREATE
        })
        .map(|(_, _, payload)| payload)
        .expect("create forwarded");
    assert_ne!(
        payload["sessionId"], "session-started",
        "a started named session is never reused"
    );
    assert_eq!(payload["meta"]["agentPreset"], "ptc");
}

#[test]
fn create_surfaces_a_baseline_failure_for_an_existing_named_session() {
    let services = Scripted::default()
        .with(
            session_persistence::SERVICE_NAME,
            session_persistence::METHOD_PERSISTED_LIST,
            Ok(json!({ "sessions": [
                { "header": { "id": "s1", "createdAt": 1, "cwd": "/work" } }
            ] })),
        )
        .with(
            agent::SERVICE_NAME,
            agent::METHOD_LIVE_SET,
            Ok(json!({ "live": {} })),
        )
        .with(
            fr_wire::services::workspace::SERVICE_NAME,
            fr_wire::services::workspace::METHOD_BASELINE,
            Err("workspace registry unavailable".to_owned()),
        );
    let failure = failure_of(run(
        &services,
        "create",
        &json!({ "sessionId": "s1", "cwd": "/work" }),
    ));
    assert_eq!(failure.error.code, "gateway/internal");
    assert!(
        failure
            .error
            .message
            .contains("workspace registry unavailable"),
        "the baseline failure is surfaced: {}",
        failure.error.message
    );
}

#[test]
fn create_mints_a_fresh_session_for_a_live_started_named_session() {
    let services = Scripted::default()
        .with(
            session_persistence::SERVICE_NAME,
            session_persistence::METHOD_PERSISTED_LIST,
            Ok(json!({ "sessions": [
                { "header": { "id": "live-started", "createdAt": 1, "cwd": "/work" } }
            ] })),
        )
        .with(
            agent::SERVICE_NAME,
            agent::METHOD_LIVE_SET,
            Ok(json!({ "live": { "live-started": true } })),
        )
        .with(
            session_projections::SERVICE_NAME,
            session_projections::METHOD_STATE_OF,
            Ok(json!({ "state": { "openTurnStartSeq": 4, "lastTurn": 1 } })),
        )
        .with(
            fr_wire::services::workspace::SERVICE_NAME,
            fr_wire::services::workspace::METHOD_BASELINE,
            Ok(json!({
                "items": [],
                "archivedSessionIds": [],
                "pinnedSessionIds": [],
            })),
        )
        .with(
            agent::SERVICE_NAME,
            agent::METHOD_CREATE,
            Ok(json!({ "sessionId": "session-minted" })),
        );
    let created = value(run(
        &services,
        "create",
        &json!({ "sessionId": "live-started", "cwd": "/work" }),
    ));
    assert_eq!(created["sessionId"], "session-minted");
    let payload = services
        .calls()
        .into_iter()
        .find(|(service, method, _)| {
            service == agent::SERVICE_NAME && *method == agent::METHOD_CREATE
        })
        .map(|(_, _, payload)| payload)
        .expect("create forwarded");
    assert_ne!(payload["sessionId"], "live-started");
}

#[test]
fn create_refuses_a_subagent_owned_named_session() {
    let services = Scripted::default()
        .with(
            session_persistence::SERVICE_NAME,
            session_persistence::METHOD_PERSISTED_LIST,
            Ok(json!({ "sessions": [
                { "header": {
                    "id": "child-1",
                    "createdAt": 1,
                    "cwd": "/work",
                    "origin": "subagent"
                } }
            ] })),
        )
        .with(
            agent::SERVICE_NAME,
            agent::METHOD_LIVE_SET,
            Ok(json!({ "live": {} })),
        );
    let failure = failure_of(run(
        &services,
        "create",
        &json!({ "sessionId": "child-1", "cwd": "/work" }),
    ));
    assert_eq!(failure.error.code, "session/agent-busy");
    assert_eq!(
        failure.error.message,
        "session \"child-1\" is owned by subagent routing"
    );
    assert_eq!(
        failure.error.details,
        json!({ "reason": "use subagent delivery for this child session" })
    );
}
