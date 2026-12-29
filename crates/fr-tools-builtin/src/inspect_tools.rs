// Rust guideline compliant 2026-12-29
//! The Cordis inspect tool (dsh `tool-cordis` `cordis_inspect`): the
//! read-only runtime API discovery tool over the inspect registry.
//!
//! The fr registry is the Q16f-B honest face: an empty provider table
//! that never fabricates entries, so the directory always reports no
//! providers and a `query` always refuses through the dsh
//! not-registered texts.

use std::collections::BTreeMap;

use serde_json::{Value, json};

use crate::tools::BodyError;

/// The `cordis_inspect` tool description (dsh 0.4.0 catalog-verbatim).
pub const CORDIS_INSPECT_DESCRIPTION: &str = "Inspect runtime APIs before writing or configuring plugins. Omit query to discover providers, methods, and input schemas; then query an exact entry from that directory. Read-only: cannot invoke business Service methods or modify the runtime. Client queries require a connected page.";

/// The `cordis_inspect` `query.platform` description (dsh 0.4.0
/// catalog-verbatim).
pub const CORDIS_INSPECT_PLATFORM_TEXT: &str = "Provider platform.";

/// The `cordis_inspect` `query.provider` description (dsh 0.4.0
/// catalog-verbatim).
pub const CORDIS_INSPECT_PROVIDER_TEXT: &str = "Provider ID from the directory.";

/// The `cordis_inspect` `query.method` description (dsh 0.4.0
/// catalog-verbatim).
pub const CORDIS_INSPECT_METHOD_TEXT: &str = "Method name from the directory.";

/// The `cordis_inspect` `query.input` description (dsh 0.4.0
/// catalog-verbatim).
pub const CORDIS_INSPECT_INPUT_TEXT: &str = "Arguments matching the method's input schema.";

/// The baked gate for the inspect tool (the dsh web-app composition's
/// `tool-cordis` row; the Q16f-B base-bundle-off ruling).
///
/// The 2026-11-29 preset-mode slice flips the gate on: the cordis
/// preset's row is now honored by the preset executor's allow table, so
/// the tool registers globally and the preset restriction masks it for
/// non-cordis sessions (the dsh per-session face via the fr restriction
/// mechanism). The honest empty-registry semantics stay unchanged
/// (PRD 19.2 条 27).
pub const BAKED_CORDIS_INSPECT: bool = true;

/// The inspect registry (dsh `cordisInspect`): the provider table
/// keyed by manifest id. The fr composition registers no providers in
/// M1, so the table stays empty and every lookup refuses honestly.
#[derive(Debug, Default)]
pub struct InspectRegistry {
    providers: BTreeMap<String, Value>,
}

impl InspectRegistry {
    /// The empty registry (the M1 honest face).
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Lists the registered provider manifests (dsh `list`): the
    /// id-ordered snapshot; empty in the fr composition.
    #[must_use]
    pub fn list(&self) -> Vec<Value> {
        self.providers.values().cloned().collect()
    }

    /// Runs one declared query (dsh `query`): the platform fork with
    /// the provider lookup first, exactly the dsh control flow — the
    /// empty table makes both arms refuse through the not-registered
    /// texts.
    ///
    /// # Errors
    ///
    /// The dsh not-registered refusal for the requested platform.
    pub fn query(
        &self,
        platform: &str,
        provider: &str,
        _method: &str,
        _input: Option<&Value>,
        _agent: &str,
    ) -> Result<Value, BodyError> {
        let missing = match platform {
            "host" => format!("Host Cordis inspect provider \"{provider}\" is not registered"),
            _ => format!("Client Cordis inspect provider \"{provider}\" is not registered"),
        };
        Err(BodyError::plain(missing))
    }
}

/// One validated `cordis_inspect` query target.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InspectQuery {
    /// Provider platform (`host` or `client`).
    pub platform: String,
    /// Provider ID from the directory.
    pub provider: String,
    /// Method name from the directory.
    pub method: String,
    /// Arguments matching the method's input schema.
    pub input: Option<Value>,
}

/// Parses the `cordis_inspect` arguments (the dsh `query` optional
/// object row: the body stand-in for the schema validation).
///
/// # Errors
///
/// The non-object or field-shape refusals.
pub fn parse_args(arguments: &Value) -> Result<Option<InspectQuery>, BodyError> {
    if !arguments.is_object() {
        return Err(BodyError::plain("arguments must be an object"));
    }
    let Some(query) = arguments.get("query").filter(|value| !value.is_null()) else {
        return Ok(None);
    };
    if !query.is_object() {
        return Err(BodyError::plain("query must be an object"));
    }
    let platform = query
        .get("platform")
        .and_then(Value::as_str)
        .ok_or_else(|| BodyError::plain("platform must be a string in {host, client}"))?;
    if platform != "host" && platform != "client" {
        return Err(BodyError::plain(
            "platform must be a string in {host, client}",
        ));
    }
    let provider = query
        .get("provider")
        .and_then(Value::as_str)
        .ok_or_else(|| BodyError::plain("provider must be a string"))?;
    let method = query
        .get("method")
        .and_then(Value::as_str)
        .ok_or_else(|| BodyError::plain("method must be a string"))?;
    Ok(Some(InspectQuery {
        platform: platform.to_owned(),
        provider: provider.to_owned(),
        method: method.to_owned(),
        input: query.get("input").cloned(),
    }))
}

