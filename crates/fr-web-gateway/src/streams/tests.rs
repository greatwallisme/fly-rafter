// Rust guideline compliant 2026-11-23
//! The stream table and assistant fold tests (REQ-FR-WEB-SESSION-STREAM-2/4).

use serde_json::{Value, json};

use super::{Follow, StreamTable, Subscription};

fn follow(session_id: &str, next_seq: i64) -> Follow {
    Follow {
        session_id: session_id.to_owned(),
        next_seq,
        include_assistant: false,
    }
}

fn assistant_follow(session_id: &str, next_seq: i64, cut: u64) -> (Option<Follow>, u64) {
    (
        Some(Follow {
            session_id: session_id.to_owned(),
            next_seq,
            include_assistant: true,
        }),
        cut,
    )
}

/// Decodes the queued frames of one poll into JSON values.
fn decode(outcome: &super::PollOutcome) -> Vec<Value> {
    outcome
        .downlinks
        .iter()
        .map(|text| serde_json::from_str(text).expect("frame is JSON"))
        .collect()
}

fn event(seq: i64) -> Value {
    json!({ "type": "user/message", "seq": seq, "time": 0, "data": {} })
}

#[test]
fn mux_poll_is_empty_for_a_quiet_stream() {
    let mut table = StreamTable::new();
    table.open(
        "s1",
        vec![],
        Some(Subscription::Follow(follow("A", 3))),
        0,
        None,
    );
    let outcome = table.poll(&["s1".to_owned()]);
    assert_eq!(outcome.downlinks.len(), 0);
    assert_eq!(outcome.closed.len(), 0);
}

#[test]
fn mux_poll_drains_the_queue_in_order_once() {
    let mut table = StreamTable::new();
    table.open(
        "s1",
        vec![json!({"type":"snapshot","n":1}), json!({"type":"event"})],
        Some(Subscription::Follow(follow("A", 0))),
        0,
        None,
    );
    let first = table.poll(&["s1".to_owned()]);
    let frames = decode(&first);
    assert_eq!(frames.len(), 2);
    assert_eq!(frames[0]["value"]["type"], "snapshot");
    assert_eq!(frames[1]["value"]["type"], "event");
    assert_eq!(
        frames[0]["type"], "item",
        "frames ride the mux item envelope"
    );
    let second = table.poll(&["s1".to_owned()]);
    assert_eq!(second.downlinks.len(), 0, "frames are drained once");
}

#[test]
fn mux_poll_reports_terminated_streams() {
    // A stream with no live tail queues its opening frames then `end`; the poll
    // that delivers `end` reports the id closed and subsequent polls never see it.
    let mut table = StreamTable::new();
    table.open("s1", vec![json!({"type":"snapshot"})], None, 0, None);
    let outcome = table.poll(&["s1".to_owned()]);
    let frames = decode(&outcome);
    assert_eq!(frames.len(), 2, "opening frame plus end");
    assert_eq!(frames[1]["type"], "end");
    assert_eq!(outcome.closed, vec!["s1".to_owned()]);
    assert!(!table.is_open("s1"));
    assert_eq!(table.poll(&["s1".to_owned()]).downlinks.len(), 0);
}

#[test]
fn cancel_and_mux_close_discard_queued_frames() {
    let mut table = StreamTable::new();
    table.open(
        "a",
        vec![json!({"type":"snapshot"})],
        Some(Subscription::Follow(follow("A", 0))),
        0,
        None,
    );
    table.open(
        "b",
        vec![json!({"type":"snapshot"})],
        Some(Subscription::Follow(follow("B", 0))),
        0,
        None,
    );
    table.deliver_event("A", &event(0));
    table.deliver_event("B", &event(0));
    table.cancel("a");
    table.cancel("b");
    let outcome = table.poll(&["a".to_owned(), "b".to_owned()]);
    assert_eq!(outcome.downlinks.len(), 0, "cancelled queues are dropped");
}

#[test]
fn durable_events_reach_the_follower_in_order() {
    let mut table = StreamTable::new();
    table.open(
        "s1",
        vec![],
        Some(Subscription::Follow(follow("A", 3))),
        0,
        None,
    );
    table.deliver_event("A", &event(3));
    table.deliver_event("A", &event(4));
    let frames = decode(&table.poll(&["s1".to_owned()]));
    assert_eq!(frames.len(), 2);
    assert_eq!(frames[0]["value"]["type"], "event");
    assert_eq!(frames[0]["value"]["event"]["seq"], 3);
    assert_eq!(frames[1]["value"]["event"]["seq"], 4);
    assert!(table.is_open("s1"), "an in-order stream is not terminated");
}

