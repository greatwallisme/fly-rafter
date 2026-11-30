// Rust guideline compliant 2026-11-26
//! The web app's command line: the `fr --profile web` flag family and its
//! effect on the listener row (dsh `packages/bundle/web-app/src/startup.ts` +
//! `public-url.ts`, ported).
//!
//! dsh provides the parsed flags as the `webStartup` Cordis service and every
//! web row reads them through a `!!js ctx.webStartup.host ?? '127.0.0.1'`
//! expression. The fr config engine's `!!js` subset evaluates at compile time
//! and cannot read a service (it carries env literals, `??` chains, equality,
//! the platform ternary, and the profile-context boolean), so the same values
//! arrive by a different road: this module parses them at activation and
//! overlays them onto the declared row config before the listener binds. A
//! flag always beats the value written beside it — the dsh
//! `port: !!js ctx.webStartup.port ?? 3080` precedence — and both land on the
//! same parsed [`crate::config::ListenerConfig`]. The structural difference is
//! registered as PRD 19.2 entry 77.
//!
//! `--help` is an outcome here, not a thrown failure: the entry prints the web
//! flag family and asks the host to exit 0 without binding a port (dsh's
//! commander action provides no `webStartup` service on the help path, so no
//! server binds).

use serde_json::{Map, Value, json};

/// The advertised public root, parsed and normalized (dsh `parsePublicUrl`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PublicUrl {
    /// The normalized text, always ending in `/` after the path.
    normalized: String,
    /// The `http:`/`https:` scheme text including the trailing colon.
    scheme: String,
}

impl PublicUrl {
    /// The normalized URL text (the value the row config carries).
    #[must_use]
    pub fn normalized(&self) -> &str {
        &self.normalized
    }

    /// The scheme text including the trailing colon (`http:` / `https:`).
    #[must_use]
    pub fn scheme(&self) -> &str {
        &self.scheme
    }
}

/// One parse outcome: the resolved flags, or the help request.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum StartupOutcome {
    /// The invocation names these flags (every field optional).
    Values(WebStartupValues),
    /// `--help` was present: print the flag family, bind nothing.
    Help,
}

impl StartupOutcome {
    /// Whether this outcome asks for the help text instead of serving.
    #[must_use]
    pub const fn is_help(&self) -> bool {
        matches!(self, Self::Help)
    }
}

/// The `fr --profile web` values, exactly the dsh `WebStartupValues` fields.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct WebStartupValues {
    /// Whether this invocation opens the default browser after startup.
    pub open_browser: bool,
    /// `--host`, absent when the invocation did not name one.
    pub host: Option<String>,
    /// `--port`, absent when the invocation did not name one.
    pub port: Option<u16>,
    /// `--public-url`, absent when not specified.
    pub public_url: Option<PublicUrl>,
    /// `--dist`, the built frontend directory to serve (absent when the
    /// invocation did not name one; the listener then falls back to
    /// `FR_WEB_DIST`, then to a discovered `web/dist`).
    pub dist: Option<String>,
    /// Explicit `--trusted-host` authorities, in argument order.
    pub trusted_hosts: Vec<String>,
    /// Server certificate chain and unencrypted private key supplied together.
    pub tls: Option<TlsFiles>,
}

/// The TLS material pair (both files required together).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TlsFiles {
    /// The PEM certificate chain file, leaf first.
    pub cert_file: String,
    /// The unencrypted PEM private key for the leaf certificate.
    pub key_file: String,
}

/// The web flag family help text (dsh `webCommand().helpInformation()`).
pub const HELP_TEXT: &str = "\
Usage: fr --profile web [options]

Serve the Fly Rafter browser UI.

Options:
  --host <host>                  bind address: one concrete IPv4 or IPv6 literal of a local interface; wildcard addresses are rejected
  --no-open                      do not open the Web UI in the default browser
  --port <port>                  listen port; pass 0 to let the OS pick a free one
  --dist <dir>                   serve the built frontend from <dir> (the directory holding index.html); overrides FR_WEB_DIST
  --public-url <url>             advertise this HTTP(S) root in the printed, opened, runtime-context, and FR_WEB_URL forms; grants no trust
  --trusted-host <authority...>  extra authority the /api browser-trust fence accepts (host or host:port; repeatable)
  --tls-cert <file>              PEM server certificate chain; requires --tls-key
  --tls-key <file>               unencrypted PEM private key; requires --tls-cert
  -h, --help                     show this help

