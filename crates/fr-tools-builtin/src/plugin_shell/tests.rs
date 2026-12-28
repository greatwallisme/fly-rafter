use super::{HostLink, WireSeams, watch_release_targets};
use crate::shell_env::ShellEnvRegistry;
use crate::tools::Seams;
use fr_wire::services::{attachments, session_persistence, storage_domain};
use serde_json::Value;
use std::sync::Arc;

/// Records the kernel `watch` registrations for the teardown-effect
/// pin.
struct WatchHost {
    calls: std::sync::Mutex<Vec<(String, u32)>>,
}

unsafe extern "C" fn recording_watch(
    host: *mut std::ffi::c_void,
    service: *const u8,
    service_len: usize,
    method: u32,
) -> i32 {
    // SAFETY: the handle is the leaked WatchHost the test owns.
    let host = unsafe { &*host.cast::<WatchHost>() };
    // SAFETY: service_len bytes readable per the host contract.
    let service = unsafe { fr_host_link::read_host_slice(service, service_len) };
    let service = std::str::from_utf8(service)
        .expect("service utf8")
        .to_owned();
    host.calls.lock().expect("calls").push((service, method));
    dougong_abi::STATUS_OK
}

unsafe extern "C" fn refusing_watch(
    _host: *mut std::ffi::c_void,
    _service: *const u8,
    _service_len: usize,
    _method: u32,
) -> i32 {
    dougong_abi::STATUS_FAILED
}

use serde_json::json;

#[test]
fn setup_watches_the_three_release_targets() {
    let host: &'static WatchHost = Box::leak(Box::new(WatchHost {
        calls: std::sync::Mutex::new(Vec::new()),
    }));
    let mut exports = fr_wire::vtable::inert_host_exports();
    exports.host_handle = std::ptr::from_ref(host)
        .cast::<std::os::raw::c_void>()
        .cast_mut();
    exports.watch = recording_watch;
    watch_release_targets(&HostLink::new(exports)).expect("the three watches register");
    let calls = host.calls.lock().expect("calls").clone();
    assert_eq!(
        calls,
        vec![
            (
                fr_wire::services::system_prompt::SERVICE_NAME.to_owned(),
                fr_wire::services::system_prompt::METHOD_RELEASE_BY_OWNER,
            ),
            (
                fr_wire::services::session_projections::SERVICE_NAME.to_owned(),
                fr_wire::services::session_projections::METHOD_RELEASE_BY_OWNER,
            ),
            (
                fr_wire::services::tools::SERVICE_NAME.to_owned(),
                fr_wire::services::tools::METHOD_RELEASE_BY_OWNER,
            ),
        ]
    );
}

#[test]
fn a_refused_watch_declines_the_setup() {
    let mut exports = fr_wire::vtable::inert_host_exports();
    exports.watch = refusing_watch;
    assert!(watch_release_targets(&HostLink::new(exports)).is_none());
}

/// The full setup router: answers every activation-time require and
/// records the watch registrations; `fail_method` injects the late
/// require failure that drives the rollback arm (the projections
/// registration's refusal is the W4-b carrier after the schedule
/// open moved to `fr-schedule`). `replies` scripts runtime requires
/// the test drives after setup (the answer/wait-status faces'
/// session reads and steers).
struct SetupHost {
    watches: std::sync::Mutex<Vec<(String, u32)>>,
    requires: std::sync::Mutex<Vec<(String, u32)>>,
    fail_method: std::sync::Mutex<Option<(String, u32)>>,
    replies: std::sync::Mutex<std::collections::BTreeMap<(String, u32), Vec<u8>>>,
}

unsafe extern "C" fn setup_require(
    host: *mut std::ffi::c_void,
    service: *const u8,
    service_len: usize,
    method: u32,
    _in_data: *const u8,
    _in_len: usize,
    out: *mut u8,
    cap: usize,
    out_len: *mut usize,
) -> i32 {
    // SAFETY: the handle is the leaked SetupHost the test owns.
    let host = unsafe { &*host.cast::<SetupHost>() };
    // SAFETY: service_len bytes readable per the host contract.
    let service = unsafe { fr_host_link::read_host_slice(service, service_len) };
    let service = std::str::from_utf8(service).expect("service utf8");
    host.requires
        .lock()
        .expect("requires")
        .push((service.to_owned(), method));
    // A runtime-scripted reply wins over the fixed setup table (the
    // answer/wait-status faces' session reads and steers).
    if let Some(bytes) = host
        .replies
        .lock()
        .expect("replies")
        .get(&(service.to_owned(), method))
    {
        if bytes.len() > cap {
            return dougong_abi::STATUS_CAPACITY;
        }
        // SAFETY: capacity was checked; the lengths are the host's contract.
        unsafe {
            std::ptr::copy_nonoverlapping(bytes.as_ptr(), out, bytes.len());
            *out_len = bytes.len();
        }
        return dougong_abi::STATUS_OK;
    }
    // The late-failure injection: one named require refuses before the fixed table.
    if let Some((fail_service, fail_method)) =
        host.fail_method.lock().expect("fail method").as_ref()
        && *fail_service == service
        && *fail_method == method
    {
        return dougong_abi::STATUS_FAILED;
    }
    let (status, body): (i32, &[u8]) = match (service, method) {
        (fr_wire::services::llm::SERVICE_NAME, fr_wire::services::llm::METHOD_SET_FS_BACKEND)
        | (fr_wire::services::shell::SERVICE_NAME, fr_wire::services::shell::METHOD_SANDBOX_MODE)
        | (attachments::SERVICE_NAME, attachments::METHOD_DESCRIBE)
        | (
            fr_wire::services::system_prompt::SERVICE_NAME,
            fr_wire::services::system_prompt::METHOD_REGISTER_SECTION
            | fr_wire::services::system_prompt::METHOD_REGISTER_TOOLS,
        )
        | (
            storage_domain::SERVICE_NAME,
            storage_domain::METHOD_COMMIT | storage_domain::METHOD_CLOSE,
        ) => (dougong_abi::STATUS_OK, b"{}"),
        (
            fr_wire::services::session_projections::SERVICE_NAME,
            fr_wire::services::session_projections::METHOD_REGISTER,
        ) => (dougong_abi::STATUS_OK, b"null"),
        (fr_wire::services::tools::SERVICE_NAME, fr_wire::services::tools::METHOD_REGISTER) => {
            (dougong_abi::STATUS_OK, b"{\"id\":\"tool\"}")
        }
        (
            session_persistence::SERVICE_NAME,
            session_persistence::METHOD_DECLARE_EVENT_TYPES_ENSURE,
        ) => (dougong_abi::STATUS_OK, b"{\"declared\":3}"),
        (storage_domain::SERVICE_NAME, storage_domain::METHOD_OPEN) => (
            dougong_abi::STATUS_OK,
            b"{\"records\":{\"tasks\":{}}}".as_slice(),
        ),
        // The `skills` 1501 body resolves the calling session's cwd, so
        // the dispatch reachability test needs one answered ENSURE.
        (
            fr_wire::services::working_directory::SERVICE_NAME,
            fr_wire::services::working_directory::METHOD_ENSURE,
        ) => (dougong_abi::STATUS_OK, b"{\"cwd\":\"/work\"}"),
        _ => (dougong_abi::STATUS_FAILED, b"unscripted require"),
    };
    if body.len() > cap {
        return dougong_abi::STATUS_CAPACITY;
    }
    // SAFETY: host buffer contract.
    unsafe {
        std::ptr::copy_nonoverlapping(body.as_ptr(), out, body.len());
        *out_len = body.len();
    }
    status
}

unsafe extern "C" fn setup_watch(
    host: *mut std::ffi::c_void,
    service: *const u8,
    service_len: usize,
    method: u32,
) -> i32 {
    // SAFETY: the handle is the leaked SetupHost the test owns.
    let host = unsafe { &*host.cast::<SetupHost>() };
    // SAFETY: service_len bytes readable per the host contract.
    let service = unsafe { fr_host_link::read_host_slice(service, service_len) };
    let service = std::str::from_utf8(service)
        .expect("service utf8")
        .to_owned();
    host.watches
        .lock()
        .expect("watches")
        .push((service, method));
    dougong_abi::STATUS_OK
}

unsafe extern "C" fn ok_two_name(
    _host: *mut std::ffi::c_void,
    _a: *const u8,
    _b: usize,
    _c: *const u8,
    _d: usize,
) -> i32 {
    dougong_abi::STATUS_OK
}

unsafe extern "C" fn quiet_dispatch(
    _host: *mut std::ffi::c_void,
    _a: *const u8,
    _b: usize,
    _c: u32,
    _d: *const u8,
    _e: usize,
    _f: *mut u8,
    _g: usize,
    _h: *mut usize,
) -> i32 {
    dougong_abi::STATUS_OK
}

fn setup_exports(host: &'static SetupHost) -> dougong_abi::HostExports {
    dougong_abi::HostExports {
        host_handle: std::ptr::from_ref(host)
            .cast_mut()
            .cast::<std::ffi::c_void>(),
        require: setup_require,
        emit: ok_two_name,
        grant: ok_two_name,
        dispatch: quiet_dispatch,
        realm_spawn: fr_wire::vtable::realm_stubs::spawn,
        realm_retire: fr_wire::vtable::realm_stubs::retire,
        realm_require: fr_wire::vtable::realm_stubs::require,
        watch: setup_watch,
        ..fr_wire::vtable::inert_host_exports()
    }
}

fn setup_link(host: &'static SetupHost) -> HostLink {
    HostLink::new(setup_exports(host))
}

/// The setup-to-body chain reads the row config: the configured
/// search-query bound refuses an oversized call, the configured provider
/// pin reaches the seam, and the configured fetch output cap drives the
/// presentation metadata.
#[test]
fn setup_config_reaches_the_web_tool_bodies() {
    let host: &'static SetupHost = Box::leak(Box::new(SetupHost {
        watches: std::sync::Mutex::new(Vec::new()),
        requires: std::sync::Mutex::new(Vec::new()),
        fail_method: std::sync::Mutex::new(None),
        replies: std::sync::Mutex::new(std::collections::BTreeMap::new()),
    }));
    let config = serde_json::to_vec(&json!({
        "allow-parallel-in-progress": true,
        "sample-over-cap-glob-results": false,
        "web": { "search-provider": "missing-provider" },
        "tool-web": {
            "search-max-queries": 2,
            "fetch-max-output-chars": 20,
        },
    }))
    .expect("encode config");
    let exports = setup_exports(host);
    // SAFETY: the exports table outlives the setup call; the config
    // bytes are readable for their length.
    let raw = unsafe { super::setup(&raw const exports, config.as_ptr(), config.len()) };
    assert!(!raw.is_null(), "setup accepts the web row config");
    let call = |method: u32, payload: &Value| -> Value {
        let bytes = serde_json::to_vec(payload).expect("encode call");
        let mut out = vec![0u8; 8192];
        let mut out_len = 0usize;
        // SAFETY: the handle is live until the teardown below; the
        // buffers follow the export-table contract.
        let status = unsafe {
            super::call(
                raw,
                method,
                bytes.as_ptr(),
                bytes.len(),
                out.as_mut_ptr(),
                out.len(),
                &raw mut out_len,
            )
        };
        assert_eq!(status, dougong_abi::STATUS_OK, "method {method} serves");
        serde_json::from_slice(&out[..out_len]).expect("reply json")
    };
    let too_many = call(
        crate::service::METHOD_WEB_SEARCH_EXECUTE,
        &json!({"call": {"arguments": {"queries": ["a", "b", "c"]}}}),
    );
    assert!(
        too_many["error"]["message"]
            .as_str()
            .unwrap_or_default()
            .contains("at most 2 queries"),
        "{too_many}"
    );
    let missing = call(
        crate::service::METHOD_WEB_SEARCH_EXECUTE,
        &json!({"call": {"arguments": {"queries": ["a"]}}}),
    );
    assert!(
        missing["error"]["message"]
            .as_str()
            .unwrap_or_default()
            .contains("missing-provider"),
        "{missing}"
    );
    let meta = call(
        crate::service::METHOD_WEB_FETCH_PRESENTATION_META,
        &json!({
            "value": {
                "url": "https://a.test",
                "statusCode": 200,
                "body": { "kind": "text", "content": "x".repeat(40) },
                "truncated": false,
            },
        }),
    );
    assert_eq!(meta["truncated"], json!(true), "{meta}");
    // SAFETY: the same live handle; teardown runs exactly once.
    unsafe { super::teardown(raw) };
}

