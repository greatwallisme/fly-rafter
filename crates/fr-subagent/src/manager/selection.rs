// Rust guideline compliant 2026-12-30
//! The child model-selection manager face (dsh `selectModel` /
//! `recordSelection` / `validateModelSelection` + route validation).

use super::{ChildRoute, InterruptAuthority, Manager};
use crate::domain::SubagentError;
use serde_json::Value;

impl Manager {
    /// Lists one provider's advertised models through the LLM runtime.
    ///
    /// # Errors
    ///
    /// `MODEL_UNAVAILABLE` carrying the LLM runtime's refusal text.
    pub fn list_models(&self, provider: &str) -> Result<Vec<Value>, SubagentError> {
        self.seams
            .llm_list_models(provider)
            .map_err(|detail| SubagentError::new("MODEL_UNAVAILABLE", detail))
    }
    /// The current model selection of one agent (dsh `agent.model.current()`:
    /// the pending pick else the last logged route), when complete.
    #[must_use]
    pub fn model_selection_of(&self, agent: &str) -> Option<ChildRoute> {
        self.parent_route(agent).ok().filter(|route| {
            route.provider.is_some() || route.model.is_some() || route.reasoning_effort.is_some()
        })
    }
    /// Validates one LLM call config through the live LLM runtime (dsh
    /// `llm.resolveCallConfig`).
    ///
    /// # Errors
    ///
    /// The LLM runtime's refusal text.
    pub fn prepare_call(&self, config: &Value) -> Result<Value, String> {
        self.seams.llm_prepare_call(config)
    }
    /// Validates one child route through the live LLM runtime (dsh
    /// `validateModelSelection`).
    ///
    /// # Errors
    ///
    /// `MODEL_UNAVAILABLE` carrying the LLM runtime's refusal text.
    pub(super) fn validate_model_selection(&self, route: &ChildRoute) -> Result<(), SubagentError> {
        let mut config = serde_json::json!({
            "provider": route.provider.clone().unwrap_or_default(),
            "model": route.model.clone().unwrap_or_default(),
        });
        if let Some(effort) = route.reasoning_effort.as_ref().and_then(Value::as_str) {
            config["reasoningEffort"] = serde_json::json!(effort);
        }
        self.seams
            .llm_prepare_call(&config)
            .map(|_| ())
            .map_err(|detail| SubagentError::new("MODEL_UNAVAILABLE", detail))
    }

    /// Records one child's next model choice (dsh `selectModel`): validate
    /// the route, authorize the caller, then write the child's live options
    /// and durable `model/selection` record, confirming the log.
    ///
    /// # Errors
    ///
    /// `BAD_REQUEST`, `UNAUTHORIZED`, `MODEL_UNAVAILABLE`,
    /// `NOT_RESUMABLE`, or `PERSISTENCE_UNCONFIRMED`.
    pub fn select_model(
        &self,
        child_id: &str,
        selection: &Value,
        authority: &InterruptAuthority,
    ) -> Result<Value, SubagentError> {
        let provider = selection
            .get("provider")
            .and_then(Value::as_str)
            .filter(|text| !text.is_empty())
            .ok_or_else(|| SubagentError::new("BAD_REQUEST", "selection requires provider"))?;
        let model = selection
            .get("model")
            .and_then(Value::as_str)
            .filter(|text| !text.is_empty())
            .ok_or_else(|| SubagentError::new("BAD_REQUEST", "selection requires model"))?;
        let effort = selection
            .get("reasoningEffort")
            .and_then(Value::as_str)
            .filter(|text| !text.is_empty());
        let mut selected = serde_json::json!({ "provider": provider, "model": model });
        if let Some(effort) = effort {
            selected["reasoningEffort"] = serde_json::json!(effort);
        }
        let route = ChildRoute {
            provider: Some(provider.to_owned()),
            model: Some(model.to_owned()),
            reasoning_effort: effort.map(|effort| serde_json::json!(effort)),
            max_tokens: None,
        };
        // Authorize before any storage work (dsh `authorizeSelection`).
        let resident = {
            let resident = self
                .resident
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            resident.get(child_id).cloned()
        };
        let (root, ancestors) = if let Some(activation) = &resident {
            (
                activation
                    .ancestry
                    .last()
                    .cloned()
                    .unwrap_or_else(|| activation.parent_id.clone()),
                activation.ancestry.clone(),
            )
        } else {
            let observation = self
                .seams
                .observe(child_id)
                .map_err(|detail| SubagentError::new("NOT_RESUMABLE", detail))?;
            if observation.header.get("origin").and_then(Value::as_str) != Some("subagent") {
                return Err(SubagentError::new(
                    "NOT_RESUMABLE",
                    format!("subagent \"{child_id}\" is not resumable"),
                ));
            }
            let parent_id = observation
                .header
                .get("parentSession")
                .and_then(Value::as_str)
                .ok_or_else(|| {
                    SubagentError::new(
                        "NOT_RESUMABLE",
                        format!("subagent \"{child_id}\" has no direct creator"),
                    )
                })?
                .to_owned();
            let lineage = self.lineage_of(&parent_id);
            let root = lineage.last().cloned().unwrap_or(parent_id);
            (root, lineage)
        };
        if let InterruptAuthority::Ancestor { agent } = authority
            && (agent == child_id
                || !self.seams.agent_live(agent).unwrap_or(false)
                || self.root_of(agent).ok().as_deref() != Some(root.as_str())
                || !ancestors.iter().any(|id| id == agent))
        {
            return Err(SubagentError::unauthorized(format!(
                "subagent \"{child_id}\" is not a descendant of the selecting agent"
            )));
        }
        self.validate_model_selection(&route)?;
        if resident.is_none() {
            return self.select_model_cold(child_id, &ancestors, &selected);
        }
        self.record_selection(child_id, &selected)?;
        Ok(selected)
    }