/// Executes the `cordis_inspect` call (the dsh `execute`): the provider
/// directory without a query, or the agent-gated platform query.
///
/// # Errors
///
/// The argument refusals, the missing-agent refusal, or the dsh
/// not-registered refusal.
pub fn execute(
    registry: &InspectRegistry,
    arguments: &Value,
    agent: Option<&str>,
) -> Result<Value, BodyError> {
    let Some(query) = parse_args(arguments)? else {
        return Ok(json!({ "providers": registry.list() }));
    };
    let Some(agent) = agent else {
        return Err(BodyError::plain(
            "Cordis inspection requires an Agent-backed session",
        ));
    };
    let data = registry.query(
        &query.platform,
        &query.provider,
        &query.method,
        query.input.as_ref(),
        agent,
    )?;
    Ok(json!({
        "platform": query.platform,
        "provider": query.provider,
        "method": query.method,
        "data": data,
    }))
}

/// Renders one output value (the dsh `output.render`: one text block
/// carrying the pretty JSON).
#[must_use]
pub fn render(_args: &Value, value: &Value) -> Value {
    let text = serde_json::to_string_pretty(value).unwrap_or_default();
    serde_json::json!([{ "type": "text", "text": text }])
}

/// The `cordis_inspect` pending-call presentation (dsh
/// `presentInspectCall`).
#[must_use]
pub fn present_call(arguments: &Value) -> Value {
    let query = arguments.get("query").filter(|value| !value.is_null());
    let title = query.map_or_else(
        || "List Cordis Inspect Providers".to_owned(),
        |query| {
            let platform = query
                .get("platform")
                .and_then(Value::as_str)
                .unwrap_or_default();
            let provider = query
                .get("provider")
                .and_then(Value::as_str)
                .unwrap_or_default();
            let method = query
                .get("method")
                .and_then(Value::as_str)
                .unwrap_or_default();
            format!("Query Cordis {platform} {provider}.{method}")
        },
    );
    json!({
        "card": "generic",
        "kind": "read",
        "title": title,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The empty registry reports no providers and both query arms
    /// refuse through the dsh not-registered texts.
    #[test]
    fn registry_stays_empty_and_refuses_honestly() {
        let registry = InspectRegistry::new();
        assert_eq!(registry.list(), Vec::<Value>::new());
        assert_eq!(
            registry
                .query("host", "acme.widgets", "schema", None, "agent-1")
                .unwrap_err()
                .message,
            "Host Cordis inspect provider \"acme.widgets\" is not registered"
        );
        assert_eq!(
            registry
                .query("client", "acme.widgets", "schema", None, "agent-1")
                .unwrap_err()
                .message,
            "Client Cordis inspect provider \"acme.widgets\" is not registered"
        );
    }

    /// The no-query execution returns the honest empty directory without
    /// requiring an agent.
    #[test]
    fn execute_returns_the_empty_directory_without_query() {
        let registry = InspectRegistry::new();
        let value = execute(&registry, &json!({}), None).expect("list");
        assert_eq!(value, serde_json::json!({ "providers": [] }));
        let refused = execute(&registry, &json!([1]), None).unwrap_err();
        assert_eq!(refused.message, "arguments must be an object");
        let refused = execute(&registry, &json!({ "query": "host" }), None).unwrap_err();
        assert_eq!(refused.message, "query must be an object");
    }

    /// The query execution wraps the refusal through the result
    /// envelope (the dsh execute shape: platform/provider/method echo
    /// on success only).
    #[test]
    fn execute_refuses_when_the_provider_is_unknown() {
        let registry = InspectRegistry::new();
        let arguments = json!({
            "query": { "platform": "host", "provider": "tools", "method": "schema" },
        });
        let error = execute(&registry, &arguments, Some("agent-1")).unwrap_err();
        assert_eq!(
            error.message,
            "Host Cordis inspect provider \"tools\" is not registered"
        );
        // The missing-agent refusal.
        let error = execute(&registry, &arguments, None).unwrap_err();
        assert_eq!(
            error.message,
            "Cordis inspection requires an Agent-backed session"
        );
    }

    /// The query parse legs pin the schema rows' runtime stand-ins (the
    /// enum gate, the required names, and the optional input pass-through).
    #[test]
    fn parse_args_pins_the_rows() {
        let arguments = json!({
            "query": {
                "platform": "client",
                "provider": "p",
                "method": "m",
                "input": { "x": 1 },
            },
        });
        let query = parse_args(&arguments).expect("query args").expect("query");
        assert_eq!(query.platform, "client");
        assert_eq!(query.provider, "p");
        assert_eq!(query.method, "m");
        assert_eq!(query.input, Some(serde_json::json!({ "x": 1 })));
        assert_eq!(parse_args(&json!({})).expect("absent"), None);
        for broken in [
            serde_json::json!({ "query": { "platform": 42, "provider": "p", "method": "m" } }),
            serde_json::json!({ "query": { "platform": "edge", "provider": "p", "method": "m" } }),
            serde_json::json!({ "query": { "platform": "host", "method": "m" } }),
            serde_json::json!({ "query": { "platform": "host", "provider": "p" } }),
            serde_json::json!([1]),
        ] {
            assert!(parse_args(&broken).is_err(), "refused: {broken}");
            assert!(
                execute(&InspectRegistry::new(), &broken, Some("a")).is_err(),
                "refused: {broken}"
            );
        }
    }

    /// The pending-call presentation switches on the query presence.
    #[test]
    fn present_call_switches_on_the_query_presence() {
        assert_eq!(
            present_call(&json!({})),
            json!({ "card": "generic", "kind": "read", "title": "List Cordis Inspect Providers" })
        );
        assert_eq!(
            present_call(&json!({
                "query": { "platform": "host", "provider": "tools", "method": "schema" },
            })),
            json!({ "card": "generic", "kind": "read", "title": "Query Cordis host tools.schema" })
        );
    }
}
