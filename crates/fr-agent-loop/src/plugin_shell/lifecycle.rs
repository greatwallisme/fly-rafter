use super::{
    CreateRequest, LiveSetRequest, METHOD_CANCEL, METHOD_CREATE, METHOD_CREATE_FROM_DATA,
    METHOD_DISPOSE, METHOD_FOLD, METHOD_FOLD_INBOX, METHOD_FOLLOWUP, METHOD_INBOX_MUTATE,
    METHOD_INJECT, METHOD_LIVE, METHOD_LIVE_SET, METHOD_MAINTENANCE_BEGIN, METHOD_MAINTENANCE_END,
    METHOD_MAINTENANCE_POLL, METHOD_REALM_ADOPT, METHOD_RESUME, METHOD_SEND, METHOD_SET_OPTIONS,
    METHOD_STATUS, METHOD_STEER, METHOD_VIEW_INBOX, ResumeRequest, SERVICE_NAME, SessionRequest,
    Shared, ShellState, dispatch, parse, session_mailbox,
};
use crate::agent_events::AgentEvents;
use crate::configured_agents::ConfiguredCall;
use crate::configured_agents::FailureReport;
use crate::driver::AgentOptions;
use crate::driver::LoopDriver;
use crate::driver_factory::MountReady;
use crate::driver_factory::MountReadyGuard;
use crate::driver_factory::production_deps;
use crate::driver_factory::spawn_driver;
use crate::driver_factory::validated_max_tokens;
use crate::outbound::Outbound;
use crate::realm_parent::REALM_ADOPT_PAYLOAD;
use crate::realm_parent::Role;
use crate::realm_parent::SpawnedRealm;
use crate::realm_parent::own_artifact_path;
use crate::realm_parent::validate_realm_adopt_payload;
use crate::session_reads::SessionReadsClient;
use std::sync::Arc;

/// Serves the lifecycle arms (`CREATE`/`RESUME`/`LIVE`/`REALM_ADOPT`).
///
/// These are the driver-spawning and role-adoption faces over the full
/// shell state; every other method returns `None` so the `call` entry
/// falls through to the session-routing quick face ([`dispatch_routed`]).
///
/// The role adoption lives here (the 18e `fiber_realm` ruling): the first
/// CREATE/RESUME adopts [`Role::Parent`] and runs the realm-spawn arm; a
/// [`Role::Child`] serves CREATE/RESUME on its local session map (the
/// parent routes the original call into the realm); the first
/// `METHOD_REALM_ADOPT` adopts [`Role::Child`].
///
/// # Errors
///
/// Returns the failure text the host surfaces as `STATUS_FAILED`.
pub(super) fn dispatch_lifecycle(
    method: u32,
    payload: &[u8],
    state: &ShellState,
) -> Option<Result<Vec<u8>, String>> {
    match method {
        METHOD_CREATE => Some(match current_role(&state.shared) {
            Role::Child => create_session_driver(state, payload),
            _ => parent_lifecycle_arm(state, payload, LifecycleArm::Create),
        }),
        METHOD_CREATE_FROM_DATA => Some(match current_role(&state.shared) {
            Role::Child => create_from_data_session_driver(state, payload),
            _ => parent_lifecycle_arm(state, payload, LifecycleArm::CreateFromData),
        }),
        METHOD_RESUME => Some(match current_role(&state.shared) {
            Role::Child => resume_session_driver(state, payload),
            _ => parent_lifecycle_arm(state, payload, LifecycleArm::Resume),
        }),
        METHOD_LIVE => Some(live_probe(state, payload)),
        METHOD_LIVE_SET => Some(live_set(state, payload)),
        METHOD_REALM_ADOPT => Some(realm_adopt_handshake(state, payload)),
        METHOD_DISPOSE => Some(match current_role(&state.shared) {
            Role::Child => dispose_local_session(state, payload),
            _ => parent_dispose_arm(state, payload),
        }),
        METHOD_FOLD | METHOD_FOLD_INBOX | crate::model_selection::METHOD_FOLD_MODEL_SELECTION => {
            Some(crate::fold_endpoint::serve(method, payload))
        }
        METHOD_VIEW_INBOX => Some(crate::fold_endpoint::serve_view(payload)),
        crate::model_selection::METHOD_VIEW_MODEL_SELECTION => {
            Some(crate::fold_endpoint::serve_model_selection_view(payload))
        }
        _ => None,
    }
}

/// The entry name [`route_session_method`] parses under for one method.
///
/// Every session-scoped method the local arms serve must appear here: the
/// routing check runs before the local dispatch, so a missing arm sends the
/// call to the PARENT activation's local session map, which holds no driver
/// for a realm child and answers `agent "<id>" is not registered`. The
/// omission of `SET_OPTIONS` was exactly that defect (a web `selectModel`
/// answered "not registered" while the session was live), so the table lists
/// the full session-scoped face the local `SessionRequest`/`SetOptionsRequest`
/// decoding accepts.
pub(super) const fn session_method_entry(method: u32) -> Option<&'static str> {
    Some(match method {
        METHOD_SEND => "send",
        METHOD_STEER => "steer",
        METHOD_INJECT => "inject",
        METHOD_FOLLOWUP => "followup",
        METHOD_CANCEL => "cancel",
        METHOD_STATUS => "status",
        METHOD_SET_OPTIONS => "set-options",
        METHOD_MAINTENANCE_BEGIN => "maintenance-begin",
        METHOD_MAINTENANCE_POLL => "maintenance-poll",
        METHOD_MAINTENANCE_END => "maintenance-end",
        METHOD_INBOX_MUTATE => "inbox-mutate",
        _ => return None,
    })
}

