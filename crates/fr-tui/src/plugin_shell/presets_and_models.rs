use super::{HostLink, writeln_stderr};
use crate::availability::PresetRow;
use crate::details::ModelChoice;
use crate::model::Model;
use crate::picker::Picker;
use crate::picker::PickerKind;
use crate::picker::PickerRow;
use serde_json::Value;
use serde_json::json;

/// Reads the default model selection through the `agent-default-model`
/// service (the dsh `agentDefaultModel.currentSelection` read).
///
/// A refused read answers the empty object so the create/resume arms carry no
/// route and the driver surfaces its own `has no provider/model` diagnostic;
/// the refusal text goes to stderr once so the cause is not silent.
pub(super) fn read_default_model(link: &HostLink) -> Value {
    use fr_wire::services::agent_default_model;
    match link.require(
        agent_default_model::SERVICE_NAME,
        agent_default_model::METHOD_CURRENT_SELECTION,
        b"{}",
    ) {
        Ok(reply) => serde_json::from_slice(&reply).unwrap_or_else(|_error| json!({})),
        Err(error) => {
            let _ = writeln_stderr(&format!(
                "fr: tui: the agent-default-model read failed ({error}); creating the session without a route"
            ));
            json!({})
        }
    }
}

/// The preset roster as the `/preset` notice renders it: `(id, display
/// label)` rows in registry order (the dsh `remoteExportList` shape; the
/// label falls back to the id). A refusal rides the error text verbatim.
pub(super) fn preset_roster(link: &HostLink) -> Result<Vec<(String, String)>, String> {
    use fr_wire::services::agent_presets;
    let reply = link.require(
        agent_presets::SERVICE_NAME,
        agent_presets::METHOD_ROSTER,
        b"{}",
    )?;
    let value: Value = serde_json::from_slice(&reply).map_err(|error| error.to_string())?;
    let rows = value
        .get("presets")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    Ok(rows
        .into_iter()
        .filter_map(|row| {
            let id = row.get("id").and_then(Value::as_str)?.to_owned();
            let label = row
                .get("name")
                .and_then(Value::as_str)
                .filter(|name| !name.is_empty())
                .unwrap_or(&id)
                .to_owned();
            Some((id, label))
        })
        .collect())
}

/// The host-backed [`crate::details::PresetLister`] the loop hands the
/// settle face, so a bare `/preset` lists the real roster.
pub(super) fn host_preset_lister(link: HostLink) -> crate::details::PresetLister {
    std::sync::Arc::new(move || preset_roster(&link))
}

/// Selects one Agent preset through the registry write chain (the dsh
/// `agentPresets.select`; the blank-session guard and the durable record
/// live in the registry, not here). The committed id is the reply.
///
/// # Errors
///
/// The registry refusal text verbatim (a locked/session-started session,
/// an unknown id, or a transport failure).
pub(super) fn select_agent_preset(
    link: &HostLink,
    session: &str,
    preset: &str,
) -> Result<String, String> {
    use fr_wire::services::agent_presets;
    let payload = json!({ "agentId": session, "agentPreset": preset });
    let bytes = serde_json::to_vec(&payload).map_err(|error| error.to_string())?;
    let reply = link.require(
        agent_presets::SERVICE_NAME,
        agent_presets::METHOD_SELECT,
        &bytes,
    )?;
    let value: Value = serde_json::from_slice(&reply).map_err(|error| error.to_string())?;
    value
        .get("agentPreset")
        .and_then(Value::as_str)
        .map(str::to_owned)
        .ok_or_else(|| "the preset select reply carried no agentPreset".to_owned())
}

