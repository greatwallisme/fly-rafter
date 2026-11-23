// Rust guideline compliant 2026-11-23
//! Request-head parsing and the framing hardening rules (appendix v3 §3).
//!
//! `httparse` owns the request line and header grammar; this module adds the
//! rules a hand-written carrier must supply where Node's `http` module supplies
//! them for free: a bounded request line and header block, a header-count
//! ceiling, and the ambiguous-length refusals (`Content-Length` beside
//! `Transfer-Encoding`, duplicate `Content-Length`, a non-numeric length).

use std::io::Read;

/// The head-reading budgets one listener resolved at activation.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct HeadLimits {
    /// The request-line byte ceiling.
    pub request_line_bytes: usize,
    /// The whole head (request line plus headers) byte ceiling.
    pub header_block_bytes: usize,
    /// The header count ceiling.
    pub header_count: usize,
}

impl HeadLimits {
    /// The defaults (8 KiB line, 64 KiB block, 100 headers).
    pub const DEFAULT: Self = Self {
        request_line_bytes: 8 * 1024,
        header_block_bytes: 64 * 1024,
        header_count: 100,
    };
}

/// One parsed request head.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Head {
    /// The uppercase HTTP method.
    pub method: String,
    /// The request target (path plus query, verbatim).
    pub target: String,
    /// The HTTP minor version (0 or 1).
    pub minor_version: u8,
    /// The headers in wire order (names lowercased).
    pub headers: Vec<(String, String)>,
    /// The exact request-head bytes the peer sent (the upgrade handshake
    /// re-reads them verbatim, which must preserve the wire casing of the
    /// `Sec-WebSocket-*` names the RFC6455 validator inspects).
    pub wire: Vec<u8>,
}

impl Head {
    /// One header's first value, by case-insensitive name.
    #[must_use]
    pub fn header(&self, name: &str) -> Option<&str> {
        self.headers
            .iter()
            .find(|(key, _)| key.eq_ignore_ascii_case(name))
            .map(|(_, value)| value.as_str())
    }

    /// Every value of one header, by case-insensitive name.
    pub fn header_all<'a>(&'a self, name: &'a str) -> impl Iterator<Item = &'a str> + 'a {
        self.headers
            .iter()
            .filter(move |(key, _)| key.eq_ignore_ascii_case(name))
            .map(|(_, value)| value.as_str())
    }

    /// Whether the peer asked to upgrade the connection.
    #[must_use]
    pub fn wants_upgrade(&self) -> bool {
        self.header("upgrade").is_some()
            && self.header("connection").is_some_and(|value| {
                value
                    .split(',')
                    .any(|token| token.trim().eq_ignore_ascii_case("upgrade"))
            })
    }

    /// Whether the peer expects a `100 Continue` before the body.
    #[must_use]
    pub fn expects_continue(&self) -> bool {
        self.header("expect")
            .is_some_and(|value| value.trim().eq_ignore_ascii_case("100-continue"))
    }

    /// Whether the connection stays open after this exchange.
    #[must_use]
    pub fn keep_alive(&self) -> bool {
        let connection = self.header("connection");
        let has_keep_alive = connection.is_some_and(|value| {
            value
                .split(',')
                .any(|token| token.trim().eq_ignore_ascii_case("keep-alive"))
        });
        let has_close = connection.is_some_and(|value| {
            value
                .split(',')
                .any(|token| token.trim().eq_ignore_ascii_case("close"))
        });
        if self.minor_version == 0 {
            has_keep_alive && !has_close
        } else {
            !has_close
        }
    }

    /// The body framing the head declares.
    ///
    /// # Errors
    ///
    /// `Content-Length` beside `Transfer-Encoding`, a duplicate
    /// `Content-Length`, a non-numeric length, and a `Transfer-Encoding` other
    /// than `chunked` all refuse (the ambiguous-framing hardening).
    pub fn body_framing(&self) -> Result<Framing, HeadError> {
        let lengths: Vec<&str> = self.header_all("content-length").collect();
        let transfer = self.header("transfer-encoding");
        if !lengths.is_empty() && transfer.is_some() {
            return Err(HeadError::status(
                400,
                "content-length beside transfer-encoding",
            ));
        }
        if lengths.len() > 1 {
            return Err(HeadError::status(400, "duplicate content-length"));
        }
        if let Some(raw) = lengths.first() {
            let length = raw.trim().parse::<usize>().map_err(|error| {
                HeadError::status(400, &format!("content-length is not a byte count: {error}"))
            })?;
            return Ok(Framing::Fixed(length));
        }
        if let Some(value) = transfer {
            let codings: Vec<String> = value
                .split(',')
                .map(|coding| coding.trim().to_ascii_lowercase())
                .filter(|coding| !coding.is_empty())
                .collect();
            if codings.len() == 1 && codings[0] == "chunked" {
                return Ok(Framing::Chunked);
            }
            return Err(HeadError::status(400, "unsupported transfer-encoding"));
        }
        Ok(Framing::Empty)
    }
}

