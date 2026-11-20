// Rust guideline compliant 2026-11-14
//! LSP base-protocol framing: `Content-Length`-delimited JSON-RPC over a
//! byte stream (dsh `lsp-stdio/framing.ts` 1:1).
//!
//! The encoder emits one framed message; the decoder buffers incoming bytes
//! and yields complete bodies while bounding the header and total message
//! size.

use serde_json::Value;

/// The header/body separator in the LSP base protocol.
const HEADER_SEPARATOR: &[u8] = b"\r\n\r\n";

/// Cap on the header section so a server that never terminates it cannot
/// grow the buffer forever.
const MAX_HEADER_BYTES: usize = 1 << 16;

/// Encodes one JSON-RPC message as a framed buffer
/// (`Content-Length: N\r\n\r\n<utf-8 json>`).
///
/// # Errors
///
/// The value's serialization failure (kernel-produced values cannot fail).
pub fn encode_message(message: &Value) -> Result<Vec<u8>, String> {
    let body = serde_json::to_vec(message).map_err(|error| format!("encode message: {error}"))?;
    let mut framed = format!("Content-Length: {}\r\n\r\n", body.len()).into_bytes();
    framed.extend_from_slice(&body);
    Ok(framed)
}

/// A streaming decoder for `Content-Length`-framed JSON-RPC.
#[derive(Debug)]
pub struct MessageDecoder {
    buffer: Vec<u8>,
    /// Where the next header search starts: everything before it is a
    /// consumed prefix, so a long coalesced batch is scanned once instead of
    /// once per frame (the per-frame `windows()` re-scan was O(n²)).
    scan_from: usize,
    max_message_bytes: u64,
}

impl MessageDecoder {
    /// A decoder refusing any single framed body larger than `max`.
    #[must_use]
    pub const fn new(max_message_bytes: u64) -> Self {
        Self {
            buffer: Vec::new(),
            scan_from: 0,
            max_message_bytes,
        }
    }

    /// Appends a chunk and returns every message body that is now complete.
    ///
    /// # Errors
    ///
    /// A malformed header, an oversized header or body, or a non-JSON body
    /// (the stream position is unrecoverable: the caller fails the
    /// connection).
    pub fn push(&mut self, chunk: &[u8]) -> Result<Vec<Value>, String> {
        self.buffer.extend_from_slice(chunk);
        let mut messages = Vec::new();
        loop {
            let Some(step) = self.next()? else {
                return Ok(messages);
            };
            messages.push(step);
        }
    }

    fn next(&mut self) -> Result<Option<Value>, String> {
        let Some(separator) = find(&self.buffer[self.scan_from..], HEADER_SEPARATOR)
            .map(|offset| self.scan_from + offset)
        else {
            if self.buffer.len() > MAX_HEADER_BYTES {
                return Err(format!(
                    "LSP header exceeded {MAX_HEADER_BYTES} bytes without a terminator"
                ));
            }
            // No terminator yet: the next push resumes from here instead of
            // re-scanning the whole buffer.
            self.scan_from = self.buffer.len().saturating_sub(HEADER_SEPARATOR.len() - 1);
            return Ok(None);
        };
        if separator > MAX_HEADER_BYTES {
            return Err(format!("LSP header exceeded {MAX_HEADER_BYTES} bytes"));
        }
        let header = std::str::from_utf8(&self.buffer[..separator])
            .map_err(|error| format!("LSP header was not UTF-8: {error}"))?;
        let content_length = parse_content_length(header)?;
        if content_length > self.max_message_bytes {
            return Err(format!(
                "LSP message length {content_length} exceeds the {}-byte limit",
                self.max_message_bytes
            ));
        }
        let body_start = separator + HEADER_SEPARATOR.len();
        // `content_length` may be up to the (bounded) message limit, but the
        // addition must still be checked: on a 32-bit target a length near
        // `usize::MAX` would wrap to a small `body_end` and slice the wrong
        // window instead of refusing.
        let content_length = usize::try_from(content_length).map_err(|_error| {
            format!("LSP message length {content_length} does not fit this platform's usize")
        })?;
        let body_end = body_start.checked_add(content_length).ok_or_else(|| {
            format!("LSP message length {content_length} overflows the frame offset")
        })?;
        if self.buffer.len() < body_end {
            return Ok(None);
        }
        let body = &self.buffer[body_start..body_end];
        let message = serde_json::from_slice(body)
            .map_err(|error| format!("LSP message body was not valid JSON: {error}"))?;
        // Consume the frame: drop exactly the consumed prefix. The earlier
        // O(n²) came from re-scanning the whole buffer for the header on
        // every frame; the cursor above keeps that scan linear, and this one
        // move per frame is the same shift `drain` always performed.
        self.buffer.drain(..body_end);
        self.scan_from = 0;
        Ok(Some(message))
    }
}

