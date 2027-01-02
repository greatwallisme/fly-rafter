// Rust guideline compliant 2026-12-31
//! The `session/create` write face (dsh `SessionCommandController.create`):
//! named-Session placement and reuse, Agent creation/resume, preset selection,
//! workspace attachment, and the dsh refusal mappings.

use serde_json::{Value, json};

use fr_wire::services::{
    agent, agent_presets as agent_presets_wire, session_persistence, session_projections, workspace,
};
use fr_wire::web_rpc::{RpcError, RpcResult};

use crate::services::Services;

/// The state of a named Session in `session/create` (the dsh `claim` arms).
enum NamedSession {
    /// No stored record and no live Agent: a new Session is created under
    /// the requested id.
    Absent,
    /// A live Agent, with its stored header when one is materialized.
    Live(Option<Value>),
    /// A stored Session header with no live Agent.
    Stored(Value),
}

impl NamedSession {
    /// Whether a live Agent owns the Session.
    const fn is_live(&self) -> bool {
        matches!(self, Self::Live(_))
    }

    /// The stored header, when one was read.
    const fn header(&self) -> Option<&Value> {
        match self {
            Self::Live(header) => header.as_ref(),
            Self::Stored(header) => Some(header),
            Self::Absent => None,
        }
    }
}

/// Reads one named Session's state: the live probe first (so a live Session
/// reads its live turn boundary rather than a lagging cache), then the stored
/// header, else absent.
fn named_session_state(services: &dyn Services, session_id: &str) -> Result<NamedSession, String> {
    let live = services
        .call(
            agent::SERVICE_NAME,
            agent::METHOD_LIVE_SET,
            &json!({ "sessionIds": [session_id] }),
        )?
        .get("live")
        .and_then(|live| live.get(session_id))
        .and_then(Value::as_bool)
        .unwrap_or(false);
    if live {
        // The stored header is optional for a live Session (it may not be
        // materialized yet); a listing failure falls back to the live log
        // header read in the cwd check.
        return Ok(NamedSession::Live(
            super::stored_header(services, session_id).ok().flatten(),
        ));
    }
    Ok(super::stored_header(services, session_id)?
        .map_or_else(|| NamedSession::Absent, NamedSession::Stored))
}

/// The header facts one existing named Session exposes for the create
/// placement checks: its recorded cwd and whether subagent routing owns it.
struct ExistingSessionFacts {
    /// The recorded working directory, when the header names one.
    cwd: Option<String>,
    /// Whether the header's origin is `subagent`.
    subagent: bool,
}

/// Reads one existing named Session's placement facts: the stored header's,
/// or the live Session's log header when no stored header exists yet.
fn named_session_facts(
    services: &dyn Services,
    session_id: &str,
    state: &NamedSession,
) -> Result<ExistingSessionFacts, String> {
    let header = if let Some(header) = state.header() {
        header.clone()
    } else if state.is_live() {
        let reply = services.call(
            session_persistence::SERVICE_NAME,
            session_persistence::METHOD_SESSION_READ,
            &json!({ "id": session_id }),
        )?;
        reply.get("header").cloned().unwrap_or(Value::Null)
    } else {
        Value::Null
    };
    Ok(ExistingSessionFacts {
        cwd: header.get("cwd").and_then(Value::as_str).map(str::to_owned),
        subagent: header.get("origin").and_then(Value::as_str) == Some("subagent"),
    })
}

/// Whether a Session's recorded directory names the requested directory (the
/// dsh `namesDirectory`: the recorded spelling, or a spelling whose resolved
/// target is the same directory).
fn names_directory(services: &dyn Services, recorded: Option<&str>, requested: &str) -> bool {
    let Some(recorded) = recorded else {
        return false;
    };
    if recorded == requested {
        return true;
    }
    let resolved = |path: &str| {
        services
            .fs_resolve(path)
            .ok()
            .and_then(Result::ok)
            .map(|target| target.target_key)
    };
    match (resolved(recorded), resolved(requested)) {
        (Some(left), Some(right)) => left == right,
        _ => false,
    }
}

/// The dsh `session/conflict` refusal for a named Session recorded under
/// another directory (or none).
fn cwd_conflict(session_id: &str, recorded: Option<&str>, requested: &str) -> RpcResult {
    let (message, details) = recorded.map_or_else(
        || {
            (
                format!(
                    "session \"{session_id}\" records no cwd and cannot be adopted for \"{requested}\""
                ),
                json!({ "sessionId": session_id, "requestedCwd": requested }),
            )
        },
        |existing| {
            (
                format!(
                    "session \"{session_id}\" belongs to \"{existing}\", not \"{requested}\""
                ),
                json!({
                    "sessionId": session_id,
                    "requestedCwd": requested,
                    "existingCwd": existing,
                }),
            )
        },
    );
    super::failure("session/conflict", message, details)
}