/// The request-body framing one head declares.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Framing {
    /// No body.
    Empty,
    /// A body of exactly this many bytes.
    Fixed(usize),
    /// A chunked body.
    Chunked,
}

/// A refused request, carrying the status the listener answers.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HeadError {
    /// The HTTP status to answer.
    pub status: u16,
    /// The diagnostic text (stderr; never sent to the peer).
    pub detail: String,
}

impl HeadError {
    /// One refusal with an HTTP status and a diagnostic.
    #[must_use]
    pub fn status(status: u16, detail: &str) -> Self {
        Self {
            status,
            detail: detail.to_owned(),
        }
    }
}

impl std::fmt::Display for HeadError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{} ({})", self.detail, self.status)
    }
}

impl std::error::Error for HeadError {}

/// The outcome of one head parse.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ParseOutcome {
    /// A complete head consuming this many bytes.
    Complete(usize),
    /// More bytes are needed.
    Partial,
}

/// The result of reading one head off a stream.
#[derive(Debug)]
pub enum HeadRead {
    /// A complete head was read.
    Head(Head),
    /// The peer closed the connection cleanly before sending any byte of a new
    /// head (the keep-alive close path).
    Closed,
}

/// Reads one request head, enforcing [`HeadLimits`].
///
/// `buffer` carries bytes read past the previous request (a pipelined request
/// already in hand); the head's bytes are drained from it.
///
/// # Errors
///
/// A line or block over budget answers 414/431; a malformed head answers 400;
/// an I/O failure (including the armed read timeout) surfaces as a
/// [`HeadError`] the caller turns into a destroyed connection.
pub fn read_head(
    stream: &mut impl Read,
    buffer: &mut Vec<u8>,
    limits: &HeadLimits,
) -> Result<HeadRead, HeadError> {
    let mut chunk = [0_u8; 4096];
    loop {
        if let ParseOutcome::Complete(consumed) = parse(buffer, limits)? {
            let head = build_head(&buffer[..consumed])?;
            buffer.drain(..consumed);
            return Ok(HeadRead::Head(head));
        }
        if buffer.len() >= limits.header_block_bytes {
            return Err(HeadError::status(
                431,
                "request head exceeds the header block budget",
            ));
        }
        match stream.read(&mut chunk) {
            Ok(0) => {
                if buffer.is_empty() {
                    return Ok(HeadRead::Closed);
                }
                return Err(HeadError::status(400, "connection closed mid-head"));
            }
            Ok(read) => buffer.extend_from_slice(&chunk[..read]),
            Err(error) => {
                return Err(HeadError {
                    status: 408,
                    detail: format!("request head read: {error}"),
                });
            }
        }
    }
}

/// Parses the buffer without a stream read.
fn parse(bytes: &[u8], limits: &HeadLimits) -> Result<ParseOutcome, HeadError> {
    // The request line must terminate within its own budget; without this the
    // 64 KiB block budget would admit a 64 KiB request line.
    let line_end = bytes.windows(2).position(|window| window == b"\r\n");
    match line_end {
        Some(end) if end > limits.request_line_bytes => {
            return Err(HeadError::status(414, "request line exceeds its budget"));
        }
        None if bytes.len() > limits.request_line_bytes => {
            return Err(HeadError::status(414, "request line exceeds its budget"));
        }
        _ => {}
    }
    let mut headers = vec![httparse::EMPTY_HEADER; limits.header_count];
    let mut request = httparse::Request::new(&mut headers);
    // The header-count ceiling is a budget, not a grammar limit: httparse
    // reports `TooManyHeaders` only when it runs past the slot table, and a
    // head that exactly fills the table parses complete. `httparse::Request`
    // records every header it parsed against the borrowed table, so the table
    // length equals the header count once parsing terminates.
    match request.parse(bytes) {
        Ok(httparse::Status::Complete(consumed)) => {
            if request.headers.len() >= limits.header_count {
                return Err(HeadError::status(431, "too many request headers"));
            }
            Ok(ParseOutcome::Complete(consumed))
        }
        Ok(httparse::Status::Partial) => Ok(ParseOutcome::Partial),
        Err(httparse::Error::TooManyHeaders) => {
            Err(HeadError::status(431, "too many request headers"))
        }
        Err(error) => Err(HeadError::status(
            400,
            &format!("malformed request head: {error:?}"),
        )),
    }
}