/// Reads the activation role (the adoption cell's only shared reader).
///
/// # Panics
///
/// Panics if the role lock is poisoned (a holder panicked).
pub(super) fn current_role(shared: &Shared) -> Role {
    *shared
        .role
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

/// Stores the adopted role after the arm's validation refused conflicts.
///
/// # Errors
///
/// Returns the adoption refusal (a role-defining call on an activation
/// that already adopted the other role).
pub(super) fn adopt_role(shared: &Shared, current: Role, adopted: Role) -> Result<(), String> {
    let check = match adopted {
        Role::Parent => Role::adopt_for_lifecycle(current),
        Role::Child => Role::adopt_for_realm_handshake(current),
        Role::Undefined => unreachable!("Undefined is never an adoption target"),
    };
    match check {
        Ok(next) => {
            *shared
                .role
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner) = next;
            Ok(())
        }
        Err(refusal) => Err(refusal),
    }
}

/// Which lifecycle arm the parent routes into the session realm after
/// the spawn handshake.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum LifecycleArm {
    /// The dsh `agents.create` face ([`METHOD_CREATE`]).
    Create,
    /// The dsh `agents.createFromData` face ([`METHOD_CREATE_FROM_DATA`]).
    CreateFromData,
    /// The dsh `agents.resume` face ([`METHOD_RESUME`]).
    Resume,
}

/// The parent's CREATE/RESUME arm (the 18e `fiber_realm` ruling): adopt
/// the [`Role::Parent`] role, guard the realm registry, resolve the own
/// artifact, then realm-spawn it into a fresh realm on a plugin-owned
/// thread, adopt the child over the wire, and route the original
/// lifecycle call into the realm. The reply is the child's reply (the
/// session-handle face is unchanged).
///
/// `realm_spawn` must originate on a plugin-owned thread — the host call
/// thread is a foreign entry. The scope-spawned worker is joined inside
/// this entry; that is safe because the child's `setup`, handshake, and
/// local lifecycle arms touch only global services (session-persistence
/// and friends), never this activation's `agent` face — the exact
/// condition the realm-partner example documents (the join would
/// deadlock only against a child that requires its spawner back).
///
/// # Errors
///
/// Returns the adoption, registry guard, artifact-resolution, spawn,
/// handshake, or routed-call refusal.
pub(super) fn parent_lifecycle_arm(
    state: &ShellState,
    payload: &[u8],
    arm: LifecycleArm,
) -> Result<Vec<u8>, String> {
    let request: SessionRequest = parse(payload, arm.entry())?;
    drive_lifecycle(
        state.sessions.outbound,
        &state.shared,
        payload,
        arm,
        &request.session_id,
    )
}

/// The shared parent lifecycle drive behind [`parent_lifecycle_arm`] and
/// the configured-agents startup driver: adopt the [`Role::Parent`] role,
/// guard the realm registry, resolve the own artifact, then realm-spawn
/// it into a fresh realm on a plugin-owned thread, adopt the child over
/// the wire, and route the lifecycle call into the realm. The reply is
/// the child's reply (the session-handle face is unchanged).
///
/// `realm_spawn` must originate on a plugin-owned thread — the host call
/// thread is a foreign entry. The scope-spawned worker is joined inside
/// this entry; that is safe because the child's `setup`, handshake, and
/// local lifecycle arms touch only global services (session-persistence
/// and friends), never this activation's `agent` face — the exact
/// condition the realm-partner example documents (the join would
/// deadlock only against a child that requires its spawner back).
///
/// # Errors
///
/// Returns the adoption, registry guard, artifact-resolution, spawn,
/// handshake, or routed-call refusal.
pub(super) fn drive_lifecycle(
    outbound: Outbound,
    shared: &Shared,
    payload: &[u8],
    arm: LifecycleArm,
    session_id: &str,
) -> Result<Vec<u8>, String> {
    adopt_role(shared, current_role(shared), Role::Parent)?;
    guard_realm_registry(shared, session_id)?;
    // The artifact search is pure filesystem probing; it needs no
    // plugin-owned thread. Resolving it here also keeps the worker
    // body testable with an arbitrary path.
    let path = own_artifact_path().ok_or_else(|| {
        "fr: cannot locate plugin artifacts (fr-agent-loop dylib not found in FR_PLUGIN_PATH, \
         the executable directory, or its parent)"
            .to_owned()
    })?;
    let payload = payload.to_vec();
    let session_id = session_id.to_owned();
    std::thread::scope(|scope| {
        scope
            .spawn(move || spawn_session_realm(outbound, shared, &payload, arm, &session_id, &path))
            .join()
            .unwrap_or_else(|_| Err("session realm spawn panicked".to_owned()))
    })
}

/// The scope-spawned worker body: spawn this artifact's own dylib into
/// a fresh realm, adopt the child, route the lifecycle call, and
/// register the session's realm on success (retiring the child on a
/// routed-call failure leaves no half-made realm).
///
/// # Errors
///
/// Returns the spawn, handshake, or routed-call refusal.
pub(super) fn spawn_session_realm(
    outbound: Outbound,
    shared: &Shared,
    payload: &[u8],
    arm: LifecycleArm,
    session_id: &str,
    path: &str,
) -> Result<Vec<u8>, String> {
    let spawned = SpawnedRealm::decode(
        &outbound
            .realm_spawn(0, path, Some(REALM_CHILD_CONFIG))
            .map_err(|error| format!("session realm spawn failed: {error}"))?,
    )?;
    if let Err(error) = outbound.realm_require(
        spawned.realm,
        SERVICE_NAME,
        METHOD_REALM_ADOPT,
        REALM_ADOPT_PAYLOAD,
    ) {
        // The handshake failed: the child is unusable, dispose it before
        // the refusal surfaces (the same leave-no-residue leg as the
        // routed lifecycle below).
        let _cleanup = outbound.realm_retire(spawned.child);
        return Err(format!("session realm adopt failed: {error}"));
    }
    let method = match arm {
        LifecycleArm::Create => METHOD_CREATE,
        LifecycleArm::CreateFromData => METHOD_CREATE_FROM_DATA,
        LifecycleArm::Resume => METHOD_RESUME,
    };
    let reply = match outbound.realm_require(spawned.realm, SERVICE_NAME, method, payload) {
        Ok(reply) => reply,
        Err(error) => {
            // A failed child leaves no residue: dispose it before the
            // refusal surfaces (the ABI's leave-no-residue semantics).
            let _cleanup = outbound.realm_retire(spawned.child);
            return Err(format!("session realm lifecycle failed: {error}"));
        }
    };
    shared
        .realms
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .insert(session_id.to_owned(), (spawned.realm, spawned.child));
    Ok(reply)
}

