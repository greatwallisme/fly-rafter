// Rust guideline compliant 2026-11-23
//! Authority normalization and the Host/Origin trust fence (appendix v3 §4.1;
//! dsh `client/connection/src/api-request-trust.ts` ported).
//!
//! The fence defends the two confused-deputy paths a browser opens against a
//! local HTTP API: DNS rebinding (the Host names the attacker's domain while
//! the socket reaches this server) and cross-site requests fired from a
//! malicious page. A browser read over plain HTTP attaches neither Origin nor
//! Fetch-Metadata, so an unmarked request may still be a rebound read — Host is
//! the one header rebinding cannot forge, and every request passes the fence.
//!
//! WHATWG parity without a URL crate: [`normalize_authority`] is the minimal
//! special-scheme parse the fence needs (lowercase host, bracketed IPv6,
//! default-port stripping, and the refusals the reference gets from `new URL`
//! throwing or rewriting). A shape this module would silently rewrite is
//! refused instead, so a `trusted-hosts` typo fails the load loudly rather than
//! broadening a grant (`host.internal/path`, `user@host`, `host:080`, percent
//! encoding, `0x7f.0.0.1`, an unbracketed IPv6).

use std::fmt::Write as _;

/// One parsed authority: the host as URL text and the explicit port.
///
/// `host` keeps IPv6 brackets (`[::1]`), the WHATWG `hostname` spelling a
/// request's Host header carries, so comparison never re-parses.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Authority {
    /// The normalized host (`example.com`, `127.0.0.1`, `[::1]`).
    pub host: String,
    /// The explicit port; `None` when the authority wrote none (even a
    /// scheme-default port counts as explicit — the two-scheme probe decides).
    pub port: Option<u16>,
}

impl Authority {
    /// The canonical text (`host` or `host:port`) the fence compares.
    #[must_use]
    pub fn canonical(&self) -> String {
        self.port
            .map_or_else(|| self.host.clone(), |port| format!("{}:{port}", self.host))
    }

    /// The `host[:port]` a request's Host header names, with the scheme's
    /// default port made explicit when the authority omitted it.
    #[must_use]
    pub fn with_default_port(&self, scheme: Scheme) -> String {
        self.port
            .or_else(|| scheme.default_port())
            .map_or_else(|| self.host.clone(), |port| format!("{}:{port}", self.host))
    }
}

/// The two special schemes whose default ports the fence normalizes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Scheme {
    /// `http:` (default port 80).
    Http,
    /// `https:` (default port 443).
    Https,
}

impl Scheme {
    /// The verbatim scheme token with trailing colon (`http:`/`https:`).
    #[must_use]
    pub const fn token(self) -> &'static str {
        match self {
            Self::Http => "http:",
            Self::Https => "https:",
        }
    }

    /// The scheme's default port.
    #[must_use]
    pub const fn default_port(self) -> Option<u16> {
        match self {
            Self::Http => Some(80),
            Self::Https => Some(443),
        }
    }

    /// Parses one scheme token; `file:`, `ftp:`, `null` and every other
    /// scheme refuse (only http(s) can name this listener).
    #[must_use]
    pub fn from_token(token: &str) -> Option<Self> {
        match token {
            "http:" | "http" => Some(Self::Http),
            "https:" | "https" => Some(Self::Https),
            _ => None,
        }
    }
}

/// One refused authority parse: the verbatim diagnostic the load-time or
/// request-time face reports.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AuthorityError {
    message: String,
}

impl AuthorityError {
    fn new(message: impl Into<String>) -> Self {
        Self {
            message: message.into(),
        }
    }

    /// The diagnostic text.
    #[must_use]
    pub fn message(&self) -> &str {
        &self.message
    }
}

impl std::fmt::Display for AuthorityError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.message)
    }
}

impl std::error::Error for AuthorityError {}

