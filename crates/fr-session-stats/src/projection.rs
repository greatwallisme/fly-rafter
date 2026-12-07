//! The `sessionStats` projection unit's pure fold (dsh
//! `session-stats/src/projection.ts` 1:1).
//!
//! Step boundaries, stream-embedded first tokens, tool pairs, and assembled
//! assistant messages fold into whole-log counts and wall times.
//!
//! `step/end` — not `assistant/message` — is the counted step event because it
//! is the step lifecycle authority: the loop appends exactly one per entered
//! step, in a `finally`, so completed, failed, cancelled, and max-tokens steps
//! all land one. Counting assembled assistant messages instead would overcount
//! max-tokens usage-host messages (empty content, excluded from the surface)
//! and undercount cancelled steps (aborted before the message assembles).
//!
//! The wall-time folds mirror the client window fold field by field: model
//! time is `step/start` → `assistant/message`, first token is the first
//! non-empty delta chunk and survives an in-step `llm/retry`, decode spans
//! first token → assembled message on steps that also report output tokens,
//! and tool time pairs `tool/call` → `tool/result` by callId. A cancelled step
//! assembles no message, so its partial stream time stays uncounted in every
//! time figure — matching the window, which renders it as an untimed
//! interrupted node.

#![forbid(unsafe_code)]

use std::collections::BTreeMap;

use fr_wire::event::{SessionEvent, SessionEventData};
use fr_wire::message::{KnownMessage, KnownMessageSource, Message};

use crate::types::SessionStatsProjection;

/// The open step's boundary facts (the dsh `openStep`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OpenStep {
    /// The owning turn ordinal.
    pub turn: u64,
    /// The step ordinal within the turn.
    pub step: u64,
    /// The `step/start` wall time, ms.
    pub start_time: i64,
    /// The first non-empty delta chunk's wall time, null until recorded.
    pub first_token_time: Option<i64>,
}

/// The fold state: the totals plus the in-flight boundaries they accrue from
/// (dsh `SessionStatsState`, plain JSON per the unit contract).
#[derive(Debug, Clone, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SessionStatsState {
    /// The published whole-log totals.
    pub totals: SessionStatsProjection,
    /// Turn of the last counted `step/end`; `None` before the first.
    pub last_turn: Option<u64>,
    /// The open step's boundary facts; `None` outside a step or after its
    /// message assembled.
    pub open_step: Option<OpenStep>,
    /// Dispatch times of tool calls whose result has not landed, by callId.
    pub pending_calls: BTreeMap<String, i64>,
}

