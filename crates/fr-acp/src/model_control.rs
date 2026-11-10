//! The ACP session configuration over one session's model selection
//! (dsh `acp/src/model-control.ts` behavior).
//!
//! The catalog is the live `llm` face: provider groups from
//! `LIST_PROVIDERS`, model entries from `LIST_MODELS` (a failing catalog
//! answers an empty group), and exact-model reasoning efforts from
//! `RESOLVE_MODEL_INFO`. A model choice's opaque value is
//! `["<provider>","<model>"]`; the empty reasoning value is the
//! provider-default choice, offered only when the model declares no
//! default effort. Concurrent client mutations serialize on one state
//! lock in receive order.

use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};

use fr_wire::acp::{
    SessionConfigChoice, SessionConfigGroup, SessionConfigOption, SessionConfigSelectOptions,
};
use serde_json::{Value, json};

use crate::link::Link;

/// The model option id.
pub const MODEL_CONFIG_ID: &str = "model";
/// The reasoning-effort option id.
pub const REASONING_CONFIG_ID: &str = "reasoning_effort";
/// The provider-default reasoning value (the empty opaque ACP value; dsh
/// reasoning effort ids are non-empty, so the two vocabularies stay
/// disjoint).
pub const PROVIDER_DEFAULT_REASONING_VALUE: &str = "";

/// One exact model selection (the dsh `ModelSelection` projection).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Selection {
    /// Provider route key.
    pub provider: String,
    /// Model id.
    pub model: String,
    /// Adapter-owned reasoning effort.
    pub reasoning_effort: Option<String>,
}

/// One exact-route model metadata document (the `RESOLVE_MODEL_INFO`
/// reply projection this crate consumes).
#[derive(Debug, Clone, Default, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ModelInfo {
    /// Accepted request modalities (`text`, `image`, ...).
    #[serde(default)]
    pub input_modalities: Option<Vec<String>>,
    /// Selectable reasoning efforts.
    #[serde(default)]
    pub reasoning: Option<ReasoningInfo>,
    /// Context capacity, when known.
    #[serde(default)]
    pub context: Option<ContextInfo>,
}

/// The selectable reasoning efforts of one model.
#[derive(Debug, Clone, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ReasoningInfo {
    /// Supported efforts, least to greatest.
    pub efforts: Vec<EffortInfo>,
    /// Default materialized when callers omit an effort.
    #[serde(default)]
    pub default_effort: Option<String>,
}

/// One selectable reasoning effort.
#[derive(Debug, Clone, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct EffortInfo {
    /// Opaque stable value.
    pub id: String,
    /// Human-readable name.
    pub name: String,
    /// Optional user-facing distinction.
    #[serde(default)]
    pub description: Option<String>,
}

/// The context capacity of one model.
#[derive(Debug, Clone, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ContextInfo {
    /// Maximum combined request and response context in tokens.
    pub context_window: u64,
}

/// Resolves one exact route's model metadata through the `llm` face.
///
/// # Errors
///
/// Returns the service refusal text.
pub fn model_info(link: &dyn Link, provider: &str, model: &str) -> Result<ModelInfo, String> {
    let reply = link.require(
        fr_wire::services::llm::SERVICE_NAME,
        fr_wire::services::llm::METHOD_RESOLVE_MODEL_INFO,
        &json!({ "provider": provider, "model": model }),
    )?;
    serde_json::from_value(reply).map_err(|error| format!("model info decode failed: {error}"))
}

/// One catalog with its value → selection map.
#[derive(Debug, Default)]
struct CatalogState {
    choices: BTreeMap<String, Selection>,
    options: Vec<SessionConfigOption>,
}

/// The per-session model control.
#[derive(Debug)]
pub struct ModelControl {
    link: Arc<dyn Link>,
    selected: Mutex<ModelState>,
}

/// The mutable selection state.
#[derive(Debug, Default)]
struct ModelState {
    selected: Option<Selection>,
    has_resolved: bool,
}

