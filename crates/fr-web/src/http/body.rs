// Rust guideline compliant 2026-11-23
//! Request-body reading with the 1 MiB buffered ceiling (appendix v3 §3).
//!
//! W1-a buffers route bodies: a fixed or chunked body is read into memory up
//! to [`BodyLimits::max_bytes`], past which the request answers 413 and the
//! connection closes. The 300 MiB dual-cap streaming faces land with the W1-b
//! bridge; this seat is the route-handler body.

use std::io::Read;

use chunked_transfer::Decoder;

use super::head::{Framing, HeadError};

/// The body-reading budget one listener resolved at activation.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BodyLimits {
    /// The buffered body byte ceiling (exceeding it answers 413).
    pub max_bytes: usize,
}

impl BodyLimits {
    /// The W1-a buffered ceiling (1 MiB).
    pub const DEFAULT: Self = Self {
        max_bytes: 1024 * 1024,
    };
}

/// Reads one request body according to its declared framing.
///
/// `prefix` carries bytes read past the head (a pipelined body already in
/// hand).
///
/// # Errors
///
/// The body over [`BodyLimits::max_bytes`] answers 413; an I/O failure
/// (including the armed read timeout) answers 408; a malformed chunk framing
/// answers 400.
pub fn read_body(
    stream: &mut impl Read,
    prefix: &mut Vec<u8>,
    framing: Framing,
    limits: &BodyLimits,
) -> Result<Vec<u8>, HeadError> {
    match framing {
        Framing::Empty => Ok(Vec::new()),
        Framing::Fixed(length) => {
            if length > limits.max_bytes {
                return Err(HeadError::status(
                    413,
                    "request body exceeds the buffered ceiling",
                ));
            }
            let mut body = Vec::with_capacity(length);
            let took = prefix.len().min(length);
            body.extend_from_slice(&prefix[..took]);
            prefix.drain(..took);
            while body.len() < length {
                let mut chunk = vec![0_u8; (length - body.len()).min(16 * 1024)];
                match stream.read(&mut chunk) {
                    Ok(0) => {
                        return Err(HeadError::status(400, "connection closed mid-body"));
                    }
                    Ok(read) => body.extend_from_slice(&chunk[..read]),
                    Err(error) => {
                        return Err(HeadError {
                            status: 408,
                            detail: format!("request body read: {error}"),
                        });
                    }
                }
            }
            Ok(body)
        }
        Framing::Chunked => {
            // The chunked decoder is a `Read`; feed it the bytes already in
            // hand first, then the stream, through one chained reader.
            let preloaded = std::mem::take(prefix);
            let mut reader = Decoder::new(std::io::Cursor::new(preloaded).chain(stream.by_ref()));
            let mut body = Vec::new();
            let mut chunk = [0_u8; 16 * 1024];
            loop {
                match reader.read(&mut chunk) {
                    Ok(0) => return Ok(body),
                    Ok(read) => {
                        if body.len() + read > limits.max_bytes {
                            return Err(HeadError::status(
                                413,
                                "request body exceeds the buffered ceiling",
                            ));
                        }
                        body.extend_from_slice(&chunk[..read]);
                    }
                    Err(error)
                        if matches!(
                            error.kind(),
                            std::io::ErrorKind::InvalidData | std::io::ErrorKind::InvalidInput
                        ) =>
                    {
                        return Err(HeadError::status(400, "malformed chunked body"));
                    }
                    Err(error) => {
                        return Err(HeadError {
                            status: 408,
                            detail: format!("request body read: {error}"),
                        });
                    }
                }
            }
        }
    }
}

/// What one streaming-body pump produced.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StreamOutcome {
    /// The body was read to its end and handed to the handler frame by frame.
    Finished,
    /// The handler returned an early response before the body was read out; the
    /// caller writes it with `connection: close` and destroys the request side.
    EarlyResponse,
    /// The body crossed the cap (the caller answers `413` + `connection: close`).
    TooLarge,
}

