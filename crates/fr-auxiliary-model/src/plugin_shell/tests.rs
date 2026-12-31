// Rust guideline compliant 2026-12-30
//! Tests for the auxiliary-model shell helpers and descriptor.

use serde_json::json;

use super::{
    DefaultEffort, DefaultModel, ModelPreference, descriptor_json, error_envelope, parse_catalog,
    parse_preference, parse_primary, parse_task,
};
use crate::config::Route;

#[test]
fn the_descriptor_names_the_service_and_llm_injection() {
    let descriptor: serde_json::Value =
        serde_json::from_str(&descriptor_json()).expect("descriptor");
    assert_eq!(descriptor["name"], json!("fr-auxiliary-model"));
    assert_eq!(descriptor["provide"], json!(["auxiliaryModel"]));
    assert_eq!(descriptor["inject"], json!(["llm"]));
}

#[test]
fn parses_task_descriptors_and_primary_routes() {
    let task = parse_task(&json!({
        "id": "session-title",
        "defaultModel": "auxiliary",
        "defaultEffort": "lowest",
    }))
    .expect("task");
    assert_eq!(task.id, "session-title");
    assert_eq!(task.default_model, DefaultModel::Auxiliary);
    assert_eq!(task.default_effort, DefaultEffort::Lowest);
    let selected = parse_task(&json!({
        "task": "session-title",
        "defaultModel": "auxiliary",
        "defaultEffort": "lowest",
    }))
    .expect("select request names the task");
    assert_eq!(selected.id, "session-title");
    parse_task(&json!({ "id": "", "defaultModel": "primary", "defaultEffort": "inherit" }))
        .expect_err("empty id");
    parse_task(&json!({ "id": "t", "defaultModel": "other", "defaultEffort": "inherit" }))
        .expect_err("bad model word");
    assert_eq!(parse_primary(&json!({})).expect("absent"), None);
    assert_eq!(
        parse_primary(&json!({ "primary": { "provider": "p", "model": "m" } })).expect("route"),
        Some(Route {
            provider: "p".to_owned(),
            model: "m".to_owned(),
        })
    );
}

#[test]
fn parses_preference_rows() {
    let (task, preference) = parse_preference(&json!({
        "task": "session-title",
        "model": "auxiliary",
        "reasoningEffort": "off",
    }))
    .expect("preference");
    assert_eq!(task, "session-title");
    assert_eq!(preference.model, Some(ModelPreference::Auxiliary));
    assert_eq!(preference.reasoning_effort.as_deref(), Some("off"));
    let (_, exact) = parse_preference(&json!({
        "task": "t",
        "model": { "provider": "p", "model": "m" },
    }))
    .expect("exact");
    assert_eq!(
        exact.model,
        Some(ModelPreference::Exact(Route {
            provider: "p".to_owned(),
            model: "m".to_owned(),
        }))
    );
    parse_preference(&json!({ "task": "" })).expect_err("empty task");
    parse_preference(&json!({ "task": "t", "model": "other" })).expect_err("bad model");
    parse_preference(&json!({ "task": "t", "reasoningEffort": "" })).expect_err("empty effort");
}

#[test]
fn the_error_envelope_carries_the_code_name_and_message() {
    let error = crate::core::ModelError {
        code: Some("AUXILIARY_MODEL_UNAVAILABLE"),
        name: "AuxiliaryModelError",
        message: "Select a primary model or set an auxiliary model.".to_owned(),
    };
    let envelope: serde_json::Value =
        serde_json::from_slice(&error_envelope(&error)).expect("envelope");
    assert_eq!(
        envelope["error"]["code"],
        json!("AUXILIARY_MODEL_UNAVAILABLE")
    );
    assert_eq!(envelope["error"]["name"], json!("AuxiliaryModelError"));
    let plain: serde_json::Value =
        serde_json::from_slice(&error_envelope(&crate::core::ModelError::plain("boom")))
            .expect("envelope");
    assert!(plain["error"].get("code").is_none());
}

#[test]
fn parses_task_metadata_and_rejects_bad_notices() {
    let task = parse_task(&json!({
        "id": "session-title",
        "defaultModel": "auxiliary",
        "defaultEffort": "lowest",
        "notice": "sessionLog",
        "label": { "en": "Session titles", "zh": "会话标题" },
    }))
    .expect("task with metadata");
    assert_eq!(task.notice, Some(crate::core::Notice::SessionLog));
    assert_eq!(
        task.label,
        Some(crate::core::LocalizedText::Localized(
            std::collections::BTreeMap::from([
                ("en".to_owned(), "Session titles".to_owned()),
                ("zh".to_owned(), "会话标题".to_owned()),
            ])
        ))
    );
    assert_eq!(
        parse_task(&json!({
            "id": "t",
            "defaultModel": "primary",
            "defaultEffort": "inherit",
            "notice": "history",
            "label": "Title",
        }))
        .expect("plain label")
        .notice,
        Some(crate::core::Notice::History)
    );
    parse_task(&json!({ "id": "t", "defaultModel": "primary", "defaultEffort": "inherit", "notice": "bogus" }))
        .expect_err("unknown notice");
    parse_task(
        &json!({ "id": "t", "defaultModel": "primary", "defaultEffort": "inherit", "label": "" }),
    )
    .expect_err("empty label");
}

