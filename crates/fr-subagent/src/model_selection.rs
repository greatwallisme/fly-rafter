// Rust guideline compliant 2026-12-30
//! Subagent child model selection (dsh 0.4 `tool-subagent` +
//! `subagent/src/model-selection.ts` + `model-selection-settings.ts`).
//!
//! The Host setting lives in the composed `subagent-model-selection-settings`
//! row (fr-settings namespace; values take effect on restart per PRD 19.2
//! 48). The setting authorizes explicit child routes and names the default
//! child route; the delegation tool reads it at each call.

use std::path::Path;

use serde_json::{Value, json};

use crate::domain::SubagentError;
use crate::manager::ChildRoute;

/// One exact child LLM route authorized by the Host setting (dsh
/// `AllowedModelRoute`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AllowedRoute {
    /// Registered LLM provider id.
    pub provider: String,
    /// Provider-owned exact model id.
    pub model: String,
}

impl AllowedRoute {
    /// The stable route key (dsh `modelRouteKey`).
    #[must_use]
    pub fn key(&self) -> String {
        format!("{}\0{}", self.provider, self.model)
    }
}

/// The Host-owned model-selection setting (dsh `SubagentModelSelectionConfig`).
#[derive(Debug, Clone, Default)]
pub struct ModelSelectionSettings {
    /// Whether explicit route selection is enabled.
    pub enabled: bool,
    /// The raw `allowed-models` value (validated at each read).
    pub allowed_models: Value,
    /// The raw `default-model` value.
    pub default_model: Value,
}

impl ModelSelectionSettings {
    /// Reads one settings row config into the typed setting.
    #[must_use]
    pub fn from_config(config: &Value) -> Self {
        Self {
            enabled: config
                .get("enabled")
                .and_then(Value::as_bool)
                .unwrap_or(false),
            allowed_models: config.get("allowed-models").cloned().unwrap_or(Value::Null),
            default_model: config.get("default-model").cloned().unwrap_or(Value::Null),
        }
    }

    /// Reads the composed `subagent-model-selection-settings` row for the
    /// current process profile (the boot-same-source compose the settings
    /// engine uses; a missing row reads the disabled default).
    #[must_use]
    pub fn load() -> Self {
        let profile = fr_config::process_var("FR_PROFILE")
            .ok()
            .filter(|profile| !profile.is_empty());
        let Ok(home) = fr_config::resolve_home(None) else {
            return Self::default();
        };
        let eval = fr_config::EvalContext::process(true);
        let entry = profile.as_deref().map_or(
            fr_config::EntryKind::Headless,
            fr_config::EntryKind::for_profile,
        );
        let request = fr_config::StackRequest {
            entry,
            profile: profile.as_deref(),
            overlays: &[],
            from_default_profile: None,
        };
        let Ok(outcome) = fr_config::load_stack("fr", &home, request, &|_| {}, &eval) else {
            return Self::default();
        };
        let composed = fr_config::compose(&outcome.layers);
        let config = composed
            .rows
            .iter()
            .rev()
            .find(|row| row.id == SETTINGS_ROW_ID)
            .map_or(Value::Null, |row| row.config.clone());
        Self::from_config(&config)
    }

    /// The exact routes the setting currently authorizes (dsh
    /// `allowedRoutes`): `None` when disabled; malformed/duplicate/empty
    /// enabled lists refuse `INVALID_MODEL_SELECTION_SETTINGS`.
    ///
    /// # Errors
    ///
    /// `INVALID_MODEL_SELECTION_SETTINGS` for a malformed, repeated, or
    /// empty enabled route list.
    pub fn allowed_routes(&self) -> Result<Option<Vec<AllowedRoute>>, SubagentError> {
        if !self.enabled {
            return Ok(None);
        }
        let routes = assert_allowed_model_routes(&self.allowed_models)?;
        if routes.is_empty() {
            return Err(SubagentError::new(
                "INVALID_MODEL_SELECTION_SETTINGS",
                "enabled subagent model selection requires at least one allowed model",
            ));
        }
        Ok(Some(routes))
    }

    /// The route that replaces parent inheritance for a child started
    /// without route fields (dsh `defaultRoute`).
    #[must_use]
    pub fn default_route(&self) -> Option<AllowedRoute> {
        let object = self.default_model.as_object()?;
        let provider = object.get("provider")?.as_str()?;
        let model = object.get("model")?.as_str()?;
        if provider.is_empty() || model.is_empty() {
            return None;
        }
        Some(AllowedRoute {
            provider: provider.to_owned(),
            model: model.to_owned(),
        })
    }
}

/// The settings row id (the dsh `subagent-model-selection-settings` row).
pub const SETTINGS_ROW_ID: &str = "subagent-model-selection-settings";