Examples:
  fr --profile web                          serve on the composed host and port
  fr --profile web --no-open                serve without opening a browser
  fr --profile web --port 8080              serve on another port
  fr --profile web --dist web/dist          serve the built frontend from web/dist
  fr --profile web --host 10.0.0.7          bind one local interface address
  fr --profile web --public-url https://app.example/ui/ --trusted-host app.example
                                             advertise a prefix-stripping HTTPS proxy entry and admit its authority
  fr --profile web --tls-cert ./server-chain.pem --tls-key ./server-key.pem
                                             serve HTTPS with an existing certificate and key
";

/// Parses the inner app arguments (everything the host launcher left after its
/// own flags).
///
/// # Errors
///
/// The verbatim dsh usage refusal: a wildcard `--host`, a non-numeric
/// `--port`, an unpaired TLS pair, or an unusable `--public-url`.
pub fn parse(argv: &[String]) -> Result<StartupOutcome, String> {
    let mut open_browser = true;
    let mut host: Option<String> = None;
    let mut port: Option<u16> = None;
    let mut public_url: Option<PublicUrl> = None;
    let mut dist: Option<String> = None;
    let mut trusted_hosts: Vec<String> = Vec::new();
    let mut tls_cert: Option<String> = None;
    let mut tls_key: Option<String> = None;
    let mut index = 0;
    while index < argv.len() {
        let (flag, inline) = match argv[index].split_once('=') {
            Some((name, value)) => (name, Some(value.to_owned())),
            None => (argv[index].as_str(), None),
        };
        match flag {
            "-h" | "--help" => return Ok(StartupOutcome::Help),
            "--no-open" => {
                open_browser = false;
                index += 1;
            }
            "--host" => {
                let value = take_value(inline, argv, &mut index, "--host <host>")?;
                if is_wildcard_host(&value) {
                    return Err(format!(
                        "--host {value} is an unspecified (wildcard) address, which is not supported: \
binding every interface would expose remote code execution to the network; \
bind one concrete IPv4 or IPv6 address instead"
                    ));
                }
                host = Some(value);
                index += 1;
            }
            "--port" => {
                let value = take_value(inline, argv, &mut index, "--port <port>")?;
                if value.is_empty() || !value.bytes().all(|byte| byte.is_ascii_digit()) {
                    return Err(format!("--port must be a number, got {value:?}"));
                }
                let parsed = value
                    .parse::<u16>()
                    .map_err(|error| format!("--port must be a number, got {value:?} ({error})"))?;
                port = Some(parsed);
                index += 1;
            }
            "--public-url" => {
                let value = take_value(inline, argv, &mut index, "--public-url <url>")?;
                public_url = Some(parse_public_url(&value, "--public-url")?);
                index += 1;
            }
            "--dist" => {
                let value = take_value(inline, argv, &mut index, "--dist <dir>")?;
                if value.is_empty() {
                    return Err("--dist must name a directory, got an empty value".to_owned());
                }
                dist = Some(value);
                index += 1;
            }
            "--trusted-host" => {
                // dsh `--trusted-host <authority...>`: a variadic option that
                // consumes every following non-flag token. The repeated form
                // (`--trusted-host a --trusted-host b`) is equivalent.
                let value = take_value(inline, argv, &mut index, "--trusted-host <authority...>")?;
                trusted_hosts.push(value);
                while index + 1 < argv.len() && !argv[index + 1].starts_with('-') {
                    index += 1;
                    trusted_hosts.push(argv[index].clone());
                }
                index += 1;
            }
            "--tls-cert" => {
                tls_cert = Some(take_value(inline, argv, &mut index, "--tls-cert <file>")?);
                index += 1;
            }
            "--tls-key" => {
                tls_key = Some(take_value(inline, argv, &mut index, "--tls-key <file>")?);
                index += 1;
            }
            other => {
                return Err(format!("unknown option {other:?}"));
            }
        }
    }
    let tls = match (tls_cert, tls_key) {
        (Some(cert_file), Some(key_file)) => Some(TlsFiles {
            cert_file,
            key_file,
        }),
        (None, None) => None,
        _ => return Err("--tls-cert and --tls-key must be supplied together".to_owned()),
    };
    Ok(StartupOutcome::Values(WebStartupValues {
        open_browser,
        host,
        port,
        public_url,
        dist,
        trusted_hosts,
        tls,
    }))
}

/// One option's value: the inline `=value` part, else the next argv entry.
fn take_value(
    inline: Option<String>,
    argv: &[String],
    index: &mut usize,
    flag: &str,
) -> Result<String, String> {
    if let Some(value) = inline {
        return Ok(value);
    }
    *index += 1;
    argv.get(*index)
        .cloned()
        .ok_or_else(|| format!("option {flag} argument missing"))
}

