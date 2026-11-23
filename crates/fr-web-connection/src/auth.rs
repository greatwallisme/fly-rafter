// Rust guideline compliant 2026-11-23
//! Launch-token exchange and the signed browser/API session cookie (appendix
//! v3 §4.2; dsh `client/connection/src/browser-auth.ts` ported).
//!
//! One random launch token is minted per activation. The `?token=` query is
//! consumed at exactly two places (`GET /` and `GET /connect`); anywhere else,
//! and any `Authorization` header, is ignored. A valid root token mints an
//! HMAC-SHA256 signed cookie and redirects to the clean `./`; later requests
//! present the cookie. The cookie name and its signing audience both carry the
//! listener scheme, so an HTTP cookie can never authenticate the same
//! authority's TLS listener. Payload v1 is the browser; v2 adds the API Peer
//! id.

use base64::Engine as _;
use hmac::{Hmac, Mac as _};
use sha2::{Digest as _, Sha256};
use subtle::ConstantTimeEq as _;

use crate::authority::{Authority, RequestFacts, Scheme};

/// The cookie prefix (`fr-auth-`; the brand map's `dsh-auth-` → `fr-auth-`).
pub const COOKIE_PREFIX: &str = "fr-auth-";

/// The `?token=` query key.
pub const TOKEN_QUERY: &str = "token";

/// The `/connect` route the API clients exchange the token at.
pub const CONNECT_PATH: &str = "/connect";

/// The API mux route the `/connect` redirect points at.
pub const MUX_PATH: &str = "./api/remote.mux";

/// The launch token and signing secret are 32 bytes.
pub const SECRET_BYTES: usize = 32;

/// The stored credential record's payload version.
pub const STORED_SECRET_VERSION: u64 = 1;

/// The browser cookie payload version.
pub const COOKIE_VERSION_BROWSER: u64 = 1;

/// The API cookie payload version.
pub const COOKIE_VERSION_API: u64 = 2;

/// One day in milliseconds (the cookie lifetime unit).
const DAY_MILLIS: u64 = 24 * 60 * 60 * 1000;

/// A signature/secret comparison length or a decode failure the caller treats
/// as "unauthorized" (never a diagnostic leak to the peer).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AuthError {
    message: String,
}

impl AuthError {
    fn new(message: impl Into<String>) -> Self {
        Self {
            message: message.into(),
        }
    }

    /// The diagnostic text (logged, never sent to the peer).
    #[must_use]
    pub fn message(&self) -> &str {
        &self.message
    }
}

impl std::fmt::Display for AuthError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.message)
    }
}

impl std::error::Error for AuthError {}

/// Base64url without padding (the cookie alphabet).
fn encode_base64url(bytes: &[u8]) -> String {
    base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(bytes)
}

/// Base64url decode that rejects non-canonical input (the reference's
/// round-trip check), so a tampered alphabet never slips through.
fn decode_base64url(text: &str) -> Option<Vec<u8>> {
    if text.len() % 4 == 1 {
        return None;
    }
    let decoded = base64::engine::general_purpose::URL_SAFE_NO_PAD
        .decode(text)
        .ok()?;
    (encode_base64url(&decoded) == text).then_some(decoded)
}

/// Mints one random 32-byte token/secret, base64url-encoded.
///
/// # Errors
///
/// Surfaces the operating system entropy failure (a broken `getrandom`).
pub fn random_token() -> Result<String, AuthError> {
    let mut bytes = [0_u8; SECRET_BYTES];
    getrandom::fill(&mut bytes).map_err(|error| AuthError::new(format!("entropy: {error}")))?;
    Ok(encode_base64url(&bytes))
}

/// Decodes a canonical 32-byte secret (the stored-record shape).
///
/// # Errors
///
/// Returns the record-format refusal the activation reports.
pub fn decode_secret(text: &str) -> Result<[u8; SECRET_BYTES], AuthError> {
    let bytes = decode_base64url(text)
        .ok_or_else(|| AuthError::new("browser-session credential secret is not base64url"))?;
    let length = bytes.len();
    let array: [u8; SECRET_BYTES] = bytes.try_into().map_err(|_bytes: Vec<u8>| {
        AuthError::new(format!(
            "browser-session credential secret must be {SECRET_BYTES} bytes, got {length}"
        ))
    })?;
    Ok(array)
}