/// Whether one turn boundary reports a started turn (the dsh `isBlank`
/// complement).
fn boundary_started(boundary: &Value) -> bool {
    boundary
        .get("openTurnStartSeq")
        .is_some_and(|open| !open.is_null())
        || boundary
            .get("lastTurn")
            .and_then(Value::as_u64)
            .unwrap_or(0)
            > 0
}

/// Whether a stored Session is blank: its stored log has no `turn/start`
/// event (the dsh `claim` check). A log read failure refuses reuse.
fn stored_session_blank(services: &dyn Services, session_id: &str) -> bool {
    match services.call(
        session_persistence::SERVICE_NAME,
        session_persistence::METHOD_PERSISTED_COLD_READ,
        &json!({ "id": session_id }),
    ) {
        Ok(reply) => reply
            .get("log")
            .and_then(|log| log.get("events"))
            .and_then(Value::as_array)
            .is_some_and(|events| {
                !events
                    .iter()
                    .any(|event| event.get("type").and_then(Value::as_str) == Some("turn/start"))
            }),
        Err(error) => {
            eprintln!(
                "fr-web-api: session create: the stored log read for \"{session_id}\" failed; refusing reuse: {error}"
            );
            false
        }
    }
}

/// Whether one existing Session is blank: no started turn. A live Session
/// reads its live `turnBoundary`; a stored one reads its stored log.
fn named_session_blank(services: &dyn Services, session_id: &str, state: &NamedSession) -> bool {
    if state.is_live() {
        return projection_state_of(services, session_id, "turnBoundary")
            .is_some_and(|boundary| !boundary_started(&boundary));
    }
    stored_session_blank(services, session_id)
}

/// Whether an existing named Session may be reused by `session/create`: it is
/// not archived, belongs to the requested Workspace when one is named, and
/// is blank (the dsh `commands.ts` reusable predicate plus `!turn/start`).
///
/// # Errors
///
/// The workspace baseline read failure.
fn reusable_named_session(
    services: &dyn Services,
    workspace_id: Option<&str>,
    session_id: &str,
    state: &NamedSession,
) -> Result<bool, String> {
    let baseline = services.call(
        workspace::SERVICE_NAME,
        workspace::METHOD_BASELINE,
        &json!({}),
    )?;
    let archived = baseline
        .get("archivedSessionIds")
        .and_then(Value::as_array)
        .is_some_and(|ids| ids.iter().any(|id| id.as_str() == Some(session_id)));
    if archived {
        return Ok(false);
    }
    if let Some(workspace_id) = workspace_id {
        let member = baseline
            .get("items")
            .and_then(Value::as_array)
            .is_some_and(|items| {
                items.iter().any(|item| {
                    item.get("workspaceId").and_then(Value::as_str) == Some(workspace_id)
                        && item
                            .get("sessionIds")
                            .and_then(Value::as_array)
                            .is_some_and(|ids| ids.iter().any(|id| id.as_str() == Some(session_id)))
                })
            });
        if !member {
            return Ok(false);
        }
    }
    Ok(named_session_blank(services, session_id, state))
}

/// Selects one preset on a live reused Session (the dsh `presets.select`).
///
/// # Errors
///
/// The registry refusal; `Ok(false)` reports the `agent-preset/locked`
/// refusal (the caller mints a new Session instead).
#[expect(
    clippy::result_large_err,
    reason = "RpcResult is the wire error document and is intentionally rich; boxing it would only relocate the same bytes"
)]
fn select_preset(
    services: &dyn Services,
    session_id: &str,
    preset: &str,
) -> Result<bool, RpcResult> {
    match services.call(
        agent_presets_wire::SERVICE_NAME,
        agent_presets_wire::METHOD_SELECT,
        &json!({ "agentId": session_id, "agentPreset": preset }),
    ) {
        Ok(_) => Ok(true),
        Err(text) if text.contains("agent-preset/locked") => Ok(false),
        Err(text) => Err(preset_refusal(&text)),
    }
}

