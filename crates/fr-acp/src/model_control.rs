//! The ACP session configuration over one session's recorded model
//! selection (dsh `acp/src/model-control.ts` behavior for 0.4.0-rc.1).
//!
//! The Session's recorded selection (`modelSelection` projection:
//! `pending ?? lastUsed`, else the deployment fallback) is the only state;
//! a change appends a durable `model/selection` event and applies the
//! live options for the next model step. The catalog is the live `llm`
//! face: provider groups from `LIST_PROVIDERS`, model entries from
//! `LIST_MODELS` (a failing catalog answers an empty group), and
//! exact-model reasoning efforts from `RESOLVE_MODEL_INFO`. A model
//! choice's opaque value is `["<provider>","<model>"]`; the empty
//! reasoning value is the provider-default choice, offered only when the
//! model declares no default effort. Concurrent client mutations
//! serialize on one state lock in receive order.

use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};

use fr_wire::acp::{
    SessionConfigChoice, SessionConfigGroup, SessionConfigOption, SessionConfigSelectOptions,
};
use fr_wire::services::{agent, llm, session_persistence, session_projections};
use serde_json::{Value, json};

use crate::error::AcpError;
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
        llm::SERVICE_NAME,
        llm::METHOD_RESOLVE_MODEL_INFO,
        &json!({ "provider": provider, "model": model }),
    )?;
    serde_json::from_value(reply).map_err(|error| format!("model info decode failed: {error}"))
}

/// Reads one session's recorded model selection (`pending ?? lastUsed`)
/// from its `modelSelection` projection.
///
/// # Errors
///
/// Returns the projection service refusal or a malformed state document.
/// An absent `session-projections` provider (descriptor `optional`, ABI v11)
/// answers `Ok(None)`, so the deployment fallback applies as if the session
/// recorded no selection (the dsh in-process `agent.model.current()` arm).
pub fn recorded_selection(link: &dyn Link, session_id: &str) -> Result<Option<Selection>, String> {
    let reply = match link.require(
        session_projections::SERVICE_NAME,
        session_projections::METHOD_STATE_OF,
        &json!({ "id": session_id, "key": "modelSelection" }),
    ) {
        Ok(reply) => reply,
        Err(error) if fr_wire::outbound::is_inactive_dependency(&error) => return Ok(None),
        Err(error) => return Err(error),
    };
    if let Some(error) = reply.get("error").filter(|error| !error.is_null()) {
        return Err(format!("modelSelection projection failed: {error}"));
    }
    let Some(state) = reply.get("state").filter(|state| !state.is_null()) else {
        return Ok(None);
    };
    let object = state
        .as_object()
        .ok_or_else(|| "modelSelection state must be an object".to_owned())?;
    for field in ["pending", "lastUsed"] {
        match object.get(field) {
            None | Some(Value::Null) => {}
            Some(value) => {
                return parse_selection(value)
                    .map(Some)
                    .ok_or_else(|| format!("modelSelection state field {field} is malformed"));
            }
        }
    }
    Ok(None)
}

/// Parses one selection document (`{provider, model, reasoningEffort?}`).
/// Empty route halves and non-string efforts are malformed (the dsh
/// `selectionSchema`: non-empty strings, exact-optional effort).
fn parse_selection(value: &Value) -> Option<Selection> {
    let object = value.as_object()?;
    let provider = object.get("provider").and_then(Value::as_str)?;
    let model = object.get("model").and_then(Value::as_str)?;
    if provider.is_empty() || model.is_empty() {
        return None;
    }
    let reasoning_effort = match object.get("reasoningEffort") {
        None => None,
        Some(Value::String(effort)) if !effort.is_empty() => Some(effort.clone()),
        Some(_) => return None,
    };
    Some(Selection {
        provider: provider.to_owned(),
        model: model.to_owned(),
        reasoning_effort,
    })
}

