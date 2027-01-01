//! The fr-llm-deepseek shell tests (split from `plugin_shell.rs` for the size ratchet).

use super::{METHOD_BEGIN, METHOD_DESCRIBE, PLUGIN_NAME, RowConfig, ShellState, dispatch};
use dougong_abi::{HostExports, STATUS_CAPACITY, STATUS_OK, write_out};
use std::sync::Mutex;

/// A fake host whose require face routes scripted replies per service
/// (the access resolver's two faces answer differently).
struct AccessHost {
    replies: Mutex<std::collections::HashMap<String, Vec<u8>>>,
}

impl AccessHost {
    fn handle(&self) -> *mut std::os::raw::c_void {
        std::ptr::from_ref(self)
            .cast::<std::ffi::c_void>()
            .cast_mut()
    }
}

/// Builds an access host answering every require for `service` with
/// the given JSON body.
fn access_host(attachments_reply: String, fs_reply: String) -> HostExports {
    let mut replies = std::collections::HashMap::new();
    replies.insert(
        fr_wire::services::attachments::SERVICE_NAME.to_owned(),
        attachments_reply.into_bytes(),
    );
    replies.insert(
        fr_wire::services::fs::SERVICE_NAME.to_owned(),
        fs_reply.into_bytes(),
    );
    let host = Box::leak(Box::new(AccessHost {
        replies: Mutex::new(replies),
    }));
    HostExports {
        host_handle: host.handle(),
        require: routed_require,
        grant: failed_grant,
        emit: failed_emit,
        dispatch: failed_dispatch,
        realm_spawn: fr_wire::vtable::realm_stubs::spawn,
        realm_retire: fr_wire::vtable::realm_stubs::retire,
        realm_require: fr_wire::vtable::realm_stubs::require,
        ..fr_wire::vtable::inert_host_exports()
    }
}

/// The wire-backed attachment read seam (dsh
/// `ctx.get('attachments')`): the request carries the durable reference plus the route target, and the reply rebuilds the shared
/// request-image shape without any provider-side normalization.
#[test]
fn wire_attachment_read_projects_the_route_target() {
    let body = serde_json::json!({
        "variantId": format!("sha256:{}", "ab".repeat(32)),
        "attachment": {
            "attachmentId": format!("sha256:{}", "cd".repeat(32)),
            "mediaType": "image/png",
            "bytes": 8,
            "width": 4,
            "height": 3,
        },
        "data": fr_wire::base64::encode_base64(b"PNG-REQUEST"),
        "mediaType": "image/png",
        "bytes": 8,
        "width": 4,
        "height": 3,
        "hasAlpha": false,
    })
    .to_string();
    let host = access_host(body, "{}".to_owned());
    let read = super::wire_attachment_read(host);
    let reference: fr_wire::ImageAttachmentRef = serde_json::from_value(serde_json::json!({
        "attachmentId": format!("sha256:{}", "cd".repeat(32)),
        "mediaType": "image/png",
        "bytes": 8,
        "width": 4,
        "height": 3,
    }))
    .expect("reference");
    let version = fr_attachment::AttachmentRead::read_image_request(
        read.as_ref(),
        &reference,
        fr_llm::adapter::ImageRequestTarget {
            width: 4,
            height: 3,
            max_image_bytes: 1024,
            image_target_bytes: 1024,
        },
        None,
    )
    .expect("the request projects");
    assert!(version.variant_id.starts_with("sha256:"));
    assert_eq!(version.data, b"PNG-REQUEST");
    assert_eq!(version.media_type, fr_wire::ImageMediaType::Png);
    assert_eq!((version.width, version.height), (4, 3));
}

struct EmitLog {
    events: Mutex<Vec<(String, serde_json::Value)>>,
}

unsafe extern "C" fn recording_emit(
    host: *mut std::ffi::c_void,
    event: *const u8,
    event_len: usize,
    payload: *const u8,
    payload_len: usize,
) -> i32 {
    // SAFETY: the handle is the leaked EmitLog the test owns.
    let log = unsafe { &*host.cast::<EmitLog>() };
    // SAFETY: the host contract keeps both byte ranges readable.
    let event = unsafe { fr_host_link::read_host_slice(event, event_len) };
    // SAFETY: the host contract keeps both byte ranges readable.
    let payload = unsafe { fr_host_link::read_host_slice(payload, payload_len) };
    let event = String::from_utf8_lossy(event).into_owned();
    let payload: serde_json::Value =
        serde_json::from_slice(payload).unwrap_or(serde_json::Value::Null);
    log.events.lock().expect("emit log").push((event, payload));
    STATUS_OK
}

