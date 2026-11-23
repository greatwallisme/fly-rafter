// Rust guideline compliant 2026-11-23
//! The listener's activation config (appendix v3 §3/§9.2).
//!
//! The `fr-web` row carries the listener keys (`host`, `port`, `tls`,
//! `compression`, `compression-level`, `compression-threshold-bytes`) plus the
//! runtime keys (`open-browser`, `print-url`, `public-url`, `surface-context`).
//! The dylib activation receives the boot facts document, so the declared row
//! config rides under `entryConfig` (the fr-acp/fr-sdk/fr-tui precedent); a bare
//! config document (a direct patch row or a unit test) has no `app` key and is
//! read as-is.

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::addr::{BindAddress, BindError, validate_bind_address};
use crate::gzip::GzipConfig;

/// The TLS material paths (both fields required; an omitted pair serves plain
/// HTTP).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TlsPaths {
    /// The certificate chain file, leaf certificate first, PEM.
    #[serde(rename = "cert-file")]
    pub cert_file: String,
    /// The private key file for the chain's leaf certificate, unencrypted PEM.
    #[serde(rename = "key-file")]
    pub key_file: String,
}

/// The resolved listener configuration.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ListenerConfig {
    /// The bind address as configured (the value handed to `bind`, zone kept).
    pub host: String,
    /// The normalized bind address.
    pub address: BindAddress,
    /// The listen port (0 requests an OS-assigned port).
    pub port: u16,
    /// The TLS material, when the listener serves HTTPS.
    pub tls: Option<TlsPaths>,
    /// The gzip settings, when compression is enabled.
    pub gzip: Option<GzipConfig>,
}

/// The runtime keys (behavior belongs to the runtime slice; this slice only
/// parses them so they do not refuse at assembly).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RuntimeConfig {
    /// Whether to open a browser at startup.
    pub open_browser: bool,
    /// Whether to print the URL line.
    pub print_url: bool,
    /// The advertised root URL (`None` when unset).
    pub public_url: Option<String>,
    /// Whether to contribute the surface context.
    pub surface_context: bool,
}

/// A refused activation config, carrying the verbatim diagnostic.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ConfigError {
    message: String,
}

impl ConfigError {
    /// The verbatim diagnostic text.
    #[must_use]
    pub fn message(&self) -> &str {
        &self.message
    }
}

impl std::fmt::Display for ConfigError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.message)
    }
}

impl std::error::Error for ConfigError {}

impl From<BindError> for ConfigError {
    fn from(error: BindError) -> Self {
        Self {
            message: error.message().to_owned(),
        }
    }
}

/// Reads the declared row config out of one activation document: the
/// `entryConfig` section when the document is the boot-facts shape (an `app`
/// key is present), the document itself otherwise.
#[must_use]
pub fn row_section(document: &Value) -> Option<&Value> {
    if document.get("app").is_some() {
        document
            .get("entryConfig")
            .filter(|section| !section.is_null())
    } else {
        Some(document)
    }
}

fn field<'a>(section: &'a Value, key: &str) -> Option<&'a Value> {
    section.get(key).filter(|value| !value.is_null())
}

fn invalid(key: &str, detail: &str) -> ConfigError {
    ConfigError {
        message: format!("webserver: {key} {detail}"),
    }
}

/// Parses one listener config from the declared row (or the boot facts).
///
/// # Errors
///
/// A missing or non-numeric `port`, a bind address that is no concrete
/// literal or is the wildcard address, an incomplete `tls` pair, or a
/// compression setting outside its range refuses with the verbatim
/// diagnostic.
pub fn parse_listener(document: &Value) -> Result<ListenerConfig, ConfigError> {
    let section = row_section(document).unwrap_or(&Value::Null);

    let host = field(section, "host")
        .and_then(Value::as_str)
        .map(str::to_owned)
        .ok_or_else(|| invalid("host", "must be a concrete IPv4 or IPv6 address literal"))?;
    let address = validate_bind_address(&host)?;

    let port_value = field(section, "port").ok_or_else(|| invalid("port", "is required"))?;
    let port_number = port_value
        .as_u64()
        .ok_or_else(|| invalid("port", "must be a non-negative integer"))?;
    let port = u16::try_from(port_number)
        .map_err(|error| invalid("port", &format!("must be at most 65535 ({error})")))?;

    let tls = match field(section, "tls") {
        Some(value) if value.is_object() => {
            let cert = value
                .get("cert-file")
                .and_then(Value::as_str)
                .ok_or_else(|| invalid("tls.cert-file", "is required"))?;
            let key = value
                .get("key-file")
                .and_then(Value::as_str)
                .ok_or_else(|| invalid("tls.key-file", "is required"))?;
            if cert.is_empty() {
                return Err(invalid("tls.cert-file", "must not be empty"));
            }
            if key.is_empty() {
                return Err(invalid("tls.key-file", "must not be empty"));
            }
            Some(TlsPaths {
                cert_file: cert.to_owned(),
                key_file: key.to_owned(),
            })
        }
        _ => None,
    };

    let gzip = match field(section, "compression").and_then(Value::as_str) {
        Some("gzip") => {
            let level = field(section, "compression-level")
                .and_then(Value::as_u64)
                .unwrap_or_else(|| u64::from(GzipConfig::DEFAULT_LEVEL));
            let level = u32::try_from(level)
                .ok()
                .filter(|level| *level <= 9)
                .ok_or_else(|| invalid("compression-level", "must be between 0 and 9"))?;
            let threshold = field(section, "compression-threshold-bytes")
                .and_then(Value::as_u64)
                .map_or(GzipConfig::DEFAULT_THRESHOLD_BYTES, |bytes| {
                    usize::try_from(bytes).unwrap_or(usize::MAX)
                });
            Some(GzipConfig {
                level,
                threshold_bytes: threshold,
            })
        }
        Some("none") | None => None,
        Some(_) => return Err(invalid("compression", "must be \"none\" or \"gzip\"")),
    };

    Ok(ListenerConfig {
        host,
        address,
        port,
        tls,
        gzip,
    })
}

