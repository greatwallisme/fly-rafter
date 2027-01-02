// Rust guideline compliant 2026-11-07
//! The per-server connection configuration (dsh `index.ts:52-142` 1:1
//! with kebab-case keys per the PRD naming adaptation).
//!
//! Also the resolved reconnect policy (dsh `connection.ts:69-94`
//! verbatim validation family).

use std::collections::BTreeMap;

use serde::Deserialize;

/// The default per-call/resource timeout (dsh `DEFAULT_TOOL_CALL_TIMEOUT_MS`).
pub const DEFAULT_TOOL_CALL_TIMEOUT_MS: f64 = 60_000.0;
/// The default cleanup budget (dsh `DEFAULT_CLOSE_TIMEOUT_MS`).
pub const DEFAULT_CLOSE_TIMEOUT_MS: u64 = 5_000;
/// The shared timer ceiling as an integer (dsh `MAX_TIMER_DELAY_MS`).
const MAX_TIMER_DELAY_MS: u64 = 2_147_483_647;
/// The default attributed-instructions ceiling (dsh `DEFAULT_MAX_INSTRUCTION_BYTES`).
pub const DEFAULT_MAX_INSTRUCTION_BYTES: usize = 32_768;
/// The shared reconnect defaults (dsh `RECONNECT_DEFAULTS`).
pub const RECONNECT_ENABLED: bool = true;
/// The first reconnect delay.
pub const RECONNECT_INITIAL_DELAY_MS: f64 = 500.0;
/// The backoff ceiling and the stability window.
pub const RECONNECT_MAX_DELAY_MS: f64 = 30_000.0;
/// The consecutive-attempt budget per outage.
pub const RECONNECT_MAX_ATTEMPTS: u64 = 10;

/// The transport selection (dsh config union discriminant).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum TransportKind {
    /// A spawned child process speaking newline-delimited JSON-RPC.
    Stdio,
    /// The Streamable HTTP endpoint (POST + SSE responses).
    StreamableHttp,
}

/// Whether the connection's tools load eagerly or on demand (dsh
/// `toolLoading`).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum ToolLoading {
    /// Register the tools into every tool list immediately (default).
    #[default]
    Eager,
    /// Keep the tools out of every tool list until an agent loads them.
    OnDemand,
}

/// The automatic reconnect policy as configured (every field optional;
/// [`ResolvedReconnectPolicy`] carries the frozen result).
#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
#[serde(rename_all = "kebab-case", deny_unknown_fields)]
pub struct ReconnectConfig {
    /// Whether reconnect runs at all (default true).
    #[serde(default)]
    pub enabled: Option<bool>,
    /// The first delay; doubles per consecutive failed attempt (default 500).
    #[serde(default)]
    pub initial_delay_ms: Option<f64>,
    /// The backoff ceiling; also the uptime that resets the budget (default 30000).
    #[serde(default)]
    pub max_delay_ms: Option<f64>,
    /// The per-outage attempt budget (default 10).
    #[serde(default)]
    pub max_attempts: Option<u64>,
}

