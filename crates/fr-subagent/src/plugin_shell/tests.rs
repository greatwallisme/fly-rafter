use super::{RowConfig, provider_for, wire};

#[test]
fn row_config_requires_a_provider_name() {
    for (bytes, expected) in [
        (br#"{"provider":"spawn"}"#.as_slice(), "spawn"),
        (br#"{"provider":"fork"}"#.as_slice(), "fork"),
        (br#"{"provider":"acp"}"#.as_slice(), "acp"),
    ] {
        assert_eq!(
            RowConfig::parse(bytes).expect("the provider name").provider,
            expected
        );
    }
    for bytes in [
        b"".as_slice(),
        b"null".as_slice(),
        b"{}".as_slice(),
        br#"{"provider":""}"#.as_slice(),
        br#"{"provider":7}"#.as_slice(),
    ] {
        assert!(RowConfig::parse(bytes).is_err(), "{bytes:?}");
    }
    // The depth policy: absent reads the host default, an integer is
    // the explicit cap, and `provider-managed` leaves it to the
    // provider (Q1A).
    assert_eq!(
        RowConfig::parse(br#"{"provider":"spawn"}"#)
            .expect("the default depth")
            .tool_depth,
        crate::manager::ConfiguredDepth::HostDefault
    );
    assert_eq!(
        RowConfig::parse(br#"{"provider":"acp","max-depth":3}"#)
            .expect("the numeric depth")
            .tool_depth,
        crate::manager::ConfiguredDepth::Numeric(3)
    );
    assert_eq!(
        RowConfig::parse(br#"{"provider":"acp","max-depth":"provider-managed"}"#)
            .expect("the provider-managed depth")
            .tool_depth,
        crate::manager::ConfiguredDepth::ProviderManaged
    );
    for bytes in [
        br#"{"provider":"spawn","max-depth":"managed"}"#.as_slice(),
        br#"{"provider":"spawn","max-depth":-1}"#.as_slice(),
        br#"{"provider":"spawn","max-depth":1.5}"#.as_slice(),
    ] {
        assert!(RowConfig::parse(bytes).is_err(), "{bytes:?}");
    }
    // The advisory model-selection switch defaults off.
    assert!(
        !RowConfig::parse(br#"{"provider":"spawn"}"#)
            .expect("the default switch")
            .model_selection
    );
    assert!(
        RowConfig::parse(br#"{"provider":"spawn","model-selection":true}"#)
            .expect("the enabled switch")
            .model_selection
    );
    assert!(
        RowConfig::parse(br#"{"provider":"spawn","model-selection":"yes"}"#).is_err(),
        "a non-boolean switch refuses"
    );
    // An explicit null is the rail's "key omitted" spelling, so it
    // shares the absent-key arm instead of refusing.
    assert_eq!(
        RowConfig::parse(br#"{"provider":"spawn","max-depth":null}"#)
            .expect("an explicit null depth")
            .tool_depth,
        crate::manager::ConfiguredDepth::HostDefault
    );
}

/// The two keys the row reader used to ignore: the model-facing tool
/// name and the live-child cap. The regression this pins: both were
/// hard-coded, so a patch naming either had no effect.
#[test]
fn the_row_config_carries_the_tool_name_and_live_cap() {
    let row = RowConfig::parse(
        br#"{"provider":"spawn","tool-name":"other_delegate","max-active-subagents":2}"#,
    )
    .expect("row config");
    assert_eq!(row.tool_name, "other_delegate");
    assert_eq!(row.max_active, 2);
    // The registration specs follow the configured name (the tool the
    // model sees and the depth context that names it).
    let spec = crate::tools::DelegationSpec {
        name: &row.tool_name,
        fork: false,
        inherits_parent_context: false,
        continuable: true,
        model_selection: false,
        model_discovery: false,
        preset_choices: None,
        preset_default: None,
    };
    let specs = crate::tools::tool_registration_specs(&spec, "subagent_fork", true, false);
    let names: Vec<&str> = specs
        .iter()
        .filter_map(|spec| spec.get("name").and_then(serde_json::Value::as_str))
        .collect();
    assert_eq!(names[0], "other_delegate");
    // Absent keys keep the defaults; a malformed value refuses.
    let default = RowConfig::parse(br#"{"provider":"spawn"}"#).expect("defaults");
    assert_eq!(default.tool_name, "subagent");
    assert_eq!(default.max_active, 8);
    for bytes in [
        br#"{"provider":"spawn","tool-name":""}"#.as_slice(),
        br#"{"provider":"spawn","tool-name":7}"#.as_slice(),
        br#"{"provider":"spawn","max-active-subagents":0}"#.as_slice(),
        br#"{"provider":"spawn","max-active-subagents":"many"}"#.as_slice(),
    ] {
        assert!(RowConfig::parse(bytes).is_err(), "{bytes:?}");
    }
}

#[test]
fn default_provider_selects_the_subagent_tool() {
    assert_eq!(
        provider_for(wire::METHOD_SUBAGENT_TOOL_EXECUTE, "fork"),
        "fork"
    );
    assert_eq!(
        provider_for(wire::METHOD_SUBAGENT_TOOL_EXECUTE, "spawn"),
        "spawn"
    );
    assert_eq!(
        provider_for(wire::METHOD_SUBAGENT_FORK_TOOL_EXECUTE, "spawn"),
        "fork",
        "the fork twin keeps its fixed provider"
    );
}

#[test]
fn the_delegation_start_body_carries_the_resolved_depth_cap() {
    // dsh reads `resolveMaxDepth(config.maxDepth)` into the start
    // request; a numeric policy must appear as `request.maxDepth`,
    // and `provider-managed` (None) must omit the key so the provider
    // owns enforcement. The cap previously reached only the
    // depth-context text, so a `max-depth: 0` row still delegated.
    let args = serde_json::json!({ "prompt": "p", "description": "d" });
    let body = super::tools_face::delegation_start_body(&super::tools_face::DelegationStart {
        provider: "spawn",
        caller: "parent-1",
        args: &args,
        prompt: "p",
        description: "d",
        max_depth: Some(2),
        agent_preset: None,
        route: &crate::manager::ChildRoute::default(),
        clear_inherited_effort: false,
    });
    assert_eq!(body["provider"], "spawn");
    assert_eq!(body["label"], "d");
    assert_eq!(body["request"]["parentId"], "parent-1");
    assert_eq!(body["request"]["maxDepth"], 2);

    let managed = super::tools_face::delegation_start_body(&super::tools_face::DelegationStart {
        provider: "acp",
        caller: "parent-1",
        args: &args,
        prompt: "p",
        description: "d",
        max_depth: None,
        agent_preset: None,
        route: &crate::manager::ChildRoute::default(),
        clear_inherited_effort: false,
    });
    assert!(
        managed["request"].get("maxDepth").is_none(),
        "provider-managed omits the cap: {managed}"
    );
    // The 0.4 tool takes no cwd argument: the manager resolves the
    // parent's directory; the requested name rides the body top level.
    let with_name = serde_json::json!({
        "prompt": "p", "description": "d", "name": "reviewer", "cwd": "/work",
    });
    let body = super::tools_face::delegation_start_body(&super::tools_face::DelegationStart {
        provider: "spawn",
        caller: "p-1",
        args: &with_name,
        prompt: "p",
        description: "d",
        max_depth: Some(1),
        agent_preset: Some("reviewer"),
        route: &crate::manager::ChildRoute::default(),
        clear_inherited_effort: false,
    });
    assert_eq!(body["name"], "reviewer");
    assert!(body["request"].get("cwd").is_none(), "{body}");
}

#[test]
fn a_malformed_max_depth_refuses_at_the_start_decode() {
    // The start decode runs before any provider lookup, so the
    // shell's fake host is never reached. `Value::as_u64` answered
    // `None` for each of these, which the old decode read as "no
    // cap" — the delegation then ran unlimited (dsh throws the
    // `assertSubagentMaxDepth` TypeError instead).
    let state = test_shell();
    for value in [
        serde_json::json!(1.5),
        serde_json::json!(-1),
        serde_json::json!(9_007_199_254_740_992_u64),
    ] {
        let payload = serde_json::json!({
            "provider": "spawn",
            "label": "task",
            "request": {
                "parentId": "parent-1",
                "prompt": [{ "type": "text", "text": "the task" }],
                "maxDepth": value,
            },
        });
        let error = state
            .runtime
            .start(&payload)
            .expect_err("a malformed cap refuses");
        assert_eq!(error.code, "BAD_REQUEST", "for {value}");
        assert_eq!(
            error.message, "subagent maxDepth must be a non-negative safe integer",
            "for {value}"
        );
    }
}

#[test]
fn list_agents_tool_execute_unwraps_the_pipeline_frame() {
    // The tools pipeline's execute frame is `{call:{agent,arguments}}`;
    // the listing arm unwraps the same frame and answers the 0.4
    // capacity + agents object under the value arm.
    let (seams, manager) = crate::manager_tests::harness(crate::manager::Config {
        max_depth: 1,
        max_active: 8,
    });
    crate::manager_tests::parent_fixture(&seams);
    let child = manager
        .start_local(&crate::manager_tests::spawn_request("research"))
        .expect("the child starts");
    let state = shell_over_manager(manager);
    let reply = state
        .serve(
            wire::METHOD_LIST_AGENTS_TOOL_EXECUTE,
            br#"{"call":{"agent":"parent-1","arguments":{}}}"#,
        )
        .expect("the listing answers over the real pipeline frame");
    let parsed: serde_json::Value = serde_json::from_slice(&reply).expect("the reply is JSON");
    assert_eq!(parsed["value"]["running"], 1);
    assert_eq!(parsed["value"]["limit"], 8);
    assert_eq!(
        parsed["value"]["agents"],
        serde_json::json!([
            { "name": "lead", "status": "inactive", "description": "root agent" },
            { "name": child.name, "status": "inactive", "description": "research" },
        ])
    );
    assert!(
        parsed.get("text").is_none(),
        "the body value is the capacity object, not a rendered text object"
    );

    // A frame without the call wrapper refuses with the same shape
    // the other tool arms use.
    let error = state
        .serve(wire::METHOD_LIST_AGENTS_TOOL_EXECUTE, br#"{"agent":"x"}"#)
        .expect_err("a frame without call refuses");
    assert!(
        error.contains("requires call"),
        "the refusal names the missing frame: {error}"
    );
}

/// One shell over a real manager fixture (the fake seams back the
/// runtime faces the listing arm reads).
fn shell_over_manager(manager: crate::manager::Manager) -> super::ShellState {
    let outbound = super::Outbound::new(fake_host_answering(b"{}", dougong_abi::STATUS_OK));
    let runtime = super::Runtime::new(
        manager,
        crate::manager::ConfiguredDepth::HostDefault,
        false,
        false,
        crate::model_selection::ModelSelectionSettings::default(),
    );
    super::ShellState {
        runtime,
        default_provider: "spawn".to_owned(),
        tool_depth: crate::manager::ConfiguredDepth::HostDefault,
        outbound,
        default_tool_name: "subagent".to_owned(),
        max_active: 8,
        model_discovery: false,
        delegation_tool_names: vec!["subagent".to_owned(), "subagent_fork".to_owned()],
        agent_preset: None,
        allowed_agent_presets: None,
        model_selection: false,
        agent_options: crate::manager::ChildRoute::default(),
        archive_pending: std::sync::Mutex::new(None),
    }
}

/// A refused session read must not be read as "depth zero": with a
/// zero cap that reading prints "current 0, maximum 0", telling a model
/// that cannot delegate that it is exactly at its limit for no reason.
/// An answered read at the same cap still speaks, so the silence is
/// tied to the refusal rather than to the cap.
#[test]
fn the_depth_context_distinguishes_a_refused_read_from_depth_zero() {
    let at = |shell: &super::ShellState, context: serde_json::Value| {
        let request = serde_json::to_vec(&context).expect("the request encodes");
        let reply = shell
            .serve(wire::METHOD_CONTEXT_DEPTH_TEXT, &request)
            .expect("the context provider answers");
        serde_json::from_slice::<serde_json::Value>(&reply).expect("the reply is JSON")
    };
    let observation = br#"{"source":"live","inheritedEventCount":0,"events":[]}"#;
    // Each fixture installs its answer in the shared vtable slot, so
    // build and query one before the next is constructed.
    let refused = shell_over_observation_with_statuses(
        observation,
        dougong_abi::STATUS_FAILED,
        crate::manager::ConfiguredDepth::Numeric(0),
    );
    assert_eq!(
        at(&refused, serde_json::json!({ "sessionId": "child-1" })),
        serde_json::json!(""),
        "a refused read must not announce 'maximum 0'"
    );
    drop(refused);
    let answered = shell_over_observation_with_statuses(
        observation,
        dougong_abi::STATUS_OK,
        crate::manager::ConfiguredDepth::Numeric(0),
    );
    assert_eq!(
        at(&answered, serde_json::json!({ "sessionId": "child-1" })),
        serde_json::json!(
            "Delegation depth for `subagent`: current 0, maximum 0, remaining levels 0. \
                 Do not call `subagent` at this depth; carry out the work directly."
        ),
        "an answered read at the zero cap still speaks"
    );
    // An absent session id is the quiet dsh arm (no diagnostic, no text).
    assert_eq!(
        at(&answered, serde_json::json!({})),
        serde_json::json!(""),
        "no session id is quiet"
    );
}

#[test]
fn list_agents_render_projects_the_entries_into_dsh_lines() {
    // The render endpoint consumes the execute arm's capacity +
    // agents object and answers one text block (dsh `render`).
    let state = test_shell();
    let reply = state
        .serve(
            wire::METHOD_LIST_AGENTS_TOOL_RENDER,
            br#"{"args":{},"value":{"running":0,"limit":8,"agents":[]}}"#,
        )
        .expect("the empty listing renders");
    let parsed: serde_json::Value = serde_json::from_slice(&reply).expect("the reply is JSON");
    assert_eq!(
        parsed,
        serde_json::json!([{ "type": "text", "text": "Subagent capacity: running=0, limit=8" }])
    );

    let frame = serde_json::json!({
        "args": {},
        "value": {
            "running": 1,
            "limit": 8,
            "agents": [
                { "name": "lead", "status": "inactive", "description": "root agent" },
                { "name": "reviewer", "status": "running", "description": "research" },
                { "name": "reviewer/checker", "status": "corrupt" },
            ],
        },
    });
    let reply = state
        .serve(
            wire::METHOD_LIST_AGENTS_TOOL_RENDER,
            &serde_json::to_vec(&frame).expect("the frame encodes"),
        )
        .expect("the listing renders");
    let parsed: serde_json::Value = serde_json::from_slice(&reply).expect("the reply is JSON");
    assert_eq!(
        parsed[0]["text"],
        serde_json::json!(
            "Subagent capacity: running=1, limit=8\n\
                 lead [inactive] — root agent\n\
                 reviewer [running] — research\n\
                 reviewer/checker [corrupt]"
        )
    );
}

/// One shell over a fake host vtable: every service require answers
/// an empty session observation (the listing's only seam call).
fn test_shell() -> super::ShellState {
    shell_over_observation_with_status(
        br#"{"source":"live","inheritedEventCount":0,"events":[]}"#,
        dougong_abi::STATUS_OK,
    )
}

/// One shell whose session-observation require answers `observation`
/// with the given host status (a non-OK status scripts a refused read).
fn shell_over_observation_with_status(
    observation: &'static [u8],
    status: i32,
) -> super::ShellState {
    shell_over_observation_with_statuses(
        observation,
        status,
        crate::manager::ConfiguredDepth::HostDefault,
    )
}

/// As [`shell_over_observation_with_status`], with an explicit depth
/// policy so a cap can be scripted.
fn shell_over_observation_with_statuses(
    observation: &'static [u8],
    status: i32,
    tool_depth: crate::manager::ConfiguredDepth,
) -> super::ShellState {
    let outbound = super::Outbound::new(fake_host_answering(observation, status));
    let seams: std::sync::Arc<dyn crate::manager::Seams> =
        std::sync::Arc::new(super::WireSeams::new(outbound));
    let manager = crate::manager::Manager::new(
        seams,
        crate::manager::Config {
            max_depth: 1,
            max_active: 8,
        },
    );
    let runtime = crate::runtime::Runtime::new(
        manager,
        tool_depth,
        false,
        false,
        crate::model_selection::ModelSelectionSettings::default(),
    );
    super::ShellState {
        runtime,
        default_provider: "spawn".to_owned(),
        tool_depth,
        outbound,
        default_tool_name: "subagent".to_owned(),
        max_active: 8,
        model_discovery: false,
        delegation_tool_names: vec!["subagent".to_owned(), "subagent_fork".to_owned()],
        agent_preset: None,
        allowed_agent_presets: None,
        model_selection: false,
        agent_options: crate::manager::ChildRoute::default(),
        archive_pending: std::sync::Mutex::new(None),
    }
}

// The answer a `fake_host_answering` fixture serves from its
// `extern "C"` entry (which cannot capture): the observation bytes and
// the host status, installed per fixture construction.
thread_local! {
    static ANSWER: std::cell::RefCell<Option<(&'static [u8], i32)>> =
        const { std::cell::RefCell::new(None) };
}

/// A fake host whose session require answers `observation` with
/// `status` and whose other entries are inert no-ops.
pub(super) fn fake_host_answering(
    observation: &'static [u8],
    status: i32,
) -> dougong_abi::HostExports {
    // The extern "C" entry cannot capture; the answer rides a thread-local
    // slot the shell installs for the lifetime of this fixture.
    ANSWER.with(|slot| *slot.borrow_mut() = Some((observation, status)));
    #[allow(
        clippy::items_after_statements,
        reason = "the fixture entry reads the thread-local installed above"
    )]
    unsafe extern "C" fn fake_require(
        _host: *mut std::os::raw::c_void,
        _service: *const u8,
        _service_len: usize,
        _method: u32,
        _in_data: *const u8,
        _in_len: usize,
        out_buf: *mut u8,
        cap: usize,
        out_len: *mut usize,
    ) -> i32 {
        let (observation, status) = ANSWER.with(|slot| {
            slot.borrow()
                .map(|answer| (answer.0, answer.1))
                .unwrap_or((&[], dougong_abi::STATUS_FAILED))
        });
        let written = observation.len().min(cap);
        // SAFETY: the caller-owned buffer contract guarantees `cap`
        // writable bytes at `out_buf` and a valid `out_len` slot, and
        // `written <= cap` bounds both writes.
        unsafe {
            std::ptr::copy_nonoverlapping(observation.as_ptr(), out_buf, written);
            *out_len = written;
        }
        status
    }

    dougong_abi::HostExports {
        host_handle: std::ptr::null_mut(),
        require: fake_require,
        emit: fake_noop_emit,
        grant: fake_noop_grant,
        dispatch: fake_noop_dispatch,
        realm_spawn: fr_wire::vtable::realm_stubs::spawn,
        realm_retire: fr_wire::vtable::realm_stubs::retire,
        realm_require: fr_wire::vtable::realm_stubs::require,
        realm_audit: fr_wire::vtable::realm_stubs::audit,
        ..fr_wire::vtable::inert_host_exports()
    }
}

unsafe extern "C" fn fake_noop_emit(
    _host: *mut std::os::raw::c_void,
    _event: *const u8,
    _event_len: usize,
    _payload: *const u8,
    _payload_len: usize,
) -> i32 {
    dougong_abi::STATUS_OK
}

unsafe extern "C" fn fake_noop_grant(
    _host: *mut std::os::raw::c_void,
    _target_service: *const u8,
    _target_service_len: usize,
    _granted_service: *const u8,
    _granted_service_len: usize,
) -> i32 {
    dougong_abi::STATUS_OK
}

unsafe extern "C" fn fake_noop_dispatch(
    _host: *mut std::os::raw::c_void,
    _event: *const u8,
    _event_len: usize,
    _mode: u32,
    _payload: *const u8,
    _payload_len: usize,
    _out_buf: *mut u8,
    _cap: usize,
    _out_len: *mut usize,
) -> i32 {
    dougong_abi::STATUS_OK
}

fn dispatch_archive_event(
    state: &super::ShellState,
    event: u32,
    payload: &[u8],
    next_available: u32,
) -> (i32, Vec<u8>) {
    let handle = std::ptr::from_ref(state)
        .cast_mut()
        .cast::<std::ffi::c_void>();
    let mut out = vec![0_u8; 4096];
    let mut len = 0_usize;
    // SAFETY: the handle is the live test state; buffers follow the ABI contract.
    let status = unsafe {
        super::on_event(
            handle,
            event,
            1,
            payload.as_ptr(),
            payload.len(),
            next_available,
            out.as_mut_ptr(),
            out.len(),
            &raw mut len,
        )
    };
    out.truncate(len);
    (status, out)
}

fn dispatch_archive_next(state: &super::ShellState, event: u32, chain: &[u8]) -> (i32, Vec<u8>) {
    let handle = std::ptr::from_ref(state)
        .cast_mut()
        .cast::<std::ffi::c_void>();
    let mut out = vec![0_u8; 4096];
    let mut len = 0_usize;
    // SAFETY: the handle is the live test state; buffers follow the ABI contract.
    let status = unsafe {
        super::on_next(
            handle,
            event,
            dougong_abi::STATUS_OK,
            chain.as_ptr(),
            chain.len(),
            out.as_mut_ptr(),
            out.len(),
            &raw mut len,
        )
    };
    out.truncate(len);
    (status, out)
}

#[test]
fn archive_listeners_dispatch_through_the_shell_entry() {
    use dougong_abi::{STATUS_DEFERRED, STATUS_FAILED, STATUS_OK};
    use serde_json::{Value, json};

    let (seams, manager) = crate::manager_tests::harness(crate::manager::Config {
        max_depth: 1,
        max_active: 8,
    });
    crate::manager_tests::parent_fixture(&seams);
    seams.script(
        "child",
        json!({"delegationDepth": 1, "origin": "subagent", "parentSession": "parent-1"}),
        0,
        Vec::new(),
    );
    seams
        .live
        .lock()
        .expect("live lock")
        .insert("child".to_owned());
    seams.set_status("child", "running");
    seams.set_projection(
        "child",
        "subagent",
        json!({"mode": "continuable", "label": "worker", "seq": 1}),
    );
    let shell = shell_over_manager(manager);
    let activity_event = super::archive_events::EVENT_ARCHIVE_ACTIVITY_ID;

    let (status, reply) =
        dispatch_archive_event(&shell, activity_event, br#"{"sessionId":"parent-1"}"#, 1);
    assert_eq!(status, STATUS_DEFERRED);
    assert_eq!(reply, Vec::<u8>::new());
    let (status, reply) = dispatch_archive_next(&shell, activity_event, br#"[{"kind":"probe"}]"#);
    assert_eq!(status, STATUS_OK);
    let value: Value = serde_json::from_slice(&reply).expect("activity reply");
    assert_eq!(
        value,
        json!([
            { "kind": "subagent", "items": [{ "id": "child", "label": "worker" }] },
            { "kind": "probe" }
        ])
    );

    let stop_event = super::archive_events::EVENT_ARCHIVE_STOP_ID;
    let (status, reply) =
        dispatch_archive_event(&shell, stop_event, br#"{"sessionIds":["parent-1"]}"#, 0);
    assert_eq!(status, STATUS_OK);
    assert_eq!(reply, b"{}");
    assert!(
        seams
            .cancels()
            .contains(&("child".to_owned(), json!({"kind": "parent"}), false))
    );

    let (status, _) = dispatch_archive_event(&shell, stop_event, br#"{"sessionIds":"nope"}"#, 0);
    assert_eq!(status, STATUS_FAILED);

    seams
        .archived
        .lock()
        .expect("archived lock")
        .push("parent-1".to_owned());
    let (status, reply) = dispatch_archive_event(
        &shell,
        super::archive_events::EVENT_PRE_STEP_ID,
        br#"{"sessionId":"child"}"#,
        1,
    );
    assert_eq!(status, STATUS_OK);
    assert_eq!(reply, br#"{"kind":"reject"}"#);
}

#[test]
fn descriptor_declares_archive_listeners() {
    let parsed: serde_json::Value =
        serde_json::from_slice(super::DESCRIPTOR).expect("descriptor json");
    let listen = parsed["listen"].as_object().expect("listen map");
    for event in [
        "agent/status",
        "agent/error",
        "tools/result",
        "subagents/external-settled",
        "agent/pre-step",
        "workspace/session-activity",
        "workspace/session-stop",
    ] {
        assert!(listen.contains_key(event), "missing {event}: {listen:?}");
    }
    let mut ids: Vec<u64> = listen
        .values()
        .filter_map(serde_json::Value::as_u64)
        .collect();
    ids.sort_unstable();
    ids.dedup();
    assert_eq!(
        ids.len(),
        listen.len(),
        "listen ids must be unique: {listen:?}"
    );
}
