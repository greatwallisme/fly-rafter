use super::*;
use crate::meter::MeasurementBaseline;
use fr_session::fold_surface;
use fr_wire::message::KnownMessageSource;
use fr_wire::{AppendOp, KnownContentBlock};
use std::cell::RefCell;

fn seq(value: u64) -> SessionSeq {
    SessionSeq::new(value).unwrap_or_else(|error| panic!("seq: {error}"))
}

fn no_file(_: &fr_wire::FileAttachmentRef) -> String {
    "[file]".to_owned()
}

fn options<'a>(owner: BracketOwner, stability: StabilityRule) -> TransactionOptions<'a> {
    TransactionOptions {
        owner,
        stability,
        flush: None,
        source_command_id: None,
        quote_tokens: 0,
        quote_before_summary: false,
        include_failed_tool_calls: false,
        checkpoint_limit_tokens: None,
        max_summary_omissions: 3,
        tool_result_limits: ToolResultLimits {
            threshold_chars: 2_048,
            head_chars: 1_536,
            tail_chars: 448,
        },
    }
}

fn text_block(value: &str) -> ContentBlock {
    ContentBlock::Known(KnownContentBlock::Text {
        text: value.to_owned(),
    })
}

fn user_message(text: &str) -> Message {
    Message::Known(Box::new(KnownMessage::User {
        id: MessageId::new(Uuid::new_v4().to_string()),
        content: vec![text_block(text)],
        source: MessageSource::Known(KnownMessageSource::User {
            extra: RawObject::new(),
        }),
        extra: RawObject::new(),
    }))
}

fn assistant_message(text: &str) -> Message {
    Message::Known(Box::new(KnownMessage::Assistant {
        id: MessageId::new(Uuid::new_v4().to_string()),
        content: vec![text_block(text)],
        source: MessageSource::Known(KnownMessageSource::Model {
            provider: "mock".to_owned(),
            model: "mock".to_owned(),
            replay_state: None,
            extra: RawObject::new(),
        }),
        extra: RawObject::new(),
    }))
}

/// An in-memory session view whose appends run the real surface fold.
struct FakeSession {
    events: Vec<SessionEvent>,
    nodes: Vec<SessionSeq>,
    generation: u64,
    header: Option<EpochHeader>,
}

impl FakeSession {
    fn new() -> Self {
        Self {
            events: Vec::new(),
            nodes: Vec::new(),
            generation: 0,
            header: None,
        }
    }

    fn append_local(&mut self, event_type: &str, data: serde_json::Value) {
        self.append(AppendRequest {
            type_name: event_type,
            data,
            surface_op: None,
            source_event_seqs: None,
        })
        .expect("append");
    }

    fn append_surface(&mut self, event_type: &str, data: serde_json::Value) {
        self.append(AppendRequest {
            type_name: event_type,
            data,
            surface_op: Some(SurfaceOp::Append(AppendOp)),
            source_event_seqs: None,
        })
        .expect("append surface");
    }

    fn open_turn(&mut self) {
        self.append_local("turn/start", serde_json::json!({"turn": 1}));
    }

    fn seed_conversation(&mut self, pairs: usize) {
        self.open_turn();
        self.seed_surface_only(pairs);
    }

    fn seed_surface_only(&mut self, pairs: usize) {
        for index in 0..pairs {
            self.append_surface(
                "user/message",
                serde_json::to_value(user_message(&format!("u{index}"))).expect("user"),
            );
            self.append_surface(
                "assistant/message",
                serde_json::json!({
                    "turn": 1, "step": index + 1,
                    "message": serde_json::to_value(assistant_message(&format!("a{index}")))
                        .expect("assistant"),
                    "stream": [],
                }),
            );
        }
    }
}

impl SessionView for FakeSession {
    fn events(&self) -> &[SessionEvent] {
        &self.events
    }

    fn surface_nodes(&self) -> &[SessionSeq] {
        &self.nodes
    }

    fn replace_generation(&self) -> u64 {
        self.generation
    }

    fn request_header(&self) -> Option<&EpochHeader> {
        self.header.as_ref()
    }

