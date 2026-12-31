// Rust guideline compliant 2026-12-31
//! Validated configuration for sidebar-backed Agent terminals (the dsh
//! `terminal-panel/src/config.ts` 1:1).

use std::collections::BTreeMap;

use serde_json::Value;

/// Largest delay a Node/JS timer honors; longer delays fire at once.
pub const MAX_TIMER_MS: u64 = 2_147_483_647;

/// Resolved `terminal-panel` plugin configuration.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PanelConfig {
    /// Terminal registry type served by sidebar terminals.
    pub backend_type: String,
    /// Initial terminal width.
    pub cols: u16,
    /// Initial terminal height.
    pub rows: u16,
    /// Executable names tried among the discovered shells before the
    /// execution environment's default shell.
    pub preferred_shells: Vec<String>,
    /// Variables added to Agent terminal environments.
    pub environment: BTreeMap<String, String>,
    /// Output silence that ends shell startup once the shell owns the
    /// foreground.
    pub startup_silence_ms: u64,
    /// Bound on shell startup, including the person's startup files.
    pub startup_timeout_ms: u64,
    /// Output silence after which a send checks whether the shell or a
    /// reading program waits for input.
    pub prompt_silence_ms: u64,
    /// Minimum interval between foreground process inspections.
    pub probe_interval_ms: u64,
    /// Output silence that ends a send as `inferred_idle`.
    pub idle_silence_ms: u64,
    /// Bound on one send.
    pub timeout_ms: u64,
    /// Maximum UTF-8 bytes in one screen read, send output or startup
    /// screen.
    pub max_read_bytes: usize,
    /// Whether the two user-terminal tools are registered.
    pub read_user_terminals: bool,
}

impl Default for PanelConfig {
    fn default() -> Self {
        let mut environment = BTreeMap::new();
        environment.insert("GIT_PAGER".to_owned(), "cat".to_owned());
        environment.insert("PAGER".to_owned(), "cat".to_owned());
        Self {
            backend_type: "shell".to_owned(),
            cols: 160,
            rows: 40,
            preferred_shells: Vec::new(),
            environment,
            startup_silence_ms: 300,
            startup_timeout_ms: 15_000,
            prompt_silence_ms: 300,
            probe_interval_ms: 1000,
            idle_silence_ms: 3000,
            timeout_ms: 30_000,
            max_read_bytes: 256 * 1024,
            read_user_terminals: true,
        }
    }
}

/// Reads one optional field from a JSON object.
fn field<'a>(value: &'a Value, key: &str) -> Option<&'a Value> {
    value.get(key).filter(|item| !item.is_null())
}

/// Reads one optional string field; a wrong shape refuses.
fn string_field(value: &Value, key: &str) -> Result<Option<String>, String> {
    match field(value, key) {
        None => Ok(None),
        Some(Value::String(text)) => Ok(Some(text.clone())),
        Some(_) => Err(format!("terminal-panel: {key} must be a string")),
    }
}

/// Reads one optional integer field within the closed range.
fn integer_field(value: &Value, key: &str, min: u64, max: u64) -> Result<Option<u64>, String> {
    match field(value, key) {
        None => Ok(None),
        Some(Value::Number(number)) => {
            let Some(parsed) = number.as_u64() else {
                return Err(format!(
                    "terminal-panel: {key} must be an integer between {min} and {max}"
                ));
            };
            if parsed < min || parsed > max {
                return Err(format!(
                    "terminal-panel: {key} must be an integer between {min} and {max}"
                ));
            }
            Ok(Some(parsed))
        }
        Some(_) => Err(format!(
            "terminal-panel: {key} must be an integer between {min} and {max}"
        )),
    }
}

/// Reads one optional boolean field.
fn boolean_field(value: &Value, key: &str) -> Result<Option<bool>, String> {
    match field(value, key) {
        None => Ok(None),
        Some(Value::Bool(flag)) => Ok(Some(*flag)),
        Some(_) => Err(format!("terminal-panel: {key} must be a boolean")),
    }
}

