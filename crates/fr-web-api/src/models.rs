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

use fr_wire::services::{auxiliary_model, credentials, llm, settings};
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
/// the `auxiliaryModel` service is not composed or cannot be read; the dsh
/// `ctx.get` optional). The descriptor declares `auxiliaryModel` optional
/// (ABI v11), so an absent provider is the kernel's `inactive_dependency`
/// refusal and degrades silently.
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
        Err(error) if fr_wire::outbound::is_inactive_dependency(&error) => return None,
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
        Err(error) if fr_wire::outbound::is_inactive_dependency(&error) => None,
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
/// `ModelController.initializeDefaultModel` command).
///
/// dsh only initializes a `deepseek-account` model after login when no
/// provider API key is configured; fr excludes the account provider (Q3), so
/// in the shipped compositions this path answers
/// `models/provider-models-unavailable` unless a saved listed account model
/// already exists. `saveSelection` has no profile write path in this build
/// (PRD 19.2 item 79), so a required rewrite fails closed instead of
/// reporting success without saving.
fn initialize_default_model(services: &dyn Services) -> RpcResult {
    match has_provider_api_key(services) {
        Ok(true) => return RpcResult::void(),
        Ok(false) => {}
        Err(error) => return RpcResult::failure(error),
    }
    let catalog = catalog(services);
    let RpcResult::Ok(success) = &catalog else {
        return catalog;
    };
    let Some(value) = &success.value else {
        return RpcResult::void();
    };
    let account_models = value
        .get("groups")
        .and_then(Value::as_array)
        .and_then(|groups| {
            groups
                .iter()
                .find(|group| group.get("id").and_then(Value::as_str) == Some(ACCOUNT_PROVIDER))
        })
        .and_then(|group| group.get("models"))
        .and_then(Value::as_array);
    let Some(models) = account_models.filter(|models| !models.is_empty()) else {
        return account_models_unavailable();
    };
    let Some(first_model) = models
        .first()
        .and_then(|model| model.get("id"))
        .and_then(Value::as_str)
    else {
        return account_models_unavailable();
    };
    let saved = crate::session::default_selection(services);
    let saved_listed = saved.as_ref().is_some_and(|selection| {
        let provider = selection.get("provider").and_then(Value::as_str);
        let model = selection.get("model").and_then(Value::as_str);
        provider == Some(ACCOUNT_PROVIDER)
            && model.is_some_and(|model| {
                models
                    .iter()
                    .any(|listed| listed.get("id").and_then(Value::as_str) == Some(model))
            })
    });
    if saved_listed {
        return RpcResult::void();
    }
    RpcResult::failure(RpcError::new(
        fr_wire::web_rpc::CODE_INTERNAL,
        format!(
            "models/initializeDefaultModel cannot save the default selection ({ACCOUNT_PROVIDER}/{first_model}) in this build"
        ),
        json!({ "provider": ACCOUNT_PROVIDER, "model": first_model }),
    ))
}

/// The dsh provider name whose models `initializeDefaultModel` initializes.
const ACCOUNT_PROVIDER: &str = "deepseek-account";

/// The dsh refusal when the account provider lists no model.
fn account_models_unavailable() -> RpcResult {
    RpcResult::failure(RpcError::new(
        "models/provider-models-unavailable",
        format!("provider \"{ACCOUNT_PROVIDER}\" has no available models"),
        json!({ "provider": ACCOUNT_PROVIDER }),
    ))
}

