// Rust guideline compliant 2026-11-06
//! The external-provider face of the `subagents` service (the M3 ACP
//! bridge): provider registration, descendant drain, and settlement.

use std::sync::{Arc, Mutex};

use serde_json::{Value, json};

use super::{ShellState, error_text, require_json};
use crate::domain::SubagentError;
use crate::manager::{Capabilities, ExternalRun, Provider, StartFn};

impl ShellState {
    /// Registers one out-of-process provider (the M3 ACP bridge): the
    /// provider plugin's own face offers `start` and `stop`, and its
    /// settle event carries the result back.
    pub(super) fn register_external(&self, request: &Value) -> Result<Value, String> {
        let name = request
            .get("name")
            .and_then(Value::as_str)
            .ok_or_else(|| "register-external payload requires name".to_owned())?;
        let service = request
            .get("service")
            .and_then(Value::as_str)
            .ok_or_else(|| "register-external payload requires service".to_owned())?;
        let capabilities = request
            .get("capabilities")
            .ok_or_else(|| "register-external payload requires capabilities".to_owned())?;
        let capabilities = Capabilities {
            agent_options: capabilities
                .get("agentOptions")
                .and_then(Value::as_bool)
                .unwrap_or(false),
            agent_preset: capabilities
                .get("agentPreset")
                .and_then(Value::as_bool)
                .unwrap_or(false),
            output_schema: capabilities
                .get("outputSchema")
                .and_then(Value::as_bool)
                .unwrap_or(false),
            depth_limit: capabilities
                .get("depthLimit")
                .and_then(Value::as_bool)
                .unwrap_or(false),
        };
        let inherits = request
            .get("inheritsParentContext")
            .and_then(Value::as_bool)
            .unwrap_or(false);
        let outbound = self.outbound;
        let start_service = service.to_owned();
        let start: StartFn = Arc::new(move |payload: Value| {
            let reply = require_json(
                outbound,
                &start_service,
                fr_wire::services::subagent_external::METHOD_START,
                &payload,
            )
            .map_err(|error| SubagentError::new("PROVIDER_START_FAILED", error))?;
            let run_id = reply
                .get("runId")
                .and_then(Value::as_str)
                .ok_or_else(|| {
                    SubagentError::new("PROVIDER_PROTOCOL", "external provider reply lacks runId")
                })?
                .to_owned();
            let stop_outbound = outbound;
            let stop_service = start_service.clone();
            let stop_run_id = run_id.clone();
            let stop = Arc::new(move |cause: &Value| {
                let _ = require_json(
                    stop_outbound,
                    &stop_service,
                    fr_wire::services::subagent_external::METHOD_STOP,
                    &json!({ "runId": stop_run_id, "cause": cause }),
                );
            });
            Ok(ExternalRun {
                run_id,
                result: Arc::new(Mutex::new(None)),
                stop,
            })
        });
        // The mount-time depth gate (dsh `assertSubagentProviderConfiguration`):
        // the tool-bound provider must enforce a numeric cap unless the row
        // declares `max-depth: provider-managed`.
        if name == self.default_provider {
            crate::tools::assert_provider_configuration(
                name,
                capabilities,
                self.tool_depth,
                self.runtime.manager.config().max_depth,
                self.runtime.model_selection_enabled(),
                crate::model_selection::has_configured_llm_selection(&self.agent_options),
            )?;
        }
        self.runtime
            .manager
            .register_provider(Provider::external(
                name.to_owned(),
                capabilities,
                inherits,
                start,
            ))
            .map_err(|error| error_text(&error))?;
        Ok(json!({}))
    }

    /// Disposes every descendant of the given roots child-first (the M3
    /// ACP close drain).
    pub(super) fn drain_descendants(&self, request: &Value) -> Result<Value, String> {
        let roots: Vec<String> = request
            .get("sessionIds")
            .and_then(Value::as_array)
            .map(|ids| {
                ids.iter()
                    .filter_map(Value::as_str)
                    .map(str::to_owned)
                    .collect()
            })
            .unwrap_or_default();
        self.runtime
            .manager
            .drain_descendants(&roots)
            .map_err(|error| error_text(&error))?;
        Ok(json!({}))
    }

    /// Applies one external provider settlement event (the M3 ACP
    /// bridge): decodes the result and settles the matching activation.
    pub(super) fn on_external_settled(&self, payload: &[u8]) {
        let Ok(value) = serde_json::from_slice::<Value>(payload) else {
            return;
        };
        let Some(run_id) = value.get("runId").and_then(Value::as_str) else {
            return;
        };
        let Some(result) = value.get("result") else {
            return;
        };
        let Some(stop_reason) = result
            .get("stopReason")
            .and_then(Value::as_str)
            .map(crate::domain::StopReason::from_wire)
        else {
            return;
        };
        let settled = crate::domain::SubagentResult {
            output: result
                .get("output")
                .and_then(Value::as_array)
                .cloned()
                .unwrap_or_default(),
            structured: result.get("structured").cloned(),
            stop_reason,
            diagnostic: result
                .get("diagnostic")
                .and_then(Value::as_str)
                .map(str::to_owned),
        };
        let _settled = self.runtime.manager.external_settled(run_id, settled);
    }
}