impl LifecycleArm {
    /// The payload-decoding entry name used in refusal text.
    pub(super) const fn entry(self) -> &'static str {
        match self {
            Self::Create => "create",
            Self::CreateFromData => "create-from-data",
            Self::Resume => "resume",
        }
    }
}

/// The production configured-agents startup driver (the dsh constructor
/// startup arms' fr carrier): the parent CREATE/RESUME drive over the
/// copied vtable and the shared registries, plus the persistence
/// presence probe, the registry drain wait, and the contained failure
/// report (warn plus the `agent-loop/config-start-failed` event).
pub(super) struct ParentStartupDriver<'a> {
    /// The copied vtable (the startup thread's own face).
    pub(super) outbound: Outbound,
    /// The activation's shared registries and startup gate.
    pub(super) shared: &'a Shared,
}

impl crate::configured_agents::LifecycleDriver for ParentStartupDriver<'_> {
    fn persistence_present(&self) -> bool {
        self.outbound
            .require(
                fr_wire::services::session_persistence::SERVICE_NAME,
                fr_wire::services::session_persistence::METHOD_DESCRIBE,
                b"{}",
            )
            .is_ok()
    }

    fn create(&self, call: &ConfiguredCall) -> Result<(), String> {
        self.drive(call, LifecycleArm::Create)
    }

    fn resume(&self, call: &ConfiguredCall) -> Result<(), String> {
        self.drive(call, LifecycleArm::Resume)
    }

    fn wait_draining(&self, session_id: &str) -> bool {
        self.shared.startup.wait_until(|| {
            !self
                .shared
                .realms
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .contains_key(session_id)
        })
    }

    fn report_failure(&self, report: &FailureReport) {
        // The dsh ownership.isActive() gate: normal factory teardown
        // suppresses the report.
        if self.shared.startup.is_stopped() {
            return;
        }
        eprintln!(
            "agent \"{}\": config-driven {} of \"{}\" failed: {}",
            report.config_id, report.action, report.session_id, report.error
        );
        let payload = serde_json::json!({
            "sessionId": report.session_id,
            "error": report.error,
        })
        .to_string();
        if let Err(error) = self.outbound.emit(
            fr_wire::services::events::EVENT_AGENT_LOOP_CONFIG_START_FAILED,
            payload.as_bytes(),
        ) {
            eprintln!("fr-agent-loop: config-start-failed emit failed: {error:?}");
        }
    }
}

impl ParentStartupDriver<'_> {
    /// Drives one configured call through the parent lifecycle path.
    pub(super) fn drive(&self, call: &ConfiguredCall, arm: LifecycleArm) -> Result<(), String> {
        let payload = configured_payload(call, arm)?;
        drive_lifecycle(self.outbound, self.shared, &payload, arm, &call.session_id)?;
        Ok(())
    }
}

/// Encodes one configured call as the wire payload (the Q9A camelCase
/// projection; absent fields stay absent).
///
/// # Errors
///
/// Returns the encoding refusal (a serialization failure only).
pub(super) fn configured_payload(
    call: &ConfiguredCall,
    arm: LifecycleArm,
) -> Result<Vec<u8>, String> {
    let mut body = serde_json::json!({ "sessionId": call.session_id });
    if matches!(arm, LifecycleArm::Create | LifecycleArm::CreateFromData)
        && let Some(cwd) = &call.cwd
    {
        body["cwd"] = serde_json::json!(cwd);
    }
    if let Some(provider) = &call.provider {
        body["provider"] = serde_json::json!(provider);
    }
    if let Some(model) = &call.model {
        body["model"] = serde_json::json!(model);
    }
    if let Some(effort) = &call.reasoning_effort {
        body["reasoningEffort"] = serde_json::json!(effort);
    }
    if let Some(max_tokens) = call.max_tokens {
        body["maxTokens"] = serde_json::json!(max_tokens);
    }
    serde_json::to_vec(&body).map_err(|error| format!("configured payload encode failed: {error}"))
}

/// The realm-spawn handshake face: validates the role word and adopts
/// [`Role::Child`] on a role-less activation. The parent calls this on
/// its fresh child before any session traffic; a second handshake or a
/// handshake on the parent refuses (fail-closed).
///
/// # Errors
///
/// Returns the payload or adoption refusal.
pub(super) fn realm_adopt_handshake(state: &ShellState, payload: &[u8]) -> Result<Vec<u8>, String> {
    validate_realm_adopt_payload(payload)?;
    adopt_role(&state.shared, current_role(&state.shared), Role::Child)?;
    Ok(serde_json::to_vec(&serde_json::json!({ "adopted": true })).unwrap_or_default())
}

