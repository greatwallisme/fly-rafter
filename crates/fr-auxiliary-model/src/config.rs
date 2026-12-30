// Rust guideline compliant 2026-12-30
//! The shared `auxiliary-model` row configuration (dsh `Config` 1:1,
//! kebab-case keys): the shared model selection, the shared reasoning
//! effort, and the automatic candidate order.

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

impl Route {
    /// Parses one exact route object (`{provider, model}` with non-empty
    /// strings).
    ///
    /// # Errors
    ///
    /// The refusal text naming the offending field.
    pub fn parse(value: &Value) -> Result<Self, String> {
        let provider = value
            .get("provider")
            .and_then(Value::as_str)
            .filter(|provider| !provider.is_empty())
            .ok_or_else(|| "provider must be a non-empty string".to_owned())?;
        let model = value
            .get("model")
            .and_then(Value::as_str)
            .filter(|model| !model.is_empty())
            .ok_or_else(|| "model must be a non-empty string".to_owned())?;
        Ok(Self {
            provider: provider.to_owned(),
            model: model.to_owned(),
        })
    }
}

/// The shared model selection: `automatic` (candidates then primary) or
/// one exact route.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SharedModel {
    /// Check the configured candidates in order, then the caller's primary.
    Automatic,
    /// Pin one exact route.
    Exact(Route),
}

/// The validated `auxiliary-model` row configuration.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Config {
    /// The shared model selection.
    pub model: SharedModel,
    /// Preferred level for tasks that inherit the shared model's effort.
    pub reasoning_effort: Option<String>,
    /// Deployment order for `automatic`.
    pub candidates: Vec<Route>,
}

impl Config {
    /// The dsh default candidate order (deepseek-account then
    /// deepseek-official, deepseek-flash).
    #[must_use]
    pub fn default_candidates() -> Vec<Route> {
        vec![
            Route {
                provider: "deepseek-account".to_owned(),
                model: "deepseek-flash".to_owned(),
            },
            Route {
                provider: "deepseek-official".to_owned(),
                model: "deepseek-flash".to_owned(),
            },
        ]
    }

    /// Parses the row configuration; absent or `null` config uses the dsh
    /// defaults.
    ///
    /// # Errors
    ///
    /// The refusal text for a malformed field.
    pub fn parse(value: &Value) -> Result<Self, String> {
        if value.is_null() {
            return Ok(Self::default());
        }
        let Some(map) = value.as_object() else {
            return Err("fr-auxiliary-model config: configuration must be an object".to_owned());
        };
        let model = match map.get("model") {
            None | Some(Value::Null) => SharedModel::Automatic,
            Some(Value::String(word)) if word == "automatic" => SharedModel::Automatic,
            Some(Value::String(other)) => {
                return Err(format!(
                    "fr-auxiliary-model config: model must be \"automatic\" or {{provider, model}}, got {other:?}"
                ));
            }
            Some(Value::Object(_)) => SharedModel::Exact(
                Route::parse(&map["model"])
                    .map_err(|error| format!("fr-auxiliary-model config: model: {error}"))?,
            ),
            Some(_) => {
                return Err(
                    "fr-auxiliary-model config: model must be \"automatic\" or {provider, model}"
                        .to_owned(),
                );
            }
        };
        let reasoning_effort = match map.get("reasoning-effort") {
            None | Some(Value::Null) => None,
            Some(Value::String(effort)) if !effort.is_empty() => Some(effort.clone()),
            Some(_) => {
                return Err(
                    "fr-auxiliary-model config: reasoning-effort must be a non-empty string"
                        .to_owned(),
                );
            }
        };
        let candidates = match map.get("candidates") {
            None | Some(Value::Null) => Self::default_candidates(),
            Some(Value::Array(items)) => items
                .iter()
                .enumerate()
                .map(|(index, item)| {
                    Route::parse(item).map_err(|error| {
                        format!("fr-auxiliary-model config: candidates[{index}]: {error}")
                    })
                })
                .collect::<Result<Vec<_>, _>>()?,
            Some(_) => {
                return Err("fr-auxiliary-model config: candidates must be an array".to_owned());
            }
        };
        Ok(Self {
            model,
            reasoning_effort,
            candidates,
        })
    }
}

impl Default for Config {
    fn default() -> Self {
        Self {
            model: SharedModel::Automatic,
            reasoning_effort: None,
            candidates: Self::default_candidates(),
        }
    }
}

#[cfg(test)]
mod tests;
