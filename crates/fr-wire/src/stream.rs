//! Raw model streaming vocabulary and the compact durable stream records
//! (dsh `dsh-llm` types.ts `StreamChunk` + assistant-stream.ts
//! `AssistantStreamRecord` verbatim).

use crate::call_config::{FinishReason, ReplayEnvelope, TokenUsage};
use crate::content::ContentBlock;
use crate::ids::{ProviderRequestId, ProviderTraceId, ToolCallId};
use serde::{Deserialize, Serialize};

/// Raw streaming protocol emitted by adapters; block indexes correlate
/// interleaved deltas and `block-end` carries the assembled block.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "camelCase")]
pub enum KnownStreamChunk {
    /// Opens a content block at `index`.
    #[serde(rename = "block-start")]
    #[serde(rename_all = "camelCase")]
    BlockStart {
        /// Block position among interleaved blocks.
        index: u64,
        /// The block type tag; plugin-added blocks extend the vocabulary.
        block_type: String,
    },
    /// Appends visible text to the block at `index`.
    #[serde(rename = "text-delta")]
    #[serde(rename_all = "camelCase")]
    TextDelta {
        /// Block position.
        index: u64,
        /// The appended text.
        text: String,
    },
    /// Appends reasoning content to the block at `index`.
    #[serde(rename = "reasoning-delta")]
    #[serde(rename_all = "camelCase")]
    ReasoningDelta {
        /// Block position.
        index: u64,
        /// The appended reasoning text.
        text: String,
    },
    /// Appends tool-call arguments to the block at `index`.
    #[serde(rename = "tool-call-delta")]
    #[serde(rename_all = "camelCase")]
    ToolCallDelta {
        /// Block position.
        index: u64,
        /// Provider-issued call id.
        id: ToolCallId,
        /// Tool name, present on the first delta of a call.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        name: Option<String>,
        /// The appended raw JSON arguments fragment.
        arguments_delta: String,
    },
    /// Closes the block at `index` with the assembled block.
    #[serde(rename = "block-end")]
    #[serde(rename_all = "camelCase")]
    BlockEnd {
        /// Block position.
        index: u64,
        /// The assembled block.
        block: ContentBlock,
    },
    /// Reports token usage; emitted before the terminal finish and never after.
    #[serde(rename = "usage")]
    #[serde(rename_all = "camelCase")]
    Usage {
        /// The reported accounting.
        usage: TokenUsage,
    },
    /// Terminal chunk of one stream attempt.
    #[serde(rename = "finish")]
    #[serde(rename_all = "camelCase")]
    Finish {
        /// Why the response stopped.
        reason: FinishReason,
        /// Replay metadata for a successful response.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        replay_state: Option<ReplayEnvelope>,
        /// Provider-issued request identifier of a successful response (dsh
        /// `2026-12-21-response-identifiers`); an `error`/`aborted` reason
        /// carries its identifiers in `reason.failure` instead.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        request_id: Option<ProviderRequestId>,
        /// Provider-issued trace identifier of a successful response.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        trace_id: Option<ProviderTraceId>,
    },
}

/// One stream chunk: a known kind, or an adapter-added kind retained
/// verbatim (the chunk union is merge-extensible).
#[expect(
    clippy::large_enum_variant,
    reason = "the finish chunk carries the two optional dsh response identifiers verbatim (2026-12-21-response-identifiers); boxing a hot stream payload would churn every adapter's match"
)]
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum StreamChunk {
    /// A known chunk kind.
    Known(KnownStreamChunk),
    /// An unknown chunk kind, retained verbatim.
    Other(crate::content::RawObject),
}

