// Rust guideline compliant 2026-12-19
//! Remote sandbox confinement query mapping over the `'ssh'` service.

use std::sync::Arc;

use fr_ssh::protocol::RpcError;
use fr_ssh::schemas::SandboxFacts;
use fr_wire::services::sandbox_ssh as face;
use serde_json::{Value, json};

/// The synchronous helper-operation bridge provider plugins receive from
/// their `'ssh'` service grant.
pub type SshRequester = Arc<dyn Fn(&str, Value, bool) -> Result<Value, RpcError> + Send + Sync>;

/// The fr-owned remote sandbox provider service.
pub struct SshSandboxService {
    requester: SshRequester,
}

impl std::fmt::Debug for SshSandboxService {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SshSandboxService").finish_non_exhaustive()
    }
}

impl SshSandboxService {
    /// Builds the service over one helper requester.
    #[must_use]
    pub fn new(requester: SshRequester) -> Self {
        Self { requester }
    }

    /// Serves one `'sandbox-ssh'` method.
    ///
    /// # Errors
    ///
    /// Returns malformed-fact or helper failures (the caller maps any
    /// failure to its fail-closed `sandbox-unavailable` refusal).
    pub fn serve(&self, method: u32, request: &Value) -> Result<Value, RpcError> {
        match method {
            face::METHOD_DESCRIBE => Ok(json!({
                "plugin": "fr-sandbox-ssh",
                "service": face::SERVICE_NAME,
                "methods": ["describe", "confine"],
            })),
            face::METHOD_CONFINE => {
                let argv = request
                    .get("argv")
                    .cloned()
                    .ok_or_else(|| RpcError::new("sandbox-ssh confine requires argv"))?;
                let policy = request
                    .get("policy")
                    .cloned()
                    .ok_or_else(|| RpcError::new("sandbox-ssh confine requires policy"))?;
                let wire_policy = policy_to_wire(&policy)?;
                let facts = (self.requester)(
                    "sandbox",
                    json!({ "argv": argv, "policy": wire_policy }),
                    false,
                )?;
                let facts: SandboxFacts = serde_json::from_value(facts)
                    .map_err(|error| RpcError::new(format!("sandbox facts: {error}")))?;
                facts.validate().map_err(RpcError::new)?;
                let rules: Vec<Value> = facts
                    .runner_failure_rules
                    .into_iter()
                    .map(|rule| {
                        let leading_line_only = rule.allowed_exit_codes.is_none();
                        let mut value = json!({
                            "fatal_signatures": rule.fatal_signatures,
                            "leading_line_only": leading_line_only,
                        });
                        if let Some(codes) = rule.allowed_exit_codes {
                            value["allowed_exit_codes"] = json!(codes);
                        }
                        if let Some(lines) = rule.informational_lines {
                            value["informational_lines"] = json!(lines);
                        }
                        value
                    })
                    .collect();
                Ok(json!({
                    "argv": facts.argv,
                    "enforcement": facts.enforcement,
                    "denial_signatures": facts.denial_signatures,
                    "runner_failure_rules": rules,
                }))
            }
            other => Err(RpcError::new(format!("unknown sandbox-ssh method {other}"))),
        }
    }
}

fn policy_to_wire(policy: &Value) -> Result<Value, RpcError> {
    let mode = policy
        .get("mode")
        .and_then(Value::as_str)
        .ok_or_else(|| RpcError::new("sandbox-ssh policy requires mode"))?;
    let root = policy
        .get("workspace_root")
        .or_else(|| policy.get("workspaceRoot"))
        .and_then(Value::as_str)
        .ok_or_else(|| RpcError::new("sandbox-ssh policy requires workspace_root"))?;
    let mut wire = json!({ "mode": mode, "workspaceRoot": root });
    if let Some(session) = policy
        .get("session_id")
        .or_else(|| policy.get("sessionId"))
        .and_then(Value::as_str)
    {
        wire["sessionId"] = json!(session);
    }
    Ok(wire)
}