impl ModelControl {
    /// Builds one control over a session's initial selection (the
    /// deployment fallback or the logged route).
    #[must_use]
    pub fn new(link: Arc<dyn Link>, initial: Option<Selection>) -> Self {
        Self {
            link,
            selected: Mutex::new(ModelState {
                selected: initial,
                has_resolved: false,
            }),
        }
    }

    /// The selection attached to the next admitted prompt (a detached
    /// copy, or `None` when the deployment declares no route).
    #[must_use]
    pub fn snapshot(&self) -> Option<Selection> {
        crate::sync::lock(&self.selected).selected.clone()
    }

    /// The complete standard configuration state.
    ///
    /// # Errors
    ///
    /// Returns the catalog refusal when the initial selection cannot be
    /// resolved at all (the dsh first-resolution failure).
    pub fn options(&self) -> Result<Vec<SessionConfigOption>, String> {
        let mut state = crate::sync::lock(&self.selected);
        Ok(self.catalog(&mut state)?.options)
    }

    /// Applies one option and returns the complete resulting state.
    ///
    /// # Errors
    ///
    /// Returns the dsh `AcpModelConfigError` message text.
    pub fn set(&self, config_id: &str, value: &Value) -> Result<Vec<SessionConfigOption>, String> {
        let mut state = crate::sync::lock(&self.selected);
        let Some(value) = value.as_str() else {
            return Err(format!("{config_id} requires a select value"));
        };
        let Some(current) = state.selected.clone() else {
            return Err("this session has no model selection".to_owned());
        };
        if config_id == MODEL_CONFIG_ID {
            let catalog = self.catalog(&mut state)?;
            let Some(selected) = catalog.choices.get(value).cloned() else {
                return Err(format!("unknown model option: {value}"));
            };
            let resolved = self.resolve(&selected)?;
            state.selected = Some(resolved);
        } else if config_id == REASONING_CONFIG_ID {
            let info = model_info(self.link.as_ref(), &current.provider, &current.model)?;
            let provider_default = value == PROVIDER_DEFAULT_REASONING_VALUE
                && info
                    .reasoning
                    .as_ref()
                    .is_none_or(|reasoning| reasoning.default_effort.is_none());
            let known = info.reasoning.as_ref().is_some_and(|reasoning| {
                provider_default || reasoning.efforts.iter().any(|effort| effort.id == value)
            });
            if !known {
                return Err(format!(
                    "unknown reasoning effort for {}/{}: {value}",
                    current.provider, current.model
                ));
            }
            let next = Selection {
                provider: current.provider,
                model: current.model,
                reasoning_effort: if provider_default {
                    None
                } else {
                    Some(value.to_owned())
                },
            };
            let resolved = self.resolve(&next)?;
            state.selected = Some(resolved);
        } else {
            return Err(format!("unknown session config option: {config_id}"));
        }
        let options = self.catalog(&mut state)?.options;
        drop(state);
        Ok(options)
    }

    /// Builds the detached catalog and option state for the current
    /// selection (the dsh `state()`).
    fn catalog(&self, state: &mut ModelState) -> Result<CatalogState, String> {
        let Some(selected) = state.selected.clone() else {
            return Ok(CatalogState::default());
        };
        let (resolved, route_available) = match self.resolve(&selected) {
            Ok(resolved) => {
                state.has_resolved = true;
                (resolved, true)
            }
            Err(error) => {
                if !state.has_resolved {
                    return Err(error);
                }
                (selected, false)
            }
        };
        let (mut choices, mut groups) = self.provider_groups();
        let current_value = model_value(&resolved.provider, &resolved.model);
        if !choices.contains_key(&current_value) {
            insert_current_route(&mut choices, &mut groups, &resolved, &current_value);
        }
        let mut options = vec![SessionConfigOption {
            id: MODEL_CONFIG_ID.to_owned(),
            name: "Model".to_owned(),
            description: None,
            category: Some("model".to_owned()),
            option_type: "select".to_owned(),
            current_value,
            options: SessionConfigSelectOptions::Grouped(
                groups
                    .into_iter()
                    .filter(|group| !group.options.is_empty())
                    .collect(),
            ),
        }];
        if route_available && let Some(option) = self.reasoning_option(&resolved) {
            options.push(option);
        }
        Ok(CatalogState { choices, options })
    }