    fn append(&mut self, request: AppendRequest<'_>) -> Result<SessionEvent, String> {
        let next = self.events.last().map_or(0, |event| event.seq.get() + 1);
        let seq = seq(next);
        let data = SessionEventData::from_parts(request.type_name, request.data)?;
        let event = SessionEvent {
            seq,
            time: i64::try_from(self.events.len()).unwrap_or(i64::MAX),
            data,
            ignorable: None,
            surface_op: request.surface_op,
            source_event_seqs: request.source_event_seqs,
        };
        self.events.push(event.clone());
        let folded = fold_surface(&self.events).map_err(|error| error.to_string())?;
        self.nodes = folded.nodes;
        self.generation = folded.replace_generation;
        Ok(event)
    }
}

/// A flat-pricing meter; the checkpoint estimate is a separate face so
/// the shrink gate can be driven independently of the surface prices.
struct FakeMeter {
    per_node: u64,
    checkpoint_estimate: u64,
    /// Price overrides that activate after the first measure (the
    /// rewrite-during-summarization probes).
    reprice_after_first_measure: bool,
    measures: RefCell<usize>,
}

impl FakeMeter {
    fn new(per_node: u64) -> Self {
        Self {
            per_node,
            checkpoint_estimate: 20,
            reprice_after_first_measure: false,
            measures: RefCell::new(0),
        }
    }
}

impl MeterView for FakeMeter {
    fn measure(&self, session: &dyn SessionView) -> Result<SurfaceMeasurement, String> {
        let mut count = self.measures.borrow_mut();
        let reprice = self.reprice_after_first_measure && *count >= 1;
        *count += 1;
        drop(count);
        let nodes = session
            .surface_nodes()
            .iter()
            .map(|seq| MeterSurfaceNode {
                seq: seq.get(),
                tokens: if reprice {
                    self.per_node + 1
                } else {
                    self.per_node
                },
                heuristic_tokens: self.per_node,
            })
            .collect();
        let total = self.per_node * u64::try_from(session.surface_nodes().len()).unwrap_or(0);
        Ok(SurfaceMeasurement {
            log_revision: u64::try_from(session.events().len()).unwrap_or(0),
            baseline: MeasurementBaseline::None { tokens: 0 },
            surface_delta_tokens: 0,
            total_tokens: total,
            surface_tokens: total,
            nodes,
        })
    }

    fn estimate_message(&self, _message: &Message) -> u64 {
        self.checkpoint_estimate
    }
}

fn summary_of(text: &str) -> SummaryResult {
    SummaryResult {
        summary: vec![text_block(text)],
        raw_output: Some(vec![text_block(text)]),
        llm_stream_call: true,
        provider: "mock".to_owned(),
        model: "mock".to_owned(),
        max_tokens: Some(4_096),
        usage: None,
    }
}

fn ok_summarize(
    text: &'static str,
) -> impl FnMut(&SummarizationInput) -> Result<SummaryResult, CompactionFailure> {
    move |_| Ok(summary_of(text))
}

fn no_recover() -> impl FnMut(&CompactionFailure, &[SessionSeq], &mut dyn SessionView) -> bool {
    |_, _, _| false
}

#[test]
fn selects_after_a_system_head_and_keeps_it_out_of_the_range() {
    let mut session = FakeSession::new();
    session.append_surface(
        "system/message",
        serde_json::json!({
            "turn": 1, "step": 0,
            "message": serde_json::to_value(user_message("SYSTEM HEAD")).expect("system"),
        }),
    );
    session.seed_conversation(4);
    let meter = FakeMeter::new(100);
    let measurement = meter.measure(&session).expect("measure");
    assert_eq!(measurement.nodes.len(), 9);
    // Retain the last two nodes: the range starts after the head.
    let range = select_compactable_range(&session, &measurement, 200, false).expect("range");
    let (start, end) = range.expect("some range");
    assert_eq!(start, seq(2));
    assert_eq!(end, session.surface_nodes()[6]);
}

