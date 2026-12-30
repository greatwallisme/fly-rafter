//! Tests for the `DeepSeek` model-listing parser, cache, and listed catalog.

use crate::listed_catalog::resolve_listed_catalog;
use crate::listing::{
    ListedFacts, ListedPromptUpdate, ListedToolUpdate, ListingEntry, ModelListing,
    model_listing_url, parse_model_listing,
};
use crate::listing_cache::{ListingDependencies, ListingSettings, ModelListingCache};
use fr_llm::adapter::ModelModality;
use fr_llm::error::LlmError;
use serde_json::json;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

fn supported() -> Vec<crate::models::CatalogModel> {
    vec![crate::models::CatalogModel {
        id: "deepseek-flash".to_owned(),
        name: Some("Built-in".to_owned()),
        description: None,
        context_window: Some(1_000_000),
        max_tokens: None,
        input_modalities: Some(vec![ModelModality::Text, ModelModality::Image]),
        image_pixel_budget: None,
        image_target_bytes: Some(2 * 1024 * 1024),
        system_prompt_update: Some(fr_wire::call_config::SystemPromptUpdate::InHistory),
        tool_update: Some(fr_wire::call_config::ToolUpdate::InHistory),
    }]
}

#[test]
fn listing_layers_over_the_supported_catalog_and_hides_unusable_entries() {
    let listing = ModelListing {
        entries: vec![
            ListingEntry {
                id: "deepseek-flash".to_owned(),
                name: Some("Listed Flash".to_owned()),
                facts: Some(ListedFacts {
                    input_modalities: vec![ModelModality::Text],
                    context_window: Some(500_000),
                    max_output_tokens: Some(200_000),
                    system_prompt_update: Some(ListedPromptUpdate::LeadingOnly),
                    tool_update: Some(ListedToolUpdate::AdditionOnly),
                }),
            },
            ListingEntry {
                id: "new-model".to_owned(),
                name: None,
                facts: Some(ListedFacts {
                    input_modalities: vec![ModelModality::Text],
                    context_window: None,
                    max_output_tokens: None,
                    system_prompt_update: None,
                    tool_update: None,
                }),
            },
            ListingEntry {
                id: "unusable".to_owned(),
                name: None,
                facts: None,
            },
        ],
        skipped: 0,
    };
    let catalog = resolve_listed_catalog(Some(&listing), &supported(), 128_000);
    assert_eq!(catalog.len(), 2);
    let flash = &catalog[0];
    assert_eq!(flash.name.as_deref(), Some("Listed Flash"));
    assert_eq!(flash.context_window, Some(500_000));
    assert_eq!(flash.max_tokens, Some(128_000));
    assert_eq!(flash.input_modalities, Some(vec![ModelModality::Text]));
    assert_eq!(flash.image_target_bytes, None);
    assert_eq!(flash.system_prompt_update, None);
    assert_eq!(
        flash.tool_update,
        Some(fr_wire::call_config::ToolUpdate::AdditionOnly)
    );
    assert_eq!(catalog[1].id, "new-model");
}

#[test]
fn without_a_listing_the_supported_catalog_is_unchanged() {
    assert_eq!(
        resolve_listed_catalog(None, &supported(), 128_000),
        supported()
    );
}

#[test]
fn model_listing_url_keeps_only_the_origin() {
    assert_eq!(
        model_listing_url("https://api.deepseek.com/anthropic/v1").as_deref(),
        Some("https://api.deepseek.com/models")
    );
    assert_eq!(
        model_listing_url("http://127.0.0.1:8080/prefix?x=1").as_deref(),
        Some("http://127.0.0.1:8080/models")
    );
}

#[test]
fn parse_model_listing_decodes_usable_and_unusable_entries() {
    let body = json!({
        "data": [
            {
                "id": "deepseek-flash",
                "name": "Flash",
                "api_capabilities": { "anthropic_messages": {
                    "system_prompt_update": "in-history",
                    "tool_update": "addition-only",
                }},
                "input_modalities": ["text", "image"],
                "output_modalities": ["text"],
                "context_window": 1_000_000,
                "max_output_tokens": 128_000,
            },
            { "id": "text-only", "api_capabilities": {} },
            { "id": "deepseek-flash" },
            { "name": "no id" },
        ]
    });
    let listing = parse_model_listing(&body).expect("listing");
    assert_eq!(listing.entries.len(), 2);
    assert_eq!(listing.skipped, 2);
    let first = &listing.entries[0];
    assert_eq!(first.id, "deepseek-flash");
    assert_eq!(first.name.as_deref(), Some("Flash"));
    let facts = first.facts.as_ref().expect("usable");
    assert_eq!(
        facts.input_modalities,
        vec![ModelModality::Text, ModelModality::Image]
    );
    assert_eq!(facts.context_window, Some(1_000_000));
    assert_eq!(facts.max_output_tokens, Some(128_000));
    assert_eq!(
        facts.system_prompt_update,
        Some(ListedPromptUpdate::InHistory)
    );
    assert_eq!(facts.tool_update, Some(ListedToolUpdate::AdditionOnly));
    assert!(listing.entries[1].facts.is_none());
}