/// One compact durable stream record from an assistant settlement or attempt.
///
/// Delta chunks pack into runs (`time0` start timestamp, `dt` inter-event
/// gaps, packed payloads); every never-packed chunk type stays a raw `chunk`
/// record holding the exact original chunk.
///
/// The packed variants keep `dt` and the payload members as separate
/// `Vec`s on the wire (dsh 1:1 shapes), so their length relationship
/// (`dt.len() == members - 1`) is not expressible in the wire type itself;
/// [`PackedRun`] is the constructor-side witness that binds them (and
/// `fr-llm`'s `expand_assistant_stream` re-checks at the durable boundary).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "camelCase", deny_unknown_fields)]
pub enum AssistantStreamRecord {
    /// Packed visible-text delta run.
    #[serde(rename = "text-chunks")]
    #[serde(rename_all = "camelCase")]
    TextChunks {
        /// First chunk timestamp (epoch ms).
        time0: i64,
        /// Block position.
        index: u64,
        /// Inter-event gaps in milliseconds, one per packed text.
        dt: Vec<i64>,
        /// Packed visible texts.
        texts: Vec<String>,
    },
    /// Packed reasoning delta run.
    #[serde(rename = "reasoning-chunks")]
    #[serde(rename_all = "camelCase")]
    ReasoningChunks {
        /// First chunk timestamp (epoch ms).
        time0: i64,
        /// Block position.
        index: u64,
        /// Inter-event gaps in milliseconds, one per packed text.
        dt: Vec<i64>,
        /// Packed reasoning texts.
        texts: Vec<String>,
    },
    /// Packed tool-call delta run.
    #[serde(rename = "tool-call-chunks")]
    #[serde(rename_all = "camelCase")]
    ToolCallChunks {
        /// First chunk timestamp (epoch ms).
        time0: i64,
        /// Block position.
        index: u64,
        /// Inter-event gaps in milliseconds, one per packed fragment.
        dt: Vec<i64>,
        /// Provider-issued call id shared by the run.
        id: ToolCallId,
        /// Tool name; present only when the deltas carried one.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        name: Option<String>,
        /// Packed raw JSON argument fragments.
        args: Vec<String>,
    },
    /// A raw, never-packed chunk (block boundaries, usage, finish, and
    /// malformed tool-call deltas without id or name).
    #[serde(rename = "chunk")]
    #[serde(rename_all = "camelCase")]
    Chunk {
        /// Chunk timestamp (epoch ms).
        time: i64,
        /// The exact original chunk.
        chunk: StreamChunk,
    },
}

/// The pack invariant of one packed run: `dt` carries exactly one gap per
/// pair of consecutive members (`dt.len() == members - 1`).
///
/// The wire type cannot bind `dt` to the payload member count (dsh keeps
/// them as sibling arrays), so third-party consumers of the public
/// `AssistantStreamRecord` face can hold structurally-broken runs. This
/// type makes the invariant constructible-only-when-true: build one from
/// the record's members and the type carries the proof
/// (foundation.md item 13).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PackedRun<'a> {
    /// The inter-event gaps (exactly `members - 1` of them).
    dt: &'a [i64],
    /// The packed member count.
    members: usize,
}

impl<'a> PackedRun<'a> {
    /// Binds a run's gaps to its member count; `None` when the run is
    /// structurally broken (`dt.len() != members - 1`).
    #[must_use]
    pub fn bind(dt: &'a [i64], members: usize) -> Option<Self> {
        (dt.len() == members.saturating_sub(1)).then_some(Self { dt, members })
    }

