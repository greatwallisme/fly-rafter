// Rust guideline compliant 2026-12-29
//! The `tool-ask-user` row config (dsh
//! `packages/interaction/tool-ask-user` Config): the tool definition
//! selector (`legacy` or `timed`) and the timed foreground wait.

use serde_json::Value;

/// The blocking legacy tool definition (the dsh default).
pub const ASK_MODE_LEGACY: &str = "legacy";
/// The opt-in timed tool definition.
pub const ASK_MODE_TIMED: &str = "timed";
/// Default foreground wait before automatic continuation, in seconds.
pub const DEFAULT_ASK_TIMEOUT_SECONDS: i64 = 120;

/// Resolved `tool-ask-user` row settings.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AskConfig {
    /// Whether the timed tool definition is selected.
    pub timed: bool,
    /// Foreground wait seconds (`-1` waits indefinitely).
    pub timeout_seconds: i64,
}

impl Default for AskConfig {
    fn default() -> Self {
        Self {
            timed: false,
            timeout_seconds: DEFAULT_ASK_TIMEOUT_SECONDS,
        }
    }
}

impl AskConfig {
    /// Parses the row config (`mode` and `timeout`); omitted fields use
    /// the dsh defaults.
    ///
    /// # Errors
    ///
    /// The mode or timeout refusal text.
    pub fn parse(config: &Value) -> Result<Self, String> {
        let root = config.as_object();
        let mode = root
            .and_then(|map| map.get("mode"))
            .and_then(Value::as_str)
            .unwrap_or(ASK_MODE_LEGACY);
        let timed = match mode {
            ASK_MODE_LEGACY => false,
            ASK_MODE_TIMED => true,
            other => {
                return Err(format!(
                    "tools-builtin: ask mode must be legacy or timed, got {other:?}"
                ));
            }
        };
        let timeout_seconds = match root.and_then(|map| map.get("timeout")) {
            None | Some(Value::Null) => DEFAULT_ASK_TIMEOUT_SECONDS,
            Some(value) => value
                .as_i64()
                .filter(|timeout| *timeout == -1 || (1..=2_147_483).contains(timeout))
                .ok_or_else(|| {
                    "tools-builtin: timeout must be -1 or a positive integer up to 2147483 seconds"
                        .to_owned()
                })?,
        };
        Ok(Self {
            timed,
            timeout_seconds,
        })
    }
}

#[cfg(test)]
mod tests;