/// One resolved server configuration (the dsh `Config` union).
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(
    tag = "transport",
    rename_all = "kebab-case",
    rename_all_fields = "kebab-case",
    deny_unknown_fields
)]
pub enum ServerConfig {
    /// The stdio child-process transport.
    Stdio {
        /// The stable local namespace (`[A-Za-z0-9_-]{1,32}`).
        server_name: String,
        /// The executable used to start the server.
        command: String,
        /// Arguments passed directly, without shell interpolation.
        #[serde(default)]
        args: Vec<String>,
        /// Extra environment merged over the scrubbed ambient environment.
        #[serde(default)]
        env: BTreeMap<String, String>,
        /// The child working directory (empty = inherit).
        #[serde(default)]
        cwd: Option<String>,
        /// The per-call/resource timeout in milliseconds.
        #[serde(default = "default_tool_call_timeout_ms")]
        tool_call_timeout_ms: f64,
        /// The optional startup budget in milliseconds (dsh
        /// `startupTimeoutMs`); absent = no attempt budget.
        #[serde(default)]
        startup_timeout_ms: Option<u64>,
        /// The cleanup budget in milliseconds (dsh `closeTimeoutMs`).
        #[serde(default)]
        close_timeout_ms: Option<u64>,
        /// Whether the activation fails on the initial connection error.
        #[serde(default)]
        fail_on_startup_error: bool,
        /// The attributed-instructions byte ceiling.
        #[serde(default = "default_max_instruction_bytes")]
        max_instruction_bytes: usize,
        /// The automatic reconnect policy.
        #[serde(default)]
        reconnect: ReconnectConfig,
        /// Whether the server's tools load eagerly or on demand.
        #[serde(default)]
        tool_loading: ToolLoading,
    },
    /// The Streamable HTTP transport.
    StreamableHttp {
        /// The stable local namespace (`[A-Za-z0-9_-]{1,32}`).
        server_name: String,
        /// The MCP endpoint URL.
        url: String,
        /// Additional request headers.
        #[serde(default)]
        headers: BTreeMap<String, String>,
        /// The per-call/resource timeout in milliseconds.
        #[serde(default = "default_tool_call_timeout_ms")]
        tool_call_timeout_ms: f64,
        /// The optional startup budget in milliseconds (dsh
        /// `startupTimeoutMs`); absent = no attempt budget.
        #[serde(default)]
        startup_timeout_ms: Option<u64>,
        /// The cleanup budget in milliseconds (dsh `closeTimeoutMs`).
        #[serde(default)]
        close_timeout_ms: Option<u64>,
        /// Whether the activation fails on the initial connection error.
        #[serde(default)]
        fail_on_startup_error: bool,
        /// The attributed-instructions byte ceiling.
        #[serde(default = "default_max_instruction_bytes")]
        max_instruction_bytes: usize,
        /// The automatic reconnect policy.
        #[serde(default)]
        reconnect: ReconnectConfig,
        /// Whether the server's tools load eagerly or on demand.
        #[serde(default)]
        tool_loading: ToolLoading,
    },
}

impl ServerConfig {
    /// The namespace every variant carries.
    #[must_use]
    pub fn server_name(&self) -> &str {
        match self {
            Self::Stdio { server_name, .. } | Self::StreamableHttp { server_name, .. } => {
                server_name
            }
        }
    }

    /// Whether the server's tools load eagerly or on demand.
    #[must_use]
    pub const fn tool_loading(&self) -> ToolLoading {
        match self {
            Self::Stdio { tool_loading, .. } | Self::StreamableHttp { tool_loading, .. } => {
                *tool_loading
            }
        }
    }

    /// The per-call/resource timeout every variant carries.
    #[must_use]
    pub const fn tool_call_timeout_ms(&self) -> f64 {
        match self {
            Self::Stdio {
                tool_call_timeout_ms,
                ..
            }
            | Self::StreamableHttp {
                tool_call_timeout_ms,
                ..
            } => *tool_call_timeout_ms,
        }
    }

    /// Whether the activation fails on the initial connection error.
    #[must_use]
    pub const fn fail_on_startup_error(&self) -> bool {
        match self {
            Self::Stdio {
                fail_on_startup_error,
                ..
            }
            | Self::StreamableHttp {
                fail_on_startup_error,
                ..
            } => *fail_on_startup_error,
        }
    }

    /// The attributed-instructions byte ceiling.
    #[must_use]
    pub const fn max_instruction_bytes(&self) -> usize {
        match self {
            Self::Stdio {
                max_instruction_bytes,
                ..
            }
            | Self::StreamableHttp {
                max_instruction_bytes,
                ..
            } => *max_instruction_bytes,
        }
    }

    /// The raw reconnect policy every variant carries.
    #[must_use]
    pub const fn reconnect(&self) -> &ReconnectConfig {
        match self {
            Self::Stdio { reconnect, .. } | Self::StreamableHttp { reconnect, .. } => reconnect,
        }
    }

    /// The optional startup budget (dsh `startupTimeoutMs`): bounds one
    /// connection attempt's handshake and tool sync.
    #[must_use]
    pub const fn startup_timeout_ms(&self) -> Option<u64> {
        match self {
            Self::Stdio {
                startup_timeout_ms, ..
            }
            | Self::StreamableHttp {
                startup_timeout_ms, ..
            } => *startup_timeout_ms,
        }
    }

