// Rust guideline compliant 2026-11-07
//! The bounded process channel (dsh `channel.ts` 1:1).
//!
//! Four-byte big-endian length-prefixed JSON frames, a hard frame cap,
//! incremental parsing across arbitrary chunk boundaries, and a bounded
//! write queue that rejects instead of buffering without limit.
//!
//! The host validates every message because model code can write
//! directly to the inherited descriptor (the dsh module contract), so
//! the receive side reports protocol failures for empty frames, frames
//! over the cap, and undecodable JSON, and the send side charges every
//! queued frame against the same cap before it touches the transport.

use std::io::{Read, Write};

/// The wire error vocabulary (dsh `JsonChannel` failure kinds and
/// message texts, channel.ts lines 45-82).
///
/// The dsh `JsonChannel` carries a `closed` flag, so its `send` rejects
/// with "control channel is closed" before touching the stream. The fr
/// port has no separate closed state: the control endpoint's writer is
/// owned by the pump, and closing it surfaces as the transport's own
/// write failure, which [`ChannelError::Ended`] carries. The state
/// machine is therefore two-state (open, ended) rather than three, and
/// this vocabulary says exactly that — a third variant would advertise a
/// state no producer can enter.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum ChannelError {
    /// One frame arrived empty or over the configured cap.
    #[error("control frame exceeds {0} bytes or is empty")]
    FrameLimit(u64),
    /// The frame bytes were not valid JSON text.
    #[error("control frame is not valid JSON text: {0}")]
    BadJson(String),
    /// The transport ended or failed before the program settled.
    #[error("control channel ended before the program settled: {0}")]
    Ended(String),
    /// The queued control output crossed the configured cap.
    #[error("control output exceeds {0} queued bytes")]
    QueueLimit(u64),
}

/// One duplex byte transport (the control pipe in production, scripted
/// in-memory doubles in tests).
pub trait ByteTransport: Send {
    /// Fills `buf`, returning how many bytes were read (a short read is
    /// an ordinary chunk boundary; `0` means the peer closed).
    ///
    /// # Errors
    ///
    /// Returns the I/O error when the transport fails mid-read.
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize>;

    /// Writes the whole buffer.
    ///
    /// # Errors
    ///
    /// Returns the I/O error when the transport fails mid-write.
    fn write_all(&mut self, buf: &[u8]) -> std::io::Result<()>;
}

impl ByteTransport for std::net::TcpStream {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        Read::read(self, buf)
    }
    fn write_all(&mut self, buf: &[u8]) -> std::io::Result<()> {
        Write::write_all(self, buf)
    }
}

impl ByteTransport for std::os::unix::net::UnixStream {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        Read::read(self, buf)
    }
    fn write_all(&mut self, buf: &[u8]) -> std::io::Result<()> {
        Write::write_all(self, buf)
    }
}

/// One frame pulled off the wire.
///
/// The decoded JSON and its exact body length (the dsh `(message,
/// bytes)` receive pair; the byte count feeds the pending-call budget).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Frame {
    /// The decoded JSON body.
    pub value: serde_json::Value,
    /// The exact wire bytes of the body (the frame length field).
    pub bytes: u64,
}

/// The incremental frame parser (dsh `JsonChannel` read half,
/// channel.ts lines 51-83).
#[derive(Debug)]
pub struct FrameParser {
    max_bytes: u64,
    header: [u8; 4],
    header_bytes: usize,
    payload: Vec<u8>,
    filled: usize,
}

impl FrameParser {
    /// Opens one parser under the frame cap.
    #[must_use]
    pub const fn new(max_bytes: u64) -> Self {
        Self {
            max_bytes,
            header: [0_u8; 4],
            header_bytes: 0,
            payload: Vec::new(),
            filled: 0,
        }
    }

