// Rust guideline compliant 2026-11-07
//! The connection's wire shapes: the tool registration documents, the
//! content-projection vocabulary, and the `WireBodyReply` union.

use serde_json::{Value, json};

/// The plugin name the loader diagnostics carry.
pub const PLUGIN_NAME: &str = "fr-mcp";
/// The tool-routing event listen id (descriptor `listen` map).
pub const LISTEN_ID_TOOLS_ROUTE: u32 = 1;
/// The resource-routing event listen id.
pub const LISTEN_ID_RESOURCES_REQUEST: u32 = 2;

/// Builds the `WireBodyReply` value arm.
#[must_use]
pub fn body_value(value: &Value) -> Value {
    json!({ "value": value })
}

/// Builds the `WireBodyReply` error arm (plain message, no routing code).
#[must_use]
pub fn body_error(message: &str) -> Value {
    json!({ "error": { "message": message } })
}

/// The MCP tool's canonical output contract (dsh `tools.ts:250-266`).
#[must_use]
pub fn tool_output_schema(has_structured: bool) -> Value {
    let required: Value = if has_structured {
        json!(["content", "structuredContent"])
    } else {
        json!(["content"])
    };
    // The structuredContent property rides only the structured arm
    // (dsh spreads it in with the advertised schema; the registry owns
    // the vocabulary validation, here the property is the any-schema).
    let mut properties = json!({
        "content": { "type": "array", "items": {} },
    });
    if has_structured {
        properties["structuredContent"] = json!({});
    }
    json!({
        "type": "object",
        "properties": properties,
        "required": required,
        "additionalProperties": false,
    })
}

/// One tool's registration document over the fr-tools wire register
/// face; the endpoints ride the hub's dynamically allocated method
/// triple (the multi-instance routing judgment).
#[must_use]
pub fn tool_registration(
    name: &str,
    description: &str,
    input_schema: &Value,
    output_schema_supported: bool,
    execute_method: u32,
    render_method: u32,
    project_method: u32,
) -> Value {
    json!({
        "name": name,
        "description": description,
        "parameters": input_schema,
        "output": {
            "schema": tool_output_schema(output_schema_supported),
            "render": {
                "service": fr_wire::services::mcp_resources::SERVICE_NAME,
                "method": render_method,
            },
        },
        "execute": {
            "service": fr_wire::services::mcp_resources::SERVICE_NAME,
            "method": execute_method,
        },
        "projectContent": {
            "service": fr_wire::services::mcp_resources::SERVICE_NAME,
            "method": project_method,
        },
    })
}