    /// The validated gaps.
    #[must_use]
    pub const fn dt(&self) -> &'a [i64] {
        self.dt
    }

    /// The validated member count.
    #[must_use]
    pub const fn members(&self) -> usize {
        self.members
    }

    /// Binds whichever packed run the record carries; a raw `chunk` record
    /// has no packed run and answers `None`.
    #[must_use]
    pub fn from_record(record: &'a AssistantStreamRecord) -> Option<Self> {
        match record {
            AssistantStreamRecord::TextChunks { dt, texts, .. }
            | AssistantStreamRecord::ReasoningChunks { dt, texts, .. } => {
                Self::bind(dt, texts.len())
            }
            AssistantStreamRecord::ToolCallChunks { dt, args, .. } => Self::bind(dt, args.len()),
            AssistantStreamRecord::Chunk { .. } => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::call_config::FinishReasonKind;

    /// Q61A: exact-keys at the durable boundary — a record carrying an
    /// extra key is rejected, matching the dsh exactKeys path
    /// (assistant-stream.ts:530-534).
    #[test]
    fn stream_record_rejects_unknown_keys() {
        let raw = serde_json::json!({
            "type": "text-chunks",
            "time0": 1,
            "index": 0,
            "dt": [],
            "texts": ["a"],
            "bogus": 1
        });
        let Err(_) = serde_json::from_value::<AssistantStreamRecord>(raw) else {
            panic!("an extra key must be rejected at the durable boundary");
        };
    }

    #[test]
    fn stream_chunk_keys_are_verbatim_camel_case() {
        let chunk = StreamChunk::Known(KnownStreamChunk::ToolCallDelta {
            index: 0,
            id: ToolCallId::new("c-9"),
            name: Some("bash".to_owned()),
            arguments_delta: "{\"".to_owned(),
        });
        let json = serde_json::to_value(&chunk).unwrap_or_else(|_| serde_json::Value::Null);
        assert_eq!(
            json.get("type").and_then(serde_json::Value::as_str),
            Some("tool-call-delta")
        );
        assert_eq!(
            json.get("argumentsDelta")
                .and_then(serde_json::Value::as_str),
            Some("{\"")
        );
    }

    #[test]
    fn stream_record_packed_run_round_trips() {
        let record = AssistantStreamRecord::ToolCallChunks {
            time0: 1_700_000_000_000,
            index: 2,
            dt: vec![0, 12, 3],
            id: ToolCallId::new("c-9"),
            name: Some("bash".to_owned()),
            args: vec!["{".to_owned(), "\"cmd\"".to_owned()],
        };
        let json = serde_json::to_value(&record).unwrap_or_else(|_| serde_json::Value::Null);
        assert_eq!(
            json.get("time0").and_then(serde_json::Value::as_i64),
            Some(1_700_000_000_000)
        );
        let back: AssistantStreamRecord =
            serde_json::from_value(json).unwrap_or_else(|_| panic!("round trip"));
        assert_eq!(back, record);
    }

    #[test]
    fn finish_chunk_carries_replay_envelope() {
        let chunk = StreamChunk::Known(KnownStreamChunk::Finish {
            reason: FinishReason::Known(FinishReasonKind::Stop),
            replay_state: Some(ReplayEnvelope {
                response: serde_json::json!({"id": "resp-1"}),
                blocks: Some(vec![serde_json::json!({"i": 0})]),
            }),
            request_id: None,
            trace_id: None,
        });
        let json = serde_json::to_value(&chunk).unwrap_or_else(|_| serde_json::Value::Null);
        assert_eq!(
            json["replayState"]["response"]["id"],
            serde_json::json!("resp-1")
        );
    }

    /// The pack invariant bind (foundation.md item 13): [`PackedRun`]
    /// accepts exactly the dt/members pairs a packer produces and refuses
    /// the broken shape the reader defends against.
    #[test]
    fn packed_run_binds_only_well_formed_runs() {
        let good = AssistantStreamRecord::ToolCallChunks {
            time0: 1,
            index: 0,
            dt: vec![0, 5],
            id: ToolCallId::new("c-1"),
            name: None,
            args: vec!["{".to_owned(), "}".to_owned(), ",".to_owned()],
        };
        let bound = PackedRun::from_record(&good).expect("well-formed run binds");
        assert_eq!(bound.members(), 3);
        assert_eq!(bound.dt(), &[0, 5]);

        // A structurally broken run (fewer gaps than members minus one)
        // refuses to bind: the invariant is constructible only when true.
        let broken = AssistantStreamRecord::TextChunks {
            time0: 1,
            index: 0,
            dt: vec![0],
            texts: vec!["a".to_owned(), "b".to_owned(), "c".to_owned()],
        };
        assert!(PackedRun::from_record(&broken).is_none());

        // A raw chunk record has no packed run.
        let raw = AssistantStreamRecord::Chunk {
            time: 1,
            chunk: StreamChunk::Other(crate::content::RawObject::new()),
        };
        assert!(PackedRun::from_record(&raw).is_none());
    }
}