/// The Session's current preset from its projection, when one is recorded.
fn current_preset(services: &dyn Services, session_id: &str) -> Option<String> {
    projection_state_of(services, session_id, "agentPreset")
        .and_then(|state| state.as_str().map(str::to_owned))
}

/// Disposes a Session resumed during a reuse attempt that the post-resume
/// blank or preset check declined (best-effort with a diagnostic).
fn dispose_agent(services: &dyn Services, session_id: &str) {
    if let Err(error) = services.call(
        agent::SERVICE_NAME,
        agent::METHOD_DISPOSE,
        &json!({ "sessionId": session_id }),
    ) {
        eprintln!(
            "fr-web-api: session create: disposing the resumed session \"{session_id}\" failed: {error}"
        );
    }
}

/// Creates one Agent Session under `session_id`, spreads the default route,
/// and records the resolved preset selection (the dsh `createAgent` +
/// `reuseSetup` append).
///
/// # Errors
///
/// The Agent create or preset-selection append refusal.
#[expect(
    clippy::result_large_err,
    reason = "RpcResult is the wire error document and is intentionally rich; boxing it would only relocate the same bytes"
)]
fn create_agent_session(
    services: &dyn Services,
    session_id: &str,
    cwd: &str,
    preset: Option<&str>,
    selection: Option<&Value>,
) -> Result<String, RpcResult> {
    let mut request = json!({
        "sessionId": session_id,
        "cwd": cwd,
        "meta": { "cwd": cwd },
    });
    if let Some(preset) = preset {
        request["meta"]["agentPreset"] = json!(preset);
    }
    super::apply_default_route(&mut request, selection);
    let reply = services
        .call(agent::SERVICE_NAME, agent::METHOD_CREATE, &request)
        .map_err(|error| super::internal(format!("failed to create session: {error}")))?;
    let created = reply
        .get("sessionId")
        .and_then(Value::as_str)
        .unwrap_or(session_id)
        .to_owned();
    // The durable selection record (the dsh `agent.ts:537`
    // `agent.session.append('agent-preset/selected', …)` inside
    // `reuseSetup`, and the driver-side registry the projection fold
    // advances on): without it the `agentPreset` projection stays null, the
    // driver mount resolves nothing, and the session runs plain native while
    // its header line and this reply both claim the preset. A
    // session-persistence failure refuses the create reply rather than
    // answering a metadata lie.
    if let Some(preset) = preset
        && services
            .call(
                session_persistence::SERVICE_NAME,
                session_persistence::METHOD_SESSION_APPEND,
                &json!({
                    "id": created,
                    "type": "agent-preset/selected",
                    "data": { "agentPreset": preset },
                }),
            )
            .is_err()
    {
        return Err(super::internal(
            "failed to record the session preset selection: the session append failed",
        ));
    }
    Ok(created)
}

/// Reuses an existing named Session: resumes a stored one, re-checks its
/// blankness under the acquired live Session, and selects the requested
/// preset when it differs from the recorded one.
///
/// # Errors
///
/// The resume, preset-select, or blankness-read refusal. `Ok(false)` reports
/// that the Session was declined after resume (started or preset-locked): the
/// resumed Agent is disposed and the caller mints a fresh Session.
#[expect(
    clippy::result_large_err,
    reason = "RpcResult is the wire error document and is intentionally rich; boxing it would only relocate the same bytes"
)]
fn reuse_agent_session(
    services: &dyn Services,
    session_id: &str,
    state: &NamedSession,
    preset: Option<&str>,
    selection: Option<&Value>,
) -> Result<bool, RpcResult> {
    if !state.is_live() {
        let mut resume = json!({ "sessionId": session_id });
        super::apply_default_route(&mut resume, selection);
        if let Err(error) = services.call(agent::SERVICE_NAME, agent::METHOD_RESUME, &resume) {
            return Err(super::internal(format!(
                "failed to resume session \"{session_id}\": {error}"
            )));
        }
        // Re-check blankness under the acquired live Session (the dsh
        // `reuseSetup` StartedSinceObserved arm).
        if !named_session_blank(services, session_id, &NamedSession::Live(None)) {
            dispose_agent(services, session_id);
            return Ok(false);
        }
    }
    let Some(preset) = preset else {
        return Ok(true);
    };
    if current_preset(services, session_id).as_deref() == Some(preset) {
        return Ok(true);
    }
    if select_preset(services, session_id, preset)? {
        return Ok(true);
    }
    if !state.is_live() {
        dispose_agent(services, session_id);
    }
    Ok(false)
}

