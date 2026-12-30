// Rust guideline compliant 2026-12-30
//! Office tool activation: the three conditional tool registrations, the
//! Agent tool-set updates after a successful Office skill load, and the
//! request-header restore for resumed/forked Agents (dsh `tool-document`
//! `apply` 1:1).

use fr_host_link::HostLink;
use fr_wire::services::tools;
use serde_json::{Value, json};

use crate::config::Config;
use crate::schema;
use crate::seams::Backend;

/// The tool names this plugin declares.
pub const DOCUMENT_TOOL_NAMES: [&str; 3] = [
    "document_render",
    "document_convert",
    "document_recalculate",
];

/// Tool names whose declaration in a request header restores the tools
/// (the earlier `office_*` names of Sessions created before the rename).
pub const DECLARED_TOOL_NAMES: [&str; 6] = [
    "document_render",
    "document_convert",
    "document_recalculate",
    "office_render",
    "office_convert",
    "office_recalculate",
];

/// The source key the Agent tool-set updates ride (the fr carrier for dsh's
/// per-plugin `AgentToolRegistry`).
pub const TOOL_SOURCE: &str = "tool-document";

/// One tool registration row.
fn tool_row(
    name: &str,
    description: &str,
    parameters: &Value,
    output_schema: &Value,
    endpoints: (u32, u32, u32),
    concurrency_safe: bool,
) -> Value {
    let (execute, render, present_call) = endpoints;
    json!({
        "name": name,
        "description": description,
        "parameters": parameters,
        "output": {
            "schema": output_schema,
            "render": { "service": fr_wire::services::document_tools::SERVICE_NAME, "method": render },
        },
        "execute": { "service": fr_wire::services::document_tools::SERVICE_NAME, "method": execute },
        "presentCall": { "service": fr_wire::services::document_tools::SERVICE_NAME, "method": present_call },
        "isConcurrencySafe": concurrency_safe,
        "conditional": true,
    })
}

/// The three registration rows.
fn tool_rows() -> Vec<Value> {
    use fr_wire::services::document_tools as wire;
    vec![
        tool_row(
            "document_render",
            schema::RENDER_DESCRIPTION,
            &schema::render_parameters(),
            &schema::render_output_schema(),
            (
                wire::METHOD_RENDER_EXECUTE,
                wire::METHOD_RENDER_RENDER,
                wire::METHOD_RENDER_PRESENT_CALL,
            ),
            true,
        ),
        tool_row(
            "document_convert",
            schema::CONVERT_DESCRIPTION,
            &schema::convert_parameters(),
            &schema::convert_output_schema(),
            (
                wire::METHOD_CONVERT_EXECUTE,
                wire::METHOD_CONVERT_RENDER,
                wire::METHOD_CONVERT_PRESENT_CALL,
            ),
            false,
        ),
        tool_row(
            "document_recalculate",
            schema::RECALCULATE_DESCRIPTION,
            &schema::recalculate_parameters(),
            &schema::recalculate_output_schema(),
            (
                wire::METHOD_RECALCULATE_EXECUTE,
                wire::METHOD_RECALCULATE_RENDER,
                wire::METHOD_RECALCULATE_PRESENT_CALL,
            ),
            false,
        ),
    ]
}

/// Registers the three conditional tools; any refusal rolls the earlier
/// rows back (fail-closed).
///
/// # Errors
///
/// The tools service refusal text.
pub fn register_tools(link: &HostLink) -> Result<Vec<String>, String> {
    let mut ids = Vec::with_capacity(3);
    for row in tool_rows() {
        let registered = (|| -> Result<String, String> {
            let bytes = serde_json::to_vec(&row)
                .map_err(|error| format!("tool registration encode failed: {error}"))?;
            let reply = link.require(tools::SERVICE_NAME, tools::METHOD_REGISTER, &bytes)?;
            let document: Value = serde_json::from_slice(&reply)
                .map_err(|error| format!("tool registration decode failed: {error}"))?;
            document
                .get("id")
                .and_then(Value::as_str)
                .map(str::to_owned)
                .ok_or_else(|| "tool registration reply lacks id".to_owned())
        })();
        match registered {
            Ok(id) => ids.push(id),
            Err(error) => {
                unregister_tools(link, &ids);
                return Err(error);
            }
        }
    }
    Ok(ids)
}