/// Whether one literal names the unspecified (wildcard) address (dsh
/// `isWildcardHost` → `parseIpLiteral` + `isWildcardAddress`).
#[must_use]
pub fn is_wildcard_host(host: &str) -> bool {
    crate::addr::parse_ip_literal(host).is_some_and(crate::addr::BindAddress::is_unspecified)
}

/// Parses and normalizes the advertised public HTTP(S) root (dsh
/// `parsePublicUrl`, verbatim refusal texts).
///
/// # Errors
///
/// The dsh hazard family: ASCII whitespace or control characters, a
/// non-absolute or non-HTTP(S) value, a query or fragment, an empty authority,
/// credentials in the authority, or a value the WHATWG parser rejects.
pub fn parse_public_url(value: &str, label: &str) -> Result<PublicUrl, String> {
    if value
        .chars()
        .any(|character| character <= '\u{20}' || character == '\u{7f}')
    {
        return Err(format!(
            "{label} must not contain ASCII whitespace or control characters"
        ));
    }
    let lower = value.to_ascii_lowercase();
    let scheme = if lower.starts_with("http://") {
        "http:"
    } else if lower.starts_with("https://") {
        "https:"
    } else {
        return Err(format!(
            "{label} must be an absolute http or https URL of the form http(s)://host[/prefix]"
        ));
    };
    if value.contains('?') || value.contains('#') {
        return Err(format!(
            "{label} must not include a query or fragment (? or #)"
        ));
    }
    // Userinfo lives in the raw authority (before the first path separator);
    // the empty-authority forms (`https://`, `https:///ui`) fail here too,
    // because the authority slice is empty.
    let rest = &value[scheme.len() + 2..];
    let authority_end = rest.find(['/', '\\']).unwrap_or(rest.len());
    let authority = &rest[..authority_end];
    if authority.is_empty() {
        return Err(format!(
            "{label} must name a host after http:// or https://"
        ));
    }
    if authority.contains('@') {
        return Err(format!(
            "{label} must not include credentials (a username or password before @, including an empty user)"
        ));
    }
    // The path portion; a trailing slash is appended when absent (dsh
    // `if (!url.pathname.endsWith('/')) url.pathname += '/'`). A backslash in
    // the authority position already failed the authority split above.
    let path = &rest[authority_end..];
    if path.contains('\\') {
        return Err(format!("{label} must be an absolute http or https URL"));
    }
    let mut normalized = format!("{scheme}//{authority}{path}");
    if !path.ends_with('/') {
        normalized.push('/');
    }
    Ok(PublicUrl {
        normalized,
        scheme: scheme.to_owned(),
    })
}

/// Overlays the parsed flags onto one declared row config document.
///
/// A flag always beats the value written beside it; unnamed flags leave the
/// declared value alone. The document is either the boot-facts shape
/// (`{app, entryConfig}`) or a bare row config. Both arms keep their own shape: the overlay lands on the
/// section the listener reads, so `row_section` still answers the same object.
#[must_use]
pub fn apply_overlay(row: &Value, values: &WebStartupValues) -> Value {
    let mut document = row.clone();
    let target = if document.get("app").is_some() {
        document.get_mut("entryConfig")
    } else {
        Some(&mut document)
    };
    let Some(Value::Object(section)) = target else {
        // A null or non-object section has nowhere to land; answer the
        // document unchanged and let `parse_listener` report the missing host.
        return document;
    };
    if let Some(host) = &values.host {
        section.insert("host".to_owned(), json!(host));
    }
    if let Some(port) = values.port {
        section.insert("port".to_owned(), json!(port));
    }
    if let Some(tls) = &values.tls {
        let mut pair = Map::new();
        pair.insert("cert-file".to_owned(), json!(tls.cert_file));
        pair.insert("key-file".to_owned(), json!(tls.key_file));
        section.insert("tls".to_owned(), Value::Object(pair));
    }
    if let Some(public_url) = &values.public_url {
        section.insert("public-url".to_owned(), json!(public_url.normalized()));
    }
    if let Some(dist) = &values.dist {
        section.insert("dist".to_owned(), json!(dist));
    }
    section.insert("open-browser".to_owned(), json!(values.open_browser));
    document
}

#[cfg(test)]
mod tests {
    use super::{
        StartupOutcome, WebStartupValues, apply_overlay, is_wildcard_host, parse, parse_public_url,
    };
    use serde_json::json;

