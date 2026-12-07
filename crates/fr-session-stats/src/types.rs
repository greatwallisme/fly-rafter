//! The `sessionStats` projection view vocabulary (dsh
//! `session-stats/src/types.ts` 1:1): the ONE home of the projection-key
//! declaration and its wire shape.
//!
//! Whole-log conversation figures, independent of how much history a client
//! has paged in. Counts and wall times all fold from the complete durable log;
//! every field is 0 until its first contributing event lands. Field names
//! mirror the client window fold so an assembly without this unit can fall
//! back to it wholesale.

#![forbid(unsafe_code)]

/// Whole-log conversation figures (the published `sessionStats` view).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SessionStatsProjection {
    /// Distinct turns carrying at least one closed step (`step/end`); rejected
    /// or empty turns are uncounted.
    pub turns: u64,
    /// Closed steps (`step/end` events) — completed, failed, and cancelled
    /// steps alike.
    pub steps: u64,
    /// Summed model wall time (`step/start` → `assistant/message`) over steps
    /// that assembled a message.
    pub llm_ms: u64,
    /// Summed tool wall time over `tool/call` → `tool/result` pairs matched by
    /// callId.
    pub tool_ms: u64,
    /// Summed first-token latency (`step/start` → first non-empty delta chunk)
    /// over `ttftSteps`.
    pub ttft_ms: u64,
    /// Steps carrying a recorded first token.
    pub ttft_steps: u64,
    /// Summed decode wall time (first token → `assistant/message`) over steps
    /// that also report output tokens.
    pub decode_ms: u64,
    /// Summed provider output tokens over the same decode-timed steps.
    pub decode_tokens: u64,
}
