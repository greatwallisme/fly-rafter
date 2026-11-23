// Rust guideline compliant 2026-11-23
//! The per-stream uplink budget and the logical-stream table (appendix v3 §6.1;
//! a transcription of dsh `stream-server.ts`'s `UplinkInbox` and
//! `RemoteStreamMuxConnection`).
//!
//! The carrier owns the socket; the gateway owns this state machine. One
//! `feed` call folds one inbound text frame into the table and answers the
//! downlink frames the carrier must write plus an optional close instruction.
//! Uplink budget accounting counts the whole text frame's UTF-8 bytes (including
//! frame overhead), measured by the carrier.

use std::collections::BTreeMap;

use serde_json::Value;

use crate::frames::{
    CLOSE_INVALID, ClientFrame, CloseInstruction, EVENTS_ENDPOINT, REASON_INVALID,
    RemoteStreamFailure, ServerFrame,
};

/// The default per-stream uplink budget (verbatim 262144).
pub const DEFAULT_STREAM_INBOX_BYTES: usize = 262_144;

/// The `gateway/uplink-overflow` failure code.
pub const CODE_UPLINK_OVERFLOW: &str = "gateway/uplink-overflow";
/// The `gateway/protocol` failure code.
pub const CODE_PROTOCOL: &str = "gateway/protocol";

pub use crate::frames::CloseInstruction as CloseInstructionOut;

/// What one inbound frame produced.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct FeedOutcome {
    /// The downlink frames the carrier writes, in order.
    pub downlinks: Vec<ServerFrame>,
    /// A close instruction (`None` keeps the socket).
    pub close: Option<CloseInstruction>,
}

impl FeedOutcome {
    /// A quiet outcome (nothing to write, no close).
    #[must_use]
    pub const fn quiet() -> Self {
        Self {
            downlinks: Vec::new(),
            close: None,
        }
    }
}

/// One logical stream's state.
#[derive(Debug)]
struct ActiveStream {
    endpoint: String,
    /// Buffered uplink frame bytes.
    bytes: usize,
    /// Whether the uplink half was closed.
    ended: bool,
    /// Whether the stream is still open for uplink frames (its downlink has not
    /// settled).
    live: bool,
}

/// The per-connection mux state machine.
#[derive(Debug)]
pub struct MuxState {
    streams: BTreeMap<String, ActiveStream>,
    inbox_bytes: usize,
}

impl MuxState {
    /// A fresh table with one budget.
    #[must_use]
    pub const fn new(inbox_bytes: usize) -> Self {
        Self {
            streams: BTreeMap::new(),
            inbox_bytes,
        }
    }

    /// Whether a logical stream id is currently live.
    #[must_use]
    pub fn is_live(&self, stream_id: &str) -> bool {
        self.streams
            .get(stream_id)
            .is_some_and(|stream| stream.live)
    }

    /// Marks one stream's downlink settled: it leaves the interactive table
    /// (later `item`/`end`/`cancel` for it drop silently).
    pub fn settle(&mut self, stream_id: &str) {
        self.streams.remove(stream_id);
    }

    /// Folds one inbound text frame into the table.
    ///
    /// `bytes` is the whole text frame's UTF-8 length (the carrier measures it);
    /// a caller that cannot measure passes `text.len()`.
    ///
    /// # Errors
    ///
    /// A malformed/duplicate-open frame fails with the protocol diagnostic; the
    /// caller closes the socket `1008`. An `$events` open is rejected here and
    /// belongs to [`crate::events`] (the gateway routes it before `feed`).
    pub fn feed(&mut self, frame: &ClientFrame, bytes: usize) -> Result<FeedOutcome, String> {
        let outcome = match frame {
            ClientFrame::Open {
                stream_id,
                endpoint,
                ..
            } => {
                if endpoint == EVENTS_ENDPOINT {
                    // The caller routes `$events` opens before `feed`.
                    return Err("api gateway: the $events stream is routed before feed".to_owned());
                }
                if self.is_live(stream_id) {
                    FeedOutcome {
                        downlinks: Vec::new(),
                        close: Some(CloseInstruction {
                            code: CLOSE_INVALID,
                            reason: REASON_INVALID.to_owned(),
                        }),
                    }
                } else {
                    self.streams.insert(
                        stream_id.clone(),
                        ActiveStream {
                            endpoint: endpoint.clone(),
                            bytes: 0,
                            ended: false,
                            live: true,
                        },
                    );
                    FeedOutcome::quiet()
                }
            }
            ClientFrame::Item { stream_id, .. } => self.feed_item(stream_id, bytes),
            ClientFrame::End { stream_id } => {
                if let Some(stream) = self.streams.get_mut(stream_id) {
                    stream.ended = true;
                }
                FeedOutcome::quiet()
            }
            ClientFrame::Cancel { stream_id } => {
                // A cancel settles the stream; later frames drop silently.
                self.streams.remove(stream_id);
                FeedOutcome::quiet()
            }
        };
        Ok(outcome)
    }