/// The setup-to-body chain reads the terminal/persistent row config:
/// the background flag reaches `terminal_send`, the result cap reaches
/// the render faces, and the persistent description reaches the
/// preset registration documents.
#[test]
fn setup_config_reaches_the_terminal_and_persistent_bodies() {
    let host: &'static SetupHost = Box::leak(Box::new(SetupHost {
        watches: std::sync::Mutex::new(Vec::new()),
        requires: std::sync::Mutex::new(Vec::new()),
        fail_method: std::sync::Mutex::new(None),
        replies: std::sync::Mutex::new(std::collections::BTreeMap::new()),
    }));
    let config = serde_json::to_vec(&json!({
        "allow-parallel-in-progress": true,
        "sample-over-cap-glob-results": false,
        "enable-run-in-background": false,
        "max-result-bytes": 96,
        "backend-type": "pty-row",
        "timeout-ms": 1234,
        "max-output-chars": 77,
        "description": "Run commands in a row shell",
    }))
    .expect("encode config");
    let exports = setup_exports(host);
    // SAFETY: the exports table outlives the setup call; the config
    // bytes are readable for their length.
    let raw = unsafe { super::setup(&raw const exports, config.as_ptr(), config.len()) };
    assert!(
        !raw.is_null(),
        "setup accepts the terminal/persistent row config"
    );
    let call = |method: u32, payload: &Value| -> Value {
        let bytes = serde_json::to_vec(payload).expect("encode call");
        let mut out = vec![0u8; 16384];
        let mut out_len = 0usize;
        // SAFETY: the handle is live until the teardown below; the
        // buffers follow the export-table contract.
        let status = unsafe {
            super::call(
                raw,
                method,
                bytes.as_ptr(),
                bytes.len(),
                out.as_mut_ptr(),
                out.len(),
                &raw mut out_len,
            )
        };
        assert_eq!(status, dougong_abi::STATUS_OK, "method {method} serves");
        serde_json::from_slice(&out[..out_len]).expect("reply json")
    };
    let disabled = call(
        crate::service::METHOD_TERMINAL_SEND_EXECUTE,
        &json!({"call": {
            "agent": "a1",
            "arguments": {
                "sessionId": "pty-1",
                "text": "sleep 10",
                "run_in_background": true,
            },
        }}),
    );
    assert!(
        disabled["error"]["message"]
            .as_str()
            .unwrap_or_default()
            .contains("disabled by tool-terminal configuration"),
        "{disabled}"
    );
    let render = call(
        crate::service::METHOD_TERMINAL_READ_RENDER,
        &json!({
            "args": {},
            "value": {
                "text": "x".repeat(400),
                "totalLines": 1,
                "lineBegin": 0,
                "lineEnd": 1,
                "truncated": false,
            },
        }),
    );
    let text = render[0]["text"].as_str().expect("render text");
    assert!(
        text.len() <= 96,
        "the configured cap bounds the render: {}",
        text.len()
    );
    // The registration documents ride the persistent config's row
    // description; a preset override still wins.
    let registrations = call(
        crate::service::METHOD_PERSISTENT_SHELL_REGISTRATIONS,
        &json!({ "agent": "a1", "tools": ["bash"] }),
    );
    assert_eq!(
        registrations["registrations"][0]["description"],
        json!("Run commands in a row shell")
    );
    // SAFETY: the same live handle; teardown runs exactly once.
    unsafe { super::teardown(raw) };
}

#[test]
fn a_failed_setup_watches_the_release_targets_and_retries() {
    let host: &'static SetupHost = Box::leak(Box::new(SetupHost {
        watches: std::sync::Mutex::new(Vec::new()),
        requires: std::sync::Mutex::new(Vec::new()),
        // The W4-b migration moved the schedule open to `fr-schedule`,
        // so the injected storage-open failure has no consumer in
        // this activation: the setup completes (the assertion below
        // pins the flip), and the release-record spine below still
        // pins the failed-setup path through the other late steps.
        fail_method: std::sync::Mutex::new(None),
        replies: std::sync::Mutex::new(std::collections::BTreeMap::new()),
    }));
    let Some(state) = super::BuiltinState::try_new(Some(setup_link(host))) else {
        panic!("the setup must succeed now the schedule open moved to fr-schedule");
    };
    let raw = Box::into_raw(Box::new(state)).cast::<std::ffi::c_void>();
    // SAFETY: the raw handle came from `try_new` and is torn down
    // exactly once; teardown joins the plugin-owned workers.
    unsafe { super::teardown(raw) };
    // The schedule domain close moved with the domain (fr-schedule
    // owns the two-phase open and its teardown close); the
    // fr-tools-builtin teardown must NOT close it any more.
    let requires = host.requires.lock().expect("requires").clone();
    assert!(
        !requires.iter().any(|(service, method)| {
            service == storage_domain::SERVICE_NAME && *method == storage_domain::METHOD_CLOSE
        }),
        "the migrated schedule domain close must not ride this teardown: {requires:?}"
    );
}

/// The failed-setup release spine (the watch records) needs one late
/// step that can still fail: the projections registration rides a
/// scripted refusal here, and the three kernel release records land.
#[test]
fn a_failed_late_step_still_registers_the_release_records() {
    let host: &'static SetupHost = Box::leak(Box::new(SetupHost {
        watches: std::sync::Mutex::new(Vec::new()),
        requires: std::sync::Mutex::new(Vec::new()),
        fail_method: std::sync::Mutex::new(None),
        replies: std::sync::Mutex::new(std::collections::BTreeMap::new()),
    }));
    *host.fail_method.lock().expect("fail method") = Some((
        fr_wire::services::session_projections::SERVICE_NAME.to_owned(),
        fr_wire::services::session_projections::METHOD_REGISTER,
    ));
    assert!(
        super::BuiltinState::try_new(Some(setup_link(host))).is_none(),
        "the late projections failure must decline the setup"
    );
    let watched = host.watches.lock().expect("watches").clone();
    assert_eq!(
        watched,
        vec![
            (
                fr_wire::services::system_prompt::SERVICE_NAME.to_owned(),
                fr_wire::services::system_prompt::METHOD_RELEASE_BY_OWNER,
            ),
            (
                fr_wire::services::session_projections::SERVICE_NAME.to_owned(),
                fr_wire::services::session_projections::METHOD_RELEASE_BY_OWNER,
            ),
            (
                fr_wire::services::tools::SERVICE_NAME.to_owned(),
                fr_wire::services::tools::METHOD_RELEASE_BY_OWNER,
            ),
        ],
        "the failed setup must register the three kernel release records"
    );
}

/// The `skills` selector band must be dispatchable through the artifact's
/// real `call` export — not only by calling `skill_tools::serve` directly.
///
/// This is the layer the `/` menu actually rides: the kernel routes
/// `require("skills", 1501)` to this export table, and a gap in the band
/// falls through to the artifact-wide "unknown method" refusal. The
/// pre-existing tests called `serve` directly and so could not see it.
#[test]
fn the_skills_selector_band_dispatches_through_the_artifact_call() {
    let host: &'static SetupHost = Box::leak(Box::new(SetupHost {
        watches: std::sync::Mutex::new(Vec::new()),
        requires: std::sync::Mutex::new(Vec::new()),
        fail_method: std::sync::Mutex::new(None),
        replies: std::sync::Mutex::new(std::collections::BTreeMap::new()),
    }));
    let Some(state) = super::BuiltinState::try_new(Some(setup_link(host))) else {
        panic!(
            "the setup must succeed; requires: {:?}",
            host.requires.lock().expect("requires")
        );
    };
    let raw = Box::into_raw(Box::new(state)).cast::<std::ffi::c_void>();
    let payload = serde_json::to_vec(&serde_json::json!({ "session": "s1" })).expect("encode");
    let mut out = vec![0u8; 1 << 20]; // installed skill catalogs exceed 4 KiB
    let mut out_len = 0usize;
    // SAFETY: the handle came from `try_new` and stays alive until the
    // teardown below; the buffers follow the export-table contract.
    let status = unsafe {
        super::call(
            raw,
            fr_wire::services::skills::METHOD_LIST,
            payload.as_ptr(),
            payload.len(),
            out.as_mut_ptr(),
            out.len(),
            &raw mut out_len,
        )
    };
    // SAFETY: the same live handle; teardown runs exactly once.
    unsafe { super::teardown(raw) };
    assert_eq!(
        status,
        dougong_abi::STATUS_OK,
        "1501 must be served by the skills band, not the artifact fallback"
    );
    let reply: Value =
        serde_json::from_slice(&out[..out_len]).expect("the reply is the catalog shape");
    assert!(
        reply.get("skills").and_then(Value::as_array).is_some(),
        "the reply carries a skills array: {reply}"
    );
}

/// The registration sequence enumerates exactly the default-baked
/// tool set (the builtin-tools contract's「注册表含第 17 节全部工具」
/// scenario): the core table plus every unconditional standalone
/// row and the default families (`skill`, `web`, and the six
/// terminal tools). The remaining opt-in rows stay absent:
/// `str_replace_editor`, `workspace-dependencies`, and
/// `plugin_manager`; `lsp` rides its own plugin row, and the
/// persistent-shell twins ride the per-session preset overlay.
#[test]
fn register_tools_enumerates_the_baked_section_17_names() {
    let far: &'static FarSide = Box::leak(Box::new(FarSide {
        calls: std::sync::Mutex::new(Vec::new()),
        reply: std::sync::Mutex::new(Ok(b"null".to_vec())),
    }));
    super::register_tools(
        &routed_link(far),
        true,
        true,
        &crate::web_config::WebConfig::default(),
        &crate::terminal_tools::TerminalConfig::default(),
    )
    .expect("registers");
    let recorded: Vec<(String, u32, Value)> = {
        let calls = far.calls.lock().expect("calls");
        calls.clone()
    };
    // The model-facing schema provider is part of the registration:
    // the prompt assembly otherwise sees an empty tool list and the
    // model emits provider-native tool markup as text.
    let provider = recorded
        .iter()
        .find(|(service, method, _)| {
            service == fr_wire::services::system_prompt::SERVICE_NAME
                && *method == fr_wire::services::system_prompt::METHOD_REGISTER_TOOLS
        })
        .expect("the model-facing schema provider registers");
    assert_eq!(
        provider.2["provider"]["service"],
        fr_wire::services::tools::SERVICE_NAME
    );
    assert_eq!(
        provider.2["provider"]["method"].as_u64(),
        Some(u64::from(fr_wire::services::tools::METHOD_WIRE_SCHEMAS))
    );
    let mut names: Vec<String> = recorded
        .iter()
        .filter(|(service, method, _)| {
            service == fr_wire::services::tools::SERVICE_NAME
                && *method == fr_wire::services::tools::METHOD_REGISTER
        })
        .map(|(_, _, payload)| {
            payload["name"]
                .as_str()
                .expect("registration name")
                .to_owned()
        })
        .collect();
    names.sort();
    names.dedup();
    let expected: Vec<String> = [
        "ask_user_question",
        "bash",
        // The cordis inspect pair registers since the preset-mode
        // slice flipped the Q16f-B gate (the cordis preset row is
        // honored by the executor's allow table).
        "cordis_inspect_list",
        "cordis_inspect_query",
        "create_goal",
        "edit",
        "exit_plan_mode",
        "get_goal",
        "glob",
        "grep",
        "job_kill",
        "job_list",
        "job_output",
        // `present` is the M5 web deliverables declaration (PRD 19.2
        // entry 60 lifts the 19.1 exclusion for this entry).
        "present",
        "pwsh",
        "read",
        "read_image",
        "schedule_create",
        "schedule_delete",
        "schedule_list",
        "schedule_update",
        "session_event_read",
        "session_event_search",
        "session_event_trace",
        "session_search",
        "session_trace",
        "skill",
        "terminal_close",
        "terminal_list",
        "terminal_open",
        "terminal_read",
        "terminal_send",
        "terminal_signal",
        "todo_write",
        "update_goal",
        "web_fetch",
        "web_search",
        "working_directory",
        "write",
    ]
    .iter()
    .map(ToString::to_string)
    .collect();
    assert_eq!(names, expected, "the baked registry enumeration drifts");
}

/// The PRD 19.1 exclusions never register: the same scripted drive
/// records none of the excluded tool names (the scope contract's
/// nine per-tool exclusion scenarios share this one drive).
#[test]
fn register_tools_never_registers_the_excluded_names() {
    let far: &'static FarSide = Box::leak(Box::new(FarSide {
        calls: std::sync::Mutex::new(Vec::new()),
        reply: std::sync::Mutex::new(Ok(b"null".to_vec())),
    }));
    super::register_tools(
        &routed_link(far),
        true,
        true,
        &crate::web_config::WebConfig::default(),
        &crate::terminal_tools::TerminalConfig::default(),
    )
    .expect("registers");
    let recorded: Vec<(String, u32, Value)> = {
        let calls = far.calls.lock().expect("calls");
        calls.clone()
    };
    let names: Vec<&str> = recorded
        .iter()
        .filter(|(service, method, _)| {
            service == fr_wire::services::tools::SERVICE_NAME
                && *method == fr_wire::services::tools::METHOD_REGISTER
        })
        .map(|(_, _, payload)| payload["name"].as_str().expect("registration name"))
        .collect();
    // `present` left this list in W5-e (PRD 19.2 entry 60); `workflow`
    // and `create_worktree` followed entry 134/136/140.
    for excluded in [
        "ralph",
        "team_task",
        "spawn_teammate",
        "wait_agent",
        "stagehand",
        "plugin_market",
    ] {
        assert!(
            !names.contains(&excluded),
            "{excluded} must never register (PRD 19.1)"
        );
    }
}