/// Apply one event to the `sessionStats` unit state (the dsh `apply`).
#[must_use]
#[expect(
    clippy::too_many_lines,
    reason = "one arm per counted event type mirrors the dsh `apply` switch verbatim; splitting it would scatter the fold's step/tool/pressure arms"
)]
pub fn apply(state: &SessionStatsState, event: &SessionEvent) -> SessionStatsState {
    match &event.data {
        SessionEventData::StepStart(data) => {
            let mut next = state.clone();
            next.open_step = Some(OpenStep {
                turn: data.turn,
                step: data.step,
                start_time: event.time,
                first_token_time: None,
            });
            next
        }
        SessionEventData::AssistantAttempt(data) => {
            let Some(open) = state.open_step else {
                return state.clone();
            };
            if open.turn != data.turn || open.step != data.step {
                return state.clone();
            }
            let first = fr_llm::assistant_stream::assistant_stream_first_token_time(&data.stream);
            if open.first_token_time.is_some() || first.is_none() {
                return state.clone();
            }
            let mut next = state.clone();
            next.open_step = Some(OpenStep {
                first_token_time: first,
                ..open
            });
            next
        }
        SessionEventData::AssistantMessage(data) => {
            let Some(open) = state.open_step else {
                return state.clone();
            };
            if open.turn != data.turn || open.step != data.step {
                return state.clone();
            }
            let first_token = open.first_token_time.or_else(|| {
                fr_llm::assistant_stream::assistant_stream_first_token_time(&data.stream)
            });
            let mut next = state.clone();
            // One assembled message per step: closing the boundary means a
            // defensive duplicate cannot accrue twice.
            next.totals.llm_ms = next
                .totals
                .llm_ms
                .saturating_add(u64::try_from((event.time - open.start_time).max(0)).unwrap_or(0));
            next.open_step = None;
            if let Some(first) = first_token {
                next.totals.ttft_ms = next
                    .totals
                    .ttft_ms
                    .saturating_add(u64::try_from((first - open.start_time).max(0)).unwrap_or(0));
                next.totals.ttft_steps = next.totals.ttft_steps.saturating_add(1);
                if let Some(output_tokens) = data.usage.as_ref().map(|u| u.output_tokens) {
                    next.totals.decode_ms = next
                        .totals
                        .decode_ms
                        .saturating_add(u64::try_from((event.time - first).max(0)).unwrap_or(0));
                    next.totals.decode_tokens =
                        next.totals.decode_tokens.saturating_add(output_tokens);
                }
            }
            next
        }
        SessionEventData::ToolCall(data) => {
            let mut next = state.clone();
            next.pending_calls
                .insert(data.call_id.as_str().to_owned(), event.time);
            next
        }
        SessionEventData::ToolResult(data) => {
            let Some(call_id) = tool_result_call_id(&data.message) else {
                return state.clone();
            };
            let Some(dispatched) = state.pending_calls.get(&call_id).copied() else {
                return state.clone();
            };
            let mut next = state.clone();
            next.pending_calls.remove(&call_id);
            next.totals.tool_ms = next
                .totals
                .tool_ms
                .saturating_add(u64::try_from((event.time - dispatched).max(0)).unwrap_or(0));
            next
        }
        SessionEventData::StepEnd(data) => {
            let mut next = state.clone();
            if next.last_turn != Some(data.turn) {
                next.totals.turns = next.totals.turns.saturating_add(1);
            }
            next.totals.steps = next.totals.steps.saturating_add(1);
            next.last_turn = Some(data.turn);
            next.open_step = None;
            next
        }
        SessionEventData::TurnEnd(_) => {
            // A call whose result never landed belongs to a cancelled or
            // failed turn; results always land within their turn, so drop the
            // leftovers instead of growing persisted state forever.
            if state.pending_calls.is_empty() {
                return state.clone();
            }
            let mut next = state.clone();
            next.pending_calls.clear();
            next
        }
        _ => state.clone(),
    }
}

/// The callId a tool-role result message answers, when it is a known
/// tool-source message (the dsh `event.data.message.source.callId`).
fn tool_result_call_id(message: &Message) -> Option<String> {
    let Message::Known(known) = message else {
        return None;
    };
    let KnownMessage::Tool { source, .. } = known.as_ref() else {
        return None;
    };
    match source {
        fr_wire::message::MessageSource::Known(KnownMessageSource::Tool { call_id, .. }) => {
            Some(call_id.as_str().to_owned())
        }
        _ => None,
    }
}

/// Fold a full log through the `sessionStats` unit (the relay fold face).
#[must_use]
pub fn fold(events: &[SessionEvent]) -> SessionStatsState {
    fold_from(SessionStatsState::default(), events)
}

/// Folds one checkpoint seed plus the supplied tail events (the seeded-tail
/// face).
#[must_use]
pub fn fold_from(seed: SessionStatsState, events: &[SessionEvent]) -> SessionStatsState {
    events
        .iter()
        .fold(seed, |state, event| apply(&state, event))
}

#[cfg(test)]
mod tests {
    use super::*;
    use fr_wire::call_config::TokenUsage;
    use fr_wire::content::{ContentBlock, KnownContentBlock, RawObject};
    use fr_wire::event::{
        AssistantAttemptData, AssistantMessageData, StepBoundsData, ToolCallData, ToolResultData,
        TurnEndData, TurnEndReason, TurnEndReasonKind,
    };
    use fr_wire::ids::{MessageId, SessionSeq, ToolCallId};
    use fr_wire::stream::AssistantStreamRecord;

    fn seq(value: u64) -> SessionSeq {
        SessionSeq::new(value).unwrap_or_else(|e| panic!("seq {value}: {e}"))
    }

