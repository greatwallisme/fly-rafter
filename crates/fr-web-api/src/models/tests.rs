// Rust guideline compliant 2026-12-31
//! The `models` namespace adapter tests (dsh 0.4 `ModelController` wire
//! shape, catalog default/badge projection, and the 0.4 namespace split).

use serde_json::{Value, json};

use fr_wire::services::{agent_default_model, llm};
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

    let none = Scripted::default().with(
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

#[test]
fn initialize_default_model_picks_the_first_routable_model() {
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
            Ok(json!({})),
        );
    let selected = value(run_models(&services, "initializeDefaultModel", &json!({})));
    assert_eq!(selected["selected"]["provider"], "alpha");
    assert_eq!(selected["selected"]["model"], "a-1");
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
    let services = Scripted::default().with(
        llm::SERVICE_NAME,
        llm::METHOD_LIST_PROVIDERS,
        Ok(json!({ "providers": [] })),
    );
    let catalog = value(run_models(&services, "catalog", &json!({})));
    assert!(catalog.get("auxiliarySlots").is_none());
    assert!(catalog.get("auxiliaryAutomatic").is_none());
}