/// The working-directory registration row keeps the partial face
/// (the dsh `tool-working-directory` defineTool: no concurrency
/// flag — the exclusive default, no custom present faces — the
/// generic presentation family, no timeout): exactly the
/// execute/render output pair plus the catalog identity.
#[test]
fn working_directory_registration_pins_the_partial_face() {
    let row = super::working_directory_registration();
    assert_eq!(row["name"], serde_json::json!("working_directory"));
    assert_eq!(
        row["description"],
        serde_json::json!(crate::catalog_gen::WORKING_DIRECTORY_DESCRIPTION)
    );
    assert_eq!(
        row["parameters"],
        crate::schema::working_directory_parameters()
    );
    assert_eq!(
        row["output"]["schema"],
        crate::schema::working_directory_output_schema()
    );
    assert_eq!(
        row["output"]["render"]["method"],
        serde_json::json!(crate::service::METHOD_WORKING_DIRECTORY_RENDER)
    );
    assert_eq!(
        row["execute"]["method"],
        serde_json::json!(crate::service::METHOD_WORKING_DIRECTORY_EXECUTE)
    );
    for absent in [
        "isConcurrencySafe",
        "presentCall",
        "presentResult",
        "presentationMeta",
        "timeoutMs",
    ] {
        assert!(row.get(absent).is_none(), "{absent} stays absent");
    }
}

/// The scripted far side of the host vtable: records every require
/// and answers from one slot (the fr-approval fake-host
/// discipline; only the far side is scripted).
struct FarSide {
    calls: std::sync::Mutex<Vec<(String, u32, Value)>>,
    reply: std::sync::Mutex<Result<Vec<u8>, String>>,
}

// SAFETY: the recorded state is only touched behind its mutexes
// from the vtable callbacks, which the ABI contract may invoke from
// any plugin thread.
unsafe impl Send for FarSide {}

// SAFETY: same mutex-only access contract as `Send`.
unsafe impl Sync for FarSide {}

unsafe extern "C" fn scripted_require(
    host: *mut std::ffi::c_void,
    service: *const u8,
    service_len: usize,
    method: u32,
    in_data: *const u8,
    in_len: usize,
    out: *mut u8,
    cap: usize,
    out_len: *mut usize,
) -> i32 {
    // SAFETY: the handle is the leaked FarSide the test owns; the
    // vtable contract serializes the calls.
    let far = unsafe { &*host.cast::<FarSide>() };
    // SAFETY: service_len bytes readable per the host contract.
    let service = unsafe { fr_host_link::read_host_slice(service, service_len) };
    let service = std::str::from_utf8(service)
        .expect("service utf8")
        .to_owned();
    let payload: Value = if in_len == 0 || in_data.is_null() {
        Value::Null
    } else {
        // SAFETY: in_len nonzero bytes readable per the host
        // contract.
        serde_json::from_slice(unsafe { fr_host_link::read_host_slice(in_data, in_len) })
            .expect("payload JSON")
    };
    far.calls
        .lock()
        .expect("calls")
        .push((service, method, payload));
    let reply = far.reply.lock().expect("reply").clone();
    let bytes = match reply {
        Ok(bytes) => bytes,
        Err(detail) => {
            let n = detail.len().min(cap);
            // SAFETY: host buffer contract.
            unsafe {
                std::ptr::copy_nonoverlapping(detail.as_ptr(), out, n);
                *out_len = n;
            }
            return dougong_abi::STATUS_FAILED;
        }
    };
    if bytes.len() > cap {
        return dougong_abi::STATUS_CAPACITY;
    }
    // SAFETY: host buffer contract.
    unsafe {
        std::ptr::copy_nonoverlapping(bytes.as_ptr(), out, bytes.len());
        *out_len = bytes.len();
    }
    dougong_abi::STATUS_OK
}

unsafe extern "C" fn loud_two_name(
    _host: *mut std::ffi::c_void,
    _a: *const u8,
    _b: usize,
    _c: *const u8,
    _d: usize,
) -> i32 {
    dougong_abi::STATUS_FAILED
}

unsafe extern "C" fn loud_dispatch(
    _host: *mut std::ffi::c_void,
    _a: *const u8,
    _b: usize,
    _c: u32,
    _d: *const u8,
    _e: usize,
    _f: *mut u8,
    _g: usize,
    _h: *mut usize,
) -> i32 {
    dougong_abi::STATUS_FAILED
}

/// One copied host link over a leaked far side with the scripted
/// reply.
fn routed_link(far: &'static FarSide) -> super::HostLink {
    let exports = dougong_abi::HostExports {
        host_handle: std::ptr::from_ref(far)
            .cast_mut()
            .cast::<std::ffi::c_void>(),
        require: scripted_require,
        emit: loud_two_name,
        grant: loud_two_name,
        dispatch: loud_dispatch,
        realm_spawn: fr_wire::vtable::realm_stubs::spawn,
        realm_retire: fr_wire::vtable::realm_stubs::retire,
        realm_require: fr_wire::vtable::realm_stubs::require,
        ..fr_wire::vtable::inert_host_exports()
    };
    super::HostLink::new(exports)
}

/// One shell over a leaked far side with the scripted reply.
fn routed_seams(far: &'static FarSide) -> WireSeams {
    WireSeams {
        link: routed_link(far),
        env: Arc::new(ShellEnvRegistry::new(None).expect("env registry")),
    }
}

/// The 3A push ruling: the four projections register with no fold
/// endpoint (the registry relays nothing back into this instance);
/// the empty state lands per session at the created edge.
#[test]
fn register_projection_registers_foldless_units() {
    let far: &'static FarSide = Box::leak(Box::new(FarSide {
        calls: std::sync::Mutex::new(Vec::new()),
        reply: std::sync::Mutex::new(Ok(b"null".to_vec())),
    }));
    super::register_projection(&routed_link(far)).expect("register");
    // The guard's scope is the extraction block; the assertions run
    // on the owned copy (the drop-tightening lint's discipline).
    let recorded: Vec<(String, u32, Value)> = {
        let calls = far.calls.lock().expect("calls");
        calls.clone()
    };
    assert_eq!(recorded.len(), 4, "four foldless registers");
    for (index, (key, version, view)) in [
        (
            crate::todo::PROJECTION_KEY,
            crate::todo::STATE_VERSION,
            crate::service::METHOD_TODOS_VIEW,
        ),
        (
            crate::goal::PROJECTION_KEY,
            crate::goal::STATE_VERSION,
            crate::service::METHOD_GOAL_VIEW,
        ),
        (
            crate::user_questions::PROJECTION_KEY,
            crate::user_questions::STATE_VERSION,
            crate::service::METHOD_USER_QUESTIONS_VIEW,
        ),
        (
            crate::plan_mode::PROJECTION_KEY,
            crate::plan_mode::STATE_VERSION,
            crate::service::METHOD_PLAN_VIEW,
        ),
    ]
    .into_iter()
    .enumerate()
    {
        assert_eq!(
            recorded[index].0,
            fr_wire::services::session_projections::SERVICE_NAME
        );
        assert_eq!(
            recorded[index].1,
            fr_wire::services::session_projections::METHOD_REGISTER
        );
        assert_eq!(
            recorded[index].2,
            serde_json::json!({
                "key": key,
                "stateVersion": version,
                "view": { "service": crate::service::SERVICE_NAME, "method": view },
            })
        );
        assert!(
            recorded[index].2.get("fold").is_none(),
            "the 3A registration carries no fold endpoint"
        );
    }
}

/// The turn/end edge checkpoints through the cache after this
/// registrant's fold (the producer-ordered write).
#[test]
fn session_event_turn_end_requests_the_cache_checkpoint() {
    let far: &'static FarSide = Box::leak(Box::new(FarSide {
        calls: std::sync::Mutex::new(Vec::new()),
        reply: std::sync::Mutex::new(Ok(serde_json::to_vec(&serde_json::json!({
            "header": {
                "version": 4, "id": "s1", "createdAt": 1, "isSeeded": false,
            },
            "inheritedEventCount": 0,
        }))
        .expect("reply"))),
    }));
    let link = routed_link(far);
    let cells = std::sync::Mutex::new(super::ProjectionState::default());
    let end = serde_json::json!({
        "sessionId": "s1",
        "event": {
            "type": "turn/end", "seq": 5, "time": 5,
            "data": { "turn": 1, "reason": { "kind": "completed" } },
        },
    });
    super::handle_session_event(&link, &cells, end.to_string().as_bytes()).expect("the turn end");
    let recorded: Vec<_> = far.calls.lock().expect("calls").clone();
    assert!(
        recorded.iter().any(|(service, method, payload)| {
            service == "session-projection-cache"
                && *method == 3
                && payload["id"] == serde_json::json!("s1")
        }),
        "the turn/end checkpoint request is recorded: {recorded:?}"
    );
}

/// The created edge seeds a fresh cell set for the NEW session and
/// pushes the four-key state under it at the before-first-event
/// cursor; the PREVIOUS session's cells survive in their own entry
/// (per-session retention, session.md item 11) — alternating sessions
/// no longer wipe each other's folds.
#[test]
fn session_created_seeds_per_session_cells_without_disturbing_others() {
    let far: &'static FarSide = Box::leak(Box::new(FarSide {
        calls: std::sync::Mutex::new(Vec::new()),
        reply: std::sync::Mutex::new(Ok(b"null".to_vec())),
    }));
    let link = routed_link(far);
    let mut state = super::ProjectionState::default();
    state.insert_cells(
        "s1".to_owned(),
        super::ProjectionCells {
            todos: serde_json::json!([{ "content": "stale", "status": "pending" }]),
            ..super::ProjectionCells::default()
        },
    );
    let cells = std::sync::Mutex::new(state);
    let created = serde_json::json!({ "sessionId": "s2" });
    super::handle_session_created(&link, &cells, created.to_string().as_bytes())
        .expect("the created edge");
    let updates: Vec<_> = far
        .calls
        .lock()
        .expect("calls")
        .iter()
        .filter(|entry| entry.1 == fr_wire::services::session_projections::METHOD_UPDATE)
        .cloned()
        .collect();
    assert_eq!(updates.len(), 1, "one batch push");
    assert_eq!(updates[0].2["id"], serde_json::json!("s2"));
    assert_eq!(updates[0].2["seq"], serde_json::json!(-1));
    let changes = updates[0].2["changes"]
        .as_array()
        .expect("the batch carries changes");
    assert_eq!(changes.len(), 4, "one change per key");
    for change in changes {
        assert!(change.get("key").is_some());
        assert_eq!(change["seq"], serde_json::json!(-1));
    }
    let s1_todos = cells
        .lock()
        .expect("cells")
        .cells_for("s1")
        .map(|cells| cells.todos.clone())
        .unwrap_or_default();
    assert_eq!(
        s1_todos,
        serde_json::json!([{ "content": "stale", "status": "pending" }]),
        "the other session's cells stay intact (per-session retention)"
    );
    let s2_empty = cells
        .lock()
        .expect("cells")
        .cells_for("s2")
        .is_some_and(|cells| cells.todos == serde_json::Value::Null);
    assert!(s2_empty, "the new session starts from empty cells");
}

