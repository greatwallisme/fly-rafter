//! The MCP bridge's shared wire documents: the tool-body reply union,
//! the canonical tool output contract, one tool registration document,
//! and the resource reply envelope.
//!
//! The per-server connection plugin (`fr-mcp`) and the resource hub
//! (`fr-mcp-resources`) both build these documents across the dylib
//! boundary. They live here so the two crates pass only their differing
//! fields (the endpoint service/method and the advertised output schema)
//! instead of each owning a copy that can drift (the review's
//! "same service face, two implementations" finding).

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

/// Builds the `WireBodyReply` value arm (`{"value": ...}`).
#[must_use]
pub fn body_value(value: &Value) -> Value {
    json!({ "value": value })
}

/// Builds the `WireBodyReply` error arm (a plain message, no routing
/// code).
#[must_use]
pub fn body_error(message: &str) -> Value {
    json!({ "error": { "message": message } })
}

/// One endpoint reference inside a tool registration document.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Endpoint {
    /// The provided service name the endpoint answers on.
    pub service: &'static str,
    /// The endpoint's method selector.
    pub method: u32,
}

/// The MCP tool's canonical output contract (dsh `tools.ts:250-266`).
///
/// `content` is always required; `structuredContent` is required only
/// when the upstream advertised a supported output schema; no other
/// property is accepted.
#[must_use]
pub fn tool_output_schema(has_structured: bool) -> Value {
    let required: Value = if has_structured {
        json!(["content", "structuredContent"])
    } else {
        json!(["content"])
    };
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
/// face.
///
/// The two callers differ only in `output_schema` (the connection's
/// canonical contract versus the resource tools' free-form JSON), the
/// shared service endpoints, and whether the document carries a
/// `projectContent` endpoint (the connection's staged image projection).
#[must_use]
#[expect(
    clippy::too_many_arguments,
    reason = "one parameter per registration field (the shared document constructor)"
)]
pub fn tool_registration(
    name: &str,
    description: &str,
    parameters: &Value,
    output_schema: &Value,
    execute: Endpoint,
    render: Endpoint,
    project: Option<Endpoint>,
    defer_loading: bool,
) -> Value {
    let mut document = json!({
        "name": name,
        "description": description,
        "parameters": parameters,
        "output": {
            "schema": output_schema,
            "render": { "service": render.service, "method": render.method },
        },
        "execute": { "service": execute.service, "method": execute.method },
    });
    if let Some(project) = project {
        document["projectContent"] = json!({
            "service": project.service,
            "method": project.method,
        });
    }
    if defer_loading {
        document["deferLoading"] = json!(true);
    }
    document
}

/// The resource-request document the tools' body endpoint answers with:
/// `{"ok": true, "value": ...}` or `{"ok": false, "error": <text>}`.
///
/// The hub's dispatcher decodes the connection's answer through this
/// shape, so both sides must agree on it exactly (a drifted field name
/// turns every routed resource reply into "malformed routing reply").
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ReplyEnvelope {
    /// Whether the operation succeeded.
    pub ok: bool,
    /// The protocol result (success only).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub value: Option<Value>,
    /// The verbatim failure text (failure only).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

impl ReplyEnvelope {
    /// One successful envelope.
    #[must_use]
    pub const fn success(value: Value) -> Self {
        Self {
            ok: true,
            value: Some(value),
            error: None,
        }
    }

    /// One failed envelope.
    #[must_use]
    pub const fn failure(error: String) -> Self {
        Self {
            ok: false,
            value: None,
            error: Some(error),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{Endpoint, ReplyEnvelope, body_error, tool_output_schema, tool_registration};
    use serde_json::json;

    #[test]
    fn the_registration_carries_project_content_only_when_asked() {
        let endpoint = Endpoint {
            service: "mcp-resources",
            method: 3,
        };
        let schema = tool_output_schema(false);
        let plain = tool_registration(
            "list_mcp_resources",
            "List resources.",
            &json!({ "server": { "type": "string" } }),
            &json!({}),
            endpoint,
            Endpoint {
                service: "mcp-resources",
                method: 5,
            },
            None,
            false,
        );
        assert_eq!(plain["parameters"]["server"]["type"], "string");
        assert!(plain.get("projectContent").is_none());
        assert_eq!(plain["execute"]["method"], 3);
        assert_eq!(plain["output"]["render"]["method"], 5);

        let projected = tool_registration(
            "t",
            "d",
            &json!({}),
            &schema,
            endpoint,
            endpoint,
            Some(endpoint),
            false,
        );
        assert_eq!(projected["projectContent"]["service"], "mcp-resources");
        assert_eq!(
            projected["output"]["schema"]["required"],
            json!(["content"])
        );
    }

    #[test]
    fn the_structured_output_schema_requires_structured_content() {
        assert_eq!(
            tool_output_schema(true)["required"],
            json!(["content", "structuredContent"])
        );
        assert_eq!(
            tool_output_schema(true)["properties"]["structuredContent"],
            json!({})
        );
        assert!(
            tool_output_schema(false)["properties"]
                .get("structuredContent")
                .is_none()
        );
    }

    #[test]
    fn body_error_uses_the_message_object_arm() {
        assert_eq!(
            body_error("boom"),
            json!({ "error": { "message": "boom" } })
        );
    }

    #[test]
    fn the_reply_envelope_round_trips_both_arms() {
        let success = serde_json::to_value(ReplyEnvelope::success(json!({ "a": 1 })))
            .unwrap_or_else(|error| panic!("success must encode: {error}"));
        assert_eq!(success, json!({ "ok": true, "value": { "a": 1 } }));
        let failure = serde_json::to_value(ReplyEnvelope::failure("bad".to_owned()))
            .unwrap_or_else(|error| panic!("failure must encode: {error}"));
        assert_eq!(failure, json!({ "ok": false, "error": "bad" }));
        let decoded: ReplyEnvelope = serde_json::from_value(failure)
            .unwrap_or_else(|error| panic!("failure must decode: {error}"));
        assert!(!decoded.ok);
        assert_eq!(decoded.error.as_deref(), Some("bad"));
    }
}