#[test]
fn models_updated_notifier_emits_the_provider_argument() {
    let log: &'static EmitLog = Box::leak(Box::new(EmitLog {
        events: Mutex::new(Vec::new()),
    }));
    let host = HostExports {
        host_handle: std::ptr::from_ref(log)
            .cast::<std::ffi::c_void>()
            .cast_mut(),
        emit: recording_emit,
        ..fr_wire::vtable::inert_host_exports()
    };
    let notify = super::models_updated_notifier(host);
    notify();
    let events = log.events.lock().expect("emit log").clone();
    assert_eq!(events.len(), 1, "one models-updated emit: {events:?}");
    assert_eq!(events[0].0, "llm/models-updated");
    assert_eq!(
        events[0].1,
        serde_json::json!({ "args": ["deepseek-official"] })
    );
}

/// A host whose every require fails (the absent-provider degrade).
fn dead_host() -> HostExports {
    let host = Box::leak(Box::new(AccessHost {
        replies: Mutex::new(std::collections::HashMap::new()),
    }));
    HostExports {
        host_handle: host.handle(),
        require: routed_require,
        grant: failed_grant,
        emit: failed_emit,
        dispatch: failed_dispatch,
        realm_spawn: fr_wire::vtable::realm_stubs::spawn,
        realm_retire: fr_wire::vtable::realm_stubs::retire,
        realm_require: fr_wire::vtable::realm_stubs::require,
        ..fr_wire::vtable::inert_host_exports()
    }
}

/// The require double: routes to the scripted per-service reply with
/// the buffer protocol.
///
/// # Safety
///
/// The fake vtable's own contract — the handle is the leaked
/// `AccessHost` the test set, name buffers are valid for their
/// lengths, and the out buffer is caller-owned per the export-table
/// contract.
unsafe extern "C" fn routed_require(
    host: *mut std::os::raw::c_void,
    service: *const u8,
    service_len: usize,
    _method: u32,
    _in_data: *const u8,
    _in_len: usize,
    out: *mut u8,
    cap: usize,
    out_len: *mut usize,
) -> i32 {
    // SAFETY: the handle is the leaked `AccessHost` the test set.
    let host = unsafe { &*host.cast::<AccessHost>() };
    // SAFETY: the name buffer is valid for `service_len` per the
    // vtable contract.
    let service = unsafe {
        String::from_utf8_lossy(fr_host_link::read_host_slice(service, service_len)).into_owned()
    };
    let reply = host
        .replies
        .lock()
        .expect("lock")
        .get(&service)
        .cloned()
        .unwrap_or_default();
    // SAFETY: caller-owned out-buffer contract.
    if unsafe { write_out(&reply, out, cap, out_len) } {
        STATUS_OK
    } else {
        STATUS_CAPACITY
    }
}

unsafe extern "C" fn failed_grant(
    _host: *mut std::os::raw::c_void,
    _target: *const u8,
    _target_len: usize,
    _granted: *const u8,
    _granted_len: usize,
) -> i32 {
    dougong_abi::STATUS_FAILED
}

unsafe extern "C" fn failed_emit(
    _host: *mut std::ffi::c_void,
    _event: *const u8,
    _event_len: usize,
    _payload: *const u8,
    _payload_len: usize,
) -> i32 {
    dougong_abi::STATUS_FAILED
}

unsafe extern "C" fn failed_dispatch(
    _host: *mut std::ffi::c_void,
    _event: *const u8,
    _event_len: usize,
    _mode: u32,
    _payload: *const u8,
    _payload_len: usize,
    _out_buf: *mut u8,
    _cap: usize,
    _out_len: *mut usize,
) -> i32 {
    dougong_abi::STATUS_FAILED
}

#[test]
fn describe_reports_the_shell_metadata() {
    let state = ShellState::new(None);
    let reply = dispatch(&state, METHOD_DESCRIBE, b"{}").expect("describe");
    let reply: serde_json::Value = serde_json::from_slice(&reply).expect("json");
    assert_eq!(reply["name"], PLUGIN_NAME);
    assert_eq!(reply["injects"], "llm");
    assert_eq!(reply["abiVersion"], dougong_abi::ABI_VERSION);
}

#[test]
fn unknown_methods_fail_with_text() {
    let state = ShellState::new(None);
    assert!(matches!(
        dispatch(&state, 9, b"{}").expect_err("unknown method"),
        super::ShellFailure::Text(ref text) if text.contains("unknown fr-llm-deepseek method 9")
    ));
}