    /// Folds one uplink item: an unknown stream drops it, an ended stream and an
    /// over-budget stream each fail with their own error frame.
    fn feed_item(&mut self, stream_id: &str, bytes: usize) -> FeedOutcome {
        let Some(stream) = self.streams.get_mut(stream_id) else {
            // A finished/cancelled stream drops its later frames.
            return FeedOutcome::quiet();
        };
        if stream.ended {
            let endpoint = stream.endpoint.clone();
            return self.fail_stream(
                stream_id,
                CODE_PROTOCOL,
                format!("api gateway: Remote stream uplink item after end ({endpoint})"),
            );
        }
        if stream.bytes + bytes > self.inbox_bytes {
            let budget = self.inbox_bytes;
            let endpoint = stream.endpoint.clone();
            return self.fail_stream(
                stream_id,
                CODE_UPLINK_OVERFLOW,
                format!(
                    "api gateway: Remote stream uplink exceeded {budget} buffered bytes ({endpoint})"
                ),
            );
        }
        stream.bytes += bytes;
        FeedOutcome::quiet()
    }

    /// Fails one logical stream with one error frame and leaves it settled.
    fn fail_stream(&mut self, stream_id: &str, code: &str, message: String) -> FeedOutcome {
        let endpoint = self
            .streams
            .remove(stream_id)
            .map(|stream| stream.endpoint)
            .unwrap_or_default();
        FeedOutcome {
            downlinks: vec![ServerFrame::Error {
                stream_id: stream_id.to_owned(),
                error: RemoteStreamFailure {
                    code: code.to_owned(),
                    message,
                    details: serde_json::json!({ "endpoint": endpoint }),
                },
            }],
            close: None,
        }
    }

    /// Sends one downlink item for a live stream (the pump's face). A settled
    /// stream answers nothing.
    #[must_use]
    pub fn downlink_item(&self, stream_id: &str, value: Option<Value>) -> Option<ServerFrame> {
        self.is_live(stream_id).then(|| ServerFrame::Item {
            stream_id: stream_id.to_owned(),
            value,
        })
    }

