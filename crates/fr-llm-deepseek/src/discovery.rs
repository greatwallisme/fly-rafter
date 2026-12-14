//! `DeepSeek` discovery catalog plus the shared endpoint listing algorithm.
use crate::models::{CatalogModel, default_models};
pub use fr_llm::discovery::{DiscoveryRefusal, discover_listing};
use fr_llm::error::LlmError;
use fr_net::http::Fetch;
use serde_json::{Value, json};
const CATALOG_PROVIDER: &str = "deepseek-official";

/// The in-process catalog answer (the dsh catalog arm; the fr
/// `DEFAULT_MODELS` entries projected to the discovered-model shape).
#[must_use]
pub fn catalog_entries() -> Vec<Value> {
    default_models().iter().map(catalog_entry).collect()
}

/// One [`CatalogModel`] as the discovered-model wire document (the dsh
/// `catalogModelInfo` fields the discovery reply carries: id/name/
/// contextWindow/maxTokens/inputModalities).
#[must_use]
fn catalog_entry(model: &CatalogModel) -> Value {
    let mut map = serde_json::Map::new();
    map.insert("id".to_owned(), json!(model.id));
    if let Some(name) = &model.name {
        map.insert("name".to_owned(), json!(name));
    }
    if let Some(window) = model.context_window {
        map.insert("contextWindow".to_owned(), json!(window));
    }
    if let Some(max_tokens) = model.max_tokens {
        map.insert("maxTokens".to_owned(), json!(max_tokens));
    }
    if let Some(modalities) = &model.input_modalities {
        let names: Vec<&str> = modalities
            .iter()
            .filter_map(|modality| match modality {
                fr_llm::adapter::ModelModality::Text => Some("text"),
                fr_llm::adapter::ModelModality::Image => Some("image"),
                // A future modality stays absent from the discovery
                // projection (the dsh reply shape carries no
                // unknown-modality extension; the catalog remains the
                // authority for request admission).
                fr_llm::adapter::ModelModality::Other(_) => None,
            })
            .collect();
        map.insert("inputModalities".to_owned(), json!(names));
    }
    Value::Object(map)
}

/// In-process catalog or a shared draft endpoint listing.
///
/// # Errors
///
/// Returns the provider discovery taxonomy for an invalid key, protocol,
/// endpoint failure or malformed model listing.
pub fn discover_models(request: &Value, fetch: &dyn Fetch) -> Result<Vec<Value>, LlmError> {
    if request.get("provider").and_then(Value::as_str) == Some(CATALOG_PROVIDER) {
        return Ok(catalog_entries());
    }
    if request
        .get("baseURL")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .is_empty()
    {
        return Err(plain_error(
            &format!(
                "the fr build ships a catalog only for provider \"{CATALOG_PROVIDER}\", so this provider's models can only come from its endpoint; set a baseURL, or enter this provider's models by hand"
            ),
            DiscoveryRefusal::Failed,
        ));
    }
    discover_listing(request, fetch)
}

fn plain_error(message: &str, refusal: DiscoveryRefusal) -> LlmError {
    let code = match refusal {
        DiscoveryRefusal::UnsupportedProtocol => "DISCOVERY_UNSUPPORTED",
        DiscoveryRefusal::Failed => "DISCOVERY_FAILED",
    };
    LlmError::try_new(message, code, None, None, None, None)
        .expect("static message and code satisfy the LlmError invariants")
}

#[cfg(test)]
mod tests {
    use super::{catalog_entries, discover_models};
    use serde_json::json;
    #[test]
    fn the_catalog_provider_answers_without_any_network() {
        let models = discover_models(
            &json!({"provider":"deepseek-official"}),
            &fr_net::http::UreqFetch::new(),
        )
        .expect("catalog");
        assert_eq!(models, catalog_entries());
        assert_eq!(models[0]["id"], "deepseek-flash");
    }
    #[test]
    fn a_draft_without_base_url_and_unknown_provider_refuses() {
        let error = discover_models(
            &json!({"provider":"other"}),
            &fr_net::http::UreqFetch::new(),
        )
        .expect_err("no endpoint");
        assert_eq!(error.code(), "DISCOVERY_FAILED");
        assert!(
            error
                .message()
                .contains("models can only come from its endpoint")
        );
    }
}
