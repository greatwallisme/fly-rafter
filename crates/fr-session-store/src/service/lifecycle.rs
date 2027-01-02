use super::{
    SessionService, decode_meta, decode_seed, optional_id, optional_u64, persisted_cold_read_text,
    reply_bytes, require_id,
};
use fr_session::session::SeedMode;
use fr_session::store::SessionMeta;
use fr_session_data::{
    ParentSource, SessionDataCreateOptions, SessionDataService, SessionForkMeta,
    SessionForkOptions, build_fork_creation_from_log,
};
use fr_session_data_persisted::persist::tracker::lock;
use fr_wire::event::SessionEvent;
use fr_wire::event::SessionEventData;
use fr_wire::event::SessionHeader;
use fr_wire::event::SurfaceOp;
use fr_wire::event::event_type;
use fr_wire::ids::SessionId;
use std::sync::Arc;

/// Builds the logical header from the wire meta (the store's prepare
/// header rules: version 4, absolute cwd, clock-stamped createdAt).
fn build_header(id: &SessionId, meta: &SessionMeta, clock: i64) -> SessionHeader {
    SessionHeader {
        version: 4,
        id: id.clone(),
        created_at: meta.created_at.unwrap_or(clock),
        cwd: meta.cwd.clone(),
        parent_session: meta.parent_session.clone(),
        is_seeded: meta.is_seeded,
        origin: meta.origin,
        delegation_depth: meta.delegation_depth,
        agent_preset: meta.agent_preset.clone(),
    }
}

pub(super) fn service_create(
    service: &mut SessionService,
    request: &serde_json::Value,
) -> Result<Vec<u8>, String> {
    let id = optional_id(request, "id")?;
    let meta = decode_meta(request)?;
    let seed = decode_seed(request)?;
    let inherited = optional_u64(request, "inheritedEventCount")?.unwrap_or(0);
    let session_id = match id {
        Some(id) => {
            if service.store().get(&id).is_some() {
                return Err(format!("session \"{id}\" already exists"));
            }
            id
        }
        None => service.store_mut().mint_id(),
    };
    let header = build_header(&session_id, &meta, (service.clock)());
    let data = service
        .provider()
        .create(
            header,
            SessionDataCreateOptions {
                seed,
                inherited_event_count: inherited,
                parent_source: None,
            },
        )
        .map_err(|error| error.to_string())?;
    let data_id = data.data_id();
    // Bind the data id before the publication edge so a session/created
    // listener's State Map mirror sees the live data.
    service.remember_data_id(&session_id, data_id);
    let provider = Arc::clone(service.provider());
    let data_ids = Arc::clone(&service.data_ids);
    let create_id = session_id;
    let (session_id, mut detach) = service
        .store_mut()
        .create_with_data(data.into_session_log(), |_| Ok(()))
        .map_err(|error| {
            lock(&data_ids).remove(&create_id);
            let _ = provider.close_session(&create_id);
            error.to_string()
        })?;
    // Store the seed after the publication edge: a vetoing created listener
    // leaves no materialized artifact behind, and a failed suffix append
    // rolls the announced session back through its detach capability.
    let suffix = service
        .store()
        .get(&session_id)
        .map(|session| session.events().to_vec())
        .unwrap_or_default();
    if let Err(error) = provider.append_suffix(&session_id, &suffix) {
        service.store_mut().detach(&mut detach);
        return Err(error.to_string());
    }
    lock(&service.detaches).insert(session_id.clone(), detach);
    reply_bytes(
        &serde_json::json!({ "sessionId": session_id.as_str() }),
        "session create",
    )
}

/// Resolves one fork source's header, events, and persisted cut (live-first,
/// then cold).
fn fork_source(
    service: &SessionService,
    source: &SessionId,
) -> Result<(SessionHeader, Vec<SessionEvent>, Option<u64>), String> {
    if let Some(session) = service.store().get(source) {
        return Ok((session.header().clone(), session.events().to_vec(), None));
    }
    let loaded = service
        .provider()
        .cold_read(source)
        .map_err(persisted_cold_read_text)?;
    let Some(loaded) = loaded else {
        return Err(format!("session \"{source}\" not found"));
    };
    Ok((
        loaded.meta.clone(),
        loaded.events.clone(),
        Some(loaded.events.len() as u64),
    ))
}