    /// The provider-grouped model choices from the live catalog.
    fn provider_groups(&self) -> (BTreeMap<String, Selection>, Vec<SessionConfigGroup>) {
        let mut choices = BTreeMap::new();
        let providers = self.list_providers();
        let mut groups: Vec<SessionConfigGroup> = Vec::with_capacity(providers.len());
        for (provider_id, provider_name) in providers {
            let models = self.list_models(&provider_id);
            let mut entries = Vec::with_capacity(models.len());
            for (model_id, model_name, description) in models {
                let choice_value = model_value(&provider_id, &model_id);
                choices.insert(
                    choice_value.clone(),
                    Selection {
                        provider: provider_id.clone(),
                        model: model_id,
                        reasoning_effort: None,
                    },
                );
                entries.push(SessionConfigChoice {
                    value: choice_value,
                    name: model_name,
                    description,
                });
            }
            groups.push(SessionConfigGroup {
                group: provider_id,
                name: Some(provider_name),
                options: entries,
            });
        }
        (choices, groups)
    }

    /// The dependent reasoning option for one resolved route.
    fn reasoning_option(&self, resolved: &Selection) -> Option<SessionConfigOption> {
        let info =
            model_info(self.link.as_ref(), &resolved.provider, &resolved.model).unwrap_or_default();
        let reasoning = info.reasoning?;
        let mut choices: Vec<SessionConfigChoice> = Vec::new();
        if reasoning.default_effort.is_none() {
            choices.push(SessionConfigChoice {
                value: PROVIDER_DEFAULT_REASONING_VALUE.to_owned(),
                name: "Provider default".to_owned(),
                description: None,
            });
        }
        for effort in &reasoning.efforts {
            choices.push(SessionConfigChoice {
                value: effort.id.clone(),
                name: effort.name.clone(),
                description: effort.description.clone(),
            });
        }
        // The adapter materializes its default effort for the route, so a
        // selection without an explicit effort reads back as that default
        // (the dsh `resolveCallConfig` currentValue).
        let current_value = resolved
            .reasoning_effort
            .clone()
            .or_else(|| reasoning.default_effort.clone())
            .unwrap_or_else(|| PROVIDER_DEFAULT_REASONING_VALUE.to_owned());
        Some(SessionConfigOption {
            id: REASONING_CONFIG_ID.to_owned(),
            name: "Reasoning effort".to_owned(),
            description: None,
            category: Some("thought_level".to_owned()),
            option_type: "select".to_owned(),
            current_value,
            options: SessionConfigSelectOptions::Flat(choices),
        })
    }

    /// Validates one exact route through `RESOLVE_MODEL_INFO` and keeps
    /// the agent-owned selection fields only.
    fn resolve(&self, selection: &Selection) -> Result<Selection, String> {
        let _info = model_info(self.link.as_ref(), &selection.provider, &selection.model)?;
        Ok(selection.clone())
    }

    /// The registered provider routes (`LIST_PROVIDERS`); a refused
    /// catalog reads as empty.
    fn list_providers(&self) -> Vec<(String, String)> {
        let Ok(reply) = self.link.require(
            fr_wire::services::llm::SERVICE_NAME,
            fr_wire::services::llm::METHOD_LIST_PROVIDERS,
            &json!({}),
        ) else {
            return Vec::new();
        };
        let Some(providers) = reply.get("providers").and_then(Value::as_array) else {
            return Vec::new();
        };
        providers
            .iter()
            .filter_map(|provider| {
                Some((
                    provider.get("id")?.as_str()?.to_owned(),
                    provider.get("name")?.as_str()?.to_owned(),
                ))
            })
            .collect()
    }

