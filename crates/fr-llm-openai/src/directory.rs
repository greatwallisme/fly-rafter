//! Provider settings directory projections for hand-declared routes.
//!
//! No catalog is synthesized: models come from the same resolved catalog
//! the generation adapter serves.

use crate::config::ResolvedRouteProfile;
use crate::models::Modality;
use serde_json::{Value, json};
use std::collections::BTreeMap;

/// Settings directory and discovery documents for the active routes.
#[must_use]
pub fn directory_projection(
    profiles: &BTreeMap<String, ResolvedRouteProfile>,
    settings_ns: &'static str,
) -> (Vec<Value>, BTreeMap<String, Vec<Value>>) {
    let entries = profiles
        .values()
        .map(|profile| {
            json!({
                "provider": profile.provider,
                "displayName": profile.display_name,
                "settingsNs": settings_ns,
                "settingsPath": ["providers", profile.provider],
                "declared": true,
            })
        })
        .collect();
    let discoveries = profiles
        .iter()
        .map(|(provider, profile)| {
            let models = profile
                .catalog
                .models
                .iter()
                .map(|model| {
                    json!({
                        "id": model.id,
                        "name": model.name,
                        "contextWindow": model.context_window,
                        "maxTokens": model.max_tokens,
                        "inputModalities": model.input.iter().map(|item| match item {
                            Modality::Text => "text",
                            Modality::Image => "image",
                        }).collect::<Vec<_>>(),
                    })
                })
                .collect();
            (provider.clone(), models)
        })
        .collect();
    (entries, discoveries)
}

#[cfg(test)]
mod tests {
    use super::directory_projection;
    use crate::config::resolve_route_profile;
    use serde_json::json;
    use std::collections::BTreeMap;

    #[test]
    fn projections_carry_resolved_route_models_without_inventing_entries() {
        let profile = resolve_route_profile(
            "acme",
            &json!({
                "display-name": "Acme Gateway",
                "api": "openai-completions",
                "base-url": "http://127.0.0.1:1/v1",
                "models": [{"id": "acme-large", "context-window": 4096, "max-tokens": 512}]
            }),
        )
        .expect("valid profile");
        let mut profiles = BTreeMap::new();
        profiles.insert("acme".to_owned(), profile);
        let (entries, discoveries) = directory_projection(&profiles, "llm-openai");
        assert_eq!(
            entries,
            vec![json!({
                "provider": "acme", "displayName": "Acme Gateway",
                "settingsNs": "llm-openai", "settingsPath": ["providers", "acme"], "declared": true
            })]
        );
        assert_eq!(
            discoveries["acme"],
            vec![json!({
                "id": "acme-large", "name": "acme-large", "contextWindow": 4096,
                "maxTokens": 512, "inputModalities": ["text"]
            })]
        );
    }
}
