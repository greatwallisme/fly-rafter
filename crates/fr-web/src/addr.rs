// Rust guideline compliant 2026-11-23
//! Bind-address parsing and the listener's URL form (appendix v3 §3).
//!
//! The listener binds exactly one concrete interface address: a domain name or
//! a wildcard address is refused at load, because binding every interface
//! would expose remote code execution to the network. The parsed address is
//! what `bind` sees, so the dotted-quad tail of an IPv6 literal is rewritten
//! to the two hex groups holding the same bytes before parsing (`::0.0.0.1`
//! is the loopback literal `::1`), and an IPv4-mapped IPv6 literal reads as
//! its IPv4 address.

use std::fmt;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};

/// One concrete bind address, normalized (an IPv4-mapped IPv6 literal reads
/// as its IPv4 address).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BindAddress {
    /// A concrete IPv4 address.
    V4(Ipv4Addr),
    /// A concrete IPv6 address.
    V6(Ipv6Addr),
}

impl BindAddress {
    /// Whether this address is the IPv4 or IPv6 unspecified address (the
    /// wildcard bind every interface).
    #[must_use]
    pub const fn is_unspecified(self) -> bool {
        match self {
            Self::V4(address) => address.is_unspecified(),
            Self::V6(address) => address.is_unspecified(),
        }
    }

    /// Whether this address names the local loopback interface (any address
    /// in 127/8 or `::1`).
    #[must_use]
    pub const fn is_loopback(self) -> bool {
        match self {
            Self::V4(address) => address.is_loopback(),
            Self::V6(address) => address.is_loopback(),
        }
    }

    /// The canonical text of the address: dotted quad for IPv4, the
    /// compressed IPv6 value otherwise.
    #[must_use]
    pub fn canonical_text(self) -> String {
        match self {
            Self::V4(address) => address.to_string(),
            Self::V6(address) => address.to_string(),
        }
    }

    /// The socket address form for `bind`.
    #[must_use]
    pub const fn ip(self) -> IpAddr {
        match self {
            Self::V4(address) => IpAddr::V4(address),
            Self::V6(address) => IpAddr::V6(address),
        }
    }
}

/// A refused bind address, carrying the verbatim diagnostic.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BindError {
    message: String,
}

impl BindError {
    /// The verbatim diagnostic text.
    #[must_use]
    pub fn message(&self) -> &str {
        &self.message
    }
}

impl fmt::Display for BindError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.message)
    }
}

impl std::error::Error for BindError {}

/// The dotted-quad tail of the IPv6 mixed notation (`::0.0.0.1`,
/// `1:2:3:4:5:6:127.0.0.1`).
fn split_dotted_tail(host: &str) -> Option<(&str, [u8; 4])> {
    let (head, tail) = host.rsplit_once(':')?;
    let mut octets = [0_u8; 4];
    let mut parts = tail.split('.');
    for octet in &mut octets {
        let part = parts.next()?;
        if part.is_empty() || part.len() > 3 || !part.bytes().all(|byte| byte.is_ascii_digit()) {
            return None;
        }
        *octet = part.parse().ok()?;
    }
    if parts.next().is_some() {
        return None;
    }
    Some((head, octets))
}

/// Rewrites a dotted-quad tail as the two hex groups holding the same bytes.
///
/// `ipaddr.js` reads an all-zero prefix plus a quad (`::0.0.0.1`) as the
/// IPv4-mapped form, while `getaddrinfo` — and so `bind` — reads that tail as
/// the low 32 bits of the address itself, which makes `::0.0.0.1` the loopback
/// literal `::1`. Parsing the rewritten text keeps the parsed value equal to
/// the value the socket binds.
#[must_use]
pub fn with_hex_tail(host: &str) -> String {
    let Some((head, [a, b, c, d])) = split_dotted_tail(host) else {
        return host.to_owned();
    };
    let high = u16::from(a) << 8 | u16::from(b);
    let low = u16::from(c) << 8 | u16::from(d);
    format!("{head}:{high:x}:{low:x}")
}

/// Strips a trailing `%zone` (a local interface selector, never address text).
#[must_use]
pub fn strip_zone(host: &str) -> &str {
    host.split_once('%')
        .map_or(host, |(address, _zone)| address)
}

