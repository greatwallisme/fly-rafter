//! The fr-session service face over the dougong dynamic channel.
//!
//! Phase 13 slice H: the JSON method surface over one assembled
//! [`SessionStore`] + [`JsonlBackend`] runtime, and the Q43-A outbound
//! drain lane the host event pump relays onto the kernel bus.
//!
//! Method map (0/1 are the shell's declare-event-types/describe):
//! - 2 create: `{id?, meta?, seed?, inheritedEventCount?}` — the full
//!   dsh create transaction (prepare, take write ownership, publish) with
//!   the persistence hook at the `createStoredSession` position;
//! - 3 append: `{id, type, data, surfaceOp?, sourceEventSeqs?}` — the dsh
//!   `session.append(type, data, opts?)` contract; time is assigned here
//!   from the injected clock (dsh `Date.now()` is internal too);
//! - 4 flush: `{id}` — the store flush checkpoint; replies
//!   `{"participated": bool}` (dsh flush return);
//! - 5 fork: `{source, childId?, boundary?}` — the store fork rejection
//!   family; the child takes write ownership before publication;
//! - 6 resume: `{id}` — the dsh agent-loop resume flow at session level:
//!   write open first (concurrent-resume exclusion), cold read, crash
//!   repair closers appended through the handle, then publish;
//! - 7 restore: `{id?, meta?, seed, inheritedEventCount?}` — the store
//!   restore primitive (in-memory rebuild + publish, no persistence);
//! - 8 drain: `{cursors?}` — the outbound mirror lane (below);
//! - 9 read: `{id, from?, to?}` — one live session's log slice with the
//!   header and inherited count (Q107-A; the `Session.seq`/`eventAt`
//!   read face over the wire, for consumer-side tail-scan folds).
//!
//! Outbound lane (Q43-A ruling): every store edge (created/event/flush/
//! disposed) lands in a per-session cursor-numbered mirror log; the host
//! event pump drains it and re-emits the records onto the kernel bus as
//! `session/*` events. The lane is advisory (persistence correctness lives
//! entirely in the in-crate synchronous path), single-consumer (the pump),
//! and destructive on drain: everything at or below the caller's per-
//! session cursor is dropped, and the reply carries the next cursors.
//!
//! The live write routing (dsh `session/event` -> `enqueueLive`) gates on
//! publication: a dsh pre-publication append never re-emits through
//! `session/event`, so the same append here stays out of the write buffer —
//! otherwise a vetoed create would drain those events into a materialized
//! artifact and leave residue where the dsh contract promises none.
//!
//! Texts: every refusal below reuses the owning check's message verbatim;
//! the fr-authored texts (structurally unreachable in dsh's in-process
//! shapes) are the plugin-record surface-metadata refusal, the
//! sourceEventSeqs-without-surfaceOp refusal, and the drain cursor domain.

#![forbid(unsafe_code)]

use crate::persist::JsonlBackend;
use crate::persist::JsonlSessionHandle;
use crate::persist::PersistError;
use crate::persist::tracker::lock;
use crate::store::DetachHandle;
use crate::store::SessionStore;
use crate::vocabulary::EventVocabulary;
use fr_wire::event::SessionEvent;
use fr_wire::ids::SessionId;
use std::collections::HashMap;
use std::collections::HashSet;
use std::path::Path;
use std::sync::Arc;
use std::sync::Mutex;

#[cfg(test)]
use crate::persist::SessionAccess;
#[cfg(test)]
use fr_wire::event::SessionEventData;

mod sync;
use sync::{MirrorKind, OutboundLog};
mod listeners;
use listeners::{decode_append, decode_meta, decode_seed, persistence_text, projected_read_event};

/// One mirrored session event payload: serialized directly from the typed
/// event without materializing an intermediate `Value` tree.
#[derive(serde::Serialize)]
#[serde(rename_all = "camelCase")]
struct EventMirror<'a> {
    session_id: &'a str,
    event: &'a SessionEvent,
}

/// The identity-only mirror payload for created/flush/disposed edges.
#[derive(serde::Serialize)]
#[serde(rename_all = "camelCase")]
struct IdMirror<'a> {
    session_id: &'a str,
}

fn id_mirror(id: &SessionId) -> Result<Box<serde_json::value::RawValue>, String> {
    serde_json::value::to_raw_value(&IdMirror {
        session_id: id.as_str(),
    })
    .map_err(|error| format!("session mirror encode failed: {error}"))
}
mod lifecycle;
use lifecycle::{
    service_create, service_dispose, service_fork, service_fork_seed, service_restore,
    service_resume,
};
mod dispatch;
pub use dispatch::dispatch;
use dispatch::{
    optional_bool, optional_id, optional_str, optional_u64, persisted_cold_read_text, reply_bytes,
    require_id, require_str,
};