/// Builds the fork child creation from the resolved source.
fn fork_creation(
    service: &SessionService,
    source: &SessionId,
    source_header: &SessionHeader,
    source_events: &[SessionEvent],
    persisted_count: Option<u64>,
    child_id: SessionId,
    boundary: Option<u64>,
) -> Result<fr_session_data::BuildForkCreationResult, String> {
    let last = source_events.len() as u64;
    if boundary.is_none() && last == 0 {
        return Ok(fr_session_data::BuildForkCreationResult {
            header: SessionHeader {
                version: 4,
                id: child_id,
                created_at: (service.clock)(),
                cwd: source_header.cwd.clone(),
                // An ordinary fork is an independent Session (dsh
                // `session.fork` records no lineage).
                parent_session: None,
                is_seeded: true,
                origin: None,
                delegation_depth: None,
                agent_preset: None,
            },
            options: SessionDataCreateOptions {
                seed: Vec::new(),
                inherited_event_count: 0,
                parent_source: Some(ParentSource {
                    session_id: source.clone(),
                    end_seq: 0,
                }),
            },
        });
    }
    let at = boundary.unwrap_or_else(|| last.saturating_sub(1));
    if at >= last {
        let tail = if last == 0 {
            "none".to_owned()
        } else {
            format!("{}", last - 1)
        };
        return Err(format!(
            "fork boundary {at} does not exist in session \"{source}\" (last seq: {tail})"
        ));
    }
    build_fork_creation_from_log(
        source_header,
        source_events,
        persisted_count,
        child_id,
        SessionForkOptions {
            at,
            meta: Some(SessionForkMeta {
                cwd: source_header.cwd.clone(),
                ..SessionForkMeta::default()
            }),
            created_at: (service.clock)(),
        },
    )
    .map_err(|error| error.to_string())
}

pub(super) fn service_fork(
    service: &mut SessionService,
    request: &serde_json::Value,
) -> Result<Vec<u8>, String> {
    let source = require_id(request, "source")?;
    let child_id = optional_id(request, "childId")?;
    let boundary = match request.get("boundary") {
        None | Some(serde_json::Value::Null) => None,
        Some(value) => Some(
            value
                .as_u64()
                .ok_or_else(|| "boundary must be a non-negative safe integer".to_owned())?,
        ),
    };
    let (source_header, source_events, persisted_count) = fork_source(service, &source)?;
    let child_id = match child_id {
        Some(id) => {
            if service.store().get(&id).is_some() {
                return Err(format!("session \"{id}\" already exists"));
            }
            id
        }
        None => service.store_mut().mint_id(),
    };
    let creation = fork_creation(
        service,
        &source,
        &source_header,
        &source_events,
        persisted_count,
        child_id,
        boundary,
    )?;
    let create_id = creation.header.id.clone();
    let data = service
        .provider()
        .create(creation.header, creation.options)
        .map_err(|error| error.to_string())?;
    let data_id = data.data_id();
    service.remember_data_id(&create_id, data_id);
    let provider = Arc::clone(service.provider());
    let data_ids = Arc::clone(&service.data_ids);
    let (session_id, mut detach) = service
        .store_mut()
        .create_with_data(data.into_session_log(), |_| Ok(()))
        .map_err(|error| {
            lock(&data_ids).remove(&create_id);
            let _ = provider.close_session(&create_id);
            error.to_string()
        })?;
    let suffix = service
        .store()
        .get(&session_id)
        .map(|session| session.events().to_vec())
        .unwrap_or_default();
    if let Err(error) = provider.append_suffix(&session_id, &suffix) {
        service.store_mut().detach(&mut detach);
        return Err(error.to_string());
    }
    lock(&service.detaches).insert(session_id.clone(), detach);
    reply_bytes(
        &serde_json::json!({ "sessionId": session_id.as_str() }),
        "session fork",
    )
}