/// The push carries both the units' INTERNAL fold states (the dsh
/// `ProjectionCheckpoint` contract — the host-side readers, the plan
/// controller and the goal service, consume the same cells) and each
/// unit's CLIENT view (the dsh `wire.view` crop), because the relay may
/// never call back into this activation to compute a view.
#[test]
fn the_push_values_are_the_host_fold_states() {
    let cells = super::ProjectionCells {
        todos: serde_json::json!([{ "content": "a", "status": "pending" }]),
        goal: crate::goal::GoalProjectionState {
            current: Some(crate::goal::GoalProjection {
                goal: crate::goal::GoalSnapshot {
                    id: "goal-1".to_owned(),
                    revision: 2,
                    objective: "ship".to_owned(),
                    phase: "active".to_owned(),
                    max_goal_rounds: 8,
                    blocked_reason: None,
                },
                rounds_started: 1,
                created_at: 10,
                updated_at: 20,
            }),
            seen_goal_ids: vec!["goal-0".to_owned()],
            failure: Some("stale".to_owned()),
        },
        questions: crate::user_questions::FoldState::default(),
        plan: crate::plan_mode::PlanUnitState {
            active: true,
            wanted: Some(false),
            running: None,
            active_at_last_header: Some(true),
        },
    };
    let states = cells.states();
    // plan: the host fold state (the delivery edge crops it).
    assert_eq!(
        states.get(crate::plan_mode::PROJECTION_KEY),
        Some(&serde_json::json!({
            "active": true, "wanted": false, "running": null,
            "activeAtLastHeader": true,
        })),
        "plan pushes the host fold: {:?}",
        states.get(crate::plan_mode::PROJECTION_KEY)
    );
    // goal: the host fold state carrying seen/failure bookkeeping (the
    // reuse-rejection ledger survives the push, per the dsh checkpoint
    // contract).
    let goal_state = states.get(crate::goal::PROJECTION_KEY).expect("goal");
    assert_eq!(
        goal_state["current"]["goal"]["id"],
        serde_json::json!("goal-1")
    );
    assert_eq!(goal_state["seenGoalIds"], serde_json::json!(["goal-0"]));
    // The cleared-goal push carries the default fold (current null).
    let cleared = super::ProjectionCells {
        goal: crate::goal::GoalProjectionState::default(),
        ..cells
    };
    let states = cleared.states();
    assert_eq!(
        states
            .get(crate::goal::PROJECTION_KEY)
            .and_then(|value| value.get("current")),
        Some(&serde_json::Value::Null),
        "a cleared goal folds to current null"
    );
}

/// The push's companion view map carries the dsh `wire.view` crops: the
/// plan `{active, pending}` pair, the goal's `current` or null, the
/// questions view, and the todos list unchanged.
#[test]
fn the_push_views_are_the_client_crops() {
    let cells = super::ProjectionCells {
        todos: serde_json::json!([{ "content": "a", "status": "pending" }]),
        goal: crate::goal::GoalProjectionState {
            current: Some(crate::goal::GoalProjection {
                goal: crate::goal::GoalSnapshot {
                    id: "goal-1".to_owned(),
                    revision: 2,
                    objective: "ship".to_owned(),
                    phase: "active".to_owned(),
                    max_goal_rounds: 8,
                    blocked_reason: None,
                },
                rounds_started: 1,
                created_at: 10,
                updated_at: 20,
            }),
            seen_goal_ids: vec!["goal-0".to_owned()],
            failure: None,
        },
        questions: crate::user_questions::FoldState::default(),
        plan: crate::plan_mode::PlanUnitState {
            active: true,
            wanted: Some(false),
            running: None,
            active_at_last_header: Some(true),
        },
    };
    let views = cells.views();
    assert_eq!(
        views.get(crate::plan_mode::PROJECTION_KEY),
        Some(&serde_json::json!({ "active": true, "pending": true })),
        "plan views to the pending pair"
    );
    let goal_view = views.get(crate::goal::PROJECTION_KEY).expect("goal view");
    assert_eq!(goal_view["goal"]["id"], serde_json::json!("goal-1"));
    assert!(
        goal_view.get("seenGoalIds").is_none(),
        "the goal view is `current`, not the host bookkeeping: {goal_view}"
    );
    let questions = views
        .get(crate::user_questions::PROJECTION_KEY)
        .expect("questions view");
    assert!(
        questions.get("questions").is_none() && questions.get("timed").is_none(),
        "the questions view is the questions view itself, not the fold state: {questions}"
    );
    assert_eq!(
        views.get(crate::todo::PROJECTION_KEY),
        Some(&serde_json::json!([{ "content": "a", "status": "pending" }])),
        "todos views to the fold state itself"
    );
}

/// A disposed session's cell set leaves the activation table: the
/// comment on `ProjectionState` always promised this reclamation, but
/// neither the descriptor's listen map nor the event dispatch carried a
/// `session/disposed` arm, so a long-lived process accumulated one set
/// per session ever seen. The other sessions' cells must survive.
#[test]
fn a_disposed_session_releases_its_cells_and_leaves_the_others() {
    let mut state = super::ProjectionState::default();
    for id in ["s1", "s2"] {
        state.insert_cells(id.to_owned(), super::ProjectionCells::default());
    }
    assert_eq!(state.session_count(), 2);
    let cells = std::sync::Mutex::new(state);
    super::handle_session_disposed(&cells, br#"{"sessionId":"s1"}"#).expect("the disposal edge");
    let (released, kept, gone) = {
        let mut state = cells.lock().expect("cells");
        (
            state.session_count(),
            state.cells_for("s2").is_some(),
            state.cells_for("s1").is_none(),
        )
    };
    assert_eq!(released, 1, "the disposed set is released");
    assert!(kept, "the other session survives");
    assert!(gone, "the disposed session's entry is gone");
}

/// A `session/created` crossing must not clobber a fold an event handler
/// already advanced: since a refused push is contained rather than
/// failing the crossing, an unconditional adopt here would replace the
/// live (advanced) cell set with the staler seeded one, silently losing
/// the fold and its watermark.
#[test]
fn a_created_crossing_keeps_an_already_folded_cell_set() {
    let far: &'static FarSide = Box::leak(Box::new(FarSide {
        calls: std::sync::Mutex::new(Vec::new()),
        reply: std::sync::Mutex::new(Ok(b"null".to_vec())),
    }));
    let link = routed_link(far);
    let mut state = super::ProjectionState::default();
    state.insert_cells(
        "s1".to_owned(),
        super::ProjectionCells {
            todos: serde_json::json!([{ "content": "folded", "status": "completed" }]),
            ..super::ProjectionCells::default()
        },
    );
    let cells = std::sync::Mutex::new(state);
    super::handle_session_created(&link, &cells, br#"{"sessionId":"s1"}"#)
        .expect("the created crossing");
    let folded = cells
        .lock()
        .expect("cells")
        .cells_for("s1")
        .map(|cells| cells.todos.clone())
        .unwrap_or_default();
    assert_eq!(
        folded,
        serde_json::json!([{ "content": "folded", "status": "completed" }]),
        "the live fold survives the created crossing"
    );
}

/// The descriptor must carry the disposal crossing: a listen map without
/// it means the host never routes the edge and the reclamation above can
/// never run.
#[test]
fn the_descriptor_listens_to_the_disposal_edge() {
    let parsed: serde_json::Value =
        serde_json::from_str(super::DESCRIPTOR).expect("descriptor json");
    assert_eq!(
        parsed["listen"]["session/disposed"],
        serde_json::json!(super::EV_SESSION_DISPOSED),
        "the disposal edge is declared with its dispatch id"
    );
    assert_eq!(super::EV_SESSION_DISPOSED, 6);
}

/// A single refused projection push must not mark the whole durable
/// session event lane as failed. The four keys are this activation's
/// own, but the registry is a separate plugin: a key it dropped refuses
/// while the rest stay live, and the crossing must contain that instead
/// of failing `handle_session_event`.
#[test]
fn a_refused_push_stays_contained_in_the_lane() {
    let far: &'static FarSide = Box::leak(Box::new(FarSide {
        calls: std::sync::Mutex::new(Vec::new()),
        reply: std::sync::Mutex::new(Ok(serde_json::to_vec(&serde_json::json!({
            "header": {
                "version": 4, "id": "s1", "createdAt": 1, "isSeeded": false,
            },
            "inheritedEventCount": 0,
        }))
        .expect("reply"))),
    }));
    let link = routed_link(far);
    let cells = std::sync::Mutex::new(super::ProjectionState::default());
    super::handle_session_created(&link, &cells, br#"{"sessionId":"s1"}"#).expect("the seed push");
    // Refuse every projection update from here on (the registry dropped
    // the registration), then send a state-changing event.
    *far.reply.lock().expect("reply") = Err("session projection is not registered".to_owned());
    let write = serde_json::json!({
        "sessionId": "s1",
        "event": {
            "type": "todo/write", "seq": 3, "time": 3,
            "data": { "todos": [{ "content": "a", "status": "pending" }] },
        },
    });
    super::handle_session_event(&link, &cells, write.to_string().as_bytes())
        .expect("a refused push must not fail the session event lane");
}

/// The session-mirror listener folds every event into the four
/// cells and pushes only on change: a `todo/write` pushes the full
/// four-key map, an unrelated event pushes nothing, and the paired
/// `turn/start` clears the todo cell and pushes again.
#[test]
fn session_event_mirror_folds_incrementally_and_pushes_on_change() {
    let far: &'static FarSide = Box::leak(Box::new(FarSide {
        calls: std::sync::Mutex::new(Vec::new()),
        reply: std::sync::Mutex::new(Ok(b"null".to_vec())),
    }));
    let link = routed_link(far);
    let cells = std::sync::Mutex::new(super::ProjectionState::default());

    let write = serde_json::json!({
        "sessionId": "s1",
        "event": {
            "type": "todo/write",
            "seq": 1,
            "time": 1,
            "data": { "todos": [{ "content": "ship", "status": "pending" }] },
        },
    });
    super::handle_session_event(&link, &cells, write.to_string().as_bytes())
        .expect("the write folds");
    let updates: Vec<_> = far
        .calls
        .lock()
        .expect("calls")
        .iter()
        .filter(|entry| entry.1 == fr_wire::services::session_projections::METHOD_UPDATE)
        .cloned()
        .collect();
    assert_eq!(updates.len(), 1, "only the changed cell is pushed");
    for entry in &updates {
        assert_eq!(entry.2["id"], serde_json::json!("s1"));
        assert_eq!(entry.2["seq"], serde_json::json!(1));
    }

    let unrelated = serde_json::json!({
        "sessionId": "s1",
        "event": { "type": "assistant/message", "seq": 2, "time": 2, "data": {} },
    });
    super::handle_session_event(&link, &cells, unrelated.to_string().as_bytes())
        .expect("the unrelated event is a no-op");
    let updates = far
        .calls
        .lock()
        .expect("calls")
        .iter()
        .filter(|entry| entry.1 == fr_wire::services::session_projections::METHOD_UPDATE)
        .count();
    assert_eq!(updates, 1, "no change, no push");
    assert_eq!(
        cells
            .lock()
            .expect("cells")
            .cells_for("s1")
            .map(|cells| cells.todos.clone())
            .unwrap_or_default(),
        serde_json::json!([{ "content": "ship", "status": "pending" }])
    );

    let turn_start = serde_json::json!({
        "sessionId": "s1",
        "event": { "type": "turn/start", "seq": 3, "time": 3, "data": {} },
    });
    super::handle_session_event(&link, &cells, turn_start.to_string().as_bytes())
        .expect("the turn start folds");
    let updates = far
        .calls
        .lock()
        .expect("calls")
        .iter()
        .filter(|entry| entry.1 == fr_wire::services::session_projections::METHOD_UPDATE)
        .count();
    assert_eq!(updates, 2, "the clear pushes the changed cell again");
    assert_eq!(
        cells
            .lock()
            .expect("cells")
            .cells_for("s1")
            .map(|cells| cells.todos.clone())
            .unwrap_or_default(),
        serde_json::Value::Null
    );
}

/// Alternating sessions keep their own cell entries: switching back to
/// s1 must NOT re-run the seed pull (one `SESSION_READ` + cache seed per
/// message would be the single-slot regression, session.md item 11).
#[test]
fn alternating_sessions_do_not_reseed_the_whole_log() {
    let far: &'static FarSide = Box::leak(Box::new(FarSide {
        calls: std::sync::Mutex::new(Vec::new()),
        reply: std::sync::Mutex::new(Ok(b"null".to_vec())),
    }));
    let link = routed_link(far);
    let cells = std::sync::Mutex::new(super::ProjectionState::default());
    let event = |session: &str, seq: u64| {
        serde_json::json!({
            "sessionId": session,
            "event": {
                "type": "todo/write",
                "seq": seq,
                "time": seq,
                "data": { "todos": [{ "content": session, "status": "pending" }] },
            },
        })
        .to_string()
    };
    let count_reads = || {
        far.calls
            .lock()
            .expect("calls")
            .iter()
            .filter(|entry| {
                entry.0 == fr_wire::services::session_persistence::SERVICE_NAME
                    && entry.1 == fr_wire::services::session_persistence::METHOD_SESSION_READ
            })
            .count()
    };
    super::handle_session_event(&link, &cells, event("s1", 1).as_bytes()).expect("s1 first event");
    assert_eq!(count_reads(), 1, "the first contact seeds once");
    super::handle_session_event(&link, &cells, event("s2", 1).as_bytes()).expect("s2 first event");
    assert_eq!(count_reads(), 2, "s2 seeds on its own first contact");
    super::handle_session_event(&link, &cells, event("s1", 2).as_bytes()).expect("s1 second event");
    assert_eq!(
        count_reads(),
        2,
        "switching back to s1 must reuse its live cells (no reseed)"
    );
    let mut guard = cells.lock().expect("cells");
    assert_eq!(
        guard
            .cells_for("s1")
            .map(|cells| cells.todos.clone())
            .unwrap_or_default(),
        serde_json::json!([{ "content": "s1", "status": "pending" }])
    );
    assert_eq!(
        guard
            .cells_for("s2")
            .map(|cells| cells.todos.clone())
            .unwrap_or_default(),
        serde_json::json!([{ "content": "s2", "status": "pending" }])
    );
}

