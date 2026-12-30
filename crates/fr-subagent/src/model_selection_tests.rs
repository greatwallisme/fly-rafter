// Rust guideline compliant 2026-12-30
//! The model-selection domain tests.

use crate::manager::ChildRoute;
use crate::model_selection::{
    AllowedRoute, DelegationModelRequest, ModelSelectionSettings, assert_allowed_model_routes,
    delegation_model_request, parse_agent_options, requested_agent_options, require_initial_model,
};
use serde_json::json;

#[test]
fn the_settings_validation_matches_the_dsh_refusals() {
    let disabled = ModelSelectionSettings::from_config(&json!({ "enabled": false }));
    assert_eq!(disabled.allowed_routes().expect("disabled"), None);
    let empty = ModelSelectionSettings::from_config(&json!({
        "enabled": true, "allowed-models": []
    }));
    let error = empty.allowed_routes().expect_err("empty");
    assert_eq!(error.code, "INVALID_MODEL_SELECTION_SETTINGS");
    assert_eq!(
        error.message,
        "enabled subagent model selection requires at least one allowed model"
    );
    let malformed = ModelSelectionSettings::from_config(&json!({
        "enabled": true, "allowed-models": [{ "provider": "p" }]
    }));
    assert_eq!(
        malformed.allowed_routes().expect_err("malformed").message,
        "subagent model selection requires non-empty provider and model ids"
    );
    let duplicate = ModelSelectionSettings::from_config(&json!({
        "enabled": true,
        "allowed-models": [
            { "provider": "p", "model": "m" },
            { "provider": "p", "model": "m" },
        ]
    }));
    assert_eq!(
        duplicate.allowed_routes().expect_err("duplicate").message,
        "subagent model selection repeats route \"p/m\""
    );
    let not_array = ModelSelectionSettings::from_config(&json!({
        "enabled": true, "allowed-models": "p/m"
    }));
    assert_eq!(
        not_array.allowed_routes().expect_err("not array").message,
        "subagent model selection requires an array of routes"
    );
    let enabled = ModelSelectionSettings::from_config(&json!({
        "enabled": true,
        "allowed-models": [{ "provider": "p", "model": "m" }],
        "default-model": { "provider": "d", "model": "x" },
    }));
    assert_eq!(
        enabled.allowed_routes().expect("routes"),
        Some(vec![AllowedRoute {
            provider: "p".to_owned(),
            model: "m".to_owned(),
        }])
    );
    assert_eq!(
        enabled.default_route(),
        Some(AllowedRoute {
            provider: "d".to_owned(),
            model: "x".to_owned(),
        })
    );
    assert_eq!(
        assert_allowed_model_routes(&json!([])).expect("empty array"),
        Vec::new()
    );
}