/// Resolves the preset a create runs (the dsh `composeAgent` chain): a named
/// preset through the registry's `readDocument` resolve face, else the
/// roster default (`None` for an empty roster or an unreadable registry).
///
/// # Errors
///
/// The registry refusal document or the default-resolve refusal.
fn resolve_create_preset(
    services: &dyn Services,
    requested: Option<&str>,
) -> Result<Option<String>, Box<RpcResult>> {
    let Some(requested) = requested else {
        // The dsh `composeAgent(undefined)` resolve: `presets.resolve(undefined)`
        // = the registry's defaultId, so a session naming none still mounts a
        // composition. See [`resolve_default_preset`] for the three outcomes.
        return resolve_default_preset(services);
    };
    match services.call(
        agent_presets_wire::SERVICE_NAME,
        agent_presets_wire::METHOD_READ_DOCUMENT,
        &json!({ "agentPreset": requested }),
    ) {
        // The registry's not-found/invalid refusals ride verbatim (the
        // adapter projects them); readDocument doubles as the resolve face
        // (the metadata read the resolve carries).
        Err(text) => Err(Box::new(preset_refusal(&text))),
        Ok(_) => Ok(Some(requested.to_owned())),
    }
}

/// Creates (or reuses) a session (the dsh `SessionCommandController.create`).
pub(super) fn create(services: &dyn Services, args: &Value) -> RpcResult {
    if args.get("workspaceId").is_some() && args.get("cwd").is_some() {
        return super::bad_request("session.create accepts workspaceId or cwd, not both");
    }
    let workspace_id = args.get("workspaceId").and_then(Value::as_str);
    // The dsh `SessionCommandController.create` location arms
    // (`commands.ts:120-123`): a named workspace resolves to its path and
    // is the session's cwd; an unknown id refuses `workspace/not-found`
    // before anything is created.
    let cwd = match create_location(services, workspace_id, args) {
        Ok(cwd) => cwd,
        Err(refusal) => return *refusal,
    };
    let named = args.get("sessionId").and_then(Value::as_str);
    let state = match named {
        Some(named) => match named_session_state(services, named) {
            Ok(state) => Some(state),
            Err(error) => {
                return super::internal(format!("failed to inspect session \"{named}\": {error}"));
            }
        },
        None => None,
    };
    // An existing named Session owned by subagent routing is refused, and it
    // must name the requested directory (the dsh `claim` ownership and
    // `namesDirectory` arms).
    if let Some(named) = named
        && let Some(state) = state.as_ref()
        && !matches!(state, NamedSession::Absent)
    {
        let facts = match named_session_facts(services, named, state) {
            Ok(facts) => facts,
            Err(error) => {
                return super::internal(format!(
                    "failed to read the placement facts of session \"{named}\": {error}"
                ));
            }
        };
        if facts.subagent {
            return super::failure(
                "session/agent-busy",
                format!("session \"{named}\" is owned by subagent routing"),
                json!({ "reason": "use subagent delivery for this child session" }),
            );
        }
        if !names_directory(services, facts.cwd.as_deref(), &cwd) {
            return cwd_conflict(named, facts.cwd.as_deref(), &cwd);
        }
    }
    // A named Session that does not exist yet is created under that id; an
    // existing one is reused only while it is an unarchived member of the
    // requested Workspace (when one is named) and blank, and every other
    // existing named request mints a new Session and leaves the named one
    // untouched (the dsh `claim` arms).
    let (session_id, reused) = match (named, state.as_ref()) {
        (Some(named), Some(NamedSession::Absent)) => (named.to_owned(), false),
        (Some(named), Some(state)) => {
            match reusable_named_session(services, workspace_id, named, state) {
                Ok(true) => (named.to_owned(), true),
                Ok(false) => (super::mint_session_id(), false),
                Err(error) => {
                    return super::internal(format!(
                        "failed to check the workspace placement of session \"{named}\": {error}"
                    ));
                }
            }
        }
        _ => (super::mint_session_id(), false),
    };
    let resolved_preset =
        match resolve_create_preset(services, args.get("agentPreset").and_then(Value::as_str)) {
            Ok(preset) => preset,
            Err(refusal) => return *refusal,
        };
    // The route the created driver starts on (the dsh `agents.createSession`'s
    // `agentOptions: this.agentOptions()`, `session-controller/src/agent.ts`).
    // Without it the driver fails its first turn with its own
    // `has no provider/model` diagnostic, which is exactly the W6-f defect.
    let selection = super::default_selection(services);
    let created = if reused {
        let state = state.as_ref().unwrap_or(&NamedSession::Absent);
        match reuse_agent_session(
            services,
            &session_id,
            state,
            resolved_preset.as_deref(),
            selection.as_ref(),
        ) {
            Ok(true) => session_id.clone(),
            Ok(false) => {
                // Declined after resume (started or preset-locked): mint a
                // fresh Session and leave the named one untouched.
                let minted = super::mint_session_id();
                match create_agent_session(
                    services,
                    &minted,
                    &cwd,
                    resolved_preset.as_deref(),
                    selection.as_ref(),
                ) {
                    Ok(created) => created,
                    Err(refusal) => return refusal,
                }
            }
            Err(refusal) => return refusal,
        }
    } else {
        match create_agent_session(
            services,
            &session_id,
            &cwd,
            resolved_preset.as_deref(),
            selection.as_ref(),
        ) {
            Ok(created) => created,
            Err(refusal) => return refusal,
        }
    };
    created_value(services, workspace_id, &created, resolved_preset.as_deref())
}