/// The fold's cross-plugin push runs with the cell mutex DROPPED: a
/// probe require that tries to lock the same state must succeed (a held
/// lock across the require would deadlock or, at minimum, serialize
/// every other session's folds — session.md gate finding deadlock-risk).
#[test]
fn session_event_push_runs_lock_free() {
    // Process-global probe: the require handler records whether the
    // state mutex was lockable at require time (a process-global flag
    // survives the vtable callback boundary).
    static LOCKABLE: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
    static HITS: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);

    struct ProbeHost {
        state: std::sync::Arc<std::sync::Mutex<super::ProjectionState>>,
    }
    unsafe extern "C" fn probe_require(
        host: *mut std::ffi::c_void,
        _service: *const u8,
        _service_len: usize,
        _method: u32,
        _in_data: *const u8,
        _in_len: usize,
        out: *mut u8,
        cap: usize,
        out_len: *mut usize,
    ) -> i32 {
        // SAFETY: the host handle is the leaked ProbeHost the test owns;
        // vtable callbacks run for the case's lifetime.
        let host = unsafe { &*(host.cast::<ProbeHost>()) };
        // try_lock: if the fold still holds the mutex here, the push is
        // inside the critical section (the defect).
        let lockable = host.state.try_lock().is_ok();
        // Every require must observe the mutex free; latch any failure.
        LOCKABLE.store(
            lockable && LOCKABLE.load(std::sync::atomic::Ordering::Acquire),
            std::sync::atomic::Ordering::Release,
        );
        HITS.fetch_add(1, std::sync::atomic::Ordering::Release);
        let payload = b"{}";
        if cap < payload.len() {
            return dougong_abi::STATUS_CAPACITY;
        }
        // SAFETY: cap >= payload.len() checked above; `out`/`out_len`
        // are valid host-owned writable slots per the vtable contract.
        unsafe {
            std::ptr::copy_nonoverlapping(payload.as_ptr(), out, payload.len());
            *out_len = payload.len();
        }
        dougong_abi::STATUS_OK
    }

    LOCKABLE.store(true, std::sync::atomic::Ordering::Release);
    HITS.store(0, std::sync::atomic::Ordering::Release);
    let state = std::sync::Arc::new(std::sync::Mutex::new(super::ProjectionState::default()));
    let probe = Box::leak(Box::new(ProbeHost {
        state: std::sync::Arc::clone(&state),
    }));
    let host = dougong_abi::HostExports {
        host_handle: std::ptr::from_mut(probe).cast::<std::ffi::c_void>(),
        require: probe_require,
        emit: loud_two_name,
        grant: loud_two_name,
        dispatch: loud_dispatch,
        realm_spawn: fr_wire::vtable::realm_stubs::spawn,
        realm_retire: fr_wire::vtable::realm_stubs::retire,
        realm_require: fr_wire::vtable::realm_stubs::require,
        ..fr_wire::vtable::inert_host_exports()
    };
    let link = super::HostLink::new(host);
    let write = serde_json::json!({
        "sessionId": "lockfree",
        "event": {
            "type": "todo/write",
            "seq": 1,
            "time": 1,
            "data": { "todos": [{ "content": "x", "status": "pending" }] },
        },
    });
    super::handle_session_event(&link, &state, write.to_string().as_bytes())
        .expect("the fold pushes");
    assert!(
        HITS.load(std::sync::atomic::Ordering::Acquire) > 0,
        "the fold must actually push through the require face"
    );
    assert!(
        LOCKABLE.load(std::sync::atomic::Ordering::Acquire),
        "every push require must run with the cell mutex released"
    );
}

/// The mirror listener fails closed on a malformed payload (the
/// contained listener-failure text names the event).
#[test]
fn session_event_mirror_rejects_a_malformed_payload() {
    let far: &'static FarSide = Box::leak(Box::new(FarSide {
        calls: std::sync::Mutex::new(Vec::new()),
        reply: std::sync::Mutex::new(Ok(b"null".to_vec())),
    }));
    let link = routed_link(far);
    let cells = std::sync::Mutex::new(super::ProjectionState::default());
    let error = super::handle_session_event(&link, &cells, b"not json").unwrap_err();
    assert!(
        error.contains("session/event payload is invalid"),
        "the refusal names the event: {error}"
    );
    assert!(
        far.calls.lock().expect("calls").is_empty(),
        "a malformed mirror never reaches the registry"
    );
}

/// The four per-event folds advance the cells exactly like the
/// fold endpoints' full-log replays: a plan command pair, a goal
/// change, and a question header all land incrementally.
#[test]
fn projection_cells_replay_the_full_log_one_event_at_a_time() {
    let log = [
        serde_json::json!({
            "type": "command/run",
            "seq": 1,
            "time": 1,
            "data": { "name": "plan", "args": "", "commandId": "c1" },
        }),
        serde_json::json!({
            "type": "command/done",
            "seq": 2,
            "time": 2,
            "data": { "commandId": "c1", "kind": "success" },
        }),
    ];
    let mut incremental = super::ProjectionCells::default();
    for event in &log {
        assert!(incremental.apply(event).any());
    }
    // The incremental replay equals the fold endpoint's full-log
    // replay (the serde rendering both sides push).
    let replayed = crate::plan_mode::fold(&serde_json::json!(log));
    assert_eq!(
        serde_json::to_value(&incremental.plan).expect("plan serde"),
        replayed
    );
}

/// The ensure leg routes through the fr-working-directory service
/// (the builtin-tools contract's cross-plugin seam clause): the
/// payload spells `{agent}` and the reply's `{cwd}` decodes.
#[test]
fn working_directory_seams_route_through_the_service() {
    let far: &'static FarSide = Box::leak(Box::new(FarSide {
        calls: std::sync::Mutex::new(Vec::new()),
        reply: std::sync::Mutex::new(Ok(br#"{"cwd":"/repo"}"#.to_vec())),
    }));
    let seams = routed_seams(far);
    let cwd = seams.working_directory_ensure("s1").expect("ensure");
    assert_eq!(cwd, "/repo");
    let calls = far.calls.lock().expect("calls");
    assert_eq!(calls.len(), 1);
    assert_eq!(calls[0].0, "working-directory");
    assert_eq!(
        calls[0].1,
        fr_wire::services::working_directory::METHOD_ENSURE
    );
    assert_eq!(calls[0].2, serde_json::json!({ "agent": "s1" }));
}

/// The set leg carries `{path}` and the `{"error": <text>}` refusal
/// detail carries the dsh text verbatim through the host's
/// prefixed require line.
#[test]
fn working_directory_seams_carry_refusal_texts() {
    let far: &'static FarSide = Box::leak(Box::new(FarSide {
        calls: std::sync::Mutex::new(Vec::new()),
        reply: std::sync::Mutex::new(Err(
            "require working-directory.2 failed with host status 2: {\"error\":\"working-directory: cd must not be empty\"}"
                .to_owned(),
        )),
    }));
    let seams = routed_seams(far);
    let error = seams.working_directory_set("s1", "").unwrap_err();
    assert_eq!(error, "working-directory: cd must not be empty");
    let calls = far.calls.lock().expect("calls");
    assert_eq!(calls.len(), 1);
    assert_eq!(calls[0].0, "working-directory");
    assert_eq!(calls[0].1, fr_wire::services::working_directory::METHOD_SET);
    assert_eq!(calls[0].2, serde_json::json!({ "agent": "s1", "path": "" }));
}
/// The inspect pair pins its registration rows with the gate on
/// (the 2026-11-29 preset-mode slice: the cordis preset row is now
/// honored by the executor's allow table, so the pair registers and
/// the preset restriction masks it per session; the honest
/// empty-registry semantics stay PRD 19.2 条 27). The list row rides
/// the generic read call card and the query row echoes its
/// three-name identity.
#[test]
fn cordis_inspect_registrations_pin_the_rows() {
    // The compile-time gate: the const pin rides the preset-mode
    // flip (the pair now registers unconditionally).
    const _: () = assert!(crate::inspect_tools::BAKED_CORDIS_INSPECT);
    let list = super::cordis_inspect_list_registration();
    assert_eq!(list["name"], serde_json::json!("cordis_inspect_list"));
    assert_eq!(
        list["description"],
        serde_json::json!(crate::catalog_gen::CORDIS_INSPECT_LIST_DESCRIPTION)
    );
    assert_eq!(
        list["presentCall"]["method"],
        serde_json::json!(crate::service::METHOD_INSPECT_LIST_PRESENT_CALL)
    );
    assert_eq!(
        crate::inspect_tools::present_call_list(),
        serde_json::json!({
            "card": "generic",
            "kind": "read",
            "title": "List Cordis Inspect Providers",
        })
    );
    for absent in [
        "isConcurrencySafe",
        "presentResult",
        "presentationMeta",
        "timeoutMs",
    ] {
        assert!(list.get(absent).is_none(), "{absent} stays absent");
    }
    let query = super::cordis_inspect_query_registration();
    assert_eq!(query["name"], serde_json::json!("cordis_inspect_query"));
    assert_eq!(
        query["parameters"],
        crate::schema::cordis_inspect_query_parameters()
    );
    assert_eq!(
        query["presentCall"]["method"],
        serde_json::json!(crate::service::METHOD_INSPECT_QUERY_PRESENT_CALL)
    );
    assert_eq!(
        crate::inspect_tools::present_call_query(&serde_json::json!({
            "platform": "host",
            "provider": "tools",
            "method": "schema",
        }))["title"],
        serde_json::json!("Query Cordis host tools.schema")
    );
}

/// The plugin-management row keeps its registration reachable
/// with the baked gate off (the Q16f-A ruling): the partial face
/// carries the catalog identity, the string output schema, and
/// the generic management card.
#[test]
fn plugin_manager_registration_pins_the_row() {
    const _: () = assert!(!crate::plugin_manager_tools::BAKED_PLUGIN_MANAGER);
    let row = super::plugin_manager_registration();
    assert_eq!(row["name"], serde_json::json!("plugin_manager"));
    assert_eq!(
        row["description"],
        serde_json::json!(crate::catalog_gen::PLUGIN_MANAGER_DESCRIPTION)
    );
    assert_eq!(
        row["parameters"],
        crate::schema::plugin_manager_parameters()
    );
    assert_eq!(
        row["output"]["schema"],
        serde_json::json!({ "type": "string" })
    );
    assert!(row.get("presentResult").is_none());
    assert!(row.get("presentationMeta").is_none());
    assert!(row.get("isConcurrencySafe").is_none());
    assert!(row.get("timeoutMs").is_none());
    assert_eq!(
        row["presentCall"]["method"],
        serde_json::json!(crate::service::METHOD_PLUGIN_MANAGER_PRESENT_CALL)
    );
    assert_eq!(
        crate::plugin_manager_tools::present_call(&serde_json::json!({
            "action": "list_plugins",
        })),
        serde_json::json!({
            "card": "generic",
            "title": "Manage profile plugins",
            "kind": "read",
            "rawInput": { "action": "list_plugins" },
        })
    );
}

/// The workspace-dependencies row keeps its registration
/// reachable with the baked gate off (the Q16f-E ruling): the
/// row carries the catalog identity and the generic read card,
/// and the tool config gate refuses relative paths.
#[test]
fn load_workspace_dependencies_registration_pins_the_row() {
    const _: () = assert!(!crate::wsd_tools::BAKED_WORKSPACE_DEPENDENCIES);
    let row = super::load_workspace_dependencies_registration();
    assert_eq!(
        row["name"],
        serde_json::json!("load_workspace_dependencies")
    );
    assert_eq!(
        row["description"],
        serde_json::json!(crate::catalog_gen::LOAD_WORKSPACE_DEPENDENCIES_DESCRIPTION)
    );
    assert_eq!(
        row["parameters"],
        crate::schema::load_workspace_dependencies_parameters()
    );
    assert_eq!(
        row["presentCall"]["method"],
        serde_json::json!(crate::service::METHOD_WSD_PRESENT_CALL)
    );
    assert_eq!(
        crate::wsd_tools::WorkspaceDependenciesTool::present_call(),
        serde_json::json!({
            "card": "generic",
            "title": "Load workspace dependencies",
            "kind": "read",
        })
    );
    assert_eq!(
        crate::wsd_tools::WorkspaceDependenciesTool::new("relative", None).unwrap_err(),
        "workspace dependencies: source and root must be absolute paths"
    );
    for absent in [
        "isConcurrencySafe",
        "presentResult",
        "presentationMeta",
        "timeoutMs",
    ] {
        assert!(row.get(absent).is_none(), "{absent} stays absent");
    }
}