    /// One provider's advisory model catalog; an unavailable catalog
    /// answers an empty group.
    fn list_models(&self, provider: &str) -> Vec<(String, String, Option<String>)> {
        let Ok(reply) = self.link.require(
            fr_wire::services::llm::SERVICE_NAME,
            fr_wire::services::llm::METHOD_LIST_MODELS,
            &json!({ "provider": provider }),
        ) else {
            return Vec::new();
        };
        let Some(models) = reply.get("models").and_then(Value::as_array) else {
            return Vec::new();
        };
        models
            .iter()
            .filter_map(|model| {
                Some((
                    model.get("id")?.as_str()?.to_owned(),
                    model.get("name")?.as_str()?.to_owned(),
                    model
                        .get("description")
                        .and_then(Value::as_str)
                        .map(str::to_owned),
                ))
            })
            .collect()
    }
}

/// Inserts the current route as a selectable choice when the catalog
/// does not list it (the dsh `state()` fallback).
fn insert_current_route(
    choices: &mut BTreeMap<String, Selection>,
    groups: &mut Vec<SessionConfigGroup>,
    resolved: &Selection,
    current_value: &str,
) {
    choices.insert(
        current_value.to_owned(),
        Selection {
            provider: resolved.provider.clone(),
            model: resolved.model.clone(),
            reasoning_effort: None,
        },
    );
    let choice = SessionConfigChoice {
        value: current_value.to_owned(),
        name: resolved.model.clone(),
        description: None,
    };
    if let Some(group) = groups
        .iter_mut()
        .find(|group| group.group == resolved.provider)
    {
        group.options.insert(0, choice);
    } else {
        groups.push(SessionConfigGroup {
            group: resolved.provider.clone(),
            name: Some(resolved.provider.clone()),
            options: vec![choice],
        });
    }
}

/// The opaque ACP selector value carrying the full route identity.
#[must_use]
pub fn model_value(provider: &str, model: &str) -> String {
    Value::Array(vec![
        Value::String(provider.to_owned()),
        Value::String(model.to_owned()),
    ])
    .to_string()
}

#[cfg(test)]
mod tests {
    use super::{MODEL_CONFIG_ID, ModelControl, Selection, model_value};
    use crate::link::ScriptedLink;
    use fr_wire::acp::SessionConfigSelectOptions;
    use fr_wire::services::llm;
    use serde_json::{Value, json};
    use std::sync::Arc;

    /// One scripted llm face: two providers, one model each, the second
    /// model declaring reasoning efforts.
    fn llm_link() -> Arc<ScriptedLink> {
        ScriptedLink::new(|service, method, payload| {
            if service != llm::SERVICE_NAME {
                return Err(format!("unexpected service {service}"));
            }
            match method {
                llm::METHOD_LIST_PROVIDERS => Ok(json!({
                    "providers": [
                        {"id": "alpha", "name": "Alpha"},
                        {"id": "beta", "name": "Beta"}
                    ]
                })),
                llm::METHOD_LIST_MODELS => match payload["provider"].as_str() {
                    Some("alpha") => Ok(json!({
                        "models": [{"id": "a-1", "name": "A One"}]
                    })),
                    Some("beta") => Err("catalog unavailable".to_owned()),
                    other => Err(format!("unknown provider {other:?}")),
                },
                llm::METHOD_RESOLVE_MODEL_INFO => {
                    let provider = payload["provider"].as_str().unwrap_or_default();
                    let model = payload["model"].as_str().unwrap_or_default();
                    if provider == "alpha" && model == "a-1" {
                        return Ok(json!({
                            "provider": "alpha",
                            "id": "a-1",
                            "name": "A One",
                            "inputModalities": ["text", "image"],
                            "reasoning": {
                                "efforts": [
                                    {"id": "low", "name": "Low"},
                                    {"id": "high", "name": "High"}
                                ]
                            }
                        }));
                    }
                    Err(format!("no adapter registered for provider {provider:?}"))
                }
                other => Err(format!("unexpected llm method {other}")),
            }
        })
    }

