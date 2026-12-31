use super::{
    DESCRIPTOR, fold_agent_preset_projection, tests::fake_host_answering, view_catalog,
    view_identity, view_timing, wire,
};
use serde_json::{Value, json};

#[test]
fn descriptor_does_not_depend_on_tools_builtin_session_query() {
    let parsed: Value = serde_json::from_slice(DESCRIPTOR).expect("descriptor json");
    let inject = parsed["inject"].as_array().expect("inject list");
    assert!(
        inject.iter().all(|name| name != "session-query"),
        "subagent observes persistence directly to keep the projection cycle open: {inject:?}"
    );
    assert!(
        inject.iter().any(|name| name == "session-persistence"),
        "the direct observation face stays declared"
    );
}

#[test]
fn the_catalog_view_materializes_the_chunked_rows() {
    // Two chunks: the older one full, the newer one holding the last row.
    let older = json!({ "values": [
            { "version": 0, "childId": "a", "childCreatedAt": 1, "mode": "continuable", "label": "worker" },
        ] });
    let state = json!({
        "inheritedEventCount": 0,
        "head": {
            "values": [
                { "version": 0, "childId": "b", "childCreatedAt": 2, "mode": "one-shot" },
            ],
            "previous": older,
        },
    });
    let reply = view_catalog(&json!({ "state": state }));
    assert_eq!(
        reply["value"],
        json!([
            { "id": "a", "createdAt": 1, "mode": "continuable", "label": "worker" },
            { "id": "b", "createdAt": 2, "mode": "one-shot" },
        ]),
        "the wire value is the rows in insertion order: {reply}"
    );
    assert!(
        reply["value"]
            .get(0)
            .and_then(|row| row.get("head"))
            .is_none(),
        "the internal chunk list never leaks"
    );
}

/// A corrupt catalogue row declines the whole row (dsh rejects it while
/// folding) instead of publishing a shorter child list.
#[test]
fn a_corrupt_catalog_row_declines_the_view() {
    let state = json!({
        "inheritedEventCount": 0,
        "head": { "values": [
            { "version": 0, "childId": "good", "childCreatedAt": 1,
              "mode": "continuable", "label": "w" },
            { "version": 0, "childId": "bad", "mode": "continuable" },
        ] },
    });
    assert_eq!(
        view_catalog(&json!({ "state": state })),
        json!({}),
        "one unparsable row makes the catalogue unreadable, not shorter"
    );
}

/// The timing view declines a state without `settledMs`: the dsh schema
/// requires it, so answering `{settledMs: 0}` would fabricate a duration.
#[test]
fn a_timing_state_without_settled_ms_declines_the_view() {
    assert_eq!(
        view_timing(&json!({ "state": { "active": { "since": 1, "through": 2 } } })),
        json!({}),
        "no settledMs means no valid wire value"
    );
}

/// A request without a state declines the row: an empty catalogue answer
/// would claim "no children", which the view cannot know.
#[test]
fn a_stateless_view_request_declines_the_row() {
    assert_eq!(view_catalog(&json!({})), json!({}));
    assert_eq!(view_timing(&json!({})), json!({}));
    // The identity's null sentinel is a real wire value, so it still
    // answers (a missing descriptor is `null`, not an absent row).
    assert_eq!(view_identity(&json!({})), json!({ "value": null }));
}

/// The `agentPreset` fold seeds from the session header (the dsh
/// `init: header => header.agentPreset ?? null`): a create-carried
/// preset has no `agent-preset/selected` record, so the fold must
/// answer it from the header alone or the driver mount skips the
/// session. A later selection record still advances it, and an
/// existing seed/cell still wins over the header.
#[test]
fn the_agent_preset_fold_inits_from_the_header_and_lets_records_advance_it() {
    // No record, header carries the preset: the fold answers it.
    let header_only = fold_agent_preset_projection(&json!({
        "header": { "agentPreset": "minimal" },
        "events": [],
    }));
    assert_eq!(header_only["state"], json!("minimal"));
    // No header, no record: the null sentinel.
    let none = fold_agent_preset_projection(&json!({ "header": {}, "events": [] }));
    assert_eq!(none["state"], json!(null));
    // A later selection record advances the header seed (last wins).
    let advanced = fold_agent_preset_projection(&json!({
        "header": { "agentPreset": "standard" },
        "events": [
            { "type": "agent-preset/selected", "seq": 4, "data": { "agentPreset": "ptc" } },
        ],
    }));
    assert_eq!(advanced["state"], json!("ptc"));
    // An existing seed (a pushed cell) wins over the header, so an
    // incremental pass never rewinds to the creation value.
    let seeded = fold_agent_preset_projection(&json!({
        "header": { "agentPreset": "standard" },
        "seed": "cordis",
        "events": [],
    }));
    assert_eq!(seeded["state"], json!("cordis"));
    // `fromSeq` skips records already folded (the incremental arm).
    let from_seq = fold_agent_preset_projection(&json!({
        "header": { "agentPreset": "standard" },
        "fromSeq": 4,
        "events": [
            { "type": "agent-preset/selected", "seq": 4, "data": { "agentPreset": "ptc" } },
        ],
    }));
    assert_eq!(from_seq["state"], json!("standard"));
}