/// The two web registration rows carry the full faces (the dsh
/// `tool-web` registration: parallel scheduling, the catalog
/// descriptions, the service-route faces, and the configured budgets).
#[test]
fn web_registrations_pin_the_full_faces() {
    let search = super::web_search_registration(60_000.0);
    assert_eq!(search["name"], serde_json::json!("web_search"));
    assert_eq!(
        search["description"],
        serde_json::json!(crate::catalog_gen::WEB_SEARCH_DESCRIPTION)
    );
    assert_eq!(search["parameters"], crate::schema::web_search_parameters());
    assert_eq!(
        search["output"]["schema"],
        crate::schema::web_search_output_schema()
    );
    assert_eq!(
        search["output"]["render"]["method"],
        serde_json::json!(crate::service::METHOD_WEB_SEARCH_RENDER)
    );
    assert_eq!(
        search["output"]["presentationMeta"]["method"],
        serde_json::json!(crate::service::METHOD_WEB_SEARCH_PRESENTATION_META)
    );
    assert_eq!(
        search["execute"]["method"],
        serde_json::json!(crate::service::METHOD_WEB_SEARCH_EXECUTE)
    );
    assert_eq!(
        search["presentCall"]["method"],
        serde_json::json!(crate::service::METHOD_WEB_SEARCH_PRESENT_CALL)
    );
    assert_eq!(
        search["presentResult"]["method"],
        serde_json::json!(crate::service::METHOD_WEB_SEARCH_PRESENT_RESULT)
    );
    assert_eq!(search["isConcurrencySafe"], serde_json::json!(true));
    assert_eq!(search["timeoutMs"], serde_json::json!(60_000.0));
    // The presentation family (the pending call's search card and
    // the completed call's web card).
    assert_eq!(
        crate::web_tools::present_search_call(&serde_json::json!({
            "queries": ["a"],
        }))["kind"],
        serde_json::json!("search")
    );
    assert_eq!(
        crate::web_tools::present_search_result(
            &serde_json::json!({ "queries": ["a"] }),
            &serde_json::json!({
                "isError": false,
                "meta": { "sources": [], "truncated": false },
            }),
        )
        .expect("the search card")["card"],
        serde_json::json!("web")
    );
    let fetch = super::web_fetch_registration(30_000.0);
    assert_eq!(fetch["name"], serde_json::json!("web_fetch"));
    assert_eq!(
        fetch["description"],
        serde_json::json!(crate::catalog_gen::WEB_FETCH_DESCRIPTION)
    );
    assert_eq!(fetch["parameters"], crate::schema::web_fetch_parameters());
    assert_eq!(
        fetch["output"]["schema"],
        crate::schema::web_fetch_output_schema()
    );
    assert_eq!(
        fetch["output"]["render"]["method"],
        serde_json::json!(crate::service::METHOD_WEB_FETCH_RENDER)
    );
    assert_eq!(
        fetch["output"]["presentationMeta"]["method"],
        serde_json::json!(crate::service::METHOD_WEB_FETCH_PRESENTATION_META)
    );
    assert_eq!(
        fetch["execute"]["method"],
        serde_json::json!(crate::service::METHOD_WEB_FETCH_EXECUTE)
    );
    assert_eq!(
        fetch["presentCall"]["method"],
        serde_json::json!(crate::service::METHOD_WEB_FETCH_PRESENT_CALL)
    );
    assert_eq!(
        fetch["presentResult"]["method"],
        serde_json::json!(crate::service::METHOD_WEB_FETCH_PRESENT_RESULT)
    );
    assert_eq!(fetch["isConcurrencySafe"], serde_json::json!(true));
    assert_eq!(fetch["timeoutMs"], serde_json::json!(30_000.0));
    assert_eq!(
        crate::web_tools::present_fetch_call(&serde_json::json!({ "url": "https://a.test" }))["kind"],
        serde_json::json!("fetch")
    );
    assert_eq!(
        crate::web_tools::present_fetch_result(
            &serde_json::json!({ "url": "https://a.test" }),
            &serde_json::json!({
                "isError": false,
                "meta": { "url": "https://a.test", "statusCode": 200, "truncated": false },
            }),
        )
        .expect("the fetch card")["card"],
        serde_json::json!("web")
    );
}

/// The row config drives the web registrations: `tool-web.search`
/// removes `web_search` while `tool-web.fetch` keeps `web_fetch`, and
/// each enabled registration carries its configured timeout budget.
#[test]
fn web_registration_gates_and_budgets_follow_the_row_config() {
    let config = crate::web_config::WebConfig::parse(&serde_json::json!({
        "tool-web": {
            "search": false,
            "fetch": true,
            "fetch-timeout-ms": 45_000,
            "search-timeout-ms": 60_000,
        },
    }))
    .expect("row config parses");
    let far: &'static FarSide = Box::leak(Box::new(FarSide {
        calls: std::sync::Mutex::new(Vec::new()),
        reply: std::sync::Mutex::new(Ok(b"null".to_vec())),
    }));
    super::register_tools(
        &routed_link(far),
        true,
        true,
        &config,
        &crate::terminal_tools::TerminalConfig::default(),
    )
    .expect("registers");
    let recorded: Vec<(String, u32, Value)> = {
        let calls = far.calls.lock().expect("calls");
        calls.clone()
    };
    let registrations: Vec<&Value> = recorded
        .iter()
        .filter(|(service, method, _)| {
            service == fr_wire::services::tools::SERVICE_NAME
                && *method == fr_wire::services::tools::METHOD_REGISTER
        })
        .map(|(_, _, payload)| payload)
        .collect();
    assert!(
        registrations
            .iter()
            .all(|payload| payload["name"] != serde_json::json!("web_search")),
        "tool-web.search=false must omit web_search"
    );
    let fetch = registrations
        .iter()
        .find(|payload| payload["name"] == serde_json::json!("web_fetch"))
        .expect("web_fetch stays registered");
    assert_eq!(fetch["timeoutMs"], serde_json::json!(45_000.0));
}

/// The web provider sections reach the provider resolvers: a
/// `web-fetch-http` timeout beyond the allowed ceiling refuses the
/// runtime construction, proving the section is not ignored.
#[test]
fn build_web_runtime_reads_the_provider_config_sections() {
    let config = crate::web_config::WebConfig {
        fetch_http: serde_json::json!({ "timeout-ms": 2_147_483_648u64 }),
        ..crate::web_config::WebConfig::default()
    };
    assert!(
        super::build_web_runtime(&config).is_none(),
        "the web-fetch-http section must be resolved"
    );
    let valid = crate::web_config::WebConfig {
        fetch_http: serde_json::json!({ "timeout-ms": 12_000 }),
        ..crate::web_config::WebConfig::default()
    };
    super::build_web_runtime(&valid).expect("a valid web-fetch-http section builds");
}

/// The twelve tool sections ride the dsh orders and their verbatim
/// texts: the bash order opens the 1000-3000 tool band, the pwsh
/// twin sits ten above it, the fs trio rides the dsh
/// read/write/edit orders, the discovery pair rides the glob/grep
/// orders, the jobs guidance rides the `TOOL_JOBS` order (one
/// section serving the three controls), the goal guidance rides
/// the `TOOL_GOAL` order with its threshold-composed text, and the
/// session-query guidance rides the `TOOL_SESSION_QUERY` order (one
/// section serving the five tools; the builtin-tools contract's
/// section clause; the write and grep texts carry the composed
/// conditional tails), and the web pair rides the `TOOL_WEB_SEARCH`/
/// `TOOL_WEB_FETCH` orders with the fetch-variant search text. The
/// count pins the absences too: the image
/// tool, the opt-in editor, and the whole-list snapshot tool
/// register no section (the dsh sources inject no systemPrompt; the
/// Q16b-4A, Q16b-5A, and Q16c batch-2 rulings).
#[test]
#[expect(
    clippy::too_many_lines,
    reason = "the pin mirrors the twelve dsh sections one anchor per section; splitting it would hide the band correspondence"
)]
fn prompt_sections_pin_the_twelve_tools() {
    let sections = super::prompt_sections();
    assert_eq!(sections.len(), 13);
    assert!(
        sections.iter().all(|(name, _, _, _)| !name.contains("todo")
            && !name.contains("image")
            && !name.contains("schedule")
            && !name.contains("ask-user")
            && !name.contains("exit-plan")
            && !name.contains("skill")),
        "the section-free tools stay absent (the dsh truth; the Q16b-4A, Q16b-5A, Q16c batch-2, Q16c batch-0 schedule, Q16d-4A ask/exit, and Q16f batch-2 skill rulings)"
    );
    let jobs = sections
        .iter()
        .find(|(name, _, _, _)| name == "tool:jobs")
        .expect("the jobs section registers");
    assert_eq!(jobs.1, 1600.0);
    assert!(
        jobs.2
            .starts_with("Track every background job id you start."),
        "{}",
        jobs.2
    );
    assert!(
        jobs.2.contains("do not busy-poll or sleep on one"),
        "{}",
        jobs.2
    );
    assert!(
        jobs.2
            .ends_with("and job_kill jobs that stopped mattering."),
        "{}",
        jobs.2
    );
    let goal = sections
        .iter()
        .find(|(name, _, _, _)| name == "tool:goal")
        .expect("the goal section registers");
    assert_eq!(goal.1, 2400.0);
    assert!(
        goal.2
            .starts_with("create_goal may infer goal intent from a direct human request"),
        "{}",
        goal.2
    );
    assert!(
        goal.2.contains("at least 3 consecutive goal rounds"),
        "{}",
        goal.2
    );
    assert!(
        goal.2.ends_with("or useful remaining work is not blocked."),
        "{}",
        goal.2
    );
    // The threshold interpolation rides the extracted template: a
    // synthetic threshold swaps exactly the number.
    let tuned = crate::schema::goal_section_text(7);
    assert!(
        tuned.contains("at least 7 consecutive goal rounds")
            && !tuned.contains("at least 3 consecutive goal rounds"),
        "{tuned}"
    );
    let session_query = sections
        .iter()
        .find(|(name, _, _, _)| name == "tool:session-query")
        .expect("the session-query section registers");
    assert_eq!(session_query.1, 2300.0);
    assert!(
        session_query
            .2
            .starts_with("Use session_search to find relevant work from prior sessions,"),
        "{}",
        session_query.2
    );
    assert!(
        session_query
            .2
            .contains("Search results are cursor-free and workspace-scoped."),
        "{}",
        session_query.2
    );
    assert!(
        session_query
            .2
            .ends_with("when you need lineage, relationships, or exact data."),
        "{}",
        session_query.2
    );
    assert_eq!(sections[0].0, "tool:bash");
    assert_eq!(sections[0].1, 1000.0);
    assert!(
        sections[0].2.starts_with("Check the [exit code: N] marker"),
        "{}",
        sections[0].2
    );
    assert_eq!(sections[1].0, "tool:pwsh");
    assert_eq!(sections[1].1, 1010.0);
    assert!(
        sections[1]
            .2
            .starts_with("Non-zero exits are reported as `[exit code: N]` markers"),
        "{}",
        sections[1].2
    );
    assert_eq!(sections[2].0, "tool:read");
    assert_eq!(sections[2].1, 1100.0);
    assert!(
        sections[2]
            .2
            .starts_with("Use the read tool — not shell commands like cat"),
        "{}",
        sections[2].2
    );
    assert_eq!(sections[3].0, "tool:write");
    assert_eq!(sections[3].1, 1200.0);
    assert!(
        sections[3]
            .2
            .ends_with("and prefer edit for targeted changes."),
        "{}",
        sections[3].2
    );
    assert_eq!(sections[4].0, "tool:edit");
    assert_eq!(sections[4].1, 1300.0);
    assert!(
        sections[4].2.starts_with("Read a file before editing it"),
        "{}",
        sections[4].2
    );
    assert_eq!(sections[5].0, "tool:glob");
    assert_eq!(sections[5].1, 1400.0);
    assert!(
        sections[5]
            .2
            .starts_with("Use the glob tool — not shell find"),
        "{}",
        sections[5].2
    );
    assert_eq!(sections[6].0, "tool:grep");
    assert_eq!(sections[6].1, 1500.0);
    assert!(
        sections[6]
            .2
            .ends_with("Use read on a matched file when you need surrounding context."),
        "{}",
        sections[6].2
    );
    for (name, order, _, _) in sections {
        assert!(name.starts_with("tool:"));
        assert!((1000.0..=3000.0).contains(&order));
    }
}