    /// Feeds one chunk; each complete frame is pushed to `frames` in
    /// arrival order (the dsh `onData` loop over chunk boundaries).
    ///
    /// # Errors
    ///
    /// Returns [`ChannelError::FrameLimit`] or [`ChannelError::BadJson`]
    /// at the first invalid frame.
    pub fn feed(&mut self, chunk: &[u8], frames: &mut Vec<Frame>) -> Result<(), ChannelError> {
        let mut offset = 0_usize;
        while offset < chunk.len() {
            if self.header_bytes < 4 {
                let take = (4 - self.header_bytes).min(chunk.len() - offset);
                self.header[self.header_bytes..self.header_bytes + take]
                    .copy_from_slice(&chunk[offset..offset + take]);
                self.header_bytes += take;
                offset += take;
                if self.header_bytes != 4 {
                    continue;
                }
                let length = u64::from(u32::from_be_bytes(self.header));
                if length == 0 || length > self.max_bytes {
                    return Err(ChannelError::FrameLimit(self.max_bytes));
                }
                let Ok(length) = usize::try_from(length) else {
                    return Err(ChannelError::FrameLimit(self.max_bytes));
                };
                self.payload = vec![0_u8; length];
                self.filled = 0;
            }
            let take = (self.payload.len() - self.filled).min(chunk.len() - offset);
            self.payload[self.filled..self.filled + take]
                .copy_from_slice(&chunk[offset..offset + take]);
            self.filled += take;
            offset += take;
            if self.filled != self.payload.len() {
                continue;
            }
            let body = std::mem::take(&mut self.payload);
            self.header_bytes = 0;
            self.filled = 0;
            let text = std::str::from_utf8(&body)
                .map_err(|error| ChannelError::BadJson(error.to_string()))?;
            let value: serde_json::Value = serde_json::from_str(text)
                .map_err(|error| ChannelError::BadJson(error.to_string()))?;
            frames.push(Frame {
                value,
                bytes: body.len() as u64,
            });
        }
        Ok(())
    }

    /// Whether the parser is mid-frame (the dsh `payload !== undefined`
    /// state), exposed for close-path diagnostics.
    #[must_use]
    pub const fn mid_frame(&self) -> bool {
        self.header_bytes != 0 || !self.payload.is_empty()
    }
}

/// Serializes one JSON value into a wire frame.
///
/// The frame is a 4-byte big-endian length plus the UTF-8 body; the
/// body is charged against the queued-byte budget before it touches
/// the transport (dsh `JsonChannel.send`, channel.ts lines 90-121),
/// and the rejection returns instead of writing anything when the
/// charge fails.
///
/// # Errors
///
/// Returns [`ChannelError::QueueLimit`] when the body or the running
/// queue total crosses `max_bytes`, or the transport error when the
/// write fails.
pub fn send_frame(
    transport: &mut (impl ByteTransport + ?Sized),
    value: &serde_json::Value,
    queue: &WriteQueue,
) -> Result<(), ChannelError> {
    let body =
        serde_json::to_vec(value).map_err(|error| ChannelError::BadJson(error.to_string()))?;
    let size = body.len() as u64;
    let max_bytes = queue.max_bytes();
    let charge = queue.charge(size)?;
    let Ok(length) = u32::try_from(body.len()) else {
        return Err(ChannelError::QueueLimit(max_bytes));
    };
    let written = transport
        .write_all(&length.to_be_bytes())
        .and_then(|()| transport.write_all(&body));
    drop(charge);
    written.map_err(|error| ChannelError::Ended(error.to_string()))
}

/// The bounded queued-output accounting.
///
/// A 1:1 port of the dsh `JsonChannel.queuedBytes` and `PendingWrite`
/// set (channel.ts lines 10-13 and 92-110): a charge counts against
/// the cap from acceptance until the guard drops, so in-flight frames
/// can never accumulate without bound.
#[derive(Debug, Clone)]
pub struct WriteQueue {
    inner: std::sync::Arc<std::sync::Mutex<QueueState>>,
}

/// The shared queue accounting behind the cloneable handle.
#[derive(Debug)]
struct QueueState {
    max_bytes: u64,
    queued_bytes: u64,
}

impl WriteQueue {
    /// Opens one queue under the combined queued-output cap.
    #[must_use]
    pub fn new(max_bytes: u64) -> Self {
        Self {
            inner: std::sync::Arc::new(std::sync::Mutex::new(QueueState {
                max_bytes,
                queued_bytes: 0,
            })),
        }
    }