/// The trio reaches the shared hub through this shell's dispatch:
/// an unregistered route replies the `llmError` document (the
/// fr-llm shell judgment).
#[test]
fn begin_without_a_route_replies_the_llm_error_document() {
    let state = ShellState::new(None);
    let begin = br#"{"request":{"provider":"missing","model":"m","messages":[]}}"#;
    let body = match dispatch(&state, METHOD_BEGIN, begin).expect_err("llm failure") {
        super::ShellFailure::Llm(body) => body,
        super::ShellFailure::Text(_) => panic!("expected the llm error document"),
    };
    let parsed: serde_json::Value = serde_json::from_slice(&body).expect("error json");
    assert_eq!(parsed["llmError"]["code"], "NO_ADAPTER");
}

#[test]
fn descriptor_declares_the_injected_service() {
    // Parses the shipped `DESCRIPTOR` constant itself, so any drift (for
    // example a stale embedded version) fails this test.
    let parsed: serde_json::Value = serde_json::from_slice(super::DESCRIPTOR).expect("json");
    assert_eq!(parsed["name"], PLUGIN_NAME);
    assert_eq!(parsed["version"], env!("CARGO_PKG_VERSION"));
    assert_eq!(parsed["provide"], serde_json::json!(["llm-deepseek"]));
    assert_eq!(
        parsed["inject"],
        serde_json::json!(["llm", "attachments", "fs"])
    );
    assert_eq!(parsed["listen"], serde_json::json!({}));
}

/// The access resolver walks attachments + the pure local mapping and
/// answers `None` on each absent arm (the dsh closure's `undefined`
/// pair); a remote world keeps `None` without any require.
#[test]
fn wire_image_access_resolves_through_attachments_and_local_mapping() {
    let reference: fr_wire::ImageAttachmentRef = serde_json::from_value(serde_json::json!({
        "attachmentId": "sha256:abc",
        "mediaType": "image/png",
        "bytes": 128,
        "width": 2,
        "height": 2,
    }))
    .expect("reference");
    let host = super::tests::access_host(
        // The attachments face answers the stored host path.
        serde_json::json!({ "path": "/host/objects/ab/abc.png" }).to_string(),
        "{}".to_owned(),
    );
    let access = super::wire_image_access(host, false);
    let resolved = access(&reference).expect("resolves");
    assert_eq!(resolved.readonly_path, "/host/objects/ab/abc.png");

    // The remote execution world never maps host paths.
    let host = super::tests::access_host(
        serde_json::json!({ "path": "/host/objects/ab/abc.png" }).to_string(),
        "{}".to_owned(),
    );
    let access = super::wire_image_access(host, true);
    assert!(access(&reference).is_none(), "remote world is no-path");

    // The attachments face answering null keeps the no-path arm.
    let host = super::tests::access_host(
        serde_json::json!({ "path": null }).to_string(),
        "{}".to_owned(),
    );
    let access = super::wire_image_access(host, false);
    assert!(access(&reference).is_none(), "null path is the absent arm");

    // A transport failure keeps the no-path arm too (the vtable-free
    // link fails every require).
    let access = super::wire_image_access(super::tests::dead_host(), false);
    assert!(access(&reference).is_none(), "transport failure is absent");
}