/// The two web sections ride their dsh orders with the variant
/// texts: the search text recommends `web_fetch` while the fetch
/// tool shares the composition and falls back to the snippets
/// variant otherwise; the fetch text is the one verbatim guidance.
#[test]
fn web_sections_carry_the_variant_texts() {
    let both = super::prompt_sections_with(super::SectionGates {
        terminals: true,
        web: super::WebSection::Both,
    });
    let search = both
        .iter()
        .find(|(name, _, _, _)| name == "tool:web_search")
        .expect("the search section registers");
    assert_eq!(search.1, 2000.0);
    assert_eq!(search.2, crate::catalog_gen::WEB_SEARCH_SECTION_TEXTS[0]);
    let fetch = both
        .iter()
        .find(|(name, _, _, _)| name == "tool:web_fetch")
        .expect("the fetch section registers");
    assert_eq!(fetch.1, 2100.0);
    assert_eq!(fetch.2, crate::catalog_gen::WEB_FETCH_SECTION_TEXT);
    let search_only = super::prompt_sections_with(super::SectionGates {
        terminals: true,
        web: super::WebSection::SearchOnly,
    });
    let fallback = search_only
        .iter()
        .find(|(name, _, _, _)| name == "tool:web_search")
        .expect("the search section registers without fetch");
    assert_eq!(fallback.2, crate::catalog_gen::WEB_SEARCH_SECTION_TEXTS[1]);
    assert!(
        search_only
            .iter()
            .all(|(name, _, _, _)| name != "tool:web_fetch"),
        "the fetch section stays absent while disabled"
    );
    let fetch_only = super::prompt_sections_with(super::SectionGates {
        terminals: false,
        web: super::WebSection::FetchOnly,
    });
    assert!(
        fetch_only
            .iter()
            .any(|(name, _, _, _)| name == "tool:web_fetch"),
        "the fetch section registers when only web_fetch is enabled"
    );
    assert!(
        fetch_only
            .iter()
            .all(|(name, _, _, _)| name != "tool:web_search"),
        "the search section stays absent while disabled"
    );
    let none = super::prompt_sections_with(super::SectionGates {
        terminals: false,
        web: super::WebSection::None,
    });
    assert!(
        none.iter()
            .all(|(name, _, _, _)| !name.starts_with("tool:web_")),
        "no web section registers when both tools are disabled"
    );
}

/// The `tool:pty` section joins with the terminal family: the
/// shipped default carries it (the family registers in every
/// bundle), the disabled gate drops it, and the enabled face pins
/// the dsh `TOOL_PTY` order 1700 and the extracted text anchors.
#[test]
fn pty_section_registers_only_when_enabled() {
    assert!(
        super::prompt_sections()
            .iter()
            .any(|(name, _, _, _)| name == "tool:pty"),
        "the default composition carries the pty section"
    );
    let disabled = super::prompt_sections_with(super::SectionGates {
        terminals: false,
        web: super::WebSection::Both,
    });
    assert!(
        disabled.iter().all(|(name, _, _, _)| name != "tool:pty"),
        "the disabled gate drops the pty section"
    );
    assert_eq!(disabled.len(), 12);
    let enabled = super::prompt_sections_with(super::SectionGates {
        terminals: true,
        web: super::WebSection::Both,
    });
    assert_eq!(enabled.len(), 13);
    let pty = enabled
        .iter()
        .find(|(name, _, _, _)| name == "tool:pty")
        .expect("the pty section registers when the family is enabled");
    assert_eq!(pty.1, 1700.0);
    assert!(
        pty.2
            .starts_with("Use a terminal session only when work needs persistent terminal state"),
        "{}",
        pty.2
    );
    assert!(
        pty.2.ends_with(
            "An inferred_idle or timeout result does not prove the foreground command exited."
        ),
        "{}",
        pty.2
    );
}

#[test]
fn plan_mode_boundary_flush_serves_without_pending_selection() {
    let host: &'static SetupHost = Box::leak(Box::new(SetupHost {
        watches: std::sync::Mutex::new(Vec::new()),
        requires: std::sync::Mutex::new(Vec::new()),
        fail_method: std::sync::Mutex::new(None),
        replies: std::sync::Mutex::new(std::collections::BTreeMap::new()),
    }));
    let Some(state) = super::BuiltinState::try_new(Some(setup_link(host))) else {
        panic!("the setup must succeed");
    };
    let reply = super::serve_plan_mode(
        &state,
        fr_wire::services::plan_mode::METHOD_PRE_STEP_BOUNDARY,
        br#"{"agent":"s1"}"#,
    )
    .expect("the boundary flush serves");
    let parsed: Value = serde_json::from_slice(&reply).expect("json");
    assert_eq!(parsed["message"], Value::Null);
    let raw = Box::into_raw(Box::new(state)).cast::<std::ffi::c_void>();
    // SAFETY: the raw handle came from `try_new` and is torn down once.
    unsafe { super::teardown(raw) };
}

/// The descriptor declares the two completion-notice events, the
/// session-mirror events, and the disposal edge with their dispatch ids
/// (the fr-agent-loop listen-map judgment), and the event ids stay
/// paired with the on-event dispatch constants.
#[test]
fn descriptor_declares_the_notice_events() {
    let parsed: serde_json::Value =
        serde_json::from_str(super::DESCRIPTOR).expect("descriptor json");
    assert_eq!(
        parsed["listen"],
        serde_json::json!({
            "job/settled": 1,
            "agent/inbox/claimed": 2,
            "session/event-projection": 3,
            "session/created": 4,
            "session/disposed": 6,
        })
    );
    assert_eq!(super::EV_JOB_SETTLED, 1);
    assert_eq!(super::EV_INBOX_CLAIMED, 2);
    assert_eq!(super::EV_SESSION_EVENT, 3);
    assert_eq!(super::EV_SESSION_CREATED, 4);
    assert_eq!(super::EVENT_JOB_SETTLED, "job/settled");
    assert_eq!(super::EVENT_INBOX_CLAIMED, "agent/inbox/claimed");
    assert_eq!(
        super::EVENT_SESSION_EVENT,
        fr_wire::services::events::EVENT_SESSION
    );
    // The provided-service face: the skill pre-step seam is the
    // sixth provide row (the 16f batch-2 service band).
    assert_eq!(
        parsed["provide"],
        serde_json::json!([
            "builtin-tools",
            "fs",
            "user-questions",
            "plan-mode",
            "goals",
            "session-query",
            "skills"
        ])
    );
    // The consumed-service face: the projection-cache push/seed face
    // rides a declared inject (an undeclared require is rejected by
    // the kernel's grant gate, which silently starved the producer
    // side of the projection cache).
    assert_eq!(
        parsed["inject"],
        serde_json::json!([
            "tools",
            "shell",
            "jobs",
            "sandbox-policy",
            "approval",
            "session-persistence",
            "system-prompt",
            "subprocess",
            "attachments",
            "llm",
            "session-projections",
            "session-projection-cache",
            "storage-domain",
            "terminals",
            "working-directory"
        ])
    );
}

/// The `skill` registration row pins the catalog description and
/// the three fr endpoints (the Q97-A full-shape judgment).
#[test]
fn skill_registration_pins_the_row() {
    let row = super::skill_registration();
    assert_eq!(row["name"], serde_json::json!("skill"));
    assert_eq!(
        row["description"],
        serde_json::json!(crate::catalog_gen::SKILL_DESCRIPTION)
    );
    assert_eq!(row["parameters"], crate::schema::skill_parameters());
    assert_eq!(
        row["output"]["schema"],
        crate::schema::skill_output_schema()
    );
    assert_eq!(
        row["output"]["render"],
        serde_json::json!({
            "service": crate::service::SERVICE_NAME,
            "method": crate::service::METHOD_SKILL_RENDER,
        })
    );
    assert_eq!(
        row["execute"],
        serde_json::json!({
            "service": crate::service::SERVICE_NAME,
            "method": crate::service::METHOD_SKILL_EXECUTE,
        })
    );
    assert_eq!(
        row["presentCall"],
        serde_json::json!({
            "service": crate::service::SERVICE_NAME,
            "method": crate::service::METHOD_SKILL_PRESENT_CALL,
        })
    );
}
/// The `skill` row carries no concurrency flag (the fr-tools
/// fail-closed exclusive default applies, the Q94-A tool-pipeline
/// carrier) and the presentation is the read family (dsh
/// `presentCall`).
#[test]
fn skill_row_defaults_to_exclusive_with_read_presentation() {
    let row = super::skill_registration();
    assert!(
        row.get("isConcurrencySafe").is_none(),
        "no concurrency flag: the fail-closed exclusive applies"
    );
    let view = crate::skill_tools::present_call(&serde_json::json!({ "name": "pdf" }));
    assert_eq!(view["card"], serde_json::json!("generic"));
    assert_eq!(view["kind"], serde_json::json!("read"));
}

/// A fake host whose cache service performs a real `Cache::write`, so
/// the turn/end path is proven end to end: the registrant's request
/// reaches the cache and a checkpoint record lands in storage.
struct CacheFar {
    cache: std::sync::Arc<fr_session_projection_cache::Cache>,
}

struct CacheStorage {
    stored: std::sync::Arc<std::sync::Mutex<Option<serde_json::Value>>>,
}

impl fr_session_projection_cache::StorageSeam for CacheStorage {
    fn get(&self, _key: &str) -> Result<Option<serde_json::Value>, String> {
        Ok(self.stored.lock().expect("lock").clone())
    }

    fn put(&self, _key: &str, value: serde_json::Value) -> Result<(), String> {
        *self.stored.lock().expect("lock") = Some(value);
        Ok(())
    }
}

struct CacheProjections;

impl fr_session_projection_cache::ProjectionsSeam for CacheProjections {
    fn checkpoint(&self, _id: &str) -> Result<serde_json::Value, String> {
        Ok(serde_json::json!({"todos": {"ver": 2, "seq": 1, "val": []}}))
    }

    fn hydrate(
        &self,
        _id: &str,
        _rows: serde_json::Value,
        _header: serde_json::Value,
        _inherited_event_count: u64,
        _events: Vec<serde_json::Value>,
    ) -> Result<serde_json::Value, String> {
        Ok(serde_json::json!({"rows": {}, "asOfSeq": -1}))
    }

    fn view(
        &self,
        _rows: serde_json::Value,
        _keys: Option<Vec<String>>,
    ) -> Result<serde_json::Value, String> {
        Ok(serde_json::json!({"values": {}, "asOfSeq": -1}))
    }
}

struct CacheSessions;

impl fr_session_projection_cache::SessionSeam for CacheSessions {
    fn view(&self, _id: &str) -> Result<Option<fr_session_projection_cache::SessionView>, String> {
        Ok(Some(fr_session_projection_cache::SessionView {
            header: serde_json::json!({
                "version": 4, "id": "s1", "createdAt": 1, "isSeeded": false,
            }),
            inherited_event_count: 0,
        }))
    }
}

unsafe extern "C" fn cache_require(
    host: *mut std::ffi::c_void,
    service: *const u8,
    service_len: usize,
    method: u32,
    in_data: *const u8,
    in_len: usize,
    out: *mut u8,
    cap: usize,
    out_len: *mut usize,
) -> i32 {
    // SAFETY: the handle is the leaked CacheFar the test owns.
    let far = unsafe { &*host.cast::<CacheFar>() };
    // SAFETY: service_len bytes readable per the host contract.
    let service = unsafe { fr_host_link::read_host_slice(service, service_len) };
    let service = std::str::from_utf8(service).expect("service utf8");
    let payload: Value = if in_len == 0 || in_data.is_null() {
        Value::Null
    } else {
        // SAFETY: in_len nonzero bytes readable per the host contract.
        serde_json::from_slice(unsafe { fr_host_link::read_host_slice(in_data, in_len) })
            .expect("payload JSON")
    };
    let reply = match (service, method) {
        ("session-persistence", 9) => Ok(serde_json::json!({
            "header": {"version": 4, "id": "s1", "createdAt": 1, "isSeeded": false},
            "inheritedEventCount": 0,
        })),
        ("session-projection-cache", 5) => Ok(serde_json::json!({"rows": {}})),
        ("session-projection-cache", 3) => {
            let id = payload
                .get("id")
                .and_then(Value::as_str)
                .unwrap_or_default();
            far.cache
                .write(id)
                .map(|()| serde_json::json!({"ok": true}))
        }
        _ => Ok(Value::Null),
    };
    match reply {
        Ok(value) => {
            let bytes = serde_json::to_vec(&value).expect("reply");
            if bytes.len() > cap {
                return dougong_abi::STATUS_CAPACITY;
            }
            // SAFETY: host buffer contract.
            unsafe {
                std::ptr::copy_nonoverlapping(bytes.as_ptr(), out, bytes.len());
                *out_len = bytes.len();
            }
            dougong_abi::STATUS_OK
        }
        Err(message) => {
            let n = message.len().min(cap);
            // SAFETY: host buffer contract.
            unsafe {
                std::ptr::copy_nonoverlapping(message.as_ptr(), out, n);
                *out_len = n;
            }
            dougong_abi::STATUS_FAILED
        }
    }
}

