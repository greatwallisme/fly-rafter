//! The fr-session-store service face over the dougong dynamic channel.
//!
//! The plugin provides two services: `session-persistence` (the existing
//! store + persisted wire face, selectors 0-1013) and `session-data` (the
//! State Map and data service, selectors 2000-2009). The store composes the
//! `fr-session-data-persisted` provider in-process: the provider owns the
//! JSONL backend, the write handles, and the State Map; the store owns the
//! live `SessionStore` and the outbound mirror lane.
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
//! entirely in the in-process provider path), single-consumer (the pump),
//! and destructive on drain: everything at or below the caller's per-
//! session cursor is dropped, and the reply carries the next cursors.

#![forbid(unsafe_code)]

use fr_session::store::DetachHandle;
use fr_session::store::SessionStore;
use fr_session::vocabulary::EventVocabulary;
use fr_session_data::{
    DataView, SessionDataId, SessionStateHandle, SessionStateRegistration, SessionStoredStateRows,
};
use fr_session_data_persisted::PersistedSessionDataService;
use fr_session_data_persisted::backend::{BackendConfig, PersistedBackend};
use fr_session_data_persisted::persist::PersistError;
use fr_session_data_persisted::persist::tracker::lock;
use fr_wire::event::SessionEvent;
use fr_wire::ids::SessionId;
use std::collections::HashMap;
use std::collections::HashSet;
use std::path::Path;
use std::sync::Arc;
use std::sync::Mutex;

#[cfg(test)]
use fr_wire::event::SessionEventData;

mod state_defs;
use state_defs::{request_context_definition, request_header_definition};

mod sync;
use sync::{MirrorKind, OutboundLog};
mod listeners;
use listeners::{decode_append, decode_meta, decode_seed, projected_read_event};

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
pub const METHOD_SESSION_DISPOSE: u32 = 12;

/// Method selector: drain the outbound mirror lane.
pub const METHOD_SESSION_DRAIN: u32 = 8;

/// Method selector: read one live session's log slice (`{id, from?, to?}`).
pub const METHOD_SESSION_READ: u32 = 9;

/// Method selector: read one live session's latest `request/header`
/// snapshot (`{id}` → `{"header": EpochHeader | null}`).
pub const METHOD_REQUEST_HEADER: u32 = 10;

/// `{id}` → `{"history": ToolHistory}` — the folded tool declaration
/// history.
pub const METHOD_TOOL_HISTORY: u32 = fr_wire::services::session_persistence::METHOD_TOOL_HISTORY;

/// `{id}` → `{"generation": u64}` — the surface content generation.
pub const METHOD_SURFACE_GENERATION: u32 =
    fr_wire::services::session_persistence::METHOD_SURFACE_GENERATION;

/// `{id}` → `{"messages": [Message]}` — the derived message projection.
pub const METHOD_DERIVE_MESSAGES: u32 =
    fr_wire::services::session_persistence::METHOD_DERIVE_MESSAGES;

/// `{id}` → `{"context": RequestContextData | null}` — the last
/// `request/context` event.
pub const METHOD_REQUEST_CONTEXT: u32 =
    fr_wire::services::session_persistence::METHOD_REQUEST_CONTEXT;

/// `{id}` → `{"events": [SessionEvent]}` — the surviving `system/message`
/// surface nodes in surface order.
pub const METHOD_SYSTEM_NODES: u32 = fr_wire::services::session_persistence::METHOD_SYSTEM_NODES;

/// Method selector: list the stored sessions.
pub const METHOD_PERSISTED_LIST: u32 =
    fr_wire::services::session_persistence::METHOD_PERSISTED_LIST;
/// Method selector: read one stored session's immutable header.
pub const METHOD_PERSISTED_STAT: u32 =
    fr_wire::services::session_persistence::METHOD_PERSISTED_STAT;
/// Method selector: the store identity (dsh `persistenceId`).
pub const METHOD_PERSISTED_IDENTITY: u32 =
    fr_wire::services::session_persistence::METHOD_PERSISTED_IDENTITY;