/// The `call` entry's fall-through face: routes one session-scoped
/// method by role first (the 18e `fiber_realm` ruling). A [`Role::Child`]
/// activation serves the method on its local session map; any other role
/// looks the session up in the realm registry and `realm_require`s the
/// child activation inside the session's realm with the original method
/// number and payload. A session with no realm entry refuses with the
/// registry text and never mints a mailbox.
///
/// # Errors
///
/// Returns the failure text the host surfaces as `STATUS_FAILED`.
pub(super) fn dispatch_routed(
    method: u32,
    payload: &[u8],
    state: &ShellState,
) -> Result<Vec<u8>, String> {
    if let Some(realm) = route_session_method(method, payload, state)? {
        return state
            .sessions
            .outbound
            .realm_require(realm, SERVICE_NAME, method, payload)
            .map_err(|error| format!("agent realm call failed: {error}"));
    }
    dispatch(method, payload, &state.sessions)
}

/// Routes one session-scoped method before the local arms run: a child
/// serves locally (`None`), any other role returns the session's realm
/// label. The session id parses with the arm's entry name so refusal
/// text matches the local face.
///
/// # Errors
///
/// Returns the payload-decode refusal, or the registry text when the
/// session has no realm entry.
pub(super) fn route_session_method(
    method: u32,
    payload: &[u8],
    state: &ShellState,
) -> Result<Option<u64>, String> {
    let Some(entry) = session_method_entry(method) else {
        return Ok(None);
    };
    let request: SessionRequest = parse(payload, entry)?;
    if current_role(&state.shared) == Role::Child {
        return Ok(None);
    }
    let realm = {
        let realms = state
            .shared
            .realms
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        realms
            .get(&request.session_id)
            .map(|(realm, _child)| *realm)
            .ok_or_else(|| format!("agent \"{}\" is not registered", request.session_id))?
    };
    Ok(Some(realm))
}

/// The realm-local CREATE arm (the dsh `agents.create` wire face),
/// served by a [`Role::Child`] activation when the parent routes the
/// original call into the session realm: guard the local driver
/// registry, create the session through the persistence face, assemble
/// the production deps, restore-fold the driver, and spawn its thread
/// into the registry. The reply carries the session identity (the
/// spec's session-handle face).
///
/// A failure past the persistence create does not roll the session
/// back: the dsh rollback unwinds through cordis effects, and the wire
/// face has no session-dispose arm — the fail-closed shape keeps the
/// persisted log, so a restart resumes cleanly.
///
/// # Errors
///
/// Returns the registry, persistence, restore, or spawn refusal.
pub(super) fn create_session_driver(state: &ShellState, payload: &[u8]) -> Result<Vec<u8>, String> {
    let request: CreateRequest = parse(payload, "create")?;
    validate_fresh_create(&request)?;
    create_session_driver_body(state, request)
}

/// The dsh `agents.createFromData` face: accepts seed/inheritedEventCount/
/// meta and rejects `mode: "restore"` (persisted sessions reopen through
/// `resume`).
///
/// # Errors
///
/// Returns the same refusals as [`create_session_driver`], plus the
/// `mode: "restore"` refusal.
pub(super) fn create_from_data_session_driver(
    state: &ShellState,
    payload: &[u8],
) -> Result<Vec<u8>, String> {
    let request: CreateRequest = parse(payload, "create-from-data")?;
    if request.mode.as_deref() == Some("restore") {
        return Err(
            "AGENT_INVALID_OPTIONS: createFromData does not accept mode \"restore\"; use resume"
                .to_owned(),
        );
    }
    create_session_driver_body(state, request)
}

/// Rejects the history-bearing inputs a fresh `create` does not accept
/// (dsh `freshSessionMeta` / `create` validation).
fn validate_fresh_create(request: &CreateRequest) -> Result<(), String> {
    if request.seed.as_ref().is_some_and(|seed| !seed.is_empty()) {
        return Err(
            "AGENT_INVALID_OPTIONS: create does not accept a non-empty seed; use createFromData"
                .to_owned(),
        );
    }
    if request.inherited_event_count.is_some_and(|count| count > 0) {
        return Err(
            "AGENT_INVALID_OPTIONS: create does not accept inheritedEventCount; use createFromData"
                .to_owned(),
        );
    }
    if let Some(meta) = request.meta.as_ref().and_then(serde_json::Value::as_object) {
        if meta.get("isSeeded").and_then(serde_json::Value::as_bool) == Some(true) {
            return Err(
                "AGENT_INVALID_OPTIONS: create does not accept meta.isSeeded; use createFromData"
                    .to_owned(),
            );
        }
        if meta.contains_key("parentSource") {
            return Err(
                "AGENT_INVALID_OPTIONS: create does not accept parentSource; use createFromData"
                    .to_owned(),
            );
        }
    }
    Ok(())
}