/// The durable selection document one `model/selection` event carries.
fn selection_document(selection: &Selection) -> Value {
    let mut document = json!({
        "provider": selection.provider,
        "model": selection.model,
    });
    if let Some(effort) = &selection.reasoning_effort {
        document["reasoningEffort"] = Value::String(effort.clone());
    }
    document
}

/// One catalog with its value → selection map.
#[derive(Debug, Default)]
struct CatalogState {
    choices: BTreeMap<String, Selection>,
    options: Vec<SessionConfigOption>,
}

/// The per-session model control over one Session's recorded selection.
#[derive(Debug)]
pub struct ModelControl {
    link: Arc<dyn Link>,
    session_id: String,
    fallback: Option<Selection>,
    selected: Mutex<ModelState>,
}

/// The mutable control state (mutation serialization, resolution memo, and
/// the local last-set selection used when the projection service is absent).
#[derive(Debug, Default)]
struct ModelState {
    has_resolved: bool,
    local_selection: Option<Selection>,
}

impl ModelControl {
    /// Builds one control over a session's deployment fallback (used when
    /// the Session records neither a pending selection nor a request).
    #[must_use]
    pub fn new(link: Arc<dyn Link>, session_id: String, fallback: Option<Selection>) -> Self {
        Self {
            link,
            session_id,
            fallback,
            selected: Mutex::new(ModelState::default()),
        }
    }

    /// The selection current for the next model step: the Session's
    /// recorded selection (`pending ?? lastUsed`), else the local last-set
    /// selection (when the optional projection service is absent), else the
    /// deployment fallback (the dsh `agent.model.current()`).
    ///
    /// # Errors
    ///
    /// Returns the projection read or decode failure.
    pub fn current(&self) -> Result<Option<Selection>, String> {
        let state = crate::sync::lock(&self.selected);
        self.current_locked(&state)
    }

    /// The `current` read under an already-held state lock.
    fn current_locked(&self, state: &ModelState) -> Result<Option<Selection>, String> {
        Ok(recorded_selection(self.link.as_ref(), &self.session_id)?
            .or_else(|| state.local_selection.clone())
            .or_else(|| self.fallback.clone()))
    }

    /// The complete standard configuration state.
    ///
    /// # Errors
    ///
    /// Returns the catalog refusal when the initial selection cannot be
    /// resolved at all (the dsh first-resolution failure).
    pub fn options(&self) -> Result<Vec<SessionConfigOption>, String> {
        let mut state = crate::sync::lock(&self.selected);
        let selected = self.current_locked(&state)?;
        let options = self.catalog(&mut state, selected.as_ref())?.options;
        drop(state);
        Ok(options)
    }

