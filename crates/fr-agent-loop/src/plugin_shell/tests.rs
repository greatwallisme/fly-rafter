use super::{
    CancelCause, InboundCommand, LifecycleArm, METHOD_CANCEL, METHOD_CREATE,
    METHOD_CREATE_FROM_DATA, METHOD_DESCRIBE, METHOD_DISPOSE, METHOD_FOLLOWUP, METHOD_INBOX_MUTATE,
    METHOD_INJECT, METHOD_LIVE, METHOD_LIVE_SET, METHOD_MAINTENANCE_BEGIN, METHOD_MAINTENANCE_END,
    METHOD_MAINTENANCE_POLL, METHOD_REALM_ADOPT, METHOD_RESUME, METHOD_SEND, METHOD_SET_OPTIONS,
    METHOD_STATUS, METHOD_STEER, PLUGIN_NAME, SessionMap, ShellState, dispatch, dispatch_lifecycle,
    dispatch_routed, handle_chunk_ready, handle_tools_settled, parent_lifecycle_arm,
    realm_adopt_handshake, session_mailbox, shutdown_and_join,
};
use crate::driver::AgentOptions;
use crate::inbox::InboxTarget;
use crate::outbound::Outbound;
use crate::realm_parent::Role;
use dougong_abi::{HostExports, STATUS_FAILED, STATUS_OK, write_out};
use fr_wire::message::Message;
use std::collections::HashMap;
use std::ffi::c_void;
use std::sync::{Arc, Mutex};

// Quiet test doubles so tests can build a vtable without a host.
unsafe extern "C" fn quiet_require(
    _host: *mut c_void,
    _service: *const u8,
    _service_len: usize,
    _method: u32,
    _in_data: *const u8,
    _in_len: usize,
    _out_buf: *mut u8,
    _cap: usize,
    _out_len: *mut usize,
) -> i32 {
    STATUS_OK
}

unsafe extern "C" fn quiet_emit(
    _host: *mut c_void,
    _event: *const u8,
    _event_len: usize,
    _payload: *const u8,
    _payload_len: usize,
) -> i32 {
    STATUS_OK
}

/// One quiet outbound seam for shell-state constructions that never
/// make outbound calls.
fn quiet_outbound() -> Outbound {
    Outbound::new(HostExports {
        grant: crate::outbound::quiet_grant,
        dispatch: crate::outbound::noop_dispatch,
        host_handle: std::ptr::null_mut(),
        require: quiet_require,
        emit: quiet_emit,
        realm_spawn: fr_wire::vtable::realm_stubs::spawn,
        realm_retire: fr_wire::vtable::realm_stubs::retire,
        realm_require: fr_wire::vtable::realm_stubs::require,
        ..fr_wire::vtable::inert_host_exports()
    })
}

fn empty_map() -> SessionMap {
    SessionMap::new(quiet_outbound())
}

/// A non-waking injection (dsh `inject`) must still wake a driver that
/// is already parked, or the queued command is never consumed: the
/// status query keeps folding it into `Running`, so the headless
/// completion fence never resolves and the run hangs to its timeout.
/// The wake must not open a turn — `apply_commands` splices the inbox
/// and the loop parks again, which is the dsh "never initiates driver
/// activity" contract.
#[test]
fn a_non_waking_injection_wakes_a_parked_driver() {
    use std::sync::Arc;
    use std::sync::mpsc;
    use std::time::Duration;

    let map = empty_map();
    let mailbox = session_mailbox(&map, "s1");
    let (entered_tx, entered_rx) = mpsc::channel::<()>();
    let (woke_tx, woke_rx) = mpsc::channel::<()>();
    let waiter = Arc::clone(&mailbox);
    let handle = std::thread::spawn(move || {
        entered_tx.send(()).expect("entered");
        waiter.wait_idle();
        woke_tx.send(()).expect("woke");
    });

    // The waiter latches "about to park"; a short sleep lets it reach
    // the condvar. Without the sleep the enqueue could land first and
    // the predicate would return without ever parking — an arm the
    // test must not accept as proof of the wake.
    entered_rx.recv().expect("waiter started");
    std::thread::sleep(Duration::from_millis(100));
    assert!(
        woke_rx.try_recv().is_err(),
        "the waiter must still be parked before the enqueue"
    );

    mailbox.enqueue(InboundCommand::Input {
        target: InboxTarget::NextStep,
        message: user_message("injected"),
        wakeup: false,
    });
    woke_rx
        .recv_timeout(Duration::from_secs(2))
        .expect("a non-waking injection wakes the parked driver");
    handle.join().expect("waiter joins");

    let drained = mailbox.drain_commands();
    assert_eq!(drained.len(), 1, "the command is queued for the driver");
    assert!(matches!(
        &drained[0],
        InboundCommand::Input { wakeup: false, .. }
    ));
}

fn user_message(text: &str) -> Message {
    serde_json::from_value(serde_json::json!({
        "role": "user",
        "id": format!("msg-{text}"),
        "content": [{ "type": "text", "text": text }],
        "source": { "kind": "user" },
    }))
    .expect("fixture message")
}

fn input_payload(message_text: &str) -> serde_json::Value {
    serde_json::json!({
        "sessionId": "s1",
        "message": {
            "role": "user",
            "id": format!("msg-{message_text}"),
            "content": [{ "type": "text", "text": message_text }],
            "source": { "kind": "user" },
        },
    })
}

// --- The projection registrations (the 2026-11-12 assembly-gap
// fix): a recording vtable drives the real `setup` and pins the two
// REGISTER payloads plus the fold-call grant.

/// One recording host: grants and requires land here; every require
/// answers the empty-object JSON reply.
struct SetupRecording {
    grants: Mutex<Vec<(String, String)>>,
    requires: Mutex<Vec<(String, u32, Vec<u8>)>>,
}

impl SetupRecording {
    fn new() -> Self {
        Self {
            grants: Mutex::new(Vec::new()),
            requires: Mutex::new(Vec::new()),
        }
    }
}

unsafe extern "C" fn recording_require(
    host: *mut c_void,
    service: *const u8,
    service_len: usize,
    method: u32,
    in_data: *const u8,
    in_len: usize,
    out_buf: *mut u8,
    cap: usize,
    out_len: *mut usize,
) -> i32 {
    // SAFETY: the handle aliases the test-owned fake.
    let recording = unsafe { &*(host.cast::<SetupRecording>()) };
    // SAFETY: both slices are readable for their lengths per the
    // vtable contract.
    let service =
        unsafe { std::str::from_utf8(fr_host_link::read_host_slice(service, service_len)) }
            .unwrap_or_default()
            .to_owned();
    // SAFETY: the payload slice is readable for `in_len` bytes per
    // the vtable contract.
    let payload = unsafe { fr_host_link::read_host_slice(in_data, in_len) }.to_vec();
    recording
        .requires
        .lock()
        .expect("requires lock")
        .push((service, method, payload));
    let reply = b"{}";
    // SAFETY: the reply follows the caller-owned buffer protocol.
    // The recording fake answers best-effort: a capacity loss only
    // degrades a reply the setup arms never decode.
    let _ = unsafe { dougong_abi::write_out(reply, out_buf, cap, out_len) };
    STATUS_OK
}

unsafe extern "C" fn recording_grant(
    host: *mut c_void,
    target: *const u8,
    target_len: usize,
    granted: *const u8,
    granted_len: usize,
) -> i32 {
    // SAFETY: the handle aliases the test-owned fake.
    let recording = unsafe { &*(host.cast::<SetupRecording>()) };
    // SAFETY: the target name slice is readable for `target_len`
    // bytes per the vtable contract.
    let target = unsafe { std::str::from_utf8(fr_host_link::read_host_slice(target, target_len)) }
        .unwrap_or_default()
        .to_owned();
    // SAFETY: the granted name slice is readable for `granted_len`
    // bytes per the vtable contract.
    let granted =
        unsafe { std::str::from_utf8(fr_host_link::read_host_slice(granted, granted_len)) }
            .unwrap_or_default()
            .to_owned();
    recording
        .grants
        .lock()
        .expect("grants lock")
        .push((target, granted));
    STATUS_OK
}

#[test]
fn setup_registers_turn_boundary_and_inbox_with_fold_grant() {
    use dougong_abi::HostExports;
    use fr_wire::services::session_folds;
    let recording = Box::leak(Box::new(SetupRecording::new()));
    let host = HostExports {
        host_handle: std::ptr::from_ref(recording).cast_mut().cast::<c_void>(),
        require: recording_require,
        emit: quiet_emit,
        grant: recording_grant,
        dispatch: crate::outbound::noop_dispatch,
        realm_spawn: fr_wire::vtable::realm_stubs::spawn,
        realm_retire: fr_wire::vtable::realm_stubs::retire,
        realm_require: fr_wire::vtable::realm_stubs::require,
        ..fr_wire::vtable::inert_host_exports()
    };
    let config = b"{}";
    // SAFETY: `setup` is the ABI entry the loader calls once per
    // activation; the vtable and config bytes stay alive for the
    // call, and the returned handle is reconstructed below.
    let handle = unsafe { super::setup(std::ptr::from_ref(&host), config.as_ptr(), config.len()) };
    assert!(
        !handle.is_null(),
        "setup declines: the fake host refused a leg"
    );
    // SAFETY: the handle is the Box pointer `setup` leaked; the
    // reconstruction mirrors `Box::into_raw`.
    drop(unsafe { Box::from_raw(handle.cast::<super::ShellState>()) });

    let grants = recording.grants.lock().expect("grants lock").clone();
    assert!(
        !grants.contains(&(
            fr_wire::services::session_projections::SERVICE_NAME.to_owned(),
            "agent".to_owned()
        )),
        "the relay must not fold through the stateful agent activation: {grants:?}"
    );

    let requires = recording.requires.lock().expect("requires lock").clone();
    let registers: Vec<_> = requires
        .iter()
        .filter(|(service, method, _)| {
            service == fr_wire::services::session_projections::SERVICE_NAME
                && *method == fr_wire::services::session_projections::METHOD_REGISTER
        })
        .collect();
    assert_eq!(
        registers.len(),
        3,
        "exactly three projection registrations (turnBoundary, inbox, modelSelection)"
    );
    let rows: Vec<serde_json::Value> = registers
        .iter()
        .map(|(_, _, payload)| serde_json::from_slice(payload).expect("register payload json"))
        .collect();
    assert_eq!(rows[0]["key"], "turnBoundary");
    assert_eq!(rows[0]["stateVersion"], 2);
    assert_eq!(
        rows[0]["fold"],
        serde_json::json!({
            "service": session_folds::SERVICE_NAME,
            "method": session_folds::METHOD_AGENT_TURN_BOUNDARY_FOLD,
        })
    );
    assert_eq!(rows[1]["key"], "inbox");
    assert_eq!(rows[1]["stateVersion"], 1);
    assert_eq!(
        rows[1]["fold"],
        serde_json::json!({
            "service": session_folds::SERVICE_NAME,
            "method": session_folds::METHOD_AGENT_INBOX_FOLD,
        })
    );
    assert_eq!(
        rows[1]["view"],
        serde_json::json!({
            "service": session_folds::SERVICE_NAME,
            "method": session_folds::METHOD_AGENT_INBOX_VIEW,
        })
    );
    assert_eq!(rows[2]["key"], "modelSelection");
    assert_eq!(
        rows[2]["fold"],
        serde_json::json!({
            "service": session_folds::SERVICE_NAME,
            "method": session_folds::METHOD_AGENT_MODEL_SELECTION_FOLD,
        })
    );
    assert_eq!(
        rows[2]["view"],
        serde_json::json!({
            "service": session_folds::SERVICE_NAME,
            "method": session_folds::METHOD_AGENT_MODEL_SELECTION_VIEW,
        })
    );
}

