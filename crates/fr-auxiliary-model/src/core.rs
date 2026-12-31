// Rust guideline compliant 2026-12-30
//! The auxiliary-model selection core (dsh `AuxiliaryModel` service logic):
//! task declarations, per-task preference rows, the automatic candidate
//! walk, and the reasoning-effort policy.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use crate::config::{Config, Route, SharedModel};

/// One localized display label (the dsh `LocalizedText` union: a plain string
/// or a map of language tags to translations).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum LocalizedText {
    /// One label shared by every locale.
    Plain(String),
    /// One translation per language tag.
    Localized(BTreeMap<String, String>),
}

impl LocalizedText {
    /// Parses and validates one wire label: a non-empty string or a non-empty
    /// map of non-empty strings.
    ///
    /// # Errors
    ///
    /// The refusal text for a malformed label.
    pub fn parse(value: &serde_json::Value) -> Result<Self, String> {
        let label: Self = serde_json::from_value(value.clone()).map_err(|error| {
            format!("label must be a string or a map of localized strings: {error}")
        })?;
        let valid = match &label {
            Self::Plain(text) => !text.is_empty(),
            Self::Localized(map) => !map.is_empty() && map.values().all(|text| !text.is_empty()),
        };
        if valid {
            Ok(label)
        } else {
            Err(
                "label must be a non-empty string or a non-empty map of non-empty strings"
                    .to_owned(),
            )
        }
    }
}

/// Which plugin surface exposes an auxiliary task's preference row
/// (the dsh `AuxiliarySlotDescriptor.notice` union).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Notice {
    /// The task may summarize conversation history.
    History,
    /// The task's model can approve full-access tool calls.
    FullAccess,
    /// The task's requests may leave the primary provider.
    SessionLog,
}

/// One auxiliary task's policy (dsh `AuxiliarySlotDescriptor`).
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TaskDescriptor {
    /// Stable task name.
    pub id: String,
    /// The user-facing task label, when the declarer supplied one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub label: Option<LocalizedText>,
    /// The plugin-surface notice, when the declarer supplied one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub notice: Option<Notice>,
    /// `primary` follows the conversation's provider and model;
    /// `auxiliary` follows the shared default.
    pub default_model: DefaultModel,
    /// `lowest` uses the least effort the selected model supports;
    /// `inherit` permits the shared auxiliary effort.
    pub default_effort: DefaultEffort,
}

/// The task's default model source.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum DefaultModel {
    /// Follow the current conversation's route.
    Primary,
    /// Follow the shared auxiliary model.
    Auxiliary,
}

/// The task's default reasoning-effort policy.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum DefaultEffort {
    /// Use the least effort the selected model supports.
    Lowest,
    /// Permit the shared auxiliary effort.
    Inherit,
}

/// One task's configured model source (dsh `AuxiliaryTaskPreference.model`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ModelPreference {
    /// Follow the shared auxiliary model.
    Auxiliary,
    /// Follow the current conversation's route.
    Primary,
    /// Pin one exact route.
    Exact(Route),
}

/// One task's live preference row.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Preference {
    /// The model source override.
    pub model: Option<ModelPreference>,
    /// The task-only effort override.
    pub reasoning_effort: Option<String>,
}

/// The Automatic selection preview (dsh `previewAutomatic`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AutomaticPreview {
    /// The first listed candidate route.
    Route(Route),
    /// Every listed candidate missed; the caller falls back to the primary.
    Primary,
    /// A provider lookup failed before a candidate was decided.
    Blocked,
}

/// One resolved selection.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Selection {
    /// The resolved route.
    pub route: Route,
    /// The resolved reasoning effort, when one applies.
    pub reasoning_effort: Option<String>,
    /// The inherited-effort warning (dsh's `warn` side channel).
    pub warning: Option<String>,
}

/// One coded failure (dsh `AuxiliaryModelError` / `LlmError`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ModelError {
    /// The harness error code, when the failure carries one.
    pub code: Option<&'static str>,
    /// The error class name.
    pub name: &'static str,
    /// The model-visible message.
    pub message: String,
}

impl ModelError {
    /// A plain failure (a seam refusal).
    #[must_use]
    pub fn plain(message: impl Into<String>) -> Self {
        Self {
            code: None,
            name: "Error",
            message: message.into(),
        }
    }

    /// An `AuxiliaryModelError`.
    #[must_use]
    fn auxiliary(code: &'static str, message: impl Into<String>) -> Self {
        Self {
            code: Some(code),
            name: "AuxiliaryModelError",
            message: message.into(),
        }
    }

