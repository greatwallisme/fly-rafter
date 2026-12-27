use super::HostLink;
use super::cycle_preset;
use super::effort_picker;
use super::model_picker;
use super::permission_catalog;
use super::preset_roster;
use super::select_agent_preset;
use super::select_model;
use super::status_notice;
use super::test_support::*;
use crate::model::Model;
use serde_json::json;

/// A `/preset <id>` selection rides the registry write chain and
/// answers the committed id; a refusal rides the error text verbatim
/// so the loop's notice names the real cause.
#[test]
fn select_agent_preset_forwards_the_request_and_returns_the_committed_id() {
    let link = FakeLink::default();
    let host = HostLink::new(host_exports(&link));
    link.script(
        fr_wire::services::agent_presets::SERVICE_NAME,
        fr_wire::services::agent_presets::METHOD_SELECT,
        json!({ "agentPreset": "minimal" }),
    );
    let committed = select_agent_preset(&host, "s1", "minimal").expect("the selection commits");
    assert_eq!(committed, "minimal");
    let select = link
        .calls()
        .into_iter()
        .find(|(service, method, _)| {
            service == fr_wire::services::agent_presets::SERVICE_NAME
                && *method == fr_wire::services::agent_presets::METHOD_SELECT
        })
        .expect("the select call");
    assert_eq!(select.2["agentId"], "s1");
    assert_eq!(select.2["agentPreset"], "minimal");
    // A refused selection surfaces the registry text verbatim.
    link.failures.lock().expect("failures").push((
        fr_wire::services::agent_presets::SERVICE_NAME.to_owned(),
        fr_wire::services::agent_presets::METHOD_SELECT,
    ));
    select_agent_preset(&host, "s1", "ptc").expect_err("the refusal surfaces");
}

/// The roster read renders `(id, label)` rows in registry order, and a
/// missing name falls back to the id.
#[test]
fn preset_roster_renders_id_and_label_rows() {
    let link = FakeLink::default();
    let host = HostLink::new(host_exports(&link));
    link.script(
        fr_wire::services::agent_presets::SERVICE_NAME,
        fr_wire::services::agent_presets::METHOD_ROSTER,
        json!({ "presets": [
            { "id": "standard", "name": "Standard", "isDefault": true },
            { "id": "ptc", "isDefault": false },
        ]}),
    );
    let rows = preset_roster(&host).expect("the roster reads");
    assert_eq!(
        rows,
        vec![
            ("standard".to_owned(), "Standard".to_owned()),
            ("ptc".to_owned(), "ptc".to_owned()),
        ]
    );
}

#[test]
fn shift_tab_cycles_through_the_three_presets() {
    let link = FakeLink::default();
    let host = HostLink::new(host_exports(&link));
    let mut model = Model::new("s1", "/work");
    model.preset = "workspace-write".to_owned();
    for expected in ["danger-full-access", "read-only", "workspace-write"] {
        link.script(
            fr_wire::services::permission_presets::SERVICE_NAME,
            fr_wire::services::permission_presets::METHOD_COMMAND,
            json!({"kind": "success", "text": format!("preset {expected}")}),
        );
        assert_eq!(
            cycle_preset(&host, &mut model, "s1").as_deref(),
            Some(expected)
        );
        assert_eq!(model.preset, expected);
    }
    link.script(
        fr_wire::services::permission_presets::SERVICE_NAME,
        fr_wire::services::permission_presets::METHOD_COMMAND,
        json!({"kind": "error", "text": "refused"}),
    );
    assert_eq!(cycle_preset(&host, &mut model, "s1"), None);
    assert_eq!(
        model.preset, "workspace-write",
        "a refusal keeps the preset"
    );
}

