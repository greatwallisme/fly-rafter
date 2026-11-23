// Rust guideline compliant 2026-11-23
//! The `/api` bridge limits the carrier enforces (appendix v3 §4.4; dsh
//! `client/connection/src/http-bridge.ts` ported as pure decisions).
//!
//! A dylib boundary cannot carry a live `Request`/`Response` stream, so the
//! carrier (fr-web) owns the socket and asks these pure predicates before it
//! reads a byte: which body mode a route declared, whether a buffered request
//! has crossed the 300 MiB cap (the Content-Length precheck AND the running
//! accumulation both count), whether a streaming response starts before its
//! request finished (the `connection: close` marker), and whether the response
//! side shows the client went away. The carrier maps each decision to bytes;
//! this module never touches I/O.

/// The request-body handling one `/api` exact route declares.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BodyMode {
    /// The body is read into memory under the cap.
    Buffered,
    /// The body streams to the handler under backpressure.
    Streaming,
}

impl BodyMode {
    /// The absent-declaration default (`buffered`, the dsh `requestBodyMode`
    /// fall-through).
    #[must_use]
    pub const fn default_mode() -> Self {
        Self::Buffered
    }

    /// The wire label (`buffered` / `streaming`).
    #[must_use]
    pub const fn label(self) -> &'static str {
        match self {
            Self::Buffered => "buffered",
            Self::Streaming => "streaming",
        }
    }
}

/// The default `/api` body cap.
///
/// Sized for the default aggregate image limit (200 MiB) after base64
/// expansion plus envelope headroom (~267.7 MiB), rounded up. The bridge
/// buffers each body, so this is also the per-request resident bound (dsh
/// `DEFAULT_MAX_REQUEST_BODY_BYTES`).
pub const DEFAULT_MAX_REQUEST_BODY_BYTES: usize = 300 * 1024 * 1024;

/// The buffered-cap verdict (either arm crossing answers `413` +
/// `connection: close`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BufferedVerdict {
    /// The declared (or accumulated) length is within the cap.
    Within,
    /// The request crossed the cap; answer `413` and close the connection.
    TooLarge,
}

/// Checks the declared `Content-Length` before any byte is read.
#[must_use]
pub const fn precheck_declared_length(
    declared: Option<usize>,
    max_bytes: usize,
) -> BufferedVerdict {
    match declared {
        Some(length) if length > max_bytes => BufferedVerdict::TooLarge,
        _ => BufferedVerdict::Within,
    }
}

/// Checks the running accumulation after each chunk.
#[must_use]
pub const fn accumulate(received: usize, next_chunk: usize, max_bytes: usize) -> BufferedVerdict {
    if received.saturating_add(next_chunk) > max_bytes {
        BufferedVerdict::TooLarge
    } else {
        BufferedVerdict::Within
    }
}

/// Whether a streaming response header must carry `connection: close`: the
/// response started before the request body finished.
#[must_use]
pub const fn streaming_needs_close(request_unread: bool) -> bool {
    request_unread
}

/// Whether the response side shows the client went away: the response is not
/// complete (`writableEnded` false) when its close/error edge fires.
///
/// The request body finishing does NOT count — since Node 16 a request's
/// `close` fires as soon as its body is consumed (immediately for a bodyless
/// GET), which would abort a streaming response right after open.
#[must_use]
pub const fn is_disconnect(writable_ended: bool) -> bool {
    !writable_ended
}

/// The write disposition for one chunk: a short write means the socket buffer
/// is full and the carrier must block on the rest (the drain equivalent).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WriteDisposition {
    /// The whole chunk was written.
    Complete,
    /// A short write; keep writing the remainder (blocks until drained).
    Continue,
}

/// Decides the write disposition from a requested length and the bytes an
/// equivalent non-blocking write accepted.
#[must_use]
pub const fn write_disposition(requested: usize, written: usize) -> WriteDisposition {
    if written >= requested {
        WriteDisposition::Complete
    } else {
        WriteDisposition::Continue
    }
}

#[cfg(test)]
mod tests {
    use super::{
        BodyMode, BufferedVerdict, WriteDisposition, accumulate, is_disconnect,
        precheck_declared_length, streaming_needs_close, write_disposition,
    };

    #[test]
    fn buffered_cap_precheck_and_accumulation_both_answer_413() {
        let max = 8;
        assert_eq!(
            precheck_declared_length(Some(9), max),
            BufferedVerdict::TooLarge
        );
        assert_eq!(
            precheck_declared_length(Some(8), max),
            BufferedVerdict::Within
        );
        assert_eq!(precheck_declared_length(None, max), BufferedVerdict::Within);
        // The accumulation arm: 5 + 4 = 9 crosses an 8-byte cap.
        assert_eq!(accumulate(5, 4, max), BufferedVerdict::TooLarge);
        assert_eq!(accumulate(4, 4, max), BufferedVerdict::Within);
        // The production cap is the 300 MiB constant.
        assert_eq!(super::DEFAULT_MAX_REQUEST_BODY_BYTES, 314_572_800);
    }

    #[test]
    fn streaming_response_marks_connection_close_when_request_unread() {
        assert!(streaming_needs_close(true));
        assert!(!streaming_needs_close(false));
    }

    #[test]
    fn disconnect_is_response_side_only() {
        // The request body finished (its close fired) but the response is still
        // writing: not a disconnect.
        assert!(
            !is_disconnect(true),
            "a finished response is not a disconnect"
        );
        assert!(
            is_disconnect(false),
            "an unfinished response is a disconnect"
        );
    }

    #[test]
    fn backpressure_is_a_blocking_write_all() {
        assert_eq!(write_disposition(8, 8), WriteDisposition::Complete);
        assert_eq!(write_disposition(8, 3), WriteDisposition::Continue);
    }

    #[test]
    fn body_mode_default_is_buffered() {
        assert_eq!(BodyMode::default_mode(), BodyMode::Buffered);
        assert_eq!(BodyMode::Streaming.label(), "streaming");
    }
}