/// The shared create body behind `create` and `createFromData`.
fn create_session_driver_body(
    state: &ShellState,
    request: CreateRequest,
) -> Result<Vec<u8>, String> {
    guard_local_driver_registry(state, &request.session_id)?;
    let outbound = state.sessions.outbound;
    // The caller's meta (the subagent child's `childSessionMeta`
    // projection) travels verbatim with the resolved directory merged
    // in — dsh spreads the cwd into the meta the same way
    // (child-agent.ts `childSessionMeta`).
    let mut meta = request
        .meta
        .clone()
        .unwrap_or_else(|| serde_json::json!({}));
    if !meta.is_object() {
        return Err("create meta must be a JSON object".to_owned());
    }
    if !request.cwd.is_empty() {
        meta["cwd"] = serde_json::Value::String(request.cwd.clone());
    }
    let mut create_body = serde_json::json!({
        "id": request.session_id,
        "meta": meta,
    });
    if let Some(seed) = &request.seed {
        create_body["seed"] = serde_json::json!(seed);
    }
    if let Some(inherited) = request.inherited_event_count {
        create_body["inheritedEventCount"] = serde_json::json!(inherited);
    }
    let create_body = serde_json::to_vec(&create_body)
        .map_err(|error| format!("create payload encode failed: {error}"))?;
    let reply = outbound
        .require(
            fr_wire::services::session_persistence::SERVICE_NAME,
            fr_wire::services::session_persistence::METHOD_SESSION_CREATE,
            &create_body,
        )
        .map_err(|error| format!("session create failed: {error}"))?;
    let created: serde_json::Value = serde_json::from_slice(&reply)
        .map_err(|error| format!("session create reply decode failed: {error}"))?;
    let created_id = created
        .get("sessionId")
        .and_then(serde_json::Value::as_str)
        .ok_or_else(|| "session create reply carries no sessionId".to_owned())?;
    if created_id != request.session_id {
        return Err(format!(
            "session create reply names session \"{created_id}\", expected \"{}\"",
            request.session_id
        ));
    }
    let flush_body = serde_json::to_vec(&serde_json::json!({ "id": request.session_id }))
        .map_err(|error| format!("session flush encode failed: {error}"))?;
    outbound
        .require(
            fr_wire::services::session_persistence::SERVICE_NAME,
            fr_wire::services::session_persistence::METHOD_SESSION_FLUSH,
            &flush_body,
        )
        .map_err(|error| format!("session create flush failed: {error}"))?;
    attach_session_driver(
        state,
        &request.session_id,
        &request.cwd,
        AgentOptions {
            provider: request.provider,
            model: request.model,
            reasoning_effort: request.reasoning_effort,
            max_tokens: validated_max_tokens(request.max_tokens)?,
        },
        "startup",
    )
}

/// The effort a resumed session continues on when the resume names a
/// route but no effort.
///
/// dsh: a resume's options are not a pick — `selection.current = picked
/// ?? loggedHeader.config` keeps the logged selection, effort included.
/// Only an effort the logged header owns explicitly for the route the
/// resume will run under continues (an adapter-defaulted effort is not a
/// conversation choice; another route's effort is not this one's). A
/// missing header or a failed read continues nothing: the first-request
/// seed still restores the same-route explicit effort (dsh
/// `persistedReasoningEffort`).
fn continued_effort(
    outbound: &Outbound,
    session_id: &str,
    options: &AgentOptions,
) -> Option<fr_wire::ReasoningEffortId> {
    if options.reasoning_effort.is_some() {
        return None;
    }
    let body = serde_json::to_vec(&serde_json::json!({ "id": session_id })).ok()?;
    let reply = outbound
        .require(
            fr_wire::services::session_persistence::SERVICE_NAME,
            fr_wire::services::session_persistence::METHOD_PERSISTED_REQUEST_HEADER,
            &body,
        )
        .ok()?;
    let reply: serde_json::Value = serde_json::from_slice(&reply).ok()?;
    let header: fr_wire::event::EpochHeader =
        serde_json::from_value(reply.get("header")?.clone()).ok()?;
    let (provider, model) = crate::model_selection::effective_route(options, Some(&header));
    if header.config.provider != provider || header.config.model != model {
        return None;
    }
    if header
        .adapter_defaults
        .as_ref()
        .is_some_and(|defaults| defaults.reasoning_effort.is_some())
    {
        return None;
    }
    header.config.controls.reasoning_effort
}

/// The realm-local RESUME arm (the dsh `agents.resume` wire face),
/// served by a [`Role::Child`] activation: guard the local registry,
/// take the persistence write claim and crash-repair closers
/// (method 6 = the full `resumeWith` chain), read the session header
/// for the workspace path, and attach the restored driver.
///
/// # Errors
///
/// Returns the registry, persistence, header-read, restore, or spawn
/// refusal.
pub(super) fn resume_session_driver(state: &ShellState, payload: &[u8]) -> Result<Vec<u8>, String> {
    let request: ResumeRequest = parse(payload, "resume")?;
    guard_local_driver_registry(state, &request.session_id)?;
    let outbound = state.sessions.outbound;
    let resume_body = serde_json::to_vec(&serde_json::json!({ "id": request.session_id }))
        .map_err(|error| format!("resume payload encode failed: {error}"))?;
    let resume_reply = outbound
        .require(
            fr_wire::services::session_persistence::SERVICE_NAME,
            fr_wire::services::session_persistence::METHOD_SESSION_RESUME,
            &resume_body,
        )
        .map_err(|error| format!("session resume failed: {error}"))?;
    // The reply carries the recorded cwd (additive): the alternative, a
    // SESSION_READ for one field, re-serializes the whole log on every
    // resume. An absent field falls back to the header read.
    let cwd = serde_json::from_slice::<serde_json::Value>(&resume_reply)
        .ok()
        .and_then(|value| {
            value
                .get("cwd")
                .and_then(serde_json::Value::as_str)
                .map(str::to_owned)
        })
        .map_or_else(
            || {
                SessionReadsClient::new(outbound, &request.session_id)
                    .session_header()
                    .map_err(|error| format!("session header read failed: {error}"))
                    .map(|header| header.cwd.unwrap_or_default())
            },
            Ok,
        )?;
    let session_id = request.session_id;
    let mut options = AgentOptions {
        provider: request.provider,
        model: request.model,
        reasoning_effort: request.reasoning_effort,
        max_tokens: validated_max_tokens(request.max_tokens)?,
    };
    // dsh: a resumed session continues on the effort it last ran with
    // when the resume names the route but no effort — the resume's
    // options are not a pick, and `selection.current = picked ??
    // loggedHeader.config` keeps the logged selection, effort included.
    if let Some(effort) = continued_effort(&outbound, &session_id, &options) {
        options.reasoning_effort = Some(effort);
    }
    attach_session_driver(state, &session_id, &cwd, options, "resume")
}

