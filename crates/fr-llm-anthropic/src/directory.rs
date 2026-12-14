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