/// Method selector: read one stored session's balanced cold log.
pub const METHOD_PERSISTED_COLD_READ: u32 =
    fr_wire::services::session_persistence::METHOD_PERSISTED_COLD_READ;
/// Method selector: delete one stored session (`{id}` → `{"deleted": bool}`).
pub const METHOD_PERSISTED_DELETE: u32 =
    fr_wire::services::session_persistence::METHOD_PERSISTED_DELETE;

/// Method selector: read one stored session's latest `request/header`.
pub const METHOD_PERSISTED_REQUEST_HEADER: u32 =
    fr_wire::services::session_persistence::METHOD_PERSISTED_REQUEST_HEADER;

/// Method selector: serialize one stored session's log as canonical JSONL.
pub const METHOD_PERSISTED_EXPORT_TEXT: u32 =
    fr_wire::services::session_persistence::METHOD_PERSISTED_EXPORT_TEXT;

/// Method selector: append one log-only event to a stored session.
pub const METHOD_PERSISTED_COLD_APPEND: u32 =
    fr_wire::services::session_persistence::METHOD_PERSISTED_COLD_APPEND;

/// Method selector: build one balanced fork seed over an exact source prefix.
pub const METHOD_SESSION_FORK_SEED: u32 =
    fr_wire::services::session_persistence::METHOD_SESSION_FORK_SEED;

/// Method selector: the backend's deletion capabilities.
pub const METHOD_PERSISTED_CAPABILITIES: u32 =
    fr_wire::services::session_persistence::METHOD_PERSISTED_CAPABILITIES;

/// Method selector: reserve one stored session for deletion.
pub const METHOD_PERSISTED_RESERVE_DELETION: u32 =
    fr_wire::services::session_persistence::METHOD_PERSISTED_RESERVE_DELETION;

/// Method selector: delete a reserved artifact.
pub const METHOD_PERSISTED_RESERVATION_DELETE: u32 =
    fr_wire::services::session_persistence::METHOD_PERSISTED_RESERVATION_DELETE;

/// Method selector: release a deletion reservation without deleting.
pub const METHOD_PERSISTED_RESERVATION_RELEASE: u32 =
    fr_wire::services::session_persistence::METHOD_PERSISTED_RESERVATION_RELEASE;

/// The `session-data` service selectors (the disjoint 2000+ band).
pub use fr_wire::services::session_data::{
    METHOD_CHECKPOINT as METHOD_DATA_CHECKPOINT,
    METHOD_DECODE_CHECKPOINT as METHOD_DATA_DECODE_CHECKPOINT,
    METHOD_DESCRIBE as METHOD_DATA_DESCRIBE, METHOD_EXPIRE as METHOD_DATA_EXPIRE,
    METHOD_GET_STATE as METHOD_DATA_GET_STATE, METHOD_GET_STATES as METHOD_DATA_GET_STATES,
    METHOD_HYDRATE as METHOD_DATA_HYDRATE, METHOD_INVALIDATE as METHOD_DATA_INVALIDATE,
    METHOD_RESTORE_CHECKPOINT as METHOD_DATA_RESTORE_CHECKPOINT,
    METHOD_UPDATE_STATE as METHOD_DATA_UPDATE_STATE, SERVICE_NAME as DATA_SERVICE_NAME,
};

type Shared<T> = Arc<Mutex<T>>;

/// The assembled session runtime: the publication store, the persisted data
/// provider, and the shared cells its store listeners write through.
pub struct SessionService {
    store: SessionStore,
    provider: Arc<PersistedSessionDataService>,
    clock: Arc<dyn Fn() -> i64 + Send + Sync>,
    /// Sessions past their publication edge — the live-routing gate.
    announced: Shared<HashSet<SessionId>>,
    outbound: Shared<OutboundLog>,
    /// Each live session's one-shot detach capability.
    detaches: Shared<HashMap<SessionId, DetachHandle>>,
    /// The data id of each live session (the State Map cell key).
    data_ids: Shared<HashMap<SessionId, SessionDataId>>,
    /// The kernel state registrations held for the service lifetime.
    state_handles: Vec<SessionStateHandle>,
}