#[test]
fn realm_child_setup_skips_cross_plugin_requires() {
    use dougong_abi::HostExports;
    let recording = Box::leak(Box::new(SetupRecording::new()));
    let host = HostExports {
        host_handle: std::ptr::from_ref(recording).cast_mut().cast::<c_void>(),
        require: recording_require,
        emit: quiet_emit,
        grant: recording_grant,
        dispatch: crate::outbound::noop_dispatch,
        realm_spawn: fr_wire::vtable::realm_stubs::spawn,
        realm_retire: fr_wire::vtable::realm_stubs::retire,
        realm_require: fr_wire::vtable::realm_stubs::require,
        ..fr_wire::vtable::inert_host_exports()
    };
    let config = super::REALM_CHILD_CONFIG;
    // SAFETY: same setup contract as the root setup test; the child
    // marker is the exact config bytes the parent's realm_spawn carries.
    let handle = unsafe { super::setup(std::ptr::from_ref(&host), config.as_ptr(), config.len()) };
    assert!(!handle.is_null(), "the realm child setup succeeds");
    // SAFETY: the handle is the Box pointer `setup` leaked.
    drop(unsafe { Box::from_raw(handle.cast::<super::ShellState>()) });
    let requires = recording.requires.lock().expect("requires lock").clone();
    assert!(
        requires.is_empty(),
        "a realm child setup must not park on cross-plugin requires: {requires:?}"
    );
}

#[test]
fn descriptor_declares_the_loop_surface() {
    let parsed: serde_json::Value = serde_json::from_slice(super::DESCRIPTOR).expect("json");
    assert_eq!(parsed["name"], PLUGIN_NAME);
    assert_eq!(parsed["version"], env!("CARGO_PKG_VERSION"));
    assert_eq!(parsed["provide"], serde_json::json!(["agent"]));
    assert_eq!(
        parsed["inject"],
        serde_json::json!([
            "llm",
            "tools",
            "system-prompt",
            "session-persistence",
            "session-projections",
            "session-folds",
            "skills",
            // The driver mount's edge (the 2026-11-29 preset-mode
            // slice; the projection-first resolution degrades to the
            // plain native session when the registry row is absent).
            "agentPresets"
        ])
    );
    assert_eq!(
        parsed["listen"],
        serde_json::json!({ "llm/chunk-ready": 1, "tools/settled": 2 })
    );
}

#[test]
fn four_entries_queue_inputs_with_their_targets() {
    let map = empty_map();

    let mut send = input_payload("task");
    send["target"] = serde_json::json!("next-step");
    send["wakeup"] = serde_json::json!(true);
    dispatch(METHOD_SEND, send.to_string().as_bytes(), &map).expect("send");

    let steer = input_payload("steer");
    dispatch(METHOD_STEER, steer.to_string().as_bytes(), &map).expect("steer");

    let inject = input_payload("inject");
    dispatch(METHOD_INJECT, inject.to_string().as_bytes(), &map).expect("inject");

    let followup = input_payload("followup");
    dispatch(METHOD_FOLLOWUP, followup.to_string().as_bytes(), &map).expect("followup");

    assert_eq!(
        session_mailbox(&map, "s1").drain_commands(),
        vec![
            InboundCommand::Input {
                target: InboxTarget::NextStep,
                message: user_message("task"),
                wakeup: true,
            },
            InboundCommand::Input {
                target: InboxTarget::NextStep,
                message: user_message("steer"),
                wakeup: true,
            },
            InboundCommand::Input {
                target: InboxTarget::NextStep,
                message: user_message("inject"),
                wakeup: false,
            },
            InboundCommand::Input {
                target: InboxTarget::NextTurn,
                message: user_message("followup"),
                wakeup: true,
            },
        ]
    );
}

#[test]
fn cancel_queues_the_durable_cause() {
    let map = empty_map();
    let payload = serde_json::json!({
        "sessionId": "s1",
        "cause": { "kind": "hook", "reason": "policy veto" },
        "keepInbox": true,
    });
    dispatch(METHOD_CANCEL, payload.to_string().as_bytes(), &map).expect("cancel");
    assert_eq!(
        session_mailbox(&map, "s1").drain_commands(),
        vec![InboundCommand::Cancel {
            cause: CancelCause::Hook {
                reason: "policy veto".to_owned(),
            },
            keep_inbox: true,
        }]
    );
}

#[test]
fn describe_and_unknown_methods() {
    let map = empty_map();
    let reply = dispatch(METHOD_DESCRIBE, b"{}", &map).expect("describe");
    let reply: serde_json::Value = serde_json::from_slice(&reply).expect("json");
    assert_eq!(reply["name"], PLUGIN_NAME);
    assert_eq!(reply["service"], "agent");
    let descriptor: serde_json::Value = serde_json::from_slice(super::DESCRIPTOR).expect("json");
    assert_eq!(reply["injects"], descriptor["inject"]);
    assert_eq!(reply["abiVersion"], dougong_abi::ABI_VERSION);

    assert!(
        dispatch(999, b"{}", &map)
            .expect_err("unknown method")
            .contains("unknown agent method 999")
    );
    let broken = input_payload("x");
    drop(broken);
    assert!(
        dispatch(METHOD_SEND, b"not json", &map)
            .expect_err("bad json")
            .contains("send payload is invalid")
    );
}

#[test]
fn inbox_mutate_answers_found_false_without_enqueueing_when_the_id_is_gone() {
    // The shell consults the folded `inbox` projection first; the quiet
    // outbound answers an empty document (no state), so the id is not
    // pending and the mutate answers `found:false` without a command.
    let map = empty_map();
    let payload = serde_json::json!({
        "sessionId": "s1",
        "itemId": "msg-gone",
        "action": { "kind": "remove" },
    });
    let reply =
        dispatch(METHOD_INBOX_MUTATE, payload.to_string().as_bytes(), &map).expect("inbox-mutate");
    let reply: serde_json::Value = serde_json::from_slice(&reply).expect("json");
    assert_eq!(
        reply,
        serde_json::json!({ "accepted": false, "found": false })
    );
    assert!(
        session_mailbox(&map, "s1").drain_commands().is_empty(),
        "a stale id never enqueues a splice"
    );
}

#[test]
fn status_query_reads_the_shared_snapshot() {
    let map = empty_map();
    let payload = serde_json::json!({ "sessionId": "s1" });
    let reply = dispatch(METHOD_STATUS, payload.to_string().as_bytes(), &map).expect("status");
    let reply: serde_json::Value = serde_json::from_slice(&reply).expect("json");
    assert_eq!(reply, serde_json::json!({ "status": "idle" }));
    // A fresh session answers without materializing a driver: the cell
    // is seeded by the mailbox itself.
    let fresh = serde_json::json!({ "sessionId": "never-seen" });
    let reply = dispatch(METHOD_STATUS, fresh.to_string().as_bytes(), &map).expect("status");
    let reply: serde_json::Value = serde_json::from_slice(&reply).expect("json");
    assert_eq!(reply, serde_json::json!({ "status": "idle" }));
    assert!(
        dispatch(METHOD_STATUS, b"not json", &map)
            .expect_err("bad json")
            .contains("status payload is invalid")
    );
}

