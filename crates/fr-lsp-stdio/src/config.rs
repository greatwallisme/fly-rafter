// Rust guideline compliant 2026-11-14
//! The `servers` configuration (dsh `lsp-stdio` Config 1:1): one stable
//! provider id per local server, with the dsh defaults and the load-time
//! assertions (positive byte caps, timer bounds, a non-empty table).

use std::collections::BTreeMap;

use serde_json::Value;

/// Largest single framed message accepted from the server (dsh default).
pub const DEFAULT_MAX_MESSAGE_BYTES: u64 = 16_000_000;
/// Largest stderr tail retained for diagnostics (dsh default).
pub const DEFAULT_MAX_STDERR_BYTES: u64 = 1_000_000;
/// Largest source file this host will open (dsh default).
pub const DEFAULT_MAX_DOCUMENT_BYTES: u64 = 4_000_000;
/// Graceful shutdown/exit budget before escalation (dsh default).
pub const DEFAULT_SHUTDOWN_TIMEOUT_MS: u64 = 5_000;
/// Request-cancel and SIGTERM-to-SIGKILL grace (dsh default).
pub const DEFAULT_KILL_GRACE_MS: u64 = 2_000;
/// The ABI timer bound, taken from `fr-timeout`'s single source (the f64
/// constant is exactly an integer here).
#[expect(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    reason = "2^31-1 is exactly representable as u64"
)]
pub(crate) const MAX_TIMER_DELAY_MS: u64 = fr_timeout::MAX_TIMER_DELAY_MS as u64;

/// One configured local language server and its host bounds.
#[derive(Debug, Clone, PartialEq)]
#[expect(
    clippy::derive_partial_eq_without_eq,
    reason = "serde_json::Value carries no Eq implementation"
)]
pub struct ServerConfig {
    /// Executable to spawn (absolute, or resolved on PATH at load).
    pub command: String,
    /// Lowercase leading-dot extension to LSP language id.
    pub extension_to_language: BTreeMap<String, String>,
    /// Arguments passed to the executable (no shell).
    pub args: Vec<String>,
    /// Extra env vars merged over the scrubbed ambient env.
    pub env: BTreeMap<String, String>,
    /// Static `initialize` options forwarded to the server.
    pub initialization_options: Value,
    /// Static answer to every `workspace/configuration` item.
    pub configuration: Value,
    /// Largest single framed message accepted from the server (bytes).
    pub max_message_bytes: u64,
    /// Largest stderr tail retained for diagnostics (bytes).
    pub max_stderr_bytes: u64,
    /// Largest source file this host will open (bytes).
    pub max_document_bytes: u64,
    /// Graceful shutdown/exit budget before escalation (ms). Honoured in
    /// full at dispose (no ceiling clamps it); the whole dispose ladder
    /// is bounded by this share plus twice the kill grace plus a 500 ms
    /// reader-join bound.
    pub shutdown_timeout_ms: u64,
    /// Request-cancel and SIGTERM-to-SIGKILL grace (ms). Also bounds both
    /// dispose waits (see `shutdown_timeout_ms` for the ladder bound).
    pub kill_grace_ms: u64,
}

/// One configuration refusal (the dsh `lsp-stdio:` message family).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ConfigFailure {
    /// The diagnostic text (the dsh load-time message).
    pub message: String,
}

impl ConfigFailure {
    const fn new(message: String) -> Self {
        Self { message }
    }
}

fn string(value: Option<&Value>) -> Option<&str> {
    value.and_then(Value::as_str)
}

/// The upper bound on `max-message-bytes`: a larger frame never arrives from
/// any real server, and an unbounded value would let one header make the
/// reader buffer arbitrary memory.
pub const MAX_MESSAGE_BYTES_CEILING: u64 = 256 * 1024 * 1024;

/// A positive integer field with a default and an inclusive upper bound.
fn bounded_positive(
    server: &str,
    name: &str,
    value: Option<&Value>,
    default: u64,
    ceiling: u64,
) -> Result<u64, ConfigFailure> {
    let parsed = positive(server, name, value, default)?;
    if parsed > ceiling {
        return Err(ConfigFailure::new(format!(
            "lsp-stdio: servers.{server}.{name} must not exceed {ceiling}"
        )));
    }
    Ok(parsed)
}

/// A positive integer field with a default (dsh `assertPositiveInteger`).
fn positive(
    server: &str,
    name: &str,
    value: Option<&Value>,
    default: u64,
) -> Result<u64, ConfigFailure> {
    let Some(raw) = value else {
        return Ok(default);
    };
    let invalid = || {
        ConfigFailure::new(format!(
            "lsp-stdio: servers.{server}.{name} must be a positive integer"
        ))
    };
    let Value::Number(number) = raw else {
        return Err(invalid());
    };
    if let Some(value) = number.as_u64() {
        return if value >= 1 {
            Ok(value)
        } else {
            Err(invalid())
        };
    }
    let Some(float) = number.as_f64() else {
        return Err(invalid());
    };
    if float.is_finite() && float.fract() == 0.0 && float >= 1.0 {
        // The integral float prints without a fraction; a value beyond the
        // integer range fails this parse.
        return float
            .to_string()
            .parse::<u64>()
            .map_or_else(|_| Err(invalid()), Ok);
    }
    Err(invalid())
}