impl PanelConfig {
    /// Parses the kebab-case row/watch configuration; absent fields keep
    /// the dsh defaults.
    ///
    /// # Errors
    ///
    /// The schema or cross-field validation text.
    pub fn parse(value: &Value) -> Result<Self, String> {
        let root = match value {
            Value::Null => None,
            Value::Object(_) => Some(value),
            _ => return Err("terminal-panel: config must be an object or null".to_owned()),
        };
        let empty = Value::Null;
        let source = root.unwrap_or(&empty);
        let mut config = Self::default();
        if let Some(word) = string_field(source, "backend-type")? {
            if word.is_empty() {
                return Err("terminal-panel: backend-type must be non-empty".to_owned());
            }
            config.backend_type = word;
        }
        if let Some(cols) = integer_field(source, "cols", 2, u64::from(u16::MAX))? {
            config.cols = u16::try_from(cols)
                .map_err(|_error| "terminal-panel: cols exceeds the terminal width".to_owned())?;
        }
        if let Some(rows) = integer_field(source, "rows", 1, u64::from(u16::MAX))? {
            config.rows = u16::try_from(rows)
                .map_err(|_error| "terminal-panel: rows exceeds the terminal height".to_owned())?;
        }
        if let Some(items) = field(source, "preferred-shells") {
            let Some(array) = items.as_array() else {
                return Err("terminal-panel: preferred-shells must be an array".to_owned());
            };
            let mut shells = Vec::with_capacity(array.len());
            for item in array {
                let Some(word) = item.as_str().filter(|word| !word.is_empty()) else {
                    return Err(
                        "terminal-panel: preferred-shells must contain non-empty strings"
                            .to_owned(),
                    );
                };
                shells.push(word.to_owned());
            }
            config.preferred_shells = shells;
        }
        if let Some(items) = field(source, "environment") {
            let Some(map) = items.as_object() else {
                return Err("terminal-panel: environment must be an object".to_owned());
            };
            let mut environment = BTreeMap::new();
            for (key, item) in map {
                let Some(text) = item.as_str() else {
                    return Err(format!(
                        "terminal-panel: environment.{key} must be a string"
                    ));
                };
                environment.insert(key.clone(), text.to_owned());
            }
            config.environment = environment;
        }
        for (key, target, min) in [
            ("startup-silence-ms", &mut config.startup_silence_ms, 1),
            ("startup-timeout-ms", &mut config.startup_timeout_ms, 1),
            ("prompt-silence-ms", &mut config.prompt_silence_ms, 1),
            ("probe-interval-ms", &mut config.probe_interval_ms, 1),
            ("idle-silence-ms", &mut config.idle_silence_ms, 1),
            ("timeout-ms", &mut config.timeout_ms, 1),
        ] {
            if let Some(parsed) = integer_field(source, key, min, MAX_TIMER_MS)? {
                *target = parsed;
            }
        }
        if let Some(parsed) = integer_field(source, "max-read-bytes", 64, 9_007_199_254_740_991)? {
            config.max_read_bytes = usize::try_from(parsed).map_err(|_error| {
                "terminal-panel: max-read-bytes exceeds the platform size".to_owned()
            })?;
        }
        if let Some(flag) = boolean_field(source, "read-user-terminals")? {
            config.read_user_terminals = flag;
        }
        config.validate()?;
        Ok(config)
    }

    /// Rejects timing values that cannot produce the documented wait
    /// reasons (the dsh `validateConfig`).
    ///
    /// # Errors
    ///
    /// The cross-field validation text.
    pub fn validate(&self) -> Result<(), String> {
        if self.prompt_silence_ms > self.idle_silence_ms {
            return Err("terminal-panel: promptSilenceMs must not exceed idleSilenceMs".to_owned());
        }
        if self.idle_silence_ms > self.timeout_ms {
            return Err("terminal-panel: idleSilenceMs must not exceed timeoutMs".to_owned());
        }
        if self.startup_silence_ms > self.startup_timeout_ms {
            return Err(
                "terminal-panel: startupSilenceMs must not exceed startupTimeoutMs".to_owned(),
            );
        }
        Ok(())
    }

    /// The canonical kebab-case config document sent over the
    /// `terminals` service wire.
    #[must_use]
    pub fn to_value(&self) -> Value {
        let environment: serde_json::Map<String, Value> = self
            .environment
            .iter()
            .map(|(key, value)| (key.clone(), Value::String(value.clone())))
            .collect();
        serde_json::json!({
            "backend-type": self.backend_type,
            "cols": self.cols,
            "rows": self.rows,
            "preferred-shells": self.preferred_shells,
            "environment": environment,
            "startup-silence-ms": self.startup_silence_ms,
            "startup-timeout-ms": self.startup_timeout_ms,
            "prompt-silence-ms": self.prompt_silence_ms,
            "probe-interval-ms": self.probe_interval_ms,
            "idle-silence-ms": self.idle_silence_ms,
            "timeout-ms": self.timeout_ms,
            "max-read-bytes": self.max_read_bytes,
            "read-user-terminals": self.read_user_terminals,
        })
    }
}
