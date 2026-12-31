use super::{
    AGENT_PRESET_KEY, METHOD_COMPOSITIONS, METHOD_MOUNT, METHOD_READ_DOCUMENT, METHOD_RESOLVE,
    METHOD_ROSTER, METHOD_SELECT, PLUGIN_NAME, PROVIDED_SERVICES, ShellState, TURN_BOUNDARY_KEY,
    descriptor_json, dispatch,
};
use serde_json::{Value, json};
use std::sync::Mutex;

pub(super) fn bare_state() -> ShellState {
    ShellState::new(None).expect("the empty registry loads")
}

/// A state whose registry carries the given definitions (the loader
/// output shape, bypassing the document read).
fn state_with(definitions: Vec<crate::registry::PresetDefinition>, default_id: &str) -> ShellState {
    let state = bare_state();
    {
        let mut registry = state.registry();
        registry.set_for_test(definitions, default_id.to_owned());
    }
    state
}

/// A scripted host: the projection reads answer from a table, the
/// append and the emit land in logs (the write-chain doubles).
struct ScriptedHost {
    states: Mutex<std::collections::BTreeMap<String, Value>>,
    headers: Mutex<std::collections::BTreeMap<String, Value>>,
    appends: Mutex<Vec<(String, String, Value)>>,
    emits: Mutex<Vec<(String, Value)>>,
    plan_message: Mutex<Option<Value>>,
    plan_calls: Mutex<Vec<Value>>,
    reminder_message: Mutex<Option<Value>>,
}

/// The require vtable half (the projection read and the append log;
/// the pure dispatch lives in [`scripted_reply`]).
unsafe extern "C" fn scripted_require(
    _handle: *mut std::ffi::c_void,
    service: *const u8,
    service_len: usize,
    _method: u32,
    payload: *const u8,
    payload_len: usize,
    out: *mut u8,
    cap: usize,
    out_len: *mut usize,
) -> i32 {
    // SAFETY: the host contract delivers `service`/`payload` valid for
    // their lengths for this call (the export-table contract; the
    // empty-payload arm never dereferences).
    let service =
        std::str::from_utf8(unsafe { fr_host_link::read_host_slice(service, service_len) })
            .unwrap_or_default();
    let payload: Value = if payload_len == 0 {
        Value::Null
    } else {
        // SAFETY: the payload pointer is valid for `payload_len` bytes
        // when the length is nonzero (the host contract above).
        serde_json::from_slice(unsafe { fr_host_link::read_host_slice(payload, payload_len) })
            .unwrap_or(Value::Null)
    };
    let reply = scripted_reply(service, &payload);
    let body = serde_json::to_vec(&reply).unwrap_or_default();
    let len = body.len().min(cap);
    // SAFETY: `out`/`out_len` are the caller-owned buffer slots the
    // host guarantees for this call (the export-table contract).
    unsafe {
        std::ptr::copy_nonoverlapping(body.as_ptr(), out, len);
        *out_len = len;
    }
    dougong_abi::STATUS_OK
}

/// The emit vtable half (the bus notification log).
unsafe extern "C" fn scripted_emit(
    _handle: *mut std::ffi::c_void,
    event: *const u8,
    event_len: usize,
    payload: *const u8,
    payload_len: usize,
) -> i32 {
    // SAFETY: the host contract delivers `event`/`payload` valid for
    // their lengths for this call (the emit seam contract).
    let event = std::str::from_utf8(unsafe { fr_host_link::read_host_slice(event, event_len) })
        .unwrap_or_default()
        .to_owned();
    let payload: Value = if payload_len == 0 {
        Value::Null
    } else {
        // SAFETY: the payload pointer is valid for `payload_len` bytes
        // when the length is nonzero (the emit seam contract).
        serde_json::from_slice(unsafe { fr_host_link::read_host_slice(payload, payload_len) })
            .unwrap_or(Value::Null)
    };
    if let Some(host) = scripted_current() {
        host.emits.lock().expect("emits").push((event, payload));
    }
    0
}

impl ScriptedHost {
    unsafe fn build_exports() -> dougong_abi::HostExports {
        dougong_abi::HostExports {
            host_handle: std::ptr::null_mut(),
            require: scripted_require,
            grant: fr_wire::vtable::inert_host_exports().grant,
            emit: scripted_emit,
            dispatch: fr_wire::vtable::inert_host_exports().dispatch,
            realm_spawn: fr_wire::vtable::realm_stubs::spawn,
            realm_retire: fr_wire::vtable::realm_stubs::retire,
            realm_require: fr_wire::vtable::realm_stubs::require,
            ..fr_wire::vtable::inert_host_exports()
        }
    }