/// A timer field with a default (dsh `assertTimer`: at most the timer cap).
fn timer(
    server: &str,
    name: &str,
    value: Option<&Value>,
    default: u64,
) -> Result<u64, ConfigFailure> {
    let raw = positive(server, name, value, default)?;
    if raw > MAX_TIMER_DELAY_MS {
        return Err(ConfigFailure::new(format!(
            "lsp-stdio: servers.{server}.{name} must be a positive integer no greater than {MAX_TIMER_DELAY_MS}"
        )));
    }
    Ok(raw)
}

/// Parses the resolved plugin configuration: a required non-empty
/// `servers` table (an empty table fails at load, the dsh throw).
///
/// # Errors
///
/// [`ConfigFailure`] for the empty table, a missing or malformed entry, or
/// a bound violation.
pub fn parse_config(value: &Value) -> Result<BTreeMap<String, ServerConfig>, ConfigFailure> {
    let Some(servers) = value.get("servers").and_then(Value::as_object) else {
        return Err(ConfigFailure::new(
            "lsp-stdio: servers must contain at least one server".to_owned(),
        ));
    };
    if servers.is_empty() {
        return Err(ConfigFailure::new(
            "lsp-stdio: servers must contain at least one server".to_owned(),
        ));
    }
    let mut parsed = BTreeMap::new();
    for (id, entry) in servers {
        parsed.insert(id.clone(), parse_server(id, entry)?);
    }
    Ok(parsed)
}

/// Parses one `servers.<id>` entry, applying the dsh defaults and bounds.
/// The `args`/`env` pair, parsed strictly: a non-string element refuses
/// instead of vanishing (a dropped argument silently changes the server's
/// behavior, and a dropped env value silently drops its effect).
fn parse_args_and_env(
    id: &str,
    entry: &serde_json::Map<String, Value>,
) -> Result<(Vec<String>, BTreeMap<String, String>), ConfigFailure> {
    // Non-string elements refuse instead of vanishing: a dropped argument
    // silently changes the server's behavior, and a dropped env value
    // silently drops its effect (the `positive()` strictness).
    let args = match entry.get("args") {
        None | Some(Value::Null) => Vec::new(),
        Some(Value::Array(items)) => items
            .iter()
            .enumerate()
            .map(|(index, item)| {
                item.as_str().map(str::to_owned).ok_or_else(|| {
                    ConfigFailure::new(format!(
                        "lsp-stdio: servers.{id}.args.{index} must be a string"
                    ))
                })
            })
            .collect::<Result<Vec<String>, ConfigFailure>>()?,
        Some(_) => {
            return Err(ConfigFailure::new(format!(
                "lsp-stdio: servers.{id}.args must be an array"
            )));
        }
    };
    let env = match entry.get("env") {
        None | Some(Value::Null) => BTreeMap::new(),
        Some(Value::Object(pairs)) => pairs
            .iter()
            .map(|(key, value)| {
                value
                    .as_str()
                    .map(|value| (key.clone(), value.to_owned()))
                    .ok_or_else(|| {
                        ConfigFailure::new(format!(
                            "lsp-stdio: servers.{id}.env.{key} must be a string"
                        ))
                    })
            })
            .collect::<Result<BTreeMap<String, String>, ConfigFailure>>()?,
        Some(_) => {
            return Err(ConfigFailure::new(format!(
                "lsp-stdio: servers.{id}.env must be an object"
            )));
        }
    };
    Ok((args, env))
}

