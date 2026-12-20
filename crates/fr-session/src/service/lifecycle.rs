use super::{
    SessionService, decode_meta, decode_seed, optional_id, optional_u64, persisted_cold_read_text,
    persistence_text, reply_bytes, require_id,
};
use crate::persist::SessionAccess;
use crate::persist::tracker::lock;
use crate::session::SeedMode;
use crate::store::SessionMeta;
use fr_wire::event::SessionEvent;
use fr_wire::event::SessionEventData;
use fr_wire::event::SessionHeader;
use fr_wire::event::SurfaceOp;
use fr_wire::event::event_type;
use fr_wire::ids::SessionId;
use std::sync::Arc;

pub(super) fn service_create(
    service: &mut SessionService,
    request: &serde_json::Value,
) -> Result<Vec<u8>, String> {
    let id = optional_id(request, "id")?;
    let meta = decode_meta(request)?;
    let seed = decode_seed(request)?;
    let inherited = optional_u64(request, "inheritedEventCount")?.unwrap_or(0);
    let backend = Arc::clone(&service.backend);
    let handles = Arc::clone(&service.handles);
    let (session_id, detach) = service
        .store
        .create_with(id, &meta, seed, inherited, |session, inherited| {
            backend
                .create(session.header(), inherited)
                .map(|handle| {
                    lock(&handles).insert(session.header().id.clone(), handle);
                })
                .map_err(|error| persistence_text(&error))
        })
        .map_err(|error| error.to_string())?;
    if let Err(error) = service.sync_unstored_suffix(&session_id) {
        // The session entered the store and announced live before this
        // suffix sync; a failure here (ENOSPC being the shape) must not
        // leave a live, announced, unpersisted session behind while the
        // caller treats the create as failed — a retry of the same id
        // would answer "already exists" forever (session.md item 10).
        // The local `detach` capability (never inserted into
        // `self.detaches` — that happens only on success below) rolls the
        // creation back: the disposal edge unroutes and closes the handle.
        service.roll_back_creation(&session_id, detach);
        return Err(error);
    }
    lock(&service.detaches).insert(session_id.clone(), detach);
    reply_bytes(
        &serde_json::json!({ "sessionId": session_id.as_str() }),
        "session create",
    )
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
    let backend = Arc::clone(&service.backend);
    let handles = Arc::clone(&service.handles);
    let (session_id, detach) = service
        .store
        .fork_with(&source, child_id, boundary, |session, inherited| {
            backend
                .create(session.header(), inherited)
                .map(|handle| {
                    lock(&handles).insert(session.header().id.clone(), handle);
                })
                .map_err(|error| persistence_text(&error))
        })
        .map_err(|error| error.to_string())?;
    if let Err(error) = service.sync_unstored_suffix(&session_id) {
        // The session entered the store and announced live before this
        // suffix sync; a failure here (ENOSPC being the shape) must not
        // leave a live, announced, unpersisted session behind while the
        // caller treats the create as failed — a retry of the same id
        // would answer "already exists" forever (session.md item 10).
        // The local `detach` capability (never inserted into
        // `self.detaches` — that happens only on success below) rolls the
        // creation back: the disposal edge unroutes and closes the handle.
        service.roll_back_creation(&session_id, detach);
        return Err(error);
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
        crate::fork::build_fork_seed(&events, boundary).map_err(|error| error.to_string())?;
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
    if let Some(session) = service.store.get(source) {
        return Ok((session.header().clone(), session.events().to_vec()));
    }
    let loaded = service
        .backend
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

pub(super) fn service_resume(
    service: &mut SessionService,
    request: &serde_json::Value,
) -> Result<Vec<u8>, String> {
    let id = require_id(request, "id")?;
    let handle = service
        .backend
        .open(&id, SessionAccess::Write)
        .map_err(|error| persistence_text(&error))?;
    let outcome = (|| -> Result<(SessionId, Option<String>), String> {
        let read = handle
            .read(0, fr_wire::ids::SAFE_INTEGER_MAX)
            .map_err(|error| persistence_text(&error))?;
        // Semantic crash repair: persistence hands back the physically
        // valid log; an interrupted final turn receives its synthetic
        // closers through the same handle as an ordinary batch.
        let closers = crate::repair::interrupted_turn_closers(&read.events)
            .map_err(|error| error.to_string())?;
        if !closers.is_empty() {
            handle
                .append(&closers)
                .map_err(|error| persistence_text(&error))?;
        }
        let mut seed = read.events;
        seed.extend(closers);
        // Everything the handle already stores: the resume's constructor may
        // append one marker on top of the seed, and only that suffix is
        // unstored, so the write below must start past this watermark.
        let stored_prefix = seed.len();
        let inherited = handle.inherited_event_count();
        let header = handle.header();
        // The resume reply carries the cwd additively: the agent loop's
        // resume assembly needs it, and a second SESSION_READ for one
        // field re-serializes the whole log (a measured resume cost).
        let cwd = header.cwd.clone();
        let meta = SessionMeta {
            created_at: Some(header.created_at),
            cwd: header.cwd.clone(),
            parent_session: header.parent_session.clone(),
            is_seeded: header.is_seeded,
            origin: header.origin,
            delegation_depth: header.delegation_depth,
            agent_preset: header.agent_preset.clone(),
        };
        // Resume is the dsh `fromRestore` shape: the seed was read back from
        // storage, so the constructor owns the ordinary end-seed marker when
        // the log does not already end in one.
        let (session_id, detach) = service
            .store
            .create_with_mode(
                Some(id.clone()),
                &meta,
                seed,
                inherited,
                SeedMode::Restore,
                |_, _| Ok(()),
            )
            .map_err(|error| error.to_string())?;
        // Persist only the constructor's own suffix (the marker, if it
        // appended one). The seed itself is what the handle just read back, so
        // replaying it would re-emit stored event seqs and fail the contiguous
        // append check with `expected N at index 0, got N+1`.
        let appendable = service
            .store
            .get(&session_id)
            .map(|session| {
                let events = session.events();
                // The constructor only ever appends, so the stored prefix is
                // still a valid start; clamp defensively so a shorter log can
                // never panic here.
                let start = stored_prefix.min(events.len());
                events[start..].to_vec()
            })
            .unwrap_or_default();
        if !appendable.is_empty() {
            handle
                .append(&appendable)
                .map_err(|error| persistence_text(&error))?;
        }
        lock(&service.detaches).insert(session_id.clone(), detach);
        Ok((session_id, cwd))
    })();
    // Rollback swallows the close failure: the setup failure is primary
    // (the veto path already closed the handle through the disposal edge).
    // Success retains the handle: a live resume keeps holding the claim, so
    // a second resume of the same id refuses before any I/O (dsh resumeWith).
    if outcome.is_err() {
        let _ = handle.close();
    } else {
        lock(&service.handles).insert(id, handle);
    }
    let (session_id, cwd) = outcome?;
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
    /// Stores the seed a session replayed into the store through its write
    /// handle (dsh `appendUnstoredSuffix` at the publication commit point).
    /// Runs after the publication edge: a veto rolls the session back with
    /// an unmaterialized handle, so the veto path keeps the no-residue
    /// contract the dsh create path documents.
    ///
    /// # Errors
    ///
    /// Returns the append failure text.
    /// Rolls one half-created session back: detaches the still-local
    /// capability (the disposal edge unroutes and closes the handle) so a
    /// same-id retry succeeds and no live-unpersisted ghost lingers
    /// (session.md item 10). The handle was never inserted into
    /// `self.detaches` on the failure path, so it must arrive here by
    /// value, not be looked up.
    pub(super) fn roll_back_creation(
        &mut self,
        _id: &SessionId,
        mut detach: crate::store::DetachHandle,
    ) {
        self.store.detach(&mut detach);
    }
}
