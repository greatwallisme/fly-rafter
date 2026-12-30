// Rust guideline compliant 2026-12-30
//! The session access-resource reader (the gateway's `resources` face
//! for session-scoped methods).

use serde_json::{Value, json};

use super::session_id_of_address;

/// Reads the session id one session-scoped call addresses.
///
/// This is the gateway's `resources` reader face (`webApi#session-resource`): the
/// payload is `{args:[<args doc>]}`, the answer `{resources:[<sessionId>]}` or an
/// empty list when the call names no session (so the gateway refuses
/// `resource-invalid` rather than judging against `global`).
#[must_use]
pub fn session_resource(args: &[Value]) -> Value {
    let addressed = args.first().and_then(|args| {
        args.get("address")
            .and_then(|address| session_id_of_address(Some(address)))
            .or_else(|| {
                args.get("sessionId")
                    .and_then(Value::as_str)
                    .filter(|id| !id.is_empty())
                    .map(str::to_owned)
            })
            // The interaction/aux lookup field (the dsh `lookup: agent` wire
            // name) contributes the same session resource kind.
            .or_else(|| {
                args.get("agentId")
                    .and_then(Value::as_str)
                    .filter(|id| !id.is_empty())
                    .map(str::to_owned)
            })
            // The workspaceFiles scope lookup field (the dsh 0.4
            // `lookup: workspaceFileScope` wire name is `workspaceFileScopeId`).
            .or_else(|| {
                args.get("workspaceFileScopeId")
                    .and_then(Value::as_str)
                    .filter(|id| !id.is_empty())
                    .map(str::to_owned)
            })
            // The fr office render adapter still carries the W4-a nested
            // scope object (`workspaceFileScope.sessionId`).
            .or_else(|| {
                args.get("workspaceFileScope")
                    .and_then(|scope| scope.get("sessionId"))
                    .and_then(Value::as_str)
                    .filter(|id| !id.is_empty())
                    .map(str::to_owned)
            })
    });
    json!({ "resources": addressed.map(|id| vec![id]).unwrap_or_default() })
}