/// The successful create reply, including the dsh attach arm (a named
/// workspace accounts the session right after the Agent exists,
/// `commands.ts:137-147`; a refused attach answers
/// `session/workspace-attach-failed` while the created session stays
/// published).
fn created_value(
    services: &dyn Services,
    workspace_id: Option<&str>,
    created: &str,
    preset: Option<&str>,
) -> RpcResult {
    if let Some(id) = workspace_id
        && let Err(error) = services.call(
            workspace::SERVICE_NAME,
            workspace::METHOD_ATTACH_SESSION,
            &json!({ "workspaceId": id, "sessionId": created }),
        )
    {
        return super::failure(
            "session/workspace-attach-failed",
            format!(
                "session \"{created}\" was created but could not attach to workspace \"{id}\": {error}"
            ),
            json!({ "sessionId": created, "workspaceId": id }),
        );
    }
    let mut value = serde_json::Map::new();
    value.insert("sessionId".to_owned(), json!(created));
    if let Some(preset) = preset {
        value.insert("agentPreset".to_owned(), json!(preset));
    }
    RpcResult::value(Value::Object(value))
}

/// The session's cwd for one create call (the dsh `commands.ts:120-123`
/// location arms): a named workspace's path, else the explicit cwd, else
/// the default directory.
///
/// # Errors
///
/// The workspace resolution refusing (`workspace/not-found` or the baseline
/// read failure).
fn create_location(
    services: &dyn Services,
    workspace_id: Option<&str>,
    args: &Value,
) -> Result<String, Box<RpcResult>> {
    if let Some(id) = workspace_id {
        return workspace_path_of(services, id);
    }
    Ok(args
        .get("cwd")
        .and_then(Value::as_str)
        .filter(|cwd| !cwd.is_empty())
        .map_or_else(super::default_cwd, str::to_owned))
}

/// Resolves one workspace id to its canonical path (the dsh
/// `workspaceRegistry.get(id)?.path`).
///
/// # Errors
///
/// The baseline read failing (`gateway/internal`), or the id naming no
/// workspace (`workspace/not-found`).
fn workspace_path_of(
    services: &dyn Services,
    workspace_id: &str,
) -> Result<String, Box<RpcResult>> {
    let baseline = services
        .call(
            workspace::SERVICE_NAME,
            workspace::METHOD_BASELINE,
            &json!({}),
        )
        .map_err(|error| {
            Box::new(super::internal(format!(
                "failed to resolve workspace \"{workspace_id}\": {error}"
            )))
        })?;
    let items = baseline
        .get("items")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    items
        .into_iter()
        .find(|item| item.get("workspaceId").and_then(Value::as_str) == Some(workspace_id))
        .and_then(|item| item.get("path").and_then(Value::as_str).map(str::to_owned))
        .ok_or_else(|| {
            Box::new(super::failure(
                "workspace/not-found",
                format!("workspace \"{workspace_id}\" not found"),
                json!({ "workspaceId": workspace_id }),
            ))
        })
}

