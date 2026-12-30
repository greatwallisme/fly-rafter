// Rust guideline compliant 2026-12-19
//! Helper-side confinement queries: the helper's own host platform chain
//! (dsh `sandbox-local` on the remote machine) wraps argv and reports its
//! enforcement facts over the authenticated RPC.

use fr_sandbox::provider::{
    ConfineFailure, LocalSandboxProvider, ProviderConfig, SandboxInternals,
};
use fr_sandbox::seam::{ConfinedMode, SandboxPolicy};
use fr_ssh::protocol::RpcError;
use fr_ssh::schemas::{Policy, RunnerFailureRule, SandboxFacts};
use serde_json::Value;

use crate::fs_ops::HelperFs;

/// The helper's local sandbox provider.
pub struct HelperSandbox {
    provider: LocalSandboxProvider,
}

impl std::fmt::Debug for HelperSandbox {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("HelperSandbox").finish_non_exhaustive()
    }
}

impl HelperSandbox {
    /// Builds the local provider over the default provider config.
    ///
    /// # Errors
    ///
    /// Returns the configuration validation refusal.
    pub fn new() -> Result<Self, String> {
        let provider =
            LocalSandboxProvider::new(&ProviderConfig::default(), SandboxInternals::default())?;
        Ok(Self { provider })
    }

    /// Serves the `sandbox` helper operation.
    ///
    /// # Errors
    ///
    /// Returns the shape refusal or the fail-closed confinement failure.
    pub fn handle(&self, params: &Value, fs: &HelperFs) -> Result<Value, RpcError> {
        let Some(argv_value) = params.get("argv") else {
            return Err(RpcError::new("sandbox requires argv"));
        };
        let argv: Vec<String> = serde_json::from_value(argv_value.clone())
            .map_err(|error| RpcError::new(format!("sandbox argv: {error}")))?;
        if argv.is_empty() {
            return Err(RpcError::new("sandbox argv must not be empty"));
        }
        let policy_value = params
            .get("policy")
            .ok_or_else(|| RpcError::new("sandbox requires policy"))?;
        let policy: Policy = serde_json::from_value(policy_value.clone())
            .map_err(|error| RpcError::new(format!("sandbox policy: {error}")))?;
        policy.validate().map_err(RpcError::new)?;
        if policy.mode == "danger-full-access" {
            return Err(RpcError::new(
                "Unconfined argv does not need a sandbox wrapper",
            ));
        }
        let mode = ConfinedMode::parse(&policy.mode)
            .ok_or_else(|| RpcError::new("sandbox mode is not confinable"))?;
        let workspace_root = fs.resolve_path(&policy.workspace_root, None)?;
        let mut additional = Vec::new();
        for root in policy.additional_writable_roots.unwrap_or_default() {
            additional.push(fs.resolve_path(&root, None)?);
        }
        let policy = SandboxPolicy {
            mode,
            workspace_root,
            session_id: policy.session_id,
            additional_writable_roots: if additional.is_empty() {
                None
            } else {
                Some(additional)
            },
        };
        let confined = self
            .provider
            .confine(&argv, &policy)
            .map_err(|failure| match failure {
                ConfineFailure::Unavailable(error) => RpcError::new(error.to_string()),
                ConfineFailure::Unsupported(text) => RpcError::new(text),
            })?;
        let facts = SandboxFacts {
            argv: confined.argv,
            enforcement: confined.enforcement.as_str().to_owned(),
            denial_signatures: confined.denial_signatures,
            runner_failure_rules: confined
                .runner_failure_rules
                .into_iter()
                .map(|rule| RunnerFailureRule {
                    allowed_exit_codes: rule.allowed_exit_codes,
                    fatal_signatures: rule.fatal_signatures,
                    informational_lines: rule.informational_lines,
                })
                .collect(),
        };
        serde_json::to_value(facts)
            .map_err(|error| RpcError::new(format!("sandbox facts encode failed: {error}")))
    }
}