/// The `/model` picker: every registered provider and the adapter's
/// advisory model rows, with the session's current route selected.
///
/// The catalog is advisory, so a provider whose model list cannot be read
/// still gets a disabled row carrying the reason — the operator sees the
/// gap instead of a silently short list.
#[expect(
    clippy::too_many_lines,
    reason = "the catalog builder walks providers and models in one ordered pass"
)]
pub(super) fn model_picker(link: &HostLink, model: &Model) -> Result<Picker, String> {
    use fr_wire::services::llm;
    let reply = link.require(llm::SERVICE_NAME, llm::METHOD_LIST_PROVIDERS, b"{}")?;
    let value: Value = serde_json::from_slice(&reply)
        .map_err(|error| format!("Model catalog reply decode failed: {error}"))?;
    let providers = value
        .get("providers")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    if providers.is_empty() {
        return Err(
            "No provider routes are registered; configure a provider before selecting a model."
                .to_owned(),
        );
    }
    let mut rows = Vec::new();
    for provider in &providers {
        let Some(id) = provider.get("id").and_then(Value::as_str) else {
            continue;
        };
        let name = provider
            .get("name")
            .and_then(Value::as_str)
            .filter(|name| !name.is_empty())
            .unwrap_or(id);
        let models = link.require(
            llm::SERVICE_NAME,
            llm::METHOD_LIST_MODELS,
            &json!({ "provider": id }).to_string().into_bytes(),
        );
        match models {
            Ok(reply) => match serde_json::from_slice::<Value>(&reply) {
                Ok(value) => {
                    let entries = value
                        .get("models")
                        .and_then(Value::as_array)
                        .cloned()
                        .unwrap_or_default();
                    if entries.is_empty() {
                        rows.push(
                            PickerRow::new(
                                format!("{id}/__no_models__"),
                                format!("{name} — no models declared"),
                                format!("provider {id}"),
                            )
                            .disabled(),
                        );
                    }
                    for entry in entries {
                        let Some(model_id) = entry.get("id").and_then(Value::as_str) else {
                            continue;
                        };
                        let label = entry
                            .get("name")
                            .and_then(Value::as_str)
                            .filter(|name| !name.is_empty())
                            .unwrap_or(model_id)
                            .to_owned();
                        let mut detail = format!("{name} · {id}/{model_id}");
                        if let Some(description) = entry
                            .get("description")
                            .and_then(Value::as_str)
                            .filter(|description| !description.is_empty())
                        {
                            detail.push_str(" · ");
                            detail.push_str(description);
                        }
                        let current = model.provider.as_deref() == Some(id)
                            && model.model.as_deref() == Some(model_id);
                        if current && let Some(effort) = &model.reasoning_effort {
                            detail.push_str(" · effort ");
                            detail.push_str(effort);
                        }
                        let mut row = PickerRow::new(format!("{id}/{model_id}"), label, detail);
                        if current {
                            row = row.current();
                        }
                        rows.push(row);
                    }
                }
                Err(error) => rows.push(
                    PickerRow::new(
                        format!("{id}/__decode__"),
                        format!("{name} — model catalog decode failed"),
                        error.to_string(),
                    )
                    .disabled(),
                ),
            },
            Err(error) => rows.push(
                PickerRow::new(
                    format!("{id}/__unavailable__"),
                    format!("{name} — model catalog unavailable"),
                    error,
                )
                .disabled(),
            ),
        }
    }
    let mut picker = Picker::new(PickerKind::Model, "Select a model route", rows);
    if let (Some(provider), Some(model_id)) = (&model.provider, &model.model) {
        let _ = picker.select_value(&format!("{provider}/{model_id}"));
    }
    Ok(picker)
}

/// The second `/model` stage: the chosen route's declared reasoning
/// efforts. `None` means the route declares none (the selection applies
/// directly).
pub(super) fn effort_picker(
    link: &HostLink,
    model: &Model,
    provider: &str,
    model_id: &str,
) -> Result<Option<Picker>, String> {
    use fr_wire::services::llm;
    let reply = link.require(
        llm::SERVICE_NAME,
        llm::METHOD_RESOLVE_MODEL_INFO,
        &json!({ "provider": provider, "model": model_id })
            .to_string()
            .into_bytes(),
    )?;
    let value: Value = serde_json::from_slice(&reply)
        .map_err(|error| format!("model metadata decode failed: {error}"))?;
    let efforts = value
        .pointer("/reasoning/efforts")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    if efforts.is_empty() {
        return Ok(None);
    }
    let default = value
        .pointer("/reasoning/defaultEffort")
        .and_then(Value::as_str);
    let mut rows = Vec::new();
    for effort in efforts {
        let Some(id) = effort.get("id").and_then(Value::as_str) else {
            continue;
        };
        let label = effort
            .get("name")
            .and_then(Value::as_str)
            .filter(|name| !name.is_empty())
            .unwrap_or(id);
        let mut detail = id.to_owned();
        if default == Some(id) {
            detail.push_str(" · default");
        }
        if let Some(description) = effort
            .get("description")
            .and_then(Value::as_str)
            .filter(|description| !description.is_empty())
        {
            detail.push_str(" · ");
            detail.push_str(description);
        }
        let mut row = PickerRow::new(id, label, detail);
        if model.reasoning_effort.as_deref() == Some(id)
            || (model.reasoning_effort.is_none() && default == Some(id))
        {
            row = row.current();
        }
        rows.push(row);
    }
    if rows.is_empty() {
        return Ok(None);
    }
    let mut picker = Picker::new(
        PickerKind::Effort,
        format!("Reasoning effort for {provider}/{model_id}"),
        rows,
    )
    .with_target(provider, model_id);
    if let Some(current) = &model.reasoning_effort {
        let _ = picker.select_value(current);
    } else if let Some(default) = default {
        let _ = picker.select_value(default);
    }
    Ok(Some(picker))
}

