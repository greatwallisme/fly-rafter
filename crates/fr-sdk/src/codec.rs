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

/// One incremental byte buffer carrying partial lines across reads.
#[derive(Debug, Default)]
pub struct LineBuffer {
    bytes: Vec<u8>,
}

impl LineBuffer {
    /// Feeds one read chunk and returns every complete line it closes
    /// (without the newline).
    pub fn push(&mut self, chunk: &[u8]) -> Vec<Vec<u8>> {
        self.bytes.extend_from_slice(chunk);
        let mut lines = Vec::new();
        while let Some(newline) = self.bytes.iter().position(|byte| *byte == b'\n') {
            let line: Vec<u8> = self.bytes.drain(..=newline).collect();
            lines.push(line[..line.len() - 1].to_vec());
        }
        lines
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
    use super::LineBuffer;

    #[test]
    fn lines_split_on_newlines_and_empty_lines_survive() {
        let mut buffer = LineBuffer::default();
        assert_eq!(
            buffer.push(b"{\"a\":1}\n\n{\"b\":2}\n"),
            vec![b"{\"a\":1}".to_vec(), Vec::new(), b"{\"b\":2}".to_vec(),]
        );
        assert_eq!(buffer.flush(), None);
    }

    #[test]
    fn a_partial_line_stays_buffered_until_its_newline() {
        let mut buffer = LineBuffer::default();
        assert_eq!(buffer.push(b"{\"a\":"), Vec::<Vec<u8>>::new());
        assert_eq!(buffer.push(b"1}\n"), vec![b"{\"a\":1}".to_vec()]);
    }

    #[test]
    fn a_multibyte_character_split_across_chunks_survives() {
        let mut buffer = LineBuffer::default();
        // "目" is three bytes; the chunk boundary cuts inside it.
        let full = "{\"t\":\"目\"}\n";
        let (head, tail) = full.as_bytes().split_at(9);
        assert_eq!(buffer.push(head), Vec::<Vec<u8>>::new());
        assert_eq!(
            buffer.push(tail),
            vec![std::string::String::from("{\"t\":\"目\"}").into_bytes()]
        );
    }

    #[test]
    fn eof_flushes_the_trailing_partial_line() {
        let mut buffer = LineBuffer::default();
        buffer.push(b"{\"trailing\"");
        assert_eq!(buffer.flush(), Some(b"{\"trailing\"".to_vec()));
        assert_eq!(buffer.flush(), None);
    }
}