#[test]
fn the_explicit_route_rules_match_dsh() {
    let parent = ChildRoute {
        provider: Some("p".to_owned()),
        model: Some("parent-model".to_owned()),
        reasoning_effort: Some(json!("high")),
        max_tokens: Some(100),
    };
    let configured = ChildRoute {
        reasoning_effort: Some(json!("low")),
        ..ChildRoute::default()
    };
    // Omission keeps the configured defaults.
    let (route, clear) = requested_agent_options(
        &configured,
        &DelegationModelRequest::default(),
        true,
        None,
        Some(&parent),
    )
    .expect("omission");
    assert_eq!(route, configured);
    assert!(!clear);
    // Disabled selection refuses any route field.
    let request = DelegationModelRequest {
        provider: Some("p".to_owned()),
        model: Some("m".to_owned()),
        reasoning_effort: None,
    };
    let error = requested_agent_options(&configured, &request, false, None, Some(&parent))
        .expect_err("disabled");
    assert_eq!(error.code, "MODEL_SELECTION_DISABLED");
    // Unpaired fields refuse with the discovery hint.
    let effort_only = DelegationModelRequest {
        reasoning_effort: Some("high".to_owned()),
        ..DelegationModelRequest::default()
    };
    let error = requested_agent_options(&configured, &effort_only, true, None, Some(&parent))
        .expect_err("effort only");
    assert_eq!(error.code, "INVALID_ARGS");
    assert!(
        error
            .message
            .contains("requires both `provider` and `model`")
    );
    assert!(error.message.contains("list_subagent_models"));
    // Disabled setting permits only the parent route.
    let same_parent = DelegationModelRequest {
        provider: Some("p".to_owned()),
        model: Some("parent-model".to_owned()),
        reasoning_effort: None,
    };
    let (route, clear) =
        requested_agent_options(&configured, &same_parent, true, None, Some(&parent))
            .expect("parent route");
    assert_eq!(route.provider.as_deref(), Some("p"));
    assert_eq!(route.model.as_deref(), Some("parent-model"));
    assert_eq!(route.reasoning_effort, None, "explicit pair clears effort");
    assert!(clear);
    let other = DelegationModelRequest {
        provider: Some("p".to_owned()),
        model: Some("other".to_owned()),
        reasoning_effort: None,
    };
    let error = requested_agent_options(&configured, &other, true, None, Some(&parent))
        .expect_err("parent-only");
    assert_eq!(error.code, "MODEL_ROUTE_NOT_ALLOWED");
    assert!(error.message.contains("limited to the parent route"));
    // An enabled allowlist admits its exact routes and refuses others.
    let policy = vec![AllowedRoute {
        provider: "p".to_owned(),
        model: "other".to_owned(),
    }];
    let (route, clear) =
        requested_agent_options(&configured, &other, true, Some(&policy), Some(&parent))
            .expect("allowed");
    assert_eq!(route.model.as_deref(), Some("other"));
    assert!(clear);
    let refused = requested_agent_options(
        &configured,
        &same_parent,
        true,
        Some(&policy),
        Some(&parent),
    )
    .expect_err("not in allowlist");
    assert_eq!(refused.code, "MODEL_ROUTE_NOT_ALLOWED");
    assert!(!refused.message.contains("limited to the parent route"));
}

#[test]
fn the_model_request_treats_empty_strings_as_omitted() {
    let request = delegation_model_request(&json!({
        "provider": "", "model": "m", "reasoning_effort": ""
    }));
    assert_eq!(request.provider, None);
    assert_eq!(request.model.as_deref(), Some("m"));
    assert_eq!(request.reasoning_effort, None);
    assert!(request.is_present());
    assert!(!delegation_model_request(&json!({})).is_present());
}

#[test]
fn the_agent_options_and_initial_model_validation_match_dsh() {
    let parsed = parse_agent_options(Some(&json!({
        "provider": "p",
        "model": "m",
        "reasoning-effort": "high",
        "max-tokens": 2048,
    })))
    .expect("options");
    assert_eq!(parsed.provider.as_deref(), Some("p"));
    assert_eq!(parsed.model.as_deref(), Some("m"));
    assert_eq!(parsed.reasoning_effort, Some(json!("high")));
    assert_eq!(parsed.max_tokens, Some(2048));
    for bad in [
        json!("nope"),
        json!({ "provider": "" }),
        json!({ "model": 7 }),
        json!({ "reasoning-effort": "" }),
        json!({ "max-tokens": 0 }),
        json!({ "max-tokens": 1.5 }),
    ] {
        assert!(parse_agent_options(Some(&bad)).is_err(), "{bad}");
    }
    let error = require_initial_model(&ChildRoute::default()).expect_err("missing");
    assert_eq!(error.code, "MODEL_UNAVAILABLE");
    assert_eq!(
        error.message,
        "subagent startup requires a provider and model; select both before creating a child"
    );
    require_initial_model(&ChildRoute {
        provider: Some("p".to_owned()),
        model: Some("m".to_owned()),
        ..ChildRoute::default()
    })
    .expect("complete");
}
