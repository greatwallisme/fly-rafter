// Rust guideline compliant 2026-11-07
//! The hub's wire shapes: payload documents, the reply envelopes, and
//! the three resource tool registration documents.
//!
//! The service face constants (name, method selectors, the bus event)
//! stay single-sourced in [`fr_wire::services::mcp_resources`]; this
//! module owns only the hub-local documents that cross the dylib
//! boundary as JSON bytes.

use serde_json::{Value, json};

use crate::face;

/// The plugin name the loader diagnostics carry.
pub const PLUGIN_NAME: &str = "fr-mcp-resources";
/// The provided service name (re-exported for the shell modules).
pub const SERVICE_NAME: &str = face::SERVICE_NAME;
/// The face metadata selector.
pub const METHOD_DESCRIBE: u32 = face::METHOD_DESCRIBE;
/// The server announcement selector.
pub const METHOD_REGISTER: u32 = face::METHOD_REGISTER;
/// The server withdrawal selector.
pub const METHOD_UNREGISTER: u32 = face::METHOD_UNREGISTER;
/// The three tools' body endpoint selector.
pub const METHOD_REQUEST: u32 = face::METHOD_REQUEST;
/// The prompt-section text provider selector.
pub const METHOD_SECTION_TEXT: u32 = face::METHOD_SECTION_TEXT;
/// The three tools' render endpoint selector.
pub const METHOD_RENDER: u32 = face::METHOD_RENDER;
/// The read-only visible-server-list selector.
pub const METHOD_LIST_SERVERS: u32 = face::METHOD_LIST_SERVERS;

/// The waterfall bus event carrying one resource request (re-exported).
pub const EVENT_RESOURCES_REQUEST: &str = face::EVENT_RESOURCES_REQUEST;
/// The waterfall bus event carrying one tool body/render route.
pub const EVENT_TOOLS_ROUTE: &str = face::EVENT_TOOLS_ROUTE;
/// The first dynamically allocated tool-routing method.
pub const METHOD_TOOL_ROUTE_BASE: u32 = face::METHOD_TOOL_ROUTE_BASE;
/// The endpoint kind labels the routing frame carries (re-exported so
/// both connection shells classify against the same vocabulary).
pub use fr_wire::services::McpRouteKind;

/// The verbatim duplicate-server refusal (dsh index.ts:170-172).
#[must_use]
pub fn duplicate_server_error(server: &str) -> String {
    format!(
        "mcp-client: serverName \"{server}\" is already in use by another mcp-client instance — pick a unique serverName in cordis.yml"
    )
}

/// The verbatim unknown-server refusal (dsh mcp-resources/index.ts:127).
#[must_use]
pub fn unavailable_server_error(server: &str) -> String {
    format!("MCP resource server \"{server}\" is unavailable in this agent's scope")
}

/// The resource-request document the tools' body endpoint answers with
/// (`{"ok": true, "value": ...}` or `{"ok": false, "error": <text>}`),
/// shared with the connection core so both sides decode one shape.
pub use fr_wire::mcp::ReplyEnvelope;

/// The sorted server list rendered into the prompt section (dsh
/// `JSON.stringify(names)` spelling: compact, no spaces).
#[must_use]
pub fn server_list_json(servers: &[String]) -> String {
    serde_json::to_string(servers).unwrap_or_else(|_| "[]".to_owned())
}

/// The verbatim `mcp-resource-servers` section text; empty when no
/// server is visible (dsh mcp-resources/index.ts:75-83).
#[must_use]
pub fn resource_servers_section(servers: &[String]) -> String {
    if servers.is_empty() {
        return String::new();
    }
    format!(
        "## MCP resource servers\n\nUse list_mcp_resources, list_mcp_resource_templates, or read_mcp_resource with one of these names as the server argument: {}.",
        server_list_json(servers)
    )
}