/// Publishes the serial `agent/created` lifecycle event after the
/// session's driver is attached (the dsh `agents.announce`
/// initialization window). The dispatch runs on a plugin-owned thread:
/// the create/resume entry itself is a foreign call whose held instance
/// lock must not be re-entered by a listener requiring the agent service.
///
/// # Errors
///
/// Returns the payload encode refusal or the host dispatch failure.
pub(super) fn dispatch_agent_created(
    outbound: Outbound,
    session_id: &str,
    source: &str,
) -> Result<(), String> {
    let payload = serde_json::to_vec(&serde_json::json!({
        "sessionId": session_id,
        "source": source,
    }))
    .map_err(|error| format!("agent/created payload encode failed: {error}"))?;
    let event = fr_wire::services::events::EVENT_AGENT_CREATED;
    std::thread::scope(|scope| {
        scope
            .spawn(move || outbound.dispatch(event, crate::outbound::SERIAL_MODE, &payload))
            .join()
            .map_err(|_ignored| "agent/created dispatch thread panicked".to_owned())?
            .map(|_reply| ())
            .map_err(|error| format!("{event} dispatch failed: {error}"))
    })
}

/// Builds the production driver over the created/claimed session,
/// spawns its thread, registers the handle, and publishes `agent/created`.
/// The mailbox attaches through the same helper the inbound faces use, so a
/// send queued before the attach drains into the live driver (decision 46).
/// The driver thread parks on a start gate until the `agent/created`
/// dispatch settles, so a pre-attached command cannot run a pre-step
/// before `SessionStart` listeners staged their context. A dispatch failure
/// rolls the attached session back (driver joined, write lease released)
/// instead of leaving a live driver behind a failed create/resume call.
///
/// # Errors
///
/// Returns the restore, spawn, or `agent/created` dispatch refusal.
pub(super) fn attach_session_driver(
    state: &ShellState,
    session_id: &str,
    cwd: &str,
    options: AgentOptions,
    created_source: &str,
) -> Result<Vec<u8>, String> {
    let mailbox = session_mailbox(&state.sessions, session_id);
    let events = Arc::new(AgentEvents::new(
        state.sessions.outbound,
        Arc::new(|warning: &str| eprintln!("fr: agent-loop: {warning}")),
    ));
    let driver = LoopDriver::new(
        session_id,
        options,
        Arc::clone(&mailbox),
        Arc::clone(&events),
        production_deps(state.sessions.outbound, session_id, cwd),
    )
    .map_err(|error| format!("driver restore failed: {error}"))?;
    let start_gate = Arc::new(std::sync::Barrier::new(2));
    let mount_ready = MountReady::new();
    let handle = spawn_driver(
        session_id,
        driver,
        Some(Arc::clone(&start_gate)),
        Some(Arc::clone(&mount_ready)),
    )?;
    state
        .drivers
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .insert(session_id.to_owned(), handle);
    // The driver mount (the dsh `composeAgent` setup's `presets.mount`;
    // the 2026-11-29 preset-mode slice): every session-driver creation
    // re-applies the session's selected preset (resume included — the
    // projection survives the process restart, so the mount restores the
    // restriction face the new process's tools registry never saw).
    //
    // The mount runs detached on its own thread AFTER the driver is
    // registered: the require chain (agentPresets → session-projections
    // reads → tools writes) is synchronous cross-plugin, and doing it on
    // the attach path wedged the TUI's first frame (the attach caller
    // holds the session-realm lifecycle while the child activation's
    // vtable serializes against the preset's own activation). Detached,
    // a mount failure degrades to the plain native session with a stderr
    // diagnostic, never a driver-creation error; the executor's faces
    // are idempotent writes, so a mount racing the first turn at worst
    // delays the preset face by milliseconds.
    {
        let outbound = state.sessions.outbound;
        let session = session_id.to_owned();
        let shutdown = Arc::clone(&state.mount_shutdown);
        let mount_ready_thread = Arc::clone(&mount_ready);
        let spawned = std::thread::Builder::new()
            .name(format!("preset-mount-{session_id}"))
            .spawn(move || {
                let _ready = MountReadyGuard(mount_ready_thread);
                // The shutdown latch: a mount arriving after teardown
                // begins skips instead of firing a require into a freeing
                // vtable (join cannot interrupt a stuck require, so the
                // latch is the post-shutdown arm).
                if shutdown.load(std::sync::atomic::Ordering::Acquire) {
                    return;
                }
                match outbound.require(
                    fr_wire::services::agent_presets::SERVICE_NAME,
                    fr_wire::services::agent_presets::METHOD_MOUNT,
                    serde_json::to_vec(&serde_json::json!({ "sessionId": session }))
                        .unwrap_or_default()
                        .as_slice(),
                ) {
                    Ok(reply) => {
                        if let Ok(parsed) = serde_json::from_slice::<serde_json::Value>(&reply) {
                            if let Some(preset) = parsed
                                .get("agentPreset")
                                .and_then(serde_json::Value::as_str)
                            {
                                eprintln!(
                                    "fr-agent-preset: session \"{session}\" mounted preset \"{preset}\""
                                );
                            }
                            // The apply-face failures ride the reply: a
                            // mount that says mounted while faces refused
                            // is a partial apply — every refused face is a
                            // visible line here, never a silent success.
                            if let Some(failures) = parsed
                                .get("failures")
                                .and_then(serde_json::Value::as_array)
                            {
                                for failure in failures {
                                    eprintln!(
                                        "fr-agent-preset: session \"{session}\" face failure: {failure}"
                                    );
                                }
                            }
                        }
                    }
                    Err(error) => {
                        let detail = String::from_utf8_lossy(&error.detail);
                        eprintln!("fr-agent-preset: session \"{session}\" mount skipped: {detail}");
                    }
                }
            });
        // The teardown discipline: the handle joins at shutdown (the
        // thread holds an Outbound vtable copy). A failed spawn is the
        // resource-exhaustion arm: the session still boots, the mount
        // face degrades and the next attach re-applies.
        match spawned {
            Ok(handle) => {
                if let Ok(mut handles) = state.mount_handles.lock() {
                    handles.push(handle);
                }
            }
            Err(error) => {
                mount_ready.signal();
                eprintln!(
                    "fr-agent-preset: session \"{session_id}\" mount thread spawn failed: {error}"
                );
            }
        }
    }
    let dispatch = dispatch_agent_created(state.sessions.outbound, session_id, created_source);
    // Release the driver thread only after the `agent/created` dispatch
    // settled (staged SessionStart context is in place for the first
    // pre-step; a failed dispatch rolls the session back).
    let _ = start_gate.wait();
    if let Err(error) = dispatch {
        rollback_attached_session(state, session_id);
        return Err(error);
    }
    Ok(serde_json::to_vec(&serde_json::json!({
        "sessionId": session_id,
    }))
    .unwrap_or_default())
}