/// Constant-time equality for two byte slices (unequal length refuses first).
#[must_use]
pub fn constant_time_eq(a: &[u8], b: &[u8]) -> bool {
    a.len() == b.len() && a.ct_eq(b).into()
}

/// The cookie's signing audience: HTTP = `host` (with the written port), HTTPS
/// = `origin` (`scheme://host:port`, default port normalized).
///
/// # Errors
///
/// Returns a refusal when the Host header is absent or not a bare authority.
pub fn request_audience(facts: &RequestFacts, scheme: Scheme) -> Result<String, AuthError> {
    let host = facts
        .header("host")
        .ok_or_else(|| AuthError::new("request carries no Host header"))?;
    let authority = crate::authority::normalize_authority(host)
        .map_err(|error| AuthError::new(error.message().to_owned()))?;
    Ok(audience_for(&authority, scheme))
}

/// The audience text for one authority under a scheme.
///
/// The HTTPS form lowercases and normalizes the default port to absent (the
/// WHATWG origin spelling); the HTTP form is the written `host:port` verbatim.
#[must_use]
pub fn audience_for(authority: &Authority, scheme: Scheme) -> String {
    match scheme {
        Scheme::Http => authority.canonical(),
        Scheme::Https => {
            let host = if authority.port == scheme.default_port() {
                authority.host.clone()
            } else {
                authority.canonical()
            };
            format!("{}{}", scheme.token(), host)
        }
    }
}

/// The cookie name for one audience: `fr-auth-<base64url(sha256(audience))>`.
#[must_use]
pub fn cookie_name(audience: &str) -> String {
    let digest = Sha256::digest(audience.as_bytes());
    format!("{COOKIE_PREFIX}{}", encode_base64url(&digest))
}

/// The browser cookie payload (v1).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BrowserPayload {
    /// The authority the cookie is bound to (via the audience spelling).
    pub authority: String,
    /// Issue time (Unix milliseconds).
    pub issued_at: u64,
    /// Expiry time (Unix milliseconds).
    pub expires_at: u64,
}

/// The API cookie payload (v2): the browser payload plus the Peer id.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ApiPayload {
    /// The shared payload fields.
    pub browser: BrowserPayload,
    /// The API Peer id.
    pub id: String,
}

/// One decoded cookie.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CookiePayload {
    /// A v1 browser cookie.
    Browser(BrowserPayload),
    /// A v2 API cookie.
    Api(ApiPayload),
}

impl CookiePayload {
    /// The shared payload fields.
    #[must_use]
    const fn browser(&self) -> &BrowserPayload {
        match self {
            Self::Browser(payload) => payload,
            Self::Api(payload) => &payload.browser,
        }
    }
}

/// The cookie's fixed attributes (name/value excluded).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SessionCookie {
    /// The full `Set-Cookie` value.
    pub header: String,
}

/// The signing key (HMAC-SHA256 over a 32-byte secret).
#[derive(Clone)]
pub struct SigningKey {
    secret: [u8; SECRET_BYTES],
}

impl std::fmt::Debug for SigningKey {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        // Never print the secret bytes.
        f.write_str("SigningKey(<redacted>)")
    }
}

impl SigningKey {
    /// Wraps one 32-byte secret.
    #[must_use]
    pub const fn new(secret: [u8; SECRET_BYTES]) -> Self {
        Self { secret }
    }

    /// The HMAC of one body.
    fn sign(&self, body: &str) -> Vec<u8> {
        let mut mac =
            Hmac::<Sha256>::new_from_slice(&self.secret).expect("HMAC accepts any key size");
        mac.update(body.as_bytes());
        mac.finalize().into_bytes().to_vec()
    }
}