#[test]
fn a_sequence_gap_terminates_the_stream() {
    let mut table = StreamTable::new();
    table.open(
        "s1",
        vec![],
        Some(Subscription::Follow(follow("A", 3))),
        0,
        None,
    );
    table.deliver_event("A", &event(5));
    let frames = decode(&table.poll(&["s1".to_owned()]));
    // dsh sends only the `error` terminal frame (no trailing `end`).
    assert_eq!(frames.len(), 1, "the error frame alone");
    assert_eq!(frames[0]["type"], "error");
    assert_eq!(frames[0]["error"]["code"], "gateway/internal");
    assert!(
        frames[0]["error"]["message"]
            .as_str()
            .expect("message")
            .contains("skipped seq 3"),
        "{:?}",
        frames[0]["error"]["message"]
    );
}

#[test]
fn a_replayed_event_below_the_cursor_is_dropped() {
    let mut table = StreamTable::new();
    table.open(
        "s1",
        vec![],
        Some(Subscription::Follow(follow("A", 4))),
        0,
        None,
    );
    table.deliver_event("A", &event(3));
    assert_eq!(decode(&table.poll(&["s1".to_owned()])).len(), 0);
    assert!(table.is_open("s1"));
}

#[test]
fn events_for_another_session_do_not_reach_the_follower() {
    let mut table = StreamTable::new();
    table.open(
        "s1",
        vec![],
        Some(Subscription::Follow(follow("A", 0))),
        0,
        None,
    );
    table.deliver_event("B", &event(0));
    assert_eq!(decode(&table.poll(&["s1".to_owned()])).len(), 0);
}

#[test]
fn session_created_replays_the_missing_suffix() {
    let mut table = StreamTable::new();
    table.open(
        "s1",
        vec![],
        Some(Subscription::Follow(follow("A", 3))),
        0,
        None,
    );
    table.deliver_created("A", &[event(4), event(3)]);
    let frames = decode(&table.poll(&["s1".to_owned()]));
    assert_eq!(frames.len(), 2, "both suffix events land in seq order");
    assert_eq!(frames[0]["value"]["event"]["seq"], 3);
    assert_eq!(frames[1]["value"]["event"]["seq"], 4);
}

#[test]
fn session_disposed_ends_the_followers() {
    let mut table = StreamTable::new();
    table.open(
        "s1",
        vec![],
        Some(Subscription::Follow(follow("A", 0))),
        0,
        None,
    );
    table.dispose_session("A");
    let frames = decode(&table.poll(&["s1".to_owned()]));
    assert_eq!(frames.len(), 1);
    assert_eq!(frames[0]["type"], "end");
    assert!(!table.is_open("s1"));
}

#[test]
fn a_revision_reset_clears_the_active_attempt() {
    let mut table = StreamTable::new();
    // A live attempt at revision 2.
    table.accept_assistant(
        "A",
        &[
            json!({"type":"start","attemptId":"a1","revision":1,"turn":1,"step":1}),
            json!({"type":"chunk","attemptId":"a1","revision":2,"index":0,"time":0,"chunk":{}}),
        ],
        0,
    );
    assert!(
        table.assistant_snapshot("A").get("activeAttempt").is_some(),
        "the attempt is active at revision 2"
    );
    // A fresh lifecycle `start` at revision 1 clears the old attempt and starts
    // over: the new start's revision (1) equals current+1 only after the reset.
    table.accept_assistant(
        "A",
        &[json!({"type":"start","attemptId":"a2","revision":1,"turn":2,"step":1})],
        0,
    );
    let snapshot = table.assistant_snapshot("A");
    assert_eq!(snapshot["revision"], 1);
    assert_eq!(snapshot["activeAttempt"]["attemptId"], "a2");
}

#[test]
fn a_non_contiguous_chunk_abandons_the_attempt() {
    let mut table = StreamTable::new();
    table.accept_assistant(
        "A",
        &[
            json!({"type":"start","attemptId":"a1","revision":1,"turn":1,"step":1}),
            json!({"type":"chunk","attemptId":"a1","revision":2,"index":0,"time":0,"chunk":{}}),
            json!({"type":"chunk","attemptId":"a1","revision":3,"index":1,"time":0,"chunk":{}}),
        ],
        0,
    );
    assert_eq!(
        table.assistant_snapshot("A")["activeAttempt"]["nextIndex"],
        2
    );
    // An index past the dense next position abandons the attempt.
    table.accept_assistant(
        "A",
        &[json!({"type":"chunk","attemptId":"a1","revision":4,"index":4,"time":0,"chunk":{}})],
        0,
    );
    assert!(
        table.assistant_snapshot("A").get("activeAttempt").is_none(),
        "a non-contiguous chunk abandons the attempt"
    );
}