/// The provided-service name consumers inject.
///
/// The dsh domain service name; cross-plugin constants live in this
/// shell-free module so dependent artifacts never pull the FFI export
/// object in (the rlib-pulls-by-object link judgment, batch 2a).
pub const SERVICE_NAME: &str = "session-persistence";

/// Method selector: declare durable event type names
/// (`{"types": ["...", ...]}` — the activation-time vocabulary face).
pub const METHOD_DECLARE_EVENT_TYPES: u32 = 0;

/// Method selector: idempotent activation-time declare (the re-activation
/// twin: already-known types are skipped, the unknown subset lands with
/// the strict declare's admission).
pub const METHOD_DECLARE_EVENT_TYPES_ENSURE: u32 =
    fr_wire::services::session_persistence::METHOD_DECLARE_EVENT_TYPES_ENSURE;

/// Method selector: shell metadata echo (`{}`).
pub const METHOD_DESCRIBE: u32 = 1;

/// Method selector: create a session (prepare + ownership + publish).
pub const METHOD_SESSION_CREATE: u32 = 2;

/// Method selector: append one typed event.
pub const METHOD_SESSION_APPEND: u32 = 3;

/// Method selector: run the flush checkpoint for one session.
pub const METHOD_SESSION_FLUSH: u32 = 4;

/// Method selector: fork one live session.
pub const METHOD_SESSION_FORK: u32 = 5;

/// Method selector: resume a stored session (write open + repair + publish).
pub const METHOD_SESSION_RESUME: u32 = 6;

/// Method selector: rebuild a session in memory from a seed payload.
pub const METHOD_SESSION_RESTORE: u32 = 7;

/// Method selector: dispose one live session (`{id}` -> `{}`).
///
/// The dsh disposal tail (`detachSession`) has no wire twin in a
/// JS in-process kernel; fr owns the capability across the boundary, so
/// the service keeps each session's one-shot [`DetachHandle`] and consumes
/// it here. Consumption removes the store entry, publishes the paired
/// `session/disposed` edge (which closes the write handle and mirrors the
/// disposal), and therefore releases the write lease a later
/// `session/resume` of the same id needs. Idempotent for an unknown id:
/// the agent-side dispose runs on the realm-retire tail, which may follow
/// a failed create.
pub const METHOD_SESSION_DISPOSE: u32 = 12;

/// Method selector: drain the outbound mirror lane.
pub const METHOD_SESSION_DRAIN: u32 = 8;

/// Method selector: read one live session's log slice (`{id, from?, to?}`).
///
/// Q107-A — the dsh `Session.seq`/`eventAt` read face over the wire, so
/// consumers can tail-scan folds without holding the session object.
pub const METHOD_SESSION_READ: u32 = 9;

/// Method selector: read one live session's latest `request/header`
/// snapshot (`{id}` → `{"header": EpochHeader | null}`; the dsh
/// `session.requestHeader()`; the Q16b-1A route-gate seam).
pub const METHOD_REQUEST_HEADER: u32 = 10;

/// `{id}` → `{"history": ToolHistory}` — the folded tool declaration
/// history (the dsh `session.toolHistory()` in-process read; fr-own
/// wire arm).
pub const METHOD_TOOL_HISTORY: u32 = fr_wire::services::session_persistence::METHOD_TOOL_HISTORY;

/// `{id}` → `{"generation": u64}` — the surface content generation (the
/// dsh `session.surfaceGeneration` in-process read; fr-own wire arm).
pub const METHOD_SURFACE_GENERATION: u32 =
    fr_wire::services::session_persistence::METHOD_SURFACE_GENERATION;

/// `{id}` → `{"messages": [Message]}` — the derived message projection
/// (the dsh `session.deriveMessages()` in-process read; fr-own wire
/// arm).
pub const METHOD_DERIVE_MESSAGES: u32 =
    fr_wire::services::session_persistence::METHOD_DERIVE_MESSAGES;

/// `{id}` → `{"context": RequestContextData | null}` — the last
/// `request/context` event, folded incrementally (fr-own wire arm).
pub const METHOD_REQUEST_CONTEXT: u32 =
    fr_wire::services::session_persistence::METHOD_REQUEST_CONTEXT;

