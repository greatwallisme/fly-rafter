//! The newline-delimited frame codec (the dsh `JsonRpcLineTransport`
//! buffering rules).
//!
//! Lines split on `\n` and UTF-8 chunk boundaries carry across reads
//! (the dsh `StringDecoder` twin — a multi-byte character split across
//! stdin chunks decodes, never truncates). The scan is byte-level: `0x0A` never occurs inside a multi-byte UTF-8
//! sequence, so a newline found in the byte buffer is a real delimiter.
//! A trailing partial sequence stays buffered until its continuation
//! arrives; at EOF it decodes lossily (invalid bytes become `U+FFFD`,
//! which the JSON parse then refuses — the dsh malformed-line ignore).

pub use fr_wire::acp::MAX_LINE_BYTES;

/// One incremental byte buffer carrying partial lines across reads.
///
/// `push` refuses when the *incomplete* line exceeds [`MAX_LINE_BYTES`]
/// with the byte count that tripped the cap: a peer that never emits a
/// newline must not grow the resident buffer without limit (fr is a
/// long-lived process; the dsh `LineBuffer` carries the same theoretical
/// exposure — foundation.md item 15 documents the deliberate hardening
/// deviation). A single complete newline-terminated line is handed
/// through; the JSON frame layer bounds that path downstream.
#[derive(Debug, Default)]
pub struct LineBuffer {
    bytes: Vec<u8>,
}

impl LineBuffer {
    /// Feeds one read chunk and returns every complete line it closes
    /// (without the newline).
    ///
    /// # Errors
    ///
    /// Returns the oversized byte count when the incomplete line exceeds
    /// [`MAX_LINE_BYTES`]; the buffer keeps its state so the caller can
    /// drain diagnostics before closing.
    pub fn push(&mut self, chunk: &[u8]) -> Result<Vec<Vec<u8>>, usize> {
        self.bytes.extend_from_slice(chunk);
        let mut lines = Vec::new();
        while let Some(newline) = self.bytes.iter().position(|byte| *byte == b'\n') {
            let line: Vec<u8> = self.bytes.drain(..=newline).collect();
            lines.push(line[..line.len() - 1].to_vec());
        }
        if self.bytes.len() > MAX_LINE_BYTES {
            return Err(self.bytes.len());
        }
        Ok(lines)
    }

    /// Drains the trailing partial line at EOF (`None` when nothing is
    /// buffered).
    pub fn flush(&mut self) -> Option<Vec<u8>> {
        let bytes = std::mem::take(&mut self.bytes);
        if bytes.is_empty() { None } else { Some(bytes) }
    }
}

#[cfg(test)]
mod tests {
    use super::{LineBuffer, MAX_LINE_BYTES};

    #[test]
    fn lines_split_on_newlines_and_empty_lines_survive() {
        let mut buffer = LineBuffer::default();
        assert_eq!(
            buffer.push(b"{\"a\":1}\n\n{\"b\":2}\n"),
            Ok(vec![
                b"{\"a\":1}".to_vec(),
                Vec::new(),
                b"{\"b\":2}".to_vec(),
            ])
        );
        assert_eq!(buffer.flush(), None);
    }

    #[test]
    fn a_partial_line_stays_buffered_until_its_newline() {
        let mut buffer = LineBuffer::default();
        assert_eq!(buffer.push(b"{\"a\":"), Ok(Vec::<Vec<u8>>::new()));
        assert_eq!(buffer.push(b"1}\n"), Ok(vec![b"{\"a\":1}".to_vec()]));
    }

    #[test]
    fn a_multibyte_character_split_across_chunks_survives() {
        let mut buffer = LineBuffer::default();
        // "目" is three bytes; the chunk boundary cuts inside it.
        let full = "{\"t\":\"目\"}\n";
        let (head, tail) = full.as_bytes().split_at(9);
        assert_eq!(buffer.push(head), Ok(Vec::<Vec<u8>>::new()));
        assert_eq!(
            buffer.push(tail),
            Ok(vec![
                std::string::String::from("{\"t\":\"目\"}").into_bytes()
            ])
        );
    }

    /// The line cap (foundation.md item 15): exactly at the cap buffers,
    /// one byte past refuses with the offending size, and a complete
    /// oversized line still closes.
    #[test]
    fn an_oversized_unterminated_line_refuses_with_its_size() {
        let mut buffer = LineBuffer::default();
        let at_cap = vec![b'x'; MAX_LINE_BYTES];
        assert_eq!(buffer.push(&at_cap), Ok(Vec::<Vec<u8>>::new()));
        let error = buffer
            .push(b"!")
            .expect_err("one byte past the cap refuses");
        assert_eq!(error, MAX_LINE_BYTES + 1);
        // Complete lines still close before the cap trips.
        let mut fresh = LineBuffer::default();
        let head = vec![b'y'; MAX_LINE_BYTES];
        let oversized_line = [head, b"\n".to_vec()].concat();
        assert_eq!(
            fresh.push(&oversized_line),
            Ok(vec![vec![b'y'; MAX_LINE_BYTES]])
        );
    }

    #[test]
    fn eof_flushes_the_trailing_partial_line() {
        let mut buffer = LineBuffer::default();
        let _ = buffer.push(b"{\"trailing\"");
        assert_eq!(buffer.flush(), Some(b"{\"trailing\"".to_vec()));
        assert_eq!(buffer.flush(), None);
    }
}