/// Rolls back a driver attached by create/resume after the `agent/created`
/// dispatch failed: joins the driver thread, drops the mailbox, and
/// releases the session write lease (the persisted log stays so a retry
/// can resume cleanly).
pub(super) fn rollback_attached_session(state: &ShellState, session_id: &str) {
    let mailbox = state
        .sessions
        .sessions
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .remove(session_id);
    if let Some(mailbox) = mailbox {
        mailbox.request_shutdown();
    }
    let driver = state
        .drivers
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .remove(session_id);
    if let Some(driver) = driver {
        let _joined = driver.join();
    }
    if let Err(error) = dispose_session_record(state.sessions.outbound, session_id) {
        eprintln!("fr: agent-loop: create rollback dispose failed: {error}");
    }
}

/// Refuses a second local driver for one session id at a child
/// activation (the dsh registry insert guard, index.ts:469; the registry
/// check precedes all persistence I/O). The parent arm guards the realm
/// registry instead ([`guard_realm_registry`]).
///
/// # Errors
///
/// Returns the dsh verbatim replacement refusal.
pub(super) fn guard_local_driver_registry(
    state: &ShellState,
    session_id: &str,
) -> Result<(), String> {
    if state
        .drivers
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .contains_key(session_id)
    {
        return Err(format!("agent \"{session_id}\" is already registered"));
    }
    Ok(())
}

/// Refuses a second realm for one session id at the parent (the dsh
/// registry insert guard, index.ts:469; the registry check precedes all
/// spawn and persistence I/O). The realm registry is the parent's
/// liveness view; the child's local create arm keeps its own driver
/// registry guard.
///
/// # Errors
///
/// Returns the dsh verbatim replacement refusal.
pub(super) fn guard_realm_registry(shared: &Shared, session_id: &str) -> Result<(), String> {
    if shared
        .realms
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .contains_key(session_id)
    {
        return Err(format!("agent \"{session_id}\" is already registered"));
    }
    Ok(())
}

/// The LIVE arm (the dsh `agents.get` liveness read): reports whether a
/// session realm is registered at the parent (or a driver is attached at
/// a child). It never touches the session map, so a probe cannot mint a
/// mailbox (the spec's no-create pin).
///
/// # Errors
///
/// Returns the payload decode refusal.
pub(super) fn live_probe(state: &ShellState, payload: &[u8]) -> Result<Vec<u8>, String> {
    let request: SessionRequest = parse(payload, "live")?;
    let live = session_is_live(state, &request.session_id);
    Ok(serde_json::to_vec(&serde_json::json!({ "live": live })).unwrap_or_default())
}

/// The batch liveness arm (the ACP `session/list` filter): one round trip
/// answers every candidate id with the single [`live_probe`] rule.
///
/// The request carries `sessionIds`; the reply carries `live` as an object
/// keyed by every asked id. Like the single probe it never mints a mailbox.
///
/// # Errors
///
/// Returns the payload decode refusal.
pub(super) fn live_set(state: &ShellState, payload: &[u8]) -> Result<Vec<u8>, String> {
    let request: LiveSetRequest = parse(payload, "live-set")?;
    let mut live = serde_json::Map::with_capacity(request.session_ids.len());
    for id in &request.session_ids {
        live.insert(
            id.clone(),
            serde_json::Value::Bool(session_is_live(state, id)),
        );
    }
    Ok(serde_json::to_vec(&serde_json::json!({ "live": live })).unwrap_or_default())
}

/// Whether one session is live at this activation: a registered realm at
/// the parent, an attached driver at a child (the dsh `agents.get` read).
pub(super) fn session_is_live(state: &ShellState, session_id: &str) -> bool {
    match current_role(&state.shared) {
        Role::Child => state
            .drivers
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .contains_key(session_id),
        _ => state
            .shared
            .realms
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .contains_key(session_id),
    }
}

/// Runs the session-log disposal tail for one session (the dsh
/// `detachSession` step of the agent disposal sequence).
///
/// The dsh agent loop yields its `detachSession` disposer inside the
/// session scope, so the store entry and its write lease outlive the loop
/// only as long as the scope does. fr has no scope-owned disposer across
/// the plugin boundary: `session-persistence` keeps each session's detach
/// capability itself and exposes it as the dispose method, which this
/// helper drives after the driver has joined (a live driver would append
/// into a removed entry).
///
/// A failure is returned rather than swallowed: the disposal sequence's
/// other legs already aggregate their failures into the caller's reply
/// text, and a session left announced keeps its write lease, which is
/// exactly the `AlreadyOwned` refusal a later resume hits.
pub(super) fn dispose_session_record(outbound: Outbound, session_id: &str) -> Result<(), String> {
    let body = serde_json::to_vec(&serde_json::json!({ "id": session_id }))
        .map_err(|error| format!("session dispose payload encode failed: {error}"))?;
    outbound
        .require(
            fr_wire::services::session_persistence::SERVICE_NAME,
            fr_wire::services::session_persistence::METHOD_SESSION_DISPOSE,
            &body,
        )
        .map(|_reply| ())
        .map_err(|error| format!("session dispose failed: {error}"))
}

