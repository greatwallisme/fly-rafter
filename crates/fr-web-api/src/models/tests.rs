// Rust guideline compliant 2026-12-31
//! The `models` namespace adapter tests (dsh 0.4 `ModelController` wire
//! shape, catalog default/badge projection, and the 0.4 namespace split).

use serde_json::{Value, json};

use fr_wire::services::{agent_default_model, credentials, llm, settings};
use fr_wire::web_rpc::RpcResult;

use crate::services::Services;
use crate::session::tests::{Scripted, code, failure_of, value};

/// Runs one `models/*` call through the namespace dispatcher.
fn run_models(services: &dyn Services, method: &str, args: &Value) -> RpcResult {
    crate::models::dispatch(services, method, args).expect("the models namespace owns its calls")
}

#[test]
fn the_models_namespace_exports_catalog_and_default_model() {
    let documents = crate::descriptors::descriptors();
    let find = |namespace: &str, method: &str| -> Option<&Value> {
        documents
            .iter()
            .find(|document| document["namespace"] == namespace && document["method"] == method)
    };
    for method in ["catalog", "initializeDefaultModel"] {
        let document = find("models", method).expect("models descriptor");
        assert_eq!(document["mode"], "unary");
        assert!(
            document.get("resources").is_none(),
            "models rows are global"
        );
        assert_eq!(document["parameters"], json!([]));
    }
    assert!(find("session", "modelCatalog").is_none());
    assert!(find("session", "initializeDefaultModel").is_none());

    let none = Scripted::default()
        .with(
            llm::SERVICE_NAME,
            llm::METHOD_LIST_CONFIGURABLE,
            Ok(json!({ "providers": [] })),
        )
        .with(
            settings::SERVICE_NAME,
            settings::METHOD_LIST_NAMESPACES,
            Ok(json!({ "namespaces": [] })),
        )
        .with(
            llm::SERVICE_NAME,
            llm::METHOD_LIST_PROVIDERS,
            Ok(json!({ "providers": [] })),
        );
    assert_eq!(
        code(&run_models(&none, "initializeDefaultModel", &json!({}))),
        "models/provider-models-unavailable"
    );
    assert_eq!(
        code(&run_models(&none, "bogus", &json!({}))),
        "gateway/invocation-unavailable"
    );
}

#[test]
fn model_catalog_composes_providers_models_and_reasoning() {
    let services = Scripted::default()
        .with(
            llm::SERVICE_NAME,
            llm::METHOD_LIST_PROVIDERS,
            Ok(json!({ "providers": [{ "id": "alpha", "name": "Alpha" }] })),
        )
        .with(
            llm::SERVICE_NAME,
            llm::METHOD_LIST_MODELS,
            Ok(json!({ "models": [{ "id": "a-1", "name": "A One" }] })),
        )
        .with(
            llm::SERVICE_NAME,
            llm::METHOD_RESOLVE_MODEL_INFO,
            Ok(json!({ "reasoning": { "efforts": [{"id": "high", "name": "High"}] } })),
        );
    let catalog = value(run_models(&services, "catalog", &json!({})));
    assert_eq!(catalog["routableProviders"], json!(["alpha"]));
    let group = &catalog["groups"][0];
    assert_eq!(group["id"], "alpha");
    assert_eq!(group["models"][0]["id"], "a-1");
    assert_eq!(group["models"][0]["reasoning"]["efforts"][0]["id"], "high");
}