/// A retained-tail boundary that would split an assistant
/// tool-call/result pair walks back to the balanced position, and
/// the range never includes the node-0 system head.
#[test]
fn selection_falls_back_to_the_balanced_pair_boundary() {
    let mut session = FakeSession::new();
    session.append_surface(
        "system/message",
        serde_json::json!({
            "turn": 1, "step": 1,
            "message": serde_json::to_value(user_message("SYSTEM HEAD")).expect("system"),
        }),
    );
    session.seed_surface_only(1);
    session.append_surface(
        "assistant/message",
        serde_json::json!({
            "turn": 1, "step": 2,
            "message": {"role": "assistant", "id": "a-call", "content": [
                {"type": "tool-call", "id": "c1", "name": "bash", "arguments": "{}"}
            ], "source": {"kind": "model", "provider": "mock", "model": "mock"}},
            "stream": [],
        }),
    );
    session.append_surface(
        "tool/result",
        serde_json::json!({
            "turn": 1, "step": 2,
            "message": {"role": "tool", "id": "t", "content": [], "toolCallId": "c1",
                        "source": {"kind": "tool", "callId": "c1"}},
        }),
    );
    let meter = FakeMeter::new(100);
    let measurement = meter.measure(&session).expect("measure");
    let (start, end) = select_compactable_range(&session, &measurement, 100, false)
        .expect("range")
        .expect("some range");
    let nodes = session.surface_nodes();
    assert_eq!(
        start, nodes[1],
        "the range starts after the system head (node-0 never rides)"
    );
    assert_eq!(
        end, nodes[2],
        "the boundary fell back before the tool pair (the keep keeps it whole)"
    );
}

#[test]
fn declines_when_only_the_system_head_precedes_the_retained_tail() {
    let mut session = FakeSession::new();
    session.append_surface(
        "system/message",
        serde_json::json!({
            "turn": 1, "step": 0,
            "message": serde_json::to_value(user_message("SYSTEM HEAD")).expect("system"),
        }),
    );
    session.append_surface(
        "user/message",
        serde_json::to_value(user_message("u0")).expect("user"),
    );
    session.append_surface(
        "assistant/message",
        serde_json::json!({
            "turn": 1, "step": 1,
            "message": serde_json::to_value(assistant_message("a0")).expect("assistant"),
            "stream": [],
        }),
    );
    let meter = FakeMeter::new(100);
    let measurement = meter.measure(&session).expect("measure");
    assert!(
        select_compactable_range(&session, &measurement, 200, false)
            .expect("range")
            .is_none()
    );
}

#[test]
fn rejects_a_priced_surface_that_is_not_the_current_positional_surface() {
    let mut session = FakeSession::new();
    session.seed_conversation(2);
    let meter = FakeMeter::new(100);
    let mut measurement = meter.measure(&session).expect("measure");
    measurement.nodes.remove(0);
    let error = select_compactable_range(&session, &measurement, 1, false).expect_err("mismatch");
    assert!(error.contains("does not match"), "{error}");
}

#[test]
fn validates_region_boundaries_verbatim() {
    let mut session = FakeSession::new();
    session.seed_conversation(2);
    let missing = validate_surface_region(&session, seq(99), seq(99)).expect_err("missing start");
    assert!(
        missing.contains("start seq 99 not found in surface"),
        "{missing}"
    );
    let reversed = validate_surface_region(&session, seq(4), seq(1)).expect_err("reversed");
    assert!(reversed.contains("is after end seq"), "{reversed}");
    let ok = validate_surface_region(&session, seq(1), seq(4)).expect("ok");
    assert_eq!(ok.shadowed_seqs, vec![seq(1), seq(2), seq(3), seq(4)]);
}

#[test]
fn rejects_an_open_tool_pair_at_either_boundary() {
    let mut session = FakeSession::new();
    session.open_turn();
    session.append_surface(
        "assistant/message",
        serde_json::json!({
            "turn": 1, "step": 1,
            "message": {"role": "assistant", "id": "a", "content": [
                {"type": "tool-call", "id": "c1", "name": "bash", "arguments": "{}"}
            ], "source": {"kind": "model", "provider": "mock", "model": "mock"}},
            "stream": [],
        }),
    );
    session.append_surface(
        "tool/result",
        serde_json::json!({
            "turn": 1, "step": 1,
            "message": {"role": "tool", "id": "t", "content": [], "toolCallId": "c1",
                        "source": {"kind": "tool", "callId": "c1"}},
        }),
    );
    session.append_surface(
        "assistant/message",
        serde_json::json!({
            "turn": 1, "step": 2,
            "message": serde_json::to_value(assistant_message("after")).expect("assistant"),
            "stream": [],
        }),
    );
    // The cut before the result splits the pair.
    let error = validate_surface_region(&session, seq(2), seq(3)).expect_err("unbalanced start");
    assert!(
        error.contains("would split a step's tool-call/result pair"),
        "{error}"
    );
}

