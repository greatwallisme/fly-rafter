//! Tests for the `DeepSeek` model-listing parser, cache, and listed catalog.

use crate::listed_catalog::resolve_listed_catalog;
use crate::listing::{
    ListedBadge, ListedFacts, ListedPromptUpdate, ListedToolUpdate, ListingEntry, ModelListing,
    model_listing_url, parse_model_listing,
};
use crate::listing_cache::{ListingDependencies, ListingSettings, ModelListingCache};
use fr_llm::adapter::{LlmModelBadge, LlmModelBadgeTone, LocalizedText, ModelModality};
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
        badge: None,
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
                badge: None,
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
                badge: None,
            },
            ListingEntry {
                id: "unusable".to_owned(),
                name: None,
                facts: None,
                badge: None,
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
fn listing_parses_localized_badge_and_tone() {
    let usable = json!({ "anthropic_messages": {} });
    let body = json!({
        "data": [
            {
                "id": "localized",
                "api_capabilities": usable,
                "client_metadata": { "fly-rafter": { "badge": {
                    "text": { "en": "New", "zh": "新" },
                    "tone": "info",
                } } },
            },
            {
                "id": "literal",
                "api_capabilities": usable,
                "client_metadata": { "fly-rafter": { "badge": { "text": "Beta" } } },
            },
            {
                "id": "unknown-tone",
                "api_capabilities": usable,
                "client_metadata": { "fly-rafter": { "badge": {
                    "text": "New",
                    "tone": "mystery",
                } } },
            },
            {
                "id": "missing-en",
                "api_capabilities": usable,
                "client_metadata": { "fly-rafter": { "badge": { "text": { "zh": "新" } } } },
            },
            {
                "id": "multiline",
                "api_capabilities": usable,
                "client_metadata": { "fly-rafter": { "badge": { "text": "New\nLine" } } },
            },
            {
                "id": "too-long",
                "api_capabilities": usable,
                "client_metadata": { "fly-rafter": { "badge": { "text": "1234567890123" } } },
            },
            {
                "id": "none",
                "api_capabilities": usable,
            },
        ]
    });
    let listing = parse_model_listing(&body).expect("listing");
    let badge = |id: &str| {
        listing
            .entries
            .iter()
            .find(|entry| entry.id == id)
            .expect("entry")
            .badge
            .clone()
    };
    assert_eq!(
        badge("localized"),
        Some(ListedBadge::Badge(LlmModelBadge {
            text: LocalizedText::Translations(
                [
                    ("en".to_owned(), "New".to_owned()),
                    ("zh".to_owned(), "新".to_owned())
                ]
                .into_iter()
                .collect()
            ),
            tone: LlmModelBadgeTone::Info,
        }))
    );
    assert_eq!(
        badge("literal"),
        Some(ListedBadge::Badge(LlmModelBadge {
            text: LocalizedText::Plain("Beta".to_owned()),
            tone: LlmModelBadgeTone::Neutral,
        }))
    );
    assert_eq!(
        badge("unknown-tone"),
        Some(ListedBadge::Badge(LlmModelBadge {
            text: LocalizedText::Plain("New".to_owned()),
            tone: LlmModelBadgeTone::Neutral,
        }))
    );
    for id in ["missing-en", "multiline", "too-long"] {
        assert!(
            matches!(badge(id), Some(ListedBadge::Invalid(_))),
            "{id} badge is invalid: {:?}",
            badge(id)
        );
    }
    assert_eq!(badge("none"), None);
}

#[test]
fn listed_catalog_layers_badges_over_supported() {
    let facts = ListedFacts {
        input_modalities: vec![ModelModality::Text],
        context_window: None,
        max_output_tokens: None,
        system_prompt_update: None,
        tool_update: None,
    };
    let badge = |text: &str, tone: LlmModelBadgeTone| {
        Some(ListedBadge::Badge(LlmModelBadge {
            text: LocalizedText::Plain(text.to_owned()),
            tone,
        }))
    };
    let listing = ModelListing {
        entries: vec![
            ListingEntry {
                id: "deepseek-flash".to_owned(),
                name: None,
                facts: Some(facts.clone()),
                badge: badge("New", LlmModelBadgeTone::Info),
            },
            ListingEntry {
                id: "new-model".to_owned(),
                name: None,
                facts: Some(facts.clone()),
                badge: badge("Beta", LlmModelBadgeTone::Success),
            },
            ListingEntry {
                id: "bad-badge".to_owned(),
                name: None,
                facts: Some(facts),
                badge: Some(ListedBadge::Invalid("bad".to_owned())),
            },
        ],
        skipped: 0,
    };
    let catalog = resolve_listed_catalog(Some(&listing), &crate::models::default_models(), 128_000);
    let of = |id: &str| catalog.iter().find(|model| model.id == id).expect("model");
    assert_eq!(
        of("deepseek-flash").badge,
        Some(LlmModelBadge {
            text: LocalizedText::Plain("New".to_owned()),
            tone: LlmModelBadgeTone::Info,
        })
    );
    assert_eq!(
        of("new-model").badge,
        Some(LlmModelBadge {
            text: LocalizedText::Plain("Beta".to_owned()),
            tone: LlmModelBadgeTone::Success,
        })
    );
    assert_eq!(of("bad-badge").badge, None);
    // The supported entry the listing does not offer keeps no badge.
    assert_eq!(of("deepseek-v4-pro").badge, None);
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
            badge: None,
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
#[test]
fn dispose_waits_for_an_in_flight_load_and_its_change_callback() {
    use std::sync::mpsc;
    let (load_started_tx, load_started_rx) = mpsc::channel::<()>();
    let (release_load_tx, release_load_rx) = mpsc::channel::<()>();
    let (changed_started_tx, changed_started_rx) = mpsc::channel::<()>();
    let (release_changed_tx, release_changed_rx) = mpsc::channel::<()>();
    let (disposed_tx, disposed_rx) = mpsc::channel::<()>();
    let load_started_tx = Mutex::new(load_started_tx);
    let release_load_rx = Mutex::new(release_load_rx);
    let changed_started_tx = Mutex::new(changed_started_tx);
    let release_changed_rx = Mutex::new(release_changed_rx);
    let cache = ModelListingCache::new(ListingDependencies {
        settings: Arc::new(|| {
            Some(ListingSettings {
                url: "https://gw.example/models".to_owned(),
                timeout_ms: 100,
                max_age_ms: 0,
            })
        }),
        credential: Arc::new(|_url| Some(vec![("x-api-key".to_owned(), "k".to_owned())])),
        load: Arc::new(move |_url, _headers, _timeout| {
            let _ = load_started_tx.lock().expect("load started").send(());
            let _ = release_load_rx.lock().expect("release load").recv();
            Ok(listing("first"))
        }),
        now_ms: Arc::new(|| 1_000),
        info: Arc::new(|_message| {}),
        warn: Arc::new(|_message| {}),
        changed: Arc::new(move || {
            let _ = changed_started_tx.lock().expect("changed started").send(());
            let _ = release_changed_rx.lock().expect("release changed").recv();
        }),
    });
    let viewer_cache = Arc::clone(&cache);
    let viewer = std::thread::spawn(move || {
        let _ = viewer_cache.view();
    });
    load_started_rx
        .recv_timeout(Duration::from_secs(2))
        .expect("load starts");
    release_load_tx.send(()).expect("release load");
    changed_started_rx
        .recv_timeout(Duration::from_secs(2))
        .expect("changed callback starts");
    let dispose_cache = Arc::clone(&cache);
    let disposer = std::thread::spawn(move || {
        dispose_cache.dispose();
        let _ = disposed_tx.send(());
    });
    assert!(
        disposed_rx
            .recv_timeout(Duration::from_millis(100))
            .is_err(),
        "dispose must wait for the in-flight changed callback"
    );
    release_changed_tx.send(()).expect("release changed");
    disposed_rx
        .recv_timeout(Duration::from_secs(2))
        .expect("dispose returns after the callback");
    viewer.join().expect("viewer joins");
    disposer.join().expect("disposer joins");
}

#[test]
fn dispose_during_an_in_flight_load_returns_after_the_load_settles() {
    use std::sync::mpsc;
    let (load_started_tx, load_started_rx) = mpsc::channel::<()>();
    let (release_load_tx, release_load_rx) = mpsc::channel::<()>();
    let (disposed_tx, disposed_rx) = mpsc::channel::<()>();
    let load_started_tx = Mutex::new(load_started_tx);
    let release_load_rx = Mutex::new(release_load_rx);
    let cache = ModelListingCache::new(ListingDependencies {
        settings: Arc::new(|| {
            Some(ListingSettings {
                url: "https://gw.example/models".to_owned(),
                timeout_ms: 100,
                max_age_ms: 0,
            })
        }),
        credential: Arc::new(|_url| Some(vec![("x-api-key".to_owned(), "k".to_owned())])),
        load: Arc::new(move |_url, _headers, _timeout| {
            let _ = load_started_tx.lock().expect("load started").send(());
            let _ = release_load_rx.lock().expect("release load").recv();
            Ok(listing("first"))
        }),
        now_ms: Arc::new(|| 1_000),
        info: Arc::new(|_message| {}),
        warn: Arc::new(|_message| {}),
        changed: Arc::new(|| {}),
    });
    let viewer_cache = Arc::clone(&cache);
    let viewer = std::thread::spawn(move || {
        let _ = viewer_cache.view();
    });
    load_started_rx
        .recv_timeout(Duration::from_secs(2))
        .expect("load starts");
    let dispose_cache = Arc::clone(&cache);
    let disposer = std::thread::spawn(move || {
        dispose_cache.dispose();
        let _ = disposed_tx.send(());
    });
    assert!(
        disposed_rx
            .recv_timeout(Duration::from_millis(100))
            .is_err(),
        "dispose must wait for the in-flight load to settle"
    );
    release_load_tx.send(()).expect("release load");
    disposed_rx
        .recv_timeout(Duration::from_secs(2))
        .expect("dispose returns after the load settles");
    viewer.join().expect("viewer joins");
    disposer.join().expect("disposer joins");
}

#[test]
fn dispose_after_a_panicking_load_callback_returns() {
    use std::sync::mpsc;
    let (load_started_tx, load_started_rx) = mpsc::channel::<()>();
    let (release_load_tx, release_load_rx) = mpsc::channel::<()>();
    let (disposed_tx, disposed_rx) = mpsc::channel::<()>();
    let load_started_tx = Mutex::new(load_started_tx);
    let release_load_rx = Mutex::new(release_load_rx);
    let cache = ModelListingCache::new(ListingDependencies {
        settings: Arc::new(|| {
            Some(ListingSettings {
                url: "https://gw.example/models".to_owned(),
                timeout_ms: 100,
                max_age_ms: 0,
            })
        }),
        credential: Arc::new(|_url| Some(vec![("x-api-key".to_owned(), "k".to_owned())])),
        load: Arc::new(move |_url, _headers, _timeout| {
            let _ = load_started_tx.lock().expect("load started").send(());
            let _ = release_load_rx.lock().expect("release load").recv();
            panic!("load callback panic");
        }),
        now_ms: Arc::new(|| 1_000),
        info: Arc::new(|_message| {}),
        warn: Arc::new(|_message| {}),
        changed: Arc::new(|| {}),
    });
    let viewer_cache = Arc::clone(&cache);
    let viewer = std::thread::spawn(move || {
        let _ = viewer_cache.view();
    });
    load_started_rx
        .recv_timeout(Duration::from_secs(2))
        .expect("load starts");
    release_load_tx.send(()).expect("release load");
    let dispose_cache = Arc::clone(&cache);
    let disposer = std::thread::spawn(move || {
        dispose_cache.dispose();
        let _ = disposed_tx.send(());
    });
    disposed_rx
        .recv_timeout(Duration::from_secs(2))
        .expect("dispose returns after the panicking load unwinds");
    viewer.join().expect("viewer joins");
    disposer.join().expect("disposer joins");
}