/// Applies one model selection through the agent live-options face and
/// updates the projection fields the footer renders.
pub(super) fn select_model(
    link: &HostLink,
    model: &mut Model,
    choice: &ModelChoice,
    running: bool,
) -> Result<String, String> {
    use fr_wire::services::{agent, session_persistence};
    validate_model_choice(link, choice)?;
    let mut payload = json!({
        "sessionId": model.session_id,
        "provider": choice.provider,
        "model": choice.model,
    });
    if let Some(effort) = &choice.reasoning_effort {
        payload["reasoningEffort"] = json!(effort);
    }
    let bytes = serde_json::to_vec(&payload).map_err(|error| error.to_string())?;
    link.require(agent::SERVICE_NAME, agent::METHOD_SET_OPTIONS, &bytes)?;
    model.provider = Some(choice.provider.clone());
    model.model = Some(choice.model.clone());
    // The pick's effort is exactly what it names (the dsh pick rule): a
    // selection without one runs the route at the provider default, so
    // the projection must not keep the previous effort either.
    choice
        .reasoning_effort
        .clone_into(&mut model.reasoning_effort);
    // A route switch invalidates the old window denominator; resolve the
    // new route's declaration (a route without one stays hidden). When the
    // selection carried no effort, the route's declared default fills the
    // footer so the border colour and the `effort` segment follow the
    // adapter's actual default instead of the previous pick.
    model.ctx_window = 0;
    crate::backfill::resolve_route_info(link, model);
    // The durable pick (the dsh `selectForNextRequest` record): a failed
    // append does not undo the live selection, exactly as the web adapter.
    let mut selection = json!({
        "provider": choice.provider,
        "model": choice.model,
    });
    if let Some(effort) = &choice.reasoning_effort {
        selection["reasoningEffort"] = json!(effort);
    }
    let append = json!({
        "id": model.session_id,
        "type": "model/selection",
        "data": selection,
    });
    if let Ok(bytes) = serde_json::to_vec(&append) {
        let _ = link.require(
            session_persistence::SERVICE_NAME,
            session_persistence::METHOD_SESSION_APPEND,
            &bytes,
        );
    }
    let effort = model
        .reasoning_effort
        .as_deref()
        .map_or(String::new(), |effort| format!(" (effort {effort})"));
    Ok(format!(
        "Model route: {}/{}{effort}. {}.",
        choice.provider,
        choice.model,
        if running {
            "Applies from the next turn"
        } else {
            "Applies from the next request"
        }
    ))
}

/// Validates one `/model` route against the live provider catalog before
/// the live options write: `SET_OPTIONS` itself would accept an unknown
/// pair and only the next request would fail, so the TUI refuses the typo
/// here with a named notice.
pub(super) fn validate_model_choice(link: &HostLink, choice: &ModelChoice) -> Result<(), String> {
    use fr_wire::services::llm;
    let reply = link
        .require(llm::SERVICE_NAME, llm::METHOD_LIST_PROVIDERS, b"{}")
        .map_err(|error| {
            format!("Model selection failed: provider catalog unavailable: {error}")
        })?;
    let value: Value = serde_json::from_slice(&reply)
        .map_err(|error| format!("Model selection failed: provider catalog decode: {error}"))?;
    let registered = value
        .get("providers")
        .and_then(Value::as_array)
        .is_some_and(|providers| {
            providers.iter().any(|provider| {
                provider.get("id").and_then(Value::as_str) == Some(&choice.provider)
            })
        });
    if !registered {
        return Err(format!(
            "Model selection failed: provider \"{}\" is not registered.",
            choice.provider
        ));
    }
    let Ok(reply) = link.require(
        llm::SERVICE_NAME,
        llm::METHOD_LIST_MODELS,
        &json!({ "provider": choice.provider })
            .to_string()
            .into_bytes(),
    ) else {
        return Ok(());
    };
    let Ok(value) = serde_json::from_slice::<Value>(&reply) else {
        return Ok(());
    };
    let models = value
        .get("models")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    if !models.is_empty()
        && !models
            .iter()
            .any(|model| model.get("id").and_then(Value::as_str) == Some(&choice.model))
    {
        return Err(format!(
            "Model selection failed: provider \"{}\" declares no model \"{}\".",
            choice.provider, choice.model
        ));
    }
    Ok(())
}