/// The shared `server`/`cursor` parameter schema (dsh tools.ts:15-18,
/// compiled by `defineTool` into a root object JSON Schema).
#[must_use]
pub fn list_parameters() -> Value {
    json!({
        "type": "object",
        "properties": {
            "server": {
                "type": "string",
                "description": "Configured MCP server name.",
            },
            "cursor": {
                "type": "string",
                "description": "Continuation cursor returned by this server.",
            },
        },
        "required": ["server"],
    })
}

/// The `read_mcp_resource` parameter schema (dsh tools.ts:54-58,
/// compiled by `defineTool` into a root object JSON Schema).
#[must_use]
pub fn read_parameters() -> Value {
    json!({
        "type": "object",
        "properties": {
            "server": {
                "type": "string",
                "description": "Configured MCP server name.",
            },
            "uri": {
                "type": "string",
                "description": "Resource URI to read. Use a listed URI or an expanded resource template.",
            },
        },
        "required": ["server", "uri"],
    })
}

/// The free-form JSON output contract (the dsh `{type: 'json'}` DSL
/// answer; the fr schema subset's empty-object any spelling).
#[must_use]
pub fn output_schema() -> Value {
    json!({})
}

/// One resource tool's registration document (the fr-tools wire
/// register face; both endpoints point back at this artifact's own
/// service, the fr-tools-builtin judgment).
///
/// The document shape is shared with the connection core; these tools
/// carry no `projectContent` endpoint and advertise the free-form JSON
/// output contract.
#[must_use]
pub fn tool_registration(name: &str, description: &str, parameters: &Value) -> Value {
    let endpoint = |method: u32| fr_wire::mcp::Endpoint {
        service: SERVICE_NAME,
        method,
    };
    fr_wire::mcp::tool_registration(
        name,
        description,
        parameters,
        &output_schema(),
        endpoint(METHOD_REQUEST),
        endpoint(METHOD_RENDER),
        None,
        false,
    )
}

/// The three resource tool registrations in dsh declaration order
/// (list, templates, read — dsh tools.ts:31-61).
#[must_use]
pub fn tool_registrations() -> Vec<Value> {
    vec![
        tool_registration(
            "list_mcp_resources",
            "List resources available from an MCP server.",
            &list_parameters(),
        ),
        tool_registration(
            "list_mcp_resource_templates",
            "List parameterized resource URI templates from an MCP server.",
            &list_parameters(),
        ),
        tool_registration(
            "read_mcp_resource",
            "Read an MCP resource by URI from the named server. Use a listed URI or an expanded resource template.",
            &read_parameters(),
        ),
    ]
}

/// The `mcp-resource-servers` prompt section registration document
/// (order `MCP_SERVERS` 3100, non-interpolated, endpoint text provider).
#[must_use]
pub fn section_registration() -> Value {
    json!({
        "name": "mcp-resource-servers",
        "order": 3100.0,
        "text": {
            "textProvider": {
                "service": SERVICE_NAME,
                "method": METHOD_SECTION_TEXT,
            },
        },
        "interpolate": false,
    })
}

#[cfg(test)]
mod tests {
    use super::{list_parameters, read_parameters, tool_registrations};
    use serde_json::json;

    #[test]
    fn resource_tool_parameters_are_root_object_json_schemas() {
        let list = list_parameters();
        assert_eq!(list["type"], "object");
        assert_eq!(list["required"], json!(["server"]));
        assert_eq!(list["properties"]["server"]["type"], "string");
        assert_eq!(list["properties"]["cursor"]["type"], "string");
        assert!(list["properties"]["server"].get("required").is_none());

        let read = read_parameters();
        assert_eq!(read["type"], "object");
        assert_eq!(read["required"], json!(["server", "uri"]));
        assert_eq!(read["properties"]["server"]["type"], "string");
        assert_eq!(read["properties"]["uri"]["type"], "string");
        assert!(read["properties"]["uri"].get("required").is_none());

        for registration in tool_registrations() {
            let parameters = &registration["parameters"];
            assert_eq!(
                parameters["type"], "object",
                "{} parameters must be a root object JSON Schema",
                registration["name"]
            );
            assert!(
                parameters["properties"].is_object(),
                "{} parameters must carry a properties object",
                registration["name"]
            );
        }
    }
}