#[test]
fn the_identity_and_timing_views_publish_only_their_fields() {
    // Drive the view with the shape the registered FOLD actually answers
    // (a bare identity), not the dsh wrapper: a wrapper-shaped fixture
    // would pass while the real pipeline published `null` forever.
    let continuable = crate::descriptor::ContinuableDescriptor {
        provider: "spawn".to_owned(),
        label: "worker".to_owned(),
        agent_provider: None,
        agent_model: None,
        agent_reasoning_effort: None,
        persona: None,
        tool_filter: None,
    };
    let folded = crate::projection::fold_identity(
        None,
        &json!({
            "type": crate::wire::DESCRIPTOR_EVENT,
            "seq": 3,
            "data": crate::descriptor::snapshot(&continuable),
        }),
    );
    let identity = view_identity(&json!({ "state": folded }));
    assert_eq!(
        identity["value"],
        json!({ "mode": "continuable", "label": "worker", "seq": 3 }),
        "the bare fold output reaches the browser unchanged"
    );
    // A one-shot descriptor likewise.
    let one_shot = crate::projection::fold_identity(
        None,
        &json!({
            "type": crate::wire::DESCRIPTOR_EVENT,
            "seq": 5,
            "data": { "version": crate::descriptor::DESCRIPTOR_VERSION, "mode": "one-shot", "provider": "spawn" },
        }),
    );
    let identity = view_identity(&json!({ "state": one_shot }));
    assert_eq!(identity["value"]["mode"], json!("one-shot"));
    // The null sentinel the fold emits before any descriptor.
    let empty = crate::projection::fold_identity(None, &json!({ "type": "turn/start" }));
    assert_eq!(
        view_identity(&json!({ "state": empty }))["value"],
        json!(null),
        "no descriptor folds to the null sentinel"
    );
    // A wrapper-shaped state (the dsh `IdentityState`) still answers its
    // `identity` field, so an older checkpoint row keeps working.
    assert_eq!(
        view_identity(&json!({
            "state": { "identity": { "mode": "continuable", "label": "w", "seq": 1 } },
        }))["value"],
        json!({ "mode": "continuable", "label": "w", "seq": 1 })
    );

    let timing = view_timing(&json!({
        "state": {
            "settledMs": 1500,
            "active": { "since": 10, "through": 20 },
            "pendingTurnStart": 5,
            "descriptorSeen": true,
            "lastTurnCompleted": false,
        },
    }));
    assert_eq!(
        timing["value"],
        json!({
            "settledMs": 1500,
            "active": { "since": 10, "through": 20 },
            "lastTurnCompleted": false,
        }),
        "the host-only bookkeeping stays behind: {timing}"
    );
}

/// One shell over a manager holding a live structured-output child and
/// a fake host whose require replies `{}` (the defer-contexts call).
fn structured_shell(schema: Value) -> (super::ShellState, String) {
    let (manager, child) = crate::manager_tests::structured_manager_fixture(schema);
    let outbound = super::Outbound::new(fake_host_answering(b"{}", dougong_abi::STATUS_OK));
    let runtime = super::Runtime::new(
        manager,
        crate::manager::ConfiguredDepth::HostDefault,
        false,
        false,
        crate::model_selection::ModelSelectionSettings::default(),
    );
    (
        super::ShellState {
            runtime,
            default_provider: "spawn".to_owned(),
            tool_depth: crate::manager::ConfiguredDepth::HostDefault,
            outbound,
            default_tool_name: "subagent".to_owned(),
            max_active: 8,
            model_discovery: false,
            delegation_tool_names: vec!["subagent".to_owned(), "subagent_fork".to_owned()],
            agent_preset: None,
            allowed_agent_presets: None,
            model_selection: false,
            agent_options: crate::manager::ChildRoute::default(),
            archive_pending: std::sync::Mutex::new(None),
        },
        child,
    )
}