/// Rejects malformed or duplicate route entries (dsh
/// `assertAllowedModelRoutes`).
///
/// # Errors
///
/// `INVALID_MODEL_SELECTION_SETTINGS` with the verbatim dsh message.
pub fn assert_allowed_model_routes(routes: &Value) -> Result<Vec<AllowedRoute>, SubagentError> {
    let Some(items) = routes.as_array() else {
        return Err(SubagentError::new(
            "INVALID_MODEL_SELECTION_SETTINGS",
            "subagent model selection requires an array of routes",
        ));
    };
    let mut seen = std::collections::BTreeSet::new();
    let mut parsed = Vec::with_capacity(items.len());
    for item in items {
        let provider = item.get("provider").and_then(Value::as_str);
        let model = item.get("model").and_then(Value::as_str);
        let (Some(provider), Some(model)) = (provider, model) else {
            return Err(SubagentError::new(
                "INVALID_MODEL_SELECTION_SETTINGS",
                "subagent model selection requires non-empty provider and model ids",
            ));
        };
        if provider.is_empty() || model.is_empty() {
            return Err(SubagentError::new(
                "INVALID_MODEL_SELECTION_SETTINGS",
                "subagent model selection requires non-empty provider and model ids",
            ));
        }
        let route = AllowedRoute {
            provider: provider.to_owned(),
            model: model.to_owned(),
        };
        if !seen.insert(route.key()) {
            return Err(SubagentError::new(
                "INVALID_MODEL_SELECTION_SETTINGS",
                format!(
                    "subagent model selection repeats route \"{}/{}\"",
                    route.provider, route.model
                ),
            ));
        }
        parsed.push(route);
    }
    Ok(parsed)
}

/// The model-facing child LLM route fields (dsh `DelegationModelRequest`).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct DelegationModelRequest {
    /// The requested provider id.
    pub provider: Option<String>,
    /// The requested model id.
    pub model: Option<String>,
    /// The requested reasoning effort id.
    pub reasoning_effort: Option<String>,
}

impl DelegationModelRequest {
    /// Whether any route or effort field is present.
    #[must_use]
    pub const fn is_present(&self) -> bool {
        self.provider.is_some() || self.model.is_some() || self.reasoning_effort.is_some()
    }
}

/// Reads the model-facing route fields from tool arguments, treating an
/// empty string as an omitted field (dsh `delegationModelRequest`).
#[must_use]
pub fn delegation_model_request(args: &Value) -> DelegationModelRequest {
    let text = |field: &str| {
        args.get(field)
            .and_then(Value::as_str)
            .filter(|value| !value.is_empty())
            .map(str::to_owned)
    };
    DelegationModelRequest {
        provider: text("provider"),
        model: text("model"),
        reasoning_effort: text("reasoning_effort"),
    }
}

/// The discovery pointer appended to route-selection rejections (dsh
/// `ROUTE_DISCOVERY_HINT`).
pub const ROUTE_DISCOVERY_HINT: &str =
    " Call `list_subagent_models`, if available, to see the routes you may select.";

/// Validates explicit selection against the current Host setting and
/// merges it over the child defaults (dsh `requestedAgentOptions`).
///
/// Returns the effective child route and whether the explicit route
/// clears configured and inherited effort (a complete provider/model pair
/// without an effort).
///
/// # Errors
///
/// `MODEL_SELECTION_DISABLED`, `MODEL_ROUTE_NOT_ALLOWED`, or the
/// `INVALID_ARGS` unpaired-field refusal.
pub fn requested_agent_options(
    configured: &ChildRoute,
    request: &DelegationModelRequest,
    enabled: bool,
    policy: Option<&[AllowedRoute]>,
    parent_selection: Option<&ChildRoute>,
) -> Result<(ChildRoute, bool), SubagentError> {
    if !request.is_present() {
        return Ok((configured.clone(), false));
    }
    if !enabled {
        return Err(SubagentError::new(
            "MODEL_SELECTION_DISABLED",
            "child model selection is disabled for this tool instance",
        ));
    }
    let (Some(provider), Some(model)) = (request.provider.as_deref(), request.model.as_deref())
    else {
        let text = if request.reasoning_effort.is_some() {
            "child LLM `reasoning_effort` requires both `provider` and `model`; supply both or omit all three fields."
        } else {
            "child LLM `provider` and `model` must be supplied together."
        };
        return Err(SubagentError::new(
            "INVALID_ARGS",
            format!("{text}{ROUTE_DISCOVERY_HINT}"),
        ));
    };
    assert_allowed_model_selection(policy, parent_selection, provider, model)?;
    let mut route = configured.clone();
    route.provider = Some(provider.to_owned());
    route.model = Some(model.to_owned());
    route.reasoning_effort = request
        .reasoning_effort
        .as_deref()
        .map(|effort| json!(effort));
    Ok((route, request.reasoning_effort.is_none()))
}