#[test]
fn model_catalog_carries_default_and_listing_badges() {
    let badge = json!({
        "text": { "en": "New", "zh": "新" },
        "tone": "info",
    });
    let services = Scripted::default()
        .with(
            agent_default_model::SERVICE_NAME,
            agent_default_model::METHOD_CURRENT_SELECTION,
            Ok(json!({
                "provider": "alpha",
                "model": "a-1",
                "reasoningEffort": "high",
            })),
        )
        .with(
            llm::SERVICE_NAME,
            llm::METHOD_LIST_PROVIDERS,
            Ok(json!({ "providers": [{ "id": "alpha", "name": "Alpha" }] })),
        )
        .with(
            llm::SERVICE_NAME,
            llm::METHOD_LIST_MODELS,
            Ok(json!({ "models": [{
                "id": "a-1",
                "name": "A One",
                "description": "first",
                "badge": badge,
            }] })),
        )
        .with(
            llm::SERVICE_NAME,
            llm::METHOD_RESOLVE_MODEL_INFO,
            Ok(json!({})),
        );
    let catalog = value(run_models(&services, "catalog", &json!({})));
    assert_eq!(
        catalog["default"],
        json!({ "provider": "alpha", "model": "a-1", "reasoningEffort": "high" })
    );
    assert_eq!(catalog["routableProviders"], json!(["alpha"]));
    let model = &catalog["groups"][0]["models"][0];
    assert_eq!(model["badge"], badge);
    assert_eq!(model["description"], "first");

    // A failing provider is isolated in `failures`; without the
    // default-model service the catalog still serves with a null default.
    let failing = Scripted::default()
        .with(
            llm::SERVICE_NAME,
            llm::METHOD_LIST_PROVIDERS,
            Ok(json!({
                "providers": [
                    { "id": "alpha", "name": "Alpha" },
                    { "id": "down", "name": "Down" },
                ],
            })),
        )
        .with(
            llm::SERVICE_NAME,
            llm::METHOD_LIST_MODELS,
            Err("alpha is unreachable".to_owned()),
        );
    let catalog = value(run_models(&failing, "catalog", &json!({})));
    assert_eq!(catalog["default"], Value::Null);
    assert_eq!(catalog["groups"], json!([]));
    assert_eq!(catalog["failures"][0]["id"], "alpha");
    assert_eq!(catalog["failures"][0]["message"], "alpha is unreachable");
    assert_eq!(catalog["failures"][1]["id"], "down");
}

/// Scripts the no-API-key credential inspection (empty configurable list
/// over settings with no configured key namespaces).
fn no_configurable_providers(services: Scripted) -> Scripted {
    services
        .with(
            llm::SERVICE_NAME,
            llm::METHOD_LIST_CONFIGURABLE,
            Ok(json!({ "providers": [] })),
        )
        .with(
            settings::SERVICE_NAME,
            settings::METHOD_LIST_NAMESPACES,
            Ok(json!({ "namespaces": [] })),
        )
}

#[test]
fn initialize_default_model_skips_when_a_provider_key_is_configured() {
    let services = Scripted::default()
        .with(
            llm::SERVICE_NAME,
            llm::METHOD_LIST_CONFIGURABLE,
            Ok(json!({ "providers": [
                {
                    "provider": "alpha",
                    "displayName": "Alpha",
                    "settingsNs": "profiles",
                    "settingsPath": ["providers", "alpha"],
                },
                {
                    "provider": "blank",
                    "displayName": "Blank",
                    "settingsNs": "profiles",
                    "settingsPath": ["providers", "blank"],
                },
                {
                    "provider": "missing",
                    "displayName": "Missing",
                    "settingsNs": "profiles",
                    "settingsPath": ["missing", "nested"],
                },
                {
                    "provider": "deepseek-account",
                    "displayName": "Account",
                    "settingsNs": "account",
                    "settingsPath": [],
                },
            ] })),
        )
        .with(
            settings::SERVICE_NAME,
            settings::METHOD_LIST_NAMESPACES,
            Ok(json!({ "namespaces": [{
                "ns": "profiles",
                "value": { "providers": {
                    "alpha": { "api-key-env": "ALPHA_KEY" },
                    "blank": { "api-key-env": "" },
                } },
            }] })),
        )
        .with(
            credentials::SERVICE_NAME,
            credentials::METHOD_DESCRIBE,
            Ok(json!({ "configured": true, "writable": true })),
        );
    let result = run_models(&services, "initializeDefaultModel", &json!({}));
    assert_eq!(result, RpcResult::void());
    let calls = services.calls();
    let credential_calls: Vec<_> = calls
        .iter()
        .filter(|(service, method, _)| {
            service == credentials::SERVICE_NAME && *method == credentials::METHOD_DESCRIBE
        })
        .collect();
    assert_eq!(credential_calls.len(), 1, "{calls:?}");
    assert_eq!(credential_calls[0].2, json!({ "ref": "ALPHA_KEY" }));
    assert!(
        !calls
            .iter()
            .any(|(service, method, _)| service == llm::SERVICE_NAME
                && *method == llm::METHOD_LIST_PROVIDERS),
        "a configured provider key stops before catalog reads: {calls:?}"
    );
}