/// Parses one bare authority (`host` or `host:port`) in canonical form.
///
/// The parser accepts only what a WHATWG special-scheme parse would leave
/// unchanged: no userinfo, path, query, fragment, whitespace, percent
/// encoding, zero-padded or dangling port, `0x`-prefixed IPv4, or unbracketed
/// IPv6. Anything the reference's `new URL` would rewrite is refused.
///
/// # Errors
///
/// Returns [`AuthorityError`] naming the offending shape.
pub fn normalize_authority(text: &str) -> Result<Authority, AuthorityError> {
    if text.is_empty() {
        return Err(AuthorityError::new("authority is empty"));
    }
    if text
        .chars()
        .any(|c| c.is_ascii_whitespace() || c.is_control())
    {
        return Err(AuthorityError::new(format!(
            "authority {text:?} carries whitespace or control characters"
        )));
    }
    for forbidden in ['/', '?', '#', '@', '\\'] {
        if text.contains(forbidden) {
            return Err(AuthorityError::new(format!(
                "authority {text:?} carries a {forbidden:?} (not a bare host[:port])"
            )));
        }
    }
    if text.contains('%') {
        return Err(AuthorityError::new(format!(
            "authority {text:?} carries percent-encoding (declare it canonically)"
        )));
    }
    let (host, port) = split_host_port(text)?;
    let host = normalize_host(host)?;
    if host.to_ascii_lowercase().starts_with("0x") {
        return Err(AuthorityError::new(format!(
            "authority {text:?} spells an IPv4 as a hexadecimal literal"
        )));
    }
    Ok(Authority { host, port })
}

/// Splits `host[:port]`, honoring the IPv6 bracket rule.
fn split_host_port(text: &str) -> Result<(&str, Option<u16>), AuthorityError> {
    if let Some(stripped) = text.strip_prefix('[') {
        // IPv6 literal: the closing bracket delimits the host.
        let Some(close) = stripped.find(']') else {
            return Err(AuthorityError::new(format!(
                "authority {text:?} opens an IPv6 bracket without closing it"
            )));
        };
        let host = &stripped[..close];
        if host.parse::<std::net::Ipv6Addr>().is_err() {
            return Err(AuthorityError::new(format!(
                "authority {text:?} carries an invalid IPv6 literal"
            )));
        }
        let rest = &stripped[close + 1..];
        if rest.is_empty() {
            return Ok((&text[..=close + 1], None));
        }
        let Some(port_text) = rest.strip_prefix(':') else {
            return Err(AuthorityError::new(format!(
                "authority {text:?} carries trailing text after the IPv6 bracket"
            )));
        };
        return Ok((&text[..=close + 1], Some(parse_port(text, port_text)?)));
    }
    match text.split_once(':') {
        None => Ok((text, None)),
        Some((host, port_text)) => {
            if host.contains(':') {
                return Err(AuthorityError::new(format!(
                    "authority {text:?} carries an unbracketed IPv6 literal"
                )));
            }
            Ok((host, Some(parse_port(text, port_text)?)))
        }
    }
}

/// Parses one port, refusing a dangling colon or a zero-padded value.
fn parse_port(authority: &str, port_text: &str) -> Result<u16, AuthorityError> {
    if port_text.is_empty() {
        return Err(AuthorityError::new(format!(
            "authority {authority:?} carries a dangling colon (no port)"
        )));
    }
    if !port_text.bytes().all(|b| b.is_ascii_digit()) {
        return Err(AuthorityError::new(format!(
            "authority {authority:?} carries a non-numeric port"
        )));
    }
    if port_text.len() > 1 && port_text.starts_with('0') {
        return Err(AuthorityError::new(format!(
            "authority {authority:?} carries a zero-padded port"
        )));
    }
    port_text.parse::<u16>().map_err(|error| {
        AuthorityError::new(format!(
            "authority {authority:?} carries an out-of-range port: {error}"
        ))
    })
}

