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

#[cfg(test)]
mod tests {
    use super::{BodyLimits, read_body};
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
}
