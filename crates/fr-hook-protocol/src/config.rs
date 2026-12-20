// Rust guideline compliant 2026-12-18
//! Hook bridge settings and dialect config parsing (dsh
//! `hooks-claude-code/src/config.ts` and `hooks-codex/src/config.ts`).

use std::collections::HashMap;

use serde_json::Value;

use crate::events::DEFAULT_STDERR_SUMMARY_MAX_CHARS;
use crate::matcher::matcher_diagnostic;
use crate::runner::DEFAULT_HOOK_TIMEOUT_MS;
use crate::types::{CommandHook, MatcherGroup, MatcherMode};

/// The bridge dialect selected by one plugin activation.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Dialect {
    /// The Claude Code bridge.
    ClaudeCode,
    /// The Codex bridge.
    Codex,
}

impl Dialect {
    /// The fr plugin name (the loader row `name` and schema key).
    #[must_use]
    pub const fn plugin_name(self) -> &'static str {
        match self {
            Self::ClaudeCode => "fr-hooks-claude-code",
            Self::Codex => "fr-hooks-codex",
        }
    }

    /// The provided callback-endpoint service name.
    #[must_use]
    pub const fn service_name(self) -> &'static str {
        match self {
            Self::ClaudeCode => "hooks-claude-code",
            Self::Codex => "hooks-codex",
        }
    }

    /// The message source kind stamped on injected context.
    #[must_use]
    pub const fn source_kind(self) -> &'static str {
        match self {
            Self::ClaudeCode => "hooks-claude-code",
            Self::Codex => "hooks-codex",
        }
    }

    /// The durable `hook/*` dialect word (the dsh `HookDialect`).
    #[must_use]
    pub const fn hook_dialect(self) -> crate::types::HookDialect {
        match self {
            Self::ClaudeCode => crate::types::HookDialect::ClaudeCode,
            Self::Codex => crate::types::HookDialect::Codex,
        }
    }

    /// The matcher interpretation mode for this dialect.
    #[must_use]
    pub const fn matcher_mode(self) -> MatcherMode {
        match self {
            Self::ClaudeCode => MatcherMode::ClaudeCode,
            Self::Codex => MatcherMode::Codex,
        }
    }
}

/// Resolved per-activation bridge settings (dsh `Config` after defaults).
#[derive(Debug, Clone, PartialEq)]
pub struct BridgeSettings {
    /// Path to the hook config file (read once at activation).
    pub config_path: String,
    /// Claude Code `${CLAUDE_PLUGIN_ROOT}` substitution value.
    pub plugin_root: Option<String>,
    /// Claude Code `${CLAUDE_PROJECT_DIR}` substitution/env value.
    pub project_dir: Option<String>,
    /// Codex payload `model` stamp (default empty).
    pub model: String,
    /// Default per-hook timeout in milliseconds.
    pub default_timeout_ms: f64,
    /// Character cap for persisted stderr summaries.
    pub stderr_summary_max_chars: usize,
}

/// The outcome of loading and parsing the hook config file.
#[derive(Debug, Clone, PartialEq)]
pub struct LoadedHooks {
    /// Parsed event-name → matcher-group table.
    pub hooks: HashMap<String, Vec<MatcherGroup>>,
    /// Whether the config file was read and parsed (listeners register).
    pub active: bool,
    /// Diagnostics emitted at load time (skips and load failures).
    pub warnings: Vec<String>,
}

/// A plain object check (the dsh `asObject` helper).
fn as_object(value: &Value) -> Option<&serde_json::Map<String, Value>> {
    value.as_object()
}

/// A numeric JSON value, if any.
fn number(value: &Value) -> Option<f64> {
    value.as_f64()
}