    /// An `LlmError`.
    #[must_use]
    fn llm(code: &'static str, message: impl Into<String>) -> Self {
        Self {
            code: Some(code),
            name: "LlmError",
            message: message.into(),
        }
    }
}

/// The model-catalog seam the candidate walk and effort policy read.
pub trait LlmSeam {
    /// Lists one provider's advertised model ids (an unregistered provider
    /// or unavailable listing answers an error/empty list, which advances
    /// the automatic walk).
    ///
    /// # Errors
    ///
    /// The provider refusal text.
    fn list_models(&self, provider: &str) -> Result<Vec<String>, String>;

    /// Resolves one route's supported reasoning effort ids, least to
    /// greatest.
    ///
    /// # Errors
    ///
    /// The route resolution refusal text.
    fn resolve_efforts(&self, provider: &str, model: &str) -> Result<Vec<String>, String>;
}

/// One task declaration with its owner activation.
#[derive(Debug, Clone, PartialEq, Eq)]
struct TaskEntry {
    owner: Option<u64>,
    descriptor: TaskDescriptor,
}

/// One preference row with its owner activation.
#[derive(Debug, Clone, PartialEq, Eq)]
struct PreferenceEntry {
    owner: Option<u64>,
    preference: Preference,
}

/// The auxiliary-model service core.
#[derive(Debug)]
pub struct AuxiliaryModelCore {
    config: Config,
    tasks: Vec<TaskEntry>,
    preferences: BTreeMap<String, PreferenceEntry>,
}

impl AuxiliaryModelCore {
    /// Builds the core over one validated configuration.
    #[must_use]
    pub const fn new(config: Config) -> Self {
        Self {
            config,
            tasks: Vec::new(),
            preferences: BTreeMap::new(),
        }
    }

    /// The shared configuration.
    #[must_use]
    pub const fn config(&self) -> &Config {
        &self.config
    }

    /// Declares one task (dsh `register` + `checkDeclaration`): a second
    /// declaration with different metadata conflicts. Answers whether the
    /// active declaration list changed (dsh `owners.length === 1` notify).
    ///
    /// # Errors
    ///
    /// `AUXILIARY_TASK_CONFLICT` for conflicting declarations.
    pub fn register_task(
        &mut self,
        owner: Option<u64>,
        descriptor: TaskDescriptor,
    ) -> Result<bool, ModelError> {
        if let Some(existing) = self
            .tasks
            .iter()
            .find(|entry| entry.descriptor.id == descriptor.id)
            && existing.descriptor != descriptor
        {
            return Err(ModelError::auxiliary(
                fr_wire::services::auxiliary_model::CODE_TASK_CONFLICT,
                format!(
                    "Conflicting declarations for auxiliary task \"{}\"",
                    descriptor.id
                ),
            ));
        }
        let first = !self
            .tasks
            .iter()
            .any(|entry| entry.descriptor.id == descriptor.id);
        self.tasks.push(TaskEntry { owner, descriptor });
        Ok(first)
    }

    /// Registers one task's preference row (dsh `registerPreference`).
    ///
    /// # Errors
    ///
    /// `AUXILIARY_TASK_CONFLICT` for a duplicate task preference.
    pub fn register_preference(
        &mut self,
        owner: Option<u64>,
        task: &str,
        preference: Preference,
    ) -> Result<(), ModelError> {
        if self.preferences.contains_key(task) {
            return Err(ModelError::auxiliary(
                fr_wire::services::auxiliary_model::CODE_TASK_CONFLICT,
                format!("Duplicate preferences for \"{task}\""),
            ));
        }
        self.preferences
            .insert(task.to_owned(), PreferenceEntry { owner, preference });
        Ok(())
    }

    /// Drops one task's preference row (the dsh disposer).
    pub fn unregister_preference(&mut self, task: &str) {
        self.preferences.remove(task);
    }

    /// Drops every declaration and preference owned by one activation
    /// (the ABI v8 `watch` delivery). Answers whether the active declaration
    /// list changed (the dsh disposer notify rule).
    pub fn release_owner(&mut self, owner: u64) -> bool {
        let before = self.list();
        self.tasks.retain(|entry| entry.owner != Some(owner));
        self.preferences
            .retain(|_, entry| entry.owner != Some(owner));
        before != self.list()
    }

    /// The active task declarations in declaration order (dsh `list()`).
    #[must_use]
    pub fn list(&self) -> Vec<TaskDescriptor> {
        let mut seen = std::collections::BTreeSet::new();
        self.tasks
            .iter()
            .filter(|entry| seen.insert(entry.descriptor.id.clone()))
            .map(|entry| entry.descriptor.clone())
            .collect()
    }