/// Normalizes one host: lowercases the name, keeps IPv6 brackets, and refuses
/// a dotted-quad that is not four valid octets.
fn normalize_host(host: &str) -> Result<String, AuthorityError> {
    if host.is_empty() {
        return Err(AuthorityError::new("authority carries an empty host"));
    }
    if host.starts_with('[') {
        return Ok(host.to_ascii_lowercase());
    }
    // A four-dotted shape must be a valid IPv4; a non-IP host with four labels
    // (a.b.c.d) parses fine as a hostname, so only reject a dotted-quad that
    // LOOKS numeric but is not four <=255 octets (127.0.0.256, 1.2.3.4.5 is a
    // name however — WHATWG keeps a trailing dot).
    let looks_ipv4 = host
        .split('.')
        .all(|label| !label.is_empty() && label.bytes().all(|b| b.is_ascii_digit()));
    if looks_ipv4 {
        let octets: Vec<&str> = host.split('.').collect();
        let valid = octets.len() == 4
            && octets
                .iter()
                .all(|octet| octet.parse::<u16>().is_ok_and(|value| value <= 255));
        if !valid {
            return Err(AuthorityError::new(format!(
                "authority host {host:?} is an invalid IPv4 literal"
            )));
        }
        return Ok(host.to_ascii_lowercase());
    }
    if !host
        .chars()
        .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '.' || c == '_')
    {
        return Err(AuthorityError::new(format!(
            "authority host {host:?} carries characters a hostname cannot"
        )));
    }
    Ok(host.to_ascii_lowercase())
}

/// Whether a normalized hostname names the loopback authority: `localhost`,
/// `[::1]`, or any IPv4 in `127/8`.
#[must_use]
pub fn is_loopback_hostname(hostname: &str) -> bool {
    if hostname == "localhost" || hostname == "[::1]" {
        return true;
    }
    let octets: Vec<&str> = hostname.split('.').collect();
    octets.len() == 4
        && octets[0] == "127"
        && octets
            .iter()
            .all(|octet| octet.parse::<u16>().is_ok_and(|value| value <= 255))
}

/// Asserts one `trusted-hosts` entry is a bare, canonical authority.
///
/// Parsing it under the fence's normalizer must reproduce the entry verbatim
/// (case aside), so a typo fails the load instead of silently broadening a
/// grant.
///
/// # Errors
///
/// Returns the verbatim `client-connection: trustedHosts entry ...` refusal
/// the reference names.
pub fn assert_trusted_authority(entry: &str) -> Result<(), AuthorityError> {
    match normalize_authority(entry) {
        Ok(parsed) if parsed.canonical() == entry.to_ascii_lowercase() => Ok(()),
        _ => Err(AuthorityError::new(format!(
            "client-connection: trustedHosts entry {entry:?} is not a bare host[:port] authority"
        ))),
    }
}

/// Whether one trusted entry matches the request authority: a port-less entry
/// matches the hostname on any port; a ported entry matches the exact port.
#[must_use]
pub fn trusted_entry_matches(host: &Authority, entry: &str) -> bool {
    let Ok(entry_authority) = normalize_authority(entry) else {
        return false;
    };
    match entry_authority.port {
        None => entry_authority.host == host.host,
        Some(port) => entry_authority.host == host.host && host.port == Some(port),
    }
}

/// Whether a cleared trusted entry still names a remote (non-loopback)
/// authority — the deployment fact behind the remote-exposure warning.
#[must_use]
pub fn is_remote_authority(entry: &str) -> bool {
    match normalize_authority(entry) {
        Ok(parsed) => !is_loopback_hostname(&parsed.host),
        Err(_) => true,
    }
}

/// The request facts the fence and auth read (the subset of headers they
/// touch, case-insensitive).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct RequestFacts {
    /// Every request header in wire order (name, value).
    pub headers: Vec<(String, String)>,
}

