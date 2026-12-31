// Rust guideline compliant 2026-12-31
//! Archive admission unit tests for the agent turn family.

use std::ffi::c_void;

use dougong_abi::{HostExports, STATUS_OK};
use serde_json::{Value, json};

use super::archive_admission::{activity_for, prepend_activity, stop_sessions};
use super::{CancelCause, InboundCommand, SessionMap, session_mailbox};
use crate::outbound::Outbound;
use crate::phase::AgentStatus;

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

#[test]
fn archive_activity_reports_turn_only_while_running_and_delegates() {
    let map = empty_map();
    let running = session_mailbox(&map, "running");
    running.status_cell().store(AgentStatus::Running);
    let _idle = session_mailbox(&map, "idle");

    let own = activity_for(&map, "running");
    assert_eq!(own, vec![json!({ "kind": "turn" })]);
    let chain = serde_json::to_vec(&json!([{ "kind": "probe" }])).expect("chain");
    let merged: Value =
        serde_json::from_slice(&prepend_activity(&own, &chain)).expect("merged json");
    assert_eq!(
        merged,
        json!([{ "kind": "turn" }, { "kind": "probe" }]),
        "the own entry precedes later providers"
    );

    assert_eq!(activity_for(&map, "idle"), Vec::<Value>::new());
    assert_eq!(activity_for(&map, "cold-or-unknown"), Vec::<Value>::new());
    let idle_chain = serde_json::to_vec(&json!([{ "kind": "probe" }])).expect("chain");
    assert_eq!(
        prepend_activity(&activity_for(&map, "idle"), &idle_chain),
        idle_chain,
        "an idle session returns the next provider's chain unchanged"
    );
}

#[test]
fn archive_stop_cancels_running_turns_with_user_cause_and_discards_inbox() {
    let map = empty_map();
    let first = session_mailbox(&map, "running-one");
    first.status_cell().store(AgentStatus::Running);
    let second = session_mailbox(&map, "running-two");
    // Undrained commands count as running work (the status_reply rule).
    second.enqueue(InboundCommand::Input {
        target: crate::inbox::InboxTarget::NextTurn,
        message: serde_json::from_value(json!({
            "role": "user",
            "id": "m1",
            "content": [{ "type": "text", "text": "queued" }],
            "source": { "kind": "user" },
        }))
        .expect("fixture message"),
        wakeup: true,
    });
    let idle = session_mailbox(&map, "already-idle");
    assert_eq!(idle.drain_commands(), Vec::new());

    stop_sessions(
        &map,
        &[
            "running-one".to_owned(),
            "already-idle".to_owned(),
            "nobody".to_owned(),
            "running-two".to_owned(),
        ],
    );

    assert_eq!(
        first.drain_commands(),
        vec![InboundCommand::Cancel {
            cause: CancelCause::User,
            keep_inbox: false,
        }],
        "a running session receives one user cancel that discards the inbox"
    );
    assert!(first.cancel_pending());
    let commands = second.drain_commands();
    assert_eq!(
        commands.last(),
        Some(&InboundCommand::Cancel {
            cause: CancelCause::User,
            keep_inbox: false,
        }),
        "a session with undrained commands is running and also receives the cancel"
    );
    assert!(second.cancel_pending());
    assert_eq!(idle.drain_commands(), Vec::new());
    assert!(!idle.cancel_pending());
}
