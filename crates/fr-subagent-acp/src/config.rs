// Rust guideline compliant 2026-11-10
//! The bridge configuration (kebab-case keys, the PRD 5 naming table):
//! how to spawn and drive the external ACP agent process.

use std::collections::BTreeMap;

use serde_json::Value;

/// Default EOF grace for the child's cooperative quiesce (dsh
/// `DEFAULT_DISPOSE_EOF_GRACE_MS`).
pub const DEFAULT_DISPOSE_EOF_GRACE_MS: f64 = 6_000.0;
/// Default process-observation and termination grace (dsh
/// `DEFAULT_DISPOSE_GRACE_MS`).
pub const DEFAULT_DISPOSE_GRACE_MS: f64 = 3_000.0;

/// How the bridge auto-answers the child's permission prompts (dsh
/// `PermissionPolicy`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PermissionPolicy {
    /// Select the first allow option, or cancel when none exists.
    Allow,
    /// Answer every prompt cancelled (the default).
    Reject,
}

impl PermissionPolicy {
    /// Parses the wire word.
    ///
    /// # Errors
    ///
    /// Returns the verbatim refusal for an unknown policy word.
    pub fn parse(value: &str) -> Result<Self, String> {
        match value {
            "allow" => Ok(Self::Allow),
            "reject" => Ok(Self::Reject),
            other => Err(format!(
                "fr-subagent-acp: permission {other:?} is not one of \"allow\" or \"reject\""
            )),
        }
    }
}

/// The resolved bridge configuration.
#[derive(Debug, Clone, PartialEq)]
pub struct Config {
    /// Provider name on the `subagents` registry (default `acp`).
    pub provider_name: String,
    /// The executable to spawn (the child ACP agent).
    pub command: String,
    /// Arguments passed to the command.
    pub args: Vec<String>,
    /// How permission prompts are auto-answered.
    pub permission: PermissionPolicy,
    /// Extra environment entries merged over the scrubbed parent env.
    pub env: BTreeMap<String, String>,
    /// EOF grace (ms) for the child's cooperative quiesce.
    pub dispose_eof_grace_ms: f64,
    /// Process termination grace (ms).
    pub dispose_grace_ms: f64,
}

impl Config {
    /// Parses one loader row document (the kebab-case config shape).
    ///
    /// # Errors
    ///
    /// Missing/ill-typed fields, unknown policy words, and out-of-range
    /// graces.
    pub fn parse(value: &Value) -> Result<Self, String> {
        let object = value
            .as_object()
            .ok_or_else(|| "fr-subagent-acp config must be a JSON object".to_owned())?;
        let command = object
            .get("command")
            .and_then(Value::as_str)
            .filter(|command| !command.is_empty())
            .ok_or_else(|| "fr-subagent-acp config: command is required".to_owned())?
            .to_owned();
        let provider_name = object
            .get("provider-name")
            .and_then(Value::as_str)
            .filter(|name| !name.is_empty())
            .unwrap_or(crate::wire::DEFAULT_PROVIDER_NAME)
            .to_owned();
        let args = object
            .get("args")
            .and_then(Value::as_array)
            .map(|args| {
                args.iter()
                    .filter_map(Value::as_str)
                    .map(str::to_owned)
                    .collect()
            })
            .unwrap_or_default();
        let permission = match object.get("permission").and_then(Value::as_str) {
            Some(word) => PermissionPolicy::parse(word)?,
            None => PermissionPolicy::Reject,
        };
        let env = object
            .get("env")
            .and_then(Value::as_object)
            .map(|env| {
                env.iter()
                    .filter_map(|(key, value)| Some((key.clone(), value.as_str()?.to_owned())))
                    .collect()
            })
            .unwrap_or_default();
        let dispose_eof_grace_ms = grace(
            object.get("dispose-eof-grace-ms"),
            "dispose-eof-grace-ms",
            DEFAULT_DISPOSE_EOF_GRACE_MS,
        )?;
        let dispose_grace_ms = grace(
            object.get("dispose-grace-ms"),
            "dispose-grace-ms",
            DEFAULT_DISPOSE_GRACE_MS,
        )?;
        Ok(Self {
            provider_name,
            command,
            args,
            permission,
            env,
            dispose_eof_grace_ms,
            dispose_grace_ms,
        })
    }
}

/// Reads one positive finite grace bounded by the shared timer ceiling.
fn grace(field: Option<&Value>, name: &str, default: f64) -> Result<f64, String> {
    let Some(value) = field else {
        return Ok(default);
    };
    let value = value
        .as_f64()
        .ok_or_else(|| format!("fr-subagent-acp config: {name} must be a number"))?;
    if !value.is_finite() || value <= 0.0 || value > fr_timeout::MAX_TIMER_DELAY_MS {
        return Err(format!(
            "fr-subagent-acp config: {name} must be a positive finite number no greater than {}",
            fr_timeout::MAX_TIMER_DELAY_MS
        ));
    }
    Ok(value)
}

#[cfg(test)]
mod tests {
    use super::{Config, DEFAULT_DISPOSE_EOF_GRACE_MS, DEFAULT_DISPOSE_GRACE_MS, PermissionPolicy};
    use serde_json::json;

    #[test]
    fn parses_defaults_and_overrides() {
        let config = Config::parse(&json!({ "command": "/bin/agent" })).expect("defaults");
        assert_eq!(config.provider_name, "acp");
        assert_eq!(config.permission, PermissionPolicy::Reject);
        assert_eq!(config.dispose_eof_grace_ms, DEFAULT_DISPOSE_EOF_GRACE_MS);
        assert_eq!(config.dispose_grace_ms, DEFAULT_DISPOSE_GRACE_MS);
        let config = Config::parse(&json!({
            "provider-name": "remote",
            "command": "/bin/agent",
            "args": ["acp"],
            "permission": "allow",
            "env": { "CHILD_KEY": "v" },
            "dispose-eof-grace-ms": 1000.0,
            "dispose-grace-ms": 2000.0,
        }))
        .expect("overrides");
        assert_eq!(config.provider_name, "remote");
        assert_eq!(config.args, vec!["acp".to_owned()]);
        assert_eq!(config.permission, PermissionPolicy::Allow);
        assert_eq!(config.env.get("CHILD_KEY").map(String::as_str), Some("v"));
        assert_eq!(config.dispose_eof_grace_ms, 1000.0);
    }

    #[test]
    fn refuses_missing_commands_unknown_policies_and_bad_graces() {
        assert!(
            Config::parse(&json!({}))
                .expect_err("missing command")
                .contains("command is required")
        );
        assert!(
            Config::parse(&json!({ "command": "/bin/agent", "permission": "maybe" }))
                .expect_err("policy")
                .contains("not one of")
        );
        assert!(
            Config::parse(&json!({ "command": "/bin/agent", "dispose-grace-ms": 0.0 }))
                .expect_err("grace")
                .contains("positive finite")
        );
    }
}