/// Parses one concrete IP literal, normalizing IPv4-mapped IPv6 to IPv4.
///
/// A trailing `%zone` comes off before parsing; the value handed to `bind`
/// keeps its zone.
#[must_use]
pub fn parse_ip_literal(host: &str) -> Option<BindAddress> {
    let bare = strip_zone(host);
    let rewritten = with_hex_tail(bare);
    if let Ok(address) = rewritten.parse::<Ipv4Addr>() {
        return Some(BindAddress::V4(address));
    }
    let address = rewritten.parse::<Ipv6Addr>().ok()?;
    Some(
        address
            .to_ipv4_mapped()
            .map_or(BindAddress::V6(address), BindAddress::V4),
    )
}

const NOT_A_LITERAL: &str = "is not a concrete IPv4 or IPv6 address literal";

const WILDCARD_REFUSAL: &str = "is an unspecified (wildcard) address, which is not supported: \
     binding every interface would expose remote code execution to the network; bind one \
     concrete IPv4 or IPv6 address of a local interface instead";

/// Validates one configured bind address (the load-time schema face).
///
/// # Errors
///
/// A domain name, a bracketed or otherwise malformed value, or a wildcard
/// address refuses with the verbatim diagnostic.
pub fn validate_bind_address(host: &str) -> Result<BindAddress, BindError> {
    let Some(parsed) = parse_ip_literal(host) else {
        return Err(BindError {
            message: format!("webserver: host {host:?} {NOT_A_LITERAL}"),
        });
    };
    if parsed.is_unspecified() {
        return Err(BindError {
            message: format!("webserver: host {host:?} {WILDCARD_REFUSAL}"),
        });
    }
    Ok(parsed)
}

/// Canonical text of the address a bind literal names.
///
/// IPv4 and IPv4-mapped literals read as dotted quad, every other literal as
/// its compressed IPv6 value. The text names the address `bind` binds, so
/// `::0.0.0.1` reads as `::1`. A `%zone` selects an interface and never
/// appears in the text.
///
/// # Errors
///
/// A value that is no concrete IP literal refuses with the verbatim
/// diagnostic.
pub fn normalize_bind_address(host: &str) -> Result<String, BindError> {
    parse_ip_literal(host)
        .map(BindAddress::canonical_text)
        .ok_or_else(|| BindError {
            message: format!("webserver: host {host:?} {NOT_A_LITERAL}"),
        })
}

/// The URL host form of a bind address.
///
/// Loopback addresses use their canonical text, so browsers treat them as
/// local, trustworthy origins: a mapped literal such as `::ffff:127.0.0.1`
/// reads as `127.0.0.1`, and `::0.0.0.1` reads as `::1`. A redundant loopback
/// zone is dropped; other addresses keep their text, and IPv6 text is
/// bracketed.
///
/// # Errors
///
/// A bind address with no URL form (a non-loopback interface zone id, which no
/// URL can express) refuses with the verbatim diagnostic.
pub fn bind_url_host(host: &str) -> Result<String, BindError> {
    let bare = strip_zone(host);
    let loopback = parse_ip_literal(bare).is_some_and(BindAddress::is_loopback);
    if !loopback && host.contains('%') {
        return Err(BindError {
            message: format!(
                "webserver: bind address {host:?} carries an interface zone id, which no URL can express"
            ),
        });
    }
    let text = if loopback {
        normalize_bind_address(bare)?
    } else {
        host.to_owned()
    };
    if text.parse::<Ipv6Addr>().is_ok() {
        Ok(format!("[{text}]"))
    } else {
        Ok(text)
    }
}

/// The origin of one bound listener: the protocol, the [`bind_url_host`] form
/// of the bind address, and the listening port.
///
/// # Errors
///
/// The same refusals as [`bind_url_host`].
pub fn listener_origin(protocol: &str, host: &str, port: u16) -> Result<String, BindError> {
    Ok(format!("{protocol}//{}:{port}", bind_url_host(host)?))
}

/// The origin of one bound listener from its scheme label (`http:` /
/// `https:`).
///
/// # Errors
///
/// The same refusals as [`bind_url_host`].
pub fn origin_for_scheme(scheme: &str, host: &str, port: u16) -> Result<String, BindError> {
    Ok(format!("{scheme}//{}:{port}", bind_url_host(host)?))
}

#[cfg(test)]
mod tests {
    use super::{
        BindAddress, bind_url_host, normalize_bind_address, origin_for_scheme, parse_ip_literal,
        validate_bind_address, with_hex_tail,
    };