#[test]
fn model_picker_offers_every_route_and_selects_the_current_one() {
    let link = FakeLink::default();
    let host = HostLink::new(host_exports(&link));
    link.script(
        fr_wire::services::llm::SERVICE_NAME,
        fr_wire::services::llm::METHOD_LIST_PROVIDERS,
        json!({"providers": [{"id": "deepseek-official", "name": "DeepSeek"}]}),
    );
    link.script(
        fr_wire::services::llm::SERVICE_NAME,
        fr_wire::services::llm::METHOD_LIST_MODELS,
        json!({"models": [
            {"id": "deepseek-flash", "name": "DeepSeek Flash"},
            {"id": "deepseek-pro", "name": "DeepSeek Pro"},
        ]}),
    );
    let mut model = Model::new("s1", "/work");
    model.provider = Some("deepseek-official".to_owned());
    model.model = Some("deepseek-flash".to_owned());
    model.reasoning_effort = Some("high".to_owned());
    let mut picker = model_picker(&host, &model).expect("picker");
    assert_eq!(picker.kind, crate::picker::PickerKind::Model);
    assert_eq!(picker.rows.len(), 2);
    let selected = picker
        .selected_row()
        .expect("the current route is selected");
    assert_eq!(selected.value, "deepseek-official/deepseek-flash");
    assert!(selected.current);
    assert!(
        selected.detail.contains("effort high"),
        "the current row carries the active effort: {}",
        selected.detail
    );
    assert!(
        picker.rows.iter().any(|row| row.label == "DeepSeek Pro"
            && row.detail.contains("deepseek-official/deepseek-pro")),
        "{:?}",
        picker.rows
    );
    // Typing narrows the list without the operator spelling the route.
    for character in "pro".chars() {
        picker.push_char(character);
    }
    assert_eq!(
        picker.confirm().map(|choice| choice.value),
        Some("deepseek-official/deepseek-pro".to_owned())
    );
}

#[test]
fn effort_picker_offers_declared_efforts_with_the_default_current() {
    let link = FakeLink::default();
    let host = HostLink::new(host_exports(&link));
    link.script(
        fr_wire::services::llm::SERVICE_NAME,
        fr_wire::services::llm::METHOD_RESOLVE_MODEL_INFO,
        json!({"reasoning": {
            "efforts": [
                {"id": "high", "name": "High"},
                {"id": "max", "name": "Max"},
            ],
            "defaultEffort": "high",
        }}),
    );
    let model = Model::new("s1", "/work");
    let mut picker = effort_picker(&host, &model, "deepseek-official", "deepseek-flash")
        .expect("metadata resolves")
        .expect("efforts exist");
    assert_eq!(picker.kind, crate::picker::PickerKind::Effort);
    assert_eq!(
        picker.target,
        Some(("deepseek-official".to_owned(), "deepseek-flash".to_owned()))
    );
    assert_eq!(picker.rows.len(), 2);
    assert_eq!(
        picker.selected_row().map(|row| row.value.as_str()),
        Some("high"),
        "the declared default is preselected"
    );
    assert!(picker.selected_row().is_some_and(|row| row.current));
    picker.move_down();
    let choice = picker.confirm().expect("confirm");
    assert_eq!(choice.value, "max");
    assert_eq!(choice.target, picker.target);
}

#[test]
fn select_model_without_an_explicit_effort_resolves_the_route_default() {
    let link = FakeLink::default();
    let host = HostLink::new(host_exports(&link));
    link.script(
        fr_wire::services::llm::SERVICE_NAME,
        fr_wire::services::llm::METHOD_LIST_PROVIDERS,
        json!({"providers": [{"id": "deepseek-official", "name": "DeepSeek"}]}),
    );
    link.script(
        fr_wire::services::llm::SERVICE_NAME,
        fr_wire::services::llm::METHOD_LIST_MODELS,
        json!({"models": [{"id": "deepseek-pro", "name": "DeepSeek Pro"}]}),
    );
    link.script(
        fr_wire::services::llm::SERVICE_NAME,
        fr_wire::services::llm::METHOD_RESOLVE_MODEL_INFO,
        json!({
            "context": {"contextWindow": 128_000},
            "reasoning": {"defaultEffort": "high"},
        }),
    );
    let mut model = Model::new("s1", "/work");
    let choice = crate::details::ModelChoice {
        provider: "deepseek-official".to_owned(),
        model: "deepseek-pro".to_owned(),
        reasoning_effort: None,
    };
    select_model(&host, &mut model, &choice, false).expect("selection applies");
    assert_eq!(model.reasoning_effort.as_deref(), Some("high"));
    let calls = link.calls();
    assert!(calls.iter().any(|(service, method, payload)| {
        service == fr_wire::services::agent::SERVICE_NAME
            && *method == fr_wire::services::agent::METHOD_SET_OPTIONS
            && payload.get("reasoningEffort").is_none()
    }));
}