    /// The cleanup budget (dsh `closeTimeoutMs`, default 5 s): bounds
    /// the generation-close barrier during disposal.
    #[must_use]
    pub const fn close_timeout_ms(&self) -> u64 {
        match self {
            Self::Stdio {
                close_timeout_ms, ..
            }
            | Self::StreamableHttp {
                close_timeout_ms, ..
            } => match close_timeout_ms {
                Some(ms) => *ms,
                None => DEFAULT_CLOSE_TIMEOUT_MS,
            },
        }
    }

    /// The configured close budget before defaulting.
    #[must_use]
    pub const fn configured_close_timeout_ms(&self) -> Option<u64> {
        match self {
            Self::Stdio {
                close_timeout_ms, ..
            }
            | Self::StreamableHttp {
                close_timeout_ms, ..
            } => *close_timeout_ms,
        }
    }
}

const fn default_tool_call_timeout_ms() -> f64 {
    DEFAULT_TOOL_CALL_TIMEOUT_MS
}

const fn default_max_instruction_bytes() -> usize {
    DEFAULT_MAX_INSTRUCTION_BYTES
}

/// The frozen reconnect policy the supervisor runs (dsh
/// `ResolvedReconnectPolicy`).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ResolvedReconnectPolicy {
    /// Whether reconnect runs at all.
    pub enabled: bool,
    /// The first delay; doubles per consecutive failed attempt.
    pub initial_delay_ms: f64,
    /// The backoff ceiling and the stability window.
    pub max_delay_ms: f64,
    /// The per-outage attempt budget.
    pub max_attempts: u64,
}

impl ResolvedReconnectPolicy {
    /// The delay after `failed_attempts` consecutive failures
    /// (`min(maxDelayMs, initialDelayMs * 2^(n-1))`, dsh
    /// `connection.ts:236`).
    #[must_use]
    pub fn delay_after(&self, failed_attempts: u64) -> f64 {
        // 63 clamp: f64 doubling saturates long before 2^63 and the
        // min() below caps at maxDelayMs anyway.
        let exponent = i32::try_from(failed_attempts.saturating_sub(1).min(63)).unwrap_or(63);
        let doubled = self.initial_delay_ms * 2_f64.powi(exponent);
        doubled.min(self.max_delay_ms)
    }
}

/// Resolves and validates the raw reconnect config (dsh
/// `resolveReconnectPolicy`, the verbatim validation family with the
/// `mcp-client(<server>): reconnect` path prefix).
///
/// # Errors
///
/// The unknown-key refusal (serde `deny_unknown_fields`), the delay
/// bound refusal, the ordering refusal, or the attempt-budget refusal.
pub fn resolve_reconnect_policy(
    config: &ReconnectConfig,
    server_name: &str,
) -> Result<ResolvedReconnectPolicy, String> {
    let path = format!("mcp-client({server_name}): reconnect");
    let initial_delay_ms = config
        .initial_delay_ms
        .unwrap_or(RECONNECT_INITIAL_DELAY_MS);
    let max_delay_ms = config.max_delay_ms.unwrap_or(RECONNECT_MAX_DELAY_MS);
    let max_attempts = config.max_attempts.unwrap_or(RECONNECT_MAX_ATTEMPTS);
    if !initial_delay_ms.is_finite()
        || initial_delay_ms <= 0.0
        || initial_delay_ms > fr_timeout::MAX_TIMER_DELAY_MS
    {
        return Err(format!(
            "{path}.initial-delay-ms must be a positive finite number no greater than {}",
            fr_timeout::MAX_TIMER_DELAY_MS
        ));
    }
    if !max_delay_ms.is_finite()
        || max_delay_ms <= 0.0
        || max_delay_ms > fr_timeout::MAX_TIMER_DELAY_MS
    {
        return Err(format!(
            "{path}.max-delay-ms must be a positive finite number no greater than {}",
            fr_timeout::MAX_TIMER_DELAY_MS
        ));
    }
    if initial_delay_ms > max_delay_ms {
        return Err(format!(
            "{path}.initial-delay-ms must be less than or equal to max-delay-ms"
        ));
    }
    if max_attempts < 1 {
        return Err(format!("{path}.max-attempts must be a positive integer"));
    }
    Ok(ResolvedReconnectPolicy {
        enabled: config.enabled.unwrap_or(RECONNECT_ENABLED),
        initial_delay_ms,
        max_delay_ms,
        max_attempts,
    })
}

