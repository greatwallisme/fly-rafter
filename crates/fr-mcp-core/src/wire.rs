// Rust guideline compliant 2026-11-07
//! The connection's wire shapes: the `WireBodyReply` union and the tool
//! registration documents.
//!
//! The documents themselves live in [`fr_wire::mcp`] because the resource
//! hub builds the same shapes over the same fr-tools register face; this
//! module only binds the connection's own endpoint triple and advertised
//! output contract to the shared constructors.

pub use fr_wire::mcp::{body_error, body_value};

use fr_wire::mcp::{Endpoint, tool_output_schema, tool_registration as shared_registration};
use fr_wire::services::mcp_resources;
use serde_json::Value;

/// The service name every connection-owned tool endpoint answers on (the
/// hub allocates the methods; the connection serves them).
const SERVICE_NAME: &str = mcp_resources::SERVICE_NAME;

/// One tool's registration document over the fr-tools wire register
/// face; the endpoints ride the hub's dynamically allocated method
/// triple (the multi-instance routing judgment).
#[must_use]
#[expect(
    clippy::too_many_arguments,
    reason = "one parameter per registration field (the shared document constructor)"
)]
pub fn tool_registration(
    name: &str,
    description: &str,
    input_schema: &Value,
    output_schema_supported: bool,
    execute_method: u32,
    render_method: u32,
    project_method: u32,
    defer_loading: bool,
) -> Value {
    let endpoint = |method: u32| Endpoint {
        service: SERVICE_NAME,
        method,
    };
    shared_registration(
        name,
        description,
        input_schema,
        &tool_output_schema(output_schema_supported),
        endpoint(execute_method),
        endpoint(render_method),
        Some(endpoint(project_method)),
        defer_loading,
    )
}
