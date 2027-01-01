use super::McpRouteKind;
use super::forwarded_events::{self, EventMode, EventProvision, FORWARDED_EVENTS, SessionArg};
use super::lsp::LspOperation;
use serde_json::json;

#[test]
fn only_the_three_registered_kinds_classify() {
    assert_eq!(
        McpRouteKind::from_label(Some("execute")),
        Some(McpRouteKind::Execute)
    );
    assert_eq!(
        McpRouteKind::from_label(Some("render")),
        Some(McpRouteKind::Render)
    );
    assert_eq!(
        McpRouteKind::from_label(Some("project-content")),
        Some(McpRouteKind::ProjectContent)
    );
    assert_eq!(McpRouteKind::from_label(None), None);
    for unknown in ["", "Execute", "dispatch", "projection"] {
        assert_eq!(McpRouteKind::from_label(Some(unknown)), None, "{unknown}");
    }
}

#[test]
fn labels_round_trip() {
    for kind in [
        McpRouteKind::Execute,
        McpRouteKind::Render,
        McpRouteKind::ProjectContent,
    ] {
        assert_eq!(McpRouteKind::from_label(Some(kind.label())), Some(kind));
    }
}

#[test]
fn only_the_four_lsp_operations_classify() {
    for operation in LspOperation::ALL {
        assert_eq!(
            LspOperation::from_label(operation.label()),
            Some(operation),
            "{}",
            operation.label()
        );
    }
    for unknown in ["", "definition", "HOVER", "gotoDefinition", "references"] {
        assert_eq!(LspOperation::from_label(unknown), None, "{unknown}");
    }
    assert_eq!(
        LspOperation::ALL.map(LspOperation::label),
        [
            "goToDefinition",
            "findReferences",
            "goToImplementation",
            "hover",
        ]
    );
    assert_eq!(
        LspOperation::ALL.map(LspOperation::request_method),
        [
            "textDocument/definition",
            "textDocument/references",
            "textDocument/implementation",
            "textDocument/hover",
        ]
    );
    assert_eq!(
        LspOperation::ALL.map(LspOperation::capability_key),
        [
            "definitionProvider",
            "referencesProvider",
            "implementationProvider",
            "hoverProvider",
        ]
    );
}

#[test]
fn lsp_capability_gate_reads_the_three_present_forms() {
    let capabilities = json!({
        "definitionProvider": true,
        "referencesProvider": {"workDoneProgress": true},
        "implementationProvider": false,
    });
    assert!(LspOperation::GoToDefinition.supports(&capabilities));
    assert!(LspOperation::FindReferences.supports(&capabilities));
    assert!(!LspOperation::GoToImplementation.supports(&capabilities));
    assert!(
        !LspOperation::Hover.supports(&capabilities),
        "an absent capability is not advertised"
    );
}
#[test]
fn the_forwarded_event_whitelist_matches_the_dsh_source() {
    // The dsh `API_REMOTE_FORWARDED_EVENTS` white list plus the 0.4
    // `auxiliary-model/changed` notification (32 entries: 2 waterfall + 30
    // emit; source packages/api/remotes/src/remote-events.ts). A hand audit of
    // the dsh file pins the names, modes and the five session-scoped
    // `api-session/*` notifications; any drift here is a defect the dsh file
    // did not sanction.
    let expected: &[(&str, EventMode, Option<SessionArg>)] = &[
        ("agent-preset/selected", EventMode::Emit, None),
        ("approval/request", EventMode::Waterfall, None),
        (
            "api-session/activity",
            EventMode::Emit,
            Some(SessionArg::First),
        ),
        (
            "api-session/added",
            EventMode::Emit,
            Some(SessionArg::SummaryField),
        ),
        (
            "api-session/error",
            EventMode::Emit,
            Some(SessionArg::First),
        ),
        (
            "api-session/removed",
            EventMode::Emit,
            Some(SessionArg::First),
        ),
        (
            "api-session/status",
            EventMode::Emit,
            Some(SessionArg::First),
        ),
        ("auxiliary-model/changed", EventMode::Emit, None),
        ("commands/change", EventMode::Emit, None),
        ("deepseek-account/session-expired", EventMode::Emit, None),
        (
            "deepseek-account/model-sign-in-required",
            EventMode::Emit,
            None,
        ),
        ("credentials/record-updated", EventMode::Emit, None),
        ("credentials/reference-updated", EventMode::Emit, None),
        ("goal/activation-changed", EventMode::Emit, None),
        ("cordis/request-run", EventMode::Emit, None),
        ("cordis/request-run-resolved", EventMode::Emit, None),
        ("cordis/dynamic-package", EventMode::Emit, None),
        ("cordis/dynamic-retract", EventMode::Emit, None),
        ("cordis/inspect-query", EventMode::Emit, None),
        ("cordis/inspect-query-resolved", EventMode::Emit, None),
        ("llm/adapters-updated", EventMode::Emit, None),
        ("llm/models-updated", EventMode::Emit, None),
        ("permission-presets/catalog-changed", EventMode::Emit, None),
        ("plugin-manager/changed", EventMode::Emit, None),
        ("plugin-manager/install-log", EventMode::Emit, None),
        ("plugin-manager/install-state", EventMode::Emit, None),
        ("plugin-manager/update-state", EventMode::Emit, None),
        ("plugin-market/changed", EventMode::Emit, None),
        ("settings/document-updated", EventMode::Emit, None),
        ("schedule/changed", EventMode::Emit, None),
        ("user-questions/request", EventMode::Waterfall, None),
        ("web/providers-changed", EventMode::Emit, None),
    ];
    assert_eq!(FORWARDED_EVENTS.len(), expected.len(), "entry count");
    for (row, (event, mode, session_arg)) in FORWARDED_EVENTS.iter().zip(expected) {
        assert_eq!(row.event, *event, "event name");
        assert_eq!(row.mode, *mode, "{event} mode");
        assert_eq!(row.session_arg, *session_arg, "{event} session resource");
    }
    let waterfalls = FORWARDED_EVENTS
        .iter()
        .filter(|row| row.mode == EventMode::Waterfall)
        .count();
    assert_eq!(waterfalls, 2, "two waterfall entries");
}