    /// Leaks one scripted host and hands out its exports (the test
    /// registry; the process outlives the test).
    fn leak() -> (&'static Self, dougong_abi::HostExports) {
        let host = Box::leak(Box::new(Self::fresh()));
        Self::install(host);
        // SAFETY: the vtable pointers are the plain test functions
        // above (no host state is dereferenced through them).
        let exports = unsafe { Self::build_exports() };
        (host, exports)
    }

    fn fresh() -> Self {
        Self {
            states: Mutex::new(std::collections::BTreeMap::new()),
            headers: Mutex::new(std::collections::BTreeMap::new()),
            appends: Mutex::new(Vec::new()),
            emits: Mutex::new(Vec::new()),
            plan_message: Mutex::new(None),
            plan_calls: Mutex::new(Vec::new()),
            reminder_message: Mutex::new(None),
        }
    }

    fn install(host: &'static Self) {
        // The lock-free pointer swap (the callbacks read it with no
        // lock; a test holding the serial guard owns the slot for its
        // whole body, so no concurrent install can race).
        scripted_pointer().store(
            std::ptr::from_ref(host).cast_mut(),
            std::sync::atomic::Ordering::Release,
        );
    }
}

/// The scripted reply for one require call (the projection state read
/// and the session append log; the pure half of the require vtable).
fn scripted_reply(service: &str, payload: &Value) -> Value {
    if service == "session-projections" {
        // The state-of payload keys the session by `id` (the
        // session-projections serve_state_of contract; the
        // `sessionId` spelling was the W3-b field drift this slice
        // fixed — the double reads the same contract).
        let session = payload
            .get("id")
            .and_then(Value::as_str)
            .unwrap_or_default();
        let key = payload
            .get("key")
            .and_then(Value::as_str)
            .unwrap_or_default();
        let Some(host) = scripted_current() else {
            return json!({ "state": Value::Null });
        };
        let state = {
            let states = host.states.lock().expect("states");
            states
                .get(session)
                .and_then(|rows| rows.get(key))
                .cloned()
                .unwrap_or(Value::Null)
        };
        json!({ "state": state })
    } else if service == "session-persistence" {
        if let Some(host) = scripted_current() {
            let session = payload
                .get("id")
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_owned();
            let event_type = payload
                .get("type")
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_owned();
            let data = payload.get("data").cloned().unwrap_or(Value::Null);
            if event_type.is_empty() {
                // A session read (method-less table: the header fallback
                // the driver mount's projection read falls back to). The
                // reply carries the live session header.
                let header = host
                    .headers
                    .lock()
                    .expect("headers")
                    .get(&session)
                    .cloned()
                    .unwrap_or(Value::Null);
                return json!({ "header": header });
            }
            host.appends
                .lock()
                .expect("appends")
                .push((session, event_type, data));
        }
        json!({})
    } else if service == "plan-mode" {
        let message = scripted_current().and_then(|host| {
            host.plan_calls
                .lock()
                .expect("plan calls")
                .push(payload.clone());
            host.plan_message.lock().expect("plan message").take()
        });
        json!({ "message": message })
    } else if service == "builtin-tools" {
        let message = scripted_current().and_then(|host| {
            host.reminder_message
                .lock()
                .expect("reminder message")
                .take()
        });
        json!({ "message": message })
    } else {
        json!({})
    }
}

/// The installed host pointer slot (lock-free: see
/// [`scripted_current`]).
fn scripted_pointer() -> &'static std::sync::atomic::AtomicPtr<ScriptedHost> {
    static SCRIPTED_CURRENT: std::sync::atomic::AtomicPtr<ScriptedHost> =
        std::sync::atomic::AtomicPtr::new(std::ptr::null_mut());
    &SCRIPTED_CURRENT
}

/// The installed host pointer (lock-free: the serial guard owns the
/// slot for a test's whole body, and the callbacks read it without
/// any lock — locking here would re-enter the guard and deadlock).
fn scripted_current() -> Option<&'static ScriptedHost> {
    let pointer = scripted_pointer().load(std::sync::atomic::Ordering::Acquire);
    if pointer.is_null() {
        None
    } else {
        // SAFETY: the pointer came from `Box::leak` (valid for the
        // process lifetime); the aliasing is read-only.
        Some(unsafe { &*pointer })
    }
}

/// The serial guard every scripted-host test holds for its whole
/// body (the test-statics judgment: one shared static host per
/// binary; parallel tests would cross-contaminate the logs and the
/// projection tables). The guard serializes the tests; the callbacks
/// never take it.
fn take_serial() -> std::sync::MutexGuard<'static, ()> {
    static SERIAL: std::sync::OnceLock<Mutex<()>> = std::sync::OnceLock::new();
    SERIAL
        .get_or_init(|| Mutex::new(()))
        .lock()
        .expect("serial")
}