#[test]
fn only_frames_after_the_opening_cut_are_forwarded() {
    let mut table = StreamTable::new();
    // Two frames are accepted before the follower opens (ordinal 1 and 2).
    table.accept_assistant(
        "A",
        &[
            json!({"type":"start","attemptId":"a1","revision":1,"turn":1,"step":1}),
            json!({"type":"chunk","attemptId":"a1","revision":2,"index":0,"time":0,"chunk":{}}),
        ],
        0,
    );
    let cut = table.assistant_ordinal("A");
    let (follow, cut) = assistant_follow("A", 0, cut);
    table.open("s1", vec![], follow.map(Subscription::Follow), cut, None);
    // A later chunk (ordinal 3) is forwarded; nothing at or below the cut is.
    table.accept_assistant(
        "A",
        &[json!({"type":"chunk","attemptId":"a1","revision":3,"index":1,"time":0,"chunk":{}})],
        0,
    );
    let frames = decode(&table.poll(&["s1".to_owned()]));
    assert_eq!(frames.len(), 1);
    assert_eq!(frames[0]["value"]["type"], "assistant-stream");
    assert_eq!(frames[0]["value"]["frame"]["type"], "chunk");
    assert_eq!(frames[0]["value"]["frame"]["index"], 1);
}

#[test]
fn a_follower_without_assistant_opt_in_receives_no_assistant_frames() {
    let mut table = StreamTable::new();
    table.open(
        "s1",
        vec![],
        Some(Subscription::Follow(follow("A", 0))),
        0,
        None,
    );
    table.accept_assistant(
        "A",
        &[json!({"type":"start","attemptId":"a1","revision":1,"turn":1,"step":1})],
        0,
    );
    assert_eq!(decode(&table.poll(&["s1".to_owned()])).len(), 0);
}

#[test]
fn the_fold_snapshot_carries_the_revision_and_active_attempt() {
    let mut table = StreamTable::new();
    table.accept_assistant(
        "A",
        &[
            json!({"type":"start","attemptId":"a1","revision":1,"turn":1,"step":1}),
            json!({"type":"chunk","attemptId":"a1","revision":2,"index":0,"time":0,"chunk":{}}),
        ],
        7,
    );
    let snapshot = table.assistant_snapshot("A");
    assert_eq!(snapshot["revision"], 2);
    assert_eq!(snapshot["activeAttempt"]["attemptId"], "a1");
    assert_eq!(snapshot["activeAttempt"]["startedAfterSeq"], 7);
    assert_eq!(snapshot["activeAttempt"]["nextIndex"], 1);
}

#[test]
fn session_disposed_clears_the_fold() {
    let mut table = StreamTable::new();
    table.accept_assistant(
        "A",
        &[json!({"type":"start","attemptId":"a1","revision":1,"turn":1,"step":1})],
        0,
    );
    assert!(table.assistant_snapshot("A").get("activeAttempt").is_some());
    table.dispose_session("A");
    assert_eq!(table.assistant_snapshot("A")["revision"], 0);
    assert!(table.assistant_snapshot("A").get("activeAttempt").is_none());
}

#[test]
fn a_follow_subscription_decodes_each_shape() {
    assert_eq!(Follow::from_value(&Value::Null).expect("null"), None);
    let parsed = Follow::from_value(&json!({
        "sessionId": "s1",
        "nextSeq": 4,
        "includeAssistant": true,
    }))
    .expect("decodes");
    assert_eq!(
        parsed,
        Some(Follow {
            session_id: "s1".to_owned(),
            next_seq: 4,
            include_assistant: true,
        })
    );
    Follow::from_value(&json!({ "nextSeq": 4 })).unwrap_err();
}

#[test]
fn push_control_skips_a_stream_reused_under_another_principal() {
    // The broadcast authorizes against a snapshot's (id, principal); if the id is
    // reused by another principal before the push, the frame must NOT be delivered.
    use fr_wire::access::Principal;
    let mut table = StreamTable::new();
    table.reserve_control("c1", Principal::other("guest", "g1"));
    let authorized = vec![("c1".to_owned(), Principal::owner())];
    table.push_control(&authorized, &json!({"type":"projection"}));
    assert!(
        decode(&table.poll(&["c1".to_owned()])).is_empty(),
        "a mismatched principal receives nothing"
    );
}

#[test]
fn push_control_delivers_to_the_same_principal() {
    use fr_wire::access::Principal;
    let mut table = StreamTable::new();
    table.reserve_control("c1", Principal::owner());
    let authorized = vec![("c1".to_owned(), Principal::owner())];
    table.push_control(&authorized, &json!({"type":"projection","k":1}));
    let frames = decode(&table.poll(&["c1".to_owned()]));
    assert_eq!(frames.len(), 1);
    assert_eq!(frames[0]["value"]["type"], "projection");
}

