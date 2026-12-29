//! The session stream-open shapes (the gateway's live-tail subscriptions).

use serde_json::Value;

/// One stream open's outcome: the opening frames and the live-tail subscription
/// (the gateway owns the tail, since it already listens to the event bus).
#[derive(Debug)]
pub struct StreamOpen {
    /// The opening frames the gateway queues before it starts the tail.
    pub frames: Vec<Value>,
    /// The subscription continuing the stream, or `None` for a fire-and-forget
    /// open (the gateway then queues `end`).
    pub tail: Option<StreamTail>,
}

/// The live tail an adapter reports for a stream endpoint.
#[derive(Debug)]
pub enum StreamTail {
    /// A `session.follow` tail: one session's durable events.
    Follow(crate::descriptors::FollowSubscription),
    /// A `session.control` tail: the host-wide projection broadcast (no single
    /// session; the gateway filters each frame against the opener's principal).
    Control,
    /// A polled adapter tail: the gateway polls `webApi#stream-poll` at its
    /// carrier rhythm and forwards the frames it returns (the streamed
    /// session search).
    Adapter {
        /// The adapter stream identity the poll routes on.
        stream_id: String,
        /// The cursor the next poll resumes from.
        cursor: u64,
    },
}