fn definition(id: &str, order: f64) -> crate::registry::PresetDefinition {
    crate::registry::PresetDefinition {
        id: id.to_owned(),
        name: Some(id.to_owned()),
        description: None,
        order: Some(order),
        plugins: json!([
            {"id": "tool-a", "name": "fr-tools", "config": {"read": true}},
        ]),
        broken: None,
    }
}

#[test]
fn descriptor_declares_the_w3b_row_shape() {
    let value: serde_json::Value =
        serde_json::from_str(&descriptor_json()).expect("descriptor is JSON");
    assert_eq!(value["name"], PLUGIN_NAME);
    assert_eq!(value["provide"], serde_json::json!(PROVIDED_SERVICES));
    assert_eq!(
        value["inject"],
        serde_json::json!([
            "session-persistence",
            "session-projections",
            "tools",
            "builtin-tools",
            "plan-mode"
        ])
    );
}

#[test]
fn pre_step_bridges_the_plan_mode_boundary_flush_and_narration() {
    let _serial = take_serial();
    let (host, exports) = ScriptedHost::leak();
    let narration = json!({
        "role": "user",
        "id": "narration-1",
        "content": [{"type": "text", "text": "The user switched this session to plan mode."}],
        "source": {"kind": "plan-mode", "form": "notice", "summary": "plan mode"},
    });
    host.plan_message
        .lock()
        .expect("plan message")
        .replace(narration.clone());
    let mut state = bare_state();
    state.host = Some(exports);
    let payload = br#"{"sessionId":"session-x","messages":[{"role":"user","id":"m1","content":[{"type":"text","text":"hi"}]}],"turn":1,"step":1}"#;
    let mut out = vec![0_u8; 4096];
    let mut len = 0_usize;
    // SAFETY: `out`/`len` follow the export-table buffer contract and
    // the state pointer is live for the call.
    let status = unsafe {
        super::on_event(
            std::ptr::from_mut(&mut state).cast::<std::ffi::c_void>(),
            super::EV_PRE_STEP,
            0,
            payload.as_ptr(),
            payload.len(),
            1,
            out.as_mut_ptr(),
            out.len(),
            &raw mut len,
        )
    };
    assert_eq!(status, dougong_abi::STATUS_DEFERRED);
    let chain = br#"{"kind":"enter","messages":[{"role":"user","id":"m1","content":[{"type":"text","text":"hi"}]}]}"#;
    // SAFETY: same export-table buffer/state contract as the call above.
    let status = unsafe {
        super::on_next(
            std::ptr::from_mut(&mut state).cast::<std::ffi::c_void>(),
            super::EV_PRE_STEP,
            dougong_abi::STATUS_OK,
            chain.as_ptr(),
            chain.len(),
            out.as_mut_ptr(),
            out.len(),
            &raw mut len,
        )
    };
    assert_eq!(status, super::STATUS_OK);
    let parsed: Value = serde_json::from_slice(&out[..len]).expect("settled decision is JSON");
    assert_eq!(parsed["kind"], "enter");
    assert_eq!(parsed["messages"][0]["id"], "m1");
    assert_eq!(parsed["messages"][1], narration);
    let calls = host.plan_calls.lock().expect("plan calls");
    assert_eq!(calls.len(), 1);
    assert_eq!(calls[0], json!({ "agent": "session-x" }));

    // A rejected downstream decision takes no narration and does not
    // flush the pending boundary again.
    drop(calls);
    host.plan_message
        .lock()
        .expect("plan message")
        .replace(narration);
    let mut out = vec![0_u8; 4096];
    let mut len = 0_usize;
    // SAFETY: same export-table buffer/state contract as above.
    let status = unsafe {
        super::on_event(
            std::ptr::from_mut(&mut state).cast::<std::ffi::c_void>(),
            super::EV_PRE_STEP,
            0,
            payload.as_ptr(),
            payload.len(),
            1,
            out.as_mut_ptr(),
            out.len(),
            &raw mut len,
        )
    };
    assert_eq!(status, dougong_abi::STATUS_DEFERRED);
    let rejected = br#"{"kind":"reject"}"#;
    // SAFETY: same export-table buffer/state contract as above.
    let status = unsafe {
        super::on_next(
            std::ptr::from_mut(&mut state).cast::<std::ffi::c_void>(),
            super::EV_PRE_STEP,
            dougong_abi::STATUS_OK,
            rejected.as_ptr(),
            rejected.len(),
            out.as_mut_ptr(),
            out.len(),
            &raw mut len,
        )
    };
    assert_eq!(status, super::STATUS_OK);
    assert_eq!(&out[..len], rejected);
    assert_eq!(
        host.plan_calls.lock().expect("plan calls").len(),
        1,
        "a reject leaves the plan-mode boundary untouched"
    );
}