    /// Applies one option and returns the complete resulting state.
    ///
    /// # Errors
    ///
    /// Returns an invalid-params failure for caller-correctable choices
    /// (the dsh `AcpModelConfigError`) and an internal failure when the
    /// catalog, route resolution, or durable selection write fails.
    pub fn set(
        &self,
        config_id: &str,
        value: &Value,
    ) -> Result<Vec<SessionConfigOption>, AcpError> {
        let mut state = crate::sync::lock(&self.selected);
        let Some(value) = value.as_str() else {
            return Err(AcpError::invalid(format!(
                "{config_id} requires a select value"
            )));
        };
        let recorded = self.recorded().map_err(AcpError::internal)?;
        let effective_recorded = recorded.or_else(|| state.local_selection.clone());
        let current = effective_recorded.clone().or_else(|| self.fallback.clone());
        let Some(current) = current else {
            return Err(AcpError::invalid("this session has no model selection"));
        };
        let resolved = if config_id == MODEL_CONFIG_ID {
            let catalog = self
                .catalog(&mut state, Some(&current))
                .map_err(AcpError::internal)?;
            let Some(selected) = catalog.choices.get(value).cloned() else {
                return Err(AcpError::invalid(format!("unknown model option: {value}")));
            };
            self.resolve(&selected).map_err(AcpError::internal)?
        } else if config_id == REASONING_CONFIG_ID {
            let info = model_info(self.link.as_ref(), &current.provider, &current.model)
                .map_err(AcpError::internal)?;
            let provider_default = value == PROVIDER_DEFAULT_REASONING_VALUE
                && info
                    .reasoning
                    .as_ref()
                    .is_none_or(|reasoning| reasoning.default_effort.is_none());
            let known = info.reasoning.as_ref().is_some_and(|reasoning| {
                provider_default || reasoning.efforts.iter().any(|effort| effort.id == value)
            });
            if !known {
                return Err(AcpError::invalid(format!(
                    "unknown reasoning effort for {}/{}: {value}",
                    current.provider, current.model
                )));
            }
            let next = Selection {
                provider: current.provider.clone(),
                model: current.model.clone(),
                reasoning_effort: if provider_default {
                    None
                } else {
                    Some(value.to_owned())
                },
            };
            self.resolve(&next).map_err(AcpError::internal)?
        } else {
            return Err(AcpError::invalid(format!(
                "unknown session config option: {config_id}"
            )));
        };
        // The dsh `model.select` record: a pick matching the recorded
        // selection is a no-op (the deployment fallback alone is not a
        // record, so picking it still records the choice). When the
        // projection service is absent the local last-set selection stands
        // in for the recorded one, so repeated picks do not duplicate the
        // durable event and `current` keeps the pick.
        if effective_recorded.as_ref() != Some(&resolved) {
            self.select(&current, &resolved)?;
            state.local_selection = Some(resolved.clone());
        }
        let options = self
            .catalog(&mut state, Some(&resolved))
            .map_err(AcpError::internal)?
            .options;
        drop(state);
        Ok(options)
    }

    /// Reads the recorded selection alone (the dsh `recordedSelection`,
    /// excluding the deployment fallback).
    fn recorded(&self) -> Result<Option<Selection>, String> {
        recorded_selection(self.link.as_ref(), &self.session_id)
    }

    /// Applies one selection from the next model step: the live declared
    /// options take the pick, then the durable `model/selection` record
    /// lands. A failed durable write reverts the live options.
    fn select(&self, previous: &Selection, selected: &Selection) -> Result<(), AcpError> {
        let mut live = json!({
            "sessionId": self.session_id,
            "provider": selected.provider,
            "model": selected.model,
        });
        if let Some(effort) = &selected.reasoning_effort {
            live["reasoningEffort"] = Value::String(effort.clone());
        }
        self.link
            .require(agent::SERVICE_NAME, agent::METHOD_SET_OPTIONS, &live)
            .map_err(|error| {
                AcpError::internal(format!("session config update failed: {error}"))
            })?;
        let append = json!({
            "id": self.session_id,
            "type": fr_wire::event::event_type::MODEL_SELECTION,
            "data": selection_document(selected),
        });
        if let Err(error) = self.link.require(
            session_persistence::SERVICE_NAME,
            session_persistence::METHOD_SESSION_APPEND,
            &append,
        ) {
            let mut revert = json!({
                "sessionId": self.session_id,
                "provider": previous.provider,
                "model": previous.model,
            });
            if let Some(effort) = &previous.reasoning_effort {
                revert["reasoningEffort"] = Value::String(effort.clone());
            }
            let revert_failure = self
                .link
                .require(agent::SERVICE_NAME, agent::METHOD_SET_OPTIONS, &revert)
                .err()
                .map_or_else(String::new, |failure| {
                    format!("; reverting the live selection failed: {failure}")
                });
            return Err(AcpError::internal(format!(
                "session config update failed: {error}{revert_failure}"
            )));
        }
        Ok(())
    }