/// Builds one balanced fork seed over an exact source prefix (the dsh
/// `SessionCommandController.fork` pre-create half: `observeSession` →
/// boundary select → `buildForkSeed`).
///
/// The source resolves live-first, then cold, so a cold session forks
/// without resuming its Agent. An omitted boundary selects the latest
/// completed-turn prefix (the dsh `latestCompletedPrefixBoundary`). Nothing
/// is written: the reply is a pure projection of the source's stored events.
///
/// # Errors
///
/// The source is unknown to both the live store and persistence
/// (`session "X" not found`), no turn has completed (`no completed turn to
/// fork from`), an explicit boundary is not a contiguous event seq, or the
/// seed construction itself refuses.
pub(super) fn service_fork_seed(
    service: &SessionService,
    request: &serde_json::Value,
) -> Result<Vec<u8>, String> {
    let source = require_id(request, "source")?;
    let requested = optional_u64(request, "boundary")?;
    let (header, events) = read_fork_source(service, &source)?;
    let boundary = match requested {
        Some(boundary) => boundary,
        None => latest_completed_prefix_boundary(&events)
            .ok_or_else(|| format!("session \"{source}\" has no completed turn to fork from"))?,
    };
    let last = u64::try_from(events.len()).unwrap_or(u64::MAX);
    if boundary >= last {
        let tail = if last == 0 {
            "none".to_owned()
        } else {
            format!("{}", last - 1)
        };
        return Err(format!(
            "event {boundary} does not exist in session \"{source}\" (last seq: {tail})"
        ));
    }
    let seed =
        fr_session::fork::build_fork_seed(&events, boundary).map_err(|error| error.to_string())?;
    let inherited = boundary + 1;
    let seed_rows = seed
        .iter()
        .map(serde_json::to_value)
        .collect::<Result<Vec<_>, _>>()
        .map_err(|error| format!("fork seed encode failed: {error}"))?;
    let mut reply = serde_json::json!({
        "seed": seed_rows,
        "inheritedEventCount": inherited,
        "parentSession": source.as_str(),
    });
    if let Some(cwd) = &header.cwd {
        reply["cwd"] = serde_json::Value::String(cwd.clone());
    }
    // The preset the child inherits is the one the source is CURRENTLY running
    // under, not just its creation header (the dsh `presetForObservation` reads
    // the projected value, which the last `agent-preset/selected` advances).
    if let Some(preset) = current_source_preset(&header, &events) {
        reply["agentPreset"] = serde_json::Value::String(preset);
    }
    if let Some(origin) = &header.origin {
        reply["origin"] = serde_json::to_value(origin)
            .map_err(|error| format!("fork seed origin encode failed: {error}"))?;
    }
    reply_bytes(&reply, "fork seed")
}

/// The preset a source session is currently running under: its creation header
/// advanced by the last `agent-preset/selected` record (the dsh
/// `presetForObservation`, which reads the projected `agentPreset`, not the
/// header alone). A malformed record is skipped here — the source's log must
/// still fork; the adopt gate is the loud one, not this read.
pub(super) fn current_source_preset(
    header: &SessionHeader,
    events: &[SessionEvent],
) -> Option<String> {
    let mut preset = header.agent_preset.clone();
    for event in events {
        let SessionEventData::Unknown(unknown) = &event.data else {
            continue;
        };
        if unknown.type_name != "agent-preset/selected" {
            continue;
        }
        if let Some(selected) = unknown
            .data
            .get("agentPreset")
            .and_then(serde_json::Value::as_str)
            .filter(|text| !text.is_empty())
        {
            preset = Some(selected.to_owned());
        }
    }
    preset
}

/// Resolves one fork source's header and complete event log, live-first then
/// cold (the dsh `observeSession` live-preferred corpus read).
///
/// # Errors
///
/// The cold read's persistence refusal (corruption classified with the
/// shared prefix), or the both-absent `session "X" not found`.
pub(super) fn read_fork_source(
    service: &SessionService,
    source: &SessionId,
) -> Result<(SessionHeader, Vec<SessionEvent>), String> {
    if let Some(session) = service.store().get(source) {
        return Ok((session.header().clone(), session.events().to_vec()));
    }
    let loaded = service
        .provider()
        .cold_read(source)
        .map_err(persisted_cold_read_text)?;
    let Some(loaded) = loaded else {
        return Err(format!("session \"{source}\" not found"));
    };
    Ok((loaded.meta.clone(), loaded.events.clone()))
}

/// The last completed-turn prefix boundary (the dsh
/// `latestCompletedPrefixBoundary`, commands.ts:80-90): the last `turn/end`
/// seq advanced over the standalone rows that follow it, stopping before the
/// next `turn/start`, an appended `user/message`, or an
/// `agent/inbox/spliced`.
///
/// `None` when no turn has completed.
pub(super) fn latest_completed_prefix_boundary(events: &[SessionEvent]) -> Option<u64> {
    let last_end = events
        .iter()
        .rposition(|event| event.data.type_name() == event_type::TURN_END)?;
    let mut boundary = u64::try_from(last_end).ok()?;
    for event in &events[last_end + 1..] {
        if event.data.type_name() == event_type::TURN_START {
            break;
        }
        if event.data.type_name() == event_type::USER_MESSAGE
            && matches!(event.surface_op, Some(SurfaceOp::Append(_)))
        {
            break;
        }
        if event.data.type_name() == "agent/inbox/spliced" {
            break;
        }
        boundary = event.seq.get();
    }
    Some(boundary)
}