/// Reads the live `contextBreakdown` projection through the projections
/// relay, then materializes it with the token-meter owner's view. `None`
/// means the unit has not published a cell yet (or either face refused);
/// the status line simply omits the split rather than fabricating zeros.
pub(super) fn context_breakdown(link: &HostLink, session: &str) -> Option<(u64, u64, u64)> {
    use fr_wire::services::{session_projections, token_meter};
    let state_reply = link
        .require(
            session_projections::SERVICE_NAME,
            session_projections::METHOD_STATE_OF,
            &json!({ "id": session, "key": "contextBreakdown" })
                .to_string()
                .into_bytes(),
        )
        .ok()?;
    let state_value: Value = serde_json::from_slice(&state_reply).ok()?;
    let state = state_value.get("state").filter(|state| !state.is_null())?;
    let view_reply = link
        .require(
            token_meter::SERVICE_NAME,
            token_meter::METHOD_VIEW_CONTEXT_BREAKDOWN,
            &json!({ "state": state }).to_string().into_bytes(),
        )
        .ok()?;
    let view: Value = serde_json::from_slice(&view_reply).ok()?;
    let breakdown = view.get("value").unwrap_or(&view);
    Some((
        breakdown.get("systemTokens").and_then(Value::as_u64)?,
        breakdown.get("toolsTokens").and_then(Value::as_u64)?,
        breakdown.get("messageTokens").and_then(Value::as_u64)?,
    ))
}

/// The `/status` diagnostics notice: a no-request, read-only summary that
/// combines the folded projection with the agent's authoritative status.
#[expect(
    clippy::too_many_lines,
    reason = "the diagnostics table is one ordered read-only render"
)]
pub(super) fn status_notice(link: &HostLink, model: &Model) -> String {
    use fr_wire::services::agent;
    let mut status = if model.running { "running" } else { "idle" }.to_owned();
    let mut provider = model.provider.clone();
    let mut model_id = model.model.clone();
    if let Ok(bytes) = serde_json::to_vec(&json!({ "sessionId": model.session_id }))
        && let Ok(reply) = link.require(agent::SERVICE_NAME, agent::METHOD_STATUS, &bytes)
        && let Ok(value) = serde_json::from_slice::<Value>(&reply)
    {
        if let Some(word) = value.get("status").and_then(Value::as_str) {
            word.clone_into(&mut status);
        }
        if let Some(word) = value.get("provider").and_then(Value::as_str) {
            provider = Some(word.to_owned());
        }
        if let Some(word) = value.get("model").and_then(Value::as_str) {
            model_id = Some(word.to_owned());
        }
    }
    let route = match (&provider, &model_id) {
        (Some(provider), Some(model_id)) => format!("{provider}/{model_id}"),
        (Some(provider), None) => format!("{provider}/?"),
        (None, Some(model_id)) => format!("?/{model_id}"),
        (None, None) => "none".to_owned(),
    };
    let effort = model
        .reasoning_effort
        .as_deref()
        .map_or_else(|| "default".to_owned(), str::to_owned);
    let context_used = model.context_used_tokens().unwrap_or(0);
    let context = model.context_percent().map_or_else(
        || {
            if model.ctx_window == 0 {
                format!("used {context_used} · window not declared")
            } else {
                format!("used {context_used} / {}", model.ctx_window)
            }
        },
        |percent| format!("{context_used} / {} ({percent:.0}%)", model.ctx_window),
    );
    let cache = model.cache_hit_percent().map_or_else(
        || {
            format!(
                "read {} · write {}",
                model.usage_cache_read, model.usage_cache_write
            )
        },
        |hit| {
            format!(
                "read {} · write {} · hit {hit:.1}%",
                model.usage_cache_read, model.usage_cache_write
            )
        },
    );
    let mut lines = vec![
        "Session status".to_owned(),
        format!("  session      {}", model.session_id),
        format!(
            "  title        {}",
            model.title.as_deref().unwrap_or("(none)")
        ),
        format!("  directory    {}", model.cwd),
        format!("  route        {route} · effort {effort}"),
        format!("  permissions  {}", model.preset),
        format!(
            "  sandbox      {}",
            model.sandbox_mode.as_deref().unwrap_or("(default)")
        ),
        format!(
            "  approval     {}",
            model.approval_policy.as_deref().unwrap_or("(default)")
        ),
        format!(
            "  agent preset {}",
            model.agent_preset.as_deref().unwrap_or("(plain native)")
        ),
        format!("  status       {status} · turn {}", model.turn),
        format!("  queue        {} pending", model.queue.len()),
        format!(
            "  tokens       in {} · out {} · cache {cache}",
            model.usage_in, model.usage_out
        ),
        format!("  context      {context}"),
    ];
    if let Some((system, tools, messages)) = context_breakdown(link, &model.session_id) {
        lines.push(format!(
            "  ctx split    system {system} · tools {tools} · messages {messages}"
        ));
    }
    lines.extend([
        format!(
            "  plan mode    {}",
            if model.plan_active {
                "active"
            } else {
                "inactive"
            }
        ),
        format!(
            "  goal         {}",
            model.goal_phase.as_deref().unwrap_or("(none)")
        ),
        format!(
            "  subagents    {} known · {} running",
            model.subagents.len(),
            model.running_delegations().len()
        ),
    ]);
    if let Some(failure) = &model.failure {
        lines.push(format!("  last error   {failure}"));
    }
    lines.join("\n")
}