/// Reads one request body as a stream of chunks, handing each to `on_chunk`.
///
/// `on_chunk(seq, chunk, end)` returns `Ok(true)` when the handler accepted the
/// frame and `Ok(false)` when it answered an early response (the pump stops).
/// The cumulative byte count is checked before every chunk is delivered so the
/// streaming route shares the buffered double-cap semantics: crossing
/// [`BodyLimits::max_bytes`] answers [`StreamOutcome::TooLarge`].
///
/// # Errors
///
/// An I/O failure (including the armed read timeout) surfaces the diagnostic; a
/// malformed chunked body answers a `400` [`HeadError`].
pub fn read_body_stream<S, F>(
    stream: &mut S,
    prefix: &mut Vec<u8>,
    framing: Framing,
    limits: &BodyLimits,
    mut on_chunk: F,
) -> Result<StreamOutcome, HeadError>
where
    S: Read,
    F: FnMut(u64, &[u8], bool) -> bool,
{
    let mut seq = 0_u64;
    let mut received = 0_usize;
    match framing {
        Framing::Empty => {
            // One empty terminal frame.
            let _ = on_chunk(seq, &[], true);
            Ok(StreamOutcome::Finished)
        }
        Framing::Fixed(length) => {
            if length > limits.max_bytes {
                return Ok(StreamOutcome::TooLarge);
            }
            let mut delivered = 0_usize;
            loop {
                let want = (length - delivered).min(16 * 1024);
                let chunk: Vec<u8> = if !prefix.is_empty() {
                    let take = prefix.len().min(want);
                    prefix.drain(..take).collect()
                } else if want == 0 {
                    Vec::new()
                } else {
                    let mut buffer = vec![0_u8; want];
                    match stream.read(&mut buffer) {
                        Ok(0) => {
                            return Err(HeadError::status(400, "connection closed mid-body"));
                        }
                        Ok(read) => {
                            buffer.truncate(read);
                            buffer
                        }
                        Err(error) => {
                            return Err(HeadError {
                                status: 408,
                                detail: format!("request body read: {error}"),
                            });
                        }
                    }
                };
                delivered += chunk.len();
                let last = delivered >= length;
                if !on_chunk(seq, &chunk, last) {
                    return Ok(StreamOutcome::EarlyResponse);
                }
                if last {
                    return Ok(StreamOutcome::Finished);
                }
                seq += 1;
            }
        }
        Framing::Chunked => {
            let preloaded = std::mem::take(prefix);
            let mut reader = Decoder::new(std::io::Cursor::new(preloaded).chain(stream.by_ref()));
            let mut chunk = [0_u8; 16 * 1024];
            loop {
                match reader.read(&mut chunk) {
                    Ok(0) => {
                        // The terminal empty frame.
                        let _ = on_chunk(seq, &[], true);
                        return Ok(StreamOutcome::Finished);
                    }
                    Ok(read) => {
                        if received + read > limits.max_bytes {
                            return Ok(StreamOutcome::TooLarge);
                        }
                        received += read;
                        if !on_chunk(seq, &chunk[..read], false) {
                            return Ok(StreamOutcome::EarlyResponse);
                        }
                        seq += 1;
                    }
                    Err(error)
                        if matches!(
                            error.kind(),
                            std::io::ErrorKind::InvalidData | std::io::ErrorKind::InvalidInput
                        ) =>
                    {
                        return Err(HeadError::status(400, "malformed chunked body"));
                    }
                    Err(error) => {
                        return Err(HeadError {
                            status: 408,
                            detail: format!("request body read: {error}"),
                        });
                    }
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{BodyLimits, StreamOutcome, read_body, read_body_stream};
    use crate::http::head::Framing;
    use std::io::Cursor;

    fn limits(max_bytes: usize) -> BodyLimits {
        BodyLimits { max_bytes }
    }

    #[test]
    fn reads_a_fixed_body_across_the_prefix() {
        let mut prefix = b"wor".to_vec();
        let mut stream = Cursor::new(b"ld".to_vec());
        let body = read_body(&mut stream, &mut prefix, Framing::Fixed(5), &limits(1024))
            .expect("fixed body");
        assert_eq!(body, b"world");
        assert_eq!(prefix.len(), 0, "the prefix is consumed");
    }

    #[test]
    fn refuses_a_fixed_body_over_the_ceiling() {
        let mut prefix = Vec::new();
        let mut stream = Cursor::new(Vec::new());
        let error = read_body(
            &mut stream,
            &mut prefix,
            Framing::Fixed(2048),
            &limits(1024),
        )
        .expect_err("over the ceiling");
        assert_eq!(error.status, 413);
    }

    #[test]
    fn reads_a_chunked_body() {
        let mut prefix = Vec::new();
        let raw = b"5\r\nhello\r\n6\r\n world\r\n0\r\n\r\n".to_vec();
        let mut stream = Cursor::new(raw);
        let body = read_body(&mut stream, &mut prefix, Framing::Chunked, &limits(1024))
            .expect("chunked body");
        assert_eq!(body, b"hello world");
    }

    #[test]
    fn refuses_a_chunked_body_over_the_ceiling() {
        let mut prefix = Vec::new();
        let raw = b"5\r\nhello\r\n6\r\n world\r\n0\r\n\r\n".to_vec();
        let mut stream = Cursor::new(raw);
        let error = read_body(&mut stream, &mut prefix, Framing::Chunked, &limits(4))
            .expect_err("over the ceiling");
        assert_eq!(error.status, 413);
    }

    #[test]
    fn refuses_malformed_chunks() {
        let mut prefix = Vec::new();
        let raw = b"zz\r\nhello\r\n".to_vec();
        let mut stream = Cursor::new(raw);
        let error = read_body(&mut stream, &mut prefix, Framing::Chunked, &limits(1024))
            .expect_err("malformed chunk");
        assert_eq!(error.status, 400);
    }

    #[test]
    fn empty_framing_reads_nothing() {
        let mut prefix = Vec::new();
        let mut stream = Cursor::new(Vec::new());
        let body =
            read_body(&mut stream, &mut prefix, Framing::Empty, &limits(1024)).expect("empty body");
        assert_eq!(body.len(), 0, "no body for an empty framing");
    }

    #[test]
    fn stream_pump_delivers_a_fixed_body_and_a_terminal_frame() {
        let mut prefix = Vec::new();
        let mut stream = Cursor::new(b"hello world".to_vec());
        let mut frames: Vec<(u64, Vec<u8>, bool)> = Vec::new();
        let outcome = read_body_stream(
            &mut stream,
            &mut prefix,
            Framing::Fixed(11),
            &limits(1024),
            |seq, chunk, end| {
                frames.push((seq, chunk.to_vec(), end));
                true
            },
        )
        .expect("pump");
        assert_eq!(outcome, StreamOutcome::Finished);
        let joined: Vec<u8> = frames.iter().flat_map(|(_, c, _)| c.clone()).collect();
        assert_eq!(joined, b"hello world");
        assert!(frames.last().is_some_and(|(_, _, end)| *end));
    }

    #[test]
    fn stream_pump_honours_an_early_response() {
        let mut prefix = Vec::new();
        let mut stream = Cursor::new(b"0123456789".to_vec());
        let mut calls = 0;
        let outcome = read_body_stream(
            &mut stream,
            &mut prefix,
            Framing::Fixed(10),
            &limits(1024),
            |_seq, _chunk, _end| {
                calls += 1;
                false
            },
        )
        .expect("pump");
        assert_eq!(outcome, StreamOutcome::EarlyResponse);
        assert_eq!(calls, 1, "the pump stops at the first refusal");
    }

    #[test]
    fn stream_pump_reports_too_large_for_a_fixed_body() {
        let mut prefix = Vec::new();
        let mut stream = Cursor::new(vec![0_u8; 32]);
        let outcome = read_body_stream(
            &mut stream,
            &mut prefix,
            Framing::Fixed(32),
            &limits(8),
            |_, _, _| true,
        )
        .expect("pump");
        assert_eq!(outcome, StreamOutcome::TooLarge);
    }

    #[test]
    fn stream_pump_reads_a_chunked_body() {
        let mut prefix = Vec::new();
        let raw = b"5\r\nhello\r\n6\r\n world\r\n0\r\n\r\n".to_vec();
        let mut stream = Cursor::new(raw);
        let mut joined = Vec::new();
        let outcome = read_body_stream(
            &mut stream,
            &mut prefix,
            Framing::Chunked,
            &limits(1024),
            |_seq, chunk, _end| {
                joined.extend_from_slice(chunk);
                true
            },
        )
        .expect("pump");
        assert_eq!(outcome, StreamOutcome::Finished);
        assert_eq!(joined, b"hello world");
    }

    #[test]
    fn stream_pump_reports_too_large_for_a_chunked_body() {
        let mut prefix = Vec::new();
        let raw = b"5\r\nhello\r\n6\r\n world\r\n0\r\n\r\n".to_vec();
        let mut stream = Cursor::new(raw);
        let outcome = read_body_stream(
            &mut stream,
            &mut prefix,
            Framing::Chunked,
            &limits(4),
            |_, _, _| true,
        )
        .expect("pump");
        assert_eq!(outcome, StreamOutcome::TooLarge);
    }
}