#[test]
fn chunk_ready_wakes_the_session_and_coalesces_duplicates() {
    let map = empty_map();
    for generation in ["g1", "g1", "g2"] {
        let payload = serde_json::json!({
            "sessionId": "s7",
            "generationId": generation,
        });
        handle_chunk_ready(payload.to_string().as_bytes(), &map).expect("notification");
    }
    let other = serde_json::json!({ "sessionId": "s8", "generationId": "g9" });
    handle_chunk_ready(other.to_string().as_bytes(), &map).expect("other session");

    // The one-bit wake: repeated notifications coalesce into one
    // pending bit, consumed one-shot (Q84-B2 — a signal, not a fact
    // cache).
    let s7 = session_mailbox(&map, "s7");
    assert!(s7.absorb_wake());
    assert!(!s7.absorb_wake());
    let s8 = session_mailbox(&map, "s8");
    assert!(s8.absorb_wake());
    assert!(!s8.absorb_wake());
    assert_eq!(super::EV_CHUNK_READY, 1);
    assert_eq!(super::EVENT_CHUNK_READY, "llm/chunk-ready");

    assert!(
        handle_chunk_ready(br#"{"sessionId": "s7"}"#, &map)
            .expect_err("missing generation id")
            .contains("llm/chunk-ready payload is invalid")
    );
}

#[test]
fn tools_settled_fans_the_wake_out_to_every_session() {
    let map = empty_map();
    // Both mailboxes exist before the event (the driver contacts its
    // mailbox at session start).
    let s7 = session_mailbox(&map, "s7");
    let s8 = session_mailbox(&map, "s8");

    handle_tools_settled(br#"{"token": 7}"#, &map).expect("notification");

    // No session routing in the payload, so both parked drivers get
    // the wake; each consumes it one-shot.
    assert!(s7.absorb_wake());
    assert!(!s7.absorb_wake());
    assert!(s8.absorb_wake());
    assert!(!s8.absorb_wake());
    assert_eq!(super::EV_TOOLS_SETTLED, 2);
    assert_eq!(super::EVENT_TOOLS_SETTLED, "tools/settled");

    assert!(
        handle_tools_settled(br#"{"sessionId": "s7"}"#, &map)
            .expect_err("missing token")
            .contains("tools/settled payload is invalid")
    );
}

#[test]
fn mailboxes_carry_the_activation_outbound_seam() {
    let map = empty_map();
    let first = session_mailbox(&map, "s1");
    let again = session_mailbox(&map, "s1");
    assert!(Arc::ptr_eq(&first, &again));
    let _outbound = first.outbound();
    let _outbound_two = session_mailbox(&map, "s2").outbound();
}

#[test]
fn shutdown_wakes_and_joins_the_driver_thread() {
    let map = empty_map();
    let mailbox = session_mailbox(&map, "s1");
    let parked = Arc::clone(&mailbox);
    let driver = std::thread::spawn(move || {
        // The wait shape the driver body uses: park on the mailbox's
        // single wake condition until shutdown is requested (private
        // field access is legal inside this module tree).
        let mut guard = parked.inner.lock().expect("driver lock");
        while !guard.shutdown {
            guard = parked.wake.wait(guard).expect("driver wait");
        }
        drop(guard);
    });
    let mut drivers = HashMap::new();
    drivers.insert("s1".to_owned(), driver);
    let drivers = Mutex::new(drivers);
    shutdown_and_join(&map, &drivers);
    assert!(mailbox.is_shutdown());
    assert_eq!(mailbox.drain_commands(), [] as [super::InboundCommand; 0]);
}
#[test]
fn service_face_constants_match_the_wire_table() {
    use super::{
        METHOD_CANCEL, METHOD_DESCRIBE, METHOD_FOLLOWUP, METHOD_INJECT, METHOD_SEND, METHOD_STATUS,
        METHOD_STEER, SERVICE_NAME,
    };
    use fr_wire::services::agent as wire;
    assert_eq!(SERVICE_NAME, wire::SERVICE_NAME);
    assert_eq!(METHOD_SEND, wire::METHOD_SEND);
    assert_eq!(METHOD_STEER, wire::METHOD_STEER);
    assert_eq!(METHOD_INJECT, wire::METHOD_INJECT);
    assert_eq!(METHOD_FOLLOWUP, wire::METHOD_FOLLOWUP);
    assert_eq!(METHOD_CANCEL, wire::METHOD_CANCEL);
    assert_eq!(METHOD_DESCRIBE, wire::METHOD_DESCRIBE);
    assert_eq!(METHOD_STATUS, wire::METHOD_STATUS);
}

/// The query face carries the declared route as additive fields, and
/// omits them while unset (the dsh `agent.options` fallback facts).
#[test]
fn status_reply_carries_the_declared_route() {
    let map = empty_map();
    let mailbox = session_mailbox(&map, "s1");
    mailbox.set_route(Some("deepseek".to_owned()), Some("m1".to_owned()));
    let reply = dispatch(METHOD_STATUS, br#"{"sessionId":"s1"}"#, &map).expect("status");
    let reply: serde_json::Value = serde_json::from_slice(&reply).expect("json");
    assert_eq!(reply["status"], "idle");
    assert_eq!(reply["provider"], "deepseek");
    assert_eq!(reply["model"], "m1");

    let unset = session_mailbox(&map, "s2");
    unset.set_route(None, None);
    let reply = dispatch(METHOD_STATUS, br#"{"sessionId":"s2"}"#, &map).expect("status");
    let reply: serde_json::Value = serde_json::from_slice(&reply).expect("json");
    assert_eq!(reply["status"], "idle");
    assert!(reply.get("provider").is_none());
    assert!(reply.get("model").is_none());
}

/// The query face keeps an undrained/in-flight command visible to the
/// whenIdle fence: the status word and the additive `scheduled` flag
/// both hold until the command's durable effect commits.
#[test]
fn popped_commands_stay_visible_until_their_effect_commits() {
    let map = empty_map();
    let mailbox = session_mailbox(&map, "s1");
    mailbox.enqueue(InboundCommand::MaintenanceEnd);
    assert!(mailbox.has_commands());
    let popped = mailbox.pop_command().expect("one queued command");
    assert!(
        matches!(popped, InboundCommand::MaintenanceEnd),
        "pop returns the queued command"
    );
    assert!(
        mailbox.has_commands(),
        "the popped command stays visible while its effect is in flight"
    );
    mailbox.command_applied();
    assert!(
        !mailbox.has_commands(),
        "applying clears the in-flight slot"
    );

    // The query face folds the in-flight command into Running and marks
    // scheduled work: the whenIdle fence must never see scheduled work
    // as drained mid-handoff (the settlement-notice teardown race).
    mailbox.enqueue(InboundCommand::MaintenanceEnd);
    let _popped = mailbox.pop_command().expect("one queued command");
    let reply = dispatch(METHOD_STATUS, br#"{"sessionId":"s1"}"#, &map).expect("status");
    let reply: serde_json::Value = serde_json::from_slice(&reply).expect("json");
    assert_eq!(reply["status"], "running");
    assert_eq!(reply["scheduled"], true);
    mailbox.command_applied();
}

/// An undrained command reports Running (the dsh synchronous wake
/// equivalent) and is marked `scheduled`; an inbox message already
/// spliced but parked (for example after a `keepInbox` cancel) keeps
/// the fence fact without making an idle agent report Running (the dsh
/// `Agent.status` phase read).
#[test]
fn status_query_marks_scheduled_work_without_folding_parked_inbox_into_running() {
    use fr_wire::content::RawObject;
    use fr_wire::ids::MessageId;
    use fr_wire::message::{KnownMessage, KnownMessageSource, MessageSource};

    fn probe_user_message() -> Message {
        Message::Known(Box::new(KnownMessage::User {
            id: MessageId::new("m-probe".to_owned()),
            content: vec![],
            source: MessageSource::Known(KnownMessageSource::User {
                extra: RawObject::new(),
            }),
            extra: RawObject::new(),
        }))
    }

    let map = empty_map();
    let mailbox = session_mailbox(&map, "s1");
    let reply = dispatch(METHOD_STATUS, br#"{"sessionId":"s1"}"#, &map).expect("status");
    let reply: serde_json::Value = serde_json::from_slice(&reply).expect("json");
    assert_eq!(reply["status"], "idle");

    // The mailbox leg: a queued command holds the answer at Running.
    mailbox.enqueue(InboundCommand::Input {
        target: InboxTarget::NextTurn,
        message: probe_user_message(),
        wakeup: false,
    });
    let reply = dispatch(METHOD_STATUS, br#"{"sessionId":"s1"}"#, &map).expect("status");
    let reply: serde_json::Value = serde_json::from_slice(&reply).expect("json");
    assert_eq!(reply["status"], "running");
    assert_eq!(reply["scheduled"], true);

    // The inbox leg: once the driver drained the command and published
    // the splice, the parked inbox keeps the whenIdle fence waiting but
    // leaves the phase status Idle (the interrupt keepInbox shape).
    mailbox.drain_commands();
    mailbox
        .pending_inbox_handle()
        .store(1, std::sync::atomic::Ordering::Release);
    let reply = dispatch(METHOD_STATUS, br#"{"sessionId":"s1"}"#, &map).expect("status");
    let reply: serde_json::Value = serde_json::from_slice(&reply).expect("json");
    assert_eq!(reply["status"], "idle");
    assert_eq!(reply["scheduled"], true);
}

/// The remote maintenance window: begin mints the capability token,
/// poll answers the abort flag the cancel arm sets, end closes and
/// rides the convergence command, and stale tokens fail closed.
#[test]
fn maintenance_window_faces_pin_the_wire_semantics() {
    let map = empty_map();
    let mailbox = session_mailbox(&map, "s1");

    let reply = dispatch(METHOD_MAINTENANCE_BEGIN, br#"{"sessionId":"s1"}"#, &map).expect("begin");
    let reply: serde_json::Value = serde_json::from_slice(&reply).expect("json");
    let token = reply["token"].as_str().expect("token").to_owned();

    let reply = dispatch(
        METHOD_MAINTENANCE_POLL,
        format!(r#"{{"sessionId":"s1","token":"{token}"}}"#)
            .into_bytes()
            .as_slice(),
        &map,
    )
    .expect("poll");
    let reply: serde_json::Value = serde_json::from_slice(&reply).expect("json");
    assert_eq!(reply["aborted"], false);

    mailbox.mark_window_aborted();
    let reply = dispatch(
        METHOD_MAINTENANCE_POLL,
        format!(r#"{{"sessionId":"s1","token":"{token}"}}"#)
            .into_bytes()
            .as_slice(),
        &map,
    )
    .expect("poll after cancel");
    let reply: serde_json::Value = serde_json::from_slice(&reply).expect("json");
    assert_eq!(reply["aborted"], true);

    dispatch(
        METHOD_MAINTENANCE_END,
        format!(r#"{{"sessionId":"s1","token":"{token}"}}"#)
            .into_bytes()
            .as_slice(),
        &map,
    )
    .expect("end");
    let drained = mailbox.drain_commands();
    assert_eq!(drained.len(), 1, "the convergence command rides the queue");
    assert!(matches!(drained[0], InboundCommand::MaintenanceEnd));

    let error = dispatch(
        METHOD_MAINTENANCE_END,
        format!(r#"{{"sessionId":"s1","token":"{token}"}}"#)
            .into_bytes()
            .as_slice(),
        &map,
    )
    .expect_err("stale end");
    assert_eq!(error, "no matching maintenance window");
    let error = dispatch(
        METHOD_MAINTENANCE_POLL,
        format!(r#"{{"sessionId":"s1","token":"{token}"}}"#)
            .into_bytes()
            .as_slice(),
        &map,
    )
    .expect_err("stale poll");
    assert_eq!(error, "no matching maintenance window");
}

/// The busy rejection is verbatim while a turn runs (the dsh
/// `runMaintenance` throw).
#[test]
fn maintenance_begin_refuses_while_a_turn_runs() {
    let map = empty_map();
    let mailbox = session_mailbox(&map, "s1");
    let outbound = Outbound::new(HostExports {
        grant: crate::outbound::quiet_grant,
        dispatch: crate::outbound::identity_dispatch,
        host_handle: std::ptr::null_mut(),
        require: quiet_require,
        emit: quiet_emit,
        realm_spawn: fr_wire::vtable::realm_stubs::spawn,
        realm_retire: fr_wire::vtable::realm_stubs::retire,
        realm_require: fr_wire::vtable::realm_stubs::require,
        ..fr_wire::vtable::inert_host_exports()
    });
    let events =
        crate::agent_events::AgentEvents::new(outbound, std::sync::Arc::new(|_warning: &str| {}));
    let cell = mailbox.status_cell();
    let _machine = crate::phase::PhaseMachine::new(
        "s1",
        crate::phase::Phase::Running {
            abort: crate::phase::AbortLatch::new(),
            turn: 1,
            step: 0,
            wake_requested: false,
        },
        std::sync::Arc::new(events),
        std::sync::Arc::clone(&cell),
    );
    let error =
        dispatch(METHOD_MAINTENANCE_BEGIN, br#"{"sessionId":"s1"}"#, &map).expect_err("busy");
    assert_eq!(error, "agent \"s1\" already has active work");
}
// --- lifecycle arms: real serve round trips against the real
// fr-session dispatch (the session_client integration judgment).

/// Removes the lifecycle integration tests' temporary backend root.
struct LifecycleTempRoot(std::path::PathBuf);

impl Drop for LifecycleTempRoot {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// Routes one require into the real fr-session service dispatch
/// (the `session_client` integration judgment).
unsafe extern "C" fn real_persistence_require(
    host: *mut c_void,
    _service: *const u8,
    _service_len: usize,
    method: u32,
    in_data: *const u8,
    in_len: usize,
    out_buf: *mut u8,
    cap: usize,
    out_len: *mut usize,
) -> i32 {
    // SAFETY: the handle aliases the test-owned service box.
    let service = unsafe { &*(host.cast::<Mutex<fr_session_store::service::SessionService>>()) };
    // SAFETY: the payload slice is valid for this call per the vtable
    // contract.
    let payload = unsafe { fr_host_link::read_host_slice(in_data, in_len) };
    let mut service = service.lock().expect("service lock");
    match fr_session_store::service::dispatch(method, payload, &mut service) {
        Ok(reply) => {
            // SAFETY: the caller-owned buffer contract.
            if unsafe { dougong_abi::write_out(&reply, out_buf, cap, out_len) } {
                STATUS_OK
            } else {
                dougong_abi::STATUS_CAPACITY
            }
        }
        Err(text) => {
            let body = serde_json::json!({ "error": text }).to_string();
            // SAFETY: same caller-owned buffer contract.
            let _ = unsafe { dougong_abi::write_out(body.as_bytes(), out_buf, cap, out_len) };
            STATUS_FAILED
        }
    }
}

/// The lifecycle dispatch double type.
type LifecycleDispatch = unsafe extern "C" fn(
    *mut c_void,
    *const u8,
    usize,
    u32,
    *const u8,
    usize,
    *mut u8,
    usize,
    *mut usize,
) -> i32;

/// Builds the shell state over a real fr-session service (the raw
/// service box stays alive for the driver thread's requires; the
/// caller reclaims it after joining the driver).
fn lifecycle_state(
    root: &std::path::Path,
) -> (
    ShellState,
    *mut Mutex<fr_session_store::service::SessionService>,
) {
    lifecycle_state_with_dispatch(root, crate::outbound::identity_dispatch)
}

/// [`lifecycle_state`] with a chosen kernel-dispatch vtable entry.
fn lifecycle_state_with_dispatch(
    root: &std::path::Path,
    dispatch: LifecycleDispatch,
) -> (
    ShellState,
    *mut Mutex<fr_session_store::service::SessionService>,
) {
    let mut vocabulary = fr_session::vocabulary::EventVocabulary::core();
    vocabulary
        .declare(&["agent/inbox/spliced".to_owned()])
        .expect("declare the loop's extension type");
    let service = fr_session_store::service::SessionService::new(
        root,
        vocabulary,
        Arc::new(|| 1_700_000_000_000_i64),
        Arc::new(|_warning: String| {}),
    )
    .expect("assemble the real service");
    let service = Box::new(Mutex::new(service));
    let handle = Box::into_raw(service);
    let outbound = Outbound::new(HostExports {
        grant: crate::outbound::quiet_grant,
        dispatch,
        host_handle: handle.cast::<c_void>(),
        require: real_persistence_require,
        emit: quiet_emit,
        realm_spawn: fr_wire::vtable::realm_stubs::spawn,
        realm_retire: fr_wire::vtable::realm_stubs::retire,
        realm_require: fr_wire::vtable::realm_stubs::require,
        ..fr_wire::vtable::inert_host_exports()
    });
    // The lifecycle integration tests exercise the realm-local arms:
    // adopt the child role up front so CREATE/RESUME serve locally
    // (the parent arm is covered by the scripted-realm tests below).
    let state = ShellState::new(outbound);
    realm_adopt_handshake(&state, crate::realm_parent::REALM_ADOPT_PAYLOAD)
        .expect("adopt the child role");
    (state, handle)
}

/// Events recorded by [`recording_lifecycle_dispatch`].
static LIFECYCLE_DISPATCHED: Mutex<Vec<(String, u32, serde_json::Value)>> = Mutex::new(Vec::new());

/// A recording identity dispatch: records `(event, mode, payload)` and
/// echoes the payload as the untouched chain value.
unsafe extern "C" fn recording_lifecycle_dispatch(
    _host: *mut c_void,
    event: *const u8,
    event_len: usize,
    mode: u32,
    payload: *const u8,
    payload_len: usize,
    out_buf: *mut u8,
    cap: usize,
    out_len: *mut usize,
) -> i32 {
    // SAFETY: the vtable contract provides readable event and payload
    // slices and a caller-owned out-buffer.
    let event_name =
        unsafe { String::from_utf8_lossy(fr_host_link::read_host_slice(event, event_len)) }
            .into_owned();
    // SAFETY: payload is readable for payload_len bytes per the vtable contract.
    let payload_bytes = unsafe { fr_host_link::read_host_slice(payload, payload_len) };
    let payload_value: serde_json::Value =
        serde_json::from_slice(payload_bytes).unwrap_or(serde_json::Value::Null);
    LIFECYCLE_DISPATCHED
        .lock()
        .expect("dispatch log lock")
        .push((event_name, mode, payload_value));
    // SAFETY: caller-owned buffer contract.
    if unsafe { dougong_abi::write_out(payload_bytes, out_buf, cap, out_len) } {
        STATUS_OK
    } else {
        dougong_abi::STATUS_CAPACITY
    }
}

#[test]
fn create_and_resume_publish_agent_created_serial_events() {
    let root = std::env::temp_dir().join(format!(
        "fr-agent-loop-created-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .expect("clock")
            .as_nanos()
    ));
    let _guard = LifecycleTempRoot(root.clone());
    LIFECYCLE_DISPATCHED
        .lock()
        .expect("dispatch log lock")
        .clear();
    let (state, service) = lifecycle_state_with_dispatch(&root, recording_lifecycle_dispatch);
    let create = serde_json::json!({
        "sessionId": "s-created",
        "cwd": "/repo",
        "provider": "deepseek-official",
        "model": "deepseek-chat",
    });
    dispatch_lifecycle(METHOD_CREATE, create.to_string().as_bytes(), &state)
        .expect("the create arm serves")
        .expect("the create arm succeeds");
    lifecycle_teardown(&state, service);
    let startup = LIFECYCLE_DISPATCHED
        .lock()
        .expect("dispatch log lock")
        .iter()
        .find(|(event, mode, payload)| {
            event == "agent/created"
                && *mode == crate::outbound::SERIAL_MODE
                && payload["sessionId"] == "s-created"
        })
        .cloned()
        .expect("create dispatches agent/created");
    assert_eq!(startup.2["source"], "startup");

    LIFECYCLE_DISPATCHED
        .lock()
        .expect("dispatch log lock")
        .clear();
    let (state, service) = lifecycle_state_with_dispatch(&root, recording_lifecycle_dispatch);
    dispatch_lifecycle(METHOD_RESUME, br#"{"sessionId":"s-created"}"#, &state)
        .expect("the resume arm serves")
        .expect("the resume arm succeeds");
    lifecycle_teardown(&state, service);
    let resumed = LIFECYCLE_DISPATCHED
        .lock()
        .expect("dispatch log lock")
        .iter()
        .find(|(event, mode, payload)| {
            event == "agent/created"
                && *mode == crate::outbound::SERIAL_MODE
                && payload["sessionId"] == "s-created"
        })
        .cloned()
        .expect("resume dispatches agent/created");
    assert_eq!(resumed.2["source"], "resume");
}

/// A dispatch double that fails every call (the listener-failure arm).
unsafe extern "C" fn failing_lifecycle_dispatch(
    _host: *mut c_void,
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
fn create_dispatch_failure_rolls_back_the_attached_driver() {
    let root = std::env::temp_dir().join(format!(
        "fr-agent-loop-created-rollback-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .expect("clock")
            .as_nanos()
    ));
    let _guard = LifecycleTempRoot(root.clone());
    let (state, service) = lifecycle_state_with_dispatch(&root, failing_lifecycle_dispatch);
    let create = serde_json::json!({
        "sessionId": "s-failed",
        "cwd": "/repo",
        "provider": "deepseek-official",
        "model": "deepseek-chat",
    });
    let outcome = dispatch_lifecycle(METHOD_CREATE, create.to_string().as_bytes(), &state)
        .expect("the create arm serves");
    assert!(
        outcome.is_err(),
        "the agent/created dispatch failure propagates"
    );
    assert!(
        state
            .drivers
            .lock()
            .expect("driver registry lock")
            .is_empty(),
        "the failed create leaves no live driver behind"
    );
    assert!(
        state
            .sessions
            .sessions
            .lock()
            .expect("session map lock")
            .is_empty(),
        "the failed create drops the session mailbox"
    );
    lifecycle_teardown(&state, service);
}

/// Shuts the session's driver down and joins it, then reclaims the
/// raw service box (the v3 thread discipline in test form).
fn lifecycle_teardown(
    state: &ShellState,
    service: *mut Mutex<fr_session_store::service::SessionService>,
) {
    let mailboxes: Vec<_> = state
        .sessions
        .sessions
        .lock()
        .expect("session map lock")
        .values()
        .cloned()
        .collect();
    for mailbox in mailboxes {
        mailbox.request_shutdown();
    }
    let handles: Vec<_> = state
        .drivers
        .lock()
        .expect("driver registry lock")
        .drain()
        .map(|(_id, handle)| handle)
        .collect();
    for handle in handles {
        let _ = handle.join();
    }
    // The detached preset-mount threads hold the copied vtable too;
    // production teardown joins them, so this helper must do the same
    // before reclaiming the raw service box (otherwise a late mount
    // require dereferences freed memory and aborts the test process).
    state
        .mount_shutdown
        .store(true, std::sync::atomic::Ordering::Release);
    let mounts: Vec<_> =
        std::mem::take(&mut *state.mount_handles.lock().expect("mount handles lock"));
    for handle in mounts {
        let _ = handle.join();
    }
    // SAFETY: every vtable user joined above; reclaimed exactly once.
    drop(unsafe { Box::from_raw(service) });
}

/// The CREATE arm: persistence create, driver spawn, the reply's
/// session-handle face, and the liveness flip (spec: create 臂建会话
/// 并 spawn 驱动).
#[test]
fn create_arm_spawns_a_session_driver() {
    let root = std::env::temp_dir().join(format!(
        "fr-agent-loop-b3-create-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .expect("clock")
            .as_nanos()
    ));
    let _guard = LifecycleTempRoot(root.clone());
    let (state, service) = lifecycle_state(&root);

    let payload = serde_json::json!({
        "sessionId": "s1",
        "cwd": "/repo",
        "provider": "deepseek-official",
        "model": "deepseek-chat",
    });
    let reply = dispatch_lifecycle(METHOD_CREATE, payload.to_string().as_bytes(), &state)
        .expect("the create arm serves")
        .expect("the create arm succeeds");
    let reply: serde_json::Value = serde_json::from_slice(&reply).expect("reply json");
    assert_eq!(reply["sessionId"], "s1");

    let live = dispatch_lifecycle(METHOD_LIVE, br#"{"sessionId":"s1"}"#, &state)
        .expect("the live arm serves")
        .expect("the live arm succeeds");
    let live: serde_json::Value = serde_json::from_slice(&live).expect("live json");
    assert_eq!(live["live"], true);

    // The mailbox attached at the spawn; the registry holds the
    // thread and the persistence store holds the session.
    assert!(
        state
            .sessions
            .sessions
            .lock()
            .expect("session map lock")
            .contains_key("s1")
    );
    let store_read = {
        // SAFETY: the raw service box aliases the vtable handle; it
        // outlives this read (reclaimed in `lifecycle_teardown`).
        let service_ref = unsafe { &*service };
        let mut service = service_ref.lock().expect("service lock");
        fr_session_store::service::dispatch(
            fr_session_store::service::METHOD_SESSION_READ,
            br#"{"id":"s1"}"#,
            &mut service,
        )
        .expect("the created session is live in the store")
    };
    let store_read: serde_json::Value = serde_json::from_slice(&store_read).expect("read json");
    assert_eq!(store_read["header"]["cwd"], "/repo");
    let cold_read = {
        // SAFETY: the raw service box aliases the vtable handle; it
        // outlives this read (reclaimed in `lifecycle_teardown`).
        let service_ref = unsafe { &*service };
        let mut service = service_ref.lock().expect("service lock");
        fr_session_store::service::dispatch(
            fr_session_store::service::METHOD_PERSISTED_COLD_READ,
            br#"{"id":"s1"}"#,
            &mut service,
        )
        .expect("the create flush materializes the stored log")
    };
    let cold_read: serde_json::Value = serde_json::from_slice(&cold_read).expect("cold read json");
    assert_eq!(
        cold_read["log"]["header"]["id"], "s1",
        "create flushes the session header before returning"
    );

    lifecycle_teardown(&state, service);
}

/// The create/createFromData split: fresh create rejects history-bearing
/// inputs with `AGENT_INVALID_OPTIONS`; createFromData accepts them and
/// rejects `mode: "restore"`.
#[test]
fn create_rejects_history_inputs_and_create_from_data_accepts_them() {
    let root = std::env::temp_dir().join(format!(
        "fr-agent-loop-b3-create-data-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .expect("clock")
            .as_nanos()
    ));
    let _guard = LifecycleTempRoot(root.clone());
    let (state, service) = lifecycle_state(&root);
    for payload in [
        serde_json::json!({
            "sessionId": "s1", "cwd": "/repo",
            "seed": [{ "type": "turn/start", "data": { "turn": 1 } }],
        }),
        serde_json::json!({ "sessionId": "s1", "cwd": "/repo", "inheritedEventCount": 1 }),
        serde_json::json!({ "sessionId": "s1", "cwd": "/repo", "meta": { "isSeeded": true } }),
        serde_json::json!({ "sessionId": "s1", "cwd": "/repo", "meta": { "parentSource": "p" } }),
    ] {
        let error = dispatch_lifecycle(METHOD_CREATE, payload.to_string().as_bytes(), &state)
            .expect("the create arm serves")
            .expect_err("history-bearing create refuses");
        assert!(error.contains("AGENT_INVALID_OPTIONS"), "{error}");
    }
    let restore = serde_json::json!({ "sessionId": "s1", "cwd": "/repo", "mode": "restore" });
    let error = dispatch_lifecycle(
        METHOD_CREATE_FROM_DATA,
        restore.to_string().as_bytes(),
        &state,
    )
    .expect("the createFromData arm serves")
    .expect_err("restore mode refuses");
    assert!(error.contains("AGENT_INVALID_OPTIONS"), "{error}");
    let seeded = serde_json::json!({
        "sessionId": "s1", "cwd": "/repo",
        "meta": { "isSeeded": true }, "inheritedEventCount": 0,
    });
    let reply = dispatch_lifecycle(
        METHOD_CREATE_FROM_DATA,
        seeded.to_string().as_bytes(),
        &state,
    )
    .expect("the createFromData arm serves")
    .expect("createFromData accepts history-bearing inputs");
    let reply: serde_json::Value = serde_json::from_slice(&reply).expect("reply json");
    assert_eq!(reply["sessionId"], "s1");
    lifecycle_teardown(&state, service);
}

/// The LIVE probe reports not-live for an unknown id and mints no
/// mailbox entry (spec: live 探测不建邮箱).
#[test]
fn live_probe_reports_without_creating_mailboxes() {
    let state = ShellState::new(quiet_outbound());
    let reply = dispatch_lifecycle(METHOD_LIVE, br#"{"sessionId":"ghost"}"#, &state)
        .expect("the live arm serves")
        .expect("the live arm succeeds");
    let reply: serde_json::Value = serde_json::from_slice(&reply).expect("live json");
    assert_eq!(reply["live"], false);
    assert!(
        state
            .sessions
            .sessions
            .lock()
            .expect("session map lock")
            .is_empty()
    );
}

/// The batch liveness arm answers every asked id with the single
/// probe's rule and mints no mailbox either.
#[test]
fn live_set_answers_the_whole_candidacy_list_without_mailboxes() {
    let state = ShellState::new(quiet_outbound());
    let reply = dispatch_lifecycle(
        METHOD_LIVE_SET,
        br#"{"sessionIds":["ghost","other"]}"#,
        &state,
    )
    .expect("the live-set arm serves")
    .expect("the live-set arm succeeds");
    let reply: serde_json::Value = serde_json::from_slice(&reply).expect("live-set json");
    assert_eq!(
        reply["live"],
        serde_json::json!({ "ghost": false, "other": false })
    );
    assert!(
        state
            .sessions
            .sessions
            .lock()
            .expect("session map lock")
            .is_empty(),
        "the batch probe creates no mailbox"
    );
}

/// The RESUME arm: adopt a persisted session from a previous
/// process (a first service instance seeded the backend and torn
/// down), restore over its log, spawn the driver, and read the
/// seeded history back (spec: resume 臂接续持久化会话).
#[test]
fn resume_arm_adopts_the_persisted_session() {
    let root = std::env::temp_dir().join(format!(
        "fr-agent-loop-b3-resume-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .expect("clock")
            .as_nanos()
    ));
    let _guard = LifecycleTempRoot(root.clone());
    let mut vocabulary = fr_session::vocabulary::EventVocabulary::core();
    vocabulary
        .declare(&["agent/inbox/spliced".to_owned()])
        .expect("declare the loop's extension type");

    // The previous process: create the session with its cwd, append
    // one user message, and release every write claim.
    {
        let service = fr_session_store::service::SessionService::new(
            &root,
            vocabulary.clone(),
            Arc::new(|| 1_700_000_000_000_i64),
            Arc::new(|_warning: String| {}),
        )
        .expect("assemble the seeding service");
        let mut service = service;
        fr_session_store::service::dispatch(
            fr_session_store::service::METHOD_SESSION_CREATE,
            br#"{"id":"r1","meta":{"cwd":"/repo"}}"#,
            &mut service,
        )
        .expect("seed create");
        fr_session_store::service::dispatch(
            fr_session_store::service::METHOD_SESSION_APPEND,
            br#"{"id":"r1","type":"user/message","data":{"role":"user","id":"usr-1","content":[{"type":"text","text":"seed"}],"source":{"kind":"user"}},"surfaceOp":"append"}"#,
            &mut service,
        )
        .expect("seed append");
        service.teardown().expect("release the write claims");
    }

    let (state, service) = lifecycle_state(&root);
    let reply = dispatch_lifecycle(METHOD_RESUME, br#"{"sessionId":"r1"}"#, &state)
        .expect("the resume arm serves")
        .expect("the resume arm succeeds");
    let reply: serde_json::Value = serde_json::from_slice(&reply).expect("reply json");
    assert_eq!(reply["sessionId"], "r1");

    let live = dispatch_lifecycle(METHOD_LIVE, br#"{"sessionId":"r1"}"#, &state)
        .expect("the live arm serves")
        .expect("the live arm succeeds");
    let live: serde_json::Value = serde_json::from_slice(&live).expect("live json");
    assert_eq!(live["live"], true);

    // The adopted session's seeded history reads back through the
    // same face the driver folded at construction.
    let read = {
        // SAFETY: the raw service box aliases the vtable handle; it
        // outlives this read (reclaimed in `lifecycle_teardown`).
        let service_ref = unsafe { &*service };
        let mut service = service_ref.lock().expect("service lock");
        fr_session_store::service::dispatch(
            fr_session_store::service::METHOD_SESSION_READ,
            br#"{"id":"r1"}"#,
            &mut service,
        )
        .expect("the adopted session is live in the store")
    };
    let read: serde_json::Value = serde_json::from_slice(&read).expect("read json");
    // The seeded user message plus the ordinary end-seed marker the dsh
    // restore constructor appends to a resumed log whose tail is not
    // already a marker (PRD REQ-FR-SESSION: the marker is what the
    // compaction stale-owner and permission-preset folds consume).
    assert_eq!(read["total"], 2);
    assert_eq!(read["header"]["cwd"], "/repo");
    assert_eq!(read["events"][0]["data"]["id"], "usr-1");
    assert_eq!(read["events"][1]["type"], "session/end-seed");

    // A second RESUME refuses before any I/O (the registry guard's
    // dsh verbatim replacement text).
    let error = dispatch_lifecycle(METHOD_RESUME, br#"{"sessionId":"r1"}"#, &state)
        .expect("the resume arm serves")
        .expect_err("the second resume refuses");
    assert_eq!(error, "agent \"r1\" is already registered");

    lifecycle_teardown(&state, service);
}

// --- Parent-activation faces: the scripted realm host drives the
// realm_spawn/adopt/route chain without a real dylib (the 18e
// fiber_realm ruling's test double).

/// One recorded `realm_require`: (realm, service, method, payload).
type RecordedRequire = (u64, String, u32, Vec<u8>);

/// The scripted host side of the ABI v6 realm entries: records every
/// spawn/require/retire and answers the adopt handshake plus one
/// scripted lifecycle reply per realm.
struct RealmFake {
    spawns: Mutex<Vec<(u64, String)>>,
    requires: Mutex<Vec<RecordedRequire>>,
    retires: Mutex<Vec<u64>>,
    /// The realm label handed out for `realm == 0` spawns.
    next_realm: std::sync::atomic::AtomicU64,
    /// When set, the routed lifecycle call answers `STATUS_FAILED`.
    fail_routed_lifecycle: bool,
    /// Optional one-shot pair that blocks the retire worker until the test
    /// releases it (the non-blocking dispose contract proof).
    retire_entered: Mutex<Option<std::sync::mpsc::Sender<u64>>>,
    retire_release: Mutex<Option<std::sync::mpsc::Receiver<u64>>>,
}

impl RealmFake {
    fn new() -> Self {
        Self {
            spawns: Mutex::new(Vec::new()),
            requires: Mutex::new(Vec::new()),
            retires: Mutex::new(Vec::new()),
            next_realm: std::sync::atomic::AtomicU64::new(41),
            fail_routed_lifecycle: false,
            retire_entered: Mutex::new(None),
            retire_release: Mutex::new(None),
        }
    }

    fn spawns(&self) -> Vec<(u64, String)> {
        self.spawns.lock().expect("spawns lock").clone()
    }

    fn requires(&self) -> Vec<RecordedRequire> {
        self.requires.lock().expect("requires lock").clone()
    }

    fn retires(&self) -> Vec<u64> {
        self.retires.lock().expect("retires lock").clone()
    }
}

unsafe extern "C" fn fake_realm_spawn(
    host: *mut c_void,
    realm: u64,
    path: *const u8,
    path_len: usize,
    _config: *const u8,
    _config_len: usize,
    out_buf: *mut u8,
    cap: usize,
    out_len: *mut usize,
) -> i32 {
    // SAFETY: the handle aliases the test-owned fake; the payload
    // slice is valid for this call per the vtable contract.
    let fake = unsafe { &*(host.cast::<RealmFake>()) };
    // SAFETY: the path pointer is readable for `path_len` bytes per
    // the vtable contract.
    let path = unsafe { std::str::from_utf8(fr_host_link::read_host_slice(path, path_len)) }
        .expect("utf-8 path")
        .to_owned();
    fake.spawns.lock().expect("spawns lock").push((realm, path));
    let realm = if realm == 0 {
        fake.next_realm
            .fetch_add(1, std::sync::atomic::Ordering::SeqCst)
    } else {
        realm
    };
    let body = format!(r#"{{"realm":{realm},"child":3,"state":"active"}}"#);
    // SAFETY: the caller-owned buffer contract.
    if unsafe { write_out(body.as_bytes(), out_buf, cap, out_len) } {
        STATUS_OK
    } else {
        dougong_abi::STATUS_CAPACITY
    }
}

unsafe extern "C" fn fake_realm_require(
    host: *mut c_void,
    realm: u64,
    service: *const u8,
    service_len: usize,
    method: u32,
    in_data: *const u8,
    in_len: usize,
    out_buf: *mut u8,
    cap: usize,
    out_len: *mut usize,
) -> i32 {
    // SAFETY: same aliasing and slice contract as `fake_realm_spawn`.
    let fake = unsafe { &*(host.cast::<RealmFake>()) };
    // SAFETY: the service pointer is readable for `service_len`
    // bytes per the vtable contract.
    let service =
        unsafe { std::str::from_utf8(fr_host_link::read_host_slice(service, service_len)) }
            .expect("utf-8 service")
            .to_owned();
    // SAFETY: the payload pointer is readable for `in_len` bytes per
    // the vtable contract.
    let payload = unsafe { fr_host_link::read_host_slice(in_data, in_len) }.to_vec();
    fake.requires
        .lock()
        .expect("requires lock")
        .push((realm, service, method, payload));
    let body = if method == METHOD_REALM_ADOPT {
        r#"{"adopted":true}"#.to_owned()
    } else if fake.fail_routed_lifecycle {
        let _ = fake;
        return STATUS_FAILED;
    } else {
        r#"{"sessionId":"s1"}"#.to_owned()
    };
    // SAFETY: the caller-owned buffer contract.
    if unsafe { write_out(body.as_bytes(), out_buf, cap, out_len) } {
        STATUS_OK
    } else {
        dougong_abi::STATUS_CAPACITY
    }
}

unsafe extern "C" fn fake_realm_retire(host: *mut c_void, child: u64) -> i32 {
    // SAFETY: the handle aliases the test-owned fake.
    let fake = unsafe { &*(host.cast::<RealmFake>()) };
    let entered = fake.retire_entered.lock().expect("entered lock").take();
    if let Some(entered) = entered {
        let _ = entered.send(child);
    }
    let release = fake.retire_release.lock().expect("release lock").take();
    if let Some(release) = release {
        let _ = release.recv();
    }
    fake.retires.lock().expect("retires lock").push(child);
    STATUS_OK
}

/// Builds one parent-role shell state over the scripted realm host.
fn parent_state(fake: &'static RealmFake) -> ShellState {
    let outbound = Outbound::new(HostExports {
        grant: crate::outbound::quiet_grant,
        dispatch: crate::outbound::noop_dispatch,
        host_handle: std::ptr::from_ref(fake).cast_mut().cast::<c_void>(),
        require: quiet_require,
        emit: quiet_emit,
        realm_spawn: fake_realm_spawn,
        realm_retire: fake_realm_retire,
        realm_require: fake_realm_require,
        ..fr_wire::vtable::inert_host_exports()
    });
    ShellState::new(outbound)
}

/// The parent CREATE chain: adopt the role, spawn the own artifact
/// into a fresh realm, handshake the child, route the original CREATE
/// call, and register the session's realm (spec: 每会话循环 fiber
/// 置于会话 realm — the driver runs inside the spawned realm's child).
#[test]
fn create_spawns_the_driver_in_its_own_realm() {
    let fake = Box::leak(Box::new(RealmFake::new()));
    let state = parent_state(fake);
    let payload = serde_json::json!({
        "sessionId": "s1",
        "cwd": "/repo",
        "provider": "deepseek-official",
        "model": "deepseek-chat",
    });
    let reply = parent_lifecycle_arm(&state, payload.to_string().as_bytes(), LifecycleArm::Create)
        .expect("the parent create arm succeeds");
    let reply: serde_json::Value = serde_json::from_slice(&reply).expect("reply json");
    assert_eq!(reply["sessionId"], "s1");

    // The spawn asked for a fresh realm and the own-artifact path.
    let spawns = fake.spawns();
    assert_eq!(spawns.len(), 1);
    assert_eq!(spawns[0].0, 0, "realm 0 asks the host for a fresh label");
    assert!(
        spawns[0].1.ends_with("libfr_agent_loop.so"),
        "the spawn carries the own artifact path"
    );

    // The realm calls went to the spawned realm: handshake first,
    // then the routed CREATE with the original payload.
    let requires = fake.requires();
    assert_eq!(requires.len(), 2);
    assert_eq!(requires[0].0, 41, "the fresh realm label answers the calls");
    assert_eq!(requires[0].1, "agent");
    assert_eq!(requires[0].2, METHOD_REALM_ADOPT);
    assert_eq!(requires[1].2, METHOD_CREATE);
    assert_eq!(
        requires[1].3,
        payload.to_string().into_bytes(),
        "the routed call carries the original payload"
    );

    // The parent adopted the Parent role, registered the realm, and
    // answers LIVE from the registry without minting mailboxes.
    assert_eq!(super::current_role(&state.shared), Role::Parent);
    let live = dispatch_lifecycle(METHOD_LIVE, br#"{"sessionId":"s1"}"#, &state)
        .expect("the live arm serves")
        .expect("the live arm succeeds");
    let live: serde_json::Value = serde_json::from_slice(&live).expect("live json");
    assert_eq!(live["live"], true);
    let ghost = dispatch_lifecycle(METHOD_LIVE, br#"{"sessionId":"ghost"}"#, &state)
        .expect("the live arm serves")
        .expect("the live arm succeeds");
    let ghost: serde_json::Value = serde_json::from_slice(&ghost).expect("ghost json");
    assert_eq!(ghost["live"], false);
}

/// The parent routes session methods into the session's realm with
/// the original method number and payload; an unregistered session
/// refuses with the registry text and no mailbox (spec: 会话方法按
/// 会话 realm 路由).
#[test]
fn parent_routes_session_calls_into_the_realm() {
    let fake = Box::leak(Box::new(RealmFake::new()));
    let state = parent_state(fake);
    let payload = serde_json::json!({ "sessionId": "s1", "cwd": "/repo" });
    parent_lifecycle_arm(&state, payload.to_string().as_bytes(), LifecycleArm::Create)
        .expect("the parent create arm succeeds");

    let send = input_payload("task");
    dispatch_routed(METHOD_SEND, send.to_string().as_bytes(), &state).expect("routed send");
    let requires = fake.requires();
    let last = requires.last().expect("the routed send");
    assert_eq!(last.0, 41, "the call addresses the session realm");
    assert_eq!(last.1, "agent");
    assert_eq!(last.2, METHOD_SEND);
    assert_eq!(last.3, send.to_string().into_bytes());

    // The selection face routes the same way: a missing arm here used to
    // send the call to the parent's local session map, which holds no
    // driver for a realm child and answered `not registered` for a live
    // session (the web `selectModel` defect this table's omission caused).
    let options = serde_json::json!({
        "sessionId": "s1",
        "provider": "deepseek-official",
        "model": "deepseek-flash",
    });
    dispatch_routed(METHOD_SET_OPTIONS, options.to_string().as_bytes(), &state)
        .expect("routed set-options");
    let requires = fake.requires();
    let last = requires.last().expect("the routed set-options");
    assert_eq!(last.0, 41, "the call addresses the session realm");
    assert_eq!(last.2, METHOD_SET_OPTIONS);
    assert_eq!(last.3, options.to_string().into_bytes());

    let error = dispatch_routed(
        METHOD_SEND,
        br#"{"sessionId":"ghost","message":{"role":"user","id":"m","content":[{"type":"text","text":"hi"}],"source":{"kind":"user"}}}"#,
        &state,
    )
    .expect_err("an unregistered session refuses");
    assert_eq!(error, "agent \"ghost\" is not registered");
    assert!(
        state
            .sessions
            .sessions
            .lock()
            .expect("session map lock")
            .is_empty(),
        "the refusal mints no mailbox"
    );
}

/// A routed lifecycle failure disposes the child and leaves no realm
/// residue (spec: 子创建失败清理子激活).
#[test]
fn failed_child_create_retires_the_child() {
    let fake = Box::leak(Box::new(RealmFake::new()));
    fake.fail_routed_lifecycle = true;
    let state = parent_state(fake);
    let payload = serde_json::json!({ "sessionId": "s1", "cwd": "/repo" });
    let error = parent_lifecycle_arm(&state, payload.to_string().as_bytes(), LifecycleArm::Create)
        .expect_err("the routed failure surfaces");
    assert!(
        error.contains("session realm lifecycle failed"),
        "the refusal names the routed leg: {error}"
    );
    assert_eq!(fake.retires(), vec![3], "the child handle is retired");
    assert!(
        state
            .shared
            .realms
            .lock()
            .expect("realm registry lock")
            .is_empty(),
        "no realm residue is registered"
    );
}

/// The live model-control face: present selection fields update the
/// declared options and the query route facts; an unknown session
/// refuses without minting a mailbox.
#[test]
fn set_options_updates_the_declared_route() {
    let map = empty_map();
    let _mailbox = session_mailbox(&map, "s1");
    let payload = serde_json::json!({
        "sessionId": "s1",
        "provider": "openai",
        "model": "gpt-x",
        "reasoningEffort": "high",
    });
    dispatch(METHOD_SET_OPTIONS, payload.to_string().as_bytes(), &map).expect("set options");
    let status: serde_json::Value = serde_json::from_slice(
        &dispatch(METHOD_STATUS, br#"{"sessionId":"s1"}"#, &map).expect("status"),
    )
    .expect("json");
    assert_eq!(status["provider"], "openai");
    assert_eq!(status["model"], "gpt-x");
    let error = dispatch(
        METHOD_SET_OPTIONS,
        br#"{"sessionId":"ghost","provider":"p","model":"m"}"#,
        &map,
    )
    .expect_err("unknown session refuses");
    assert_eq!(error, "agent \"ghost\" is not registered");
    assert!(
        !map.sessions
            .lock()
            .expect("session map lock")
            .contains_key("ghost"),
        "the refusal mints no mailbox"
    );
}

/// The follow-up selection pins exactly its turn and releases at the
/// turn end (the M3 ACP pin contract).
#[test]
fn pinned_selection_lives_for_one_turn() {
    let map = empty_map();
    let mailbox = session_mailbox(&map, "s1");
    let message = user_message("pin");
    let id = crate::inbox::message_id(&message).expect("fixture message id");
    mailbox.queue_selection(
        id.as_str(),
        AgentOptions {
            provider: Some("p".to_owned()),
            model: Some("pinned".to_owned()),
            reasoning_effort: None,
            max_tokens: None,
        },
    );
    mailbox.pin_selection(2, std::slice::from_ref(&message));
    let pinned = mailbox.pinned_selection(2).expect("pinned");
    assert_eq!(pinned.model.as_deref(), Some("pinned"));
    assert!(mailbox.pinned_selection(1).is_none());
    mailbox.release_turn_selection(2);
    assert!(mailbox.pinned_selection(2).is_none());
}

/// The dsh pick rule: an effort the pick names installs; a pick without
/// one runs at the provider default — the previous effort never outlives
/// the pick that set it, whether the route changed or not. An effort-only
/// or partial pick leaves the other declared route fields alone.
#[test]
fn apply_selection_follows_the_dsh_pick_rule() {
    let map = empty_map();
    let mailbox = session_mailbox(&map, "s1");
    let effort = |value: &str| Some(fr_wire::ReasoningEffortId::new(value));
    mailbox.set_declared_options(AgentOptions {
        provider: Some("p".to_owned()),
        model: Some("m".to_owned()),
        reasoning_effort: effort("high"),
        max_tokens: Some(64),
    });
    // An effort-only pick keeps the route and the cap.
    mailbox.apply_selection(&crate::plugin_shell::RouteSelection {
        reasoning_effort: effort("low"),
        ..Default::default()
    });
    assert_eq!(
        mailbox.declared_options(),
        AgentOptions {
            provider: Some("p".to_owned()),
            model: Some("m".to_owned()),
            reasoning_effort: effort("low"),
            max_tokens: Some(64),
        }
    );
    // A same-route re-pick without an effort is the provider default: the
    // previous pick's effort does not survive it (dsh `selectModel` builds
    // `selected` without an effort and the override drops the inherited
    // one — the ACP "provider default" choice lands here too).
    mailbox.apply_selection(&crate::plugin_shell::RouteSelection {
        provider: Some("p".to_owned()),
        model: Some("m".to_owned()),
        reasoning_effort: None,
    });
    assert_eq!(
        mailbox.declared_options(),
        AgentOptions {
            provider: Some("p".to_owned()),
            model: Some("m".to_owned()),
            reasoning_effort: None,
            max_tokens: Some(64),
        },
        "a pick without an effort clears the previous effort on the same route"
    );
    // A route change naming an effort installs it; a half pick without one
    // clears it as well (the pick is the whole selection's effort).
    mailbox.apply_selection(&crate::plugin_shell::RouteSelection {
        provider: Some("r".to_owned()),
        model: Some("x".to_owned()),
        reasoning_effort: effort("max"),
    });
    assert_eq!(mailbox.declared_options().reasoning_effort, effort("max"));
    mailbox.apply_selection(&crate::plugin_shell::RouteSelection {
        provider: Some("r".to_owned()),
        reasoning_effort: None,
        ..Default::default()
    });
    assert_eq!(
        mailbox.declared_options(),
        AgentOptions {
            provider: Some("r".to_owned()),
            model: Some("x".to_owned()),
            reasoning_effort: None,
            max_tokens: Some(64),
        },
        "a half pick keeps the other route half and names no effort"
    );
    assert!(mailbox.route().is_some(), "the query route facts follow");
}

/// One logged `request/header` payload as a previous instance wrote it.
fn resumed_header_data(
    provider: &str,
    model: &str,
    effort: Option<&str>,
    defaulted: bool,
) -> serde_json::Value {
    serde_json::to_value(fr_wire::event::RequestHeaderData {
        header: fr_wire::event::EpochHeader {
            config: fr_wire::call_config::CallConfig {
                provider: provider.to_owned(),
                model: model.to_owned(),
                controls: fr_wire::call_config::CallControls {
                    reasoning_effort: effort.map(fr_wire::ReasoningEffortId::new),
                    ..fr_wire::call_config::CallControls::default()
                },
            },
            adapter_defaults: defaulted.then_some(fr_wire::call_config::AdapterDefaults {
                reasoning_effort: Some(fr_wire::TrueOnly),
                max_tokens: None,
            }),
            tools: None,
        },
        reason: fr_wire::event::RequestHeaderReason::Initial,
        starts_series: None,
        extra: fr_wire::RawObject::new(),
    })
    .expect("request header data")
}

/// Seeds one persisted session whose previous instance ran turn 1 under
/// the given request header (a header sits inside an open turn).
fn seed_resumed_session(
    root: &std::path::Path,
    vocabulary: &fr_session::vocabulary::EventVocabulary,
    id: &str,
    data: serde_json::Value,
) {
    let service = fr_session_store::service::SessionService::new(
        root,
        vocabulary.clone(),
        Arc::new(|| 1_700_000_000_000_i64),
        Arc::new(|_warning: String| {}),
    )
    .expect("assemble the seeding service");
    let mut service = service;
    fr_session_store::service::dispatch(
        fr_session_store::service::METHOD_SESSION_CREATE,
        format!(r#"{{"id":"{id}","meta":{{"cwd":"/repo"}}}}"#).as_bytes(),
        &mut service,
    )
    .expect("seed create");
    let turn_start = serde_json::to_value(fr_wire::event::TurnStartData {
        turn: 1,
        extra: fr_wire::RawObject::new(),
    })
    .expect("turn start data");
    let turn_end = serde_json::to_value(fr_wire::event::TurnEndData {
        turn: 1,
        reason: fr_wire::event::TurnEndReason::Known(fr_wire::event::TurnEndReasonKind::Completed),
        extra: fr_wire::RawObject::new(),
    })
    .expect("turn end data");
    for (type_name, event) in [
        ("turn/start", turn_start),
        ("request/header", data),
        ("turn/end", turn_end),
    ] {
        fr_session_store::service::dispatch(
            fr_session_store::service::METHOD_SESSION_APPEND,
            &serde_json::to_vec(&serde_json::json!({
                "id": id, "type": type_name, "data": event,
            }))
            .expect("append payload"),
            &mut service,
        )
        .unwrap_or_else(|error| panic!("seed {type_name}: {error}"));
    }
    service.teardown().expect("release the write claims");
}

/// A resume that names the route but no effort continues the effort the
/// session last ran with explicitly (dsh: a resume's options are not a
/// pick; `selection.current = picked ?? loggedHeader.config` keeps the
/// logged selection, effort included). An adapter-defaulted logged effort
/// and another route's effort continue nothing.
#[test]
fn resume_continues_the_logged_explicit_effort() {
    let root = std::env::temp_dir().join(format!(
        "fr-agent-loop-resume-effort-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .expect("clock")
            .as_nanos()
    ));
    let _guard = LifecycleTempRoot(root.clone());
    let vocabulary = fr_session::vocabulary::EventVocabulary::core();
    seed_resumed_session(
        &root,
        &vocabulary,
        "r-explicit",
        resumed_header_data("p", "m", Some("high"), false),
    );
    seed_resumed_session(
        &root,
        &vocabulary,
        "r-defaulted",
        resumed_header_data("p", "m", Some("high"), true),
    );
    seed_resumed_session(
        &root,
        &vocabulary,
        "r-other",
        resumed_header_data("p", "other", Some("high"), false),
    );
    let (state, service) = lifecycle_state(&root);
    let declared = |id: &str, provider: Option<&str>, model: Option<&str>| {
        let payload = serde_json::json!({
            "sessionId": id,
            "provider": provider,
            "model": model,
            "reasoningEffort": null,
            "maxTokens": null,
        });
        dispatch_lifecycle(METHOD_RESUME, payload.to_string().as_bytes(), &state)
            .expect("the resume arm serves")
            .expect("the resume arm succeeds");
        state
            .sessions
            .sessions
            .lock()
            .expect("session map lock")
            .get(id)
            .expect("the resumed session's mailbox")
            .declared_options()
    };
    assert_eq!(
        declared("r-explicit", Some("p"), Some("m")).reasoning_effort,
        Some(fr_wire::ReasoningEffortId::new("high")),
        "the same route's explicit effort continues"
    );
    assert_eq!(
        declared("r-defaulted", Some("p"), Some("m")).reasoning_effort,
        None,
        "an adapter-defaulted effort is not a conversation choice"
    );
    assert_eq!(
        declared("r-other", Some("p"), Some("m")).reasoning_effort,
        None,
        "another route's effort does not follow the resume"
    );
    lifecycle_teardown(&state, service);
}

/// An empty route half refuses by name at the boundary: it would ride
/// every later request's seed and trip the loop's "has no provider/model"
/// diagnostic, which names neither the empty field nor the declared route.
#[test]
fn set_options_refuses_an_empty_route_half() {
    let map = empty_map();
    let _mailbox = session_mailbox(&map, "s1");
    let error = dispatch(
        METHOD_SET_OPTIONS,
        br#"{"sessionId":"s1","provider":"p","model":""}"#,
        &map,
    )
    .expect_err("an empty model refuses");
    assert_eq!(error, "set-options: model must not be empty");
    let error = dispatch(
        METHOD_SET_OPTIONS,
        br#"{"sessionId":"s1","provider":""}"#,
        &map,
    )
    .expect_err("an empty provider refuses");
    assert_eq!(error, "set-options: provider must not be empty");
    let status: serde_json::Value = serde_json::from_slice(
        &dispatch(METHOD_STATUS, br#"{"sessionId":"s1"}"#, &map).expect("status"),
    )
    .expect("json");
    assert!(
        status.get("model").is_none() && status.get("provider").is_none(),
        "the refusal changes no declared field"
    );
}

/// The parent dispose retires the session realm and drops the
/// registry entry; a second dispose fails closed.
#[test]
fn parent_dispose_retires_the_session_realm() {
    let fake = Box::leak(Box::new(RealmFake::new()));
    let state = parent_state(fake);
    let payload = serde_json::json!({ "sessionId": "s1", "cwd": "/repo" });
    parent_lifecycle_arm(&state, payload.to_string().as_bytes(), LifecycleArm::Create)
        .expect("create registers the realm");
    assert!(
        !state
            .shared
            .realms
            .lock()
            .expect("realm registry lock")
            .is_empty()
    );
    let (entered_tx, entered_rx) = std::sync::mpsc::channel();
    let (release_tx, release_rx) = std::sync::mpsc::channel();
    *fake.retire_entered.lock().expect("entered lock") = Some(entered_tx);
    *fake.retire_release.lock().expect("release lock") = Some(release_rx);
    dispatch_lifecycle(METHOD_DISPOSE, br#"{"sessionId":"s1"}"#, &state)
        .expect("the dispose arm serves")
        .expect("dispose succeeds");
    assert_eq!(
        entered_rx
            .recv_timeout(std::time::Duration::from_secs(2))
            .expect("the retire worker starts"),
        3,
        "the retire worker target arrives after dispose already returned"
    );
    assert!(
        fake.retires().is_empty(),
        "dispose returns while the retire worker is still blocked"
    );
    release_tx.send(7).expect("release the retire worker");
    super::lifecycle::join_retire_workers(&state);
    assert_eq!(fake.retires(), vec![3], "the child handle is retired");
    assert!(
        state
            .shared
            .realms
            .lock()
            .expect("realm registry lock")
            .is_empty(),
        "the registry entry is dropped"
    );
    let error = dispatch_lifecycle(METHOD_DISPOSE, br#"{"sessionId":"s1"}"#, &state)
        .expect("the dispose arm serves")
        .expect_err("a second dispose refuses");
    assert_eq!(error, "agent \"s1\" is not registered");
}

/// Role adoption is fail-closed: an unadopted activation refuses
/// session methods without minting mailboxes, the first CREATE adopts
/// Parent, the first ADOPT adopts Child, and ADOPT refuses on any
/// adopted role (spec: 未采用角色失败关闭).
#[test]
fn unadopted_activation_refuses_session_calls() {
    let state = ShellState::new(quiet_outbound());

    let error = dispatch_routed(
        METHOD_SEND,
        input_payload("early").to_string().as_bytes(),
        &state,
    )
    .expect_err("no role, no realm, no service");
    assert_eq!(error, "agent \"s1\" is not registered");
    assert_eq!(super::current_role(&state.shared), Role::Undefined);
    assert!(
        state
            .sessions
            .sessions
            .lock()
            .expect("session map lock")
            .is_empty()
    );

    // The first CREATE adopts Parent before any leg can refuse; in
    // this test environment the artifact search may still resolve
    // (the workspace builds the real dylib next to the test binary),
    // so the refusal leg is environment-dependent — the role is not.
    let error = dispatch_lifecycle(
        METHOD_CREATE,
        br#"{"sessionId":"s1","cwd":"/repo"}"#,
        &state,
    )
    .expect("the create arm serves")
    .expect_err("the arm refuses without a scripted realm host");
    assert_ne!(error, "");
    assert_eq!(
        super::current_role(&state.shared),
        Role::Parent,
        "the first create adopts Parent"
    );

    // ADOPT refuses on the adopted parent.
    let error = dispatch_lifecycle(METHOD_REALM_ADOPT, br#"{"role":"child"}"#, &state)
        .expect("the adopt arm serves")
        .expect_err("the parent refuses the handshake");
    assert!(error.contains("not served on the parent"));

    // A child adopted first serves CREATE locally (the lifecycle
    // integration tests cover that arm); a second ADOPT refuses.
    let child = ShellState::new(quiet_outbound());
    realm_adopt_handshake(&child, crate::realm_parent::REALM_ADOPT_PAYLOAD)
        .expect("the handshake adopts");
    assert_eq!(super::current_role(&child.shared), Role::Child);
    let error = dispatch_lifecycle(METHOD_REALM_ADOPT, br#"{"role":"child"}"#, &child)
        .expect("the adopt arm serves")
        .expect_err("the second handshake refuses");
    assert!(error.contains("already completed"));
    let error = dispatch_lifecycle(METHOD_REALM_ADOPT, br#"{"role":"parent"}"#, &child)
        .expect("the adopt arm serves")
        .expect_err("the wrong role word refuses");
    assert!(error.contains("\"parent\" is not supported"));
}

// --- Configured-agents startup wiring (36e): the production driver
// over the scripted realm host, plus the setup/teardown thread
// discipline.

/// The startup-wiring host fake: the setup legs answer and record
/// quietly; the emit and realm entries record for the assertions.
struct StartupHost {
    grants: Mutex<Vec<(String, String)>>,
    requires: Mutex<Vec<(String, u32, Vec<u8>)>>,
    emits: Mutex<Vec<(String, Vec<u8>)>>,
    realm_requires: Mutex<Vec<RecordedRequire>>,
    next_realm: std::sync::atomic::AtomicU64,
}

impl StartupHost {
    fn new() -> Self {
        Self {
            grants: Mutex::new(Vec::new()),
            requires: Mutex::new(Vec::new()),
            emits: Mutex::new(Vec::new()),
            realm_requires: Mutex::new(Vec::new()),
            next_realm: std::sync::atomic::AtomicU64::new(41),
        }
    }
}

unsafe extern "C" fn startup_require(
    host: *mut c_void,
    service: *const u8,
    service_len: usize,
    method: u32,
    in_data: *const u8,
    in_len: usize,
    out_buf: *mut u8,
    cap: usize,
    out_len: *mut usize,
) -> i32 {
    // SAFETY: the handle aliases the test-owned fake; the slices are
    // valid for this call per the vtable contract.
    let fake = unsafe { &*(host.cast::<StartupHost>()) };
    // SAFETY: same slice contract as above.
    let service =
        unsafe { std::str::from_utf8(fr_host_link::read_host_slice(service, service_len)) }
            .expect("utf-8 service")
            .to_owned();
    // SAFETY: same slice contract as above.
    let payload = unsafe { fr_host_link::read_host_slice(in_data, in_len) }.to_vec();
    fake.requires
        .lock()
        .expect("requires lock")
        .push((service, method, payload));
    let body = "{}";
    // SAFETY: the caller-owned buffer contract.
    if unsafe { write_out(body.as_bytes(), out_buf, cap, out_len) } {
        STATUS_OK
    } else {
        dougong_abi::STATUS_CAPACITY
    }
}

unsafe extern "C" fn startup_grant(
    host: *mut c_void,
    target: *const u8,
    target_len: usize,
    granted: *const u8,
    granted_len: usize,
) -> i32 {
    // SAFETY: the handle aliases the test-owned fake; both name
    // slices are readable for their lengths per the vtable contract.
    let fake = unsafe { &*(host.cast::<StartupHost>()) };
    // SAFETY: same slice contract as above.
    let target = unsafe { std::str::from_utf8(fr_host_link::read_host_slice(target, target_len)) }
        .unwrap_or_default()
        .to_owned();
    // SAFETY: same slice contract as above.
    let granted =
        unsafe { std::str::from_utf8(fr_host_link::read_host_slice(granted, granted_len)) }
            .unwrap_or_default()
            .to_owned();
    fake.grants
        .lock()
        .expect("grants lock")
        .push((target, granted));
    STATUS_OK
}

unsafe extern "C" fn startup_emit(
    host: *mut c_void,
    event: *const u8,
    event_len: usize,
    payload: *const u8,
    payload_len: usize,
) -> i32 {
    // SAFETY: the handle aliases the test-owned fake; both slices
    // are valid for this call per the vtable contract.
    let fake = unsafe { &*(host.cast::<StartupHost>()) };
    // SAFETY: same slice contract as above.
    let event = unsafe { std::str::from_utf8(fr_host_link::read_host_slice(event, event_len)) }
        .expect("utf-8 event")
        .to_owned();
    // SAFETY: same slice contract as above.
    let payload = unsafe { fr_host_link::read_host_slice(payload, payload_len) }.to_vec();
    fake.emits
        .lock()
        .expect("emits lock")
        .push((event, payload));
    STATUS_OK
}

unsafe extern "C" fn startup_realm_spawn(
    host: *mut c_void,
    realm: u64,
    _path: *const u8,
    _path_len: usize,
    _config: *const u8,
    _config_len: usize,
    out_buf: *mut u8,
    cap: usize,
    out_len: *mut usize,
) -> i32 {
    // SAFETY: the handle aliases the test-owned fake.
    let fake = unsafe { &*(host.cast::<StartupHost>()) };
    let realm = if realm == 0 {
        fake.next_realm
            .fetch_add(1, std::sync::atomic::Ordering::SeqCst)
    } else {
        realm
    };
    let body = format!(r#"{{"realm":{realm},"child":3,"state":"active"}}"#);
    // SAFETY: the caller-owned buffer contract.
    if unsafe { write_out(body.as_bytes(), out_buf, cap, out_len) } {
        STATUS_OK
    } else {
        dougong_abi::STATUS_CAPACITY
    }
}

unsafe extern "C" fn startup_realm_require(
    host: *mut c_void,
    realm: u64,
    service: *const u8,
    service_len: usize,
    method: u32,
    in_data: *const u8,
    in_len: usize,
    out_buf: *mut u8,
    cap: usize,
    out_len: *mut usize,
) -> i32 {
    // SAFETY: the handle aliases the test-owned fake; the slices are
    // valid for this call per the vtable contract.
    let fake = unsafe { &*(host.cast::<StartupHost>()) };
    // SAFETY: same slice contract as above.
    let service =
        unsafe { std::str::from_utf8(fr_host_link::read_host_slice(service, service_len)) }
            .expect("utf-8 service")
            .to_owned();
    // SAFETY: same slice contract as above.
    let payload = unsafe { fr_host_link::read_host_slice(in_data, in_len) }.to_vec();
    fake.realm_requires
        .lock()
        .expect("realm requires lock")
        .push((realm, service, method, payload));
    let body = if method == METHOD_REALM_ADOPT {
        r#"{"adopted":true}"#
    } else {
        r#"{"sessionId":"s1"}"#
    };
    // SAFETY: the caller-owned buffer contract.
    if unsafe { write_out(body.as_bytes(), out_buf, cap, out_len) } {
        STATUS_OK
    } else {
        dougong_abi::STATUS_CAPACITY
    }
}

unsafe extern "C" fn startup_realm_retire(_host: *mut c_void, _child: u64) -> i32 {
    STATUS_OK
}

/// Builds the host vtable over the startup fake.
fn startup_host_exports(fake: &'static StartupHost) -> HostExports {
    HostExports {
        host_handle: std::ptr::from_ref(fake).cast_mut().cast::<c_void>(),
        require: startup_require,
        emit: startup_emit,
        grant: startup_grant,
        dispatch: crate::outbound::noop_dispatch,
        realm_spawn: startup_realm_spawn,
        realm_retire: startup_realm_retire,
        realm_require: startup_realm_require,
        ..fr_wire::vtable::inert_host_exports()
    }
}

/// One minimal configured entry (`configured_agents::ConfiguredAgent`
/// literal with every option set for the payload assertions).
fn full_entry() -> crate::configured_agents::ConfiguredAgent {
    crate::configured_agents::ConfiguredAgent {
        id: "worker".to_owned(),
        session_id: None,
        provider: Some("deepseek-official".to_owned()),
        model: Some("deepseek-flash".to_owned()),
        reasoning_effort: Some("high".to_owned()),
        max_tokens: Some(8192),
        cwd: Some("/repo".to_owned()),
        resume_session_id: None,
    }
}

/// The startup driver drives the create arm over the realm with the
/// camelCase wire payload and registers the session's realm (spec:
/// 配置 agent 无 session-id 直建新会话).
#[test]
fn configured_startup_drives_the_create_arm_over_the_realm() {
    let fake = Box::leak(Box::new(StartupHost::new()));
    let state = ShellState::new(Outbound::new(startup_host_exports(fake)));
    let driver = super::ParentStartupDriver {
        outbound: state.sessions.outbound,
        shared: &state.shared,
    };
    crate::configured_agents::run_startup(&[full_entry()], &driver);

    let requires = fake
        .realm_requires
        .lock()
        .expect("realm requires lock")
        .clone();
    assert_eq!(
        requires.len(),
        2,
        "handshake then the routed CREATE: {requires:?}"
    );
    assert_eq!(requires[0].2, METHOD_REALM_ADOPT);
    assert_eq!(requires[1].2, METHOD_CREATE);
    let create: serde_json::Value =
        serde_json::from_slice(&requires[1].3).expect("create payload json");
    let session_id = create["sessionId"].as_str().expect("the session id");
    assert!(
        session_id.starts_with("worker-session-"),
        "the fresh combined id shape: {session_id}"
    );
    assert_eq!(create["cwd"], "/repo");
    assert_eq!(create["provider"], "deepseek-official");
    assert_eq!(create["model"], "deepseek-flash");
    assert_eq!(create["reasoningEffort"], "high");
    assert_eq!(create["maxTokens"], 8192);
    assert!(
        state
            .shared
            .realms
            .lock()
            .expect("realm registry lock")
            .contains_key(session_id),
        "the session's realm is registered"
    );
}

/// The failure report warns and emits the dsh event verbatim; once
/// the gate stops (teardown began), reports are suppressed (spec:
/// 启动失败事件随插件处置抑制).
#[test]
fn configured_startup_reports_failures_and_suppresses_them_after_stop() {
    use crate::configured_agents::LifecycleDriver as _;
    let fake = Box::leak(Box::new(StartupHost::new()));
    let state = ShellState::new(Outbound::new(startup_host_exports(fake)));
    let driver = super::ParentStartupDriver {
        outbound: state.sessions.outbound,
        shared: &state.shared,
    };
    let report = crate::configured_agents::FailureReport {
        config_id: "worker".to_owned(),
        action: "restore",
        session_id: "exact-1".to_owned(),
        error: "boom".to_owned(),
    };
    driver.report_failure(&report);
    let emits = fake.emits.lock().expect("emits lock").clone();
    assert_eq!(emits.len(), 1);
    assert_eq!(
        emits[0].0,
        fr_wire::services::events::EVENT_AGENT_LOOP_CONFIG_START_FAILED
    );
    let payload: serde_json::Value = serde_json::from_slice(&emits[0].1).expect("payload json");
    assert_eq!(payload["sessionId"], "exact-1");
    assert_eq!(payload["error"], "boom");

    state.shared.startup.stop();
    driver.report_failure(&report);
    assert_eq!(
        fake.emits.lock().expect("emits lock").len(),
        1,
        "teardown suppresses the late report"
    );
}

/// setup spawns the configured-startup thread and teardown joins it
/// before returning (spec: 启动线程随插件 teardown 汇合).
#[test]
fn configured_startup_thread_joins_before_teardown_returns() {
    let fake = Box::leak(Box::new(StartupHost::new()));
    let host = startup_host_exports(fake);
    let config = br#"{"agents":[{"id":"worker","cwd":"/repo"}]}"#;
    // SAFETY: `setup` is the ABI entry the loader calls once per
    // activation; the vtable and config bytes stay alive for the
    // call, and the returned handle is torn down below.
    let handle = unsafe { super::setup(std::ptr::from_ref(&host), config.as_ptr(), config.len()) };
    assert!(!handle.is_null(), "setup declines: {config:?}");
    // SAFETY: the handle is the Box pointer `setup` leaked; teardown
    // consumes it exactly once.
    unsafe { super::teardown(handle) };
    let requires = fake
        .realm_requires
        .lock()
        .expect("realm requires lock")
        .clone();
    assert!(
        requires
            .iter()
            .any(|(_, _, method, _)| *method == METHOD_CREATE),
        "the startup thread drove the create arm before the join: {requires:?}"
    );
}