#[test]
fn each_forwarded_event_provision_is_one_of_the_four_kinds() {
    // The provisioning audit (appendix v3 §11.8) classifies every entry; the
    // seven new emissions this build adds are minted by named producers —
    // the five `api-session/*` notifications by `fr-web-api`, the
    // `settings/document-updated` notification by `fr-settings` (W3-a),
    // and the `llm/adapters-updated` notification by `fr-llm` (W3-b).
    // `agent-preset/selected` flipped to Live (W3-b): `fr-agent-preset`
    // emits it on every committed selection. `schedule/changed` flipped
    // to Live (W4-b): `fr-schedule` emits it after every durable task
    // write (the dsh emitChanged carrier).
    for row in FORWARDED_EVENTS {
        let new_emit = matches!(row.provision, EventProvision::NewEmit);
        let minted = row.event.starts_with("api-session/")
            || row.event == crate::services::settings::EVENT_DOCUMENT_UPDATED
            || row.event == "llm/adapters-updated";
        assert_eq!(new_emit, minted, "{} provisioning", row.event);
    }
    assert_eq!(
        forwarded_events::lookup("agent-preset/selected").map(|row| row.provision),
        Some(EventProvision::Live),
        "the preset selection edge is live (fr-agent-preset emits it)"
    );
    assert_eq!(
        forwarded_events::lookup("schedule/changed").map(|row| row.provision),
        Some(EventProvision::Live),
        "the schedule change edge is live (fr-schedule emits it)"
    );
    let forwarded = FORWARDED_EVENTS
        .iter()
        .filter(|row| row.provision.is_forwarded_emit(row.mode))
        .count();
    // The audited figure: nine live emitters (commands/change, both
    // credentials edges, goal/activation-changed, agent-preset/selected,
    // schedule/changed, auxiliary-model/changed, llm/models-updated,
    // web/providers-changed) + seven new notifications (five `api-session`
    // + settings + llm/adapters-updated).
    assert_eq!(forwarded, 16, "forwarded emit entries (9 live + 7 new)");
    assert_eq!(
        forwarded_events::lookup("llm/models-updated").map(|row| row.provision),
        Some(EventProvision::Live),
        "the model listing change edge is live (fr-llm-deepseek emits it)"
    );
    assert_eq!(
        forwarded_events::lookup("web/providers-changed").map(|row| row.provision),
        Some(EventProvision::Live),
        "the web provider change edge is live (fr-tools-builtin emits it)"
    );
    assert_eq!(
        forwarded_events::lookup("plugin-manager/update-state").map(|row| row.provision),
        Some(EventProvision::Dead),
        "plugin update progress has no fr producer (no updateBundle capability)"
    );
}

#[test]
fn mcp_manager_status_is_not_a_forwarded_event() {
    // dsh 0.4 `API_REMOTE_FORWARDED_EVENTS` carries no mcp-manager/status:
    // the management surface is read through watch/list; the host bus event
    // stays host-only (Phase 10.1 audit).
    assert!(forwarded_events::lookup("mcp-manager/status").is_none());
    assert!(
        FORWARDED_EVENTS
            .iter()
            .all(|row| row.event != "mcp-manager/status")
    );
}
