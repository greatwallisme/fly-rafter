// Rust guideline compliant 2026-12-30
//! The `auxiliary-model-<task>` row configuration (dsh
//! `auxiliary-model/slot` Config 1:1, kebab-case keys plus the explicit
//! `task` key the fr loader's config-only setup contract requires).

use serde_json::Value;

/// One exact provider/model route.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Route {
    /// Provider route key.
    pub provider: String,
    /// Model id.
    pub model: String,
}

/// One task's model preference (dsh `AuxiliaryTaskPreference.model`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ModelPreference {
    /// Follow the shared auxiliary model.
    Auxiliary,
    /// Follow the current conversation's route.
    Primary,
    /// Pin one exact route.
    Exact(Route),
}

/// The validated slot row configuration.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SlotConfig {
    /// The task id (the row id's `auxiliary-model-` suffix in dsh).
    pub task: String,
    /// The task's model preference; absent follows the declared default.
    pub model: Option<ModelPreference>,
    /// The task-only reasoning effort override.
    pub reasoning_effort: Option<String>,
}

impl SlotConfig {
    /// Parses the row configuration.
    ///
    /// # Errors
    ///
    /// The dsh slot-id refusal or the offending field refusal.
    pub fn parse(value: &Value) -> Result<Self, String> {
        let Some(map) = value.as_object() else {
            return Err("Use auxiliary-model-<task> as the model preference row id.".to_owned());
        };
        let task = match map.get("task") {
            Some(Value::String(task)) if !task.is_empty() => task.clone(),
            _ => {
                return Err("Use auxiliary-model-<task> as the model preference row id.".to_owned());
            }
        };
        let model = match map.get("model") {
            None | Some(Value::Null) => None,
            Some(Value::String(word)) if word == "auxiliary" => Some(ModelPreference::Auxiliary),
            Some(Value::String(word)) if word == "primary" => Some(ModelPreference::Primary),
            Some(Value::Object(route)) => Some(ModelPreference::Exact(Route {
                provider: route
                    .get("provider")
                    .and_then(Value::as_str)
                    .filter(|provider| !provider.is_empty())
                    .ok_or_else(|| {
                        "fr-auxiliary-model-slot config: model.provider must be a non-empty string"
                            .to_owned()
                    })?
                    .to_owned(),
                model: route
                    .get("model")
                    .and_then(Value::as_str)
                    .filter(|model| !model.is_empty())
                    .ok_or_else(|| {
                        "fr-auxiliary-model-slot config: model.model must be a non-empty string"
                            .to_owned()
                    })?
                    .to_owned(),
            })),
            Some(_) => {
                return Err(
                    "fr-auxiliary-model-slot config: model must be \"auxiliary\", \"primary\", or {provider, model}"
                        .to_owned(),
                );
            }
        };
        let reasoning_effort = match map.get("reasoning-effort") {
            None | Some(Value::Null) => None,
            Some(Value::String(effort)) if !effort.is_empty() => Some(effort.clone()),
            Some(_) => {
                return Err(
                    "fr-auxiliary-model-slot config: reasoning-effort must be a non-empty string"
                        .to_owned(),
                );
            }
        };
        Ok(Self {
            task,
            model,
            reasoning_effort,
        })
    }

    /// The `auxiliaryModel#register-preference` payload for this row.
    #[must_use]
    pub fn registration_payload(&self) -> Value {
        let mut payload = serde_json::Map::new();
        payload.insert("task".to_owned(), Value::String(self.task.clone()));
        match &self.model {
            Some(ModelPreference::Auxiliary) => {
                payload.insert("model".to_owned(), Value::String("auxiliary".to_owned()));
            }
            Some(ModelPreference::Primary) => {
                payload.insert("model".to_owned(), Value::String("primary".to_owned()));
            }
            Some(ModelPreference::Exact(route)) => {
                payload.insert("model".to_owned(), serde_json::json!(route));
            }
            None => {}
        }
        if let Some(effort) = &self.reasoning_effort {
            payload.insert("reasoningEffort".to_owned(), Value::String(effort.clone()));
        }
        Value::Object(payload)
    }
}

#[cfg(test)]
mod tests;