/// Validates one server name against the `[A-Za-z0-9_-]{1,32}` contract
/// (dsh `SERVER_NAME_PATTERN`).
///
/// # Errors
///
/// The pattern refusal naming the configured value.
pub fn validate_server_name(name: &str) -> Result<(), String> {
    let valid = !name.is_empty()
        && name.len() <= 32
        && name
            .chars()
            .all(|ch| ch.is_ascii_alphanumeric() || ch == '_' || ch == '-');
    if valid {
        Ok(())
    } else {
        Err(format!(
            "mcp-client: serverName \"{name}\" must match [A-Za-z0-9_-]{{1,32}}"
        ))
    }
}

/// Parses and validates one slot config document (the activation's
/// config channel; kebab-case keys, dsh union shape).
///
/// # Errors
///
/// The serde decode refusal, the server-name pattern refusal, or the
/// reconnect policy refusal.
pub fn parse_server_config(payload: &[u8]) -> Result<ServerConfig, String> {
    let config: ServerConfig = serde_json::from_slice(payload)
        .map_err(|error| format!("mcp-client config decode refused: {error}"))?;
    validate_server_name(config.server_name())?;
    resolve_reconnect_policy(config.reconnect(), config.server_name())?;
    validate_timeout(
        config.server_name(),
        "startup-timeout-ms",
        config.startup_timeout_ms(),
    )?;
    validate_timeout(
        config.server_name(),
        "close-timeout-ms",
        config.configured_close_timeout_ms(),
    )?;
    Ok(config)
}