/// The child-role dispose: join one local session's driver after its
/// mailbox asks for shutdown (the M3 ACP `session/close` inside the
/// session realm), then run the session-log disposal tail.
pub(super) fn dispose_local_session(state: &ShellState, payload: &[u8]) -> Result<Vec<u8>, String> {
    let request: SessionRequest = parse(payload, "dispose")?;
    let mailbox = state
        .sessions
        .sessions
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .remove(&request.session_id);
    let Some(mailbox) = mailbox else {
        return Err(format!(
            "agent \"{}\" is not registered",
            request.session_id
        ));
    };
    mailbox.request_shutdown();
    let driver = state
        .drivers
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .remove(&request.session_id);
    if let Some(driver) = driver {
        driver
            .join()
            .map_err(|_join_error| "session driver join panicked".to_owned())?;
    }
    // The driver is joined, so no append can race the store removal.
    dispose_session_record(state.sessions.outbound, &request.session_id)?;
    Ok(serde_json::to_vec(&serde_json::json!({})).unwrap_or_default())
}

/// The parent-role dispose: retire the session realm on a plugin-owned
/// worker thread that holds no activation lock (the ABI v6 thread
/// discipline), returning without joining it. The child driver may be in
/// a cross-plugin `require` whose handler requires `agent` or `subagents`;
/// joining here while holding this activation lock closes an invisible
/// wait cycle (the teardown join is not a `require` edge). `teardown`
/// joins the tracked workers before releasing the vtable.
pub(super) fn parent_dispose_arm(state: &ShellState, payload: &[u8]) -> Result<Vec<u8>, String> {
    let request: SessionRequest = parse(payload, "dispose")?;
    let entry = state
        .shared
        .realms
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .remove(&request.session_id);
    let Some((realm, child)) = entry else {
        return Err(format!(
            "agent \"{}\" is not registered",
            request.session_id
        ));
    };
    let outbound = state.sessions.outbound;
    let session_id = request.session_id;
    let worker_session = session_id.clone();
    let handle = match std::thread::Builder::new()
        .name("fr-agent-loop:retire".to_owned())
        .spawn(move || retire_session_realm(outbound, child, &worker_session))
    {
        Ok(handle) => handle,
        Err(error) => {
            state
                .shared
                .realms
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .insert(session_id, (realm, child));
            return Err(format!(
                "session realm dispose thread spawn failed: {error}"
            ));
        }
    };
    // The removal is the drain-wait release edge (the dsh
    // `agent/disposed`+`session/disposed` pair fires downstream of it).
    state.shared.startup.notify_release();
    let mut handles = state
        .retire_handles
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    handles.retain(|handle| !handle.is_finished());
    handles.push(handle);
    drop(handles);
    Ok(serde_json::to_vec(&serde_json::json!({})).unwrap_or_default())
}

/// The plugin-owned realm-retire worker body: retire the child realm,
/// then run the session-log disposal tail once the child driver is gone.
fn retire_session_realm(outbound: Outbound, child: u64, session_id: &str) {
    match outbound.realm_retire(child) {
        Ok(()) => {
            if let Err(error) = dispose_session_record(outbound, session_id) {
                eprintln!("fr: agent-loop: session realm dispose failed: {error}");
            }
        }
        Err(error) => {
            eprintln!("fr: agent-loop: session realm dispose failed: {error}");
        }
    }
}

/// Joins every tracked realm-retire worker (`teardown` and tests).
pub(super) fn join_retire_workers(state: &ShellState) {
    let handles: Vec<std::thread::JoinHandle<()>> = state
        .retire_handles
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .drain(..)
        .collect();
    for handle in handles {
        let _joined = handle.join();
    }
}

/// The schema-valid config marker a realm-spawned child activation carries.
///
/// The root activation registers the process-global projection folds and
/// declares the durable event vocabulary in its `setup` (the contract's
/// activation-time registration). A dynamically spawned session-realm child
/// must NOT repeat those cross-plugin requires during its `setup`: its
/// parent's lane is parked inside `realm_spawn` holding the parent `agent`
/// activation lock, while `session-projections` may be parked in a fold
/// callback toward a lane that waits on that lock. The marker rides the
/// child's config through `realm_spawn` without widening the plugin config
/// schema: `configured-agent-identities` is already a host-owned field, and
/// an empty `agents` table makes its single sentinel entry inert.
pub(super) const REALM_CHILD_MARKER: &str = "__fr-agent-loop-realm-child__";

/// The config bytes a session-realm child activation receives.
pub(super) const REALM_CHILD_CONFIG: &[u8] = br#"{"configured-agent-identities":{"__fr-agent-loop-realm-child__":{"id":"__fr-agent-loop-realm-child__","resume":false}}}"#;

/// Whether one activation's config marks it as a realm-spawned child.
pub(super) fn is_realm_child_config(config: &serde_json::Value) -> bool {
    config
        .get("configured-agent-identities")
        .and_then(serde_json::Value::as_object)
        .and_then(|identities| identities.get(REALM_CHILD_MARKER))
        .and_then(serde_json::Value::as_object)
        .is_some_and(|entry| {
            entry.len() == 2
                && entry.get("id").and_then(serde_json::Value::as_str) == Some(REALM_CHILD_MARKER)
                && entry.get("resume").and_then(serde_json::Value::as_bool) == Some(false)
        })
}