/// Builds the normalized [`Head`] from a complete head byte range.
fn build_head(bytes: &[u8]) -> Result<Head, HeadError> {
    let mut slots = vec![httparse::EMPTY_HEADER; 256];
    let mut request = httparse::Request::new(&mut slots);
    let status = request
        .parse(bytes)
        .map_err(|error| HeadError::status(400, &format!("malformed request head: {error:?}")))?;
    if !matches!(status, httparse::Status::Complete(_)) {
        return Err(HeadError::status(400, "truncated request head"));
    }
    let method = request
        .method
        .ok_or_else(|| HeadError::status(400, "missing request method"))?
        .to_ascii_uppercase();
    let target = request
        .path
        .ok_or_else(|| HeadError::status(400, "missing request target"))?
        .to_owned();
    let version = request
        .version
        .ok_or_else(|| HeadError::status(400, "missing HTTP version"))?;
    let headers = request
        .headers
        .iter()
        .map(|header| {
            (
                header.name.to_ascii_lowercase(),
                String::from_utf8_lossy(header.value).into_owned(),
            )
        })
        .collect();
    Ok(Head {
        method,
        target,
        minor_version: version,
        headers,
        wire: bytes.to_vec(),
    })
}

/// Splits one request target into its pathname and query parts.
#[must_use]
pub fn split_target(target: &str) -> (&str, &str) {
    match target.split_once('?') {
        Some((path, query)) => (path, query),
        None => (target, ""),
    }
}

/// Percent-decodes one pathname.
///
/// # Errors
///
/// A malformed `%` escape refuses (the per-request 400 face).
pub fn decode_path(raw: &str) -> Result<String, HeadError> {
    let bytes = raw.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut index = 0;
    while index < bytes.len() {
        match bytes[index] {
            b'%' => {
                let hex = bytes
                    .get(index + 1..index + 3)
                    .ok_or_else(|| HeadError::status(400, "malformed percent escape"))?;
                let text = std::str::from_utf8(hex).map_err(|error| {
                    HeadError::status(400, &format!("malformed percent escape: {error}"))
                })?;
                let byte = u8::from_str_radix(text, 16).map_err(|error| {
                    HeadError::status(400, &format!("malformed percent escape: {error}"))
                })?;
                out.push(byte);
                index += 3;
            }
            byte => {
                out.push(byte);
                index += 1;
            }
        }
    }
    Ok(String::from_utf8_lossy(&out).into_owned())
}

#[cfg(test)]
mod tests {
    use super::{Framing, HeadError, HeadLimits, HeadRead, decode_path, read_head, split_target};
    use std::io::Cursor;

    use std::fmt::Write as _;

    fn read(raw: &[u8], limits: HeadLimits) -> Result<HeadRead, HeadError> {
        let mut cursor = Cursor::new(raw.to_vec());
        let mut buffer = Vec::new();
        read_head(&mut cursor, &mut buffer, &limits)
    }

    fn head(raw: &str) -> super::Head {
        match read(raw.as_bytes(), HeadLimits::DEFAULT).expect("a complete head") {
            HeadRead::Head(head) => head,
            HeadRead::Closed => panic!("a head was sent"),
        }
    }

    #[test]
    fn reads_a_head_and_splits_the_target() {
        let request = head("GET /api/file?x=1 HTTP/1.1\r\nHost: 127.0.0.1:3080\r\n\r\n");
        assert_eq!(request.method, "GET");
        assert_eq!(request.target, "/api/file?x=1");
        assert_eq!(split_target(&request.target), ("/api/file", "x=1"));
        assert_eq!(request.header("host"), Some("127.0.0.1:3080"));
        assert!(request.keep_alive());
    }