/// Parses the runtime keys from the declared row (or the boot facts). Absent
/// keys take the appendix defaults (`open-browser`/`print-url`/
/// `surface-context` true, `public-url` unset).
#[must_use]
pub fn parse_runtime(document: &Value) -> RuntimeConfig {
    let section = row_section(document).unwrap_or(&Value::Null);
    let flag = |key: &str| field(section, key).and_then(Value::as_bool).unwrap_or(true);
    RuntimeConfig {
        open_browser: flag("open-browser"),
        print_url: flag("print-url"),
        public_url: field(section, "public-url")
            .and_then(Value::as_str)
            .map(str::to_owned),
        surface_context: flag("surface-context"),
    }
}

#[cfg(test)]
mod tests {
    use super::{parse_listener, parse_runtime, row_section};
    use crate::gzip::GzipConfig;
    use serde_json::json;

    #[test]
    fn parses_a_bare_row_and_the_boot_facts_shape() {
        let bare = json!({
            "host": "127.0.0.1",
            "port": 3080,
            "compression": "gzip",
            "compression-level": 1,
            "compression-threshold-bytes": 1024,
        });
        let config = parse_listener(&bare).expect("bare row");
        assert_eq!(config.port, 3080);
        assert_eq!(
            config.gzip,
            Some(GzipConfig {
                level: 1,
                threshold_bytes: 1024
            })
        );
        assert!(config.tls.is_none());

        let facts = json!({ "app": {}, "entryConfig": bare });
        let from_facts = parse_listener(&facts).expect("facts shape");
        assert_eq!(from_facts, config);
        assert_eq!(row_section(&facts), Some(&bare));
    }

    #[test]
    fn refuses_wildcards_and_missing_ports() {
        let wildcard = json!({ "host": "0.0.0.0", "port": 3080 });
        let error = parse_listener(&wildcard).expect_err("wildcard refuses");
        assert!(
            error.message().contains("unspecified (wildcard) address"),
            "{error}"
        );

        let no_port = json!({ "host": "127.0.0.1" });
        parse_listener(&no_port).expect_err("a missing port refuses");

        let bad_port = json!({ "host": "127.0.0.1", "port": 70000 });
        parse_listener(&bad_port).expect_err("an out-of-range port refuses");
    }

    #[test]
    fn refuses_a_partial_tls_pair() {
        let partial = json!({
            "host": "127.0.0.1",
            "port": 0,
            "tls": { "cert-file": "cert.pem" },
        });
        let error = parse_listener(&partial).expect_err("partial pair refuses");
        assert!(error.message().contains("tls.key-file"), "{error}");
    }

    #[test]
    fn runtime_defaults_follow_the_appendix() {
        let runtime = parse_runtime(&json!({ "host": "127.0.0.1", "port": 3080 }));
        assert!(runtime.open_browser && runtime.print_url && runtime.surface_context);
        assert_eq!(runtime.public_url, None);

        let overridden = parse_runtime(&json!({
            "host": "127.0.0.1",
            "port": 3080,
            "open-browser": false,
            "print-url": false,
            "public-url": "https://app.example/",
        }));
        assert!(!overridden.open_browser && !overridden.print_url);
        assert_eq!(
            overridden.public_url.as_deref(),
            Some("https://app.example/")
        );
    }
}
