// Rust guideline compliant 2026-11-23
//! Response framing and the gzip/HEAD/keep-alive write path (appendix v3 §3).
//!
//! The listener owns the full response lifecycle: it writes the status line
//! and headers, chooses the body framing, applies the negotiated encoding, and
//! suppresses the body for a HEAD request while keeping the headers a GET would
//! carry. `vary: Accept-Encoding` is written on every response when the
//! listener compresses, and `content-length` rests on the bytes actually sent.

use std::io::Write;

use super::head::Head;
use crate::gzip::{Encoding, GzipConfig, compress, is_compressible, negotiate_encoding};

/// Reason phrases for the statuses the listener answers itself.
///
/// A handler's own status carries no phrase lookup beyond this table; an
/// unknown status renders the empty phrase (legal, if unusual).
#[must_use]
pub const fn reason_phrase(status: u16) -> &'static str {
    match status {
        100 => "Continue",
        200 => "OK",
        204 => "No Content",
        206 => "Partial Content",
        301 => "Moved Permanently",
        302 => "Found",
        303 => "See Other",
        304 => "Not Modified",
        400 => "Bad Request",
        401 => "Unauthorized",
        403 => "Forbidden",
        404 => "Not Found",
        405 => "Method Not Allowed",
        408 => "Request Timeout",
        409 => "Conflict",
        413 => "Payload Too Large",
        414 => "URI Too Long",
        431 => "Request Header Fields Too Large",
        499 => "Client Closed Request",
        500 => "Internal Server Error",
        _ => "",
    }
}

/// One response the listener writes.
#[derive(Debug, Clone, Default)]
pub struct Response {
    /// The HTTP status.
    pub status: u16,
    /// The response headers (names as the handler wrote them).
    pub headers: Vec<(String, String)>,
    /// The response body bytes.
    pub body: Vec<u8>,
}

impl Response {
    /// A bodyless response with one status.
    #[must_use]
    pub const fn status_only(status: u16) -> Self {
        Self {
            status,
            headers: Vec::new(),
            body: Vec::new(),
        }
    }

    /// One header's first value, by case-insensitive name.
    #[must_use]
    pub fn header(&self, name: &str) -> Option<&str> {
        self.headers
            .iter()
            .find(|(key, _)| key.eq_ignore_ascii_case(name))
            .map(|(_, value)| value.as_str())
    }

    fn remove_header(&mut self, name: &str) {
        self.headers
            .retain(|(key, _)| !key.eq_ignore_ascii_case(name));
    }
}

/// Whether a status carries no body by definition.
#[must_use]
pub const fn is_bodyless_status(status: u16) -> bool {
    matches!(status, 100..=199 | 204 | 304)
}

/// Writes one response's status line and headers only, for a body the caller
/// streams afterwards (the `bodyStream` chunk pull; appendix v3 §4.4).
///
/// The gzip path is skipped: a streamed body is already produced by the
/// handler (the export ZIP is pre-compressed and an `/api/file` read carries its
/// own type, neither eligible for transport gzip under the listener's rules).
/// `content-length` is taken verbatim from the reply (the handler knows its
/// size); a missing value writes no length, so the stream is implicitly
/// close-delimited.
///
/// # Errors
///
/// A socket write failure surfaces the io diagnostic; the caller destroys the
/// connection.
pub fn write_head_only(
    stream: &mut impl Write,
    request: &Head,
    response: &Response,
) -> std::io::Result<()> {
    let _ = request;
    let mut head = String::with_capacity(256);
    head.push_str("HTTP/1.1 ");
    head.push_str(&response.status.to_string());
    let phrase = reason_phrase(response.status);
    if !phrase.is_empty() {
        head.push(' ');
        head.push_str(phrase);
    }
    head.push_str("\r\n");
    for (name, value) in &response.headers {
        head.push_str(name);
        head.push_str(": ");
        head.push_str(value);
        head.push_str("\r\n");
    }
    head.push_str("\r\n");
    stream.write_all(head.as_bytes())?;
    stream.flush()
}

