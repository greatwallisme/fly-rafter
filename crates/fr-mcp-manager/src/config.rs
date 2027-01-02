// Rust guideline compliant 2026-12-30
//! The `mcp-manager` row configuration and managed-server entry parsing
//! (dsh `Config.servers` entries and the `entry.ts` defaults).

use std::collections::BTreeMap;

use fr_mcp_core::config::{
    ResolvedReconnectPolicy, ServerConfig, parse_server_config, resolve_reconnect_policy,
    validate_server_name,
};
use serde_json::Value;

/// The dsh `startupTimeoutMs` default (30 s).
pub const DEFAULT_STARTUP_TIMEOUT_MS: u64 = 30_000;

/// The shared timer ceiling (2^31 - 1, the dsh `MAX_TIMER_DELAY_MS`).
pub const MAX_TIMER_DELAY_MS: u64 = 2_147_483_647;

/// One validated managed-server entry.
#[derive(Debug, Clone, PartialEq)]
pub struct ManagedEntry {
    /// The configured `servers` key or registered name (the tool
    /// namespace).
    pub name: String,
    /// Whether the entry asks for a running instance.
    pub enabled: bool,
    /// Per-attempt startup budget in milliseconds (used as the probe wait
    /// bound; fr-mcp-core's handshake/connect timeouts bound the attempt).
    pub startup_timeout_ms: u64,
    /// The parsed client configuration.
    pub server: ServerConfig,
    /// The frozen reconnect policy.
    pub policy: ResolvedReconnectPolicy,
}

/// Parses one managed entry (`{transport, ...}` plus the manager-owned
/// `enabled`, `startup-timeout-ms`, `close-timeout-ms`, `tool-loading`).
///
/// # Errors
///
/// The field refusal text naming the server and offending field.
pub fn parse_entry(name: &str, value: &Value) -> Result<ManagedEntry, String> {
    validate_server_name(name)
        .map_err(|error| format!("mcp-manager: server \"{name}\": {error}"))?;
    let Some(map) = value.as_object() else {
        return Err(format!(
            "mcp-manager: server \"{name}\" entry must be an object"
        ));
    };
    if map.contains_key("server-name") {
        return Err(format!(
            "mcp-manager: server \"{name}\" server-name is not accepted in an entry"
        ));
    }
    let enabled = match map.get("enabled") {
        None | Some(Value::Null) => true,
        Some(Value::Bool(flag)) => *flag,
        Some(_) => {
            return Err(format!(
                "mcp-manager: server \"{name}\" enabled must be a boolean"
            ));
        }
    };
    let startup_timeout_ms = match map.get("startup-timeout-ms") {
        None | Some(Value::Null) => DEFAULT_STARTUP_TIMEOUT_MS,
        Some(value) => value
            .as_u64()
            .filter(|value| (1..=MAX_TIMER_DELAY_MS).contains(value))
            .ok_or_else(|| {
                format!(
                    "mcp-manager: server \"{name}\" startup-timeout-ms must be a positive integer no greater than {MAX_TIMER_DELAY_MS}"
                )
            })?,
    };
    let tool_loading = match map.get("tool-loading") {
        None | Some(Value::Null) => "eager",
        Some(Value::String(word)) if word == "eager" || word == "on-demand" => word.as_str(),
        Some(_) => {
            return Err(format!(
                "mcp-manager: server \"{name}\" tool-loading must be \"eager\" or \"on-demand\""
            ));
        }
    };
    // The dsh entry carries `closeTimeoutMs`; the value rides the client
    // config and bounds the generation-close barrier there.
    if let Some(value) = map.get("close-timeout-ms").filter(|value| !value.is_null())
        && !value
            .as_u64()
            .is_some_and(|value| (1..=MAX_TIMER_DELAY_MS).contains(&value))
    {
        return Err(format!(
            "mcp-manager: server \"{name}\" close-timeout-ms must be a positive integer no greater than {MAX_TIMER_DELAY_MS}"
        ));
    }
    let mut client = map.clone();
    client.remove("enabled");
    // dsh `entry.ts` passes the defaulted startup budget to the client;
    // the client bounds each attempt's handshake and tool sync with it.
    client.insert(
        "startup-timeout-ms".to_owned(),
        Value::from(startup_timeout_ms),
    );
    client.insert("server-name".to_owned(), Value::String(name.to_owned()));
    client.insert(
        "tool-loading".to_owned(),
        Value::String(tool_loading.to_owned()),
    );
    let bytes = serde_json::to_vec(&Value::Object(client))
        .map_err(|error| format!("mcp-manager: server \"{name}\" encode failed: {error}"))?;
    let server = parse_server_config(&bytes)
        .map_err(|error| format!("mcp-manager: server \"{name}\": {error}"))?;
    let policy = resolve_reconnect_policy(server.reconnect(), name)
        .map_err(|error| format!("mcp-manager: server \"{name}\": {error}"))?;
    Ok(ManagedEntry {
        name: name.to_owned(),
        enabled,
        startup_timeout_ms,
        server,
        policy,
    })
}

/// Parses the manager row's `servers` map (absent/null is an empty fleet).
///
/// # Errors
///
/// The first entry refusal.
pub fn parse_config(value: &Value) -> Result<Vec<ManagedEntry>, String> {
    if value.is_null() {
        return Ok(Vec::new());
    }
    let Some(map) = value.as_object() else {
        return Err("mcp-manager: configuration must be an object".to_owned());
    };
    let Some(servers) = map.get("servers").filter(|value| !value.is_null()) else {
        return Ok(Vec::new());
    };
    let Some(servers) = servers.as_object() else {
        return Err("mcp-manager: servers must be an object".to_owned());
    };
    let ordered: BTreeMap<&String, &Value> = servers.iter().collect();
    ordered
        .into_iter()
        .map(|(name, entry)| parse_entry(name, entry))
        .collect()
}

#[cfg(test)]
mod tests;