    #[test]
    fn options_group_the_live_catalog_and_add_the_current_route() {
        let control = ModelControl::new(
            llm_link(),
            Some(Selection {
                provider: "alpha".to_owned(),
                model: "a-1".to_owned(),
                reasoning_effort: None,
            }),
        );
        let options = control.options().expect("options");
        assert_eq!(options[0].id, MODEL_CONFIG_ID);
        assert_eq!(options[0].current_value, model_value("alpha", "a-1"));
        let groups = match &options[0].options {
            SessionConfigSelectOptions::Grouped(groups) => groups.clone(),
            SessionConfigSelectOptions::Flat(_) => panic!("the model option is grouped"),
        };
        assert_eq!(
            groups.len(),
            1,
            "the failing beta catalog answers an empty group"
        );
        assert_eq!(groups[0].group, "alpha");
        assert_eq!(groups[0].options[0].value, model_value("alpha", "a-1"));
        assert_eq!(options[1].id, "reasoning_effort");
        assert_eq!(options[1].current_value, "");
        let choices = match &options[1].options {
            SessionConfigSelectOptions::Flat(choices) => choices.clone(),
            SessionConfigSelectOptions::Grouped(_) => panic!("the reasoning option is flat"),
        };
        assert_eq!(choices[0].value, "");
        assert_eq!(choices[1].value, "low");
    }

    #[test]
    fn an_unresolvable_initial_route_fails_the_first_catalog() {
        let control = ModelControl::new(
            llm_link(),
            Some(Selection {
                provider: "beta".to_owned(),
                model: "b-9".to_owned(),
                reasoning_effort: None,
            }),
        );
        let error = control.options().expect_err("first resolution failure");
        assert!(error.contains("no adapter registered"), "{error}");
    }

    #[test]
    fn the_adapter_default_effort_materializes_as_the_current_value() {
        let link = ScriptedLink::new(|service, method, _payload| {
            if service != llm::SERVICE_NAME {
                return Err(format!("unexpected service {service}"));
            }
            match method {
                llm::METHOD_LIST_PROVIDERS => Ok(json!({
                    "providers": [{"id": "alpha", "name": "Alpha"}]
                })),
                llm::METHOD_LIST_MODELS => Ok(json!({
                    "models": [{"id": "a-1", "name": "A One"}]
                })),
                llm::METHOD_RESOLVE_MODEL_INFO => Ok(json!({
                    "provider": "alpha",
                    "id": "a-1",
                    "name": "A One",
                    "reasoning": {
                        "efforts": [
                            {"id": "low", "name": "Low"},
                            {"id": "high", "name": "High"}
                        ],
                        "defaultEffort": "high"
                    }
                })),
                other => Err(format!("unexpected llm method {other}")),
            }
        });
        let control = ModelControl::new(
            link,
            Some(Selection {
                provider: "alpha".to_owned(),
                model: "a-1".to_owned(),
                reasoning_effort: None,
            }),
        );
        let options = control.options().expect("options");
        assert_eq!(
            options[1].current_value, "high",
            "the adapter default reads back as the current effort"
        );
        let choices = match &options[1].options {
            SessionConfigSelectOptions::Flat(choices) => choices.clone(),
            SessionConfigSelectOptions::Grouped(_) => panic!("flat reasoning choices"),
        };
        assert!(
            choices.iter().all(|choice| !choice.value.is_empty()),
            "a model with a default effort offers no provider-default choice"
        );
    }