/// Enforces Host authorization for a complete explicit child route (dsh
/// `assertAllowedModelSelection`).
///
/// # Errors
///
/// `MODEL_ROUTE_NOT_ALLOWED` with the verbatim dsh message.
pub fn assert_allowed_model_selection(
    policy: Option<&[AllowedRoute]>,
    parent_selection: Option<&ChildRoute>,
    provider: &str,
    model: &str,
) -> Result<(), SubagentError> {
    let allowed = policy.map_or_else(
        || {
            parent_selection.is_some_and(|selection| {
                selection.provider.as_deref() == Some(provider)
                    && selection.model.as_deref() == Some(model)
            })
        },
        |routes| {
            routes
                .iter()
                .any(|route| route.provider == provider && route.model == model)
        },
    );
    if allowed {
        return Ok(());
    }
    let suffix = if policy.is_none() {
        "; while subagent model selection is disabled, explicit selection is limited to the parent route"
    } else {
        ""
    };
    Err(SubagentError::new(
        "MODEL_ROUTE_NOT_ALLOWED",
        format!(
            "child LLM route \"{provider}/{model}\" is not allowed by the current subagent model selection setting{suffix}.{ROUTE_DISCOVERY_HINT}"
        ),
    ))
}

/// Whether configured child options carry any LLM route field (dsh
/// `hasConfiguredLlmSelection`).
#[must_use]
pub const fn has_configured_llm_selection(options: &ChildRoute) -> bool {
    options.provider.is_some() || options.model.is_some() || options.reasoning_effort.is_some()
}

/// Requires a complete initial child route before local creation (dsh
/// `requireInitialModel`).
///
/// # Errors
///
/// `MODEL_UNAVAILABLE` when the provider or model is absent.
pub fn require_initial_model(route: &ChildRoute) -> Result<(), SubagentError> {
    if route.provider.as_deref().is_none_or(str::is_empty)
        || route.model.as_deref().is_none_or(str::is_empty)
    {
        return Err(SubagentError::new(
            "MODEL_UNAVAILABLE",
            "subagent startup requires a provider and model; select both before creating a child",
        ));
    }
    Ok(())
}

/// Parses the tool row's `agent-options` config into child route defaults.
///
/// # Errors
///
/// The row-config refusal text for malformed values.
pub fn parse_agent_options(value: Option<&Value>) -> Result<ChildRoute, String> {
    let Some(value) = value.filter(|value| !value.is_null()) else {
        return Ok(ChildRoute::default());
    };
    let Some(object) = value.as_object() else {
        return Err("fr-subagent config: agent-options must be an object".to_owned());
    };
    let mut route = ChildRoute::default();
    for (key, field) in [("provider", "provider"), ("model", "model")] {
        match object.get(key) {
            None | Some(Value::Null) => {}
            Some(Value::String(text)) if !text.is_empty() => {
                if field == "provider" {
                    route.provider = Some(text.clone());
                } else {
                    route.model = Some(text.clone());
                }
            }
            Some(_) => {
                return Err(format!(
                    "fr-subagent config: agent-options.{key} must be a non-empty string"
                ));
            }
        }
    }
    match object.get("reasoning-effort") {
        None | Some(Value::Null) => {}
        Some(Value::String(text)) if !text.is_empty() => {
            route.reasoning_effort = Some(json!(text));
        }
        Some(_) => {
            return Err(
                "fr-subagent config: agent-options.reasoning-effort must be a non-empty string"
                    .to_owned(),
            );
        }
    }
    match object.get("max-tokens") {
        None | Some(Value::Null) => {}
        Some(value) => match value.as_u64() {
            Some(tokens) if tokens >= 1 => route.max_tokens = Some(tokens),
            _ => {
                return Err(
                    "fr-subagent config: agent-options.max-tokens must be a positive integer"
                        .to_owned(),
                );
            }
        },
    }
    Ok(route)
}

/// The default settings row config (disabled, empty allowlist).
#[must_use]
pub fn default_settings_row_config() -> Value {
    json!({ "enabled": false, "allowed-models": [] })
}

/// Whether the profile stack has a readable settings row (test helper
/// probe for the compose path).
#[must_use]
pub fn settings_row_present(home: &Path, profile: &str) -> bool {
    let eval = fr_config::EvalContext::neutral();
    let entry = fr_config::EntryKind::for_profile(profile);
    let request = fr_config::StackRequest {
        entry,
        profile: Some(profile),
        overlays: &[],
        from_default_profile: None,
    };
    let Ok(outcome) = fr_config::load_stack("fr", home, request, &|_| {}, &eval) else {
        return false;
    };
    fr_config::compose(&outcome.layers)
        .rows
        .iter()
        .any(|row| row.id == SETTINGS_ROW_ID)
}