impl std::fmt::Debug for SessionService {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SessionService")
            .field("store", &self.store)
            .field("announced", &lock(&self.announced).len())
            .field("outbound", &lock(&self.outbound).records.len())
            .field("detaches", &lock(&self.detaches).len())
            .field("data_ids", &lock(&self.data_ids).len())
            .finish_non_exhaustive()
    }
}

#[cfg(test)]
mod tests;
#[cfg(test)]
mod tests_deletion;

impl SessionService {
    /// Assembles the runtime: builds the provider, registers the kernel
    /// state definitions on the State Map, and subscribes the four store
    /// listeners (persistence first — registration order decides which
    /// flush failure the store reports), then the mirror listeners.
    ///
    /// # Errors
    ///
    /// Returns the backend build failure (an unusable root or a failed
    /// scheduler spawn) or a state-registration refusal.
    pub fn new(
        root: &Path,
        known: EventVocabulary,
        clock: Arc<dyn Fn() -> i64 + Send + Sync>,
        warn: Arc<dyn Fn(String) + Send + Sync>,
    ) -> Result<Self, PersistError> {
        Self::new_with_config(root, known, clock, warn, &BackendConfig::default())
    }

    /// Assembles the runtime over the selected persistence backend config.
    ///
    /// # Errors
    ///
    /// Returns the backend build failure or a state-registration refusal.
    pub fn new_with_config(
        root: &Path,
        known: EventVocabulary,
        clock: Arc<dyn Fn() -> i64 + Send + Sync>,
        warn: Arc<dyn Fn(String) + Send + Sync>,
        config: &BackendConfig,
    ) -> Result<Self, PersistError> {
        let provider = PersistedSessionDataService::new_with_config(
            root,
            known,
            Arc::clone(&clock),
            Arc::clone(&warn),
            config,
        )?;
        let mut state_handles = Vec::new();
        for definition in [request_header_definition(), request_context_definition()] {
            let registration = SessionStateRegistration::new(definition)
                .map_err(|error| PersistError::InvalidInput(error.to_string()))?;
            let handle = provider
                .core()
                .register(&registration)
                .map_err(|error| PersistError::InvalidInput(error.to_string()))?;
            state_handles.push(handle);
        }
        let mut store = SessionStore::new(Arc::clone(&clock), warn);
        let announced: Shared<HashSet<SessionId>> = Arc::new(Mutex::new(HashSet::new()));
        let outbound: Shared<OutboundLog> = Arc::new(Mutex::new(OutboundLog::default()));
        let detaches: Shared<HashMap<SessionId, DetachHandle>> =
            Arc::new(Mutex::new(HashMap::new()));
        let data_ids: Shared<HashMap<SessionId, SessionDataId>> =
            Arc::new(Mutex::new(HashMap::new()));

        // session/event: live routing (gated on publication) + mirror.
        let provider_event = Arc::clone(&provider);
        let announced_event = Arc::clone(&announced);
        let outbound_event = Arc::clone(&outbound);
        store.subscribe_event(Arc::new(move |id, event| {
            if lock(&announced_event).contains(id) {
                provider_event.route_live(id, event);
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
        let provider_flush = Arc::clone(&provider);
        store.subscribe_flush(Arc::new(move |id| {
            provider_flush
                .flush_session(id)
                .map_err(|error| error.to_string())
        }));
        let outbound_flush = Arc::clone(&outbound);
        store.subscribe_flush(Arc::new(move |id| {
            lock(&outbound_flush).push(id.clone(), MirrorKind::Flush, id_mirror(id)?);
            Ok(())
        }));

        // session/disposed: unmark routing, drop the State Map cells, mirror
        // the edge, then close the write handle.
        let provider_disposed = Arc::clone(&provider);
        let announced_disposed = Arc::clone(&announced);
        let outbound_disposed = Arc::clone(&outbound);
        let data_ids_disposed = Arc::clone(&data_ids);
        store.subscribe_disposed(Arc::new(move |id| {
            lock(&announced_disposed).remove(id);
            let data_id = lock(&data_ids_disposed).remove(id);
            if let Some(data_id) = data_id {
                provider_disposed.drop_data(data_id);
            }
            lock(&outbound_disposed).push(id.clone(), MirrorKind::Disposed, id_mirror(id)?);
            provider_disposed
                .close_session(id)
                .map_err(|error| error.to_string())
        }));

        // session/created: mark the publication edge and mirror it.
        let announced_created = Arc::clone(&announced);
        let outbound_created = Arc::clone(&outbound);
        store.subscribe_created(Arc::new(move |id| {
            lock(&announced_created).insert(id.clone());
            lock(&outbound_created).push(id.clone(), MirrorKind::Created, id_mirror(id)?);
            Ok(())
        }));

        Ok(Self {
            store,
            provider,
            clock,
            announced,
            outbound,
            detaches,
            data_ids,
            state_handles,
        })
    }

    /// The publication store (read-only face).
    #[must_use]
    pub const fn store(&self) -> &SessionStore {
        &self.store
    }

    /// The persistence backend (stat/list/flush/teardown face).
    #[must_use]
    pub fn backend(&self) -> &Arc<dyn PersistedBackend> {
        self.provider.backend()
    }

    /// The persisted data provider.
    #[must_use]
    pub const fn provider(&self) -> &Arc<PersistedSessionDataService> {
        &self.provider
    }

    /// Mutable access to the publication store (the lifecycle arms).
    pub(crate) const fn store_mut(&mut self) -> &mut SessionStore {
        &mut self.store
    }

    /// The dsh install teardown arm: expire the data service, dispose every
    /// live session, and close every open handle.
    ///
    /// # Errors
    ///
    /// Returns the aggregate disposal failure.
    pub fn teardown(&self) -> Result<(), PersistError> {
        self.provider.expire();
        for handle in &self.state_handles {
            handle.dispose();
        }
        self.provider.close_all()
    }

    /// A borrowed read-only data view over one live session's log with its
    /// State Map data id.
    #[must_use]
    pub fn live_data_view(&self, id: &SessionId) -> Option<DataView<'_>> {
        let session = self.store.get(id)?;
        let data_id = lock(&self.data_ids).get(id).copied()?;
        Some(DataView::new(
            data_id,
            session.header(),
            session.inherited_event_count(),
            session.events(),
            Arc::clone(self.provider.core()),
        ))
    }

    /// Records the data id of a live session (called by the lifecycle arms).
    pub(crate) fn remember_data_id(&self, id: &SessionId, data_id: SessionDataId) {
        lock(&self.data_ids).insert(id.clone(), data_id);
    }

    /// Serves one `session-data` method invocation.
    ///
    /// # Errors
    ///
    /// Returns the failure text the host surfaces as `STATUS_FAILED`.
    pub fn dispatch_data(&mut self, method: u32, payload: &[u8]) -> Result<Vec<u8>, String> {
        let request: serde_json::Value = if payload.is_empty() {
            serde_json::Value::Object(serde_json::Map::new())
        } else {
            serde_json::from_slice(payload)
                .map_err(|error| format!("session-data payload must be JSON: {error}"))?
        };
        match method {
            METHOD_DATA_DESCRIBE => reply_bytes(
                &serde_json::json!({
                    "name": DATA_SERVICE_NAME,
                    "formatVersion": fr_session_data_persisted::SESSION_FORMAT_VERSION,
                }),
                "session-data describe",
            ),
            METHOD_DATA_GET_STATE => self.data_get_state(&request),
            METHOD_DATA_GET_STATES => self.data_get_states(&request),
            METHOD_DATA_CHECKPOINT => {
                let id = require_id(&request, "id")?;
                let Some(view) = self.live_data_view(&id) else {
                    return Err(format!("session \"{id}\" is not live in this store"));
                };
                let rows = self.provider.checkpoint_rows(&view);
                reply_bytes(
                    &serde_json::json!({ "rows": rows }),
                    "session-data checkpoint",
                )
            }
            METHOD_DATA_HYDRATE => self.data_hydrate(&request),
            METHOD_DATA_DECODE_CHECKPOINT => self.data_decode_checkpoint(&request),
            METHOD_DATA_RESTORE_CHECKPOINT => {
                let id = require_id(&request, "id")?;
                let rows: SessionStoredStateRows = request
                    .get("rows")
                    .cloned()
                    .map(serde_json::from_value)
                    .transpose()
                    .map_err(|error| format!("restore-checkpoint rows decode: {error}"))?
                    .unwrap_or_default();
                let Some(view) = self.live_data_view(&id) else {
                    return Err(format!("session \"{id}\" is not live in this store"));
                };
                self.provider.core().restore_from_checkpoint(&view, &rows);
                reply_bytes(&serde_json::json!({}), "session-data restore-checkpoint")
            }
            METHOD_DATA_UPDATE_STATE => self.data_update_state(&request),
            METHOD_DATA_INVALIDATE => {
                let id = require_id(&request, "id")?;
                // A live session keeps its State Map binding: invalidate is
                // the deleted-session cleanup, never a live disconnect.
                if self.store.get(&id).is_some() {
                    return reply_bytes(
                        &serde_json::json!({ "invalidated": false }),
                        "session-data invalidate",
                    );
                }
                let invalidated = lock(&self.data_ids).remove(&id).is_some_and(|data_id| {
                    self.provider.drop_data(data_id);
                    true
                });
                reply_bytes(
                    &serde_json::json!({ "invalidated": invalidated }),
                    "session-data invalidate",
                )
            }
            METHOD_DATA_EXPIRE => {
                self.provider.expire();
                reply_bytes(&serde_json::json!({}), "session-data expire")
            }
            other => Err(format!("unknown session-data method {other}")),
        }
    }
    fn data_get_state(&self, request: &serde_json::Value) -> Result<Vec<u8>, String> {
        let id = require_id(request, "id")?;
        let key = require_str(request, "key")?;
        let Some(view) = self.live_data_view(&id) else {
            return reply_bytes(&serde_json::json!({}), "session-data get-state");
        };
        let Some(entry) = self.provider.core().get_state(&view, &key) else {
            return reply_bytes(&serde_json::json!({}), "session-data get-state");
        };
        if let Some(error) = &entry.error {
            (self.provider.warn())(format!(
                "session \"{id}\" state \"{key}\" stopped at seq {}: {error}",
                entry.meta.seq
            ));
        }
        let mut reply = serde_json::json!({
            "state": entry.value,
            "meta": entry.meta,
        });
        if let Some(error) = entry.error {
            reply["error"] = serde_json::Value::String(error);
        }
        reply_bytes(&reply, "session-data get-state")
    }

    fn data_get_states(&self, request: &serde_json::Value) -> Result<Vec<u8>, String> {
        let id = require_id(request, "id")?;
        let keys = optional_string_list(request, "keys")?;
        let Some(view) = self.live_data_view(&id) else {
            return reply_bytes(
                &serde_json::json!({ "asOfSeq": -1, "states": {}, "meta": {} }),
                "session-data get-states",
            );
        };
        let snapshot = self.provider.core().get_states(&view, keys.as_deref());
        if let Some(error) = &snapshot.error {
            (self.provider.warn())(format!(
                "session \"{id}\" state stopped at seq {}: {error}",
                snapshot.as_of_seq
            ));
        }
        reply_bytes(&snapshot_reply(&snapshot), "session-data get-states")
    }

    fn data_hydrate(&self, request: &serde_json::Value) -> Result<Vec<u8>, String> {
        let rows: SessionStoredStateRows = request
            .get("rows")
            .cloned()
            .map(serde_json::from_value)
            .transpose()
            .map_err(|error| format!("hydrate rows decode: {error}"))?
            .unwrap_or_default();
        let header = request
            .get("header")
            .cloned()
            .ok_or_else(|| "hydrate requires a header".to_owned())?;
        let header: fr_wire::event::SessionHeader = serde_json::from_value(header)
            .map_err(|error| format!("hydrate header decode: {error}"))?;
        let inherited = optional_u64(request, "inheritedEventCount")?.unwrap_or(0);
        let events = request
            .get("events")
            .cloned()
            .map(serde_json::from_value)
            .transpose()
            .map_err(|error| format!("hydrate events decode: {error}"))?
            .unwrap_or_default();
        let rows = self
            .provider
            .hydrate(&rows, header, inherited, events)
            .map_err(|error| error.to_string())?;
        let as_of_seq = rows.values().map(|row| row.seq).min().unwrap_or(-1);
        reply_bytes(
            &serde_json::json!({ "rows": rows, "asOfSeq": as_of_seq }),
            "session-data hydrate",
        )
    }

    fn data_decode_checkpoint(&self, request: &serde_json::Value) -> Result<Vec<u8>, String> {
        let rows: SessionStoredStateRows = request
            .get("rows")
            .cloned()
            .map(serde_json::from_value)
            .transpose()
            .map_err(|error| format!("decode-checkpoint rows decode: {error}"))?
            .unwrap_or_default();
        let keys = optional_string_list(request, "keys")?;
        let snapshot = self
            .provider
            .core()
            .decode_checkpoint(&rows, keys.as_deref());
        reply_bytes(
            &serde_json::json!({ "snapshot": snapshot }),
            "session-data decode-checkpoint",
        )
    }

    fn data_update_state(&self, request: &serde_json::Value) -> Result<Vec<u8>, String> {
        let id = require_id(request, "id")?;
        let key = require_str(request, "key")?;
        let state = request
            .get("state")
            .cloned()
            .ok_or_else(|| "update-state requires a state".to_owned())?;
        let seq = request
            .get("seq")
            .and_then(serde_json::Value::as_i64)
            .unwrap_or(-1);
        let state_version = request
            .get("stateVersion")
            .and_then(serde_json::Value::as_u64)
            .ok_or_else(|| "update-state requires a stateVersion".to_owned())?;
        let Some(view) = self.live_data_view(&id) else {
            return reply_bytes(&serde_json::json!({}), "session-data update-state");
        };
        self.provider
            .push_state(&view, &key, state, seq, state_version)
            .map_err(|error| error.to_string())?;
        reply_bytes(&serde_json::json!({}), "session-data update-state")
    }
}

fn snapshot_reply(snapshot: &fr_session_data::SessionStateSnapshot) -> serde_json::Value {
    let mut reply = serde_json::json!({
        "asOfSeq": snapshot.as_of_seq,
        "states": snapshot.states,
        "meta": snapshot.meta,
    });
    if let Some(error) = &snapshot.error {
        reply["error"] = serde_json::Value::String(error.clone());
    }
    reply
}

fn optional_string_list(
    request: &serde_json::Value,
    key: &str,
) -> Result<Option<Vec<String>>, String> {
    match request.get(key) {
        None | Some(serde_json::Value::Null) => Ok(None),
        Some(value) => {
            let Some(items) = value.as_array() else {
                return Err(format!(
                    "session-data payload field {key} must be an array of strings"
                ));
            };
            items
                .iter()
                .map(|item| {
                    item.as_str().map(str::to_owned).ok_or_else(|| {
                        format!("session-data payload field {key} must be an array of strings")
                    })
                })
                .collect::<Result<Vec<_>, _>>()
                .map(Some)
        }
    }
}