    #[test]
    fn rejects_conflicting_length_framing() {
        let both =
            head("POST /x HTTP/1.1\r\nContent-Length: 5\r\nTransfer-Encoding: chunked\r\n\r\n");
        assert_eq!(
            both.body_framing()
                .expect_err("CL beside TE refuses")
                .status,
            400
        );

        let duplicate = head("POST /x HTTP/1.1\r\nContent-Length: 5\r\nContent-Length: 6\r\n\r\n");
        assert_eq!(
            duplicate
                .body_framing()
                .expect_err("duplicate CL refuses")
                .status,
            400
        );

        let invalid = head("POST /x HTTP/1.1\r\nContent-Length: nope\r\n\r\n");
        assert_eq!(
            invalid
                .body_framing()
                .expect_err("invalid CL refuses")
                .status,
            400
        );

        let chunked = head("POST /x HTTP/1.1\r\nTransfer-Encoding: chunked\r\n\r\n");
        assert_eq!(chunked.body_framing().expect("chunked"), Framing::Chunked);

        let fixed = head("POST /x HTTP/1.1\r\nContent-Length: 12\r\n\r\n");
        assert_eq!(fixed.body_framing().expect("fixed"), Framing::Fixed(12));

        let empty = head("GET /x HTTP/1.1\r\n\r\n");
        assert_eq!(empty.body_framing().expect("empty"), Framing::Empty);
    }

    #[test]
    fn rejects_oversized_request_line_and_headers() {
        let long_line = format!("GET /{} HTTP/1.1\r\n\r\n", "a".repeat(9000));
        let error = read(long_line.as_bytes(), HeadLimits::DEFAULT).expect_err("line budget");
        assert_eq!(error.status, 414);

        let mut many = String::from("GET / HTTP/1.1\r\n");
        for index in 0..120 {
            write!(many, "X-{index}: v\r\n").expect("write to string");
        }
        many.push_str("\r\n");
        let error = read(many.as_bytes(), HeadLimits::DEFAULT).expect_err("header count");
        assert_eq!(error.status, 431);

        let mut big = String::from("GET / HTTP/1.1\r\nX-Big: ");
        big.push_str(&"a".repeat(70 * 1024));
        big.push_str("\r\n\r\n");
        let error = read(big.as_bytes(), HeadLimits::DEFAULT).expect_err("block budget");
        assert_eq!(error.status, 431);
    }

    #[test]
    fn http10_closes_unless_keep_alive_requested() {
        let plain = head("GET / HTTP/1.0\r\n\r\n");
        assert!(!plain.keep_alive());
        let keep = head("GET / HTTP/1.0\r\nConnection: keep-alive\r\n\r\n");
        assert!(keep.keep_alive());
        let http11_close = head("GET / HTTP/1.1\r\nConnection: close\r\n\r\n");
        assert!(!http11_close.keep_alive());
    }

    #[test]
    fn detects_upgrade_and_expect_continue() {
        let upgrade = head(
            "GET /ws HTTP/1.1\r\nUpgrade: websocket\r\nConnection: keep-alive, Upgrade\r\n\r\n",
        );
        assert!(upgrade.wants_upgrade());
        let expect = head("POST /x HTTP/1.1\r\nExpect: 100-continue\r\nContent-Length: 3\r\n\r\n");
        assert!(expect.expects_continue());
    }

    #[test]
    fn a_closed_connection_without_bytes_reports_closed() {
        let outcome = read(b"", HeadLimits::DEFAULT).expect("clean close");
        assert!(matches!(outcome, HeadRead::Closed));
        let truncated = read(b"GET / HTTP/1.1\r\nHost: x", HeadLimits::DEFAULT);
        assert_eq!(truncated.expect_err("closed mid-head").status, 400);
    }

    #[test]
    fn decodes_percent_escapes_and_refuses_malformed_ones() {
        assert_eq!(decode_path("/a%20b").expect("decoded"), "/a b");
        assert_eq!(decode_path("/plain").expect("decoded"), "/plain");
        assert_eq!(decode_path("/%zz").expect_err("malformed").status, 400);
        assert_eq!(decode_path("/%4").expect_err("short escape").status, 400);
    }
}