/// The 36f resolution chain: the managed store wins over the ambient
/// environment; the absent service falls back to it (spec: 三
/// provider api-key 解析经 store).
#[test]
fn credential_store_resolution_wins_over_the_environment() {
    let mut replies = std::collections::HashMap::new();
    replies.insert(
        fr_wire::services::credentials::SERVICE_NAME.to_owned(),
        serde_json::json!({"value": "sk-store", "source": "file"})
            .to_string()
            .into_bytes(),
    );
    let host = Box::leak(Box::new(AccessHost {
        replies: Mutex::new(replies),
    }));
    let host = HostExports {
        host_handle: host.handle(),
        require: routed_require,
        grant: failed_grant,
        emit: failed_emit,
        dispatch: failed_dispatch,
        realm_spawn: fr_wire::vtable::realm_stubs::spawn,
        realm_retire: fr_wire::vtable::realm_stubs::retire,
        realm_require: fr_wire::vtable::realm_stubs::require,
        ..fr_wire::vtable::inert_host_exports()
    };
    let connection =
        crate::config::resolve_adapter_options(&crate::config::ConfigOptions::default(), None)
            .expect("connection options");

    // The ambient environment carries a different value; the store
    // must win.
    // SAFETY: the harness serializes tests; the variable is restored
    // before the test ends.
    unsafe { std::env::set_var(crate::auth::DEFAULT_API_KEY_ENV, "sk-ambient") };
    let dependencies = super::production_dependencies(host, &RowConfig::default())
        .expect("production dependencies");
    let auth = (dependencies.resolve_auth)(&connection).expect("auth resolves");
    assert_eq!(
        auth.headers[0].1, "sk-store",
        "the managed store outranks the ambient environment"
    );

    // The absent service (every require fails) falls back to the
    // ambient environment.
    let dependencies =
        super::production_dependencies(super::tests::dead_host(), &RowConfig::default())
            .expect("production dependencies");
    let auth = (dependencies.resolve_auth)(&connection).expect("auth resolves");
    assert_eq!(
        auth.headers[0].1, "sk-ambient",
        "the absent service falls back to the ambient environment"
    );
    // SAFETY: same single-threaded test context as the set above.
    unsafe { std::env::remove_var(crate::auth::DEFAULT_API_KEY_ENV) };
}
/// The activation row outranks the ambient environment on both keys.
/// The regression this pins: the shell validated the row and then
/// resolved the connection from the environment alone, so a user's
/// `base-url` never reached the adapter.
#[test]
fn the_row_config_outranks_the_ambient_environment() {
    let row = RowConfig::parse(
        br#"{"base-url":"https://gateway.example/v1","api-key-env":"MY_ROUTE_KEY"}"#,
    )
    .expect("row config");
    // Drive the wiring under test: the dependencies' own connection
    // closure must carry the row's base URL, not the ambient one.
    // SAFETY: the harness serializes tests; the variable is removed
    // before the test ends.
    unsafe { std::env::set_var(crate::config::BASE_URL_ENV, "https://ambient.example/v1") };
    let host = super::tests::dead_host();
    let dependencies = super::production_dependencies(host, &row).expect("dependencies");
    let connection = (dependencies.options)();
    // SAFETY: same single-threaded test context as the set above.
    unsafe { std::env::remove_var(crate::config::BASE_URL_ENV) };
    assert_eq!(
        connection.base_url, "https://gateway.example/v1",
        "the row outranks the ambient base URL"
    );
    // SAFETY: the harness serializes tests; the variable is removed
    // before the test ends.
    unsafe { std::env::set_var("MY_ROUTE_KEY", "sk-row") };
    let auth = (dependencies.resolve_auth)(&connection).expect("auth resolves");
    assert_eq!(
        auth.headers[0].1, "sk-row",
        "the row's api-key-env names the credential"
    );
    // SAFETY: same single-threaded test context as the set above.
    unsafe { std::env::remove_var("MY_ROUTE_KEY") };
}

/// The advisory catalog must answer the route's declared models (the dsh
/// `llm-deepseek-api-key` `discoverModels`): without this wiring the
/// runtime advertises no `DeepSeek` entry, so `models/catalog` and the
/// browser `/model` menu stay empty even though the route serves turns.
#[test]
fn the_production_catalog_answers_the_declared_models() {
    let dependencies =
        super::production_dependencies(super::tests::dead_host(), &RowConfig::default())
            .expect("dependencies");
    let discover = dependencies
        .discover_models
        .as_ref()
        .expect("the production catalog is wired");
    let models = discover(super::PROVIDER_KEY);
    assert_eq!(models.len(), crate::models::default_models().len());
    assert_eq!(models[0].provider, super::PROVIDER_KEY);
    assert_eq!(models[0].id, "deepseek-flash");
    assert_eq!(models[0].name, "DeepSeek-V4.1-Flash");
    assert!(
        models.iter().any(|model| model.id == "deepseek-v4-pro"),
        "the second default catalog entry rides too: {models:?}"
    );
}

#[test]
fn an_absent_row_key_keeps_the_environment_defaults() {
    let row = RowConfig::parse(b"{}").expect("empty row");
    assert_eq!(row, RowConfig::default());
    assert_eq!(row.api_key_env, crate::auth::DEFAULT_API_KEY_ENV);
    assert_eq!(row.base_url, None);
    assert!(
        RowConfig::parse(br#"{"base-url":7}"#).is_err(),
        "a non-string base URL refuses"
    );
    assert!(
        RowConfig::parse(br#"{"api-key-env":""}"#).is_err(),
        "an empty credential name refuses"
    );
}
