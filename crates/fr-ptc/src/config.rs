// Rust guideline compliant 2026-11-07
//! The deployment default table and its validation (dsh
//! `ptc-runtime-node/src/config.ts` 1:1: the `NodeConfig` loader
//! defaults at lines 31-44 and `validateConfig` at lines 50-61).
//!
//! The numeric shape is `f64` on purpose: the dsh configuration is a
//! JavaScript number table, and [`fr_timeout`] already models the
//! shared timer ceiling and clamp arithmetic in `f64`, so the byte and
//! millisecond budgets keep one arithmetic domain end to end.

/// The execution-mode vocabulary (dsh `Config.executionMode`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum ExecutionMode {
    /// One fresh process per call (the dsh default).
    PerCall,
    /// One retained REPL process per state owner (opt-in).
    PersistentInMemory,
}

impl ExecutionMode {
    /// The wire spelling (the dsh kebab-case union member).
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::PerCall => "per-call",
            Self::PersistentInMemory => "persistent-in-memory",
        }
    }
}

/// The worker invocation kind (the dsh `LaunchConfig` discriminated
/// union).
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum LaunchKind {
    /// Start a separately installed Node executable and JavaScript
    /// bootstrap.
    NodeScript,
    /// Start the private PTC worker embedded in a packaged executable.
    Embedded,
}

/// The deployment-owned worker invocation (dsh `LaunchConfig`).
///
/// `bootstrap_path` is only meaningful for [`LaunchKind::NodeScript`];
/// the embedded arm ignores it (the dsh union strips the unknown key).
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "kebab-case", deny_unknown_fields)]
pub struct LaunchConfig {
    /// The launch kind selected by this deployment.
    pub kind: LaunchKind,
    /// Executable name or path resolved by the subprocess provider.
    pub executable: String,
    /// Absolute preinstalled bootstrap for `node-script`; omission maps
    /// the package bootstrap into the execution world.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bootstrap_path: Option<String>,
}

impl Default for LaunchConfig {
    /// The local carrier default (dsh `resolveLaunch()` for a plain Node
    /// host: `node-script` with the running executable). fr's host is a
    /// Rust binary, so the analogue resolves the `node` name on PATH
    /// (decision D2).
    fn default() -> Self {
        Self {
            kind: LaunchKind::NodeScript,
            executable: "node".to_owned(),
            bootstrap_path: None,
        }
    }
}

/// The resolved configuration: every field required, mirroring the dsh
/// `ResolvedConfig = Required<Config>` after the loader defaults.
///
/// The serde surface is the fr-schema rail vocabulary (kebab-case keys,
/// closed object): the ABI v7 row config parses through the same shape.
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "kebab-case", deny_unknown_fields, default)]
pub struct PtcConfig {
    /// per-call starts fresh processes; persistent-in-memory retains a
    /// REPL per owner under the same file policy.
    pub execution_mode: ExecutionMode,
    /// Default elapsed deadline, including nested tool and approval waits.
    pub timeout_ms: f64,
    /// Maximum numeric elapsed budget accepted by resolve.
    pub max_timeout_ms: f64,
    /// Combined serialized logs, completion and diagnostic byte cap.
    pub max_output_bytes: f64,
    /// V8 old-generation heap limit in MiB; native allocations excluded.
    pub max_old_generation_size_mb: f64,
    /// Maximum control frame, outstanding argument and queued
    /// control-output bytes.
    pub max_message_bytes: f64,
    /// Maximum simultaneous host binding calls accepted from a program.
    pub max_pending_calls: f64,
    /// Managed process termination and output-drain grace in milliseconds.
    pub grace_ms: f64,
    /// The worker invocation in the subprocess execution world; omission
    /// selects the local carrier.
    pub launch: LaunchConfig,
}

impl Default for PtcConfig {
    /// The loader defaults, verbatim from dsh `NodeConfig` (config.ts
    /// lines 31-44): `per-call`, 120s, 600s, 64MiB, 512MiB, 128MiB,
    /// 128 pending calls, 3s grace, and the local launch carrier.
    fn default() -> Self {
        Self {
            execution_mode: ExecutionMode::PerCall,
            timeout_ms: 120_000.0,
            max_timeout_ms: 600_000.0,
            max_output_bytes: 67_108_864.0,
            max_old_generation_size_mb: 512.0,
            max_message_bytes: 134_217_728.0,
            max_pending_calls: 128.0,
            grace_ms: 3_000.0,
            launch: LaunchConfig::default(),
        }
    }
}