/// Maps one resume-open refusal to the wire failure text. A taken write
/// claim or cross-process writer lease is the dsh `session/writer-held`
/// failure (`SessionAlreadyOwnedError`): carry the stable code token so
/// consumers (the Web session resolver and session-auto-resume) preserve the
/// marker instead of mistaking another writer for an internal fault.
pub(super) fn resume_open_error(error: impl std::fmt::Display) -> String {
    let message = error.to_string();
    // Every `PersistError::AlreadyOwned` text: the kernel lease holder
    // (`another writer`), the in-process write claim, or the lease inode
    // verification exhaustion (all `SessionAlreadyOwnedError` in dsh).
    if message.contains("is already owned by another writer")
        || message.contains("is already owned by an active write handle")
        || message.contains("write lock could not be verified against its lock file")
    {
        format!("session/writer-held: {message}")
    } else {
        message
    }
}

pub(super) fn service_resume(
    service: &mut SessionService,
    request: &serde_json::Value,
) -> Result<Vec<u8>, String> {
    let id = require_id(request, "id")?;
    let data = service
        .provider()
        .open_write(&id)
        .map_err(resume_open_error)?;
    let cwd = data.header().cwd.clone();
    let data_id = data.data_id();
    let (session_id, detach) = service
        .store_mut()
        .create_with_data(data.into_session_log(), |_| Ok(()))
        .map_err(|error| error.to_string())?;
    service.remember_data_id(&session_id, data_id);
    lock(&service.detaches).insert(session_id.clone(), detach);
    reply_bytes(
        &serde_json::json!({
            "sessionId": session_id.as_str(),
            "cwd": cwd,
        }),
        "session resume",
    )
}

pub(super) fn service_restore(
    service: &mut SessionService,
    request: &serde_json::Value,
) -> Result<Vec<u8>, String> {
    let id = optional_id(request, "id")?;
    let meta = decode_meta(request)?;
    let seed = decode_seed(request)?;
    let inherited = optional_u64(request, "inheritedEventCount")?.unwrap_or(0);
    // The restore face is the other `fromRestore` caller: the caller hands
    // back events it read itself, so the same marker rule applies.
    let (session_id, detach) = service
        .store
        .create_with_mode(id, &meta, seed, inherited, SeedMode::Restore, |_, _| Ok(()))
        .map_err(|error| error.to_string())?;
    lock(&service.detaches).insert(session_id.clone(), detach);
    reply_bytes(
        &serde_json::json!({ "sessionId": session_id.as_str() }),
        "session restore",
    )
}

pub(super) fn service_dispose(
    service: &mut SessionService,
    request: &serde_json::Value,
) -> Result<Vec<u8>, String> {
    let id = require_id(request, "id")?;
    let disposed = service.dispose(&id)?;
    reply_bytes(
        &serde_json::json!({ "disposed": disposed }),
        "session dispose",
    )
}

impl SessionService {
    /// Disposes one live session by consuming its detach capability.
    ///
    /// This is the boundary carrier for the dsh disposal tail
    /// (`detachSession`): the capability removes the store entry and
    /// publishes the paired `session/disposed` edge, whose listener closes
    /// the write handle and mirrors the disposal. Without the consumption
    /// the write lease survives until the process exits, so a later
    /// `resume` of the same id refuses with `AlreadyOwned`.
    ///
    /// An id with no retained capability is a no-op (`false`): the agent
    /// side disposes on the realm-retire tail, which can follow a failed
    /// create that never entered the store.
    ///
    /// # Errors
    ///
    /// Returns the disposal listener's failure text (a close failure the
    /// store contains as the listener error).
    pub fn dispose(&mut self, id: &SessionId) -> Result<bool, String> {
        let Some(mut detach) = lock(&self.detaches).remove(id) else {
            return Ok(false);
        };
        self.store.detach(&mut detach);
        Ok(true)
    }
    /// The plugin-teardown arm: dispose every live session, then close the
    /// remaining handles so the persistence workers terminate.
    ///
    /// # Errors
    ///
    /// Returns the aggregated disposal failure text (a `session/disposed`
    /// listener failure or the backend close failure).
    pub fn dispose_all(&mut self) -> Result<(), String> {
        let ids: Vec<SessionId> = lock(&self.detaches).keys().cloned().collect();
        let mut failures: Vec<String> = Vec::new();
        for id in ids {
            if let Err(error) = self.dispose(&id) {
                failures.push(format!("session \"{id}\" dispose failed: {error}"));
            }
        }
        if let Err(error) = self.teardown() {
            failures.push(format!("session teardown failed: {error}"));
        }
        if failures.is_empty() {
            Ok(())
        } else {
            Err(failures.join("; "))
        }
    }
}