#[test]
fn parse_model_listing_refuses_missing_data_and_empty_entries() {
    assert_eq!(
        parse_model_listing(&json!({})).expect_err("no data").code(),
        "INVALID_RESPONSE"
    );
    assert_eq!(
        parse_model_listing(&json!({ "data": [{ "name": "x" }] }))
            .expect_err("no entry")
            .message(),
        "DeepSeek model listing contains no model entry"
    );
}

fn listing(id: &str) -> ModelListing {
    ModelListing {
        entries: vec![ListingEntry {
            id: id.to_owned(),
            name: None,
            facts: None,
        }],
        skipped: 0,
    }
}

fn dependencies(
    settings: Arc<Mutex<Option<ListingSettings>>>,
    now: Arc<AtomicU64>,
    loads: Arc<AtomicU64>,
    fail_after: u64,
) -> ListingDependencies {
    ListingDependencies {
        settings: Arc::new(move || settings.lock().ok().and_then(|slot| slot.clone())),
        credential: Arc::new(|_url| Some(vec![("x-api-key".to_owned(), "k".to_owned())])),
        load: Arc::new(move |_url, _headers, _timeout| {
            let count = loads.fetch_add(1, Ordering::SeqCst);
            if count >= fail_after {
                Err(
                    LlmError::try_new("down", "TRANSPORT", None, None, None, None)
                        .expect("static error"),
                )
            } else {
                Ok(listing(&format!("m{count}")))
            }
        }),
        now_ms: Arc::new(move || now.load(Ordering::SeqCst)),
        info: Arc::new(|_message| {}),
        warn: Arc::new(|_message| {}),
        changed: Arc::new(|| {}),
    }
}

#[test]
fn first_access_loads_and_stale_access_refreshes_in_the_background() {
    let now = Arc::new(AtomicU64::new(1_000));
    let loads = Arc::new(AtomicU64::new(0));
    let settings = Arc::new(Mutex::new(Some(ListingSettings {
        url: "https://gw.example/models".to_owned(),
        timeout_ms: 100,
        max_age_ms: 600_000,
    })));
    let cache = ModelListingCache::new(dependencies(
        Arc::clone(&settings),
        Arc::clone(&now),
        Arc::clone(&loads),
        u64::MAX,
    ));
    let first = cache.view();
    assert!(first.authenticated);
    assert_eq!(
        first
            .listing
            .as_ref()
            .map(|listing| listing.entries[0].id.as_str()),
        Some("m0")
    );
    assert_eq!(loads.load(Ordering::SeqCst), 1);
    // A fresh listing returns immediately without another load.
    now.store(1_000 + 600_000 - 1, Ordering::SeqCst);
    assert_eq!(
        cache
            .view()
            .listing
            .as_ref()
            .map(|listing| listing.entries[0].id.as_str()),
        Some("m0")
    );
    assert_eq!(loads.load(Ordering::SeqCst), 1);
    // A stale listing returns the retained one and refreshes in the background.
    now.store(1_000 + 600_000, Ordering::SeqCst);
    assert_eq!(
        cache
            .view()
            .listing
            .as_ref()
            .map(|listing| listing.entries[0].id.as_str()),
        Some("m0")
    );
    let deadline = std::time::Instant::now() + Duration::from_secs(2);
    while loads.load(Ordering::SeqCst) < 2 && std::time::Instant::now() < deadline {
        std::thread::park_timeout(Duration::from_millis(5));
    }
    assert!(loads.load(Ordering::SeqCst) >= 2);
    cache.dispose();
}

#[test]
fn a_failed_load_keeps_the_last_successful_listing() {
    let now = Arc::new(AtomicU64::new(1_000));
    let loads = Arc::new(AtomicU64::new(0));
    let settings = Arc::new(Mutex::new(Some(ListingSettings {
        url: "https://gw.example/models".to_owned(),
        timeout_ms: 100,
        max_age_ms: 0,
    })));
    let cache = ModelListingCache::new(dependencies(
        Arc::clone(&settings),
        Arc::clone(&now),
        Arc::clone(&loads),
        1,
    ));
    assert!(cache.view().listing.is_some());
    // A second scope load fails and keeps the previous listing.
    let failing = ModelListingCache::new(ListingDependencies {
        settings: Arc::new(|| {
            Some(ListingSettings {
                url: "https://gw.example/models".to_owned(),
                timeout_ms: 100,
                max_age_ms: 0,
            })
        }),
        credential: Arc::new(|_url| Some(vec![("x-api-key".to_owned(), "k".to_owned())])),
        load: Arc::new(|_url, _headers, _timeout| {
            Err(
                LlmError::try_new("down", "TRANSPORT", None, None, None, None)
                    .expect("static error"),
            )
        }),
        now_ms: Arc::new(|| 1_000),
        info: Arc::new(|_message| {}),
        warn: Arc::new(|_message| {}),
        changed: Arc::new(|| {}),
    });
    let view = failing.view();
    assert!(view.authenticated);
    assert!(view.listing.is_none());
    failing.dispose();
    cache.dispose();
}