#[test]
fn parses_the_preview_catalog_and_previews_automatic() {
    let catalog = parse_catalog(&json!({
        "catalog": {
            "a": ["m1"],
            "b": null,
        }
    }))
    .expect("catalog");
    assert_eq!(catalog["a"], Some(vec!["m1".to_owned()]));
    assert_eq!(catalog["b"], None);
    parse_catalog(&json!({})).expect_err("missing catalog");
    parse_catalog(&json!({ "catalog": { "a": [""] } })).expect_err("empty model id");
    parse_catalog(&json!({ "catalog": { "a": 1 } })).expect_err("bad listing");
    let state_catalog = parse_catalog(&json!({ "catalog": {
        "deepseek-account": null,
        "deepseek-official": ["deepseek-flash"],
    } }))
    .expect("candidates");
    let state = crate::core::AuxiliaryModelCore::new(crate::config::Config::default());
    assert_eq!(
        state.preview_automatic(&state_catalog),
        crate::core::AutomaticPreview::Blocked
    );
    let official = parse_catalog(&json!({ "catalog": {
        "deepseek-official": ["deepseek-flash"],
    } }))
    .expect("official");
    assert_eq!(
        state.preview_automatic(&official),
        crate::core::AutomaticPreview::Route(crate::config::Route {
            provider: "deepseek-official".to_owned(),
            model: "deepseek-flash".to_owned(),
        })
    );
}

/// One activation's emitted event log (the fake vtable payload).
#[derive(Default)]
struct EventLog {
    events: std::sync::Mutex<Vec<String>>,
}

unsafe extern "C" fn recording_emit(
    host: *mut std::os::raw::c_void,
    event: *const u8,
    event_len: usize,
    payload: *const u8,
    payload_len: usize,
) -> i32 {
    // SAFETY: the fake host passes the leaked log; both byte ranges are
    // caller-owned for this call.
    let log = unsafe { &*host.cast::<EventLog>() };
    // SAFETY: the event bytes are readable for event_len by the host contract.
    let name = std::str::from_utf8(unsafe { std::slice::from_raw_parts(event, event_len) })
        .unwrap_or("?")
        .to_owned();
    // SAFETY: the payload bytes are readable for payload_len by the host contract.
    let bytes = unsafe { std::slice::from_raw_parts(payload, payload_len) };
    assert_eq!(
        bytes, b"{}",
        "the change notification carries an empty payload"
    );
    log.events.lock().expect("events lock").push(name);
    dougong_abi::STATUS_OK
}

unsafe extern "C" fn caller_seven(
    _host: *mut std::os::raw::c_void,
    out_buf: *mut u8,
    cap: usize,
    out_len: *mut usize,
) -> i32 {
    let bytes = b"{\"activation\":7}";
    // SAFETY: the host buffer contract; the test caps are ample.
    if unsafe { dougong_abi::write_out(bytes, out_buf, cap, out_len) } {
        dougong_abi::STATUS_OK
    } else {
        dougong_abi::STATUS_CAPACITY
    }
}

#[test]
fn dispatch_lists_descriptors_and_emits_changed_on_declaration_edges() {
    let log = Box::leak(Box::new(EventLog::default()));
    let host = dougong_abi::HostExports {
        host_handle: std::ptr::from_ref(log)
            .cast_mut()
            .cast::<std::os::raw::c_void>(),
        emit: recording_emit,
        caller_activation: caller_seven,
        ..fr_wire::vtable::inert_host_exports()
    };
    let state = super::ShellState {
        link: fr_host_link::HostLink::new(host),
        core: std::sync::Mutex::new(crate::core::AuxiliaryModelCore::new(
            crate::config::Config::default(),
        )),
    };
    let call = |method: u32, payload: &serde_json::Value| {
        let bytes = serde_json::to_vec(payload).expect("payload");
        let reply = super::dispatch(&state, method, &bytes).expect("dispatch");
        serde_json::from_slice::<serde_json::Value>(&reply).expect("reply json")
    };
    let task = json!({
        "id": "session-title",
        "defaultModel": "auxiliary",
        "defaultEffort": "lowest",
        "notice": "sessionLog",
        "label": { "en": "Session titles", "zh": "会话标题" },
    });
    call(super::wire::METHOD_REGISTER_TASK, &task);
    assert_eq!(
        log.events.lock().expect("lock").as_slice(),
        ["auxiliary-model/changed"]
    );
    call(super::wire::METHOD_REGISTER_TASK, &task);
    assert_eq!(
        log.events.lock().expect("lock").len(),
        1,
        "duplicate declaration is not a change"
    );
    let listed = call(super::wire::METHOD_LIST, &json!({}));
    assert_eq!(
        listed["tasks"][0],
        json!({
            "settingsNs": "auxiliary-model-session-title",
            "notice": "sessionLog",
            "id": "session-title",
            "label": { "en": "Session titles", "zh": "会话标题" },
            "defaultModel": "auxiliary",
            "defaultEffort": "lowest",
        })
    );
    let preview = call(
        super::wire::METHOD_PREVIEW_AUTOMATIC,
        &json!({ "catalog": { "deepseek-account": ["deepseek-flash"] } }),
    );
    assert_eq!(
        preview["automatic"],
        json!({ "provider": "deepseek-account", "model": "deepseek-flash" })
    );
    call(super::wire::METHOD_RELEASE_BY_OWNER, &json!({ "owner": 7 }));
    assert_eq!(
        log.events.lock().expect("lock").len(),
        2,
        "release changes the list"
    );
    call(super::wire::METHOD_RELEASE_BY_OWNER, &json!({ "owner": 7 }));
    assert_eq!(
        log.events.lock().expect("lock").len(),
        2,
        "empty release is quiet"
    );
}