/// Whether any configurable provider other than `deepseek-account` has a
/// configured API-key credential (the dsh `hasProviderApiKey` check). The
/// answer is independent of model availability: an empty catalog can still
/// have a configured key, and profiles without a key are skipped.
fn has_provider_api_key(services: &dyn Services) -> Result<bool, RpcError> {
    let configurable = services
        .call(llm::SERVICE_NAME, llm::METHOD_LIST_CONFIGURABLE, &json!({}))
        .map_err(|error| {
            RpcError::new(
                fr_wire::web_rpc::CODE_INTERNAL,
                format!("configurable provider listing failed: {error}"),
                json!({}),
            )
        })?;
    let Some(providers) = configurable.get("providers").and_then(Value::as_array) else {
        return Err(RpcError::new(
            fr_wire::web_rpc::CODE_INTERNAL,
            "configurable provider listing carries no providers array",
            json!({}),
        ));
    };
    // dsh inspects settings before walking providers: a missing settings
    // service refuses even when no configurable provider is declared.
    let namespaces = services
        .call(
            settings::SERVICE_NAME,
            settings::METHOD_LIST_NAMESPACES,
            &json!({}),
        )
        .map_err(|_error| {
            RpcError::new(
                "models/provider-credentials-unavailable",
                "provider credentials are unavailable",
                json!({}),
            )
        })?;
    let Some(namespace_rows) = namespaces.get("namespaces").and_then(Value::as_array) else {
        return Err(RpcError::new(
            fr_wire::web_rpc::CODE_INTERNAL,
            "settings listing carries no namespaces array",
            json!({}),
        ));
    };
    for provider in providers {
        if provider.get("provider").and_then(Value::as_str) == Some(ACCOUNT_PROVIDER) {
            continue;
        }
        let Some(settings_ns) = provider.get("settingsNs").and_then(Value::as_str) else {
            continue;
        };
        let settings_path: Vec<&str> = provider
            .get("settingsPath")
            .and_then(Value::as_array)
            .map(|rows| rows.iter().filter_map(Value::as_str).collect())
            .unwrap_or_default();
        let Some(namespace) = namespace_rows
            .iter()
            .find(|row| row.get("ns").and_then(Value::as_str) == Some(settings_ns))
        else {
            continue;
        };
        // fr's namespace values are kebab-case row configs (the fr-schema
        // key is `api-key-env`; the dsh camelCase field is the same fact).
        // An omitted profile key takes the row schema's default, the dsh
        // `effectiveConfig` projection (e.g. DeepSeek's `DEEPSEEK_API_KEY`).
        let profile = provider_profile(namespace.get("value"), &settings_path);
        let api_key_env = profile
            .and_then(|profile| profile.get("api-key-env"))
            .and_then(Value::as_str)
            .filter(|name| !name.is_empty())
            .map(str::to_owned)
            .or_else(|| {
                schema_default_for(
                    namespace.get("schema").unwrap_or(&Value::Null),
                    &settings_path,
                    "api-key-env",
                )
            });
        let Some(api_key_env) = api_key_env else {
            continue;
        };
        // `credentials` is a static inject of `fr-web-api`, so an absent
        // service refuses activation (Phase 10.3 optional-dependency
        // deviation); a live describe failure is surfaced as the dsh thrown
        // read-error text would be.
        let described = services
            .call(
                credentials::SERVICE_NAME,
                credentials::METHOD_DESCRIBE,
                &json!({ "ref": api_key_env }),
            )
            .map_err(|error| RpcError::new(fr_wire::web_rpc::CODE_INTERNAL, error, json!({})))?;
        if described.get("configured").and_then(Value::as_bool) == Some(true) {
            return Ok(true);
        }
    }
    Ok(false)
}

/// Resolves one configurable provider's profile object from a settings
/// namespace's value (the dsh `settingsPath` walk; non-object steps answer
/// no profile).
fn provider_profile<'a>(value: Option<&'a Value>, settings_path: &[&str]) -> Option<&'a Value> {
    let mut profile = value?;
    if !profile.is_object() {
        return None;
    }
    for segment in settings_path {
        profile = profile.get(*segment)?;
        if !profile.is_object() {
            return None;
        }
    }
    Some(profile)
}

/// Resolves the schema default of `field` at `settings_path` inside one
/// settings namespace's JSON schema (the dsh effective-config defaults that
/// fr's composed row values do not materialize). Unwraps `anyOf`/`oneOf`/
/// `allOf` branches and arbitrary dictionary keys (`additionalProperties`).
fn schema_default_for(schema: &Value, settings_path: &[&str], field: &str) -> Option<String> {
    let mut node = schema;
    for segment in settings_path.iter().chain(std::iter::once(&field)) {
        node = schema_property(node, segment)?;
        if *segment == field {
            return node
                .get("default")
                .and_then(Value::as_str)
                .filter(|value| !value.is_empty())
                .map(str::to_owned);
        }
    }
    None
}

/// One schema property lookup: declared properties first, then the
/// dictionary `additionalProperties` schema, then union branches.
fn schema_property<'a>(schema: &'a Value, segment: &str) -> Option<&'a Value> {
    if let Some(properties) = schema.get("properties").and_then(Value::as_object) {
        if let Some(property) = properties.get(segment) {
            return Some(property);
        }
        if properties.is_empty()
            && let Some(additional) = schema.get("additionalProperties").filter(|v| v.is_object())
        {
            return Some(additional);
        }
    } else if let Some(additional) = schema.get("additionalProperties").filter(|v| v.is_object()) {
        return Some(additional);
    }
    for key in ["anyOf", "oneOf", "allOf"] {
        if let Some(branches) = schema.get(key).and_then(Value::as_array) {
            for branch in branches {
                if let Some(property) = schema_property(branch, segment) {
                    return Some(property);
                }
            }
        }
    }
    None
}