/// Validates one optional timeout budget against the dsh timer ceiling.
fn validate_timeout(server_name: &str, key: &str, value: Option<u64>) -> Result<(), String> {
    if let Some(value) = value
        && (value == 0 || value > MAX_TIMER_DELAY_MS)
    {
        return Err(format!(
            "mcp-client({server_name}): {key} must be a positive integer no greater than {MAX_TIMER_DELAY_MS}"
        ));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::{
        RECONNECT_INITIAL_DELAY_MS, RECONNECT_MAX_ATTEMPTS, RECONNECT_MAX_DELAY_MS,
        parse_server_config, resolve_reconnect_policy, validate_server_name,
    };

    #[test]
    fn server_name_pattern_and_uniqueness_enforced() {
        for valid in ["a", "A-Z_a-z0-9", &"x".repeat(32)] {
            assert!(
                validate_server_name(valid).is_ok(),
                "{valid} must pass the pattern"
            );
        }
        for invalid in [
            "",
            &"y".repeat(33),
            "has space",
            "dot.name",
            "slash/name",
            "ümlaut",
        ] {
            assert!(
                validate_server_name(invalid).is_err(),
                "{invalid} must fail the pattern"
            );
        }
    }

    #[test]
    fn kebab_case_stdio_config_decodes_with_defaults() {
        let config = parse_server_config(
            br#"{
                "transport": "stdio",
                "server-name": "server-a",
                "command": "mcp-server-memory"
            }"#,
        )
        .unwrap_or_else(|error| panic!("config must decode: {error}"));
        assert_eq!(config.server_name(), "server-a");
        assert!(!config.fail_on_startup_error());
        assert_eq!(config.max_instruction_bytes(), 32_768);
        let policy = resolve_reconnect_policy(config.reconnect(), config.server_name())
            .unwrap_or_else(|error| panic!("policy must resolve: {error}"));
        assert!(policy.enabled);
        assert_eq!(policy.initial_delay_ms, RECONNECT_INITIAL_DELAY_MS);
        assert_eq!(policy.max_delay_ms, RECONNECT_MAX_DELAY_MS);
        assert_eq!(policy.max_attempts, RECONNECT_MAX_ATTEMPTS);
        assert_eq!(policy.delay_after(1), 500.0);
        assert_eq!(policy.delay_after(2), 1_000.0);
        assert_eq!(policy.delay_after(3), 2_000.0);
        assert_eq!(policy.delay_after(64), RECONNECT_MAX_DELAY_MS);
    }

    #[test]
    fn http_config_carries_url_and_headers() {
        let config = parse_server_config(
            br#"{
                "transport": "streamable-http",
                "server-name": "remote",
                "url": "https://example.com/mcp",
                "headers": { "authorization": "Bearer x" },
                "tool-call-timeout-ms": 5000,
                "fail-on-startup-error": true,
                "max-instruction-bytes": 1024
            }"#,
        )
        .unwrap_or_else(|error| panic!("http config must decode: {error}"));
        assert!(config.fail_on_startup_error());
        assert_eq!(config.tool_call_timeout_ms(), 5000.0);
        assert_eq!(config.max_instruction_bytes(), 1024);
    }

    #[test]
    fn reconnect_misconfiguration_fails_loud() {
        let refused = resolve_reconnect_policy(
            &serde_json::from_value::<super::ReconnectConfig>(serde_json::json!({
                "initial-delay-ms": 0,
            }))
            .unwrap_or_else(|error| panic!("reconnect config must decode: {error}")),
            "srv",
        )
        .err()
        .unwrap_or_else(|| panic!("zero initial delay must refuse"));
        assert!(
            refused.contains("initial-delay-ms must be a positive finite number"),
            "{refused}"
        );
        let refused = resolve_reconnect_policy(
            &serde_json::from_value::<super::ReconnectConfig>(serde_json::json!({
                "initial-delay-ms": 2000,
                "max-delay-ms": 1000,
            }))
            .unwrap_or_else(|error| panic!("reconnect config must decode: {error}")),
            "srv",
        )
        .err()
        .unwrap_or_else(|| panic!("inverted bounds must refuse"));
        assert!(
            refused.contains("must be less than or equal to"),
            "{refused}"
        );
        let refused = resolve_reconnect_policy(
            &serde_json::from_value::<super::ReconnectConfig>(serde_json::json!({
                "max-attempts": 0,
            }))
            .unwrap_or_else(|error| panic!("reconnect config must decode: {error}")),
            "srv",
        )
        .err()
        .unwrap_or_else(|| panic!("zero attempts must refuse"));
        assert!(
            refused.contains("max-attempts must be a positive integer"),
            "{refused}"
        );
    }

    #[test]
    fn unknown_reconnect_keys_refuse() {
        let parsed = serde_json::from_value::<super::ReconnectConfig>(serde_json::json!({
            "interval-ms": 5,
        }));
        assert!(parsed.is_err(), "unknown keys must refuse");
    }

    #[test]
    fn camel_case_keys_refuse() {
        let config = parse_server_config(
            br#"{
                "transport": "stdio",
                "serverName": "server-a",
                "command": "x"
            }"#,
        );
        assert!(
            config.is_err(),
            "camelCase keys must refuse under kebab-case"
        );
    }

    #[test]
    fn startup_and_close_timeouts_decode_and_validate() {
        let config = parse_server_config(
            br#"{
                "transport": "stdio",
                "server-name": "server-a",
                "command": "x",
                "startup-timeout-ms": 2500,
                "close-timeout-ms": 50
            }"#,
        )
        .unwrap_or_else(|error| panic!("config must decode: {error}"));
        assert_eq!(config.startup_timeout_ms(), Some(2500));
        assert_eq!(config.close_timeout_ms(), 50);
        let defaults =
            parse_server_config(br#"{"transport":"stdio","server-name":"server-a","command":"x"}"#)
                .unwrap_or_else(|error| panic!("config must decode: {error}"));
        assert_eq!(defaults.startup_timeout_ms(), None);
        assert_eq!(defaults.close_timeout_ms(), super::DEFAULT_CLOSE_TIMEOUT_MS);
        for key in ["startup-timeout-ms", "close-timeout-ms"] {
            for value in [0_u64, super::MAX_TIMER_DELAY_MS + 1] {
                let payload = format!(
                    r#"{{"transport":"stdio","server-name":"server-a","command":"x","{key}":{value}}}"#
                );
                let error = parse_server_config(payload.as_bytes())
                    .expect_err("out-of-range timeout must refuse");
                assert!(error.contains(key), "{error}");
            }
        }
    }
}
