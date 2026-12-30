//! A listed catalog: this build's model knowledge layered under the last
//! successful `/models` listing.
//!
//! (dsh `listed-catalog.ts`; the client requirement gating and model
//! overrides are recorded for Phase 12).

use crate::listing::{ListedBadge, ListedPromptUpdate, ListedToolUpdate, ModelListing};
use crate::models::CatalogModel;
use fr_wire::call_config::{SystemPromptUpdate, ToolUpdate};

/// Replace fields of an entry; a text-only result drops the image limits it
/// inherited (dsh `layered`).
fn layered(model: CatalogModel, layer: CatalogModel) -> CatalogModel {
    let mut merged = CatalogModel {
        id: model.id,
        name: layer.name.or(model.name),
        description: layer.description.or(model.description),
        context_window: layer.context_window.or(model.context_window),
        max_tokens: layer.max_tokens.or(model.max_tokens),
        input_modalities: layer.input_modalities.or(model.input_modalities),
        image_pixel_budget: layer.image_pixel_budget.or(model.image_pixel_budget),
        image_target_bytes: layer.image_target_bytes.or(model.image_target_bytes),
        system_prompt_update: layer.system_prompt_update.or(model.system_prompt_update),
        tool_update: layer.tool_update.or(model.tool_update),
        badge: layer.badge.or(model.badge),
    };
    if !merged
        .input_modalities
        .as_ref()
        .is_some_and(|modalities| modalities.contains(&fr_llm::adapter::ModelModality::Image))
    {
        if layer.image_pixel_budget.is_none() {
            merged.image_pixel_budget = None;
        }
        if layer.image_target_bytes.is_none() {
            merged.image_target_bytes = None;
        }
    }
    merged
}

/// Resolve a route's catalog from its listing (dsh `resolveListedCatalog`).
///
/// Without a listing the supported catalog is returned unchanged. With one,
/// each usable listed entry is layered over the supported entry of the same
/// id (or forms a new entry), followed by the supported models the listing
/// does not offer.
#[must_use]
pub fn resolve_listed_catalog(
    listing: Option<&ModelListing>,
    supported: &[CatalogModel],
    route_max_tokens: u64,
) -> Vec<CatalogModel> {
    let Some(listing) = listing else {
        return supported.to_vec();
    };
    let mut offered: Vec<CatalogModel> = Vec::new();
    for entry in &listing.entries {
        let Some(facts) = &entry.facts else {
            continue;
        };
        let base = supported
            .iter()
            .find(|model| model.id == entry.id)
            .cloned()
            .unwrap_or_else(|| CatalogModel {
                id: entry.id.clone(),
                name: None,
                description: None,
                context_window: None,
                max_tokens: None,
                input_modalities: None,
                image_pixel_budget: None,
                image_target_bytes: None,
                system_prompt_update: None,
                tool_update: None,
                badge: None,
            });
        // A declared `leading-only` mode removes the inherited capability.
        let mut inherited = base.clone();
        if facts.system_prompt_update == Some(ListedPromptUpdate::LeadingOnly) {
            inherited.system_prompt_update = None;
        }
        if facts.tool_update == Some(ListedToolUpdate::LeadingOnly) {
            inherited.tool_update = None;
        }
        let layer = CatalogModel {
            id: entry.id.clone(),
            name: entry.name.clone(),
            description: None,
            context_window: facts.context_window,
            max_tokens: facts.max_output_tokens.map(|cap| cap.min(route_max_tokens)),
            input_modalities: Some(facts.input_modalities.clone()),
            image_pixel_budget: None,
            image_target_bytes: None,
            system_prompt_update: match facts.system_prompt_update {
                Some(ListedPromptUpdate::InHistory) => Some(SystemPromptUpdate::InHistory),
                _ => None,
            },
            tool_update: match facts.tool_update {
                Some(ListedToolUpdate::InHistory) => Some(ToolUpdate::InHistory),
                Some(ListedToolUpdate::AdditionOnly) => Some(ToolUpdate::AdditionOnly),
                _ => None,
            },
            badge: match &entry.badge {
                Some(ListedBadge::Badge(badge)) => Some(badge.clone()),
                _ => None,
            },
        };
        offered.push(layered(inherited, layer));
    }
    let offered_ids: std::collections::HashSet<String> =
        offered.iter().map(|model| model.id.clone()).collect();
    let mut resolution = offered;
    for model in supported {
        if !offered_ids.contains(model.id.as_str()) {
            resolution.push(model.clone());
        }
    }
    resolution
}