/// The wall clock in epoch milliseconds (the renderer's `now` for ages).
pub(super) fn current_epoch_ms() -> i64 {
    i64::try_from(
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |duration| duration.as_millis()),
    )
    .unwrap_or(0)
}

/// Resolves the Agent preset a fresh session should run (the dsh
/// Resolves the Agent preset a fresh session should run (the dsh
/// `composeAgent(undefined)` default arm: `presets.resolve(undefined)` =
/// the registry's `selected-default ?? default`).
///
/// The roster is optional: a build composing no registry refuses the
/// resolve, which is the dsh `presets === undefined` arm and leaves the
/// session plain native. A refusal is a stderr diagnostic, never a
/// create blocker — a TUI that could not start a session because a preset
/// face hiccuped would be worse than one that starts plain native and
/// says so.
pub(super) fn resolve_default_agent_preset(link: &HostLink) -> Option<String> {
    match resolve_agent_preset(link, None) {
        Ok(preset) => Some(preset),
        Err(error) => {
            let _ = writeln_stderr(&format!(
                "fr: tui: the preset resolve failed ({error}); creating the session plain native"
            ));
            None
        }
    }
}

/// Resolves one preset (the dsh `resolve(id?)`): a named id, or the
/// registry default when `id` is `None`. An empty body is the resolve-
/// the-default payload the wire face accepts.
///
/// # Errors
///
/// The transport refusal text (a registry not composed, or a write
/// failure); the domain `agent-preset/not-found` rides the same text so
/// the caller can print it verbatim.
pub(super) fn resolve_agent_preset(link: &HostLink, id: Option<&str>) -> Result<String, String> {
    use fr_wire::services::agent_presets;
    let request = id.map_or_else(|| json!({}), |id| json!({ "agentPreset": id }));
    let bytes = serde_json::to_vec(&request).map_err(|error| error.to_string())?;
    let reply = link.require(
        agent_presets::SERVICE_NAME,
        agent_presets::METHOD_RESOLVE,
        &bytes,
    )?;
    serde_json::from_slice::<Value>(&reply)
        .ok()
        .and_then(|value| {
            value
                .get("agentPreset")
                .and_then(Value::as_str)
                .filter(|id| !id.is_empty())
                .map(str::to_owned)
        })
        .ok_or_else(|| "the preset resolve reply carried no agentPreset".to_owned())
}