#[test]
fn initialize_default_model_reads_the_schema_default_api_key_env() {
    let services = Scripted::default()
        .with(
            llm::SERVICE_NAME,
            llm::METHOD_LIST_CONFIGURABLE,
            Ok(json!({ "providers": [{
                "provider": "alpha",
                "displayName": "Alpha",
                "settingsNs": "llm-primary",
                "settingsPath": [],
            }] })),
        )
        .with(
            settings::SERVICE_NAME,
            settings::METHOD_LIST_NAMESPACES,
            Ok(json!({ "namespaces": [{
                "ns": "llm-primary",
                "value": {},
                "schema": { "type": "object", "properties": {
                    "api-key-env": { "default": "DEFAULT_KEY" },
                } },
            }] })),
        )
        .with(
            credentials::SERVICE_NAME,
            credentials::METHOD_DESCRIBE,
            Ok(json!({ "configured": true, "writable": true })),
        );
    assert_eq!(
        run_models(&services, "initializeDefaultModel", &json!({})),
        RpcResult::void()
    );
    let calls = services.calls();
    let credential_calls: Vec<_> = calls
        .iter()
        .filter(|(service, method, _)| {
            service == credentials::SERVICE_NAME && *method == credentials::METHOD_DESCRIBE
        })
        .collect();
    assert_eq!(credential_calls.len(), 1, "{calls:?}");
    assert_eq!(credential_calls[0].2, json!({ "ref": "DEFAULT_KEY" }));
}

#[test]
fn initialize_default_model_rejects_an_empty_account_catalog() {
    let services = no_configurable_providers(Scripted::default())
        .with(
            llm::SERVICE_NAME,
            llm::METHOD_LIST_PROVIDERS,
            Ok(json!({ "providers": [{ "id": "alpha", "name": "Alpha" }] })),
        )
        .with(
            llm::SERVICE_NAME,
            llm::METHOD_LIST_MODELS,
            Ok(json!({ "models": [{ "id": "a-1", "name": "A One" }] })),
        )
        .with(
            llm::SERVICE_NAME,
            llm::METHOD_RESOLVE_MODEL_INFO,
            Ok(json!({})),
        );
    let failure = failure_of(run_models(&services, "initializeDefaultModel", &json!({})));
    assert_eq!(failure.error.code, "models/provider-models-unavailable");
    assert_eq!(
        failure.error.message,
        "provider \"deepseek-account\" has no available models"
    );
    assert_eq!(
        failure.error.details,
        json!({ "provider": "deepseek-account" })
    );
}

#[test]
fn initialize_default_model_keeps_a_listed_account_default() {
    let services = no_configurable_providers(Scripted::default())
        .with(
            agent_default_model::SERVICE_NAME,
            agent_default_model::METHOD_CURRENT_SELECTION,
            Ok(json!({
                "provider": "deepseek-account",
                "model": "second-model",
                "reasoningEffort": "max",
            })),
        )
        .with(
            llm::SERVICE_NAME,
            llm::METHOD_LIST_PROVIDERS,
            Ok(json!({ "providers": [
                { "id": "deepseek-account", "name": "Account" },
            ] })),
        )
        .with(
            llm::SERVICE_NAME,
            llm::METHOD_LIST_MODELS,
            Ok(json!({ "models": [
                { "id": "first-model", "name": "First" },
                { "id": "second-model", "name": "Second" },
            ] })),
        )
        .with(
            llm::SERVICE_NAME,
            llm::METHOD_RESOLVE_MODEL_INFO,
            Ok(json!({})),
        );
    assert_eq!(
        run_models(&services, "initializeDefaultModel", &json!({})),
        RpcResult::void()
    );
}