    fn argv(items: &[&str]) -> Vec<String> {
        items.iter().map(|item| (*item).to_owned()).collect()
    }

    fn values(items: &[&str]) -> WebStartupValues {
        match parse(&argv(items)).expect("parses") {
            StartupOutcome::Values(values) => values,
            StartupOutcome::Help => panic!("help was not requested"),
        }
    }

    #[test]
    fn help_is_an_outcome_and_binds_nothing() {
        assert!(parse(&argv(&["--help"])).expect("parses").is_help());
        assert!(parse(&argv(&["-h"])).expect("parses").is_help());
        // dsh `--session-id --help` style: help wins wherever it appears.
        assert!(
            parse(&argv(&["--port", "0", "-h"]))
                .expect("parses")
                .is_help()
        );
    }

    #[test]
    fn every_flag_family_parses_to_its_value() {
        let parsed = values(&[
            "--host",
            "10.0.0.7",
            "--port",
            "8080",
            "--no-open",
            "--public-url",
            "https://app.example/ui",
            "--trusted-host",
            "app.example",
            "--tls-cert",
            "chain.pem",
            "--tls-key",
            "key.pem",
        ]);
        assert_eq!(parsed.host.as_deref(), Some("10.0.0.7"));
        assert_eq!(parsed.port, Some(8080));
        assert!(!parsed.open_browser);
        assert_eq!(
            parsed.public_url.as_ref().map(super::PublicUrl::normalized),
            Some("https://app.example/ui/")
        );
        assert_eq!(parsed.trusted_hosts, vec!["app.example".to_owned()]);
        let tls = parsed.tls.expect("tls pair");
        assert_eq!(tls.cert_file, "chain.pem");
        assert_eq!(tls.key_file, "key.pem");
    }

    #[test]
    fn the_defaults_match_the_declared_row() {
        let parsed = values(&[]);
        assert!(parsed.open_browser, "open-browser defaults true");
        assert_eq!(parsed.host, None);
        assert_eq!(parsed.port, None);
        assert!(
            parsed.trusted_hosts.is_empty(),
            "no trusted hosts by default"
        );
        assert!(parsed.tls.is_none());
    }

    #[test]
    fn inline_equals_values_parse() {
        let parsed = values(&["--port=0", "--host=127.0.0.1"]);
        assert_eq!(parsed.port, Some(0));
        assert_eq!(parsed.host.as_deref(), Some("127.0.0.1"));
    }

    #[test]
    fn a_variadic_trusted_host_consumes_following_tokens() {
        let parsed = values(&["--trusted-host", "a.example", "b.example", "--port", "0"]);
        assert_eq!(
            parsed.trusted_hosts,
            vec!["a.example".to_owned(), "b.example".to_owned()]
        );
        assert_eq!(parsed.port, Some(0));
        let repeated = values(&["--trusted-host", "a.example", "--trusted-host", "b.example"]);
        assert_eq!(
            repeated.trusted_hosts,
            vec!["a.example".to_owned(), "b.example".to_owned()]
        );
    }

    #[test]
    fn a_wildcard_host_is_refused_with_the_dsh_text() {
        for wildcard in ["0.0.0.0", "::", "::0.0.0.0"] {
            assert!(is_wildcard_host(wildcard), "{wildcard} is wildcard");
            let error = parse(&argv(&["--host", wildcard])).expect_err("wildcard refuses");
            assert!(
                error.contains("unspecified (wildcard) address"),
                "{wildcard}: {error}"
            );
            assert!(
                error.contains("binding every interface would expose remote code execution"),
                "{error}"
            );
        }
        assert!(!is_wildcard_host("127.0.0.1"));
        assert!(!is_wildcard_host("::1"));
        assert!(!is_wildcard_host("localhost"), "a name is not a literal");
    }

    #[test]
    fn a_non_numeric_port_is_refused() {
        let error = parse(&argv(&["--port", "eighty"])).expect_err("refuses");
        assert!(error.contains("--port must be a number"), "{error}");
        let negative = parse(&argv(&["--port", "-1"])).expect_err("refuses");
        assert!(negative.contains("--port must be a number"), "{negative}");
        let too_big = parse(&argv(&["--port", "70000"])).expect_err("refuses");
        assert!(too_big.contains("--port"), "{too_big}");
    }

    #[test]
    fn a_partial_tls_pair_is_refused() {
        for tail in [vec!["--tls-cert", "cert.pem"], vec!["--tls-key", "key.pem"]] {
            let error = parse(&argv(&tail)).expect_err("a single file refuses");
            assert!(
                error.contains("--tls-cert and --tls-key must be supplied together"),
                "{error}"
            );
        }
    }