/// `{id}` → `{"events": [SessionEvent]}` — the surviving `system/message`
/// surface nodes in surface order (fr-own wire arm; the system-prompt fold
/// consumes exactly these).
pub const METHOD_SYSTEM_NODES: u32 = fr_wire::services::session_persistence::METHOD_SYSTEM_NODES;

/// Method selector: list the stored sessions (`{}` →
/// `{"sessions": [{"header": ...}]}`; the corpus's persisted face).
///
/// The selector sits past the projections band on the shared artifact's
/// method space (the fr-wire comment carries the judgment).
pub const METHOD_PERSISTED_LIST: u32 =
    fr_wire::services::session_persistence::METHOD_PERSISTED_LIST;

/// Method selector: read one stored session's balanced cold log
/// (`{"id"}` → `{"log": {header, inheritedEventCount, events}}` or
/// `{}`; the dsh `readColdSessionLog` wire form).
pub const METHOD_PERSISTED_COLD_READ: u32 =
    fr_wire::services::session_persistence::METHOD_PERSISTED_COLD_READ;
/// Method selector: delete one stored session (`{id}` →
/// `{"deleted": bool}`).
pub const METHOD_PERSISTED_DELETE: u32 =
    fr_wire::services::session_persistence::METHOD_PERSISTED_DELETE;

/// Method selector: read one stored session's latest `request/header`
/// snapshot (`{"id"}` → `{"header": EpochHeader | null}` or `{}` for an
/// absent session; the M3 ACP resume route preference).
pub const METHOD_PERSISTED_REQUEST_HEADER: u32 =
    fr_wire::services::session_persistence::METHOD_PERSISTED_REQUEST_HEADER;

/// Method selector: serialize one stored session's log as canonical
/// JSONL (`{"id"}` → `{"text": "..."}` or `{}` for an absent session;
/// the dsh `serializeSessionLog` wire form).
pub const METHOD_PERSISTED_EXPORT_TEXT: u32 =
    fr_wire::services::session_persistence::METHOD_PERSISTED_EXPORT_TEXT;

/// Method selector: append one log-only event to a STORED session
/// without a live Session (`{"id", "type", "data"}` → `{"seq": u64}`;
/// the messageFeedback cold-write arm, the dsh open('write') pair).
pub const METHOD_PERSISTED_COLD_APPEND: u32 =
    fr_wire::services::session_persistence::METHOD_PERSISTED_COLD_APPEND;

/// Method selector: build one balanced fork seed over an exact source prefix.
///
/// `{source, boundary?}` → `{seed, inheritedEventCount, cwd, parentSession,
/// agentPreset?, origin?}` (the dsh `SessionCommandController.fork` pre-create
/// half).
pub const METHOD_SESSION_FORK_SEED: u32 =
    fr_wire::services::session_persistence::METHOD_SESSION_FORK_SEED;

type Shared<T> = Arc<Mutex<T>>;

/// The read-path vocabulary aggregate, shared between the wire declare
/// channel and every decode gate (the Q34A ruling's single source of
/// truth: plugin activation-time declarations must reach the reads).
pub(crate) type SharedVocabulary = Shared<EventVocabulary>;

/// The assembled session runtime: the publication store, the persistence
/// backend, and the two shared cells its store listeners write through.
pub struct SessionService {
    store: SessionStore,
    backend: Arc<JsonlBackend>,
    clock: Arc<dyn Fn() -> i64 + Send + Sync>,
    /// Sessions past their publication edge — the live-routing gate.
    announced: Shared<HashSet<SessionId>>,
    outbound: Shared<OutboundLog>,
    /// The live persistence handles the service owns: create/fork/resume
    /// retain them here (the mirror machinery routes through the tracker
    /// entries an adopted handle keeps), and the disposal edge removes them.
    handles: Shared<HashMap<SessionId, JsonlSessionHandle>>,
    /// Each live session's one-shot detach capability (the dsh
    /// `detachSession` disposal tail this boundary must carry explicitly:
    /// a dropped capability cannot release the entry).
    detaches: Shared<HashMap<SessionId, DetachHandle>>,
}

impl std::fmt::Debug for SessionService {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SessionService")
            .field("store", &self.store)
            .field("announced", &lock(&self.announced).len())
            .field("outbound", &lock(&self.outbound).records.len())
            .field("handles", &lock(&self.handles).len())
            .field("detaches", &lock(&self.detaches).len())
            .finish_non_exhaustive()
    }
}

#[cfg(test)]
mod tests;