/// Why a configuration was refused (dsh `validateConfig` thrown
/// messages, verbatim — they reach the operator through the same
/// activation-failure surface as in dsh).
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum ConfigError {
    /// A numeric field was not positive and finite.
    #[error("ptc-runtime-node: {0} must be positive and finite")]
    NotPositiveFinite(&'static str),
    /// A timer field exceeded the supported delay ceiling.
    #[error("ptc-runtime-node: {0} exceeds the supported timer range")]
    TimerCeiling(&'static str),
    /// The combined-output cap failed its integer/at-least-four gate.
    #[error("ptc-runtime-node: maxOutputBytes must be an integer of at least 4")]
    OutputBytes,
    /// The frame cap failed its unsigned-32-bit gate.
    #[error("ptc-runtime-node: maxMessageBytes must fit an unsigned 32-bit frame length")]
    MessageBytes,
    /// A count or heap field failed its safe-integer gate.
    #[error("ptc-runtime-node: {0} must be an integer")]
    SafeInteger(&'static str),
    /// The launch executable was empty (dsh `resolveLaunch`).
    #[error("ptc-runtime-node: launch.executable must be non-empty")]
    LaunchExecutable,
    /// The node-script bootstrap path was not absolute (dsh
    /// `resolveLaunch`).
    #[error("ptc-runtime-node: launch.bootstrapPath must be absolute")]
    LaunchBootstrapPath,
    /// The persistent REPL mode cannot run on the embedded carrier (dsh
    /// `InMemoryExecution` constructor).
    #[error("Persistent PTC requires a node-script launch")]
    PersistentLaunch,
}

impl PtcConfig {
    /// Validates the resolved limits and paths, mirroring dsh
    /// `validateConfig` field by field (config.ts lines 50-61).
    ///
    /// # Errors
    ///
    /// Returns the first refusal in the dsh field-iteration order:
    /// positive-finite over every numeric field in declaration order,
    /// then the timer ceiling over the three delay fields, then the
    /// three integer gates.
    pub fn validate(&self) -> Result<(), ConfigError> {
        // The dsh constructor resolves the launch before validating the
        // numeric table (index.ts:56), so the launch refusals lead.
        if self.launch.executable.is_empty() {
            return Err(ConfigError::LaunchExecutable);
        }
        if self.launch.kind == LaunchKind::NodeScript
            && let Some(path) = &self.launch.bootstrap_path
            && !std::path::Path::new(path).is_absolute()
        {
            return Err(ConfigError::LaunchBootstrapPath);
        }
        if self.execution_mode == ExecutionMode::PersistentInMemory
            && self.launch.kind == LaunchKind::Embedded
        {
            return Err(ConfigError::PersistentLaunch);
        }
        for (key, value) in self.numeric_fields() {
            if !value.is_finite() || *value <= 0.0 {
                return Err(ConfigError::NotPositiveFinite(key));
            }
        }
        for (key, value) in [
            ("timeoutMs", self.timeout_ms),
            ("maxTimeoutMs", self.max_timeout_ms),
            ("graceMs", self.grace_ms),
        ] {
            if value > fr_timeout::MAX_TIMER_DELAY_MS {
                return Err(ConfigError::TimerCeiling(key));
            }
        }
        if !is_safe_integer(self.max_output_bytes) || self.max_output_bytes < 4.0 {
            return Err(ConfigError::OutputBytes);
        }
        if !is_safe_integer(self.max_message_bytes) || self.max_message_bytes > 4_294_967_295.0 {
            return Err(ConfigError::MessageBytes);
        }
        if !is_safe_integer(self.max_pending_calls) {
            return Err(ConfigError::SafeInteger("maxPendingCalls"));
        }
        if !is_safe_integer(self.max_old_generation_size_mb) {
            return Err(ConfigError::SafeInteger("maxOldGenerationSizeMb"));
        }
        Ok(())
    }

    /// The numeric fields in dsh declaration order (the positive-finite
    /// sweep of `validateConfig`).
    const fn numeric_fields(&self) -> [(&'static str, &f64); 7] {
        [
            ("timeoutMs", &self.timeout_ms),
            ("maxTimeoutMs", &self.max_timeout_ms),
            ("maxOutputBytes", &self.max_output_bytes),
            ("maxOldGenerationSizeMb", &self.max_old_generation_size_mb),
            ("maxMessageBytes", &self.max_message_bytes),
            ("maxPendingCalls", &self.max_pending_calls),
            ("graceMs", &self.grace_ms),
        ]
    }

    /// The per-call deadline default capped by the maximum, mirroring
    /// the dsh `timeout` getter (index.ts lines 76-78).
    #[must_use]
    pub const fn default_deadline_ms(&self) -> f64 {
        self.timeout_ms.min(self.max_timeout_ms)
    }

    /// Parses the ABI v7 row config bytes into the resolved table (the
    /// fr-mcp `parse_server_config` judgment: absent or JSON `null`
    /// yields the loader defaults; unknown keys and invalid values
    /// fail the activation).
    ///
    /// # Errors
    ///
    /// Returns the decode refusal or the first `validate` refusal.
    pub fn from_row_config(bytes: &[u8]) -> Result<Self, String> {
        let value: serde_json::Value = if bytes.is_empty() {
            serde_json::Value::Null
        } else {
            serde_json::from_slice(bytes).map_err(|error| format!("fr-ptc config: {error}"))?
        };
        if value.is_null() {
            let config = Self::default();
            config.validate().map_err(|error| error.to_string())?;
            return Ok(config);
        }
        let config: Self =
            serde_json::from_value(value).map_err(|error| format!("fr-ptc config: {error}"))?;
        config.validate().map_err(|error| error.to_string())?;
        Ok(config)
    }
}

/// Whether one f64 is a JavaScript safe integer (the dsh
/// `Number.isSafeInteger` check).
#[must_use]
pub fn is_safe_integer(value: f64) -> bool {
    value.is_finite() && value.fract() == 0.0 && value.abs() <= 9_007_199_254_740_991.0
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn config_defaults_match_dsh() {
        let config = PtcConfig::default();
        assert_eq!(config.execution_mode, ExecutionMode::PerCall);
        assert_eq!(config.execution_mode.as_str(), "per-call");
        assert_eq!(
            ExecutionMode::PersistentInMemory.as_str(),
            "persistent-in-memory"
        );
        assert_eq!(config.timeout_ms, 120_000.0);
        assert_eq!(config.max_timeout_ms, 600_000.0);
        assert_eq!(config.max_output_bytes, 67_108_864.0);
        assert_eq!(config.max_old_generation_size_mb, 512.0);
        assert_eq!(config.max_message_bytes, 134_217_728.0);
        assert_eq!(config.max_pending_calls, 128.0);
        assert_eq!(config.grace_ms, 3_000.0);
        assert_eq!(config.default_deadline_ms(), 120_000.0);
        config.validate().expect("default table validates");
    }

    #[test]
    fn validation_rejects_bad_values() {
        let case = |config: PtcConfig| config.validate();
        assert_eq!(
            case(PtcConfig {
                timeout_ms: f64::NAN,
                ..Default::default()
            }),
            Err(ConfigError::NotPositiveFinite("timeoutMs"))
        );
        assert_eq!(
            case(PtcConfig {
                timeout_ms: 0.0,
                ..Default::default()
            }),
            Err(ConfigError::NotPositiveFinite("timeoutMs"))
        );
        assert_eq!(
            case(PtcConfig {
                grace_ms: fr_timeout::MAX_TIMER_DELAY_MS + 1.0,
                ..Default::default()
            }),
            Err(ConfigError::TimerCeiling("graceMs"))
        );
        assert_eq!(
            case(PtcConfig {
                max_output_bytes: 3.0,
                ..Default::default()
            }),
            Err(ConfigError::OutputBytes)
        );
        assert_eq!(
            case(PtcConfig {
                max_output_bytes: 4.5,
                ..Default::default()
            }),
            Err(ConfigError::OutputBytes)
        );
        assert_eq!(
            case(PtcConfig {
                max_message_bytes: 4_294_967_296.0,
                ..Default::default()
            }),
            Err(ConfigError::MessageBytes)
        );
        assert_eq!(
            case(PtcConfig {
                max_pending_calls: 128.5,
                ..Default::default()
            }),
            Err(ConfigError::SafeInteger("maxPendingCalls"))
        );
        assert_eq!(
            case(PtcConfig {
                max_old_generation_size_mb: -1.0,
                ..Default::default()
            }),
            Err(ConfigError::NotPositiveFinite("maxOldGenerationSizeMb"))
        );
    }

    #[test]
    fn safe_integer_boundaries() {
        assert!(is_safe_integer(0.0));
        assert!(is_safe_integer(9_007_199_254_740_991.0));
        assert!(!is_safe_integer(9_007_199_254_740_992.0));
        assert!(!is_safe_integer(1.5));
        assert!(!is_safe_integer(f64::INFINITY));
    }
}

#[cfg(test)]
mod row_tests {
    use super::*;

    #[test]
    fn row_config_parses_kebab_keys_and_defaults() {
        // Absent and null configs yield the validated defaults.
        for bytes in [b"".as_slice(), b"null".as_slice()] {
            let config = PtcConfig::from_row_config(bytes).expect("the default table");
            assert_eq!(config, PtcConfig::default());
        }
        // The rail vocabulary parses with overrides.
        let config = PtcConfig::from_row_config(
            br#"{"execution-mode":"persistent-in-memory","timeout-ms":5000,"grace-ms":250}"#,
        )
        .expect("the kebab row");
        assert_eq!(config.execution_mode, ExecutionMode::PersistentInMemory);
        assert_eq!(config.timeout_ms, 5000.0);
        assert_eq!(config.grace_ms, 250.0);
        assert_eq!(
            config.max_output_bytes, 67_108_864.0,
            "unspecified keys default"
        );
        // Unknown keys refuse (the closed rail object).
        assert!(
            PtcConfig::from_row_config(br#"{"unknown-key":1}"#).is_err(),
            "unknown keys fail closed"
        );
        // Invalid values refuse through the same validate gate.
        assert!(
            PtcConfig::from_row_config(br#"{"timeout-ms":-1}"#).is_err(),
            "invalid values fail closed"
        );
    }

    #[test]
    fn launch_config_parses_and_validates() {
        // Omission selects the local carrier (node-script with the node
        // name resolved on PATH).
        let config = PtcConfig::from_row_config(b"{}").expect("defaults");
        assert_eq!(config.launch.kind, LaunchKind::NodeScript);
        assert_eq!(config.launch.executable, "node");
        assert_eq!(config.launch.bootstrap_path, None);

        // An explicit node-script bootstrap passes through verbatim.
        let config = PtcConfig::from_row_config(
            br#"{"launch":{"kind":"node-script","executable":"/opt/node","bootstrap-path":"/opt/process.js"}}"#,
        )
        .expect("explicit bootstrap");
        assert_eq!(config.launch.executable, "/opt/node");
        assert_eq!(
            config.launch.bootstrap_path.as_deref(),
            Some("/opt/process.js")
        );

        // The embedded carrier is accepted for per-call execution.
        let config = PtcConfig::from_row_config(
            br#"{"launch":{"kind":"embedded","executable":"/opt/worker"}}"#,
        )
        .expect("embedded");
        assert_eq!(config.launch.kind, LaunchKind::Embedded);

        // Refusals: empty executable, relative bootstrap, the
        // persistent-embedded combination, unknown kind and key.
        assert_eq!(
            PtcConfig::from_row_config(br#"{"launch":{"kind":"node-script","executable":""}}"#)
                .unwrap_err(),
            "ptc-runtime-node: launch.executable must be non-empty"
        );
        assert_eq!(
            PtcConfig::from_row_config(
                br#"{"launch":{"kind":"node-script","executable":"node","bootstrap-path":"relative.js"}}"#
            )
            .unwrap_err(),
            "ptc-runtime-node: launch.bootstrapPath must be absolute"
        );
        assert_eq!(
            PtcConfig::from_row_config(
                br#"{"execution-mode":"persistent-in-memory","launch":{"kind":"embedded","executable":"/opt/worker"}}"#
            )
            .unwrap_err(),
            "Persistent PTC requires a node-script launch"
        );
        for bytes in [
            br#"{"launch":{"kind":"bogus","executable":"node"}}"#.as_slice(),
            br#"{"launch":{"kind":"node-script","executable":"node","unknown":1}}"#.as_slice(),
        ] {
            assert!(PtcConfig::from_row_config(bytes).is_err(), "{bytes:?}");
        }
    }
}