    /// The cap this queue charges against.
    ///
    /// # Panics
    ///
    /// Panics when the queue lock is poisoned; a prior holder panicked
    /// mid-charge.
    #[must_use]
    pub fn max_bytes(&self) -> u64 {
        self.inner
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .max_bytes
    }

    /// The bytes currently charged (the dsh `queuedBytes`).
    ///
    /// # Panics
    ///
    /// Panics when the queue lock is poisoned; a prior holder panicked
    /// mid-charge.
    #[must_use]
    pub fn queued_bytes(&self) -> u64 {
        self.inner
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .queued_bytes
    }

    /// Admits one frame body, rejecting when the body alone or the
    /// running total crosses the cap (dsh `send`'s charge, channel.ts
    /// lines 92-96). The charge releases when the returned guard drops;
    /// several guards may be outstanding at once, the dsh
    /// `Set<PendingWrite>` shape.
    ///
    /// # Panics
    ///
    /// Panics when the queue lock is poisoned; a prior holder panicked
    /// mid-charge.
    ///
    /// # Errors
    ///
    /// Returns [`ChannelError::QueueLimit`] without charging anything.
    pub fn charge(&self, size: u64) -> Result<ChargeGuard, ChannelError> {
        enum Verdict {
            Admit,
            Limit(u64),
        }
        let verdict = {
            let mut state = self
                .inner
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            if size > state.max_bytes || state.queued_bytes + size > state.max_bytes {
                Verdict::Limit(state.max_bytes)
            } else {
                state.queued_bytes += size;
                Verdict::Admit
            }
        };
        match verdict {
            Verdict::Admit => Ok(ChargeGuard {
                inner: std::sync::Arc::clone(&self.inner),
                size,
            }),
            Verdict::Limit(max_bytes) => Err(ChannelError::QueueLimit(max_bytes)),
        }
    }
}

/// One outstanding queued-output charge; the decrement rides drop so
/// every acceptance path (including the error paths above the write)
/// releases exactly once (the dsh `PendingWrite.finish` accounting).
#[derive(Debug)]
pub struct ChargeGuard {
    inner: std::sync::Arc<std::sync::Mutex<QueueState>>,
    size: u64,
}

impl Drop for ChargeGuard {
    fn drop(&mut self) {
        if let Ok(mut state) = self.inner.lock() {
            state.queued_bytes -= self.size;
        }
    }
}