/// Parses the row config and applies the dialect defaults.
///
/// # Errors
///
/// Returns a diagnostic for a missing/non-string `config-path`, a
/// non-numeric timeout, or a non-positive-integer stderr summary cap.
pub fn parse_settings(dialect: Dialect, raw: &Value) -> Result<BridgeSettings, String> {
    let object = as_object(raw)
        .ok_or_else(|| format!("{}: config must be an object", dialect.plugin_name()))?;
    let config_path = object
        .get("config-path")
        .and_then(Value::as_str)
        .ok_or_else(|| format!("{}: config-path must be a string", dialect.plugin_name()))?
        .to_owned();
    let optional_string = |key: &str| -> Result<Option<String>, String> {
        match object.get(key) {
            None | Some(Value::Null) => Ok(None),
            Some(Value::String(text)) => Ok(Some(text.clone())),
            Some(_) => Err(format!("{}: {key} must be a string", dialect.plugin_name())),
        }
    };
    let plugin_root = optional_string("plugin-root")?;
    let project_dir = optional_string("project-dir")?;
    let model = match object.get("model") {
        None | Some(Value::Null) => String::new(),
        Some(Value::String(text)) => text.clone(),
        Some(_) => {
            return Err(format!("{}: model must be a string", dialect.plugin_name()));
        }
    };
    let default_timeout_ms = match object.get("default-timeout-ms") {
        None | Some(Value::Null) => DEFAULT_HOOK_TIMEOUT_MS,
        Some(value) => number(value).ok_or_else(|| {
            format!(
                "{}: default-timeout-ms must be a number",
                dialect.plugin_name()
            )
        })?,
    };
    let stderr_summary_max_chars = match object.get("stderr-summary-max-chars") {
        None | Some(Value::Null) => DEFAULT_STDERR_SUMMARY_MAX_CHARS,
        Some(Value::Number(number)) => {
            let value = number
                .as_u64()
                .or_else(|| {
                    let float = number.as_f64()?;
                    if float.is_finite()
                        && float.fract() == 0.0
                        && (1.0..=9_007_199_254_740_991.0).contains(&float)
                    {
                        float.to_string().parse::<u64>().ok()
                    } else {
                        None
                    }
                })
                .ok_or_else(|| {
                    format!(
                        "{}: stderr-summary-max-chars must be a positive integer",
                        dialect.plugin_name()
                    )
                })?;
            if value == 0 {
                return Err(format!(
                    "{}: stderr-summary-max-chars must be a positive integer",
                    dialect.plugin_name()
                ));
            }
            usize::try_from(value).map_err(|_ignored| {
                format!(
                    "{}: stderr-summary-max-chars exceeds the platform width",
                    dialect.plugin_name()
                )
            })?
        }
        Some(_) => {
            return Err(format!(
                "{}: stderr-summary-max-chars must be a positive integer",
                dialect.plugin_name()
            ));
        }
    };
    Ok(BridgeSettings {
        config_path,
        plugin_root,
        project_dir,
        model,
        default_timeout_ms,
        stderr_summary_max_chars,
    })
}

/// Reads and parses the configured hook file.
///
/// Read/parse failures are contained: the result is inactive with one
/// warning and no hooks registered, matching the dsh bridge behavior.
#[must_use]
pub fn load_hooks(dialect: Dialect, settings: &BridgeSettings) -> LoadedHooks {
    let raw = match fr_fs_util::read_to_string_bounded(
        &settings.config_path,
        fr_fs_util::CONFIG_LIMIT,
        "hook config read",
    ) {
        Ok(text) => text,
        Err(error) => {
            return LoadedHooks {
                hooks: HashMap::new(),
                active: false,
                warnings: vec![format!(
                    "{}: could not load hook config \"{}\": {error} — no hooks registered",
                    dialect.plugin_name(),
                    settings.config_path
                )],
            };
        }
    };
    let value: Value = match serde_json::from_str(&raw) {
        Ok(value) => value,
        Err(error) => {
            return LoadedHooks {
                hooks: HashMap::new(),
                active: false,
                warnings: vec![format!(
                    "{}: could not load hook config \"{}\": {error} — no hooks registered",
                    dialect.plugin_name(),
                    settings.config_path
                )],
            };
        }
    };
    let parsed = match dialect {
        Dialect::ClaudeCode => parse_claude_code_config(
            &value,
            settings.plugin_root.as_deref(),
            settings.project_dir.as_deref(),
        ),
        Dialect::Codex => parse_codex_config(&value),
    };
    match parsed {
        Ok(parsed) => LoadedHooks {
            hooks: parsed.config,
            active: true,
            warnings: parsed
                .warnings
                .into_iter()
                .map(|warning| format!("{}: {warning}", dialect.plugin_name()))
                .collect(),
        },
        Err(error) => LoadedHooks {
            hooks: HashMap::new(),
            active: false,
            warnings: vec![format!(
                "{}: could not load hook config \"{}\": {error} — no hooks registered",
                dialect.plugin_name(),
                settings.config_path
            )],
        },
    }
}

/// One parsed dialect config plus skipped-hook warnings.
#[derive(Debug, Clone, PartialEq)]
pub struct ParsedDialectConfig {
    /// Runnable groups per event name.
    pub config: HashMap<String, Vec<MatcherGroup>>,
    /// Skip diagnostics (already include the dsh wording minus prefix).
    pub warnings: Vec<String>,
}

/// Applies `${CLAUDE_PLUGIN_ROOT}` and `${CLAUDE_PROJECT_DIR}` substitutions.
fn substitute_command(
    command: &str,
    plugin_root: Option<&str>,
    project_dir: Option<&str>,
) -> String {
    let mut result = command.to_owned();
    if let Some(root) = plugin_root {
        result = result.replace("${CLAUDE_PLUGIN_ROOT}", root);
    }
    if let Some(directory) = project_dir {
        result = result.replace("${CLAUDE_PROJECT_DIR}", directory);
    }
    result
}