#[test]
fn the_structured_section_reads_the_top_level_session_context() {
    let (shell, child) = structured_shell(json!({
        "type": "object",
        "properties": { "answer": { "type": "integer" } },
        "required": ["answer"],
    }));
    // The real assemble context is the bare `WireAssembleContext` with
    // top-level `sessionId`; the old wrapped `{context}` read degraded
    // to an empty section.
    let request = serde_json::to_vec(&json!({ "sessionId": child })).expect("encode");
    let reply = shell
        .serve(wire::METHOD_SECTION_STRUCTURED_TEXT, &request)
        .expect("the section provider answers");
    let text: Value = serde_json::from_slice(&reply).expect("the reply is JSON");
    assert_eq!(
        text,
        json!(crate::structured::STRUCTURED_OUTPUT_INSTRUCTION)
    );
}

#[test]
fn the_structured_tool_stages_valid_arguments_and_rejects_invalid_ones() {
    let (shell, child) = structured_shell(json!({
        "type": "object",
        "properties": { "answer": { "type": "integer" } },
        "required": ["answer"],
        "additionalProperties": false,
    }));
    let call = |args: Value, token: u64| {
        json!({
            "call": {
                "token": token,
                "callId": format!("call-{token}"),
                "name": crate::structured::STRUCTURED_OUTPUT_TOOL,
                "arguments": args,
                "agent": child.clone(),
            },
        })
    };
    let invalid = shell
        .serve(
            wire::METHOD_STRUCTURED_OUTPUT_TOOL_EXECUTE,
            &serde_json::to_vec(&call(json!({ "answer": "bad" }), 1)).expect("encode"),
        )
        .expect("a validation refusal is a tool result, not a transport error");
    let invalid: Value = serde_json::from_slice(&invalid).expect("JSON");
    assert_eq!(invalid["error"]["code"], json!("INVALID_ARGS"));

    let valid = shell
        .serve(
            wire::METHOD_STRUCTURED_OUTPUT_TOOL_EXECUTE,
            &serde_json::to_vec(&call(json!({ "answer": 42 }), 2)).expect("encode"),
        )
        .expect("the valid capture mounts");
    let valid: Value = serde_json::from_slice(&valid).expect("JSON");
    assert_eq!(valid, json!({ "value": { "recorded": true } }));
    let runtime = shell
        .runtime
        .manager
        .structured_runtime(&child)
        .expect("the scoped runtime is live");
    assert!(
        runtime
            .lock()
            .expect("structured lock")
            .captured()
            .is_none(),
        "the capture stays staged until the authoritative result"
    );
    shell.runtime.manager.observe_tool_result(
        &child,
        crate::structured::STRUCTURED_OUTPUT_TOOL,
        "2",
        None,
        false,
    );
    assert_eq!(
        runtime.lock().expect("structured lock").captured(),
        Some(&json!({ "answer": 42 }))
    );
    let later = shell
        .serve(
            wire::METHOD_STRUCTURED_OUTPUT_TOOL_EXECUTE,
            &serde_json::to_vec(&call(json!({ "answer": 43 }), 3)).expect("encode"),
        )
        .expect("a guarded call answers a tool error");
    let later: Value = serde_json::from_slice(&later).expect("JSON");
    assert!(
        later["error"]["message"]
            .as_str()
            .is_some_and(|text| text.contains("already recorded")),
        "the monotonic guard denies later captures: {later}"
    );
}

#[test]
fn a_failed_tool_result_discards_the_staged_structured_capture() {
    let (shell, child) = structured_shell(json!({
        "type": "object",
        "properties": { "answer": { "type": "integer" } },
        "required": ["answer"],
    }));
    let request = json!({
        "call": {
            "token": 9,
            "callId": "call-9",
            "name": crate::structured::STRUCTURED_OUTPUT_TOOL,
            "arguments": { "answer": 7 },
            "agent": child,
        },
    });
    shell
        .serve(
            wire::METHOD_STRUCTURED_OUTPUT_TOOL_EXECUTE,
            &serde_json::to_vec(&request).expect("encode"),
        )
        .expect("the capture stages");
    let event = json!({
        "call": {
            "agent": child,
            "name": crate::structured::STRUCTURED_OUTPUT_TOOL,
            "token": 9,
        },
        "result": { "kind": "failure" },
    });
    shell.on_tools_result(&serde_json::to_vec(&event).expect("encode"));
    let runtime = shell
        .runtime
        .manager
        .structured_runtime(&child)
        .expect("the scoped runtime is live");
    let guarded = runtime.lock().expect("structured lock");
    assert!(
        guarded.captured().is_none(),
        "a failed result never commits"
    );
    assert!(guarded.guard().is_none(), "the failed stage is discarded");
    drop(guarded);
}