#[test]
fn initialize_default_model_reports_provider_credentials_unavailable() {
    let services = Scripted::default()
        .with(
            llm::SERVICE_NAME,
            llm::METHOD_LIST_CONFIGURABLE,
            Ok(json!({ "providers": [{
                "provider": "alpha",
                "displayName": "Alpha",
                "settingsNs": "profiles",
                "settingsPath": [],
            }] })),
        )
        .with(
            settings::SERVICE_NAME,
            settings::METHOD_LIST_NAMESPACES,
            Err("settings is unavailable".to_owned()),
        );
    let failure = failure_of(run_models(&services, "initializeDefaultModel", &json!({})));
    assert_eq!(
        failure.error.code,
        "models/provider-credentials-unavailable"
    );
    assert_eq!(
        failure.error.message,
        "provider credentials are unavailable"
    );
    assert_eq!(failure.error.details, json!({}));
}

#[test]
fn initialize_default_model_surfaces_credential_read_failure() {
    let services = no_configurable_providers(Scripted::default())
        .with(
            llm::SERVICE_NAME,
            llm::METHOD_LIST_CONFIGURABLE,
            Ok(json!({ "providers": [{
                "provider": "alpha",
                "displayName": "Alpha",
                "settingsNs": "profiles",
                "settingsPath": [],
            }] })),
        )
        .with(
            settings::SERVICE_NAME,
            settings::METHOD_LIST_NAMESPACES,
            Ok(json!({ "namespaces": [{
                "ns": "profiles",
                "value": { "api-key-env": "ALPHA_KEY" },
            }] })),
        )
        .with(
            credentials::SERVICE_NAME,
            credentials::METHOD_DESCRIBE,
            Err("credential read failed".to_owned()),
        );
    let failure = failure_of(run_models(&services, "initializeDefaultModel", &json!({})));
    assert_eq!(failure.error.code, "gateway/internal");
    assert!(
        failure.error.message.contains("credential read failed"),
        "{}",
        failure.error.message
    );
}

#[test]
fn initialize_default_model_fails_closed_without_save_selection() {
    let services = no_configurable_providers(Scripted::default())
        .with(
            agent_default_model::SERVICE_NAME,
            agent_default_model::METHOD_CURRENT_SELECTION,
            Ok(json!({ "provider": "alpha", "model": "other" })),
        )
        .with(
            llm::SERVICE_NAME,
            llm::METHOD_LIST_PROVIDERS,
            Ok(json!({ "providers": [
                { "id": "deepseek-account", "name": "Account" },
            ] })),
        )
        .with(
            llm::SERVICE_NAME,
            llm::METHOD_LIST_MODELS,
            Ok(json!({ "models": [{ "id": "first-model", "name": "First" }] })),
        )
        .with(
            llm::SERVICE_NAME,
            llm::METHOD_RESOLVE_MODEL_INFO,
            Ok(json!({})),
        );
    let failure = failure_of(run_models(&services, "initializeDefaultModel", &json!({})));
    assert_eq!(failure.error.code, "gateway/internal");
    assert!(
        failure
            .error
            .message
            .contains("cannot save the default selection"),
        "{}",
        failure.error.message
    );
    assert_eq!(
        failure.error.details,
        json!({ "provider": "deepseek-account", "model": "first-model" })
    );
}

#[test]
fn catalog_propagates_the_provider_listing_failure() {
    let services = Scripted::default().with(
        llm::SERVICE_NAME,
        llm::METHOD_LIST_PROVIDERS,
        Err("llm is unreachable".to_owned()),
    );
    let failure = failure_of(run_models(&services, "catalog", &json!({})));
    assert_eq!(failure.error.code, "gateway/internal");
    assert!(
        failure.error.message.contains("llm is unreachable"),
        "the provider listing error is surfaced: {}",
        failure.error.message
    );
}