#[test]
fn busy_lock_and_seed_exemption() {
    let mut session = FakeSession::new();
    session.open_turn();
    session.append_local(
        "compaction/start",
        serde_json::json!({"compactionId": "t1", "turn": 1}),
    );
    let error = assert_no_active_compaction(&session, "compaction").expect_err("locked");
    assert_eq!(error.code, ManualCompactionErrorCode::Busy);
    assert!(
        error
            .message()
            .contains("compaction: compaction already in progress"),
        "{}",
        error.message()
    );
    // A later constructor seed proves the owner belongs to an earlier
    // lifecycle.
    session.append_local("session/end-seed", serde_json::json!({"header": {}}));
    assert!(
        assert_no_active_compaction(&session, "compaction").is_ok(),
        "the later seed boundary exempts the stale owner"
    );
}

#[test]
fn commits_the_full_bracket_and_collapses_the_surface() {
    let mut session = FakeSession::new();
    session.seed_conversation(4);
    let meter = FakeMeter::new(100);
    let mut summarize = ok_summarize("the summary");
    let mut recover = no_recover();
    let mut deps = RegionDeps {
        meter: &meter,
        summarize: &mut summarize,
        recover: &mut recover,
        file_text: &no_file,
    };
    let range =
        select_compactable_range(&session, &meter.measure(&session).expect("m"), 200, false)
            .expect("range")
            .expect("some range");
    let result = compact_surface_region(
        &mut deps,
        &mut session,
        range.0,
        range.1,
        &mut options(BracketOwner::CurrentTurn, StabilityRule::WholeSurface),
    )
    .expect("compaction");
    let types: Vec<&str> = session
        .events()
        .iter()
        .skip(1)
        .map(fr_wire::SessionEvent::event_type)
        .collect();
    // turn/start + 8 surface events, then the bracket: start, summary,
    // replacement, end.
    let tail = &types[types.len() - 4..];
    assert_eq!(
        tail,
        [
            "compaction/start",
            "compaction/summary",
            "user/message",
            "compaction/end"
        ]
    );
    assert_eq!(session.surface_nodes().len(), 3);
    assert_eq!(result.start_seq, seq(9));
    assert_eq!(result.summary_seq, seq(10));
    assert_eq!(result.end_seq, seq(12));
    assert_eq!(result.shadowed_seqs.len(), 6);
    // The replacement message carries the checkpoint framing and the
    // checkpoint source.
    let replacement = &session.events()[11];
    let SessionEventData::UserMessage(message) = &replacement.data else {
        panic!("the replacement is a user message");
    };
    let Message::Known(known) = message else {
        panic!("the replacement is a known message");
    };
    let KnownMessage::User {
        content, source, ..
    } = known.as_ref()
    else {
        panic!("the replacement is user-role");
    };
    assert_eq!(content.len(), 3);
    let SessionEventData::Unknown(start) = &session.events()[9].data else {
        panic!("the bracket opener is a plugin event");
    };
    assert_eq!(
        start.data["compactionId"],
        serde_json::json!(result.compaction_id.0)
    );
    assert_eq!(start.data["turn"], serde_json::json!(1));
    let MessageSource::Other(replacement_source) = source else {
        panic!("the replacement carries the marker source");
    };
    assert_eq!(
        replacement_source["compactionId"],
        serde_json::json!(result.compaction_id.0)
    );
    // The replacement cites the bracket pair plus every shadowed node.
    let cited = replacement.source_event_seqs.as_ref().expect("cited");
    assert_eq!(cited[0], result.start_seq);
    assert_eq!(cited[1], result.summary_seq);
    assert_eq!(cited.len(), 2 + result.shadowed_seqs.len());
    // A start whose close never lands stays detectable (the busy
    // guard refuses a fresh transaction over the orphan owner).
    let mut orphan = FakeSession::new();
    orphan.append_local(
        "compaction/start",
        serde_json::json!({"compactionId": "orphan", "turn": 1}),
    );
    let error = assert_no_active_compaction(&orphan, "compaction").expect_err("orphan start");
    assert_eq!(error.code, ManualCompactionErrorCode::Busy);
}

