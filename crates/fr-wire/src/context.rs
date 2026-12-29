//! The assemble-context session reader shared by the runtime-context
//! text endpoints (`sandbox-policy` / `approval` / `working-directory`).
//!
//! dsh reads `context.agent.session`; the fr assemble context carries the
//! id as `sessionId` (the `WireAssembleContext` shape), while direct
//! callers may still pass the legacy string `agent`. Each endpoint used to
//! repeat the same two-step fallback and answered an empty string for a
//! request whose key it did not recognize — a typo or a renamed carrier
//! silently degraded to "no session" instead of failing where the mistake
//! is. One definition keeps the three endpoints agreeing.

use serde_json::Value;

/// Every key the assemble context may carry.
///
/// That is the durable session id (`sessionId`, the `WireAssembleContext`
/// camelCase shape), the dsh `agent` carrier (the facts object
/// `WireAssembleContext` serializes, or the legacy session-id string
/// direct callers still pass), the captured step selection
/// (`modelSelection`), the Session's committed section names
/// (`committedSections`), and the model step whose declared entries the
/// assembly lists (`toolStep`). The set is closed on purpose: a foreign key
/// is a caller bug, and the `fr-system-prompt` context pin test keeps this
/// list equal to the serialized field set.
pub const CONTEXT_KEYS: [&str; 5] = [
    "sessionId",
    "agent",
    "modelSelection",
    "committedSections",
    "toolStep",
];

/// Reads the assembling session's id out of one context payload.
///
/// Returns `Ok(None)` for a genuinely agentless assembly (no context, or
/// only the dsh `agent` facts object without a session id).
///
/// # Errors
///
/// Returns the refusal text for a non-object payload, a key the context
/// shape does not define, or a carrier whose value is not the word it
/// must be.
pub fn context_session(request: &Value) -> Result<Option<String>, String> {
    let Value::Object(map) = request else {
        return if request.is_null() {
            Ok(None)
        } else {
            Err(format!("context payload must be an object, got {request}"))
        };
    };
    for key in map.keys() {
        if !CONTEXT_KEYS.contains(&key.as_str()) {
            return Err(format!(
                "context payload carries an unknown key \"{key}\" (the assemble context carries \
{})",
                CONTEXT_KEYS.join("/")
            ));
        }
    }
    // The canonical carrier wins over the legacy one.
    if let Some(session_id) = map.get("sessionId") {
        return match session_id {
            Value::Null => Ok(None),
            Value::String(id) => Ok(Some(id.clone())),
            other => Err(format!("context sessionId must be a string, got {other}")),
        };
    }
    match map.get("agent") {
        // The dsh `context.agent` facts object carries no session id; the
        // legacy string form is the pre-`sessionId` carrier.
        None | Some(Value::Null | Value::Object(_)) => Ok(None),
        Some(Value::String(id)) => Ok(Some(id.clone())),
        Some(other) => Err(format!(
            "context agent must be a session id string or the agent facts object, got {other}"
        )),
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    #[test]
    fn the_canonical_carrier_wins_and_absent_context_reads_agentless() {
        assert_eq!(super::context_session(&json!(null)).expect("null"), None);
        assert_eq!(super::context_session(&json!({})).expect("empty"), None);
        assert_eq!(
            super::context_session(&json!({ "agent": { "provider": "p", "model": "m" } }))
                .expect("facts only"),
            None,
            "the facts object carries no session id"
        );
        assert_eq!(
            super::context_session(&json!({ "sessionId": "s1" })).expect("canonical"),
            Some("s1".to_owned())
        );
        assert_eq!(
            super::context_session(&json!({ "agent": "legacy" })).expect("legacy"),
            Some("legacy".to_owned())
        );
        assert_eq!(
            super::context_session(&json!({ "sessionId": "s1", "agent": "legacy" })).expect("both"),
            Some("s1".to_owned())
        );
    }

    #[test]
    fn an_unknown_key_or_wrong_value_refuses_instead_of_reading_agentless() {
        let error = super::context_session(&json!({ "environment": "x" })).expect_err("unknown");
        assert!(error.contains("unknown key \"environment\""), "{error}");
        let error = super::context_session(&json!({ "sessionId": 7 })).expect_err("bad id");
        assert!(error.contains("sessionId must be a string"), "{error}");
        let error = super::context_session(&json!({ "agent": 7 })).expect_err("bad agent");
        assert!(
            error.contains("agent must be a session id string"),
            "{error}"
        );
        let error = super::context_session(&json!("s1")).expect_err("not an object");
        assert!(error.contains("must be an object"), "{error}");
    }
}

// Rust guideline compliant 2026-10-23