#[test]
fn a_reserved_control_stream_keeps_changes_then_prepends_the_baseline() {
    // A change queued between the reservation and the baseline computation must
    // survive, with the baseline placed ahead of it (dsh ordering).
    use fr_wire::access::Principal;
    let mut table = StreamTable::new();
    table.reserve_control("c1", Principal::owner());
    let authorized = vec![("c1".to_owned(), Principal::owner())];
    table.push_control(&authorized, &json!({"type":"projection","seq":9}));
    table.prepend_frames("c1", vec![json!({"type":"baseline"})]);
    let frames = decode(&table.poll(&["c1".to_owned()]));
    assert_eq!(frames.len(), 2, "baseline plus the early change");
    assert_eq!(frames[0]["value"]["type"], "baseline", "baseline is first");
    assert_eq!(frames[1]["value"]["type"], "projection", "change survives");
}

#[test]
fn a_control_queue_over_its_cap_is_ended() {
    // A consumer that never drains must not grow the queue without bound.
    use fr_wire::access::Principal;
    let mut table = StreamTable::new();
    table.reserve_control("c1", Principal::owner());
    let authorized = vec![("c1".to_owned(), Principal::owner())];
    let big = "x".repeat(super::CONTROL_QUEUE_CAP_BYTES + 1);
    table.push_control(&authorized, &json!({"type":"projection","value": big}));
    let frames = decode(&table.poll(&["c1".to_owned()]));
    assert_eq!(frames.len(), 1, "only the terminal end frame");
    assert_eq!(frames[0]["type"], "end", "a stalled consumer is ended");
}

#[test]
fn an_adapter_poll_at_or_below_the_slot_is_dropped() {
    // The stale-reply gate: a domain poll reply whose cursor has not moved
    // past the subscription slot queues nothing (a repeated watermark would
    // otherwise deliver the same batch every tick). The first reply past the
    // slot lands and moves it.
    let mut table = StreamTable::new();
    table.open(
        "m1",
        vec![],
        Some(Subscription::Adapter {
            stream_id: "term-attach-1".to_owned(),
            cursor: 0,
        }),
        0,
        None,
    );
    table.queue_adapter_frames("m1", vec![json!({"type":"snapshot"})], 0);
    assert_eq!(
        decode(&table.poll(&["m1".to_owned()])).len(),
        0,
        "a reply at the slot is stale"
    );
    table.queue_adapter_frames("m1", vec![json!({"type":"snapshot"})], 0);
    assert_eq!(
        table.adapter_poll_frames("m1").map(|frames| frames.len()),
        Some(0),
        "the stale batch was not queued"
    );
    // A reply past the slot queues and advances the slot.
    table.queue_adapter_frames("m1", vec![json!({"type":"output"})], 2);
    let frames = decode(&table.poll(&["m1".to_owned()]));
    assert_eq!(frames.len(), 1, "the fresh batch lands");
    assert_eq!(frames[0]["value"]["type"], "output");
    // And a later reply at the old watermark is stale again.
    table.queue_adapter_frames("m1", vec![json!({"type":"output"})], 2);
    assert_eq!(decode(&table.poll(&["m1".to_owned()])).len(), 0);
}

#[test]
fn an_adapter_stream_ending_is_terminated_and_the_uplink_uses_the_tail_id() {
    // The uplink probe answers the domain tail (`term-attach-…`), never the
    // mux uuid the browser minted; the adapter tail's identity is what the
    // deposit face validates against.
    let mut table = StreamTable::new();
    table.open(
        "m2",
        vec![],
        Some(Subscription::Adapter {
            stream_id: "term-attach-9".to_owned(),
            cursor: 0,
        }),
        0,
        None,
    );
    assert!(table.is_adapter_stream("m2"));
    assert_eq!(
        table.adapter_tail_stream_id("m2").as_deref(),
        Some("term-attach-9")
    );
    assert_eq!(table.adapter_tail_stream_id("ghost"), None);
    table.queue_adapter_frames("m2", vec![json!({"type":"output","data":"tail"})], 1);
    assert_eq!(
        table.adapter_poll_frames("m2").map(|frames| frames.len()),
        Some(1),
        "the last adapter increment is retained before ending"
    );
    table.end_adapter("m2");
    let closed = table.poll(&["m2".to_owned()]);
    assert_eq!(closed.closed, vec!["m2".to_owned()]);
    assert_eq!(
        decode(&closed).last().map(|frame| frame["type"].as_str()),
        Some(Some("end"))
    );
    assert!(decode(&closed).iter().all(|frame| frame["type"] != "error"));
}