    fn event(time: i64, data: SessionEventData) -> SessionEvent {
        SessionEvent {
            seq: seq(u64::try_from(time.max(0)).unwrap_or(0)),
            time,
            data,
            ignorable: None,
            surface_op: None,
            source_event_seqs: None,
        }
    }

    fn step(
        kind: fn(StepBoundsData) -> SessionEventData,
        turn: u64,
        s: u64,
        time: i64,
    ) -> SessionEvent {
        event(
            time,
            kind(StepBoundsData {
                turn,
                step: s,
                extra: RawObject::new(),
            }),
        )
    }

    fn text_chunk(time: i64, text: &str) -> AssistantStreamRecord {
        AssistantStreamRecord::Chunk {
            time,
            chunk: fr_wire::stream::StreamChunk::Known(
                fr_wire::stream::KnownStreamChunk::TextDelta {
                    index: 0,
                    text: text.to_owned(),
                },
            ),
        }
    }

    fn assistant_message(
        turn: u64,
        s: u64,
        time: i64,
        stream: Vec<AssistantStreamRecord>,
        usage: Option<TokenUsage>,
    ) -> SessionEvent {
        event(
            time,
            SessionEventData::AssistantMessage(AssistantMessageData {
                turn,
                step: s,
                message: Message::Known(Box::new(KnownMessage::Assistant {
                    id: MessageId::new("a"),
                    content: vec![ContentBlock::Known(KnownContentBlock::Text {
                        text: "hi".to_owned(),
                    })],
                    source: fr_wire::message::MessageSource::Known(KnownMessageSource::Model {
                        provider: "p".to_owned(),
                        model: "m".to_owned(),
                        replay_state: None,
                        extra: RawObject::new(),
                    }),
                    extra: RawObject::new(),
                })),
                stream,
                usage,
                interrupted: None,
                extra: RawObject::new(),
            }),
        )
    }

    fn attempt(turn: u64, s: u64, time: i64, stream: Vec<AssistantStreamRecord>) -> SessionEvent {
        event(
            time,
            SessionEventData::AssistantAttempt(AssistantAttemptData {
                turn,
                step: s,
                stream,
                extra: RawObject::new(),
            }),
        )
    }

    fn tool_call(call_id: &str, time: i64) -> SessionEvent {
        event(
            time,
            SessionEventData::ToolCall(ToolCallData {
                turn: 1,
                step: 0,
                call_id: ToolCallId::new(call_id),
                name: "bash".to_owned(),
                arguments: "{}".to_owned(),
                extra: RawObject::new(),
            }),
        )
    }

    fn tool_result(call_id: &str, time: i64) -> SessionEvent {
        let message = Message::Known(Box::new(KnownMessage::Tool {
            id: MessageId::new("t"),
            content: Vec::new(),
            source: fr_wire::message::MessageSource::Known(KnownMessageSource::Tool {
                call_id: ToolCallId::new(call_id),
                extra: RawObject::new(),
            }),
            tool_call_id: ToolCallId::new(call_id),
            is_error: None,
            extra: RawObject::new(),
        }));
        event(
            time,
            SessionEventData::ToolResult(ToolResultData {
                turn: 1,
                step: 0,
                message,
                error: None,
                meta: None,
                extra: RawObject::new(),
            }),
        )
    }

    fn usage(output: u64) -> TokenUsage {
        TokenUsage {
            output_tokens: output,
            ..TokenUsage::default()
        }
    }

    fn fold_all(events: &[SessionEvent]) -> SessionStatsProjection {
        fold(events).totals
    }

    #[test]
    fn step_end_counts_turns_and_steps_distinctly() {
        let events = vec![
            step(SessionEventData::StepStart, 1, 0, 100),
            assistant_message(1, 0, 200, Vec::new(), None),
            step(SessionEventData::StepEnd, 1, 0, 300),
            step(SessionEventData::StepStart, 1, 1, 400),
            assistant_message(1, 1, 500, Vec::new(), None),
            step(SessionEventData::StepEnd, 1, 1, 600),
            step(SessionEventData::StepStart, 2, 0, 700),
            assistant_message(2, 0, 800, Vec::new(), None),
            step(SessionEventData::StepEnd, 2, 0, 900),
        ];
        let totals = fold_all(&events);
        assert_eq!(totals.turns, 2, "two distinct turns");
        assert_eq!(totals.steps, 3, "three closed steps");
        // llmMs: (200-100) + (500-400) + (800-700) = 300
        assert_eq!(totals.llm_ms, 300);
    }

