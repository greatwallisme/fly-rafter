// Rust guideline compliant 2026-12-31
//! The `models` Remote namespace (dsh `api-settings-controller`'s
//! `ModelController`): the deployment model catalog and the default-model
//! initialization command.
//!
//! The catalog projects the live LLM registry into provider groups, isolating
//! one provider's failure into `failures` while every other provider still
//! lists. Each model entry carries the listing `badge` advertised through
//! `llm#listModels` and the catalog's `default` is the `agent-default-model`
//! service's current selection (null when that service is absent).

use serde_json::{Value, json};

use fr_wire::services::{auxiliary_model, llm};
use fr_wire::web_rpc::{RpcError, RpcResult};

use crate::services::Services;

#[cfg(test)]
mod tests;

/// Dispatches one `models` namespace call.
///
/// The namespace is owned here: an unknown method answers the truthful
/// `gateway/invocation-unavailable` instead of falling through to the
/// aggregate chain.
pub fn dispatch(services: &dyn Services, method: &str, _args: &Value) -> Option<RpcResult> {
    Some(match method {
        "catalog" => catalog(services),
        "initializeDefaultModel" => initialize_default_model(services),
        _ => RpcResult::failure(RpcError::at_endpoint(
            fr_wire::web_rpc::CODE_INVOCATION_UNAVAILABLE,
            &format!("models/{method}"),
            "this build exports no such models method",
        )),
    })
}

/// The browser model catalog (dsh `ModelController.catalog`): non-empty
/// provider groups, isolated failures, the deployment default, and each
/// model's listing badge.
fn catalog(services: &dyn Services) -> RpcResult {
    let providers = match services.call(llm::SERVICE_NAME, llm::METHOD_LIST_PROVIDERS, &json!({})) {
        Ok(providers) => providers,
        Err(error) => {
            return RpcResult::failure(RpcError::new(
                fr_wire::web_rpc::CODE_INTERNAL,
                format!("model catalog provider listing failed: {error}"),
                json!({}),
            ));
        }
    };
    let mut groups: Vec<Value> = Vec::new();
    let mut failures: Vec<Value> = Vec::new();
    let mut preview_catalog = serde_json::Map::new();
    let provider_rows = providers
        .get("providers")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    for provider in provider_rows {
        let Some(id) = provider.get("id").and_then(Value::as_str) else {
            continue;
        };
        let name = provider
            .get("name")
            .and_then(Value::as_str)
            .unwrap_or(id)
            .to_owned();
        match services.call(
            llm::SERVICE_NAME,
            llm::METHOD_LIST_MODELS,
            &json!({ "provider": id }),
        ) {
            Ok(reply) => {
                preview_catalog.insert(id.to_owned(), json!(model_ids(reply.get("models"))));
                let models = catalog_models(services, id, reply.get("models"));
                if models.is_empty() {
                    continue;
                }
                groups.push(json!({ "id": id, "name": name, "models": models }));
            }
            Err(error) => {
                preview_catalog.insert(id.to_owned(), Value::Null);
                failures.push(json!({ "id": id, "name": name, "message": error }));
            }
        }
    }
    let routable: Vec<&str> = groups
        .iter()
        .filter_map(|group| group.get("id").and_then(Value::as_str))
        .collect();
    let default = crate::session::default_selection(services).unwrap_or(Value::Null);
    let mut body = serde_json::Map::new();
    if let Some((slots, automatic)) = auxiliary_catalog(services, &preview_catalog) {
        body.insert("auxiliarySlots".to_owned(), slots);
        if let Some(automatic) = automatic {
            body.insert("auxiliaryAutomatic".to_owned(), automatic);
        }
    }
    body.insert("default".to_owned(), default);
    body.insert("routableProviders".to_owned(), json!(routable));
    body.insert("groups".to_owned(), json!(groups));
    body.insert("failures".to_owned(), json!(failures));
    RpcResult::value(Value::Object(body))
}

