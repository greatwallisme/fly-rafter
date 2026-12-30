// Rust guideline compliant 2026-12-30
//! The fr-subagent row config (the dsh 0.4 `tool-subagent` +
//! `tool-subagent-control` configuration surface).

use serde_json::Value;

use super::ConfiguredDepth;
use super::Manager;
use crate::manager::ChildRoute;

/// The parsed row config (the fr-subagent rail vocabulary): the
/// provider the `subagent` tool starts runs on. The single fr row
/// mounts both in-process providers; the fork twin stays fixed
/// (PRD 19.2 item 41). Any registered name is accepted (Q7A); an
/// unregistered name fails closed at delegation.
pub(super) struct RowConfig {
    pub(super) provider: String,
    /// The configured delegation-depth policy (`max-depth`).
    pub(super) tool_depth: ConfiguredDepth,
    /// Whether this instance exposes optional child route fields
    /// (`model-selection`).
    pub(super) model_selection: bool,
    /// Whether this instance registers `list_subagent_models`
    /// (`model-discovery`).
    pub(super) model_discovery: bool,
    /// Whether `interrupt_agent` registers (`interrupt`, default true).
    pub(super) interrupt: bool,
    /// The default independent child preset (`agent-preset`).
    pub(super) agent_preset: Option<String>,
    /// The preset-id allowlist exposed as `agent_preset`
    /// (`allowed-agent-presets`).
    pub(super) allowed_agent_presets: Option<Vec<String>>,
    /// The child `agentOptions` defaults (`agent-options`).
    pub(super) agent_options: ChildRoute,
    /// The model-facing delegation tool name (`tool-name`).
    pub(super) tool_name: String,
    /// Maximum live children sharing continuable parent links
    /// (`max-active-subagents`).
    pub(super) max_active: u64,
}

impl RowConfig {
    /// Parses the ABI v7 config bytes; the provider is required
    /// (fail-closed, mirroring the rail), absent or JSON `null` is a
    /// refusal.
    pub(super) fn parse(bytes: &[u8]) -> Result<Self, String> {
        if bytes.is_empty() {
            return Err("fr-subagent config: provider is required".to_owned());
        }
        let value: serde_json::Value = serde_json::from_slice(bytes)
            .map_err(|error| format!("fr-subagent config: {error}"))?;
        if value.is_null() {
            return Err("fr-subagent config: provider is required".to_owned());
        }
        let provider = match value.get("provider") {
            Some(serde_json::Value::String(provider)) if !provider.is_empty() => provider.clone(),
            Some(_) => return Err("fr-subagent config: provider must be a string".to_owned()),
            None => return Err("fr-subagent config: provider is required".to_owned()),
        };
        // An explicit `null` is the schema's "key omitted" spelling (the
        // union admits it), so it takes the same arm as an absent key.
        let tool_depth = match value.get("max-depth") {
            None | Some(serde_json::Value::Null) => ConfiguredDepth::HostDefault,
            Some(serde_json::Value::String(word)) if word == "provider-managed" => {
                ConfiguredDepth::ProviderManaged
            }
            Some(value) => {
                // The same safe-integer check the wire `maxDepth` takes:
                // a bare `as_u64` would accept values past
                // `MAX_SAFE_INTEGER` that the rail's integer bound
                // refuses, so a patch could install a cap no delegation
                // can express.
                let depth =
                    crate::depth::assert_max_depth(Some(value)).map_err(|_wire_refusal| {
                        // The row spells the same refusal in its own key
                        // vocabulary (the wire text names `maxDepth`).
                        "fr-subagent config: max-depth must be a non-negative integer or \
                         \"provider-managed\""
                            .to_owned()
                    })?;
                depth.map_or(ConfiguredDepth::HostDefault, ConfiguredDepth::Numeric)
            }
        };
        let model_selection = match value.get("model-selection") {
            None => false,
            Some(serde_json::Value::Bool(enabled)) => *enabled,
            Some(_) => {
                return Err("fr-subagent config: model-selection must be a boolean".to_owned());
            }
        };
        let model_discovery = match value.get("model-discovery") {
            None => false,
            Some(serde_json::Value::Bool(enabled)) => *enabled,
            Some(_) => {
                return Err("fr-subagent config: model-discovery must be a boolean".to_owned());
            }
        };
        let interrupt = match value.get("interrupt") {
            None => true,
            Some(serde_json::Value::Bool(enabled)) => *enabled,
            Some(_) => {
                return Err("fr-subagent config: interrupt must be a boolean".to_owned());
            }
        };
        let agent_preset = match value.get("agent-preset") {
            None | Some(serde_json::Value::Null) => None,
            Some(serde_json::Value::String(preset)) if !preset.is_empty() => Some(preset.clone()),
            Some(_) => {
                return Err(
                    "fr-subagent config: agent-preset must be a non-empty string".to_owned(),
                );
            }
        };
        let allowed_agent_presets = parse_allowed_agent_presets(
            value.get("allowed-agent-presets"),
            agent_preset.as_deref(),
        )?;
        let agent_options =
            crate::model_selection::parse_agent_options(value.get("agent-options"))?;
        let tool_name = match value.get("tool-name") {
            None | Some(serde_json::Value::Null) => "subagent".to_owned(),
            Some(serde_json::Value::String(name)) if !name.is_empty() => name.clone(),
            Some(_) => {
                return Err("fr-subagent config: tool-name must be a non-empty string".to_owned());
            }
        };
        let max_active = match value.get("max-active-subagents") {
            None | Some(serde_json::Value::Null) => 8,
            Some(number) => number
                .as_u64()
                .filter(|active| *active >= 1)
                .ok_or_else(|| {
                    "fr-subagent config: max-active-subagents must be a positive integer".to_owned()
                })?,
        };
        Ok(Self {
            provider,
            tool_depth,
            model_selection,
            model_discovery,
            interrupt,
            agent_preset,
            allowed_agent_presets,
            agent_options,
            tool_name,
            max_active,
        })
    }
}