impl SessionService {
    /// Assembles the runtime: builds the backend, subscribes the four store
    /// listeners (persistence first — registration order decides which
    /// flush failure the store reports), then the mirror listeners.
    ///
    /// # Errors
    ///
    /// Returns the backend build failure (an unusable root or a failed
    /// scheduler spawn).
    pub fn new(
        root: &Path,
        known: EventVocabulary,
        clock: Arc<dyn Fn() -> i64 + Send + Sync>,
        warn: Arc<dyn Fn(String) + Send + Sync>,
    ) -> Result<Self, PersistError> {
        let known = SharedVocabulary::from(Mutex::new(known));
        let backend = JsonlBackend::builder(root, Arc::clone(&known))
            .warn_hook(Arc::clone(&warn))
            .build()?;
        // The struct keeps its own clock clone (append timestamps).
        let mut store = SessionStore::new(Arc::clone(&clock), warn);
        let announced: Shared<HashSet<SessionId>> = Arc::new(Mutex::new(HashSet::new()));
        let outbound: Shared<OutboundLog> = Arc::new(Mutex::new(OutboundLog::default()));
        let handles: Shared<HashMap<SessionId, JsonlSessionHandle>> =
            Arc::new(Mutex::new(HashMap::new()));
        let detaches: Shared<HashMap<SessionId, DetachHandle>> =
            Arc::new(Mutex::new(HashMap::new()));

        // session/event: live routing (gated on publication) + mirror.
        let backend_event = Arc::clone(&backend);
        let announced_event = Arc::clone(&announced);
        let outbound_event = Arc::clone(&outbound);
        store.subscribe_event(Arc::new(move |id, event| {
            if lock(&announced_event).contains(id) {
                backend_event.route_live(id, event);
            }
            let payload = serde_json::value::to_raw_value(&EventMirror {
                session_id: id.as_str(),
                event,
            })
            .map_err(|error| format!("session mirror encode failed: {error}"))?;
            lock(&outbound_event).push(id.clone(), MirrorKind::Event, payload);
            Ok(())
        }));

        // session/flush: persistence drain+flush first (the registered-order
        // first failure is the store's), then the mirror record.
        let backend_flush = Arc::clone(&backend);
        store.subscribe_flush(Arc::new(move |id| {
            backend_flush
                .flush_session(id)
                .map_err(|error| error.to_string())
        }));
        let outbound_flush = Arc::clone(&outbound);
        store.subscribe_flush(Arc::new(move |id| {
            lock(&outbound_flush).push(id.clone(), MirrorKind::Flush, id_mirror(id)?);
            Ok(())
        }));

        // session/disposed: unmark routing, mirror the edge, then close the
        // write handle (a close failure surfaces as the listener error the
        // store contains — the dsh warn-only disposition).
        let backend_disposed = Arc::clone(&backend);
        let announced_disposed = Arc::clone(&announced);
        let outbound_disposed = Arc::clone(&outbound);
        let handles_disposed = Arc::clone(&handles);
        store.subscribe_disposed(Arc::new(move |id| {
            lock(&announced_disposed).remove(id);
            lock(&handles_disposed).remove(id);
            lock(&outbound_disposed).push(id.clone(), MirrorKind::Disposed, id_mirror(id)?);
            backend_disposed
                .close_session(id)
                .map_err(|error| error.to_string())
        }));

        // session/created: mark the publication edge and mirror it. The
        // mirror payload carries the id; headers travel the stat/open faces.
        let announced_created = Arc::clone(&announced);
        let outbound_created = Arc::clone(&outbound);
        store.subscribe_created(Arc::new(move |id| {
            lock(&announced_created).insert(id.clone());
            lock(&outbound_created).push(id.clone(), MirrorKind::Created, id_mirror(id)?);
            Ok(())
        }));

        Ok(Self {
            store,
            backend,
            clock,
            announced,
            outbound,
            handles,
            detaches,
        })
    }
    /// The publication store (read-only face).
    #[must_use]
    pub const fn store(&self) -> &SessionStore {
        &self.store
    }
    /// The persistence backend (stat/list/flush/teardown face).
    #[must_use]
    pub const fn backend(&self) -> &Arc<JsonlBackend> {
        &self.backend
    }
    /// Test access to the listener registries.
    #[cfg(test)]
    pub(crate) const fn store_mut(&mut self) -> &mut SessionStore {
        &mut self.store
    }
    /// The dsh install teardown arm: close every open handle, draining
    /// their live buffers first; failures aggregate.
    ///
    /// # Errors
    ///
    /// Returns the `<name> dispose failed` aggregate.
    pub fn teardown(&self) -> Result<(), PersistError> {
        self.backend.close_all()
    }
}