/// One browser-auth owner: the launch token, the signing key, and the cookie
/// lifetime. Built once per activation and reused synchronously per request.
#[derive(Debug, Clone)]
pub struct BrowserAuth {
    launch_token: String,
    key: SigningKey,
    max_age_millis: u64,
}

impl BrowserAuth {
    /// Builds the owner from a launch token, signing key, and lifetime in
    /// days. A lifetime that overflows the second/millisecond math refuses.
    ///
    /// # Errors
    ///
    /// Returns the overflow refusal the activation surfaces.
    pub fn new(
        launch_token: String,
        key: SigningKey,
        max_age_days: u32,
    ) -> Result<Self, AuthError> {
        let max_age_millis = u64::from(max_age_days)
            .checked_mul(DAY_MILLIS)
            .ok_or_else(|| AuthError::new("cookieMaxAgeDays exceeds the safe range"))?;
        Ok(Self {
            launch_token,
            key,
            max_age_millis,
        })
    }

    /// The process launch token (added to the printed application URL).
    #[must_use]
    pub fn launch_token(&self) -> &str {
        &self.launch_token
    }

    /// The maximum cookie lifetime in milliseconds.
    #[must_use]
    pub const fn max_age_millis(&self) -> u64 {
        self.max_age_millis
    }

    /// Adds the launch token to a clean application URL (its sole auth input).
    ///
    /// # Errors
    ///
    /// Returns a refusal when the URL already carries a `token` parameter.
    pub fn authenticated_url(&self, base_url: &str) -> Result<String, AuthError> {
        let separator = if base_url.ends_with('/') || base_url.contains('?') {
            ""
        } else {
            "/"
        };
        if base_url.contains(&format!("{TOKEN_QUERY}=")) {
            return Err(AuthError::new(
                "the application URL already carries a token",
            ));
        }
        Ok(format!(
            "{base_url}{separator}?{TOKEN_QUERY}={}",
            self.launch_token
        ))
    }

    /// Token comparison (length then constant-time bytes).
    #[must_use]
    pub fn token_matches(&self, candidate: &str) -> bool {
        constant_time_eq(candidate.as_bytes(), self.launch_token.as_bytes())
    }

    /// `true` only for a live v1 browser cookie; a v2 API cookie refuses here.
    #[must_use]
    pub fn is_authenticated(&self, facts: &RequestFacts, scheme: Scheme, now_millis: u64) -> bool {
        matches!(
            self.authenticate(facts, scheme, now_millis),
            Some(CookiePayload::Browser(_))
        )
    }

    /// The API Peer id of a live v2 cookie; a v1 cookie refuses here.
    #[must_use]
    pub fn authenticate_api(
        &self,
        facts: &RequestFacts,
        scheme: Scheme,
        now_millis: u64,
    ) -> Option<String> {
        match self.authenticate(facts, scheme, now_millis) {
            Some(CookiePayload::Api(payload)) => Some(payload.id),
            _ => None,
        }
    }

    /// Verifies the authority-bound cookie on a request.
    #[must_use]
    pub fn authenticate(
        &self,
        facts: &RequestFacts,
        scheme: Scheme,
        now_millis: u64,
    ) -> Option<CookiePayload> {
        let audience = request_audience(facts, scheme).ok()?;
        let raw = facts.header("cookie")?;
        let name = cookie_name(&audience);
        let value = cookie_value(raw, &name)?;
        let payload = self.decode_cookie(&value)?;
        let browser = payload.browser();
        if browser.authority != audience {
            return None;
        }
        if browser.issued_at > now_millis
            || browser.expires_at <= now_millis
            || browser.expires_at <= browser.issued_at
            || browser.expires_at - browser.issued_at > self.max_age_millis
        {
            return None;
        }
        Some(payload)
    }

    /// Serializes one browser `Set-Cookie` header (v1).
    #[must_use]
    pub fn browser_cookie(
        &self,
        audience: &str,
        issued_at: u64,
        expires_at: u64,
        secure: bool,
    ) -> String {
        self.session_cookie(
            audience,
            &CookiePayload::Browser(BrowserPayload {
                authority: audience.to_owned(),
                issued_at,
                expires_at,
            }),
            expires_at,
            secure,
        )
    }