/// Parses and validates `allowed-agent-presets` (dsh
/// `SubagentPresetSelection`): a non-empty duplicate-free id list that
/// includes the configured default preset when both are set.
fn parse_allowed_agent_presets(
    value: Option<&Value>,
    agent_preset: Option<&str>,
) -> Result<Option<Vec<String>>, String> {
    match value {
        None | Some(Value::Null) => Ok(None),
        Some(Value::Array(entries)) => {
            let mut presets = Vec::with_capacity(entries.len());
            for entry in entries {
                let Some(preset) = entry.as_str().filter(|preset| !preset.is_empty()) else {
                    return Err(
                        "fr-subagent config: allowed-agent-presets must be non-empty preset ids"
                            .to_owned(),
                    );
                };
                presets.push(preset.to_owned());
            }
            if presets.is_empty() {
                return Err(
                    "fr-subagent config: allowed-agent-presets must not be empty".to_owned(),
                );
            }
            if presets
                .iter()
                .collect::<std::collections::BTreeSet<_>>()
                .len()
                != presets.len()
            {
                return Err(
                    "tool-subagent: allowedAgentPresets contains duplicate preset ids".to_owned(),
                );
            }
            if let Some(default) = agent_preset
                && !presets.iter().any(|preset| preset == default)
            {
                return Err(
                    "tool-subagent: agentPreset must be included in allowedAgentPresets".to_owned(),
                );
            }
            Ok(Some(presets))
        }
        Some(_) => Err(
            "fr-subagent config: allowed-agent-presets must be an array of preset ids".to_owned(),
        ),
    }
}

/// The mount-time provider configuration checks (dsh
/// `assertSubagentProviderConfiguration` + `SubagentPresetSelection`).
pub(super) fn mount_configuration_error(manager: &Manager, row: &RowConfig) -> Option<String> {
    // A provider that registers later (an external bridge) runs the same
    // assertion at registration; only a currently registered provider is
    // checked here.
    if !manager.provider_registered(&row.provider) {
        return None;
    }
    let agent_options_configured =
        crate::model_selection::has_configured_llm_selection(&row.agent_options);
    if (row.model_selection || agent_options_configured)
        && !manager.provider_agent_options_supported(&row.provider)
    {
        return Some(format!(
            "tool-subagent: provider \"{}\" does not support child {}",
            row.provider,
            if row.model_selection {
                "model selection"
            } else {
                "agentOptions"
            }
        ));
    }
    let presets_configured = row.agent_preset.is_some() || row.allowed_agent_presets.is_some();
    if presets_configured && !manager.provider_agent_preset_supported(&row.provider) {
        return Some(format!(
            "tool-subagent: provider \"{}\" does not support independent agent preset selection",
            row.provider
        ));
    }
    None
}