fn find(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    haystack
        .windows(needle.len())
        .position(|window| window == needle)
}

/// Reads the `Content-Length` header value (case-insensitive), rejecting a
/// missing or non-numeric one.
fn parse_content_length(header: &str) -> Result<u64, String> {
    for line in header.split("\r\n") {
        let Some(colon) = line.find(':') else {
            continue;
        };
        if !line[..colon].trim().eq_ignore_ascii_case("content-length") {
            continue;
        }
        let value = line[colon + 1..].trim();
        let invalid = || format!("invalid Content-Length header: {line:?}");
        let Ok(parsed) = value.parse::<i64>() else {
            return Err(invalid());
        };
        if parsed < 0 {
            return Err(invalid());
        }
        return u64::try_from(parsed).map_or_else(|_| Err(invalid()), Ok);
    }
    Err(format!(
        "LSP header block missing Content-Length: {header:?}"
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn decoder() -> MessageDecoder {
        MessageDecoder::new(4096)
    }

    /// A batch of many coalesced frames decodes fully (the scan cursor must
    /// not skip a header, and every frame is consumed exactly once).
    #[test]
    fn lsp_stdio_framing_decodes_a_large_coalesced_batch() {
        let body = json!({"jsonrpc": "2.0", "id": 1, "result": "xxxxxxxxxxxxxxxx"});
        let one = encode_message(&body).expect("encode");
        let mut batch = Vec::new();
        for _ in 0..500 {
            batch.extend_from_slice(&one);
        }
        let messages = MessageDecoder::new(4096)
            .push(&batch)
            .expect("decode batch");
        assert_eq!(messages.len(), 500);
        assert_eq!(messages[499], body);
    }

    /// The framing bounds: an oversized header, an oversized body, invalid
    /// JSON, split and coalesced frames, and case-insensitive headers.
    #[test]
    fn lsp_stdio_framing_bounds() {
        // A single framed message and two coalesced in one chunk.
        let one = encode_message(&json!({"jsonrpc": "2.0", "id": 1, "result": 1})).expect("encode");
        let mut decoder_one = decoder();
        let messages = decoder_one.push(&one).expect("decode one");
        assert_eq!(messages.len(), 1);
        let mut coalesced = one.clone();
        coalesced.extend_from_slice(&one);
        let messages = decoder().push(&coalesced).expect("decode coalesced");
        assert_eq!(messages.len(), 2);
        // A frame split across chunks.
        let (first, second) = one.split_at(one.len() / 2);
        let mut split = decoder();
        assert!(
            split.push(first).expect("partial").is_empty(),
            "a split frame yields nothing yet"
        );
        assert_eq!(split.push(second).expect("complete").len(), 1);
        // A case-insensitive header with an extra header line.
        let mut custom = b"content-type: application/vscode-jsonrpc; charset=utf-8\r\nContent-LENGTH: 2\r\n\r\n{}".to_vec();
        assert_eq!(decoder().push(&custom).expect("case-insensitive").len(), 1);
        custom.clear();
        // Rejections.
        let oversized_body = b"Content-Length: 5000\r\n\r\n".to_vec();
        let mut small = MessageDecoder::new(64);
        small
            .push(&oversized_body)
            .expect_err("an oversized body is fatal");
        decoder()
            .push(b"Content-Length: 2\r\n\r\nno")
            .expect_err("invalid JSON is fatal");
        decoder()
            .push(b"X-Other: 1\r\n\r\n{}")
            .expect_err("missing Content-Length");
        assert!(
            decoder().push(b"Content-Length: abc\r\n\r\n{}").is_err(),
            "non-numeric Content-Length"
        );
        let mut endless = decoder();
        endless
            .push(&vec![b'x'; MAX_HEADER_BYTES + 1])
            .expect_err("an endless header is fatal");
    }
}