/// The pick's effort is exactly what it names (the dsh pick rule): after a
/// previous `max`, a `/model` pick without an effort drops the stale effort
/// from the projection — the new route's declared default fills the footer
/// when it has one, and a route without one hides the segment — so the
/// footer and the border colour match the effort the agent actually runs
/// with instead of the previous pick.
#[test]
fn select_model_without_an_effort_drops_the_previous_effort() {
    let link = FakeLink::default();
    let host = HostLink::new(host_exports(&link));
    link.script(
        fr_wire::services::llm::SERVICE_NAME,
        fr_wire::services::llm::METHOD_LIST_PROVIDERS,
        json!({"providers": [{"id": "deepseek-official", "name": "DeepSeek"}]}),
    );
    link.script(
        fr_wire::services::llm::SERVICE_NAME,
        fr_wire::services::llm::METHOD_LIST_MODELS,
        json!({"models": [
            {"id": "deepseek-flash", "name": "DeepSeek Flash"},
            {"id": "deepseek-pro", "name": "DeepSeek Pro"},
        ]}),
    );
    link.script(
        fr_wire::services::llm::SERVICE_NAME,
        fr_wire::services::llm::METHOD_RESOLVE_MODEL_INFO,
        json!({
            "context": {"contextWindow": 128_000},
            "reasoning": {"defaultEffort": "high"},
        }),
    );
    let mut model = Model::new("s1", "/work");
    model.reasoning_effort = Some("max".to_owned());
    let choice = crate::details::ModelChoice {
        provider: "deepseek-official".to_owned(),
        model: "deepseek-pro".to_owned(),
        reasoning_effort: None,
    };
    let notice = select_model(&host, &mut model, &choice, false).expect("selection applies");
    assert_eq!(
        model.reasoning_effort.as_deref(),
        Some("high"),
        "the previous pick's effort does not survive the pick; the route default fills"
    );
    assert!(!notice.contains("(effort max)"), "{notice}");
    // A route that declares no default effort hides the segment instead of
    // keeping the stale one (the catalog scripts are one-shot per call).
    link.script(
        fr_wire::services::llm::SERVICE_NAME,
        fr_wire::services::llm::METHOD_LIST_PROVIDERS,
        json!({"providers": [{"id": "deepseek-official", "name": "DeepSeek"}]}),
    );
    link.script(
        fr_wire::services::llm::SERVICE_NAME,
        fr_wire::services::llm::METHOD_LIST_MODELS,
        json!({"models": [
            {"id": "deepseek-flash", "name": "DeepSeek Flash"},
            {"id": "deepseek-pro", "name": "DeepSeek Pro"},
        ]}),
    );
    link.script(
        fr_wire::services::llm::SERVICE_NAME,
        fr_wire::services::llm::METHOD_RESOLVE_MODEL_INFO,
        json!({"context": {"contextWindow": 64_000}}),
    );
    let choice = crate::details::ModelChoice {
        provider: "deepseek-official".to_owned(),
        model: "deepseek-flash".to_owned(),
        reasoning_effort: None,
    };
    let notice = select_model(&host, &mut model, &choice, false).expect("selection applies");
    assert_eq!(model.reasoning_effort, None, "no stale effort remains");
    assert!(!notice.contains("effort"), "{notice}");
}

#[test]
fn select_model_applies_the_live_options_and_durable_pick() {
    let link = FakeLink::default();
    let host = HostLink::new(host_exports(&link));
    link.script(
        fr_wire::services::llm::SERVICE_NAME,
        fr_wire::services::llm::METHOD_LIST_PROVIDERS,
        json!({"providers": [{"id": "deepseek-official", "name": "DeepSeek"}]}),
    );
    link.script(
        fr_wire::services::llm::SERVICE_NAME,
        fr_wire::services::llm::METHOD_LIST_MODELS,
        json!({"models": [{"id": "deepseek-pro", "name": "DeepSeek Pro"}]}),
    );
    link.script(
        fr_wire::services::llm::SERVICE_NAME,
        fr_wire::services::llm::METHOD_RESOLVE_MODEL_INFO,
        json!({"context": {"contextWindow": 128_000}}),
    );
    let mut model = Model::new("s1", "/work");
    model.ctx_window = 999;
    let choice = crate::details::ModelChoice {
        provider: "deepseek-official".to_owned(),
        model: "deepseek-pro".to_owned(),
        reasoning_effort: Some("max".to_owned()),
    };
    let notice = select_model(&host, &mut model, &choice, false).expect("selection applies");
    assert!(notice.contains("Applies from the next request"), "{notice}");
    assert_eq!(model.provider.as_deref(), Some("deepseek-official"));
    assert_eq!(model.model.as_deref(), Some("deepseek-pro"));
    assert_eq!(model.reasoning_effort.as_deref(), Some("max"));
    assert_eq!(model.ctx_window, 128_000);
    let calls = link.calls();
    assert!(calls.iter().any(|(service, method, payload)| {
        service == fr_wire::services::agent::SERVICE_NAME
            && *method == fr_wire::services::agent::METHOD_SET_OPTIONS
            && payload["provider"] == json!("deepseek-official")
            && payload["reasoningEffort"] == json!("max")
    }));
    assert!(calls.iter().any(|(service, method, payload)| {
        service == fr_wire::services::session_persistence::SERVICE_NAME
            && *method == fr_wire::services::session_persistence::METHOD_SESSION_APPEND
            && payload["type"] == json!("model/selection")
            && payload["data"]["model"] == json!("deepseek-pro")
    }));
    // An unregistered provider is refused BEFORE the live options write.
    link.script(
        fr_wire::services::llm::SERVICE_NAME,
        fr_wire::services::llm::METHOD_LIST_PROVIDERS,
        json!({"providers": [{"id": "deepseek-official", "name": "DeepSeek"}]}),
    );
    let bogus = crate::details::ModelChoice {
        provider: "nope".to_owned(),
        model: "x".to_owned(),
        reasoning_effort: None,
    };
    let error = select_model(&host, &mut model, &bogus, false).expect_err("unknown provider");
    assert!(
        error.contains("provider \"nope\" is not registered"),
        "{error}"
    );
    assert!(!link.calls().iter().any(|(service, method, payload)| {
        service == fr_wire::services::agent::SERVICE_NAME
            && *method == fr_wire::services::agent::METHOD_SET_OPTIONS
            && payload["provider"] == json!("nope")
    }));
}