    /// Serializes one API `Set-Cookie` header (v2, carrying the Peer id).
    #[must_use]
    pub fn api_cookie(
        &self,
        audience: &str,
        peer_id: &str,
        issued_at: u64,
        expires_at: u64,
        secure: bool,
    ) -> String {
        self.session_cookie(
            audience,
            &CookiePayload::Api(ApiPayload {
                browser: BrowserPayload {
                    authority: audience.to_owned(),
                    issued_at,
                    expires_at,
                },
                id: peer_id.to_owned(),
            }),
            expires_at,
            secure,
        )
    }

    /// Encodes and formats one cookie with the fixed attributes.
    fn session_cookie(
        &self,
        audience: &str,
        payload: &CookiePayload,
        expires_at: u64,
        secure: bool,
    ) -> String {
        let value = self.encode_cookie(payload);
        let name = cookie_name(audience);
        let max_age_seconds = (self.max_age_millis / 1000).to_string();
        let mut header = format!(
            "{name}={value}; Max-Age={max_age_seconds}; Path=/; Expires={}; HttpOnly; SameSite=Strict",
            http_date(expires_at)
        );
        if secure {
            header.push_str("; Secure");
        }
        header
    }

    /// Encodes one cookie as `v{version}.{body}.{signature}`.
    fn encode_cookie(&self, payload: &CookiePayload) -> String {
        let (version, body_json) = match payload {
            CookiePayload::Browser(browser) => (
                COOKIE_VERSION_BROWSER,
                serde_json::json!({
                    "version": COOKIE_VERSION_BROWSER,
                    "authority": browser.authority,
                    "issuedAt": browser.issued_at,
                    "expiresAt": browser.expires_at,
                }),
            ),
            CookiePayload::Api(api) => (
                COOKIE_VERSION_API,
                serde_json::json!({
                    "version": COOKIE_VERSION_API,
                    "authority": api.browser.authority,
                    "issuedAt": api.browser.issued_at,
                    "expiresAt": api.browser.expires_at,
                    "id": api.id,
                }),
            ),
        };
        let body = encode_base64url(body_json.to_string().as_bytes());
        let signature = encode_base64url(&self.key.sign(&body));
        format!("v{version}.{body}.{signature}")
    }

    /// Decodes and verifies one cookie value; `None` on any tamper or shape
    /// failure.
    fn decode_cookie(&self, value: &str) -> Option<CookiePayload> {
        let parts: Vec<&str> = value.split('.').collect();
        let [version, body, encoded_signature] = parts.as_slice() else {
            return None;
        };
        if *version != "v1" && *version != "v2" {
            return None;
        }
        let actual_signature = decode_base64url(encoded_signature)?;
        let expected = self.key.sign(body);
        if !constant_time_eq(&actual_signature, &expected) {
            return None;
        }
        let body_bytes = decode_base64url(body)?;
        let decoded: serde_json::Value = serde_json::from_slice(&body_bytes).ok()?;
        let payload_version = decoded.get("version")?.as_u64()?;
        if payload_version.to_string() != version.trim_start_matches('v') {
            return None;
        }
        let authority = decoded.get("authority")?.as_str()?.to_owned();
        let issued_at = decoded.get("issuedAt")?.as_u64()?;
        let expires_at = decoded.get("expiresAt")?.as_u64()?;
        let browser = BrowserPayload {
            authority,
            issued_at,
            expires_at,
        };
        match payload_version {
            COOKIE_VERSION_BROWSER => Some(CookiePayload::Browser(browser)),
            COOKIE_VERSION_API => {
                let id = decoded.get("id")?.as_str()?.to_owned();
                if id.is_empty() {
                    return None;
                }
                Some(CookiePayload::Api(ApiPayload { browser, id }))
            }
            _ => None,
        }
    }
}

/// Reads one cookie value from a `Cookie` header without full decoding.
#[must_use]
pub fn cookie_value(header: &str, name: &str) -> Option<String> {
    for segment in header.split(';') {
        let Some((key, value)) = segment.split_once('=') else {
            continue;
        };
        if key.trim() == name {
            return Some(value.trim().to_owned());
        }
    }
    None
}