#[test]
fn malformed_pre_step_payload_keeps_its_error_detail() {
    let _serial = take_serial();
    let mut state = bare_state();
    let malformed = br#"{"messages":[]}"#;
    let mut out = vec![0_u8; 512];
    let mut len = 0_usize;
    // SAFETY: `out`/`len` follow the export-table buffer contract and
    // the state pointer is live for the call.
    let status = unsafe {
        super::on_event(
            std::ptr::from_mut(&mut state).cast::<std::ffi::c_void>(),
            super::EV_PRE_STEP,
            0,
            malformed.as_ptr(),
            malformed.len(),
            1,
            out.as_mut_ptr(),
            out.len(),
            &raw mut len,
        )
    };
    assert_eq!(status, super::STATUS_FAILED);
    let parsed: Value = serde_json::from_slice(&out[..len]).expect("error body is JSON");
    assert!(
        parsed["error"]
            .as_str()
            .is_some_and(|text| text.contains("sessionId")),
        "{parsed}"
    );
}

#[test]
fn the_roster_lists_the_definitions_with_the_default_marked() {
    let state = state_with(
        vec![definition("ptc", 2.0), definition("standard", 1.0)],
        "standard",
    );
    let reply = dispatch(&state, METHOD_ROSTER, b"").expect("roster");
    let parsed: Value = serde_json::from_slice(&reply).expect("json");
    let rows = parsed["presets"].as_array().expect("array");
    assert_eq!(rows.len(), 2);
    assert_eq!(rows[0]["id"], "ptc");
    assert_eq!(rows[0]["isDefault"], false);
    assert_eq!(rows[1]["id"], "standard");
    assert_eq!(rows[1]["isDefault"], true);
}

/// The 2026-11-30 user-reported blank-mode defect: the registry MUST
/// load the same home the host resolves, so an ordinary `fr tui` (no
/// `FR_HOME`, sessions under `~/.fly-rafter`) still finds the five
/// declared presets. The pre-fix `ShellState::new` read raw `FR_HOME`
/// only and fell to `Registry::empty()` when it was unset, so every
/// session ran plain native (`available: []`, "Unknown agent preset").
///
/// This drives `ShellState::new` itself (NOT `Registry::load`, which
/// always loads the builtin layers regardless of the env branch) with
/// `FR_HOME` removed, proving the activation resolves through the OS
/// home the same way the host does.
#[test]
fn shell_state_new_resolves_the_registry_without_fr_home() {
    let _serial = take_serial();
    let saved_home = fr_config::process::var("FR_HOME").ok();
    let saved_profile = fr_config::process::var("FR_PROFILE").ok();
    // SAFETY: the serial lock makes this the only env-mutating test
    // running; values are restored before the lock drops.
    unsafe {
        std::env::remove_var("FR_HOME");
        std::env::remove_var("FR_PROFILE");
    }
    let state = ShellState::new(None).expect("activation resolves a registry");
    if let Some(home) = saved_home {
        // SAFETY: the serial lock makes this the only env-mutating test
        // running; restoring the prior value keeps the environment for
        // the rest of the suite.
        unsafe { std::env::set_var("FR_HOME", home) };
    }
    if let Some(profile) = saved_profile {
        // SAFETY: same serial-lock guarantee as the restore above.
        unsafe { std::env::set_var("FR_PROFILE", profile) };
    }
    let reply = dispatch(&state, METHOD_ROSTER, b"").expect("roster");
    let parsed: Value = serde_json::from_slice(&reply).expect("json");
    let ids: Vec<String> = parsed["presets"]
        .as_array()
        .expect("presets array")
        .iter()
        .filter_map(|row| row.get("id").and_then(Value::as_str).map(str::to_owned))
        .collect();
    for wanted in ["standard", "chat", "ptc", "minimal", "cordis"] {
        assert!(
            ids.iter().any(|id| id == wanted),
            "an FR_HOME-less activation still carries the {wanted} preset: {ids:?}"
        );
    }
}

/// The home-resolution regression: an unset/blank `FR_HOME` MUST fold to
/// the OS-home `~/.fly-rafter` (the host's own `fr_config::resolve_home`
/// chain), not to "no registry". A set, non-blank `FR_HOME` is used as
/// written.
#[test]
fn the_home_resolution_folds_unset_fr_home_to_the_os_home() {
    let os_home = std::env::home_dir().expect("the OS home resolves in tests");
    let expected = os_home.join(fr_config::FR_HOME_DIR_NAME);
    // The fix resolves through `fr_config::resolve_home`, which folds a
    // blank/unset FR_HOME to the OS home; the unit under test is that
    // exact function so the chain cannot drift from the host.
    assert_eq!(
        fr_config::resolve_home_from(None, None).expect("resolves"),
        fr_config::resolve_home_from(None, Some("   ")).expect("resolves"),
        "a blank FR_HOME equals unset"
    );
    assert_eq!(
        fr_config::resolve_home_from(None, None).expect("resolves"),
        expected,
        "unset FR_HOME resolves to the OS-home .fly-rafter, the same home the host loads"
    );
}

