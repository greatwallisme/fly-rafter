// Rust guideline compliant 2026-11-23
//! gzip negotiation and response compression (dsh `host/webserver/src/index.ts`
//! `createGzipMiddleware`, ported).
//!
//! Compression applies only to socket-backed responses. A `content-range`
//! response or a `text/event-stream` is never compressed (ranges are already
//! encoded, events must stream); a `multipart/form-data` response is always
//! compressed regardless of its content type's usual filter. Every negotiated
//! response carries `vary: Accept-Encoding`.

use std::io::Write as _;

use flate2::Compression;
use flate2::write::GzEncoder;

/// The compression settings one listener resolved at activation.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct GzipConfig {
    /// The DEFLATE level (0–9).
    pub level: u32,
    /// The minimum known response length eligible for gzip.
    pub threshold_bytes: usize,
}

impl GzipConfig {
    /// The dsh defaults (`level 1`, `threshold 1024`).
    pub const DEFAULT_LEVEL: u32 = 1;
    /// The default threshold.
    pub const DEFAULT_THRESHOLD_BYTES: usize = 1024;
}

/// The wire encoding the request negotiated for one response.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Encoding {
    /// No transport encoding.
    Identity,
    /// gzip transport encoding.
    Gzip,
}

/// Negotiates the response encoding from one `Accept-Encoding` header.
///
/// The vocabulary is `gzip|identity`. A missing or unparsable header reads as
/// identity; a present gzip entry wins when its quality exceeds identity's
/// (identity defaults to quality 1, matching the dsh `negotiator` behavior).
#[must_use]
pub fn negotiate_encoding(accept_encoding: Option<&str>) -> Encoding {
    let Some(header) = accept_encoding else {
        return Encoding::Identity;
    };
    let mut gzip_q = None;
    let mut identity_q = None;
    for item in header.split(',') {
        let mut parts = item.trim().split(';');
        let token = parts.next().unwrap_or("").trim().to_ascii_lowercase();
        let mut quality = 1.0_f32;
        for parameter in parts {
            if let Some((name, value)) = parameter.split_once('=')
                && name.trim().eq_ignore_ascii_case("q")
                && let Ok(parsed) = value.trim().parse::<f32>()
            {
                quality = parsed.clamp(0.0, 1.0);
            }
        }
        match token.as_str() {
            "gzip" => gzip_q = Some(quality.max(gzip_q.unwrap_or(0.0))),
            "identity" => identity_q = Some(quality.max(identity_q.unwrap_or(0.0))),
            _ => {}
        }
    }
    let identity = identity_q.unwrap_or(1.0);
    match gzip_q {
        Some(gzip) if gzip > 0.0 && gzip >= identity => Encoding::Gzip,
        _ => Encoding::Identity,
    }
}

/// Whether one response body is eligible for gzip by its response headers and
/// known length.
///
/// `content_length` is `None` for a chunked stream (eligible when it passes
/// the other filters). The `content-range`, `content-type`, and
/// `content-length` lookups are case-insensitive header-name lookups supplied
/// by the caller.
#[must_use]
pub fn is_compressible(
    config: &GzipConfig,
    content_range: Option<&str>,
    content_type: Option<&str>,
    content_length: Option<usize>,
) -> bool {
    if config.level == 0 {
        return false;
    }
    if content_range.is_some() {
        return false;
    }
    if let Some(value) = content_type {
        let lowered = value.to_ascii_lowercase();
        if lowered.starts_with("text/event-stream") {
            return false;
        }
        let multipart = lowered.starts_with("multipart/form-data")
            && lowered["multipart/form-data".len()..]
                .chars()
                .next()
                .is_none_or(|next| next == ';' || next == ' ');
        if multipart {
            return true;
        }
    }
    content_length.is_none_or(|length| length >= config.threshold_bytes)
}

/// Compresses one body at the configured level.
///
/// # Errors
///
/// A deflate failure surfaces the flate2 diagnostic.
pub fn compress(config: &GzipConfig, body: &[u8]) -> Result<Vec<u8>, String> {
    let mut encoder = GzEncoder::new(Vec::new(), Compression::new(config.level));
    encoder
        .write_all(body)
        .map_err(|error| format!("gzip write: {error}"))?;
    encoder
        .finish()
        .map_err(|error| format!("gzip finish: {error}"))
}

#[cfg(test)]
mod tests {
    use super::{Encoding, GzipConfig, compress, is_compressible, negotiate_encoding};
    use flate2::read::GzDecoder;
    use std::io::Read as _;

    fn config() -> GzipConfig {
        GzipConfig {
            level: 1,
            threshold_bytes: 16,
        }
    }

    #[test]
    fn negotiates_gzip_identity_by_quality() {
        assert_eq!(negotiate_encoding(None), Encoding::Identity);
        assert_eq!(negotiate_encoding(Some("gzip")), Encoding::Gzip);
        assert_eq!(
            negotiate_encoding(Some("br, gzip, deflate")),
            Encoding::Gzip
        );
        assert_eq!(
            negotiate_encoding(Some("gzip;q=0.5, identity;q=1")),
            Encoding::Identity
        );
        assert_eq!(negotiate_encoding(Some("identity")), Encoding::Identity);
        assert_eq!(negotiate_encoding(Some("gzip;q=0")), Encoding::Identity);
        assert_eq!(negotiate_encoding(Some("")), Encoding::Identity);
    }

    #[test]
    fn eligibility_follows_the_response_surface() {
        let cfg = config();
        assert!(is_compressible(
            &cfg,
            None,
            Some("application/json"),
            Some(80)
        ));
        assert!(!is_compressible(
            &cfg,
            None,
            Some("application/json"),
            Some(5)
        ));
        assert!(is_compressible(&cfg, None, Some("application/json"), None));
        assert!(!is_compressible(
            &cfg,
            Some("bytes 0-15/160"),
            Some("application/json"),
            Some(80)
        ));
        assert!(!is_compressible(
            &cfg,
            None,
            Some("text/event-stream"),
            None
        ));
        assert!(is_compressible(
            &cfg,
            None,
            Some("multipart/form-data; boundary=x"),
            Some(1)
        ));
        let level0 = GzipConfig {
            level: 0,
            threshold_bytes: 16,
        };
        assert!(!is_compressible(
            &level0,
            None,
            Some("application/json"),
            Some(80)
        ));
    }

    #[test]
    fn compresses_and_inflates_back() {
        let body = "compressible response ".repeat(8);
        let compressed = compress(&config(), body.as_bytes()).expect("compress");
        let mut decoder = GzDecoder::new(compressed.as_slice());
        let mut round = String::new();
        decoder.read_to_string(&mut round).expect("inflate");
        assert_eq!(round, body);
    }
}