#[test]
fn turn_end_reaches_a_durable_checkpoint_record() {
    let stored = std::sync::Arc::new(std::sync::Mutex::new(None));
    let cache = std::sync::Arc::new(fr_session_projection_cache::Cache::new(
        std::sync::Arc::new(CacheStorage {
            stored: std::sync::Arc::clone(&stored),
        }),
        std::sync::Arc::new(CacheProjections),
        std::sync::Arc::new(super::projection_cache_tests::CacheSessionData),
        std::sync::Arc::new(CacheSessions),
    ));
    let far: &'static CacheFar = Box::leak(Box::new(CacheFar { cache }));
    let exports = dougong_abi::HostExports {
        host_handle: std::ptr::from_ref(far)
            .cast_mut()
            .cast::<std::ffi::c_void>(),
        require: cache_require,
        emit: loud_two_name,
        grant: loud_two_name,
        dispatch: loud_dispatch,
        realm_spawn: fr_wire::vtable::realm_stubs::spawn,
        realm_retire: fr_wire::vtable::realm_stubs::retire,
        realm_require: fr_wire::vtable::realm_stubs::require,
        ..fr_wire::vtable::inert_host_exports()
    };
    let link = super::HostLink::new(exports);
    let cells = std::sync::Mutex::new(super::ProjectionState::default());
    let end = serde_json::json!({
        "sessionId": "s1",
        "event": {
            "type": "turn/end", "seq": 5, "time": 5,
            "data": { "turn": 1, "reason": { "kind": "completed" } },
        },
    });
    super::handle_session_event(&link, &cells, end.to_string().as_bytes()).expect("the turn end");
    let record = stored
        .lock()
        .expect("lock")
        .clone()
        .expect("the checkpoint record");
    assert_eq!(record["identity"]["formatVersion"], 4);
    assert_eq!(record["rows"]["todos"]["ver"], 2);
    assert_eq!(record["rows"]["todos"]["seq"], 1);
}

/// One persisted cold-read reply naming one continued call (the
/// answer validation folds over this).
fn continued_log(calls: &[(&str, &str)]) -> Vec<u8> {
    let mut rows = Vec::new();
    for (call_id, q1) in calls {
        let call_id = (*call_id).to_owned();
        let q1 = (*q1).to_owned();
        rows.push(serde_json::json!({
            "type": "tool/ptc-dispatch",
            "seq": i64::try_from(rows.len()).unwrap_or(0),
            "time": i64::try_from(rows.len()).unwrap_or(0) + 1,
            "data": {
                "name": "ask_user_question",
                "isError": false,
                "subCallId": call_id,
                "arguments": {
                    "questions": [
                        {"id": "q1", "question": q1},
                        {"id": "q2", "question": "second?"},
                    ],
                },
                "content": [{"type": "text", "text": "{\"pending\":true}"}],
            },
        }));
    }
    serde_json::json!({
        "log": {"inheritedEventCount": 0, "events": rows},
    })
    .to_string()
    .into_bytes()
}

#[test]
fn serve_goals_completes_a_current_goal() {
    let host: &'static SetupHost = Box::leak(Box::new(SetupHost {
        watches: std::sync::Mutex::new(Vec::new()),
        requires: std::sync::Mutex::new(Vec::new()),
        fail_method: std::sync::Mutex::new(None),
        replies: std::sync::Mutex::new(std::collections::BTreeMap::new()),
    }));
    host.replies.lock().expect("replies").insert(
        (
            fr_wire::services::session_persistence::SERVICE_NAME.to_owned(),
            fr_wire::services::session_persistence::METHOD_SESSION_READ,
        ),
        serde_json::json!({
            "header": {"id": "s1"},
            "inheritedEventCount": 0,
            "events": [],
        })
        .to_string()
        .into_bytes(),
    );
    let Some(state) = super::BuiltinState::try_new(Some(setup_link(host))) else {
        panic!("the setup must succeed");
    };
    // The goals service dispatches through the real GoalService; a
    // complete over a missing goal answers the domain refusal.
    let payload = serde_json::json!({
        "agent": "s1",
        "id": "goal-missing",
        "revision": 1,
    })
    .to_string();
    let reply = super::serve_goal(
        &state,
        fr_wire::services::goals::METHOD_COMPLETE,
        payload.as_bytes(),
    )
    .expect("the complete arm serves");
    let reply: Value = serde_json::from_slice(&reply).expect("json");
    assert_eq!(
        reply["error"]["code"], "GOAL_NOT_FOUND",
        "a missing goal refuses with the dsh domain code: {reply}"
    );
}

#[test]
fn serve_user_questions_answer_steers_reply_message_for_continued_call() {
    let host: &'static SetupHost = Box::leak(Box::new(SetupHost {
        watches: std::sync::Mutex::new(Vec::new()),
        requires: std::sync::Mutex::new(Vec::new()),
        fail_method: std::sync::Mutex::new(None),
        replies: std::sync::Mutex::new(std::collections::BTreeMap::from([
            (
                (
                    fr_wire::services::session_persistence::SERVICE_NAME.to_owned(),
                    fr_wire::services::session_persistence::METHOD_PERSISTED_COLD_READ,
                ),
                continued_log(&[("c1", "first?")]),
            ),
            (
                (
                    fr_wire::services::agent::SERVICE_NAME.to_owned(),
                    fr_wire::services::agent::METHOD_STEER,
                ),
                b"{}".to_vec(),
            ),
        ])),
    }));
    let Some(state) = super::BuiltinState::try_new(Some(setup_link(host))) else {
        panic!("the setup must succeed");
    };
    let payload = serde_json::json!({
        "agent": "s1",
        "callId": "c1",
        "answer": {
            "answers": [
                {"id": "q1", "selected": ["yes"]},
                {"id": "q2", "selected": []},
            ],
        },
    })
    .to_string();
    let reply =
        super::serve_user_questions_answer(&state, payload.as_bytes()).expect("the answer serves");
    let reply: Value = serde_json::from_slice(&reply).expect("json");
    assert_eq!(
        reply["answered"],
        json!(true),
        "the continued call answers: {reply}"
    );
    // The steer carried the user-question-reply message verbatim.
    assert!(
        host.requires
            .lock()
            .expect("requires")
            .iter()
            .any(|(service, method)| {
                service == &fr_wire::services::agent::SERVICE_NAME.to_owned()
                    && *method == fr_wire::services::agent::METHOD_STEER
            }),
        "the reply message steered into the agent"
    );
    // The BAD_ANSWER arm: a batch missing q2 refuses with the dsh text.
    host.replies.lock().expect("replies").remove(&(
        fr_wire::services::agent::SERVICE_NAME.to_owned(),
        fr_wire::services::agent::METHOD_STEER,
    ));
    let partial = serde_json::json!({
        "agent": "s1",
        "callId": "c1",
        "answer": {"answers": [{"id": "q1", "selected": ["yes"]}]},
    })
    .to_string();
    let refused =
        super::serve_user_questions_answer(&state, partial.as_bytes()).expect("the refusal serves");
    let refused: Value = serde_json::from_slice(&refused).expect("json");
    assert_eq!(refused["error"]["code"], "BAD_ANSWER");
    assert!(
        refused["error"]["message"]
            .as_str()
            .is_some_and(|text| text.contains("must name each of its 2 questions exactly once")),
        "the dsh text verbatim: {refused}"
    );
}

#[test]
fn serve_user_questions_answer_unknown_call_and_duplicate_reply() {
    // An unknown callId answers false (the dsh find arm), not an error.
    let host: &'static SetupHost = Box::leak(Box::new(SetupHost {
        watches: std::sync::Mutex::new(Vec::new()),
        requires: std::sync::Mutex::new(Vec::new()),
        fail_method: std::sync::Mutex::new(None),
        replies: std::sync::Mutex::new(std::collections::BTreeMap::from([(
            (
                fr_wire::services::session_persistence::SERVICE_NAME.to_owned(),
                fr_wire::services::session_persistence::METHOD_PERSISTED_COLD_READ,
            ),
            // The continued row the duplicate windows read against.
            continued_log(&[("c1", "first?")]),
        )])),
    }));
    let Some(state) = super::BuiltinState::try_new(Some(setup_link(host))) else {
        panic!("the setup must succeed");
    };
    let payload = serde_json::json!({
        "agent": "s1",
        "callId": "gone",
        "answer": {"answers": []},
    })
    .to_string();
    let reply = super::serve_user_questions_answer(&state, payload.as_bytes())
        .expect("the unknown arm serves");
    let reply: Value = serde_json::from_slice(&reply).expect("json");
    assert_eq!(reply["answered"], json!(false));

    // An accepted steer queues the reply: a second answer in the
    // window before the message lands refuses with REPLY_QUEUED.
    // (The continued row comes from the same cold read; the queue
    // insert happened after the steer in the accept test's shape.)
    let payload = serde_json::json!({
        "agent": "s1",
        "callId": "c1",
        "answer": {
            "answers": [
                {"id": "q1", "selected": ["yes"]},
                {"id": "q2", "selected": []},
            ],
        },
    })
    .to_string();
    state
        .queued_replies
        .lock()
        .expect("queued replies lock")
        .insert(("s1".to_owned(), "c1".to_owned()));
    let reply = super::serve_user_questions_answer(&state, payload.as_bytes())
        .expect("the duplicate arm serves");
    let reply: Value = serde_json::from_slice(&reply).expect("json");
    assert_eq!(reply["error"]["code"], "REPLY_QUEUED");

    // A landed reply retires the queue row: the next answer walks the
    // find arm and answers false (the call is settled).
    host.replies
        .lock()
        .expect("replies")
        .insert(
            (
                fr_wire::services::session_persistence::SERVICE_NAME.to_owned(),
                fr_wire::services::session_persistence::METHOD_PERSISTED_COLD_READ,
            ),
            serde_json::json!({
                "log": {
                    "inheritedEventCount": 0,
                    "events": [{
                        "type": "user/message",
                        "seq": 0,
                        "time": 1,
                        "data": {
                            "source": {"kind": "user-question-reply", "callId": "c1", "outcome": "answered"},
                            "content": [{"type": "text", "text": "{}"}],
                        },
                    }],
                },
            })
            .to_string()
            .into_bytes(),
        );
    let reply = super::serve_user_questions_answer(&state, payload.as_bytes())
        .expect("the retired arm serves");
    let reply: Value = serde_json::from_slice(&reply).expect("json");
    assert_eq!(reply["answered"], json!(false));
}
#[test]
fn serve_user_questions_wait_status_answers_the_wait_document() {
    // A call with no wait answers a null wait document.
    let host: &'static SetupHost = Box::leak(Box::new(SetupHost {
        watches: std::sync::Mutex::new(Vec::new()),
        requires: std::sync::Mutex::new(Vec::new()),
        fail_method: std::sync::Mutex::new(None),
        replies: std::sync::Mutex::new(std::collections::BTreeMap::new()),
    }));
    let Some(state) = super::BuiltinState::try_new(Some(setup_link(host))) else {
        panic!("the setup must succeed");
    };
    let payload = serde_json::json!({"agent": "s1", "callId": "c1"}).to_string();
    let reply = super::serve_user_questions_wait_status(&state, payload.as_bytes())
        .expect("the status read serves");
    let reply: Value = serde_json::from_slice(&reply).expect("json");
    assert_eq!(reply["wait"], Value::Null, "a wait-less call reads null");

    // A registered live wait reads its deadline and the open state.
    let wait = crate::user_questions::TimedQuestionWait::new(
        crate::user_questions::epoch_ms() + 5_000,
        false,
        None,
    );
    let registered =
        state
            .tools()
            .interactions()
            .questions
            .register("s1", "c1", std::sync::Arc::clone(&wait));
    let _ = registered;
    let reply = super::serve_user_questions_wait_status(&state, payload.as_bytes())
        .expect("the status read serves");
    let reply: Value = serde_json::from_slice(&reply).expect("json");
    assert_eq!(reply["wait"]["settled"], json!(false));
    assert!(reply["wait"]["deadlineMs"].as_u64().is_some());
    assert_eq!(reply["wait"]["deadlineMs"], json!(wait.deadline_ms()));

    // The settled wait reads settled.
    wait.close(crate::user_questions::UserQuestionError::aborted());
    let reply = super::serve_user_questions_wait_status(&state, payload.as_bytes())
        .expect("the status read serves");
    let reply: Value = serde_json::from_slice(&reply).expect("json");
    assert_eq!(reply["wait"]["settled"], json!(true));
}