/// Encodes one value into a frame body without sending (the test
/// double path and the write-queue seam).
#[must_use]
pub fn encode_frame(value: &serde_json::Value) -> Vec<u8> {
    let body = serde_json::to_vec(value).unwrap_or_default();
    let Ok(length) = u32::try_from(body.len()) else {
        return Vec::new();
    };
    let mut frame = Vec::with_capacity(body.len() + 4);
    frame.extend_from_slice(&length.to_be_bytes());
    frame.extend_from_slice(&body);
    frame
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    /// An in-memory duplex pair: the "child" half queues whatever the
    /// test writes into the read buffer the host parses from.
    #[derive(Debug, Default)]
    struct Script {
        incoming: Vec<u8>,
        outgoing: Vec<u8>,
    }

    impl ByteTransport for Script {
        fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
            if self.incoming.is_empty() {
                return Ok(0);
            }
            let take = buf.len().min(self.incoming.len());
            buf[..take].copy_from_slice(&self.incoming[..take]);
            self.incoming.drain(..take);
            Ok(take)
        }
        fn write_all(&mut self, buf: &[u8]) -> std::io::Result<()> {
            self.outgoing.extend_from_slice(buf);
            Ok(())
        }
    }

    #[test]
    fn frame_over_limit_is_protocol() {
        let mut parser = FrameParser::new(8);
        let mut frames = Vec::new();
        // A 9-byte body over an 8-byte cap.
        let mut chunk = 9_u32.to_be_bytes().to_vec();
        chunk.extend_from_slice(b"123456789");
        assert_eq!(
            parser.feed(&chunk, &mut frames),
            Err(ChannelError::FrameLimit(8))
        );
        assert!(frames.is_empty(), "frames");
    }

    #[test]
    fn empty_frame_is_protocol() {
        let mut parser = FrameParser::new(8);
        let mut frames = Vec::new();
        assert_eq!(
            parser.feed(&0_u32.to_be_bytes(), &mut frames),
            Err(ChannelError::FrameLimit(8))
        );
    }

    #[test]
    fn split_and_coalesced_chunks_parse() {
        let mut parser = FrameParser::new(1024);
        let first = encode_frame(&json!({"type": "ready"}));
        let second = encode_frame(&json!({"type": "log", "text": "hi"}));
        let mut wire = first.clone();
        wire.extend_from_slice(&second);
        // Feed one byte at a time across both frames.
        let mut frames = Vec::new();
        for byte in &wire {
            parser
                .feed(std::slice::from_ref(byte), &mut frames)
                .expect("byte feed");
        }
        assert_eq!(frames.len(), 2);
        assert_eq!(frames[0].value, json!({"type": "ready"}));
        assert_eq!(frames[1].value, json!({"type": "log", "text": "hi"}));
        assert_eq!(frames[0].bytes, first.len() as u64 - 4);
        assert!(!parser.mid_frame());
    }

    #[test]
    fn bad_json_is_protocol() {
        let mut parser = FrameParser::new(1024);
        let mut wire = 3_u32.to_be_bytes().to_vec();
        wire.extend_from_slice(b"nox");
        let mut frames = Vec::new();
        let error = parser.feed(&wire, &mut frames).expect_err("bad json");
        assert!(matches!(error, ChannelError::BadJson(_)));
    }

    #[test]
    fn write_queue_backpressures() {
        // The queue accounting rejects an in-flight charge that would
        // cross the cap, before any byte moves: a held 16-byte guard
        // (a slow consumer's outstanding frame) leaves no room for a
        // second 16-byte frame under a 20-byte cap.
        let queue = WriteQueue::new(20);
        let first = queue.charge(16).expect("first charge");
        assert_eq!(queue.queued_bytes(), 16);
        let over = queue
            .charge(16)
            .expect_err("in-flight total crosses the cap");
        assert_eq!(over, ChannelError::QueueLimit(20));
        drop(first);
        assert_eq!(queue.queued_bytes(), 0);
        let second = queue.charge(16).expect("charge after release");
        drop(second);
        // A single frame over the cap is refused outright.
        let single = queue.charge(21).expect_err("single frame over the cap");
        assert_eq!(single, ChannelError::QueueLimit(20));
    }

    /// Closing the control endpoint is the transport's own write failure,
    /// not a separate closed state: a failing write reports
    /// [`ChannelError::Ended`] (the two-state vocabulary the removal of
    /// the dead `Closed` variant pins).
    #[test]
    fn a_failed_write_reports_ended() {
        struct Failing {
            fail: bool,
        }
        impl ByteTransport for Failing {
            fn read(&mut self, _buf: &mut [u8]) -> std::io::Result<usize> {
                Ok(0)
            }
            fn write_all(&mut self, _buf: &[u8]) -> std::io::Result<()> {
                if self.fail {
                    Err(std::io::Error::new(
                        std::io::ErrorKind::BrokenPipe,
                        "control channel is closed",
                    ))
                } else {
                    Ok(())
                }
            }
        }
        let queue = WriteQueue::new(64);
        let mut closed = Failing { fail: true };
        match send_frame(&mut closed, &json!({"type": "ready"}), &queue) {
            Err(ChannelError::Ended(message)) => {
                assert!(
                    message.contains("control channel is closed"),
                    "the transport's own text rides along: {message}"
                );
            }
            other => panic!("a closed endpoint reports Ended, got {other:?}"),
        }
        assert_eq!(
            queue.queued_bytes(),
            0,
            "the failed frame releases its charge"
        );
        let mut open = Failing { fail: false };
        assert_eq!(
            send_frame(&mut open, &json!({"type": "ready"}), &queue),
            Ok(())
        );
    }

    #[test]
    fn oversized_single_frame_is_rejected() {
        let mut script = Script::default();
        let queue = WriteQueue::new(32);
        let value = json!({"data": "x".repeat(64)});
        assert_eq!(
            send_frame(&mut script, &value, &queue),
            Err(ChannelError::QueueLimit(32))
        );
        assert!(script.outgoing.is_empty(), "rejected frame wrote nothing");
        assert_eq!(queue.queued_bytes(), 0, "rejection leaves no charge");
    }
}