fn parse_server(id: &str, entry: &Value) -> Result<ServerConfig, ConfigFailure> {
    if id.trim().is_empty() {
        return Err(ConfigFailure::new(
            "lsp-stdio: server ids must be non-empty strings".to_owned(),
        ));
    }
    let Some(entry) = entry.as_object() else {
        return Err(ConfigFailure::new(format!(
            "lsp-stdio: servers.{id} must be an object"
        )));
    };
    let command = string(entry.get("command"))
        .filter(|command| !command.is_empty())
        .ok_or_else(|| {
            ConfigFailure::new(format!("lsp-stdio: servers.{id}.command is required"))
        })?;
    let extension_to_language = entry
        .get("extension-to-language")
        .and_then(Value::as_object)
        .ok_or_else(|| {
            ConfigFailure::new(format!(
                "lsp-stdio: servers.{id}.extension-to-language is required"
            ))
        })?;
    let mut extensions = BTreeMap::new();
    for (extension, language) in extension_to_language {
        let Some(language) = language.as_str() else {
            return Err(ConfigFailure::new(format!(
                "lsp-stdio: servers.{id}.extension-to-language.{extension} must be a string"
            )));
        };
        extensions.insert(extension.clone(), language.to_owned());
    }
    let (args, env) = parse_args_and_env(id, entry)?;
    Ok(ServerConfig {
        command: command.to_owned(),
        extension_to_language: extensions,
        args,
        env,
        initialization_options: entry
            .get("initialization-options")
            .cloned()
            .unwrap_or(Value::Null),
        configuration: entry.get("configuration").cloned().unwrap_or(Value::Null),
        max_message_bytes: bounded_positive(
            id,
            "max-message-bytes",
            entry.get("max-message-bytes"),
            DEFAULT_MAX_MESSAGE_BYTES,
            MAX_MESSAGE_BYTES_CEILING,
        )?,
        max_stderr_bytes: positive(
            id,
            "max-stderr-bytes",
            entry.get("max-stderr-bytes"),
            DEFAULT_MAX_STDERR_BYTES,
        )?,
        max_document_bytes: positive(
            id,
            "max-document-bytes",
            entry.get("max-document-bytes"),
            DEFAULT_MAX_DOCUMENT_BYTES,
        )?,
        shutdown_timeout_ms: timer(
            id,
            "shutdown-timeout-ms",
            entry.get("shutdown-timeout-ms"),
            DEFAULT_SHUTDOWN_TIMEOUT_MS,
        )?,
        kill_grace_ms: timer(
            id,
            "kill-grace-ms",
            entry.get("kill-grace-ms"),
            DEFAULT_KILL_GRACE_MS,
        )?,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    /// The dsh config refusals: the empty table, the missing required
    /// keys, the timer bound, and the non-positive byte cap.
    #[test]
    fn lsp_stdio_config_refusals() {
        let cases = [
            json!({"servers": {}}),
            json!({"servers": {"": {"command": "x", "extension-to-language": {".ts": "ts"}}}}),
            json!({"servers": {"ts": {"extension-to-language": {".ts": "ts"}}}}),
            json!({"servers": {"ts": {"command": "x"}}}),
            json!({"servers": {"ts": {"command": "x", "extension-to-language": {".ts": "ts"}, "shutdown-timeout-ms": 3_000_000_000_u64}}}),
            json!({"servers": {"ts": {"command": "x", "extension-to-language": {".ts": "ts"}, "max-stderr-bytes": 0}}}),
        ];
        for case in cases {
            assert!(parse_config(&case).is_err(), "refused: {case}");
        }
        assert_eq!(
            parse_config(&json!({"servers": {}}))
                .expect_err("empty table")
                .message,
            "lsp-stdio: servers must contain at least one server"
        );
    }

    /// A non-string arg/env element refuses instead of vanishing, and the
    /// message-byte bound has a ceiling (session.md items 30, 34).
    #[test]
    fn lsp_stdio_config_refuses_non_string_entries_and_oversized_limits() {
        let base = |extra: Value| {
            let mut entry = json!({
                "command": "x",
                "extension-to-language": {".ts": "ts"},
            });
            if let (Value::Object(map), Value::Object(extra)) = (&mut entry, extra) {
                map.extend(extra);
            }
            json!({ "servers": { "ts": entry } })
        };
        let args_error = parse_config(&base(json!({ "args": ["--stdio", 7] })))
            .expect_err("a non-string arg refuses");
        assert!(
            args_error.message.contains("args.1"),
            "{}",
            args_error.message
        );
        let env_error = parse_config(&base(json!({ "env": { "TOKEN": 42 } })))
            .expect_err("a non-string env value refuses");
        assert!(
            env_error.message.contains("env.TOKEN"),
            "{}",
            env_error.message
        );
        let oversized = parse_config(&base(json!({
            "max-message-bytes": MAX_MESSAGE_BYTES_CEILING + 1,
        })))
        .expect_err("a frame limit above the ceiling refuses");
        assert!(
            oversized.message.contains("must not exceed"),
            "{}",
            oversized.message
        );
        // The ceiling itself is accepted.
        let accepted = parse_config(&base(
            json!({ "max-message-bytes": MAX_MESSAGE_BYTES_CEILING }),
        ));
        assert!(accepted.is_ok(), "{accepted:?}");
    }

    /// The dsh defaults land on every omitted bound.
    #[test]
    fn lsp_stdio_config_defaults() {
        let parsed = parse_config(&json!({"servers": {"ts": {
            "command": "typescript-language-server",
            "extension-to-language": {".ts": "typescript"},
        }}}))
        .expect("valid table");
        let server = &parsed["ts"];
        assert_eq!(server.args, Vec::<String>::new());
        assert!(server.env.is_empty());
        assert_eq!(server.initialization_options, Value::Null);
        assert_eq!(server.configuration, Value::Null);
        assert_eq!(server.max_message_bytes, DEFAULT_MAX_MESSAGE_BYTES);
        assert_eq!(server.max_stderr_bytes, DEFAULT_MAX_STDERR_BYTES);
        assert_eq!(server.max_document_bytes, DEFAULT_MAX_DOCUMENT_BYTES);
        assert_eq!(server.shutdown_timeout_ms, DEFAULT_SHUTDOWN_TIMEOUT_MS);
        assert_eq!(server.kill_grace_ms, DEFAULT_KILL_GRACE_MS);
    }
}