    /// Sends the downlink end for a live stream and settles it.
    pub fn downlink_end(&mut self, stream_id: &str) -> Option<ServerFrame> {
        if !self.is_live(stream_id) {
            return None;
        }
        self.settle(stream_id);
        Some(ServerFrame::End {
            stream_id: stream_id.to_owned(),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::{DEFAULT_STREAM_INBOX_BYTES, MuxState};
    use crate::frames::{ClientFrame, ServerFrame};

    fn open(stream_id: &str) -> ClientFrame {
        ClientFrame::Open {
            stream_id: stream_id.to_owned(),
            endpoint: "session.follow".to_owned(),
            payload: serde_json::json!({}),
        }
    }

    fn item(stream_id: &str) -> ClientFrame {
        ClientFrame::Item {
            stream_id: stream_id.to_owned(),
            value: Some(serde_json::json!(1)),
        }
    }

    #[test]
    fn the_default_budget_is_262144() {
        assert_eq!(DEFAULT_STREAM_INBOX_BYTES, 262_144);
    }

    #[test]
    fn open_then_item_end_cancel_fold_into_the_table() {
        let mut mux = MuxState::new(DEFAULT_STREAM_INBOX_BYTES);
        assert_eq!(mux.feed(&open("s1"), 40).expect("open").downlinks.len(), 0);
        assert!(mux.is_live("s1"));
        assert_eq!(mux.feed(&item("s1"), 32).expect("item").downlinks.len(), 0);
        assert_eq!(
            mux.feed(
                &ClientFrame::End {
                    stream_id: "s1".to_owned()
                },
                26
            )
            .expect("end")
            .downlinks
            .len(),
            0
        );
        assert_eq!(
            mux.feed(
                &ClientFrame::Cancel {
                    stream_id: "s1".to_owned()
                },
                29
            )
            .expect("cancel")
            .downlinks
            .len(),
            0
        );
        assert!(!mux.is_live("s1"), "cancel settles the stream");
    }

    #[test]
    fn finished_stream_frames_are_dropped_silently() {
        let mut mux = MuxState::new(DEFAULT_STREAM_INBOX_BYTES);
        mux.feed(&open("s1"), 40).expect("open");
        mux.settle("s1");
        for frame in [
            item("s1"),
            ClientFrame::End {
                stream_id: "s1".to_owned(),
            },
            ClientFrame::Cancel {
                stream_id: "s1".to_owned(),
            },
        ] {
            let outcome = mux.feed(&frame, 10).expect("dropped");
            assert_eq!(
                outcome.downlinks.len(),
                0,
                "no downlink for a finished stream"
            );
            assert!(outcome.close.is_none(), "no close for a finished stream");
        }
    }

    #[test]
    fn duplicate_open_closes_the_socket() {
        let mut mux = MuxState::new(DEFAULT_STREAM_INBOX_BYTES);
        mux.feed(&open("s1"), 40).expect("first open");
        let outcome = mux.feed(&open("s1"), 40).expect("duplicate handled");
        assert_eq!(outcome.downlinks.len(), 0);
        let close = outcome.close.expect("duplicate open closes");
        assert_eq!(close.code, 1008);
        assert_eq!(close.reason, "invalid Remote stream request");
    }

    #[test]
    fn uplink_overflow_and_item_after_end_fail_without_closing() {
        // One small-budget table covers both failures: an overflow item and an
        // item after the client's half-close.
        let mut overflow = MuxState::new(64);
        overflow.feed(&open("s1"), 1).expect("open");
        let crossed = overflow.feed(&item("s1"), 65).expect("overflow");
        assert!(crossed.close.is_none());
        let ServerFrame::Error { error, .. } = &crossed.downlinks[0] else {
            panic!("overflow answers an error frame");
        };
        assert_eq!(error.code, "gateway/uplink-overflow");

        let mut ended = MuxState::new(1024);
        ended.feed(&open("s1"), 1).expect("open");
        ended
            .feed(
                &ClientFrame::End {
                    stream_id: "s1".to_owned(),
                },
                1,
            )
            .expect("end");
        let after = ended.feed(&item("s1"), 1).expect("after end");
        assert!(after.close.is_none());
        let ServerFrame::Error { error, .. } = &after.downlinks[0] else {
            panic!("item after end answers an error frame");
        };
        assert_eq!(error.code, "gateway/protocol");
    }

    #[test]
    fn uplink_budget_counts_whole_frames_and_overflow_fails_without_closing() {
        let mut mux = MuxState::new(64);
        mux.feed(&open("s1"), 1).expect("open");
        // 64 bytes exactly is admitted.
        assert_eq!(mux.feed(&item("s1"), 64).expect("item").downlinks.len(), 0);
        // The next byte crosses the budget.
        let outcome = mux.feed(&item("s1"), 1).expect("overflow");
        assert!(outcome.close.is_none(), "overflow never closes the socket");
        assert_eq!(outcome.downlinks.len(), 1);
        let ServerFrame::Error { error, .. } = &outcome.downlinks[0] else {
            panic!("overflow answers an error frame");
        };
        assert_eq!(error.code, "gateway/uplink-overflow");
        assert!(error.details.get("endpoint").is_some());
        assert!(!mux.is_live("s1"), "the overflowed stream is settled");
    }

    #[test]
    fn item_after_end_fails_with_protocol_code() {
        let mut mux = MuxState::new(1024);
        mux.feed(&open("s1"), 1).expect("open");
        mux.feed(
            &ClientFrame::End {
                stream_id: "s1".to_owned(),
            },
            1,
        )
        .expect("end");
        let outcome = mux.feed(&item("s1"), 1).expect("item after end");
        assert!(outcome.close.is_none());
        let ServerFrame::Error { error, .. } = &outcome.downlinks[0] else {
            panic!("item after end answers an error frame");
        };
        assert_eq!(error.code, "gateway/protocol");
    }

    #[test]
    fn downlinks_follow_the_live_table() {
        let mut mux = MuxState::new(1024);
        mux.feed(&open("s1"), 1).expect("open");
        assert!(
            mux.downlink_item("s1", Some(serde_json::json!(7)))
                .is_some()
        );
        let end = mux.downlink_end("s1").expect("end frame");
        assert!(matches!(end, ServerFrame::End { .. }));
        assert!(mux.downlink_item("s1", None).is_none(), "settled stream");
        assert!(mux.downlink_end("s1").is_none());
    }

    #[test]
    fn events_open_is_routed_before_feed() {
        let mut mux = MuxState::new(1024);
        let frame = ClientFrame::Open {
            stream_id: "s1".to_owned(),
            endpoint: "$events".to_owned(),
            payload: serde_json::json!({"args":{}}),
        };
        mux.feed(&frame, 1)
            .expect_err("events open is routed before feed");
    }
}