#[test]
fn the_compositions_face_projects_one_group_per_definition() {
    let state = state_with(
        vec![definition("ptc", 2.0), definition("standard", 1.0)],
        "standard",
    );
    let reply = dispatch(&state, METHOD_COMPOSITIONS, b"").expect("compositions");
    let parsed: Value = serde_json::from_slice(&reply).expect("json");
    let groups = parsed["agentPresets"].as_array().expect("groups");
    assert_eq!(groups.len(), 2);
    assert_eq!(groups[0]["id"], "ptc");
    assert_eq!(groups[0]["isDefault"], false);
    assert_eq!(groups[1]["id"], "standard");
    assert_eq!(groups[1]["isDefault"], true);
    // The helper definition's single tool row flattens to one row.
    assert_eq!(
        groups[1]["rows"],
        json!([{ "entryId": "tool-a", "moduleName": "fr-tools", "enabled": true }])
    );
}

#[test]
fn read_document_renders_the_plugins_yaml() {
    let state = state_with(vec![definition("standard", 1.0)], "standard");
    let reply = dispatch(
        &state,
        METHOD_READ_DOCUMENT,
        br#"{"agentPreset":"standard"}"#,
    )
    .expect("document");
    let parsed: Value = serde_json::from_slice(&reply).expect("json");
    assert_eq!(parsed["agentPreset"], "standard");
    let content = parsed["content"].as_str().expect("content");
    assert!(content.contains("id: tool-a"), "{content}");
    assert!(content.contains("name: fr-tools"), "{content}");
    assert!(content.contains("config:"), "{content}");
}

#[test]
fn an_unknown_preset_refuses_with_the_verbatim_not_found() {
    let state = state_with(vec![definition("standard", 1.0)], "standard");
    let error = dispatch(
        &state,
        METHOD_READ_DOCUMENT,
        br#"{"agentPreset":"no-such"}"#,
    )
    .expect_err("unknown");
    let parsed: Value = serde_json::from_str(&error).expect("error json");
    assert_eq!(parsed["error"]["code"], "agent-preset/not-found");
    assert_eq!(parsed["error"]["message"], "Unknown agent preset: no-such");
    assert_eq!(parsed["error"]["details"]["available"], json!(["standard"]));
}