/// The dsh `composeAgent(undefined)` default resolve; three outcomes:
///
/// - `Ok(Some(id))`: a roster default the declaration still carries
///   (the `readDocument` resolve face already validated it).
/// - `Ok(None)`: no default to compose — the empty roster (the dsh
///   `presets === undefined` arm) or an unreadable registry (the
///   transport-failure judgment: degrade to plain native with a stderr
///   line, never fabricate).
/// - `Err(refusal)`: the non-empty roster stamps no default (a
///   `selected-default` left the assembly), or the declared default
///   refuses `readDocument`. The dsh `resolve(undefined)` throws
///   not-found here; a silent plain-native downgrade would strip the
///   composition from every new session with no operator signal.
fn resolve_default_preset(services: &dyn Services) -> Result<Option<String>, Box<RpcResult>> {
    let reply = match services.call(
        agent_presets_wire::SERVICE_NAME,
        agent_presets_wire::METHOD_ROSTER,
        &json!({}),
    ) {
        Ok(reply) => reply,
        Err(error) => {
            eprintln!(
                "fr-web-api: session create: the preset roster read failed; composing plain native: {error}"
            );
            return Ok(None);
        }
    };
    let rows = reply
        .get("presets")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    let default_id = rows
        .iter()
        .find(|row| row.get("isDefault").and_then(Value::as_bool) == Some(true))
        .and_then(|row| row.get("id"))
        .and_then(Value::as_str);
    match default_id {
        // The empty roster is the dsh `presets === undefined` arm (no
        // registry rows composed): plain native.
        None if rows.is_empty() => Ok(None),
        // A non-empty roster with no default stamp: the dsh resolve
        // throw (`agent-preset/not-found` with the declared ids as
        // `available`).
        None => {
            let available: Vec<&str> = rows
                .iter()
                .filter_map(|row| row.get("id").and_then(Value::as_str))
                .collect();
            Err(Box::new(RpcResult::failure(RpcError::new(
                "agent-preset/not-found",
                "the deployment composes no default agent preset",
                json!({ "available": available }),
            ))))
        }
        Some(default_id) => match services.call(
            agent_presets_wire::SERVICE_NAME,
            agent_presets_wire::METHOD_READ_DOCUMENT,
            &json!({ "agentPreset": default_id }),
        ) {
            Err(text) => Err(Box::new(preset_refusal(&text))),
            Ok(_) => Ok(Some(default_id.to_owned())),
        },
    }
}

/// Reads one projection state through the relay (the blank judgment's
/// data source; `None` when the relay is absent or the state is null).
fn projection_state_of(services: &dyn Services, session_id: &str, key: &str) -> Option<Value> {
    let payload = json!({ "id": session_id, "key": key });
    let reply = services
        .call(
            session_projections::SERVICE_NAME,
            session_projections::METHOD_STATE_OF,
            &payload,
        )
        .ok()?;
    match reply.get("state") {
        None | Some(Value::Null) => None,
        Some(state) => Some(state.clone()),
    }
}

/// Projects one registry refusal (the not-found/invalid documents ride
/// verbatim; a transport failure is `gateway/internal` — the settings
/// adapter's envelope-unwrapping judgment).
fn preset_refusal(text: &str) -> RpcResult {
    let mut candidate = serde_json::from_str::<Value>(text).ok();
    if let Some(document) = candidate.as_ref()
        && document.get("error").is_none()
        && let Some(message) = document.get("message").and_then(Value::as_str)
        && let Some(position) = message.find("failed: ")
    {
        candidate = serde_json::from_str(&message[position + "failed: ".len()..]).ok();
    }
    if let Some(error) = candidate
        .as_ref()
        .and_then(|document| document.get("error"))
    {
        return RpcResult::failure(RpcError::new(
            error
                .get("code")
                .and_then(Value::as_str)
                .unwrap_or(fr_wire::web_rpc::CODE_INTERNAL),
            error
                .get("message")
                .and_then(Value::as_str)
                .unwrap_or("the preset registry refused"),
            error.get("details").cloned().unwrap_or_else(|| json!({})),
        ));
    }
    super::internal(format!("failed to resolve the agent preset: {text}"))
}

/// Maps one cold-session resume refusal (the dsh `resolveAgent` error arms):
/// not found → `session/not-found`; another writer's lease →
/// `session/writer-held` (details `{sessionId}`); anything else stays
/// `gateway/internal`.
pub(super) fn resume_failure(session_id: &str, error: &str) -> RpcResult {
    if error.contains("not found") {
        return super::failure(
            "session/not-found",
            format!("session \"{session_id}\" not found"),
            json!({ "sessionId": session_id }),
        );
    }
    if let Some(message) = fr_wire::outbound::coded_error_detail(error, "session/writer-held") {
        return super::failure(
            "session/writer-held",
            message,
            json!({ "sessionId": session_id }),
        );
    }
    super::internal(format!("session resume failed: {error}"))
}