#[test]
fn shrink_gate_rejection_closes_the_bracket_with_the_error() {
    let mut session = FakeSession::new();
    session.seed_conversation(2);
    let mut meter = FakeMeter::new(100);
    meter.checkpoint_estimate = 10_000;
    let mut summarize = ok_summarize("big summary");
    let mut recover = no_recover();
    let mut deps = RegionDeps {
        meter: &meter,
        summarize: &mut summarize,
        recover: &mut recover,
        file_text: &no_file,
    };
    let error = compact_surface_region(
        &mut deps,
        &mut session,
        seq(1),
        seq(4),
        &mut options(BracketOwner::CurrentTurn, StabilityRule::WholeSurface),
    )
    .expect_err("shrink gate");
    let CompactionError::Failure(failure) = &error else {
        panic!("the automatic path rethrows the failure");
    };
    assert!(
        failure.message().contains(
            "summary is not smaller than the shadowed content (10000 estimated \
             framed tokens >= 400)"
        ),
        "{}",
        failure.message()
    );
    // The close attempt recorded the verbatim failure; the start is
    // paired by its error-bearing end.
    let last = session.events().last().expect("end");
    assert_eq!(last.event_type(), "compaction/end");
    let SessionEventData::Unknown(end) = &last.data else {
        panic!("the closer is a plugin event");
    };
    assert!(
        end.data["error"]
            .as_str()
            .expect("error text")
            .contains("summary is not smaller"),
        "{}",
        end.data["error"]
    );
}

#[test]
fn recovery_hook_reprepares_and_retries() {
    let mut session = FakeSession::new();
    session.seed_conversation(2);
    let meter = FakeMeter::new(100);
    let calls = RefCell::new(0);
    let mut summarize = |_: &SummarizationInput| -> Result<SummaryResult, CompactionFailure> {
        let mut count = calls.borrow_mut();
        *count += 1;
        if *count == 1 {
            Err(CompactionFailure::Llm {
                message: "provider hiccup".to_owned(),
                code: Some("PROVIDER_ERROR".to_owned()),
                failure: None,
            })
        } else {
            Ok(summary_of("recovered summary"))
        }
    };
    let recovered = RefCell::new(0);
    let mut recover = |_: &CompactionFailure, _: &[SessionSeq], _: &mut dyn SessionView| -> bool {
        *recovered.borrow_mut() += 1;
        true
    };
    let mut deps = RegionDeps {
        meter: &meter,
        summarize: &mut summarize,
        recover: &mut recover,
        file_text: &no_file,
    };
    let result = compact_surface_region(
        &mut deps,
        &mut session,
        seq(1),
        seq(4),
        &mut options(BracketOwner::CurrentTurn, StabilityRule::WholeSurface),
    )
    .expect("recovered");
    assert_eq!(*calls.borrow(), 2);
    assert_eq!(*recovered.borrow(), 1);
    assert_eq!(result.summary, vec![text_block("recovered summary")]);
}

#[test]
fn manual_path_classifies_surface_changes_as_changed() {
    let mut session = FakeSession::new();
    session.seed_surface_only(2);
    let mut meter = FakeMeter::new(100);
    meter.reprice_after_first_measure = true;
    let mut summarize = ok_summarize("summary");
    let mut recover = no_recover();
    let mut deps = RegionDeps {
        meter: &meter,
        summarize: &mut summarize,
        recover: &mut recover,
        file_text: &no_file,
    };
    let error = compact_surface_region(&mut deps, &mut session, seq(0), seq(3), &mut {
        let mut options = options(BracketOwner::Standalone, StabilityRule::SelectedSpan);
        options.source_command_id = Some("cmd-1".to_owned());
        options
    })
    .expect_err("rewritten");
    let CompactionError::Manual(manual) = &error else {
        panic!("the manual path classifies");
    };
    assert_eq!(manual.code, ManualCompactionErrorCode::Changed);
    assert_eq!(
        manual.message(),
        "the compacted history changed during manual compaction"
    );
}