    #[test]
    fn first_token_and_decode_fold_from_the_attempt_and_message() {
        // step/start(100) → attempt first token(150) → message(400) with 12
        // output tokens: ttft 50, decode 250, decodeTokens 12.
        let events = vec![
            step(SessionEventData::StepStart, 1, 0, 100),
            attempt(1, 0, 140, vec![text_chunk(150, "hello")]),
            assistant_message(1, 0, 400, Vec::new(), Some(usage(12))),
            step(SessionEventData::StepEnd, 1, 0, 500),
        ];
        let totals = fold_all(&events);
        assert_eq!(totals.ttft_steps, 1);
        assert_eq!(totals.ttft_ms, 50);
        assert_eq!(totals.decode_ms, 250);
        assert_eq!(totals.decode_tokens, 12);
    }

    #[test]
    fn a_message_without_first_token_records_no_ttft_or_decode() {
        let events = vec![
            step(SessionEventData::StepStart, 1, 0, 100),
            assistant_message(1, 0, 400, Vec::new(), Some(usage(12))),
            step(SessionEventData::StepEnd, 1, 0, 500),
        ];
        let totals = fold_all(&events);
        assert_eq!(totals.llm_ms, 300, "llm time still counts");
        assert_eq!(totals.ttft_steps, 0);
        assert_eq!(totals.decode_ms, 0);
        assert_eq!(totals.decode_tokens, 0);
    }

    #[test]
    fn tool_time_pairs_by_call_id() {
        let events = vec![
            tool_call("c1", 10),
            tool_result("c1", 40),
            tool_call("c2", 100),
            tool_result("c2", 130),
        ];
        let totals = fold_all(&events);
        assert_eq!(totals.tool_ms, 60, "30 + 30");
    }

    #[test]
    fn an_unmatched_tool_result_adds_nothing() {
        let events = vec![tool_result("c1", 40)];
        assert_eq!(fold_all(&events).tool_ms, 0);
    }

    #[test]
    fn turn_end_drops_pending_calls() {
        let events = vec![
            tool_call("c1", 10),
            event(
                20,
                SessionEventData::TurnEnd(TurnEndData {
                    turn: 1,
                    reason: TurnEndReason::Known(TurnEndReasonKind::Completed),
                    extra: RawObject::new(),
                }),
            ),
            // The late result for the dropped call adds nothing.
            tool_result("c1", 40),
        ];
        assert_eq!(fold_all(&events).tool_ms, 0);
    }

    #[test]
    fn an_unrecognized_event_is_a_no_op() {
        let before = SessionStatsState::default();
        let unknown = event(
            1,
            SessionEventData::Unknown(fr_wire::event::UnknownEventData {
                type_name: "plugin:whatever".to_owned(),
                data: RawObject::new(),
            }),
        );
        assert_eq!(apply(&before, &unknown), before);
    }

    #[test]
    fn seeded_fold_continues_from_the_checkpoint_state() {
        let seed_events = vec![
            step(SessionEventData::StepStart, 1, 0, 100),
            assistant_message(1, 0, 200, Vec::new(), None),
            step(SessionEventData::StepEnd, 1, 0, 300),
        ];
        let seed = fold(&seed_events);
        assert_eq!(seed.totals.turns, 1);
        let tail = vec![
            step(SessionEventData::StepStart, 2, 0, 400),
            assistant_message(2, 0, 500, Vec::new(), None),
            step(SessionEventData::StepEnd, 2, 0, 600),
        ];
        let total = fold_from(seed, &tail);
        assert_eq!(total.totals.turns, 2);
        assert_eq!(total.totals.steps, 2);
        assert_eq!(total.totals.llm_ms, 200, "(100) + (100)");
    }
}