#[test]
fn context_pressure_projection_drives_the_footer_numerator() {
    let link = FakeLink::default();
    let host = HostLink::new(host_exports(&link));
    link.script(
        fr_wire::services::session_projections::SERVICE_NAME,
        fr_wire::services::session_projections::METHOD_STATE_OF,
        json!({"state": {"pressureTokens": 32000, "sampledSurfaceTokens": 1000, "surfaceTokens": 2000, "contextWindow": 128_000}}),
    );
    link.script(
        fr_wire::services::token_meter::SERVICE_NAME,
        fr_wire::services::token_meter::METHOD_VIEW_CONTEXT_PRESSURE,
        json!({"value": {"pressureTokens": 32000, "projectedTokens": 33000, "contextWindow": 128_000}}),
    );
    let mut model = Model::new("s1", "/work");
    model.ctx_window = 128_000;
    model.ctx_used = 400;
    crate::context_pressure::resolve_context_pressure(&host, &mut model);
    assert_eq!(model.ctx_pressure, Some(32_000));
    assert_eq!(model.ctx_projected, Some(33_000));
    assert_eq!(model.context_used_tokens(), Some(33_000));
    let percent = model.context_percent().expect("percent");
    assert!(
        (percent - (100.0 * 33_000.0 / 128_000.0)).abs() < 0.01,
        "{percent}"
    );
    let calls = link.calls();
    assert!(calls.iter().any(|(service, method, payload)| {
        service == fr_wire::services::session_projections::SERVICE_NAME
            && *method == fr_wire::services::session_projections::METHOD_STATE_OF
            && payload["key"] == json!("contextPressure")
    }));
}

#[test]
fn token_meter_measurement_drives_the_footer_numerator() {
    let link = FakeLink::default();
    let host = HostLink::new(host_exports(&link));
    link.script(
        fr_wire::services::token_meter::SERVICE_NAME,
        fr_wire::services::token_meter::METHOD_MEASURE,
        json!({"totalTokens": 550_000, "surfaceTokens": 540_000}),
    );
    let mut model = Model::new("s1", "/work");
    model.ctx_window = 1_000_000;
    model.ctx_used = 400;
    model.ctx_pressure = Some(32_000);
    model.ctx_projected = Some(33_000);
    crate::context_pressure::resolve_context_pressure(&host, &mut model);
    assert_eq!(model.ctx_measured, Some(550_000));
    assert_eq!(model.context_used_tokens(), Some(550_000));
    let percent = model.context_percent().expect("percent");
    assert!((percent - 55.0).abs() < 0.01, "{percent}");
    let calls = link.calls();
    assert!(calls.iter().any(|(service, method, payload)| {
        service == fr_wire::services::token_meter::SERVICE_NAME
            && *method == fr_wire::services::token_meter::METHOD_MEASURE
            && payload["id"] == json!("s1")
            && payload["includeNodes"] == json!(false)
    }));
}