    /// Builds the detached catalog and option state for the current
    /// selection (the dsh `state()`).
    fn catalog(
        &self,
        state: &mut ModelState,
        selected: Option<&Selection>,
    ) -> Result<CatalogState, String> {
        let Some(selected) = selected else {
            return Ok(CatalogState::default());
        };
        let (resolved, route_available) = match self.resolve(selected) {
            Ok(resolved) => {
                state.has_resolved = true;
                (resolved, true)
            }
            Err(error) => {
                if !state.has_resolved {
                    return Err(error);
                }
                (selected.clone(), false)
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
        let Ok(reply) =
            self.link
                .require(llm::SERVICE_NAME, llm::METHOD_LIST_PROVIDERS, &json!({}))
        else {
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
            llm::SERVICE_NAME,
            llm::METHOD_LIST_MODELS,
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
    use super::{
        MODEL_CONFIG_ID, ModelControl, REASONING_CONFIG_ID, Selection, model_value,
        recorded_selection,
    };
    use crate::link::ScriptedLink;
    use fr_wire::acp::SessionConfigSelectOptions;
    use fr_wire::services::{agent, llm, session_persistence, session_projections};
    use serde_json::{Value, json};
    use std::sync::{Arc, Mutex};

    /// The scripted projection state behind one control host.
    #[derive(Debug, Default)]
    struct Projection {
        pending: Option<Value>,
        last_used: Option<Value>,
        fail_state: bool,
        fail_append: bool,
    }

    /// One scripted host: the projection relay, the durable selection
    /// write, the live option update, and the test's llm face.
    fn host<F>(llm: F, projection: Arc<Mutex<Projection>>) -> Arc<ScriptedLink>
    where
        F: Fn(&str, u32, &Value) -> Result<Value, String> + Send + Sync + 'static,
    {
        ScriptedLink::new(move |service, method, payload| match (service, method) {
            (session_projections::SERVICE_NAME, session_projections::METHOD_STATE_OF) => {
                let state = crate::sync::lock(&projection);
                if state.fail_state {
                    return Err("projection unavailable".to_owned());
                }
                Ok(json!({
                    "state": {
                        "lastUsed": state.last_used,
                        "pending": state.pending,
                    }
                }))
            }
            (session_persistence::SERVICE_NAME, session_persistence::METHOD_SESSION_APPEND) => {
                let mut state = crate::sync::lock(&projection);
                if state.fail_append {
                    return Err("append refused".to_owned());
                }
                if payload["type"].as_str() == Some("model/selection") {
                    state.pending = Some(payload["data"].clone());
                }
                drop(state);
                Ok(json!({}))
            }
            (agent::SERVICE_NAME, agent::METHOD_SET_OPTIONS) => Ok(json!({})),
            (llm::SERVICE_NAME, _) => llm(service, method, payload),
            _ => Err(format!("unexpected service {service}")),
        })
    }

    /// One scripted llm face: two providers, one model each, the second
    /// model declaring reasoning efforts.
    fn llm_face(service: &str, method: u32, payload: &Value) -> Result<Value, String> {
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
    }

    fn empty_projection() -> Arc<Mutex<Projection>> {
        Arc::new(Mutex::new(Projection::default()))
    }

    fn selection(provider: &str, model: &str, effort: Option<&str>) -> Selection {
        Selection {
            provider: provider.to_owned(),
            model: model.to_owned(),
            reasoning_effort: effort.map(str::to_owned),
        }
    }

    #[test]
    fn options_group_the_live_catalog_and_add_the_current_route() {
        let control = ModelControl::new(
            host(llm_face, empty_projection()),
            "s1".to_owned(),
            Some(selection("alpha", "a-1", None)),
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
            host(llm_face, empty_projection()),
            "s1".to_owned(),
            Some(selection("beta", "b-9", None)),
        );
        let error = control.options().expect_err("first resolution failure");
        assert!(error.contains("no adapter registered"), "{error}");
    }

    #[test]
    fn the_adapter_default_effort_materializes_as_the_current_value() {
        let link = host(
            |_, method, payload| match method {
                llm::METHOD_LIST_PROVIDERS => Ok(json!({
                    "providers": [{"id": "alpha", "name": "Alpha"}]
                })),
                llm::METHOD_LIST_MODELS => Ok(json!({
                    "models": [{"id": "a-1", "name": "A One"}]
                })),
                llm::METHOD_RESOLVE_MODEL_INFO => Ok(json!({
                    "provider": payload["provider"],
                    "id": payload["model"],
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
            },
            empty_projection(),
        );
        let control =
            ModelControl::new(link, "s1".to_owned(), Some(selection("alpha", "a-1", None)));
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
        let link = host(llm_face, empty_projection());
        let control = ModelControl::new(
            Arc::clone(&link) as Arc<dyn crate::link::Link>,
            "s1".to_owned(),
            Some(selection("alpha", "a-1", None)),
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
        assert!(error.invalid, "caller-correctable: {error:?}");
        assert!(error.message.contains("unknown model option"), "{error:?}");
        let options = control
            .set("reasoning_effort", &json!("high"))
            .expect("set reasoning");
        assert_eq!(options[1].current_value, "high");
        let error = control
            .set("reasoning_effort", &json!("nope"))
            .expect_err("unknown effort");
        assert!(
            error
                .message
                .contains("unknown reasoning effort for alpha/a-1: nope"),
            "{error:?}"
        );
        let error = control
            .set("temperature", &json!("1"))
            .expect_err("unknown option");
        assert!(
            error
                .message
                .contains("unknown session config option: temperature"),
            "{error:?}"
        );
    }

    #[test]
    fn provider_default_clears_the_effort_when_the_model_declares_no_default() {
        let projection = Arc::new(Mutex::new(Projection {
            pending: Some(json!({
                "provider": "alpha",
                "model": "a-1",
                "reasoningEffort": "low"
            })),
            ..Projection::default()
        }));
        let link = host(llm_face, projection);
        let control = ModelControl::new(
            Arc::clone(&link) as Arc<dyn crate::link::Link>,
            "s1".to_owned(),
            Some(selection("alpha", "a-1", Some("low"))),
        );
        control
            .set("reasoning_effort", &json!(""))
            .expect("provider default");
        assert_eq!(
            control
                .current()
                .expect("current")
                .expect("selection")
                .reasoning_effort,
            None
        );
        let appended = link
            .calls()
            .into_iter()
            .rev()
            .find(|(service, method, _)| {
                service == session_persistence::SERVICE_NAME
                    && *method == session_persistence::METHOD_SESSION_APPEND
            })
            .expect("the selection record");
        assert_eq!(
            appended.2["data"],
            json!({ "provider": "alpha", "model": "a-1" })
        );
    }

    #[test]
    fn recorded_selection_overrides_the_deployment_fallback_and_prefers_pending() {
        let projection = Arc::new(Mutex::new(Projection {
            pending: Some(json!({
                "provider": "alpha",
                "model": "a-1",
                "reasoningEffort": "low"
            })),
            last_used: Some(json!({
                "provider": "alpha",
                "model": "a-1",
                "reasoningEffort": "high"
            })),
            ..Projection::default()
        }));
        let link = host(llm_face, Arc::clone(&projection));
        let control = ModelControl::new(
            Arc::clone(&link) as Arc<dyn crate::link::Link>,
            "s1".to_owned(),
            Some(selection("beta", "b-1", None)),
        );
        assert_eq!(
            control.current().expect("current"),
            Some(selection("alpha", "a-1", Some("low")))
        );
        assert_eq!(
            recorded_selection(link.as_ref(), "s1").expect("recorded"),
            Some(selection("alpha", "a-1", Some("low")))
        );
        crate::sync::lock(&projection).pending = None;
        assert_eq!(
            control.current().expect("current"),
            Some(selection("alpha", "a-1", Some("high"))),
            "lastUsed applies once no pick is pending"
        );
        crate::sync::lock(&projection).last_used = None;
        assert_eq!(
            control.current().expect("current"),
            Some(selection("beta", "b-1", None)),
            "the deployment fallback applies only when nothing is recorded"
        );
    }

    #[test]
    fn missing_session_projections_degrades_to_the_deployment_fallback() {
        let appends = Arc::new(Mutex::new(0_usize));
        let appends_sink = Arc::clone(&appends);
        let link = ScriptedLink::new(move |service, method, payload| {
            if service == session_projections::SERVICE_NAME {
                return Err(
                    "require session-projections.1 failed with host status -4: {\"class\":\"logic\",\"code\":\"inactive_dependency\",\"message\":\"cannot get required service \\\"session-projections\\\" in inactive context\"}"
                        .to_owned(),
                );
            }
            if service == session_persistence::SERVICE_NAME
                && method == session_persistence::METHOD_SESSION_APPEND
            {
                *crate::sync::lock(&appends_sink) += 1;
                return Ok(json!({}));
            }
            if service == agent::SERVICE_NAME && method == agent::METHOD_SET_OPTIONS {
                return Ok(json!({}));
            }
            if service == llm::SERVICE_NAME {
                return llm_face(service, method, payload);
            }
            Err(format!("unexpected service {service}"))
        });
        let fallback = selection("alpha", "a-1", Some("low"));
        let control = ModelControl::new(
            Arc::clone(&link) as Arc<dyn crate::link::Link>,
            "s1".to_owned(),
            Some(fallback.clone()),
        );
        assert_eq!(
            recorded_selection(link.as_ref(), "s1").expect("absent projections are None"),
            None
        );
        assert_eq!(
            control.current().expect("current"),
            Some(fallback),
            "no projection service falls back to the deployment route"
        );
        control
            .set(REASONING_CONFIG_ID, &json!("high"))
            .expect("the pick records locally when the projection is absent");
        assert_eq!(
            control.current().expect("current"),
            Some(selection("alpha", "a-1", Some("high"))),
            "the local last-set selection survives a projection read miss"
        );
        control
            .set(REASONING_CONFIG_ID, &json!("high"))
            .expect("a repeated pick is a no-op");
        assert_eq!(
            *crate::sync::lock(&appends),
            1,
            "the repeated pick does not duplicate the durable event"
        );
    }

    #[test]
    fn set_selection_records_the_durable_selection_and_skips_unchanged_picks() {
        let link = host(llm_face, empty_projection());
        let control = ModelControl::new(
            Arc::clone(&link) as Arc<dyn crate::link::Link>,
            "s1".to_owned(),
            Some(selection("alpha", "a-1", None)),
        );
        control
            .set(MODEL_CONFIG_ID, &json!(model_value("alpha", "a-1")))
            .expect("the fallback route still records the pick");
        let calls = link.calls();
        let options_calls = |link: &ScriptedLink| {
            link.calls()
                .into_iter()
                .filter(|(service, method, _)| {
                    service == agent::SERVICE_NAME && *method == agent::METHOD_SET_OPTIONS
                })
                .count()
        };
        let append_calls = |link: &ScriptedLink| {
            link.calls()
                .into_iter()
                .filter(|(service, method, _)| {
                    service == session_persistence::SERVICE_NAME
                        && *method == session_persistence::METHOD_SESSION_APPEND
                })
                .count()
        };
        assert_eq!(options_calls(&link), 1, "{calls:?}");
        assert_eq!(append_calls(&link), 1, "{calls:?}");
        let live = calls
            .iter()
            .find(|(service, method, _)| {
                service == agent::SERVICE_NAME && *method == agent::METHOD_SET_OPTIONS
            })
            .expect("the live option update")
            .2
            .clone();
        assert_eq!(
            live,
            json!({
                "sessionId": "s1",
                "provider": "alpha",
                "model": "a-1"
            })
        );
        let appended = calls
            .iter()
            .find(|(service, method, _)| {
                service == session_persistence::SERVICE_NAME
                    && *method == session_persistence::METHOD_SESSION_APPEND
            })
            .expect("the durable record")
            .2
            .clone();
        assert_eq!(
            appended,
            json!({
                "id": "s1",
                "type": "model/selection",
                "data": { "provider": "alpha", "model": "a-1" }
            })
        );
        control
            .set(MODEL_CONFIG_ID, &json!(model_value("alpha", "a-1")))
            .expect("a pick matching the recorded selection is a no-op");
        assert_eq!(options_calls(&link), 1, "the unchanged pick writes nothing");
        assert_eq!(append_calls(&link), 1, "the unchanged pick records nothing");
        let options = control
            .set("reasoning_effort", &json!("high"))
            .expect("set reasoning");
        assert_eq!(options[1].current_value, "high");
        assert_eq!(options_calls(&link), 2);
        assert_eq!(append_calls(&link), 2);
        let appended = link
            .calls()
            .into_iter()
            .rev()
            .find(|(service, method, _)| {
                service == session_persistence::SERVICE_NAME
                    && *method == session_persistence::METHOD_SESSION_APPEND
            })
            .expect("the effort record")
            .2;
        assert_eq!(
            appended["data"],
            json!({
                "provider": "alpha",
                "model": "a-1",
                "reasoningEffort": "high"
            })
        );
    }

    #[test]
    fn a_failed_selection_record_reverts_the_live_options() {
        let projection = Arc::new(Mutex::new(Projection {
            fail_append: true,
            ..Projection::default()
        }));
        let link = host(llm_face, projection);
        let control = ModelControl::new(
            Arc::clone(&link) as Arc<dyn crate::link::Link>,
            "s1".to_owned(),
            Some(selection("alpha", "a-1", Some("low"))),
        );
        let error = control
            .set("reasoning_effort", &json!("high"))
            .expect_err("the failed record fails the set");
        assert!(!error.invalid, "a write failure is internal: {error:?}");
        assert!(error.message.contains("append refused"), "{error:?}");
        let live: Vec<Value> = link
            .calls()
            .into_iter()
            .filter(|(service, method, _)| {
                service == agent::SERVICE_NAME && *method == agent::METHOD_SET_OPTIONS
            })
            .map(|(_, _, payload)| payload)
            .collect();
        assert_eq!(live.len(), 2, "the pick then its revert: {live:?}");
        assert_eq!(live[0]["reasoningEffort"], json!("high"));
        assert_eq!(
            live[1],
            json!({
                "sessionId": "s1",
                "provider": "alpha",
                "model": "a-1",
                "reasoningEffort": "low"
            }),
            "the live options return to the previous selection"
        );
    }

    #[test]
    fn a_projection_read_failure_surfaces_as_an_internal_error() {
        let projection = Arc::new(Mutex::new(Projection {
            fail_state: true,
            ..Projection::default()
        }));
        let link = host(llm_face, projection);
        let control = ModelControl::new(
            Arc::clone(&link) as Arc<dyn crate::link::Link>,
            "s1".to_owned(),
            Some(selection("alpha", "a-1", None)),
        );
        let error = control.options().expect_err("the state read fails");
        assert!(error.contains("projection unavailable"), "{error}");
        let error = control
            .set("reasoning_effort", &json!("high"))
            .expect_err("the state read fails the set");
        assert!(!error.invalid, "internal failure: {error:?}");
        assert!(
            error.message.contains("projection unavailable"),
            "{error:?}"
        );
    }

    #[test]
    fn missing_selection_advertises_no_options_and_refuses_set() {
        let control = ModelControl::new(host(llm_face, empty_projection()), "s1".to_owned(), None);
        assert_eq!(control.options().expect("options"), Vec::new());
        let error = control
            .set(MODEL_CONFIG_ID, &json!(model_value("alpha", "a-1")))
            .expect_err("no selection");
        assert!(error.message.contains("no model selection"), "{error:?}");
    }

    #[test]
    fn a_non_string_value_is_refused() {
        let control = ModelControl::new(host(llm_face, empty_projection()), "s1".to_owned(), None);
        let error = control
            .set(MODEL_CONFIG_ID, &json!({"provider": "alpha"}))
            .expect_err("non-string");
        assert!(
            error.message.contains("requires a select value"),
            "{error:?}"
        );
    }

    #[test]
    fn concurrent_sets_serialize_on_the_selection() {
        let link = host(
            |_, method, payload| match method {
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
            },
            empty_projection(),
        );
        let control = std::sync::Arc::new(ModelControl::new(
            link,
            "s1".to_owned(),
            Some(selection("alpha", "a-1", None)),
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