#[test]
fn model_catalog_projects_auxiliary_slots_and_the_automatic_preview() {
    use fr_wire::services::auxiliary_model;
    let services = Scripted::default()
        .with(
            llm::SERVICE_NAME,
            llm::METHOD_LIST_PROVIDERS,
            Ok(json!({ "providers": [
                { "id": "alpha", "name": "Alpha" },
                { "id": "broken", "name": "Broken" },
            ] })),
        )
        .with(
            llm::SERVICE_NAME,
            llm::METHOD_LIST_MODELS,
            Ok(json!({ "models": [{ "id": "a-1", "name": "A One" }] })),
        )
        .with(
            llm::SERVICE_NAME,
            llm::METHOD_RESOLVE_MODEL_INFO,
            Ok(json!({})),
        )
        .with(
            auxiliary_model::SERVICE_NAME,
            auxiliary_model::METHOD_LIST,
            Ok(json!({ "tasks": [{
                "settingsNs": "auxiliary-model-session-title",
                "notice": "sessionLog",
                "id": "session-title",
                "label": { "en": "Session titles", "zh": "会话标题" },
                "defaultModel": "auxiliary",
                "defaultEffort": "lowest"
            }] })),
        )
        .with(
            auxiliary_model::SERVICE_NAME,
            auxiliary_model::METHOD_PREVIEW_AUTOMATIC,
            Ok(json!({ "automatic": { "provider": "alpha", "model": "a-1" } })),
        );
    let catalog = value(run_models(&services, "catalog", &json!({})));
    assert_eq!(
        catalog["auxiliarySlots"],
        json!([{
            "settingsNs": "auxiliary-model-session-title",
            "notice": "sessionLog",
            "id": "session-title",
            "label": { "en": "Session titles", "zh": "会话标题" },
            "defaultModel": "auxiliary",
            "defaultEffort": "lowest"
        }])
    );
    assert_eq!(
        catalog["auxiliaryAutomatic"],
        json!({ "provider": "alpha", "model": "a-1" })
    );
    let preview_call = services
        .calls()
        .into_iter()
        .find(|(service, method, _)| {
            service == auxiliary_model::SERVICE_NAME
                && *method == auxiliary_model::METHOD_PREVIEW_AUTOMATIC
        })
        .expect("previewAutomatic call");
    assert_eq!(
        preview_call.2["catalog"],
        json!({ "alpha": ["a-1"], "broken": ["a-1"] }),
        "every provider listing row enters the preview catalog"
    );
}

#[test]
fn model_catalog_omits_auxiliary_fields_when_the_service_is_unavailable() {
    let services = Scripted::default()
        .with(
            llm::SERVICE_NAME,
            llm::METHOD_LIST_PROVIDERS,
            Ok(json!({ "providers": [] })),
        )
        .with(
            fr_wire::services::auxiliary_model::SERVICE_NAME,
            fr_wire::services::auxiliary_model::METHOD_LIST,
            Err("require auxiliaryModel.1 failed with host status -4: {\"class\":\"logic\",\"code\":\"inactive_dependency\",\"message\":\"cannot get required service \\\"auxiliaryModel\\\" in inactive context\"}".to_owned()),
        );
    let catalog = value(run_models(&services, "catalog", &json!({})));
    assert!(catalog.get("auxiliarySlots").is_none());
    assert!(catalog.get("auxiliaryAutomatic").is_none());
}

/// If `previewAutomatic` reports inactive after `list` succeeded, the slots
/// keep rendering and only the Automatic preview is omitted.
#[test]
fn model_catalog_keeps_slots_when_the_automatic_preview_is_inactive() {
    let services = Scripted::default()
        .with(
            llm::SERVICE_NAME,
            llm::METHOD_LIST_PROVIDERS,
            Ok(json!({ "providers": [] })),
        )
        .with(
            fr_wire::services::auxiliary_model::SERVICE_NAME,
            fr_wire::services::auxiliary_model::METHOD_LIST,
            Ok(json!({ "tasks": [{ "id": "session-title", "settingsNs": "auxiliary-model-session-title" }] })),
        )
        .with(
            fr_wire::services::auxiliary_model::SERVICE_NAME,
            fr_wire::services::auxiliary_model::METHOD_PREVIEW_AUTOMATIC,
            Err("require auxiliaryModel.2 failed with host status -4: {\"class\":\"logic\",\"code\":\"inactive_dependency\",\"message\":\"cannot get required service \\\"auxiliaryModel\\\" in inactive context\"}".to_owned()),
        );
    let catalog = value(run_models(&services, "catalog", &json!({})));
    assert_eq!(
        catalog["auxiliarySlots"],
        json!([{ "id": "session-title", "settingsNs": "auxiliary-model-session-title" }])
    );
    assert!(catalog.get("auxiliaryAutomatic").is_none());
}