impl RequestFacts {
    /// Convenience constructor from header pairs.
    #[must_use]
    pub const fn new(headers: Vec<(String, String)>) -> Self {
        Self { headers }
    }

    /// One header's first value by case-insensitive name.
    #[must_use]
    pub fn header(&self, name: &str) -> Option<&str> {
        self.headers
            .iter()
            .find(|(key, _)| key.eq_ignore_ascii_case(name))
            .map(|(_, value)| value.as_str())
    }
}

/// One trusted-host entry already validated at load time.
#[derive(Debug, Clone, PartialEq, Eq)]
struct TrustedEntry {
    text: String,
}

/// The fence's fixed facts: the listener's bind IP literal, the trusted
/// authorities, and the listener scheme.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TrustFence {
    trusted: Vec<TrustedEntry>,
    bind_host: Option<String>,
    scheme: Scheme,
}

impl TrustFence {
    /// Validates every trusted entry (fail-loud) and records the bind literal.
    ///
    /// # Errors
    ///
    /// Returns the first non-canonical entry's refusal.
    pub fn new(
        trusted_hosts: &[String],
        bind_host: Option<&str>,
        scheme: Scheme,
    ) -> Result<Self, AuthorityError> {
        let mut trusted = Vec::with_capacity(trusted_hosts.len());
        for entry in trusted_hosts {
            assert_trusted_authority(entry)?;
            trusted.push(TrustedEntry {
                text: entry.clone(),
            });
        }
        let bind_host = bind_host.map(normalize_bind_host).transpose()?;
        Ok(Self {
            trusted,
            bind_host,
            scheme,
        })
    }

    /// Whether this deployment accepts authorities beyond loopback.
    #[must_use]
    pub fn allows_remote_authorities(&self) -> bool {
        self.trusted
            .iter()
            .any(|entry| is_remote_authority(&entry.text))
    }

    /// The listener scheme.
    #[must_use]
    pub const fn scheme(&self) -> Scheme {
        self.scheme
    }

    /// The fence verdict: `true` admits, `false` is the `403` channel.
    #[must_use]
    pub fn is_trusted(&self, request: &RequestFacts) -> bool {
        // The Host fence (rebinding defense). No marker shortcut: a plain-HTTP
        // browser read carries neither Origin nor Fetch-Metadata and is
        // indistinguishable from curl.
        let Some(host_text) = request.header("host") else {
            return false;
        };
        let Ok(host) = normalize_authority(host_text) else {
            return false;
        };
        if !is_loopback_hostname(&host.host)
            && !self.binds(&host)
            && !self
                .trusted
                .iter()
                .any(|entry| trusted_entry_matches(&host, &entry.text))
        {
            return false;
        }
        // The cross-site fence: an explicit marker refuses regardless of Origin.
        if request
            .header("sec-fetch-site")
            .is_some_and(|value| value.eq_ignore_ascii_case("cross-site"))
        {
            return false;
        }
        // The Origin fence: when a browser attaches an Origin it must be
        // exactly this authority (parsed under the Origin's scheme, default
        // ports normalized). Absent Origin is fine; `null` and non-http(s)
        // schemes refuse.
        request
            .header("origin")
            .is_none_or(|origin| Self::origin_matches_host(origin, &host))
    }

    /// Whether the request host equals the listener's own bind literal
    /// (any port; any `%zone` is an interface selector, not address text).
    fn binds(&self, host: &Authority) -> bool {
        self.bind_host.as_deref() == Some(host.host.as_str())
    }