#[test]
fn manual_path_classifies_summary_failures_and_open_turn_rejects_standalone() {
    let mut session = FakeSession::new();
    session.seed_surface_only(2);
    let meter = FakeMeter::new(100);
    let mut summarize = |_: &SummarizationInput| -> Result<SummaryResult, CompactionFailure> {
        Err(CompactionFailure::Llm {
            message: "provider down".to_owned(),
            code: None,
            failure: None,
        })
    };
    let mut recover = no_recover();
    let mut deps = RegionDeps {
        meter: &meter,
        summarize: &mut summarize,
        recover: &mut recover,
        file_text: &no_file,
    };
    let error = compact_surface_region(
        &mut deps,
        &mut session,
        seq(0),
        seq(3),
        &mut options(BracketOwner::Standalone, StabilityRule::SelectedSpan),
    )
    .expect_err("summary failure");
    let CompactionError::Manual(manual) = &error else {
        panic!("classified");
    };
    assert_eq!(manual.code, ManualCompactionErrorCode::Summary);
    assert_eq!(
        manual.message(),
        "manual compaction could not produce a smaller summary"
    );

    // A standalone bracket inside an open turn is busy.
    let mut turn_session = FakeSession::new();
    turn_session.seed_conversation(2);
    let meter = FakeMeter::new(100);
    let mut summarize = ok_summarize("s");
    let mut recover = no_recover();
    let mut deps = RegionDeps {
        meter: &meter,
        summarize: &mut summarize,
        recover: &mut recover,
        file_text: &no_file,
    };
    let error = compact_surface_region(
        &mut deps,
        &mut turn_session,
        seq(2),
        seq(4),
        &mut options(BracketOwner::Standalone, StabilityRule::SelectedSpan),
    )
    .expect_err("open turn");
    let CompactionError::Manual(manual) = &error else {
        panic!("classified");
    };
    assert_eq!(manual.code, ManualCompactionErrorCode::Busy);
    assert_eq!(
        manual.message(),
        "manual compaction: the session already has an open turn"
    );
}

#[test]
fn flush_failure_classifies_as_persistence() {
    let mut session = FakeSession::new();
    session.seed_surface_only(2);
    let meter = FakeMeter::new(100);
    let mut summarize = ok_summarize("s");
    let mut recover = no_recover();
    let mut deps = RegionDeps {
        meter: &meter,
        summarize: &mut summarize,
        recover: &mut recover,
        file_text: &no_file,
    };
    let mut flush = || -> Result<(), String> { Err("disk full".to_owned()) };
    let mut transaction = options(BracketOwner::Standalone, StabilityRule::SelectedSpan);
    transaction.flush = Some(&mut flush);
    let error = compact_surface_region(&mut deps, &mut session, seq(0), seq(3), &mut transaction)
        .expect_err("flush");
    let CompactionError::Manual(manual) = &error else {
        panic!("classified");
    };
    assert_eq!(manual.code, ManualCompactionErrorCode::Persistence);
    assert_eq!(
        manual.message(),
        "manual compaction durability checkpoint failed"
    );
}

#[test]
fn the_automatic_path_requires_an_open_turn() {
    let mut session = FakeSession::new();
    session.seed_surface_only(2);
    let meter = FakeMeter::new(100);
    let mut summarize = ok_summarize("s");
    let mut recover = no_recover();
    let mut deps = RegionDeps {
        meter: &meter,
        summarize: &mut summarize,
        recover: &mut recover,
        file_text: &no_file,
    };
    let error = compact_surface_region(
        &mut deps,
        &mut session,
        seq(0),
        seq(3),
        &mut options(BracketOwner::CurrentTurn, StabilityRule::WholeSurface),
    )
    .expect_err("no turn");
    let CompactionError::Failure(failure) = &error else {
        panic!("verbatim rethrow");
    };
    assert!(
        failure
            .message()
            .contains("compactRegion: no open turn — automatic compaction events"),
        "{}",
        failure.message()
    );
}