    /// Resolves one task's route and reasoning effort (dsh `select` +
    /// `capture`).
    ///
    /// # Errors
    ///
    /// `AUXILIARY_MODEL_UNAVAILABLE` when no primary route exists,
    /// `UNSUPPORTED_REASONING_EFFORT` for an explicit unsupported override,
    /// or the model-catalog seam refusal.
    pub fn select(
        &self,
        task: &TaskDescriptor,
        primary: Option<&Route>,
        llm: &dyn LlmSeam,
    ) -> Result<Selection, ModelError> {
        let preference = self
            .preferences
            .get(&task.id)
            .map(|entry| &entry.preference);
        let source = match preference.and_then(|preference| preference.model.as_ref()) {
            Some(ModelPreference::Auxiliary) | None => match task.default_model {
                DefaultModel::Primary => Source::Primary,
                DefaultModel::Auxiliary => Source::Auxiliary,
            },
            Some(ModelPreference::Primary) => Source::Primary,
            Some(ModelPreference::Exact(route)) => Source::Exact(route.clone()),
        };
        let override_effort = preference.and_then(|preference| preference.reasoning_effort.clone());
        let inherit = source == Source::Auxiliary
            && task.default_effort == DefaultEffort::Inherit
            && override_effort.is_none();
        let effort = if inherit {
            self.config.reasoning_effort.clone()
        } else {
            override_effort
        };
        let shared_choice = match source {
            Source::Auxiliary => match &self.config.model {
                SharedModel::Automatic => Source::Automatic,
                SharedModel::Exact(route) => Source::Exact(route.clone()),
            },
            other => other,
        };
        let route = match shared_choice {
            Source::Exact(route) => route,
            Source::Automatic => match self.automatic_route(llm) {
                Some(route) => route,
                None => Self::primary_or_unavailable(primary)?,
            },
            Source::Primary | Source::Auxiliary => Self::primary_or_unavailable(primary)?,
        };
        let supported = llm
            .resolve_efforts(&route.provider, &route.model)
            .map_err(ModelError::plain)?;
        let mut warning = None;
        let reasoning_effort = match effort {
            Some(effort) => {
                if supported.iter().any(|candidate| candidate == &effort) {
                    Some(effort)
                } else {
                    let message = format!(
                        "{}: {}/{} does not support reasoning effort \"{}\"",
                        task.id, route.provider, route.model, effort
                    );
                    if inherit {
                        warning = Some(message);
                        None
                    } else {
                        return Err(ModelError::llm(
                            fr_wire::services::auxiliary_model::CODE_UNSUPPORTED_EFFORT,
                            message,
                        ));
                    }
                }
            }
            None if task.default_effort == DefaultEffort::Lowest => supported.first().cloned(),
            None => None,
        };
        Ok(Selection {
            route,
            reasoning_effort,
            warning,
        })
    }

    /// Previews Automatic against already loaded provider listings without
    /// querying a provider (dsh `previewAutomatic`). A missing provider entry
    /// advances the walk; a `None` listing marks a provider lookup failure and
    /// blocks the preview.
    #[must_use]
    pub fn preview_automatic(
        &self,
        catalog: &BTreeMap<String, Option<Vec<String>>>,
    ) -> AutomaticPreview {
        for candidate in &self.config.candidates {
            match catalog.get(&candidate.provider) {
                Some(None) => return AutomaticPreview::Blocked,
                Some(Some(models)) if models.iter().any(|model| model == &candidate.model) => {
                    return AutomaticPreview::Route(candidate.clone());
                }
                Some(Some(_)) | None => {}
            }
        }
        AutomaticPreview::Primary
    }

    /// Walks the configured candidates in order (dsh `automatic`).
    fn automatic_route(&self, llm: &dyn LlmSeam) -> Option<Route> {
        for candidate in &self.config.candidates {
            let listed = llm.list_models(&candidate.provider).unwrap_or_default();
            if listed.iter().any(|model| model == &candidate.model) {
                return Some(candidate.clone());
            }
        }
        None
    }

    /// The primary route fallback, or `AUXILIARY_MODEL_UNAVAILABLE`.
    fn primary_or_unavailable(primary: Option<&Route>) -> Result<Route, ModelError> {
        primary.cloned().ok_or_else(|| {
            ModelError::auxiliary(
                fr_wire::services::auxiliary_model::CODE_UNAVAILABLE,
                "Select a primary model or set an auxiliary model.",
            )
        })
    }
}

/// The model source after applying the shared configuration.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Source {
    Primary,
    Auxiliary,
    Automatic,
    Exact(Route),
}

#[cfg(test)]
mod tests;