    /// Compares an Origin to a Host under the Origin's own scheme.
    fn origin_matches_host(origin: &str, host: &Authority) -> bool {
        let Some((scheme, rest)) = origin.split_once("://") else {
            return false;
        };
        let Some(origin_scheme) = Scheme::from_token(scheme) else {
            // Opaque (`null`) and non-http(s) schemes never name this listener.
            return false;
        };
        // The reference compares the authority only, parsing the Host under the
        // Origin's scheme; it never requires the Origin's scheme to equal the
        // listener's, so an HTTPS Origin reaching an HTTP upstream behind a
        // proxy still passes (appendix v3 §9.4 reverse-proxy deployment).
        let Some(origin_authority) = strip_path_and_normalize(rest, origin_scheme) else {
            return false;
        };
        let Ok(host_under_origin) = normalize_authority(&host.canonical()) else {
            return false;
        };
        origin_authority.with_default_port(origin_scheme)
            == host_under_origin.with_default_port(origin_scheme)
    }
}

/// Parses an Origin's authority (path stripped) under its scheme.
fn strip_path_and_normalize(rest: &str, scheme: Scheme) -> Option<Authority> {
    let end = rest.find(['/', '?', '#']).unwrap_or(rest.len());
    let mut authority = normalize_authority(&rest[..end]).ok()?;
    // Under a special scheme a written default port normalizes to absent, so
    // `http://h:80` and `http://h` compare equal.
    if authority.port == scheme.default_port() {
        authority.port = None;
    }
    Some(authority)
}

/// Normalizes the listener bind literal for comparison (zone dropped, IPv4
/// mapped normalized) into a bare host spelling.
fn normalize_bind_host(bind: &str) -> Result<String, AuthorityError> {
    let zone_at = bind.find('%');
    let address = zone_at.map_or(bind, |at| &bind[..at]);
    let text = if address.contains(':') && !address.starts_with('[') {
        format!("[{address}]")
    } else {
        address.to_owned()
    };
    let parsed = normalize_authority(&text)?;
    Ok(parsed.host)
}

/// Renders a `hostname` for a log line, wrapping IPv6 in brackets (the URL
/// text the fence compares).
#[must_use]
pub fn bracketed(host: &str) -> String {
    if host.contains(':') && !host.starts_with('[') {
        let mut out = String::with_capacity(host.len() + 2);
        let _ = write!(out, "[{host}]");
        out
    } else {
        host.to_owned()
    }
}

#[cfg(test)]
mod tests {
    use super::{
        RequestFacts, Scheme, TrustFence, assert_trusted_authority, is_loopback_hostname,
        is_remote_authority, normalize_authority, trusted_entry_matches,
    };

    fn facts(pairs: &[(&str, &str)]) -> RequestFacts {
        RequestFacts::new(
            pairs
                .iter()
                .map(|(key, value)| ((*key).to_owned(), (*value).to_owned()))
                .collect(),
        )
    }

    fn fence(trusted: &[&str], bind: Option<&str>, scheme: Scheme) -> TrustFence {
        let owned: Vec<String> = trusted.iter().map(|entry| (*entry).to_owned()).collect();
        TrustFence::new(&owned, bind, scheme).expect("the fence validates")
    }

    #[test]
    fn host_fence_accepts_loopback_bind_literal_and_trusted_only() {
        let loopback_fence = fence(&[], Some("127.0.0.1"), Scheme::Http);
        for host in ["localhost:3080", "127.0.0.2:3080", "[::1]:3080"] {
            assert!(
                loopback_fence.is_trusted(&facts(&[("host", host)])),
                "{host} is loopback"
            );
        }
        let bind_fence = fence(&[], Some("192.168.1.10"), Scheme::Http);
        assert!(
            bind_fence.is_trusted(&facts(&[("host", "192.168.1.10:9000")])),
            "the bind literal passes on any port"
        );
        assert!(
            !loopback_fence.is_trusted(&facts(&[("host", "evil.example:3080")])),
            "an unlisted remote authority refuses"
        );
        assert!(
            !loopback_fence.is_trusted(&facts(&[])),
            "a missing Host refuses"
        );
    }

