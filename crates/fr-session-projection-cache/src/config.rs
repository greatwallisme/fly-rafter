//! The plugin's row configuration (dsh `Config`): both write-behind
//! throttles are deployment choices with no universal default, so the
//! composition states them explicitly and the plugin requires both.

use serde::Deserialize;

/// The write-behind configuration.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "kebab-case", deny_unknown_fields)]
pub struct CacheConfig {
    /// Committed events per session that force a durable checkpoint write
    /// between mandatory points.
    pub write_every_events: u64,
    /// Longest time a dirty checkpoint may stay unwritten between
    /// mandatory points, in milliseconds.
    pub write_interval_ms: u64,
}

impl CacheConfig {
    /// Parses the ABI v7 row config; absent, null, or a missing/invalid
    /// throttle fails the activation (the dsh `required().min(1)` face).
    ///
    /// # Errors
    ///
    /// Returns the decode or range refusal text.
    pub fn from_row_config(bytes: &[u8]) -> Result<Self, String> {
        if bytes.is_empty() {
            return Err(
                "fr-session-projection-cache: write-every-events and write-interval-ms are required"
                    .to_owned(),
            );
        }
        let value: serde_json::Value = serde_json::from_slice(bytes)
            .map_err(|error| format!("fr-session-projection-cache config: {error}"))?;
        if value.is_null() {
            return Err(
                "fr-session-projection-cache: write-every-events and write-interval-ms are required"
                    .to_owned(),
            );
        }
        let config: Self = serde_json::from_value(value)
            .map_err(|error| format!("fr-session-projection-cache config: {error}"))?;
        if config.write_every_events == 0 {
            return Err(
                "fr-session-projection-cache: write-every-events must be at least 1".to_owned(),
            );
        }
        if config.write_interval_ms == 0 {
            return Err(
                "fr-session-projection-cache: write-interval-ms must be at least 1".to_owned(),
            );
        }
        Ok(config)
    }
}

#[cfg(test)]
mod tests {
    use super::CacheConfig;

    #[test]
    fn row_config_parses_kebab_keys_and_refuses_missing_throttles() {
        let config =
            CacheConfig::from_row_config(br#"{"write-every-events":200,"write-interval-ms":5000}"#)
                .expect("the bundle row");
        assert_eq!(config.write_every_events, 200);
        assert_eq!(config.write_interval_ms, 5000);
        for bytes in [b"".as_slice(), b"null".as_slice(), b"{}".as_slice()] {
            assert!(
                CacheConfig::from_row_config(bytes).is_err(),
                "{bytes:?} must refuse"
            );
        }
        assert!(
            CacheConfig::from_row_config(br#"{"write-every-events":0,"write-interval-ms":5000}"#)
                .is_err(),
            "zero events must refuse"
        );
        assert!(
            CacheConfig::from_row_config(br#"{"write-every-events":200,"write-interval-ms":0}"#)
                .is_err(),
            "zero interval must refuse"
        );
        // The dsh camelCase keys are not the fr row vocabulary.
        assert!(
            CacheConfig::from_row_config(br#"{"writeEveryEvents":200,"writeIntervalMs":5000}"#)
                .is_err(),
            "camelCase keys must refuse"
        );
    }
}