    #[test]
    fn public_url_accepts_absolute_roots_and_normalizes_the_trailing_slash() {
        for (raw, expected) in [
            ("https://app.example", "https://app.example/"),
            ("https://app.example/", "https://app.example/"),
            ("https://app.example/ui", "https://app.example/ui/"),
            ("http://127.0.0.1:3080", "http://127.0.0.1:3080/"),
        ] {
            let parsed = parse_public_url(raw, "--public-url").expect("accepts");
            assert_eq!(parsed.normalized(), expected, "{raw}");
        }
        assert_eq!(
            parse_public_url("https://app.example/ui", "publicUrl")
                .expect("accepts")
                .scheme(),
            "https:"
        );
    }

    #[test]
    fn public_url_refuses_every_dsh_hazard() {
        for (raw, needle) in [
            ("https://app.example /ui", "ASCII whitespace"),
            ("https://app.example\t", "ASCII whitespace"),
            ("ftp://app.example", "absolute http or https URL"),
            ("app.example", "absolute http or https URL"),
            ("https://app.example/?q=1", "query or fragment"),
            ("https://app.example/#f", "query or fragment"),
            ("https://", "must name a host"),
            ("https:///ui", "must name a host"),
            ("https://user@app.example", "must not include credentials"),
            ("https://@app.example", "must not include credentials"),
        ] {
            let error = parse_public_url(raw, "--public-url").expect_err("refuses");
            assert!(error.contains(needle), "{raw}: {error}");
        }
    }

    #[test]
    fn the_overlay_lands_on_the_row_section_and_beats_the_declared_value() {
        let row = json!({
            "host": "127.0.0.1",
            "port": 3080,
            "open-browser": true,
        });
        let overlay = apply_overlay(
            &row,
            &values(&["--host", "10.0.0.7", "--port", "8080", "--no-open"]),
        );
        assert_eq!(overlay["host"], json!("10.0.0.7"));
        assert_eq!(overlay["port"], json!(8080));
        assert_eq!(overlay["open-browser"], json!(false));
    }

    #[test]
    fn the_overlay_keeps_the_declared_value_when_the_flag_is_absent() {
        let row = json!({ "host": "10.0.0.7", "port": 8080 });
        let overlay = apply_overlay(&row, &values(&[]));
        assert_eq!(overlay["host"], json!("10.0.0.7"));
        assert_eq!(overlay["port"], json!(8080));
    }

    #[test]
    fn the_overlay_lands_on_the_entry_config_of_the_boot_facts() {
        let facts = json!({
            "app": { "argv": [] },
            "entryConfig": { "host": "127.0.0.1", "port": 3080 },
        });
        let overlay = apply_overlay(&facts, &values(&["--port", "0"]));
        assert_eq!(overlay["entryConfig"]["port"], json!(0));
        assert_eq!(overlay["entryConfig"]["host"], json!("127.0.0.1"));
        assert_eq!(overlay["app"]["argv"], json!([]));
    }

    #[test]
    fn an_unknown_option_is_refused() {
        let error = parse(&argv(&["--bogus"])).expect_err("refuses");
        assert!(error.contains("unknown option"), "{error}");
    }

    #[test]
    fn the_dist_flag_parses_and_overlays_onto_the_row() {
        let parsed = values(&["--dist", "web/dist"]);
        assert_eq!(parsed.dist.as_deref(), Some("web/dist"));
        let overlay = apply_overlay(&json!({ "host": "127.0.0.1", "port": 3080 }), &parsed);
        assert_eq!(overlay["dist"], json!("web/dist"));
        // Inline `=value` form parses the same.
        assert_eq!(
            values(&["--dist=build/ui"]).dist.as_deref(),
            Some("build/ui")
        );
        // An absent dist leaves the declared value untouched.
        let untouched = apply_overlay(
            &json!({ "host": "127.0.0.1", "port": 3080, "dist": "/pre/built" }),
            &values(&["--port", "0"]),
        );
        assert_eq!(untouched["dist"], json!("/pre/built"));
    }

    #[test]
    fn an_empty_dist_value_is_refused() {
        let error = parse(&argv(&["--dist", ""])).expect_err("refuses");
        assert!(error.contains("--dist must name a directory"), "{error}");
        let inline = parse(&argv(&["--dist="])).expect_err("refuses");
        assert!(inline.contains("--dist must name a directory"), "{inline}");
    }
}