/// The advertised model ids of one provider listing (the
/// `previewAutomatic` catalog entry's shape).
fn model_ids(models: Option<&Value>) -> Vec<String> {
    models
        .and_then(Value::as_array)
        .map(|rows| {
            rows.iter()
                .filter_map(|model| model.get("id").and_then(Value::as_str))
                .map(str::to_owned)
                .collect()
        })
        .unwrap_or_default()
}

/// The active auxiliary task descriptors and Automatic preview (absent when
/// the `auxiliaryModel` service cannot be read; the dsh `ctx.get` optional).
fn auxiliary_catalog(
    services: &dyn Services,
    preview_catalog: &serde_json::Map<String, Value>,
) -> Option<(Value, Option<Value>)> {
    let listing = match services.call(
        auxiliary_model::SERVICE_NAME,
        auxiliary_model::METHOD_LIST,
        &json!({}),
    ) {
        Ok(reply) => reply,
        Err(error) => {
            eprintln!("fr-web-api: auxiliary model catalog unavailable: {error}");
            return None;
        }
    };
    let slots = listing.get("tasks").cloned().unwrap_or_else(|| json!([]));
    let automatic = match services.call(
        auxiliary_model::SERVICE_NAME,
        auxiliary_model::METHOD_PREVIEW_AUTOMATIC,
        &json!({ "catalog": preview_catalog }),
    ) {
        Ok(reply) => Some(reply.get("automatic").cloned().unwrap_or(Value::Null)),
        Err(error) => {
            eprintln!("fr-web-api: auxiliary model automatic preview unavailable: {error}");
            None
        }
    };
    Some((slots, automatic))
}

/// Maps one provider's model rows into catalog entries (reasoning efforts
/// come from the exact-route metadata; the badge is the listing's selector
/// label).
fn catalog_models(services: &dyn Services, provider: &str, models: Option<&Value>) -> Vec<Value> {
    let Some(rows) = models.and_then(Value::as_array) else {
        return Vec::new();
    };
    rows.iter()
        .filter_map(|model| {
            let id = model.get("id").and_then(Value::as_str)?;
            let name = model.get("name").and_then(Value::as_str).unwrap_or(id);
            let mut entry = serde_json::Map::new();
            entry.insert("id".to_owned(), json!(id));
            entry.insert("name".to_owned(), json!(name));
            if let Some(description) = model.get("description").and_then(Value::as_str) {
                entry.insert("description".to_owned(), json!(description));
            }
            if let Ok(info) = services.call(
                llm::SERVICE_NAME,
                llm::METHOD_RESOLVE_MODEL_INFO,
                &json!({ "provider": provider, "model": id }),
            ) && let Some(reasoning) = info.get("reasoning").filter(|value| value.is_object())
            {
                entry.insert("reasoning".to_owned(), reasoning.clone());
            }
            if let Some(badge) = model.get("badge").filter(|value| value.is_object()) {
                entry.insert("badge".to_owned(), badge.clone());
            }
            Some(Value::Object(entry))
        })
        .collect()
}

/// Initializes the deployment default model (the dsh
/// `ModelController.initializeDefaultModel` command). fr's
/// `agent-default-model` has no profile write path (PRD 19.2 item 79), so
/// this build answers the selected first routable model instead of persisting
/// it; a build with no configured provider answers
/// `models/provider-models-unavailable`.
fn initialize_default_model(services: &dyn Services) -> RpcResult {
    let catalog = catalog(services);
    let RpcResult::Ok(success) = &catalog else {
        return catalog;
    };
    let Some(value) = &success.value else {
        return RpcResult::void();
    };
    let first = value
        .get("groups")
        .and_then(Value::as_array)
        .and_then(|groups| {
            groups.iter().find_map(|group| {
                let provider = group.get("id")?.as_str()?;
                let model = group
                    .get("models")?
                    .as_array()?
                    .first()?
                    .get("id")?
                    .as_str()?;
                Some((provider.to_owned(), model.to_owned()))
            })
        });
    let Some((provider, model)) = first else {
        return RpcResult::failure(RpcError::new(
            "models/provider-models-unavailable",
            "no provider advertises an available model",
            json!({}),
        ));
    };
    RpcResult::value(json!({ "selected": { "provider": provider, "model": model } }))
}