    #[test]
    fn trusted_hosts_reject_non_canonical_entries_at_load() {
        let bad = [
            "harness.internal/path",
            "user@h.internal",
            " h.internal",
            "h.internal:",
            "h.internal:080",
            "0x7f.0.0.1",
            "::1",
        ];
        for entry in bad {
            let error = assert_trusted_authority(entry).expect_err(entry);
            assert!(
                error.message().contains(entry),
                "{}: {entry}",
                error.message()
            );
        }
        assert_trusted_authority("app.example").expect("a bare host is canonical");
        assert_trusted_authority("app.example:8443").expect("a ported host is canonical");
    }

    #[test]
    fn trusted_entries_match_with_or_without_a_port() {
        let any_port = normalize_authority("app.example:9000").expect("host");
        assert!(trusted_entry_matches(&any_port, "app.example"));
        assert!(!trusted_entry_matches(&any_port, "app.example:8443"));
        let exact = normalize_authority("app.example:8443").expect("host");
        assert!(trusted_entry_matches(&exact, "app.example:8443"));
        assert!(!trusted_entry_matches(&exact, "app.example:8444"));
    }

    #[test]
    fn origin_and_fetch_site_fence_is_same_authority_only() {
        let https_fence = fence(&["app.example:8443"], None, Scheme::Https);
        let ok = facts(&[
            ("host", "app.example:8443"),
            ("origin", "https://app.example:8443"),
        ]);
        assert!(https_fence.is_trusted(&ok), "same authority passes");
        // The HTTPS proxy arm: an HTTP upstream with an HTTPS Origin still
        // normalizes the default port under the Origin's scheme.
        let proxy = fence(&["app.example"], None, Scheme::Https);
        assert!(
            proxy.is_trusted(&facts(&[
                ("host", "app.example"),
                ("origin", "https://app.example:443"),
            ])),
            "a default HTTPS port normalizes"
        );
        for origin in ["https://evil.example", "null", "file://x"] {
            let request = facts(&[("host", "app.example:8443"), ("origin", origin)]);
            assert!(!https_fence.is_trusted(&request), "Origin {origin} refuses");
        }
        let cross = facts(&[
            ("host", "app.example:8443"),
            ("sec-fetch-site", "cross-site"),
        ]);
        assert!(!https_fence.is_trusted(&cross), "cross-site refuses");
        // The reverse-proxy form: an HTTP listener behind a proxy whose Origin
        // is HTTPS. The reference compares authority only (Host parsed under the
        // Origin's scheme), so the scheme difference is NOT a refusal.
        let http_listener = fence(&["app.example"], None, Scheme::Http);
        assert!(
            http_listener.is_trusted(&facts(&[
                ("host", "app.example"),
                ("origin", "https://app.example"),
            ])),
            "an HTTPS Origin reaches an HTTP upstream (reverse proxy)"
        );
        // A foreign host still refuses even with a matching scheme.
        assert!(
            !http_listener.is_trusted(&facts(&[
                ("host", "app.example"),
                ("origin", "https://evil.example"),
            ])),
            "a foreign Origin authority refuses"
        );
    }

    #[test]
    fn loopback_hostname_covers_localhost_and_127_slash_8() {
        for host in ["localhost", "[::1]", "127.0.0.1", "127.255.255.255"] {
            assert!(is_loopback_hostname(host), "{host} is loopback");
        }
        for host in ["128.0.0.1", "127.0.0.256", "127.0.0", "example.com"] {
            assert!(!is_loopback_hostname(host), "{host} is not loopback");
        }
    }

    #[test]
    fn remote_authority_classifies_the_exposure_warning() {
        assert!(is_remote_authority("app.example"));
        assert!(!is_remote_authority("localhost:3080"));
        assert!(
            fence(&["app.example"], None, Scheme::Http).allows_remote_authorities(),
            "a remote entry flips the flag"
        );
        assert!(
            !fence(&["localhost"], None, Scheme::Http).allows_remote_authorities(),
            "a loopback entry keeps it clear"
        );
    }
}