    /// Records a selection for a cold child: resume under its saved route,
    /// write the choice, then dispose (dsh restores for maintenance only).
    fn select_model_cold(
        &self,
        child_id: &str,
        ancestors: &[String],
        selected: &Value,
    ) -> Result<Value, SubagentError> {
        let parent_id = ancestors.first().cloned().ok_or_else(|| {
            SubagentError::new(
                "NOT_RESUMABLE",
                format!("subagent \"{child_id}\" is not resumable"),
            )
        })?;
        let (_observation, _descriptor, _preset, saved_route) =
            self.cold_resume_inputs(&parent_id, child_id)?;
        self.seams
            .agent_resume(child_id, &saved_route, None)
            .map_err(|detail| {
                SubagentError::new(
                    "NOT_RESUMABLE",
                    format!("subagent \"{child_id}\" is unavailable: {detail}"),
                )
            })?;
        let recorded = self.record_selection(child_id, selected);
        let _ = self.seams.agent_dispose(child_id);
        recorded?;
        Ok(selected.clone())
    }

    /// Writes one selection to the child's live options and durable log,
    /// then confirms the record (dsh `recordSelection`).
    fn record_selection(&self, child_id: &str, selected: &Value) -> Result<(), SubagentError> {
        let before = self
            .seams
            .observe(child_id)
            .map_or(0, |observation| observation.total);
        self.seams
        .agent_set_options(child_id, selected)
        .map_err(|detail| {
            SubagentError::new(
                "PERSISTENCE_UNCONFIRMED",
                format!(
                    "model selection for subagent \"{child_id}\" may have changed, but persistence could not be confirmed; reload its state before retrying: {detail}"
                ),
            )
        })?;
        self.seams
        .session_append(child_id, "model/selection", selected)
        .map_err(|detail| {
            SubagentError::new(
                "PERSISTENCE_UNCONFIRMED",
                format!(
                    "model selection for subagent \"{child_id}\" may have changed, but persistence could not be confirmed; reload its state before retrying: {detail}"
                ),
            )
        })?;
        let _ = self.seams.session_flush(child_id);
        let confirmed = self
            .seams
            .observe_from(child_id, before)
            .is_ok_and(|observation| {
                observation.events.iter().any(|event| {
                    event.get("type").and_then(Value::as_str) == Some("model/selection")
                        && event.get("data") == Some(selected)
                })
            });
        if confirmed {
            Ok(())
        } else {
            Err(SubagentError::new(
                "PERSISTENCE_UNCONFIRMED",
                format!(
                    "model selection for subagent \"{child_id}\" may have changed, but persistence could not be confirmed; reload its state before retrying"
                ),
            ))
        }
    }
}