    #[test]
    fn set_model_and_reasoning_return_the_resulting_state() {
        let control = ModelControl::new(
            llm_link(),
            Some(Selection {
                provider: "alpha".to_owned(),
                model: "a-1".to_owned(),
                reasoning_effort: None,
            }),
        );
        let options = control
            .set(MODEL_CONFIG_ID, &json!(model_value("alpha", "a-1")))
            .expect("set model");
        assert_eq!(options[0].current_value, model_value("alpha", "a-1"));
        let error = control
            .set(
                MODEL_CONFIG_ID,
                &Value::String(model_value("alpha", "nope")),
            )
            .expect_err("unknown model");
        assert!(error.contains("unknown model option"), "{error}");
        let options = control
            .set("reasoning_effort", &json!("high"))
            .expect("set reasoning");
        assert_eq!(options[1].current_value, "high");
        let error = control
            .set("reasoning_effort", &json!("nope"))
            .expect_err("unknown effort");
        assert!(
            error.contains("unknown reasoning effort for alpha/a-1: nope"),
            "{error}"
        );
        let error = control
            .set("temperature", &json!("1"))
            .expect_err("unknown option");
        assert!(
            error.contains("unknown session config option: temperature"),
            "{error}"
        );
    }

    #[test]
    fn provider_default_clears_the_effort_when_the_model_declares_no_default() {
        let control = ModelControl::new(
            llm_link(),
            Some(Selection {
                provider: "alpha".to_owned(),
                model: "a-1".to_owned(),
                reasoning_effort: Some("low".to_owned()),
            }),
        );
        control
            .set("reasoning_effort", &json!(""))
            .expect("provider default");
        assert_eq!(
            control.snapshot().expect("selection").reasoning_effort,
            None
        );
    }

    #[test]
    fn missing_selection_advertises_no_options_and_refuses_set() {
        let control = ModelControl::new(llm_link(), None);
        assert_eq!(control.options().expect("options"), Vec::new());
        let error = control
            .set(MODEL_CONFIG_ID, &json!(model_value("alpha", "a-1")))
            .expect_err("no selection");
        assert!(error.contains("no model selection"), "{error}");
    }

    #[test]
    fn a_non_string_value_is_refused() {
        let control = ModelControl::new(llm_link(), None);
        let error = control
            .set(MODEL_CONFIG_ID, &json!({"provider": "alpha"}))
            .expect_err("non-string");
        assert!(error.contains("requires a select value"), "{error}");
    }

    #[test]
    fn concurrent_sets_serialize_on_the_selection() {
        let link = ScriptedLink::new(|service, method, payload| {
            if service != llm::SERVICE_NAME {
                return Err(format!("unexpected service {service}"));
            }
            match method {
                llm::METHOD_LIST_PROVIDERS => Ok(json!({
                    "providers": [{ "id": "alpha", "name": "Alpha" }]
                })),
                llm::METHOD_LIST_MODELS => Ok(json!({
                    "models": [
                        { "id": "a-1", "name": "A One" },
                        { "id": "a-2", "name": "A Two" }
                    ]
                })),
                llm::METHOD_RESOLVE_MODEL_INFO => Ok(json!({
                    "provider": payload["provider"],
                    "id": payload["model"],
                    "name": "Model",
                    "inputModalities": ["text"],
                    "reasoning": { "efforts": [{ "id": "low", "name": "Low" }] }
                })),
                other => Err(format!("unexpected llm method {other}")),
            }
        });
        let control = std::sync::Arc::new(ModelControl::new(
            link,
            Some(Selection {
                provider: "alpha".to_owned(),
                model: "a-1".to_owned(),
                reasoning_effort: None,
            }),
        ));
        let mut workers = Vec::new();
        for model in ["a-1", "a-2"] {
            let control = std::sync::Arc::clone(&control);
            let value = model_value("alpha", model);
            workers.push(std::thread::spawn(move || {
                control.set(MODEL_CONFIG_ID, &json!(value))
            }));
        }
        for worker in workers {
            let options = worker
                .join()
                .expect("the set thread")
                .expect("the set applies");
            assert_eq!(options[0].id, MODEL_CONFIG_ID);
        }
        let options = control.options().expect("the resulting catalog");
        let current = options[0].current_value.as_str();
        assert!(
            current == model_value("alpha", "a-1") || current == model_value("alpha", "a-2"),
            "the final state is one coherent selection: {current}"
        );
    }
}