    #[test]
    fn rejects_domains_and_wildcards_with_verbatim_text() {
        for host in ["example.com", "*", "[::]", "[fd00::1]", "10.1.2.3/8"] {
            let error =
                validate_bind_address(host).expect_err("a domain or malformed value refuses");
            assert!(
                error
                    .message()
                    .contains("is not a concrete IPv4 or IPv6 address literal"),
                "{host}: {error}"
            );
        }
        for host in [
            "0.0.0.0",
            "::",
            "::0",
            "0000::",
            "0:0:0:0:0:0:0:0",
            "::0.0.0.0",
            "::0.0.0.0%lo",
            "::%lo",
            "::ffff:0.0.0.0",
            "::ffff:0:0",
            "::ffff:0000:0000",
            "0:0:0:0:0:ffff:0:0",
            "0:0:0:0:0:ffff:0.0.0.0",
            "::ffff:0.0.0.0%eth0",
        ] {
            let error = validate_bind_address(host).expect_err("a wildcard address refuses");
            assert!(
                error
                    .message()
                    .contains("is an unspecified (wildcard) address"),
                "{host}: {error}"
            );
            assert!(
                error
                    .message()
                    .contains("expose remote code execution to the network"),
                "{host}: {error}"
            );
        }
        for host in [
            "127.0.0.1",
            "10.1.2.3",
            "0.1.2.3",
            "::1",
            "fd00::1",
            "fe80::1%lo",
        ] {
            assert!(
                validate_bind_address(host).is_ok(),
                "{host} is a concrete literal"
            );
        }
    }

    #[test]
    fn normalizes_mapped_and_dotted_quad_tail() {
        let rows: [(&str, &str); 8] = [
            ("::0.0.0.1", "::1"),
            ("::0.0.0.1%lo", "::1"),
            ("::127.0.0.1", "::7f00:1"),
            ("::1", "::1"),
            ("0:0:0:0:0:0:0:1", "::1"),
            ("10.1.2.3", "10.1.2.3"),
            ("::ffff:127.0.0.1", "127.0.0.1"),
            ("::ffff:7f00:1", "127.0.0.1"),
        ];
        for (host, text) in rows {
            assert_eq!(
                normalize_bind_address(host).expect("a literal normalizes"),
                text,
                "{host}"
            );
        }
        normalize_bind_address("localhost").expect_err("a domain refuses");
        assert_eq!(with_hex_tail("::0.0.0.1"), "::0:1");
        assert_eq!(with_hex_tail("::ffff:127.0.0.1"), "::ffff:7f00:1");
        assert_eq!(with_hex_tail("10.1.2.3"), "10.1.2.3");
    }

    #[test]
    fn classifies_loopback_from_the_parsed_value() {
        for host in [
            "127.0.0.1",
            "127.8.9.10",
            "::1",
            "0:0:0:0:0:0:0:1",
            "::ffff:127.0.0.1",
            "::ffff:7f00:1",
            "::1%lo",
            "::0.0.0.1",
            "::0.0.0.1%lo",
        ] {
            assert!(
                parse_ip_literal(host).is_some_and(BindAddress::is_loopback),
                "{host} is loopback"
            );
        }
        for host in [
            "10.1.2.3",
            "::ffff:10.1.2.3",
            "fd00::1",
            "fe80::1%lo",
            "::2",
            "::127.0.0.1",
            "::0.0.0.2",
        ] {
            assert!(
                !parse_ip_literal(host).is_some_and(BindAddress::is_loopback),
                "{host} is not loopback"
            );
        }
    }

    #[test]
    fn url_host_drops_redundant_zone_and_brackets_ipv6() {
        let rows: [(&str, Option<&str>); 8] = [
            ("127.0.0.1", Some("127.0.0.1")),
            ("::ffff:127.0.0.1%lo", Some("127.0.0.1")),
            ("::1", Some("[::1]")),
            ("::0.0.0.1%lo", Some("[::1]")),
            ("10.1.2.3", Some("10.1.2.3")),
            ("fd00::1", Some("[fd00::1]")),
            ("fe80::1%eth0", None),
            ("::127.0.0.1%lo", None),
        ];
        for (host, expected) in rows {
            match expected {
                Some(text) => assert_eq!(bind_url_host(host).expect("a URL host"), text, "{host}"),
                None => {
                    bind_url_host(host).expect_err("no URL form");
                }
            }
        }
    }

    #[test]
    fn origin_names_protocol_host_and_port() {
        assert_eq!(
            origin_for_scheme("http:", "127.0.0.1", 3080).expect("origin"),
            "http://127.0.0.1:3080"
        );
        assert_eq!(
            origin_for_scheme("https:", "::1", 4443).expect("origin"),
            "https://[::1]:4443"
        );
        let error = origin_for_scheme("http:", "fe80::1%eth0", 80)
            .expect_err("a zoneless interface address has no origin");
        assert!(
            error.message().contains("carries an interface zone id"),
            "{error}"
        );
    }
}