/// Unregisters the registered tool rows.
pub fn unregister_tools(link: &HostLink, ids: &[String]) {
    for id in ids {
        let payload = serde_json::to_vec(&json!({ "id": id })).unwrap_or_default();
        let _ = link.require(tools::SERVICE_NAME, tools::METHOD_UNREGISTER, &payload);
    }
}

/// Adds all three tools to one Agent's visible set (dsh `add`).
pub fn activate_agent(backend: &dyn Backend, agent: &str) {
    let names: Vec<String> = DOCUMENT_TOOL_NAMES
        .iter()
        .map(|name| (*name).to_owned())
        .collect();
    if let Err(error) = backend.set_agent_tools(agent, TOOL_SOURCE, &names) {
        eprintln!("fr-tool-document: could not add Office tools to agent {agent:?}: {error}");
    }
}

/// Restores the tools for one Agent whose latest request header declares an
/// Office tool (dsh `restore`).
pub fn restore_agent(backend: &dyn Backend, agent: &str) {
    let Ok(tools) = backend.request_header_tools(agent) else {
        return;
    };
    if tools
        .iter()
        .any(|name| DECLARED_TOOL_NAMES.contains(&name.as_str()))
    {
        activate_agent(backend, agent);
    }
}

/// Restores every live Agent at plugin load (Agents created before this
/// plugin loaded receive no creation event).
pub fn restore_live_agents(backend: &dyn Backend) {
    let Ok(agents) = backend.live_agents() else {
        return;
    };
    for agent in agents {
        restore_agent(backend, &agent);
    }
}

/// Handles one authoritative `tools/result` notification: a successful
/// `skill` call for a configured activation skill admits the three tools
/// (dsh `tools/result` listener).
pub fn on_tools_result(backend: &dyn Backend, config: &Config, payload: &[u8]) {
    let Ok(value) = serde_json::from_slice::<Value>(payload) else {
        return;
    };
    let Some(call) = value.get("call") else {
        return;
    };
    if call.get("name").and_then(Value::as_str) != Some("skill") {
        return;
    }
    if value
        .pointer("/result/kind")
        .and_then(Value::as_str)
        .is_some_and(|kind| kind == "failure")
    {
        return;
    }
    let Some(agent) = call.get("agent").and_then(Value::as_str) else {
        return;
    };
    let Some(name) = call.pointer("/arguments/name").and_then(Value::as_str) else {
        return;
    };
    if config.activation_skills.iter().any(|skill| skill == name) {
        activate_agent(backend, agent);
    }
}

/// Handles one `session/event` crossing: a direct user skill invocation
/// (`user/message` with source `skill-invocation`) admits the three tools
/// (dsh `session/event` listener).
pub fn on_session_event(backend: &dyn Backend, config: &Config, payload: &[u8]) {
    let Ok(value) = serde_json::from_slice::<Value>(payload) else {
        return;
    };
    let Some(session) = value.get("sessionId").and_then(Value::as_str) else {
        return;
    };
    let Some(event) = value.get("event") else {
        return;
    };
    if event.get("type").and_then(Value::as_str) != Some("user/message") {
        return;
    }
    let source = event.pointer("/data/source");
    if source
        .and_then(|source| source.get("kind"))
        .and_then(Value::as_str)
        != Some("skill-invocation")
    {
        return;
    }
    let Some(name) = source
        .and_then(|source| source.get("name"))
        .and_then(Value::as_str)
    else {
        return;
    };
    if config.activation_skills.iter().any(|skill| skill == name) {
        activate_agent(backend, session);
    }
}

/// Handles one `agent/created` crossing: restores tools when the session's
/// request header declares an Office tool.
pub fn on_agent_created(backend: &dyn Backend, payload: &[u8]) {
    let Ok(value) = serde_json::from_slice::<Value>(payload) else {
        return;
    };
    let Some(session) = value.get("sessionId").and_then(Value::as_str) else {
        return;
    };
    restore_agent(backend, session);
}