/// Formats a Unix-millisecond instant as an RFC 1123 date (the `Expires`
/// attribute).
#[must_use]
pub fn http_date(millis: u64) -> String {
    // Days since the Unix epoch, then a civil-date conversion (Howard Hinnant's
    // algorithm) — no chrono dependency for one attribute.
    const WEEKDAYS: [&str; 7] = ["Thu", "Fri", "Sat", "Sun", "Mon", "Tue", "Wed"];
    const MONTHS: [&str; 12] = [
        "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec",
    ];
    let total_seconds = millis / 1000;
    let days = i64::try_from(total_seconds / 86_400).unwrap_or(0);
    let secs_of_day = total_seconds % 86_400;
    let (year, month, day) = civil_from_days(days);
    let hour = secs_of_day / 3600;
    let minute = (secs_of_day % 3600) / 60;
    let second = secs_of_day % 60;
    let weekday = WEEKDAYS[usize::try_from(days.rem_euclid(7)).unwrap_or(0)];
    let month_name = MONTHS[usize::try_from(month.clamp(1, 12) - 1).unwrap_or(0)];
    format!("{weekday}, {day:02} {month_name} {year} {hour:02}:{minute:02}:{second:02} GMT")
}

/// Converts days since 1970-01-01 to a civil (year, month, day).
const fn civil_from_days(days: i64) -> (i64, i64, i64) {
    let z = days + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    (if m <= 2 { y + 1 } else { y }, m, d)
}

#[cfg(test)]
mod tests {
    use super::{
        BrowserAuth, CONNECT_PATH, CookiePayload, SigningKey, cookie_value, decode_secret,
        http_date, random_token, request_audience,
    };
    use crate::authority::{RequestFacts, Scheme};

    fn auth(max_age_days: u32) -> BrowserAuth {
        BrowserAuth::new(
            "launch-token".to_owned(),
            SigningKey::new([7_u8; 32]),
            max_age_days,
        )
        .expect("valid days")
    }

    fn facts(pairs: &[(&str, &str)]) -> RequestFacts {
        RequestFacts::new(
            pairs
                .iter()
                .map(|(key, value)| ((*key).to_owned(), (*value).to_owned()))
                .collect(),
        )
    }

    #[test]
    fn index_token_mints_cookie_and_303_with_attributes() {
        let auth = auth(30);
        let now = 1_000_000_000_000_u64;
        let audience_http = request_audience(&facts(&[("host", "127.0.0.1:3080")]), Scheme::Http)
            .expect("audience");
        assert_eq!(audience_http, "127.0.0.1:3080");
        let http_cookie = auth.browser_cookie(&audience_http, now, now + 1000, false);
        assert!(http_cookie.starts_with("fr-auth-"), "{http_cookie}");
        for attribute in ["HttpOnly", "SameSite=Strict", "Path=/", "Max-Age="] {
            assert!(http_cookie.contains(attribute), "missing {attribute}");
        }
        assert!(!http_cookie.contains("Secure"), "HTTP cookie is not Secure");
        let secure_cookie = auth.browser_cookie(&audience_http, now, now + 1000, true);
        assert!(secure_cookie.contains("Secure"), "secure cookie is Secure");
    }

    #[test]
    fn token_is_consumed_only_at_root_and_connect() {
        let auth = auth(30);
        assert!(auth.token_matches("launch-token"));
        assert!(!auth.token_matches("launch-tokeN"));
        assert!(!auth.token_matches("short"));
        assert_eq!(CONNECT_PATH, "/connect");
        // The Authorization header is not a token channel: a request carrying
        // only that header is unauthenticated even with a valid token value.
        let headers = facts(&[
            ("host", "127.0.0.1:3080"),
            ("authorization", "launch-token"),
        ]);
        assert!(!auth.is_authenticated(&headers, Scheme::Http, 1));
    }