/// Reads one preset's flattened plugin rows from the compositions face.
pub(super) fn fetch_preset_rows(link: &HostLink, preset: &str) -> Option<Vec<PresetRow>> {
    let reply = link
        .require(
            fr_wire::services::agent_presets::SERVICE_NAME,
            fr_wire::services::agent_presets::METHOD_COMPOSITIONS,
            b"{}",
        )
        .ok()?;
    let value: Value = serde_json::from_slice(&reply).ok()?;
    let group = value
        .get("agentPresets")?
        .as_array()?
        .iter()
        .find(|group| group.get("id").and_then(Value::as_str) == Some(preset))?;
    let rows = group.get("rows")?.as_array()?;
    Some(rows.iter().filter_map(preset_row_from_json).collect())
}

/// Decodes one compositions row.
pub(super) fn preset_row_from_json(row: &Value) -> Option<PresetRow> {
    let module_name = row.get("moduleName")?.as_str()?.to_owned();
    let entry_id = row
        .get("entryId")
        .and_then(Value::as_str)
        .map(str::to_owned);
    let enabled = row.get("enabled").and_then(Value::as_bool)?;
    Some(PresetRow {
        entry_id,
        module_name,
        enabled,
    })
}

/// Collects modules the loaded patch explicitly disabled (an absent module
/// keeps the shipped bundle's enabled state).
pub(super) fn fetch_disabled_modules(link: &HostLink) -> std::collections::BTreeSet<String> {
    let Ok(reply) = link.require(
        fr_wire::services::plugin_inventory::SERVICE_NAME,
        fr_wire::services::plugin_inventory::METHOD_LIST,
        b"{}",
    ) else {
        return std::collections::BTreeSet::new();
    };
    let Ok(value) = serde_json::from_slice::<Value>(&reply) else {
        return std::collections::BTreeSet::new();
    };
    let Some(entries) = value.get("entries").and_then(Value::as_array) else {
        return std::collections::BTreeSet::new();
    };
    let mut seen = std::collections::BTreeSet::new();
    let mut enabled = std::collections::BTreeSet::new();
    for entry in entries {
        let Some(module) = entry.get("moduleName").and_then(Value::as_str) else {
            continue;
        };
        seen.insert(module.to_owned());
        if entry.get("enabled").and_then(Value::as_bool) == Some(true) {
            enabled.insert(module.to_owned());
        }
    }
    seen.into_iter()
        .filter(|module| !enabled.contains(module))
        .collect()
}

/// Cycles the permission preset in the catalog's declaration order (the
/// dsh `permissionPresets.catalog` read; the built-in three are the
/// fallback when the face is absent).
pub(super) fn cycle_preset(link: &HostLink, model: &mut Model, session: &str) -> Option<String> {
    let catalog = permission_catalog(link);
    let fallback = [
        "read-only".to_owned(),
        "workspace-write".to_owned(),
        "danger-full-access".to_owned(),
    ];
    let presets: &[String] = if catalog.is_empty() {
        &fallback
    } else {
        &catalog
    };
    let current = presets
        .iter()
        .position(|preset| preset == &model.preset)
        .unwrap_or_else(|| presets.len().saturating_sub(1));
    let next = presets[(current + 1) % presets.len()].as_str();
    let payload = json!({ "agent": session, "rawInput": next });
    let bytes = serde_json::to_vec(&payload).ok()?;
    let reply = link
        .require(
            fr_wire::services::permission_presets::SERVICE_NAME,
            fr_wire::services::permission_presets::METHOD_COMMAND,
            &bytes,
        )
        .ok()?;
    let value: Value = serde_json::from_slice(&reply).ok()?;
    let success = value.get("kind").and_then(Value::as_str) == Some("success");
    if success {
        next.clone_into(&mut model.preset);
    }
    success.then(|| next.to_owned())
}

/// The permission preset values from the catalog face (empty when the
/// service is absent or declares no options).
pub(super) fn permission_catalog(link: &HostLink) -> Vec<String> {
    use fr_wire::services::permission_presets;
    let Ok(reply) = link.require(
        permission_presets::SERVICE_NAME,
        permission_presets::METHOD_CATALOG,
        b"{}",
    ) else {
        return Vec::new();
    };
    let Ok(value) = serde_json::from_slice::<Value>(&reply) else {
        return Vec::new();
    };
    value
        .get("options")
        .and_then(Value::as_array)
        .map(|options| {
            options
                .iter()
                .filter_map(|option| option.get("value").and_then(Value::as_str))
                .map(str::to_owned)
                .collect()
        })
        .unwrap_or_default()
}