/// The resolve face answers the requested id, and an absent payload
/// resolves the registry default (the dsh `resolve(id?)`): the create
/// arms read the same identity the roster stamps as `isDefault`.
#[test]
fn resolve_answers_the_requested_id_and_falls_back_to_the_default() {
    let state = state_with(
        vec![definition("ptc", 2.0), definition("standard", 1.0)],
        "standard",
    );
    let named =
        dispatch(&state, METHOD_RESOLVE, br#"{"agentPreset":"ptc"}"#).expect("named resolve");
    let parsed: Value = serde_json::from_slice(&named).expect("json");
    assert_eq!(parsed["agentPreset"], "ptc");
    assert!(parsed.get("broken").is_none());
    // An empty payload and an empty body are the same default arm.
    for payload in [&b""[..], br"{}", br#"{"agentPreset":""}"#] {
        let reply = dispatch(&state, METHOD_RESOLVE, payload).expect("default resolve");
        let parsed: Value = serde_json::from_slice(&reply).expect("json");
        assert_eq!(parsed["agentPreset"], "standard", "payload {payload:?}");
    }
}

/// A resolve naming an unknown id refuses the registry's not-found
/// document verbatim (the same refusal `readDocument` rides).
#[test]
fn resolve_refuses_an_unknown_id_verbatim() {
    let state = state_with(vec![definition("standard", 1.0)], "standard");
    let error =
        dispatch(&state, METHOD_RESOLVE, br#"{"agentPreset":"no-such"}"#).expect_err("unknown");
    let parsed: Value = serde_json::from_str(&error).expect("error json");
    assert_eq!(parsed["error"]["code"], "agent-preset/not-found");
    assert_eq!(parsed["error"]["message"], "Unknown agent preset: no-such");
    assert_eq!(parsed["error"]["details"]["available"], json!(["standard"]));
}

/// A broken declaration still resolves, carrying the diagnostic (the
/// dsh `resolve` returns `{id, broken}` — the caller decides whether
/// a broken identity is startable).
#[test]
fn resolve_reports_a_broken_declaration_beside_its_id() {
    let mut broken = definition("cordis", 4.0);
    broken.broken = Some("Duplicate agent preset: cordis".to_owned());
    let state = state_with(vec![broken], "cordis");
    let reply = dispatch(&state, METHOD_RESOLVE, b"").expect("resolve");
    let parsed: Value = serde_json::from_slice(&reply).expect("json");
    assert_eq!(parsed["agentPreset"], "cordis");
    assert_eq!(parsed["broken"], "Duplicate agent preset: cordis");
}

#[test]
fn a_blank_session_selects_appends_and_emits() {
    let _serial = take_serial();
    let (host, exports) = ScriptedHost::leak();
    host.states.lock().expect("states").insert(
        "session-x".to_owned(),
        json!({
            TURN_BOUNDARY_KEY: {"openTurnStartSeq": null, "lastTurn": 0},
            AGENT_PRESET_KEY: Value::Null,
        }),
    );
    let state = state_with(
        vec![definition("ptc", 2.0), definition("standard", 1.0)],
        "standard",
    );
    let mut state = state;
    state.host = Some(exports);
    let reply = dispatch(
        &state,
        METHOD_SELECT,
        br#"{"agentId":"session-x","agentPreset":"ptc"}"#,
    )
    .expect("select");
    let parsed: Value = serde_json::from_slice(&reply).expect("json");
    assert_eq!(parsed["agentPreset"], "ptc");
    let appends = host.appends.lock().expect("appends");
    assert_eq!(appends.len(), 1);
    assert_eq!(appends[0].0, "session-x");
    assert_eq!(appends[0].1, "agent-preset/selected");
    assert_eq!(appends[0].2, json!({"agentPreset": "ptc"}));
    let emits = host.emits.lock().expect("emits");
    assert_eq!(emits.len(), 1);
    assert_eq!(emits[0].0, "agent-preset/selected");
    assert_eq!(
        emits[0].1,
        json!({"sessionId": "session-x", "agentPreset": "ptc"})
    );
}

#[test]
fn a_started_session_locks_the_selection() {
    let _serial = take_serial();
    let (host, exports) = ScriptedHost::leak();
    host.states.lock().expect("states").insert(
        "session-x".to_owned(),
        json!({
            TURN_BOUNDARY_KEY: {"openTurnStartSeq": 4, "lastTurn": 0},
        }),
    );
    let state = state_with(vec![definition("ptc", 2.0)], "standard");
    let mut state = state;
    state.host = Some(exports);
    let error = dispatch(
        &state,
        METHOD_SELECT,
        br#"{"agentId":"session-x","agentPreset":"ptc"}"#,
    )
    .expect_err("locked");
    let parsed: Value = serde_json::from_str(&error).expect("error json");
    assert_eq!(parsed["error"]["code"], "agent-preset/locked");
    assert_eq!(
        parsed["error"]["message"],
        "This session has already started"
    );
    assert_eq!(
        parsed["error"]["details"],
        json!({"sessionId": "session-x", "agentPreset": "ptc"})
    );
    assert!(host.appends.lock().expect("appends").is_empty());
}

#[test]
fn a_matching_selection_is_idempotent() {
    let _serial = take_serial();
    let (host, exports) = ScriptedHost::leak();
    host.states.lock().expect("states").insert(
        "session-x".to_owned(),
        json!({
            TURN_BOUNDARY_KEY: {"openTurnStartSeq": null, "lastTurn": 0},
            AGENT_PRESET_KEY: "ptc",
        }),
    );
    let state = state_with(vec![definition("ptc", 2.0)], "standard");
    let mut state = state;
    state.host = Some(exports);
    let reply = dispatch(
        &state,
        METHOD_SELECT,
        br#"{"agentId":"session-x","agentPreset":"ptc"}"#,
    )
    .expect("select");
    let parsed: Value = serde_json::from_slice(&reply).expect("json");
    assert_eq!(parsed["agentPreset"], "ptc");
    assert!(
        host.appends.lock().expect("appends").is_empty(),
        "no re-append"
    );
    assert!(host.emits.lock().expect("emits").is_empty(), "no re-emit");
}

#[test]
fn the_real_loader_exports_carry_the_row_shape() {
    // The W0 shape checks stay (the export table is unchanged; only
    // the state, the dispatch, and the two listeners grew).
    let value: serde_json::Value =
        serde_json::from_str(&descriptor_json()).expect("descriptor is JSON");
    assert_eq!(
        value["listen"],
        serde_json::json!({
            "session/disposed": super::EV_SESSION_DISPOSED,
            "agent/pre-step": super::EV_PRE_STEP,
            "agent/status": super::EV_STATUS,
        })
    );
}

#[test]
fn describe_reports_the_first_provided_service() {
    let reply = dispatch(&bare_state(), 0, b"").expect("describe succeeds");
    let value: serde_json::Value = serde_json::from_slice(&reply).expect("describe is JSON");
    assert_eq!(value["name"], PLUGIN_NAME);
    assert_eq!(value["service"], PROVIDED_SERVICES[0]);
}

#[test]
fn unknown_methods_fail_loud() {
    let error = dispatch(&bare_state(), 99, b"").expect_err("unknown method fails");
    assert!(error.contains("unknown"), "{error}");
}

#[test]
fn mount_without_a_host_answers_mounted_false() {
    let state = bare_state();
    let reply =
        dispatch(&state, METHOD_MOUNT, br#"{"sessionId":"session-x"}"#).expect("mount degrades");
    let parsed: Value = serde_json::from_slice(&reply).expect("json");
    assert_eq!(parsed["mounted"], false);
}

#[test]
fn mount_requires_the_session_id() {
    let state = bare_state();
    let error = dispatch(&state, METHOD_MOUNT, br"{}").expect_err("no session");
    assert!(error.contains("requires sessionId"), "{error}");
}

/// A mount over the scripted host with a selected preset: the
/// projection read answers the id and the executor faces ride the
/// same require seam (the tools restrict/presentAs and the
/// builtin caps writes land in the require log).
#[test]
fn mount_applies_the_selected_presets_plan() {
    use crate::plugin_shell::METHOD_MOUNT;
    let _serial = take_serial();
    let (host, exports) = ScriptedHost::leak();
    host.states.lock().expect("states").insert(
        "session-x".to_owned(),
        json!({ crate::plugin_shell::AGENT_PRESET_KEY: "minimal" }),
    );
    let state = state_with(
        vec![definition("minimal", 1.0), definition("standard", 2.0)],
        "standard",
    );
    // The test definition's plugins list carries one fr-tools row;
    // extend it to the minimal shape the executor maps (a tool-fs
    // row with the four gates).
    state.registry().definition_plugins_for_test(
        0,
        json!([
            {"id": "tool-fs", "name": "fr-tools", "config": {
                "read": false, "readImage": true, "write": false, "edit": false}},
        ]),
    );
    // The scripted host's require log: the executor's three faces
    // (restrict + caps) plus the projection read ride it.
    let mut state = state;
    state.host = Some(exports);
    let reply = dispatch(&state, METHOD_MOUNT, br#"{"sessionId":"session-x"}"#).expect("mount");
    let parsed: Value = serde_json::from_slice(&reply).expect("json");
    assert_eq!(parsed["mounted"], true);
    assert_eq!(parsed["agentPreset"], "minimal");
    // The scripted host records no separate require log (the
    // scripted_require answers everything OK); the assertion face is
    // the mounted answer plus the projection read resolving. The
    // executor's own tests pin the plan compilation; the wire
    // round-trips pin the faces (fr-tools restrict/presentAs).
}

/// The explicit `agentPreset` mount form: mounts the named definition even
/// without a recorded selection and refuses unknown ids with the structured
/// registry failure.
#[test]
fn explicit_mount_applies_the_named_preset_and_refuses_unknown_ids() {
    use crate::plugin_shell::METHOD_MOUNT;
    let _serial = take_serial();
    let (_host, exports) = ScriptedHost::leak();
    let state = state_with(
        vec![definition("minimal", 1.0), definition("standard", 2.0)],
        "standard",
    );
    state.registry().definition_plugins_for_test(
        0,
        json!([
            {"id": "tool-fs", "name": "fr-tools", "config": {
                "read": false, "readImage": true, "write": false, "edit": false}},
        ]),
    );
    let mut state = state;
    state.host = Some(exports);
    let reply = dispatch(
        &state,
        METHOD_MOUNT,
        br#"{"sessionId":"session-x","agentPreset":"minimal"}"#,
    )
    .expect("explicit mount");
    let parsed: Value = serde_json::from_slice(&reply).expect("json");
    assert_eq!(parsed["mounted"], true);
    assert_eq!(parsed["agentPreset"], "minimal");
    let error = dispatch(
        &state,
        METHOD_MOUNT,
        br#"{"sessionId":"session-x","agentPreset":"ghost"}"#,
    )
    .expect_err("unknown preset");
    assert!(error.contains("Unknown agent preset: ghost"), "{error}");
    assert!(error.contains("agent-preset/not-found"), "{error}");
}

/// A freshly-created live session has no projection cell yet (its log
/// is not materialized), so the mount's projection read misses; the
/// header fallback recovers the create-carried preset. Without it the
/// session would mount nothing and run plain native while its header
/// claims the preset — the exact 2026-11-29 9i defect.
#[test]
fn mount_falls_back_to_the_session_header_preset() {
    use crate::plugin_shell::METHOD_MOUNT;
    let _serial = take_serial();
    let (host, exports) = ScriptedHost::leak();
    // No projection state (the unmaterialized live session); the header
    // carries the create-time preset.
    host.headers
        .lock()
        .expect("headers")
        .insert("session-x".to_owned(), json!({ "agentPreset": "minimal" }));
    let state = state_with(
        vec![definition("minimal", 1.0), definition("standard", 2.0)],
        "standard",
    );
    state.registry().definition_plugins_for_test(
        0,
        json!([
            {"id": "tool-fs", "name": "fr-tools", "config": {
                "read": false, "readImage": true, "write": false, "edit": false}},
        ]),
    );
    let mut state = state;
    state.host = Some(exports);
    let reply = dispatch(&state, METHOD_MOUNT, br#"{"sessionId":"session-x"}"#).expect("mount");
    let parsed: Value = serde_json::from_slice(&reply).expect("json");
    assert_eq!(parsed["mounted"], true);
    assert_eq!(parsed["agentPreset"], "minimal");
}

/// Drives one deferred pre-step through `on_event` + `on_next` and
/// returns the settled reply bytes.
fn deferred_pre_step(state: &mut ShellState, payload: &[u8], chain: &[u8]) -> Vec<u8> {
    let mut out = vec![0_u8; 4096];
    let mut len = 0_usize;
    // SAFETY: `out`/`len` follow the export-table buffer contract and the
    // state pointer is live for the call.
    let status = unsafe {
        super::on_event(
            std::ptr::from_mut(state).cast::<std::ffi::c_void>(),
            super::EV_PRE_STEP,
            0,
            payload.as_ptr(),
            payload.len(),
            1,
            out.as_mut_ptr(),
            out.len(),
            &raw mut len,
        )
    };
    assert_eq!(status, dougong_abi::STATUS_DEFERRED);
    // SAFETY: same export-table buffer/state contract as the call above.
    let status = unsafe {
        super::on_next(
            std::ptr::from_mut(state).cast::<std::ffi::c_void>(),
            super::EV_PRE_STEP,
            dougong_abi::STATUS_OK,
            chain.as_ptr(),
            chain.len(),
            out.as_mut_ptr(),
            out.len(),
            &raw mut len,
        )
    };
    assert_eq!(status, super::STATUS_OK);
    out.truncate(len);
    out
}

/// The pre-step settlement appends the todo reminder over the waterfall's
/// bare-payload identity continuation (converting it to an enter decision).
#[test]
fn pre_step_appends_the_todo_reminder_to_a_bare_payload_chain() {
    let _serial = take_serial();
    let (host, exports) = ScriptedHost::leak();
    let reminder = json!({
        "role": "user",
        "id": "reminder-1",
        "content": [{"type": "text", "text": "<system-reminder>"}],
        "source": {"kind": "todo-reminder", "form": "snapshot", "sections": []},
    });
    let mut state = bare_state();
    state.host = Some(exports);
    let payload = br#"{"sessionId":"session-x","messages":[{"role":"user","id":"m1","content":[{"type":"text","text":"hi"}]}],"turn":1,"step":1}"#;
    host.reminder_message
        .lock()
        .expect("reminder message")
        .replace(reminder.clone());
    let reply = deferred_pre_step(&mut state, payload, payload);
    let parsed: Value = serde_json::from_slice(&reply).expect("settled decision is JSON");
    assert_eq!(parsed["kind"], "enter");
    assert_eq!(parsed["messages"][0]["id"], "m1");
    assert_eq!(parsed["messages"][1], reminder);
}

/// A decision chain keeps its shape; a reject chain takes no reminder and
/// echoes verbatim.
#[test]
fn pre_step_keeps_a_decision_chain_and_skips_a_reject() {
    let _serial = take_serial();
    let (host, exports) = ScriptedHost::leak();
    let reminder = json!({
        "role": "user",
        "id": "reminder-1",
        "content": [{"type": "text", "text": "<system-reminder>"}],
        "source": {"kind": "todo-reminder", "form": "snapshot", "sections": []},
    });
    let mut state = bare_state();
    state.host = Some(exports);
    let payload = br#"{"sessionId":"session-x","messages":[{"role":"user","id":"m1","content":[{"type":"text","text":"hi"}]}],"turn":1,"step":1}"#;
    host.reminder_message
        .lock()
        .expect("reminder message")
        .replace(reminder.clone());
    let chain = br#"{"kind":"enter","messages":[{"role":"user","id":"m1","content":[{"type":"text","text":"hi"}]}]}"#;
    let reply = deferred_pre_step(&mut state, payload, chain);
    let parsed: Value = serde_json::from_slice(&reply).expect("settled decision is JSON");
    assert_eq!(parsed["kind"], "enter");
    assert_eq!(parsed["messages"][1], reminder);

    host.reminder_message
        .lock()
        .expect("reminder message")
        .replace(reminder);
    let rejected = br#"{"kind":"reject"}"#;
    let reply = deferred_pre_step(&mut state, payload, rejected);
    assert_eq!(reply, rejected);
}
