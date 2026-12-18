// Rust guideline compliant 2026-12-18
//! The workflow engine row config (dsh `workflow-ptc/src/index.ts` Config
//! 1:1, kebab-case keys).

use serde_json::Value;

/// The resolved workflow engine configuration.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RowConfig {
    /// The host-side subagent provider children run on.
    pub provider: String,
    /// Concurrent `agent()` ceiling; `0` resolves from CPU parallelism.
    pub max_concurrent_agents: u64,
    /// Total `agent()` calls one run may start.
    pub max_total_agents: u64,
    /// Items accepted by one `parallel()` or `pipeline()` call.
    pub max_items_per_call: u64,
    /// VM timeout for the script's initial synchronous slice.
    pub sync_timeout_ms: u64,
}

impl Default for RowConfig {
    fn default() -> Self {
        Self {
            provider: "spawn".to_owned(),
            max_concurrent_agents: 0,
            max_total_agents: 1_000,
            max_items_per_call: 4_096,
            sync_timeout_ms: 5_000,
        }
    }
}

impl RowConfig {
    /// Parses the ABI row config bytes (`null` or empty = defaults).
    ///
    /// # Errors
    ///
    /// The type/bound refusal text for a malformed row value.
    pub fn parse(bytes: &[u8]) -> Result<Self, String> {
        if bytes.is_empty() {
            return Ok(Self::default());
        }
        let value: Value = serde_json::from_slice(bytes)
            .map_err(|error| format!("fr-workflow-ptc config: {error}"))?;
        if value.is_null() {
            return Ok(Self::default());
        }
        let Some(object) = value.as_object() else {
            return Err("fr-workflow-ptc config: expected an object".to_owned());
        };
        let mut resolved = Self::default();
        for key in object.keys() {
            if !matches!(
                key.as_str(),
                "provider"
                    | "max-concurrent-agents"
                    | "max-total-agents"
                    | "max-items-per-call"
                    | "sync-timeout-ms"
            ) {
                return Err(format!("fr-workflow-ptc config: unknown key {key}"));
            }
        }
        if let Some(provider) = object.get("provider") {
            let Some(text) = provider.as_str() else {
                return Err("fr-workflow-ptc config: provider must be a string".to_owned());
            };
            text.clone_into(&mut resolved.provider);
        }
        resolved.max_concurrent_agents = optional_unsigned(
            object,
            "max-concurrent-agents",
            resolved.max_concurrent_agents,
            0,
        )?;
        resolved.max_total_agents =
            optional_unsigned(object, "max-total-agents", resolved.max_total_agents, 1)?;
        resolved.max_items_per_call =
            optional_unsigned(object, "max-items-per-call", resolved.max_items_per_call, 1)?;
        resolved.sync_timeout_ms =
            optional_unsigned(object, "sync-timeout-ms", resolved.sync_timeout_ms, 1)?;
        Ok(resolved)
    }
}

fn optional_unsigned(
    object: &serde_json::Map<String, Value>,
    key: &str,
    default: u64,
    minimum: u8,
) -> Result<u64, String> {
    let Some(value) = object.get(key) else {
        return Ok(default);
    };
    let number = value
        .as_f64()
        .filter(|number| {
            number.is_finite()
                && number.fract() == 0.0
                && *number >= f64::from(minimum)
                && *number <= 9_007_199_254_740_991.0
        })
        .ok_or_else(|| {
            format!("fr-workflow-ptc config: {key} must be an integer of at least {minimum}")
        })?;
    #[expect(
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        reason = "the gate bounds the value to an integral safe integer"
    )]
    Ok(number as u64)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn defaults_match_dsh() {
        let config = RowConfig::parse(b"null").expect("defaults");
        assert_eq!(config.provider, "spawn");
        assert_eq!(config.max_concurrent_agents, 0);
        assert_eq!(config.max_total_agents, 1_000);
        assert_eq!(config.max_items_per_call, 4_096);
        assert_eq!(config.sync_timeout_ms, 5_000);
    }

    #[test]
    fn kebab_keys_parse_and_bounds_refuse() {
        let config = RowConfig::parse(
            br#"{"provider":"fork","max-concurrent-agents":4,"max-total-agents":10,"max-items-per-call":32,"sync-timeout-ms":800}"#,
        )
        .expect("config");
        assert_eq!(config.provider, "fork");
        assert_eq!(config.max_concurrent_agents, 4);
        assert_eq!(config.max_total_agents, 10);
        assert_eq!(config.max_items_per_call, 32);
        assert_eq!(config.sync_timeout_ms, 800);
        let _ = RowConfig::parse(br#"{"max-total-agents":0}"#).unwrap_err();
        let _ = RowConfig::parse(br#"{"extra":1}"#).unwrap_err();
    }
}