/// Parses Claude Code's event-to-matcher-group hook config.
///
/// # Errors
///
/// Returns a matcher diagnostic for an invalid regex in a supported
/// runnable group (the dsh `SyntaxError` at parse time).
pub fn parse_claude_code_config(
    raw: &Value,
    plugin_root: Option<&str>,
    project_dir: Option<&str>,
) -> Result<ParsedDialectConfig, String> {
    const EVENTS: &[&str] = &[
        "SessionStart",
        "UserPromptSubmit",
        "PreToolUse",
        "PostToolUse",
        "Stop",
        "SubagentStart",
        "SubagentStop",
    ];
    let mut config = HashMap::new();
    let mut warnings = Vec::new();
    let Some(root) = as_object(raw) else {
        return Ok(ParsedDialectConfig { config, warnings });
    };
    let hooks_map = root.get("hooks").and_then(Value::as_object).unwrap_or(root);
    for event in EVENTS {
        let Some(raw_groups) = hooks_map.get(*event).and_then(Value::as_array) else {
            continue;
        };
        let mut groups = Vec::new();
        for raw_group in raw_groups {
            let Some(group) = as_object(raw_group) else {
                continue;
            };
            let Some(raw_hooks) = group.get("hooks").and_then(Value::as_array) else {
                continue;
            };
            let mut commands = Vec::new();
            for raw_hook in raw_hooks {
                let Some(hook) = as_object(raw_hook) else {
                    continue;
                };
                let hook_type = hook
                    .get("type")
                    .and_then(Value::as_str)
                    .unwrap_or("command");
                if hook_type != "command" {
                    warnings.push(format!(
                        "skipping unsupported \"{hook_type}\" hook on {event} (only command hooks run)"
                    ));
                    continue;
                }
                let Some(command) = hook.get("command").and_then(Value::as_str) else {
                    continue;
                };
                let timeout_sec = hook.get("timeout").and_then(Value::as_f64);
                commands.push(CommandHook {
                    command: substitute_command(command, plugin_root, project_dir),
                    timeout_sec,
                });
            }
            if commands.is_empty() {
                continue;
            }
            let matcher = if *event == "UserPromptSubmit" || *event == "Stop" {
                None
            } else {
                group
                    .get("matcher")
                    .and_then(Value::as_str)
                    .map(str::to_owned)
            };
            if let Some(diagnostic) =
                matcher_diagnostic(matcher.as_deref(), MatcherMode::ClaudeCode)
            {
                return Err(format!("{diagnostic} on event \"{event}\""));
            }
            groups.push(MatcherGroup {
                matcher,
                hooks: commands,
            });
        }
        if !groups.is_empty() {
            config.insert((*event).to_owned(), groups);
        }
    }
    Ok(ParsedDialectConfig { config, warnings })
}

/// Parses Codex's five-event hook config.
///
/// # Errors
///
/// Returns a matcher diagnostic for an invalid regex in a supported
/// runnable group (the dsh `SyntaxError` at parse time).
pub fn parse_codex_config(raw: &Value) -> Result<ParsedDialectConfig, String> {
    const EVENTS: &[&str] = &[
        "PreToolUse",
        "PostToolUse",
        "SessionStart",
        "UserPromptSubmit",
        "Stop",
    ];
    let mut config = HashMap::new();
    let mut warnings = Vec::new();
    let Some(root) = as_object(raw) else {
        return Ok(ParsedDialectConfig { config, warnings });
    };
    let hooks_map = root.get("hooks").and_then(Value::as_object).unwrap_or(root);
    for event in EVENTS {
        let Some(raw_groups) = hooks_map.get(*event).and_then(Value::as_array) else {
            continue;
        };
        let mut groups = Vec::new();
        for raw_group in raw_groups {
            let Some(group) = as_object(raw_group) else {
                continue;
            };
            let Some(raw_hooks) = group.get("hooks").and_then(Value::as_array) else {
                continue;
            };
            let mut commands = Vec::new();
            for raw_hook in raw_hooks {
                let Some(hook) = as_object(raw_hook) else {
                    continue;
                };
                let hook_type = hook
                    .get("type")
                    .and_then(Value::as_str)
                    .unwrap_or("command");
                if hook_type != "command" {
                    warnings.push(format!(
                        "skipping unsupported \"{hook_type}\" hook on {event} (only sync command hooks run)"
                    ));
                    continue;
                }
                if hook.get("async").and_then(Value::as_bool) == Some(true) {
                    warnings.push(format!(
                        "skipping async hook on {event} (only sync command hooks run)"
                    ));
                    continue;
                }
                let Some(command) = hook.get("command").and_then(Value::as_str) else {
                    continue;
                };
                let timeout_sec = hook
                    .get("timeout")
                    .and_then(Value::as_f64)
                    .or_else(|| hook.get("timeoutSec").and_then(Value::as_f64));
                commands.push(CommandHook {
                    command: command.to_owned(),
                    timeout_sec,
                });
            }
            if commands.is_empty() {
                continue;
            }
            let matcher = if *event == "UserPromptSubmit" || *event == "Stop" {
                None
            } else {
                group
                    .get("matcher")
                    .and_then(Value::as_str)
                    .map(str::to_owned)
            };
            if let Some(diagnostic) = matcher_diagnostic(matcher.as_deref(), MatcherMode::Codex) {
                return Err(format!("{diagnostic} on event \"{event}\""));
            }
            groups.push(MatcherGroup {
                matcher,
                hooks: commands,
            });
        }
        if !groups.is_empty() {
            config.insert((*event).to_owned(), groups);
        }
    }
    Ok(ParsedDialectConfig { config, warnings })
}