/// Writes one response over the connection.
///
/// `request` supplies the method (a HEAD suppresses the body but keeps the
/// headers), the negotiated encoding, and the keep-alive decision.
///
/// # Errors
///
/// A socket write failure surfaces the io diagnostic; the caller destroys the
/// connection.
pub fn write_response(
    stream: &mut impl Write,
    request: &Head,
    gzip: Option<&GzipConfig>,
    mut response: Response,
) -> std::io::Result<()> {
    let is_head = request.method.eq_ignore_ascii_case("HEAD");
    let bodyless = is_bodyless_status(response.status);
    let mut body = std::mem::take(&mut response.body);
    let mut encoded = false;
    if bodyless {
        body.clear();
        response.remove_header("content-length");
    } else if let Some(config) = gzip {
        // Negotiate first, then decide eligibility: the `vary` header and the
        // encoding choice are both side effects of a compressing listener.
        let encoding = negotiate_encoding(request.header("accept-encoding"));
        let content_range = response.header("content-range").map(str::to_owned);
        let content_type = response.header("content-type").map(str::to_owned);
        let content_length = response
            .header("content-length")
            .and_then(|value| value.trim().parse::<usize>().ok())
            .or(Some(body.len()));
        if encoding == Encoding::Gzip
            && is_compressible(
                config,
                content_range.as_deref(),
                content_type.as_deref(),
                content_length,
            )
        {
            body = compress(config, &body).map_err(std::io::Error::other)?;
            response.remove_header("content-length");
            response.remove_header("content-encoding");
            response
                .headers
                .push(("content-encoding".to_owned(), "gzip".to_owned()));
            encoded = true;
        }
        if response.header("vary").is_none() {
            response
                .headers
                .push(("vary".to_owned(), "Accept-Encoding".to_owned()));
        }
    }

    // The length rests on the bytes actually sent; a handler's stale
    // content-length is replaced (a HEAD keeps the GET length).
    response.remove_header("content-length");
    if !bodyless {
        response
            .headers
            .push(("content-length".to_owned(), body.len().to_string()));
    }

    let mut head = String::with_capacity(256);
    head.push_str("HTTP/1.1 ");
    head.push_str(&response.status.to_string());
    let phrase = reason_phrase(response.status);
    if !phrase.is_empty() {
        head.push(' ');
        head.push_str(phrase);
    }
    head.push_str("\r\n");
    for (name, value) in &response.headers {
        head.push_str(name);
        head.push_str(": ");
        head.push_str(value);
        head.push_str("\r\n");
    }
    head.push_str("\r\n");
    stream.write_all(head.as_bytes())?;
    if !bodyless && !is_head {
        stream.write_all(&body)?;
    }
    stream.flush()?;
    let _ = encoded;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::{Response, is_bodyless_status, reason_phrase, write_response};
    use crate::gzip::GzipConfig;
    use crate::http::head::{Head, HeadLimits, HeadRead, read_head};
    use flate2::read::GzDecoder;
    use std::io::{Cursor, Read as _};

    fn request(method: &str, extra: &str) -> Head {
        let raw = format!("{method} /x HTTP/1.1\r\n{extra}\r\n");
        let mut cursor = Cursor::new(raw.into_bytes());
        let mut buffer = Vec::new();
        match read_head(&mut cursor, &mut buffer, &HeadLimits::DEFAULT).expect("head") {
            HeadRead::Head(head) => head,
            HeadRead::Closed => panic!("a head was sent"),
        }
    }

    fn write_bytes(gzip: Option<&GzipConfig>, request: &Head, response: Response) -> Vec<u8> {
        let mut out = Vec::new();
        write_response(&mut out, request, gzip, response).expect("response written");
        out
    }

    fn write(gzip: Option<&GzipConfig>, request: &Head, response: Response) -> String {
        // A text-only helper: every non-gzip fixture body is ASCII, so a
        // compressed reply must go through `write_bytes`.
        String::from_utf8(write_bytes(gzip, request, response)).expect("utf8 response")
    }

    /// Splits one raw response into its head text and its body bytes.
    fn split_head(raw: &[u8]) -> (String, Vec<u8>) {
        let at = raw
            .windows(4)
            .position(|window| window == b"\r\n\r\n")
            .expect("head terminator")
            + 4;
        (
            String::from_utf8(raw[..at].to_vec()).expect("utf8 head"),
            raw[at..].to_vec(),
        )
    }

    fn gzip_config() -> GzipConfig {
        GzipConfig {
            level: 1,
            threshold_bytes: 16,
        }
    }

    #[test]
    fn writes_status_headers_and_body() {
        let raw = write(
            None,
            &request("GET", ""),
            Response {
                status: 200,
                headers: vec![("content-type".to_owned(), "text/plain".to_owned())],
                body: b"hi".to_vec(),
            },
        );
        assert!(raw.starts_with("HTTP/1.1 200 OK\r\n"), "{raw}");
        assert!(raw.contains("content-length: 2\r\n"), "{raw}");
        assert!(raw.ends_with("\r\n\r\nhi"), "{raw}");
    }

    #[test]
    fn gzip_compresses_eligible_and_skips_exempt() {
        let config = gzip_config();
        let body = "compressible response ".repeat(8);
        let compressed = write_bytes(
            Some(&config),
            &request("GET", "Accept-Encoding: gzip\r\n"),
            Response {
                status: 200,
                headers: vec![("content-type".to_owned(), "application/json".to_owned())],
                body: body.clone().into_bytes(),
            },
        );
        let (head, payload) = split_head(&compressed);
        assert!(head.contains("content-encoding: gzip"), "{head}");
        assert!(head.contains("vary: Accept-Encoding"), "{head}");
        let mut decoder = GzDecoder::new(payload.as_slice());
        let mut round = String::new();
        decoder.read_to_string(&mut round).expect("inflate");
        assert_eq!(round, body);

        // Small body: below the threshold, no encoding, but `vary` stays.
        let small = write(
            Some(&config),
            &request("GET", "Accept-Encoding: gzip\r\n"),
            Response {
                status: 200,
                headers: vec![("content-type".to_owned(), "text/plain".to_owned())],
                body: b"tiny".to_vec(),
            },
        );
        assert!(!small.contains("content-encoding"), "{small}");
        assert!(small.contains("vary: Accept-Encoding"), "{small}");

        // content-range is exempt.
        let ranged = write(
            Some(&config),
            &request("GET", "Accept-Encoding: gzip\r\n"),
            Response {
                status: 206,
                headers: vec![
                    ("content-type".to_owned(), "application/json".to_owned()),
                    ("content-range".to_owned(), "bytes 0-15/160".to_owned()),
                ],
                body: body.into_bytes(),
            },
        );
        assert!(!ranged.contains("content-encoding"), "{ranged}");
    }

    #[test]
    fn head_keeps_headers_and_drops_the_body() {
        let raw = write(
            None,
            &request("HEAD", ""),
            Response {
                status: 200,
                headers: vec![("content-type".to_owned(), "text/html".to_owned())],
                body: b"<html></html>".to_vec(),
            },
        );
        assert!(raw.contains("content-length: 13\r\n"), "{raw}");
        assert!(raw.ends_with("\r\n\r\n"), "{raw}");
    }

    #[test]
    fn bodyless_statuses_carry_no_length() {
        assert!(is_bodyless_status(204));
        assert!(is_bodyless_status(304));
        assert!(!is_bodyless_status(200));
        let raw = write(None, &request("GET", ""), Response::status_only(204));
        assert!(!raw.contains("content-length"), "{raw}");
    }

    #[test]
    fn reason_phrases_cover_the_listener_statuses() {
        assert_eq!(reason_phrase(400), "Bad Request");
        assert_eq!(reason_phrase(431), "Request Header Fields Too Large");
        assert_eq!(reason_phrase(600), "");
    }
}