#[test]
fn status_notice_reports_the_authoritative_status_and_usage() {
    let link = FakeLink::default();
    let host = HostLink::new(host_exports(&link));
    link.script(
        fr_wire::services::agent::SERVICE_NAME,
        fr_wire::services::agent::METHOD_STATUS,
        json!({"status": "idle", "provider": "deepseek-official", "model": "deepseek-flash"}),
    );
    link.script(
        fr_wire::services::session_projections::SERVICE_NAME,
        fr_wire::services::session_projections::METHOD_STATE_OF,
        json!({"state": {"breakdown": {
            "systemTokens": 10, "toolsTokens": 20, "messageTokens": 30,
        }}}),
    );
    link.script(
        fr_wire::services::token_meter::SERVICE_NAME,
        fr_wire::services::token_meter::METHOD_VIEW_CONTEXT_BREAKDOWN,
        json!({"value": {"systemTokens": 10, "toolsTokens": 20, "messageTokens": 30}}),
    );
    let mut model = Model::new("s1", "/work");
    model.title = Some("A title".to_owned());
    model.provider = Some("deepseek-official".to_owned());
    model.model = Some("deepseek-flash".to_owned());
    model.reasoning_effort = Some("high".to_owned());
    model.agent_preset = Some("standard".to_owned());
    model.turn = 3;
    model.usage_in = 100;
    model.usage_out = 20;
    model.usage_cache_read = 100;
    model.ctx_used = 250;
    model.ctx_window = 1_000;
    model.plan_active = true;
    model.goal_phase = Some("active".to_owned());
    let text = status_notice(&host, &model);
    assert!(text.contains("session      s1"), "{text}");
    assert!(text.contains("title        A title"), "{text}");
    assert!(
        text.contains("route        deepseek-official/deepseek-flash"),
        "{text}"
    );
    assert!(text.contains("effort high"), "{text}");
    assert!(text.contains("status       idle · turn 3"), "{text}");
    assert!(text.contains("tokens       in 100 · out 20"), "{text}");
    assert!(text.contains("25%"), "{text}");
    assert!(
        text.contains("ctx split    system 10 · tools 20 · messages 30"),
        "{text}"
    );
    assert!(text.contains("plan mode    active"), "{text}");
    assert!(text.contains("goal         active"), "{text}");
    // A route with no declared window renders the used count, never a
    // fabricated percentage (and never the raw "{}" placeholder).
    let mut no_window = model;
    no_window.ctx_window = 0;
    no_window.ctx_used = 42;
    let text = status_notice(&host, &no_window);
    assert!(text.contains("used 42 · window not declared"), "{text}");
    assert!(!text.contains("{}"), "{text}");
}

#[test]
fn permission_catalog_values_drive_the_shift_tab_cycle() {
    let link = FakeLink::default();
    let host = HostLink::new(host_exports(&link));
    link.script(
        fr_wire::services::permission_presets::SERVICE_NAME,
        fr_wire::services::permission_presets::METHOD_CATALOG,
        json!({"options": [
            {"value": "custom", "name": "Custom"},
            {"value": "read-only", "name": "Read-only"},
        ]}),
    );
    assert_eq!(permission_catalog(&host), vec!["custom", "read-only"]);
    let mut model = Model::new("s1", "/work");
    model.preset = "custom".to_owned();
    link.script(
        fr_wire::services::permission_presets::SERVICE_NAME,
        fr_wire::services::permission_presets::METHOD_COMMAND,
        json!({"kind": "success", "text": "Permission preset: read-only"}),
    );
    let next = cycle_preset(&host, &mut model, "s1").expect("cycle");
    assert_eq!(next, "read-only");
    assert_eq!(model.preset, "read-only");
}

#[test]
fn status_notice_shows_sandbox_approval_and_complete_goal() {
    let link = FakeLink::default();
    let host = HostLink::new(host_exports(&link));
    link.script(
        fr_wire::services::agent::SERVICE_NAME,
        fr_wire::services::agent::METHOD_STATUS,
        json!({"status": "idle"}),
    );
    let mut model = Model::new("s1", "/work");
    model.preset = "standard".to_owned();
    model.sandbox_mode = Some("workspace-write".to_owned());
    model.approval_policy = Some("ask".to_owned());
    model.goal_phase = Some("complete".to_owned());
    let text = status_notice(&host, &model);
    assert!(text.contains("permissions  standard"), "{text}");
    assert!(text.contains("sandbox      workspace-write"), "{text}");
    assert!(text.contains("approval     ask"), "{text}");
    assert!(text.contains("goal         complete"), "{text}");
}