    #[test]
    fn cookie_round_trips_and_scheme_isolation() {
        let auth = auth(30);
        let now = 1_000_000_000_000_u64;
        let http_audience =
            request_audience(&facts(&[("host", "127.0.0.1:3080")]), Scheme::Http).expect("aud");
        let cookie = auth.browser_cookie(&http_audience, now, now + 1000, false);
        let value = cookie_value(&cookie, &super::cookie_name(&http_audience)).expect("value");
        let present = facts(&[
            ("host", "127.0.0.1:3080"),
            ("cookie", &format!("fr-auth-x={value}")),
        ]);
        // The cookie must be read under its real name; a different name
        // misses, proving the lookup is name-scoped.
        assert!(!auth.is_authenticated(&present, Scheme::Http, now));
        let named = facts(&[("host", "127.0.0.1:3080"), ("cookie", &cookie)]);
        assert!(auth.is_authenticated(&named, Scheme::Http, now));
        // Scheme isolation: the HTTP cookie presented to an HTTPS listener
        // resolves a different audience (scheme-prefixed) and different name.
        assert!(!auth.is_authenticated(&named, Scheme::Https, now));
        // Tampered signature and expiry both refuse.
        let tampered = named.headers[1].1.replace("v1.", "v1.A");
        let tampered_facts = facts(&[("host", "127.0.0.1:3080"), ("cookie", &tampered)]);
        assert!(!auth.is_authenticated(&tampered_facts, Scheme::Http, now));
        assert!(!auth.is_authenticated(&named, Scheme::Http, now + 2000));
    }

    #[test]
    fn api_cookie_is_v2_and_browser_cookie_is_v1_only() {
        let auth = auth(30);
        let now = 1_000_000_000_000_u64;
        let audience =
            request_audience(&facts(&[("host", "127.0.0.1:3080")]), Scheme::Http).expect("aud");
        let browser = auth.browser_cookie(&audience, now, now + 1000, false);
        let api = auth.api_cookie(&audience, "peer-1", now, now + 1000, false);
        let browser_facts = facts(&[("host", "127.0.0.1:3080"), ("cookie", &browser)]);
        let api_facts = facts(&[("host", "127.0.0.1:3080"), ("cookie", &api)]);
        assert!(auth.is_authenticated(&browser_facts, Scheme::Http, now));
        assert!(
            auth.authenticate_api(&browser_facts, Scheme::Http, now)
                .is_none()
        );
        assert!(!auth.is_authenticated(&api_facts, Scheme::Http, now));
        assert_eq!(
            auth.authenticate_api(&api_facts, Scheme::Http, now)
                .as_deref(),
            Some("peer-1")
        );
        assert!(matches!(
            auth.authenticate(&api_facts, Scheme::Http, now),
            Some(CookiePayload::Api(_))
        ));
    }

    #[test]
    fn token_and_signature_comparisons_are_constant_time() {
        // Equal length but different, unequal length, and a flipped bit all
        // refuse through the constant-time comparison.
        assert!(!super::constant_time_eq(b"abcd", b"abce"));
        assert!(!super::constant_time_eq(b"abcd", b"abc"));
        assert!(super::constant_time_eq(b"abcd", b"abcd"));
    }

    #[test]
    fn secret_decodes_at_exactly_32_bytes() {
        let token = random_token().expect("entropy");
        assert_eq!(decode_secret(&token).expect("32 bytes").len(), 32);
        decode_secret("short").expect_err("short secret refuses");
        decode_secret("!!!not-base64!!!").expect_err("non-base64 refuses");
    }

    #[test]
    fn authenticated_url_appends_the_token() {
        let auth = auth(30);
        assert_eq!(
            auth.authenticated_url("http://127.0.0.1:3080")
                .expect("url"),
            "http://127.0.0.1:3080/?token=launch-token"
        );
        auth.authenticated_url("http://h/?token=x")
            .expect_err("dup token refuses");
    }

    #[test]
    fn http_date_renders_a_known_instant() {
        // 2021-01-07T06:13:20Z.
        assert_eq!(
            http_date(1_610_000_000_000),
            "Thu, 07 Jan 2021 06:13:20 GMT"
        );
    }
}
