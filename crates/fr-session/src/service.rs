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

use std::collections::{HashMap, HashSet, VecDeque};
use std::path::Path;
use std::sync::{Arc, Mutex};

use fr_wire::event::{SessionEvent, SessionEventData, SessionHeader, SurfaceOp, event_type};
use fr_wire::ids::SessionId;

use crate::persist::tracker::lock;
use crate::persist::{JsonlBackend, JsonlSessionHandle, PersistError, SessionAccess};
use crate::session::{SeedMode, SurfaceIntent};
use crate::store::{DetachHandle, ListenerError, SessionMeta, SessionStore};
use crate::vocabulary::EventVocabulary;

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

/// Which store edge one mirror record carries.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum MirrorKind {
    Created,
    Event,
    Flush,
    Disposed,
}

impl MirrorKind {
    const fn as_str(self) -> &'static str {
        match self {
            Self::Created => "created",
            Self::Event => "event",
            Self::Flush => "flush",
            Self::Disposed => "disposed",
        }
    }
}

/// One outbound mirror record: a store edge, its per-session delivery
/// cursor, and the JSON payload the host pump re-emits.
#[derive(Debug, Clone)]
struct MirrorRecord {
    session: SessionId,
    kind: MirrorKind,
    cursor: u64,
    payload: serde_json::Value,
}

/// The outbound mirror log: per-session delivery cursors plus the global
/// record order. Unbounded by contract — the pump drains promptly, and a
/// backpressured advisory lane must not lose edges (the dsh live-write
/// buffer makes the same trade for persistence).
#[derive(Debug, Default)]
struct OutboundLog {
    cursors: HashMap<SessionId, u64>,
    records: VecDeque<MirrorRecord>,
}

impl OutboundLog {
    fn push(&mut self, session: SessionId, kind: MirrorKind, payload: serde_json::Value) {
        let cursor = self.cursors.entry(session.clone()).or_insert(0);
        *cursor += 1;
        self.records.push_back(MirrorRecord {
            session,
            kind,
            cursor: *cursor,
            payload,
        });
    }

    /// Drops every record at or below the caller's per-session floor and
    /// returns the rest with the next cursors (the highest cursor seen per
    /// session, delivered or dropped).
    fn drain(
        &mut self,
        floors: &HashMap<String, u64>,
    ) -> (
        Vec<MirrorRecord>,
        serde_json::Map<String, serde_json::Value>,
    ) {
        let mut delivered = Vec::new();
        let mut next = serde_json::Map::new();
        while let Some(record) = self.records.pop_front() {
            let floor = floors.get(record.session.as_str()).copied().unwrap_or(0);
            if record.cursor <= floor {
                next.insert(
                    record.session.as_str().to_owned(),
                    serde_json::Value::from(record.cursor),
                );
                continue;
            }
            // Per-session cursors ascend in push order, so the last record
            // seen wins the reply cursor.
            next.insert(
                record.session.as_str().to_owned(),
                serde_json::Value::from(record.cursor),
            );
            delivered.push(record);
        }
        (delivered, next)
    }
}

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
            let payload = serde_json::to_value(event)
                .map_err(|error| format!("session mirror encode failed: {error}"))?;
            lock(&outbound_event).push(
                id.clone(),
                MirrorKind::Event,
                serde_json::json!({ "sessionId": id.as_str(), "event": payload }),
            );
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
            lock(&outbound_flush).push(
                id.clone(),
                MirrorKind::Flush,
                serde_json::json!({ "sessionId": id.as_str() }),
            );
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
            lock(&outbound_disposed).push(
                id.clone(),
                MirrorKind::Disposed,
                serde_json::json!({ "sessionId": id.as_str() }),
            );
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
            lock(&outbound_created).push(
                id.clone(),
                MirrorKind::Created,
                serde_json::json!({ "sessionId": id.as_str() }),
            );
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
    fn roll_back_creation(&mut self, _id: &SessionId, mut detach: crate::store::DetachHandle) {
        self.store.detach(&mut detach);
    }

    fn sync_unstored_suffix(&self, id: &SessionId) -> Result<(), String> {
        let suffix = self
            .store
            .get(id)
            .map(|session| session.events().to_vec())
            .unwrap_or_default();
        if suffix.is_empty() {
            return Ok(());
        }
        self.backend
            .append_suffix(id, &suffix)
            .map_err(|error| error.to_string())
    }
}

/// The methods' shared request decode helpers. Unknown payload keys are
/// ignored (the fabric envelope is fr-authored; extension stays additive).
fn require_str(request: &serde_json::Value, key: &str) -> Result<String, String> {
    request
        .get(key)
        .and_then(serde_json::Value::as_str)
        .map(str::to_owned)
        .ok_or_else(|| format!("session service payload requires string {key}"))
}

fn require_id(request: &serde_json::Value, key: &str) -> Result<SessionId, String> {
    require_str(request, key).map(SessionId::new)
}

fn optional_id(request: &serde_json::Value, key: &str) -> Result<Option<SessionId>, String> {
    match request.get(key) {
        None | Some(serde_json::Value::Null) => Ok(None),
        Some(value) => value
            .as_str()
            .map(|raw| Some(SessionId::new(raw)))
            .ok_or_else(|| format!("session service payload field {key} must be a string")),
    }
}

fn optional_u64(request: &serde_json::Value, key: &str) -> Result<Option<u64>, String> {
    match request.get(key) {
        None | Some(serde_json::Value::Null) => Ok(None),
        Some(value) => value.as_u64().map(Some).ok_or_else(|| {
            format!("session service payload field {key} must be a non-negative safe integer")
        }),
    }
}

fn optional_str(request: &serde_json::Value, key: &str) -> Result<Option<String>, String> {
    match request.get(key) {
        None | Some(serde_json::Value::Null) => Ok(None),
        Some(value) => value
            .as_str()
            .map(|text| Some(text.to_owned()))
            .ok_or_else(|| format!("session service payload field {key} must be a string")),
    }
}

fn optional_bool(request: &serde_json::Value, key: &str) -> Result<Option<bool>, String> {
    match request.get(key) {
        None | Some(serde_json::Value::Null) => Ok(None),
        Some(value) => value
            .as_bool()
            .map(Some)
            .ok_or_else(|| format!("session service payload field {key} must be a boolean")),
    }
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
                    "session service payload field {key} must be an array of strings"
                ));
            };
            items
                .iter()
                .map(|item| {
                    item.as_str().map(str::to_owned).ok_or_else(|| {
                        format!("session service payload field {key} must be an array of strings")
                    })
                })
                .collect::<Result<Vec<_>, _>>()
                .map(Some)
        }
    }
}

fn optional_data_fields(
    request: &serde_json::Value,
    key: &str,
) -> Result<Option<std::collections::BTreeMap<String, Vec<String>>>, String> {
    match request.get(key) {
        None | Some(serde_json::Value::Null) => Ok(None),
        Some(value) => serde_json::from_value(value.clone()).map(Some).map_err(|error| {
            format!(
                "session service payload field {key} must map event types to arrays of strings: {error}"
            )
        }),
    }
}

/// One metadata observer's projected event: the identity fields plus the
/// requested `data` keys (empty allowlist keeps `{}` and never touches the
/// event body). Used by `SESSION_READ`'s optional `dataFields` projection.
fn projected_read_event(
    event: &SessionEvent,
    fields: &std::collections::BTreeMap<String, Vec<String>>,
) -> serde_json::Value {
    let kind = event.event_type();
    let Some(allowed) = fields.get(kind) else {
        return serde_json::to_value(event).unwrap_or(serde_json::Value::Null);
    };
    let mut projected = serde_json::Map::new();
    projected.insert(
        "type".to_owned(),
        serde_json::Value::String(kind.to_owned()),
    );
    projected.insert("seq".to_owned(), serde_json::Value::from(event.seq.get()));
    projected.insert("time".to_owned(), serde_json::Value::from(event.time));
    let data = if allowed.is_empty() {
        serde_json::Map::new()
    } else {
        serde_json::to_value(event)
            .ok()
            .and_then(|value| {
                value
                    .get("data")
                    .and_then(serde_json::Value::as_object)
                    .cloned()
            })
            .map(|data| {
                data.into_iter()
                    .filter(|(field, _)| allowed.iter().any(|allowed| allowed == field))
                    .collect()
            })
            .unwrap_or_default()
    };
    projected.insert("data".to_owned(), serde_json::Value::Object(data));
    serde_json::Value::Object(projected)
}

/// Decodes the shared `meta` object; absent fields keep their defaults, and
/// wrong-typed fields are refused (the same fail-closed decode the numeric
/// and origin fields already apply).
fn decode_meta(request: &serde_json::Value) -> Result<SessionMeta, String> {
    let Some(meta) = request.get("meta") else {
        return Ok(SessionMeta::default());
    };
    let origin = match meta.get("origin") {
        None | Some(serde_json::Value::Null) => None,
        Some(value) => Some(
            serde_json::from_value::<fr_wire::event::Origin>(value.clone())
                .map_err(|error| format!("meta.origin must be a wire origin: {error}"))?,
        ),
    };
    Ok(SessionMeta {
        created_at: match meta.get("createdAt") {
            None | Some(serde_json::Value::Null) => None,
            Some(value) => Some(
                value
                    .as_i64()
                    .ok_or_else(|| "meta.createdAt must be an integer".to_owned())?,
            ),
        },
        cwd: optional_str(meta, "cwd")?,
        parent_session: optional_id(meta, "parentSession")?,
        is_seeded: optional_bool(meta, "isSeeded")?.unwrap_or(false),
        origin,
        delegation_depth: optional_u64(meta, "delegationDepth")?,
        agent_preset: optional_str(meta, "agentPreset")?,
    })
}

fn decode_seed(request: &serde_json::Value) -> Result<Vec<SessionEvent>, String> {
    match request.get("seed") {
        None | Some(serde_json::Value::Null) => Ok(Vec::new()),
        Some(value) => serde_json::from_value::<Vec<SessionEvent>>(value.clone())
            .map_err(|error| format!("seed events must be wire event envelopes: {error}")),
    }
}

/// Decodes one `session.append` request's raw fields: the dsh
/// `append(type, data, opts?)` contract over the wire. Routing between the
/// plugin-record path and the typed path stays with the caller.
fn decode_append(request: &serde_json::Value) -> Result<AppendParts, String> {
    let type_name = require_str(request, "type")?;
    let data_value = request
        .get("data")
        .cloned()
        .ok_or_else(|| "session service payload requires data".to_owned())?;
    let surface_op = match request.get("surfaceOp") {
        None | Some(serde_json::Value::Null) => None,
        Some(value) => Some(
            serde_json::from_value::<SurfaceOp>(value.clone())
                .map_err(|error| format!("surfaceOp must be a wire surface op: {error}"))?,
        ),
    };
    let source_event_seqs = match request.get("sourceEventSeqs") {
        None | Some(serde_json::Value::Null) => None,
        Some(value) => Some(
            serde_json::from_value::<Vec<fr_wire::ids::SessionSeq>>(value.clone()).map_err(
                |error| {
                    let detail = error.to_string();
                    if detail.contains("safe integer") {
                        // A member outside the dsh safe-integer domain: a
                        // range violation, not a shape violation. The
                        // exact value travels inside the SessionSeq
                        // refusal text.
                        format!("sourceEventSeqs {detail}")
                    } else {
                        format!("sourceEventSeqs must be a seq array: {error}")
                    }
                },
            )?,
        ),
    };
    Ok((type_name, data_value, surface_op, source_event_seqs))
}

/// One decoded `session.append` request: type key, raw data object, and
/// the optional surface metadata.
type AppendParts = (
    String,
    serde_json::Value,
    Option<SurfaceOp>,
    Option<Vec<fr_wire::ids::SessionSeq>>,
);

fn persistence_text(error: &PersistError) -> ListenerError {
    error.to_string()
}

/// Encodes one reply value into wire bytes (the fallback for arms whose
/// payload is small or already a `Value`; the hot read arms serialize their
/// borrowed typed data directly and never build a tree).
fn reply_bytes(value: &serde_json::Value, context: &str) -> Result<Vec<u8>, String> {
    serde_json::to_vec(value).map_err(|error| format!("{context} reply encode failed: {error}"))
}

/// Encodes a typed reply directly (no intermediate `Value` tree, the same
/// single-pass discipline `service_read` applies to its borrowed slice).
fn encode_reply<T: serde::Serialize>(value: &T, context: &str) -> Result<Vec<u8>, String> {
    serde_json::to_vec(value).map_err(|error| format!("{context} reply encode failed: {error}"))
}

fn service_create(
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

fn service_append(
    service: &mut SessionService,
    request: &serde_json::Value,
) -> Result<Vec<u8>, String> {
    let id = require_id(request, "id")?;
    if request.get("type").and_then(serde_json::Value::as_str) == Some("agent/inbox/spliced")
        && request
            .get("itemId")
            .and_then(serde_json::Value::as_str)
            .is_some()
    {
        return service_inbox_steer(service, request);
    }
    let (type_name, data_value, surface_op, source_event_seqs) = decode_append(request)?;
    let time = (service.clock)();
    if crate::admission::is_plugin_record_type(&type_name) {
        // dsh appendPluginRecord carries no surface parameter; a surface
        // field on the wire has no dsh shape and refuses.
        if surface_op.is_some() || source_event_seqs.is_some() {
            return Err(format!(
                "plugin record \"{type_name}\" cannot carry surface metadata"
            ));
        }
        let serde_json::Value::Object(object) = data_value else {
            return Err("plugin record data must be a JSON object".to_owned());
        };
        service
            .store
            .append_record(&id, time, &type_name, serde_json::Value::Object(object))
            .map_err(|error| error.to_string())?;
    } else {
        let data = SessionEventData::from_parts(&type_name, data_value)?;
        // `sourceEventSeqs` without `surfaceOp` has no dsh runtime shape
        // (the TS overload pair cannot express it) and refuses.
        let intent = match (surface_op, source_event_seqs) {
            (Some(surface_op), source_event_seqs) => Some(SurfaceIntent {
                surface_op,
                source_event_seqs,
            }),
            (None, None) => None,
            (None, Some(_)) => {
                return Err(format!(
                    "session event \"{type_name}\" cannot carry sourceEventSeqs without a surfaceOp"
                ));
            }
        };
        if let Some(intent) = intent {
            service
                .store
                .append_surface(&id, time, data, intent)
                .map_err(|error| error.to_string())?;
        } else {
            service
                .store
                .append_log_only(&id, time, data)
                .map_err(|error| error.to_string())?;
        }
    }
    let committed = service
        .store
        .get(&id)
        .and_then(|session| session.events().last())
        .ok_or_else(|| format!("session \"{id}\" is not live in this store"))?;
    // One-pass: the reply envelope wraps the borrowed event, serialized once.
    reply_bytes(&serde_json::json!({ "event": committed }), "session append")
}

fn service_inbox_steer(
    service: &mut SessionService,
    request: &serde_json::Value,
) -> Result<Vec<u8>, String> {
    let id = require_id(request, "id")?;
    let item_id = require_str(request, "itemId")?;
    let message: fr_wire::message::Message = serde_json::from_value(
        request
            .get("message")
            .cloned()
            .ok_or_else(|| "inbox steer requires a message".to_owned())?,
    )
    .map_err(|error| format!("inbox steer message decode: {error}"))?;
    let time = (service.clock)();
    let mut state = fr_wire::inbox::InboxState::default();
    let Some(session) = service.store.get(&id) else {
        return Err(format!("session \"{id}\" not live"));
    };
    for event in session.events() {
        let SessionEventData::Unknown(unknown) = &event.data else {
            continue;
        };
        if unknown.type_name != "agent/inbox/spliced" {
            continue;
        }
        let splice: fr_wire::inbox::InboxSplice =
            serde_json::from_value(serde_json::Value::Object(unknown.data.clone()))
                .map_err(|error| format!("inbox steer splice decode: {error}"))?;
        state = fr_wire::inbox::fold_inbox(&state, event.seq.get(), &splice)
            .map_err(|error| error.to_string())?;
    }
    let index = state
        .next_turn
        .iter()
        .position(|row| fr_wire::inbox::message_id(row).is_some_and(|id| id.as_str() == item_id))
        .ok_or_else(|| format!("inbox occurrence \"{item_id}\" not found"))?;
    if state.next_turn[index] != message {
        return Err("inbox steer message differs from the pending occurrence".to_owned());
    }
    let remove = fr_wire::inbox::InboxSplice {
        target: fr_wire::inbox::InboxTarget::NextTurn,
        start: u64::try_from(index).map_err(|error| error.to_string())?,
        removed_count: Some(1),
        inserted: Vec::new(),
        outcome: None,
    };
    state = fr_wire::inbox::fold_inbox(&state, 0, &remove).map_err(|error| error.to_string())?;
    let insert = fr_wire::inbox::InboxSplice {
        target: fr_wire::inbox::InboxTarget::NextStep,
        start: u64::try_from(state.next_step.len()).map_err(|error| error.to_string())?,
        removed_count: None,
        inserted: vec![message],
        outcome: None,
    };
    fr_wire::inbox::fold_inbox(&state, 0, &insert).map_err(|error| error.to_string())?;
    let rows = vec![remove, insert]
        .into_iter()
        .map(|row| {
            let data = serde_json::to_value(row).map_err(|error| error.to_string())?;
            SessionEventData::from_parts("agent/inbox/spliced", data)
        })
        .collect::<Result<Vec<_>, _>>()?;
    let committed = service
        .store
        .append_log_only_batch(&id, time, rows)
        .map_err(|error| error.to_string())?;
    reply_bytes(&serde_json::json!({ "events": committed }), "inbox steer")
}
fn service_flush(
    service: &mut SessionService,
    request: &serde_json::Value,
) -> Result<Vec<u8>, String> {
    let id = require_id(request, "id")?;
    let participated = service
        .store
        .flush(&id)
        .map_err(|error| error.to_string())?;
    reply_bytes(
        &serde_json::json!({ "participated": participated }),
        "session flush",
    )
}

fn service_fork(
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
fn service_fork_seed(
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
fn current_source_preset(header: &SessionHeader, events: &[SessionEvent]) -> Option<String> {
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
fn read_fork_source(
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
fn latest_completed_prefix_boundary(events: &[SessionEvent]) -> Option<u64> {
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

fn service_resume(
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

fn service_restore(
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

fn service_dispose(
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

fn service_drain(service: &SessionService, request: &serde_json::Value) -> Result<Vec<u8>, String> {
    let floors: HashMap<String, u64> = match request.get("cursors") {
        None | Some(serde_json::Value::Null) => HashMap::new(),
        Some(value) => {
            let Some(object) = value.as_object() else {
                return Err("cursors must be an object of session id to cursor".to_owned());
            };
            let mut floors = HashMap::with_capacity(object.len());
            for (session, cursor) in object {
                let cursor = cursor.as_u64().ok_or_else(|| {
                    format!(
                        "drain cursor for session \"{session}\" must be a non-negative safe integer"
                    )
                })?;
                floors.insert(session.clone(), cursor);
            }
            floors
        }
    };
    let (records, next) = lock(&service.outbound).drain(&floors);
    let records: Vec<serde_json::Value> = records
        .into_iter()
        .map(|record| {
            serde_json::json!({
                "sessionId": record.session.as_str(),
                "kind": record.kind.as_str(),
                "cursor": record.cursor,
                "payload": record.payload,
            })
        })
        .collect();
    reply_bytes(
        &serde_json::json!({ "records": records, "cursors": next }),
        "session drain",
    )
}

fn service_read(service: &SessionService, request: &serde_json::Value) -> Result<Vec<u8>, String> {
    let id = require_id(request, "id")?;
    let session = service
        .store
        .get(&id)
        .ok_or_else(|| format!("session \"{id}\" is not live in this store"))?;
    let events = session.events();
    let total = events.len();
    let total_u64 = u64::try_from(total).unwrap_or(u64::MAX);
    let from = optional_u64(request, "from")?.unwrap_or(0);
    let to = optional_u64(request, "to")?.unwrap_or(total_u64);
    if from > to || to > total_u64 {
        return Err(format!(
            "session read range {from}..{to} is outside the log (0..{total_u64})"
        ));
    }
    let from_index = usize::try_from(from).unwrap_or(usize::MAX);
    let to_index = usize::try_from(to).unwrap_or(usize::MAX);
    // Optional projections of the same read face:
    // - `includeEvents`/`includeSurface` let metadata consumers (header,
    //   liveness, seeding) skip serializing an unrelated transcript.
    // - `types` narrows the event slice to the named durable event types
    //   (the sandbox/approval facts only need their own small bookkeeping
    //   rows, never the assistant/tool bodies).
    let include_events = optional_bool(request, "includeEvents")?.unwrap_or(true);
    let include_surface = optional_bool(request, "includeSurface")?.unwrap_or(true);
    let types = optional_string_list(request, "types")?;
    let data_fields = optional_data_fields(request, "dataFields")?;
    let slice = &events[from_index..to_index];
    let selected: Option<Vec<&SessionEvent>> =
        (types.is_some() || data_fields.is_some()).then(|| {
            slice
                .iter()
                .filter(|event| {
                    types
                        .as_ref()
                        .is_none_or(|allowed| allowed.iter().any(|kind| kind == event.event_type()))
                })
                .collect()
        });
    let empty_events: &[SessionEvent] = &[];
    let empty_surface: &[fr_wire::ids::SessionSeq] = &[];
    let events_field = if !include_events {
        ReadEvents::Slice(empty_events)
    } else if let Some(fields) = &data_fields {
        ReadEvents::Values(
            selected
                .as_deref()
                .unwrap_or_default()
                .iter()
                .map(|event| projected_read_event(event, fields))
                .collect(),
        )
    } else if types.is_some() {
        ReadEvents::Filtered(selected.unwrap_or_default())
    } else {
        ReadEvents::Slice(slice)
    };
    // Serialize the borrowed typed slice in one pass: no intermediate
    // `Value` tree, no second traversal (bug.md R3). The reply shape is
    // byte-equivalent to the previous `json!` envelope.
    let reply = SessionReadReply {
        events: events_field,
        total: total_u64,
        header: session.header(),
        inherited_event_count: session.inherited_event_count(),
        surface: if include_surface {
            session.surface_nodes()
        } else {
            empty_surface
        },
    };
    serde_json::to_vec(&reply).map_err(|error| format!("session read reply encode failed: {error}"))
}

/// The wire reply of one live log slice (the dsh `Session.seq`/`eventAt`
/// read face; borrowed so the service serializes once with no tree).
#[derive(serde::Serialize)]
#[serde(rename_all = "camelCase")]
struct SessionReadReply<'a> {
    events: ReadEvents<'a>,
    total: u64,
    header: &'a SessionHeader,
    inherited_event_count: u64,
    surface: &'a [fr_wire::ids::SessionSeq],
}

/// The serialized event list: a direct borrowed slice for an unfiltered
/// read, or a borrowed reference list after the type filter.
#[derive(serde::Serialize)]
#[serde(untagged)]
enum ReadEvents<'a> {
    Slice(&'a [SessionEvent]),
    Filtered(Vec<&'a SessionEvent>),
    Values(Vec<serde_json::Value>),
}

/// The `request-header` reply body.
#[derive(serde::Serialize)]
struct RequestHeaderReply {
    header: Option<fr_wire::event::EpochHeader>,
}

/// The `tool-history` reply body.
#[derive(serde::Serialize)]
struct ToolHistoryReply {
    history: fr_wire::call_config::ToolHistory,
}

/// The `derive-messages` reply body.
#[derive(serde::Serialize)]
struct DeriveMessagesReply<'a> {
    messages: Vec<&'a fr_wire::message::Message>,
}

/// The `request-context` reply body.
#[derive(serde::Serialize)]
struct RequestContextReply<'a> {
    context: Option<&'a fr_wire::event::RequestContextData>,
}

/// The `system-nodes` reply body.
#[derive(serde::Serialize)]
struct SystemNodesReply<'a> {
    events: Vec<&'a SessionEvent>,
}

/// Serves one live session's latest request-header snapshot (the dsh
/// `session.requestHeader()`; the fold is incremental on the session).
fn service_request_header(
    service: &mut SessionService,
    request: &serde_json::Value,
) -> Result<Vec<u8>, String> {
    let id = require_id(request, "id")?;
    let session = service
        .store
        .get_mut(&id)
        .ok_or_else(|| format!("session \"{id}\" is not live in this store"))?;
    let header = session.request_header();
    encode_reply(&RequestHeaderReply { header }, "request-header")
}

/// Serves one live session's folded tool declaration history (the dsh
/// `session.toolHistory()` in-process read): the projection folds
/// incrementally as events commit, so this read is a snapshot clone
/// (the driver asks once per request assembly).
fn service_tool_history(
    service: &SessionService,
    request: &serde_json::Value,
) -> Result<Vec<u8>, String> {
    let id = require_id(request, "id")?;
    let session = service
        .store
        .get(&id)
        .ok_or_else(|| format!("session \"{id}\" is not live in this store"))?;
    let history = session.tool_history();
    encode_reply(&ToolHistoryReply { history }, "tool-history")
}

/// Serves one live session's surface content generation (the dsh
/// `session.surfaceGeneration` read).
fn service_surface_generation(
    service: &SessionService,
    request: &serde_json::Value,
) -> Result<Vec<u8>, String> {
    let id = require_id(request, "id")?;
    let session = service
        .store
        .get(&id)
        .ok_or_else(|| format!("session \"{id}\" is not live in this store"))?;
    reply_bytes(
        &serde_json::json!({ "generation": session.content_generation() }),
        "surface-generation",
    )
}

/// Serves one live session's derived message projection (the dsh
/// `session.deriveMessages()` read; the cached fold lives on the
/// session).
fn service_derive_messages(
    service: &mut SessionService,
    request: &serde_json::Value,
) -> Result<Vec<u8>, String> {
    let id = require_id(request, "id")?;
    let session = service
        .store
        .get_mut(&id)
        .ok_or_else(|| format!("session \"{id}\" is not live in this store"))?;
    // The derived projection borrows from the session; serialize the message
    // list in one pass (the `messages` array wraps borrowed typed values).
    let messages = session.derive_messages();
    encode_reply(&DeriveMessagesReply { messages }, "derive-messages")
}

/// Serves one live session's last `request/context` event, folded
/// incrementally on the session (fr-own arm; the driver compares it per
/// request assembly — bug.md R1).
fn service_request_context(
    service: &mut SessionService,
    request: &serde_json::Value,
) -> Result<Vec<u8>, String> {
    let id = require_id(request, "id")?;
    let session = service
        .store
        .get_mut(&id)
        .ok_or_else(|| format!("session \"{id}\" is not live in this store"))?;
    let context = session.request_context();
    encode_reply(&RequestContextReply { context }, "request-context")
}

/// Serves one live session's surviving `system/message` surface nodes in
/// surface order (fr-own arm; the system-prompt projection folds these —
/// bug.md R1). Only the system nodes cross the wire, never the
/// user/assistant/tool-result transcript, so the per-step read stays small
/// regardless of conversation size.
fn service_system_nodes(
    service: &SessionService,
    request: &serde_json::Value,
) -> Result<Vec<u8>, String> {
    let id = require_id(request, "id")?;
    let session = service
        .store
        .get(&id)
        .ok_or_else(|| format!("session \"{id}\" is not live in this store"))?;
    let events: Vec<&SessionEvent> = session
        .surface_events()
        .into_iter()
        .map(|(_seq, event)| event)
        .filter(|event| matches!(event.data, SessionEventData::SystemMessage(_)))
        .collect();
    encode_reply(&SystemNodesReply { events }, "system-nodes")
}

/// Serves the stored-session listing (the session-query corpus's
/// persisted face): header rows in backend listing order, `formatStatus`
/// omitted (the v4-only artifact has no migration state).
///
/// # Errors
///
/// Returns the listing failure text the host surfaces as `STATUS_FAILED`.
fn service_persisted_list(service: &SessionService) -> Result<Vec<u8>, String> {
    let snapshots = service
        .backend
        .list()
        .map_err(|error| format!("session persistence listing failed: {error}"))?;
    let rows: Vec<serde_json::Value> = snapshots
        .iter()
        .map(|snapshot| {
            serde_json::json!({
                "header": snapshot.header,
            })
        })
        .collect();
    reply_bytes(&serde_json::json!({ "sessions": rows }), "persisted-list")
}

/// Serves one stored session's balanced cold read (the dsh
/// `readColdSessionLog` wire form): the stored events plus the
/// interrupted-turn closers, nothing written back. Absence answers the
/// omitted-log reply; corruption fails with the
/// `SessionPersistenceCorruptionError` text prefix (the dsh error-name
/// check's wire form — the session-query corpus classifies on it).
///
/// # Errors
///
/// Returns the persistence refusal or the encode failure text.
fn service_persisted_cold_read(
    service: &SessionService,
    request: &serde_json::Value,
) -> Result<Vec<u8>, String> {
    let id = require_id(request, "id")?;
    let loaded = service
        .backend
        .cold_read_with_revision(&id)
        .map_err(persisted_cold_read_text)?;
    let Some((loaded, revision)) = loaded else {
        return reply_bytes(&serde_json::json!({}), "cold-read absence");
    };
    // Synthesize the interrupted-turn closers first; the common settled log
    // has none. A probe or a tail page that does not intersect the stored
    // prefix avoids copying the full log (bug.md R2: no per-call full-log
    // copy): only a page spanning the stored/closer boundary materializes
    // the requested slice.
    let closers = crate::repair::open_turn_closers(
        &loaded.events,
        crate::repair::OpenTurnCloseCause::Interrupted,
    )
    .map_err(|error| format!("cold read closer synthesis failed: {error}"))?;
    let total = u64::try_from(
        loaded
            .events
            .len()
            .checked_add(closers.len())
            .ok_or_else(|| "cold read event count overflow".to_owned())?,
    )
    .map_err(|error| format!("cold read event count overflow: {error}"))?;
    let from = optional_u64(request, "from")?.unwrap_or(0);
    let to = optional_u64(request, "to")?.unwrap_or(total);
    if from > to || to > total {
        return Err(format!(
            "persisted cold read range {from}..{to} is outside the log (0..{total})"
        ));
    }
    let include_events = optional_bool(request, "includeEvents")?.unwrap_or(true);
    let paged = request.get("from").is_some()
        || request.get("to").is_some()
        || request.get("includeEvents").is_some();
    let from_index = usize::try_from(from).map_err(|error| error.to_string())?;
    let to_index = usize::try_from(to).map_err(|error| error.to_string())?;
    let stored_len = loaded.events.len();
    let mut balanced = Vec::new();
    let slice: &[SessionEvent] = if !include_events {
        &[]
    } else if closers.is_empty() {
        &loaded.events[from_index..to_index]
    } else if from_index >= stored_len {
        &closers[from_index - stored_len..to_index - stored_len]
    } else if to_index <= stored_len {
        &loaded.events[from_index..to_index]
    } else {
        balanced.extend_from_slice(&loaded.events[from_index..]);
        balanced.extend_from_slice(&closers[..to_index - stored_len]);
        &balanced
    };
    // Serialize the balanced log slice in one pass (borrowed typed events).
    // The legacy `{id}` request keeps its exact reply shape (no `total` or
    // revision).
    let reply = ColdReadReply {
        log: ColdReadLog {
            header: &loaded.meta,
            inherited_event_count: loaded.inherited_event_count,
            events: slice,
            total: paged.then_some(total),
            revision: paged.then_some(revision),
        },
    };
    serde_json::to_vec(&reply).map_err(|error| format!("cold read reply encode failed: {error}"))
}

/// The wire reply of one balanced cold log (dsh `readColdSessionLog`).
#[derive(serde::Serialize)]
struct ColdReadReply<'a> {
    log: ColdReadLog<'a>,
}

/// The `log` object of a cold-read reply.
#[derive(serde::Serialize)]
#[serde(rename_all = "camelCase")]
struct ColdReadLog<'a> {
    header: &'a SessionHeader,
    inherited_event_count: u64,
    events: &'a [SessionEvent],
    #[serde(skip_serializing_if = "Option::is_none")]
    total: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    revision: Option<String>,
}

/// Serves one stored session's latest `request/header` snapshot (the M3
/// ACP resume route preference): the cold log folds to its last header,
/// and an absent session answers the empty object (the cold-read
/// absence shape).
fn service_persisted_request_header(
    service: &SessionService,
    request: &serde_json::Value,
) -> Result<Vec<u8>, String> {
    let id = require_id(request, "id")?;
    let loaded = service
        .backend
        .cold_read(&id)
        .map_err(persisted_cold_read_text)?;
    let Some(loaded) = loaded else {
        return reply_bytes(&serde_json::json!({}), "persisted request-header absence");
    };
    let header = loaded.events.iter().rev().find_map(|event| {
        if let SessionEventData::RequestHeader(data) = &event.data {
            Some(&data.header)
        } else {
            None
        }
    });
    reply_bytes(
        &serde_json::json!({ "header": header }),
        "persisted request-header",
    )
}

/// Renders one cold-read failure the wire face carries (the
/// corruption-classified prefix; the dsh error-name check's wire form).
fn persisted_cold_read_text(error: PersistError) -> String {
    match error {
        PersistError::Corruption(message) => {
            format!("SessionPersistenceCorruptionError: {message}")
        }
        other => other.to_string(),
    }
}

/// Serves one stored session's log as canonical JSONL text (the dsh
/// `serializeSessionLog` / `readSessionLogText` pair): the physical header
/// line rebuilt by the writer's own rules plus one line per committed
/// event. An absent session answers the empty object.
///
/// # Errors
///
/// Returns the persistence refusal (with the corruption prefix) or the
/// export encode failure text.
fn service_persisted_export_text(
    service: &SessionService,
    request: &serde_json::Value,
) -> Result<Vec<u8>, String> {
    let id = require_id(request, "id")?;
    let loaded = service
        .backend
        .cold_read(&id)
        .map_err(persisted_cold_read_text)?;
    let Some(loaded) = loaded else {
        return reply_bytes(&serde_json::json!({}), "persisted export absence");
    };
    // The exported log carries the same interrupted-turn closers the cold
    // read synthesizes, so the text is a balanced log rather than one with
    // an open turn at the tail. The settled common case has none, so borrow
    // the shared events rather than cloning the full log (bug.md R2).
    let closers = crate::repair::open_turn_closers(
        &loaded.events,
        crate::repair::OpenTurnCloseCause::Interrupted,
    )
    .map_err(|error| format!("export closer synthesis failed: {error}"))?;
    let mut balanced;
    let events: &[SessionEvent] = if closers.is_empty() {
        &loaded.events
    } else {
        balanced = loaded.events.clone();
        balanced.extend(closers);
        &balanced
    };
    let text = crate::persist::export::serialize_session_log(
        &loaded.meta,
        loaded.inherited_event_count,
        events,
    )
    .map_err(|error| format!("export serialization failed: {error}"))?;
    reply_bytes(&serde_json::json!({ "text": text }), "persisted export")
}

/// Serves one cold append to a STORED session (the messageFeedback
/// cold-write arm; the dsh `persistence.open(id, 'write')` → read /
/// append / flush / close pair folded into one require).
///
/// The write goes through the backend's single-writer lease, so a live
/// session's own write claim refuses exactly as a concurrent
/// `open('write')` would — the cold arm can never interleave a live
/// driver's appends. The event is log-only (no surface metadata), its
/// sequence continues the stored log's logical length, and the type
/// must already sit in the read-path vocabulary (an undeclared type
/// fails the wire decode before any append happens).
///
/// # Errors
///
/// Returns the persistence refusal family (`NotFound` for an unknown
/// id, `AlreadyOwned` for a taken write claim) or the decode/encode
/// refusal texts.
fn service_persisted_cold_append(
    service: &SessionService,
    request: &serde_json::Value,
) -> Result<Vec<u8>, String> {
    let id = require_id(request, "id")?;
    let type_name = require_str(request, "type")?;
    let data_value = request
        .get("data")
        .cloned()
        .ok_or_else(|| "session service payload requires data".to_owned())?;
    // The wire decode (the append path's own `from_parts` shape): a known
    // type decodes typed, a declared plugin-owned type stays `Unknown`
    // verbatim, and any other name refuses here through the vocabulary's
    // own admission — an undeclared durable type must never enter a log
    // (the read gate would refuse it back), so the cold face checks the
    // candidate before a lease is taken.
    let data = SessionEventData::from_parts(&type_name, data_value)?;
    service.refuse_undeclared_type(&type_name)?;
    let handle = service
        .backend
        .open(&id, SessionAccess::Write)
        .map_err(persisted_cold_read_text)?;
    let outcome = (|| -> Result<u64, String> {
        // The stored logical length the write open primed: the append's
        // contiguous check pins the new event exactly here.
        let read = handle
            .read(0, fr_wire::ids::SAFE_INTEGER_MAX)
            .map_err(persisted_cold_read_text)?;
        let seq = u64::try_from(read.events.len()).map_err(|error| error.to_string())?;
        let event = SessionEvent {
            seq: fr_wire::ids::SessionSeq::new(seq).map_err(|error| error.to_string())?,
            time: (service.clock)(),
            data,
            ignorable: None,
            surface_op: None,
            source_event_seqs: None,
        };
        // The log-only gate (the store append path's own admission): a
        // surface-eligible type without a marker refuses here instead of
        // half-writing.
        if crate::surface::is_surface_eligible(&event) {
            return Err(format!(
                "session event \"{}\" is surface-eligible and requires a surfaceOp marker",
                event.event_type()
            ));
        }
        crate::admission::validate_event_data(&event).map_err(|error| error.to_string())?;
        handle
            .append(std::slice::from_ref(&event))
            .map_err(persisted_cold_read_text)?;
        handle.flush().map_err(persisted_cold_read_text)?;
        Ok(seq)
    })();
    // Close no matter the outcome: a failed append releases the claim so
    // a retry (or the live owner) can take it again.
    let close_failure = handle.close().err();
    let seq = outcome?;
    if let Some(error) = close_failure {
        return Err(persisted_cold_read_text(error));
    }
    reply_bytes(&serde_json::json!({ "seq": seq }), "cold append")
}

impl SessionService {
    /// Declares plugin-owned durable event types into the shared read-path
    /// vocabulary (the wire `declare-event-types` arm's landing; the read
    /// gate consumes the same handle).
    ///
    /// # Errors
    ///
    /// Returns the vocabulary refusal for a duplicate declaration.
    pub fn declare_types(&self, types: &[String]) -> Result<(), String> {
        self.backend
            .declare_types(types)
            .map_err(|error| error.to_string())
    }

    /// Whether the read-path vocabulary knows one event type: the cold
    /// append's admission check (an undeclared durable type must never
    /// enter a log, because the read gate would refuse it back).
    ///
    /// # Errors
    ///
    /// Returns the read gate's refusal wording for an unknown type.
    pub fn refuse_undeclared_type(&self, type_name: &str) -> Result<(), String> {
        if self.backend.knows_type(type_name) {
            return Ok(());
        }
        Err(format!(
            "format v4 contains unknown event type {}",
            serde_json::to_string(type_name).unwrap_or_default()
        ))
    }

    /// Idempotent activation-time declare (the wire `ensure` arm's
    /// landing): known types are skipped, the unknown subset lands with
    /// the strict declare's admission. The re-activation channel for
    /// activations that share one process-wide vocabulary.
    ///
    /// # Errors
    ///
    /// Returns the vocabulary refusal for an unknown-subset collision
    /// (unreachable through the `ensure` filtering).
    pub fn ensure_event_types(&self, types: &[String]) -> Result<(), String> {
        self.backend
            .ensure_event_types(types)
            .map_err(|error| error.to_string())
    }
}

/// Serves one dynamic-channel invocation against the assembled runtime: a
/// pure (JSON-in, JSON-out) function so the face stays testable.
///
/// # Errors
///
/// Returns the failure text the host surfaces as `STATUS_FAILED`: payload
/// decode refusals, the owning store/persistence check verbatim, or the
/// unknown-method text.
pub fn dispatch(
    method: u32,
    payload: &[u8],
    service: &mut SessionService,
) -> Result<Vec<u8>, String> {
    let request: serde_json::Value = serde_json::from_slice(payload)
        .map_err(|error| format!("session service payload must be JSON: {error}"))?;
    // Every arm returns already-encoded wire bytes: the hot reads serialize
    // borrowed typed data in one pass instead of building a `Value` tree the
    // dispatcher would walk again (bug.md R3 — the double traversal was a
    // measured per-step cost on long sessions).
    match method {
        METHOD_SESSION_CREATE => service_create(service, &request),
        METHOD_SESSION_APPEND => service_append(service, &request),
        METHOD_SESSION_FLUSH => service_flush(service, &request),
        METHOD_SESSION_FORK => service_fork(service, &request),
        METHOD_SESSION_FORK_SEED => service_fork_seed(service, &request),
        METHOD_SESSION_RESUME => service_resume(service, &request),
        METHOD_SESSION_RESTORE => service_restore(service, &request),
        METHOD_SESSION_DISPOSE => service_dispose(service, &request),
        METHOD_SESSION_DRAIN => service_drain(service, &request),
        METHOD_SESSION_READ => service_read(service, &request),
        METHOD_REQUEST_HEADER => service_request_header(service, &request),
        METHOD_TOOL_HISTORY => service_tool_history(service, &request),
        METHOD_SURFACE_GENERATION => service_surface_generation(service, &request),
        METHOD_DERIVE_MESSAGES => service_derive_messages(service, &request),
        METHOD_REQUEST_CONTEXT => service_request_context(service, &request),
        METHOD_SYSTEM_NODES => service_system_nodes(service, &request),
        METHOD_PERSISTED_LIST => service_persisted_list(service),
        METHOD_PERSISTED_COLD_READ => service_persisted_cold_read(service, &request),
        METHOD_PERSISTED_COLD_APPEND => service_persisted_cold_append(service, &request),
        METHOD_PERSISTED_REQUEST_HEADER => service_persisted_request_header(service, &request),
        METHOD_PERSISTED_EXPORT_TEXT => service_persisted_export_text(service, &request),
        _ => Err(format!("unknown session-persistence method {method}")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    const ALL: u64 = fr_wire::ids::SAFE_INTEGER_MAX;

    /// A scratch root that removes itself on drop — panic paths included
    /// (temp-dir hygiene is the test's own duty; nothing outlives the run).
    struct TempRoot(std::path::PathBuf);

    impl TempRoot {
        fn new(tag: &str) -> Self {
            let nanos = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map_or(0, |duration| duration.as_nanos());
            let dir = std::env::temp_dir().join(format!(
                "fr-session-service-{tag}-{nanos}-{}",
                std::process::id()
            ));
            std::fs::create_dir_all(&dir).expect("temp root");
            Self(dir)
        }

        fn path(&self) -> &std::path::Path {
            &self.0
        }
    }

    impl Drop for TempRoot {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    fn temp_root(tag: &str) -> TempRoot {
        TempRoot::new(tag)
    }

    fn make_service_at(root: &std::path::Path) -> SessionService {
        let clock: Arc<dyn Fn() -> i64 + Send + Sync> = Arc::new(|| 1_000);
        let warn: Arc<dyn Fn(String) + Send + Sync> = Arc::new(|_| {});
        SessionService::new(root, EventVocabulary::core(), clock, warn).expect("service")
    }

    fn call(
        service: &mut SessionService,
        method: u32,
        body: &serde_json::Value,
    ) -> Result<serde_json::Value, String> {
        let reply = dispatch(method, body.to_string().as_bytes(), service)?;
        serde_json::from_slice(&reply).map_err(|error| error.to_string())
    }

    fn user_message(text: &str) -> serde_json::Value {
        serde_json::json!({
            "role": "user", "id": "usr-1",
            "content": [{ "type": "text", "text": text }],
            "source": { "kind": "user" }
        })
    }

    #[test]
    fn inbox_steer_atomically_moves_the_original_and_feeds_both_splices() {
        let root = temp_root("inbox-steer");
        let mut service = make_service_at(root.path());
        service
            .declare_types(&["agent/inbox/spliced".to_owned()])
            .expect("declare inbox");
        call(&mut service, METHOD_SESSION_CREATE, &json!({"id": "s1"})).expect("create");
        let first = json!({
            "role": "user", "id": "m1",
            "content": [{"type": "text", "text": "one"}],
            "source": {"kind": "user", "rpcId": "request-1"},
        });
        call(
            &mut service,
            METHOD_SESSION_APPEND,
            &json!({
                "id": "s1", "type": "agent/inbox/spliced",
                "data": {"target": "next-turn", "start": 0, "inserted": [first]}
            }),
        )
        .expect("queue row");
        let cheating = json!({
            "id": "s1", "type": "agent/inbox/spliced", "itemId": "m1", "message": {
                "role": "user", "id": "m1",
                "content": [{"type": "text", "text": "different"}],
                "source": {"kind": "user", "rpcId": "request-2"},
            },
        });
        let error = call(&mut service, METHOD_SESSION_APPEND, &cheating)
            .expect_err("the caller cannot substitute the occurrence");
        assert!(error.contains("differs"), "{error}");
        assert_eq!(
            service
                .store
                .get(&SessionId::new("s1"))
                .map_or(0, |session| session.events().len()),
            1
        );
        let reply = call(
            &mut service,
            METHOD_SESSION_APPEND,
            &json!({"id": "s1", "type": "agent/inbox/spliced", "itemId": "m1", "message": first}),
        )
        .expect("steer");
        assert_eq!(reply["events"].as_array().map_or(0, Vec::len), 2);
        assert_eq!(reply["events"][0]["data"]["target"], "next-turn");
        assert_eq!(reply["events"][0]["data"]["removedCount"], 1);
        assert_eq!(reply["events"][1]["data"]["target"], "next-step");
        assert_eq!(
            reply["events"][1]["data"]["inserted"][0]["source"]["rpcId"],
            "request-1"
        );
        let drained = call(&mut service, METHOD_SESSION_DRAIN, &json!({})).expect("drain");
        assert_eq!(drained["records"].as_array().map_or(0, Vec::len), 4);
        assert_eq!(
            drained["records"][2]["payload"]["event"]["data"]["target"],
            "next-turn"
        );
        assert_eq!(
            drained["records"][3]["payload"]["event"]["data"]["target"],
            "next-step"
        );
    }
    #[test]
    fn create_append_flush_mirror_round_trip() {
        let root = temp_root("round-trip");
        let mut service = make_service_at(root.path());
        let reply = call(
            &mut service,
            METHOD_SESSION_CREATE,
            &serde_json::json!({ "id": "s1", "meta": { "cwd": "/repo" } }),
        )
        .expect("create");
        assert_eq!(reply["sessionId"], "s1");

        let appended = call(
            &mut service,
            METHOD_SESSION_APPEND,
            &serde_json::json!({
                "id": "s1", "type": "user/message",
                "data": user_message("hi"), "surfaceOp": "append"
            }),
        )
        .expect("append surface");
        assert_eq!(appended["event"]["seq"], 0);
        assert_eq!(appended["event"]["type"], "user/message");
        call(
            &mut service,
            METHOD_SESSION_APPEND,
            &serde_json::json!({ "id": "s1", "type": "turn/start", "data": { "turn": 1 } }),
        )
        .expect("append log-only");

        let flushed = call(
            &mut service,
            METHOD_SESSION_FLUSH,
            &serde_json::json!({ "id": "s1" }),
        )
        .expect("flush");
        assert_eq!(flushed["participated"], true);

        let handle = service
            .backend()
            .open(&SessionId::new("s1"), SessionAccess::Read)
            .expect("read open");
        let read = handle.read(0, ALL).expect("read");
        assert_eq!(read.events.len(), 2);
        assert_eq!(handle.header().cwd.as_deref(), Some("/repo"));

        let drained =
            call(&mut service, METHOD_SESSION_DRAIN, &serde_json::json!({})).expect("drain");
        let kinds: Vec<&str> = drained["records"]
            .as_array()
            .expect("records")
            .iter()
            .map(|record| record["kind"].as_str().expect("kind"))
            .collect();
        assert_eq!(kinds, vec!["created", "event", "event", "flush"]);
        assert_eq!(
            drained["records"][1]["payload"]["event"]["type"],
            "user/message"
        );
        assert_eq!(drained["records"][1]["payload"]["sessionId"], "s1");
        assert_eq!(drained["cursors"]["s1"], 4);

        let again = call(
            &mut service,
            METHOD_SESSION_DRAIN,
            &serde_json::json!({ "cursors": { "s1": 4 } }),
        )
        .expect("second drain");
        assert_eq!(again["records"], serde_json::json!([]));
    }

    #[test]
    fn read_returns_slice_header_and_refuses_out_of_range() {
        let root = temp_root("read");
        let mut service = make_service_at(root.path());
        call(
            &mut service,
            METHOD_SESSION_CREATE,
            &serde_json::json!({ "id": "s1", "meta": { "cwd": "/repo" } }),
        )
        .expect("create");
        call(
            &mut service,
            METHOD_SESSION_APPEND,
            &serde_json::json!({ "id": "s1", "type": "turn/start", "data": { "turn": 1 } }),
        )
        .expect("append 0");
        call(
            &mut service,
            METHOD_SESSION_APPEND,
            &serde_json::json!({ "id": "s1", "type": "turn/end", "data": { "turn": 1, "reason": { "kind": "completed" } } }),
        )
        .expect("append 1");

        let full = call(
            &mut service,
            METHOD_SESSION_READ,
            &serde_json::json!({ "id": "s1" }),
        )
        .expect("full read");
        assert_eq!(full["total"], 2);
        assert_eq!(full["inheritedEventCount"], 0);
        assert_eq!(full["header"]["cwd"], "/repo");
        let types: Vec<&str> = full["events"]
            .as_array()
            .expect("events")
            .iter()
            .map(|event| event["type"].as_str().expect("type"))
            .collect();
        assert_eq!(types, vec!["turn/start", "turn/end"]);

        let tail = call(
            &mut service,
            METHOD_SESSION_READ,
            &serde_json::json!({ "id": "s1", "from": 1 }),
        )
        .expect("tail read");
        assert_eq!(tail["total"], 2);
        assert_eq!(tail["events"][0]["type"], "turn/end");
        assert_eq!(tail["events"].as_array().expect("events").len(), 1);

        let empty = call(
            &mut service,
            METHOD_SESSION_READ,
            &serde_json::json!({ "id": "s1", "from": 2, "to": 2 }),
        )
        .expect("empty slice");
        assert_eq!(empty["events"], serde_json::json!([]));
        assert_eq!(empty["total"], 2);

        let beyond = call(
            &mut service,
            METHOD_SESSION_READ,
            &serde_json::json!({ "id": "s1", "from": 1, "to": 3 }),
        )
        .expect_err("to beyond total");
        assert_eq!(beyond, "session read range 1..3 is outside the log (0..2)");
        let inverted = call(
            &mut service,
            METHOD_SESSION_READ,
            &serde_json::json!({ "id": "s1", "from": 1, "to": 0 }),
        )
        .expect_err("inverted range");
        assert_eq!(
            inverted,
            "session read range 1..0 is outside the log (0..2)"
        );
        let absent = call(
            &mut service,
            METHOD_SESSION_READ,
            &serde_json::json!({ "id": "nope" }),
        )
        .expect_err("absent session");
        assert_eq!(absent, "session \"nope\" is not live in this store");
    }

    #[test]
    fn read_filters_event_types_metadata_and_data_fields() {
        let root = temp_root("read-projection");
        let mut service = make_service_at(root.path());
        call(
            &mut service,
            METHOD_SESSION_CREATE,
            &serde_json::json!({ "id": "s1", "meta": { "cwd": "/repo" } }),
        )
        .expect("create");
        call(
            &mut service,
            METHOD_SESSION_APPEND,
            &serde_json::json!({ "id": "s1", "type": "turn/start", "data": { "turn": 1 } }),
        )
        .expect("append 0");
        call(
            &mut service,
            METHOD_SESSION_APPEND,
            &serde_json::json!({ "id": "s1", "type": "turn/end", "data": { "turn": 1, "reason": { "kind": "completed" } } }),
        )
        .expect("append 1");

        let filtered = call(
            &mut service,
            METHOD_SESSION_READ,
            &serde_json::json!({
                "id": "s1",
                "types": ["turn/end"],
                "includeSurface": false,
            }),
        )
        .expect("filtered read");
        assert_eq!(filtered["total"], 2);
        assert_eq!(filtered["header"]["cwd"], "/repo");
        assert_eq!(filtered["surface"], serde_json::json!([]));
        assert_eq!(
            filtered["events"]
                .as_array()
                .expect("events")
                .iter()
                .map(|event| event["type"].as_str().expect("type"))
                .collect::<Vec<_>>(),
            vec!["turn/end"]
        );

        let meta_only = call(
            &mut service,
            METHOD_SESSION_READ,
            &serde_json::json!({
                "id": "s1",
                "includeEvents": false,
                "includeSurface": false,
            }),
        )
        .expect("metadata read");
        assert_eq!(meta_only["total"], 2);
        assert_eq!(meta_only["header"]["cwd"], "/repo");
        assert_eq!(meta_only["events"], serde_json::json!([]));
        assert_eq!(meta_only["surface"], serde_json::json!([]));
        let bad_types = call(
            &mut service,
            METHOD_SESSION_READ,
            &serde_json::json!({ "id": "s1", "types": "turn/end" }),
        )
        .expect_err("types must be an array");
        assert!(bad_types.contains("types must be an array of strings"));

        let projected = call(
            &mut service,
            METHOD_SESSION_READ,
            &serde_json::json!({
                "id": "s1",
                "types": ["turn/end"],
                "includeSurface": false,
                "dataFields": { "turn/end": [] },
            }),
        )
        .expect("projected read");
        let event = &projected["events"][0];
        assert_eq!(event["type"], "turn/end");
        assert_eq!(event["seq"], 1);
        assert_eq!(event["data"], serde_json::json!({}));
        assert!(event.get("time").is_some());
    }

    /// The request-context arm returns the folded last `request/context`
    /// (null before any such event), and the system-nodes arm returns only
    /// the surviving `system/message` surface nodes — never the
    /// user/assistant/tool-result transcript or log-only rows.
    #[test]
    fn request_context_and_system_nodes_arms_serve_the_folded_views() {
        let root = temp_root("req-context");
        let mut service = make_service_at(root.path());
        call(
            &mut service,
            METHOD_SESSION_CREATE,
            &serde_json::json!({ "id": "s1", "meta": { "cwd": "/repo" } }),
        )
        .expect("create");
        let id = "s1".to_owned();

        let before = call(
            &mut service,
            METHOD_REQUEST_CONTEXT,
            &serde_json::json!({ "id": id }),
        )
        .expect("before any context");
        assert_eq!(before["context"], serde_json::Value::Null);

        // A surface system node, a surface user message, and a log-only
        // context event. Only the system node belongs on the system-nodes
        // wire; the user message (transcript) and the context row must not.
        call(
            &mut service,
            METHOD_SESSION_APPEND,
            &serde_json::json!({ "id": id, "type": "system/message", "data": { "turn": 1, "step": 1, "message": { "role": "system", "id": "sys-1", "content": [{ "type": "text", "text": "be brief" }], "source": { "kind": "system-prompt" } } }, "surfaceOp": "append" }),
        )
        .expect("system message");
        call(
            &mut service,
            METHOD_SESSION_APPEND,
            &serde_json::json!({ "id": id, "type": "user/message", "data": user_message("hi"), "surfaceOp": "append" }),
        )
        .expect("user message");
        call(
            &mut service,
            METHOD_SESSION_APPEND,
            &serde_json::json!({ "id": id, "type": "request/context", "data": { "provider": "p", "model": "m", "contextWindow": 1000 } }),
        )
        .expect("context");
        call(
            &mut service,
            METHOD_SESSION_APPEND,
            &serde_json::json!({ "id": id, "type": "request/context", "data": { "provider": "p", "model": "m2", "contextWindow": 2000 } }),
        )
        .expect("context 2");

        let after = call(
            &mut service,
            METHOD_REQUEST_CONTEXT,
            &serde_json::json!({ "id": id }),
        )
        .expect("last context wins");
        assert_eq!(after["context"]["model"], "m2");
        assert_eq!(after["context"]["contextWindow"], 2000);

        // The system-nodes arm carries only the system message: the user
        // transcript row and the two log-only context rows never cross it.
        let nodes = call(
            &mut service,
            METHOD_SYSTEM_NODES,
            &serde_json::json!({ "id": id }),
        )
        .expect("system nodes");
        let types: Vec<&str> = nodes["events"]
            .as_array()
            .expect("events")
            .iter()
            .map(|event| event["type"].as_str().expect("type"))
            .collect();
        assert_eq!(types, vec!["system/message"]);
    }

    /// The request-header face folds the log's latest header snapshot
    /// (null before the first header) and refuses a non-live session
    /// (the Q16b-1A route-gate seam).
    #[test]
    fn request_header_folds_the_latest_snapshot() {
        let root = temp_root("req-header");
        let mut service = make_service_at(root.path());
        call(
            &mut service,
            METHOD_SESSION_CREATE,
            &serde_json::json!({ "id": "s1", "meta": { "cwd": "/repo" } }),
        )
        .expect("creates");
        let id = "s1".to_owned();

        let before = call(
            &mut service,
            METHOD_REQUEST_HEADER,
            &serde_json::json!({ "id": id }),
        )
        .expect("before any request");
        assert_eq!(before["header"], serde_json::Value::Null);

        call(
            &mut service,
            METHOD_SESSION_APPEND,
            &serde_json::json!({ "id": id, "type": "request/header", "data": { "header": { "config": { "provider": "p", "model": "first" } }, "reason": "initial" } }),
        )
        .expect("header 0");
        call(
            &mut service,
            METHOD_SESSION_APPEND,
            &serde_json::json!({ "id": id, "type": "request/header", "data": { "header": { "config": { "provider": "p", "model": "second" } }, "reason": "change" } }),
        )
        .expect("header 1");

        let routed = call(
            &mut service,
            METHOD_REQUEST_HEADER,
            &serde_json::json!({ "id": id }),
        )
        .expect("latest header");
        assert_eq!(routed["header"]["config"]["model"], "second");

        let absent = call(
            &mut service,
            METHOD_REQUEST_HEADER,
            &serde_json::json!({ "id": "nope" }),
        )
        .expect_err("absent session");
        assert_eq!(absent, "session \"nope\" is not live in this store");
    }

    #[test]
    fn veto_rolls_back_without_residue() {
        let root = temp_root("veto");
        let mut service = make_service_at(root.path());
        let gate = service.store_mut().subscribe_created(Arc::new(|id| {
            if id.as_str() == "s-v" {
                Err("veto!".to_owned())
            } else {
                Ok(())
            }
        }));
        let error = call(
            &mut service,
            METHOD_SESSION_CREATE,
            &serde_json::json!({ "id": "s-v", "meta": { "cwd": "/repo" } }),
        )
        .expect_err("vetoed");
        assert_eq!(error, "veto!");

        // The created edge fired before the veto; the rollback still pairs
        // the disposal edge (dsh mark-before-emit).
        let drained =
            call(&mut service, METHOD_SESSION_DRAIN, &serde_json::json!({})).expect("drain");
        let kinds: Vec<&str> = drained["records"]
            .as_array()
            .expect("records")
            .iter()
            .map(|record| record["kind"].as_str().expect("kind"))
            .collect();
        assert_eq!(kinds, vec!["created", "disposed"]);

        // No residue: nothing stat-able, nothing pending — the id is free.
        let snapshot = service
            .backend()
            .stat(&SessionId::new("s-v"))
            .expect("stat");
        assert!(snapshot.is_none());
        assert!(service.store().get(&SessionId::new("s-v")).is_none());

        service.store_mut().unsubscribe(gate);
        call(
            &mut service,
            METHOD_SESSION_CREATE,
            &serde_json::json!({ "id": "s-v", "meta": { "cwd": "/repo" } }),
        )
        .expect("same id recreates");
    }

    #[test]
    fn append_rejection_family() {
        let root = temp_root("reject");
        let mut service = make_service_at(root.path());
        call(
            &mut service,
            METHOD_SESSION_CREATE,
            &serde_json::json!({ "id": "s1" }),
        )
        .expect("create");
        let error = call(
            &mut service,
            METHOD_SESSION_APPEND,
            &serde_json::json!({
                "id": "s1", "type": "user/message", "data": user_message("hi")
            }),
        )
        .expect_err("surface without marker");
        assert!(error.contains("is surface-eligible and requires a surfaceOp marker"));
        let error = call(
            &mut service,
            METHOD_SESSION_APPEND,
            &serde_json::json!({
                "id": "s1", "type": "turn/start",
                "data": { "turn": 0 }, "surfaceOp": "append"
            }),
        )
        .expect_err("non-surface with marker");
        assert!(error.contains("is not surface-eligible and cannot carry surfaceOp"));
        let error = call(
            &mut service,
            METHOD_SESSION_APPEND,
            &serde_json::json!({
                "id": "s1", "type": "plugin:alpha/beta",
                "data": {}, "surfaceOp": "append"
            }),
        )
        .expect_err("plugin with marker");
        assert!(error.contains("cannot carry surface metadata"));
        let error = call(
            &mut service,
            METHOD_SESSION_APPEND,
            &serde_json::json!({
                "id": "s1", "type": "turn/start",
                "data": { "turn": 0 }, "sourceEventSeqs": [0]
            }),
        )
        .expect_err("sources without marker");
        assert!(error.contains("cannot carry sourceEventSeqs without a surfaceOp"));
        let error = call(
            &mut service,
            METHOD_SESSION_APPEND,
            &serde_json::json!({
                "id": "s1", "type": "user/message", "data": { "turn": 0 }
            }),
        )
        .expect_err("data shape mismatch");
        assert!(error.contains("user/message"));
    }

    /// A beyond-cap member inside `session.append` sourceEventSeqs is a
    /// range violation and must not be mislabeled as a shape violation
    /// (`must be a seq array`); the offending value rides in the message
    /// (Phase 7 gate finding, foundation.md item 9 adjacent).
    #[test]
    fn append_source_event_seqs_beyond_the_safe_integer_cap_reads_as_a_range_violation() {
        let root = temp_root("append_cap_range");
        let mut service = make_service_at(root.path());
        let error = call(
            &mut service,
            METHOD_SESSION_APPEND,
            &serde_json::json!({
                "id": "s1", "type": "turn/start",
                "data": { "turn": 0 }, "surfaceOp": "append",
                "sourceEventSeqs": [9_007_199_254_740_992_u64]
            }),
        )
        .expect_err("beyond-cap member");
        assert!(
            error.contains("sourceEventSeqs SessionSeq must be a non-negative safe integer, got 9007199254740992"),
            "range violation must carry the SessionSeq refusal with the value, got: {error}"
        );
        assert!(
            !error.contains("must be a seq array"),
            "range violation must not be mislabeled as a shape violation, got: {error}"
        );
    }

    /// The dsh disposal tail: dispose releases the store entry and the
    /// write lease, so the same service can resume the same id afterwards.
    ///
    /// The old shape kept every `DetachHandle` nowhere, so `dispose` could
    /// not run and a resume hit `AlreadyOwned` until process exit (the ACP
    /// `session/close` -> `session/resume` combination, P0).
    #[test]
    fn dispose_releases_the_lease_so_resume_reopens_in_process() {
        let root = temp_root("dispose");
        let mut service = make_service_at(root.path());
        call(
            &mut service,
            METHOD_SESSION_CREATE,
            &serde_json::json!({ "id": "s1", "meta": { "cwd": "/repo" } }),
        )
        .expect("create");
        call(
            &mut service,
            METHOD_SESSION_APPEND,
            &serde_json::json!({ "id": "s1", "type": "turn/start", "data": { "turn": 1 } }),
        )
        .expect("append");
        call(
            &mut service,
            METHOD_SESSION_FLUSH,
            &serde_json::json!({ "id": "s1" }),
        )
        .expect("flush");

        // The defect this pins: without the disposal tail the write lease
        // outlives the close, so a resume of the same id refuses.
        let refusal = call(
            &mut service,
            METHOD_SESSION_RESUME,
            &serde_json::json!({ "id": "s1" }),
        )
        .expect_err("a live session still owns the write lease");
        assert!(
            refusal.contains("already owned"),
            "the refusal names the write lease: {refusal}"
        );

        let disposed = call(
            &mut service,
            METHOD_SESSION_DISPOSE,
            &serde_json::json!({ "id": "s1" }),
        )
        .expect("dispose");
        assert_eq!(disposed["disposed"], true);
        assert!(
            service.store().get(&SessionId::new("s1")).is_none(),
            "the disposal removed the store entry"
        );

        // The disposal edge is on the mirror lane (the pump relays it), and
        // the write lease is gone, so the same service reopens the id.
        let resumed = call(
            &mut service,
            METHOD_SESSION_RESUME,
            &serde_json::json!({ "id": "s1" }),
        )
        .expect("resume after dispose");
        assert_eq!(resumed["sessionId"], "s1");
        assert!(service.store().get(&SessionId::new("s1")).is_some());

        // A second dispose of the unknown id is a no-op, not an error: the
        // agent-side tail can follow a failed create.
        let again = call(
            &mut service,
            METHOD_SESSION_DISPOSE,
            &serde_json::json!({ "id": "nope" }),
        )
        .expect("unknown id is a no-op");
        assert_eq!(again["disposed"], false);
    }

    #[test]
    fn plugin_record_round_trip() {
        let root = temp_root("plugin-record");
        let mut service = make_service_at(root.path());
        call(
            &mut service,
            METHOD_SESSION_CREATE,
            &serde_json::json!({ "id": "s1", "meta": { "cwd": "/repo" } }),
        )
        .expect("create");
        let reply = call(
            &mut service,
            METHOD_SESSION_APPEND,
            &serde_json::json!({ "id": "s1", "type": "plugin:alpha/beta", "data": { "k": 1 } }),
        )
        .expect("plugin record");
        assert_eq!(reply["event"]["ignorable"], true);
        call(
            &mut service,
            METHOD_SESSION_FLUSH,
            &serde_json::json!({ "id": "s1" }),
        )
        .expect("flush");
        let handle = service
            .backend()
            .open(&SessionId::new("s1"), SessionAccess::Read)
            .expect("read open");
        let read = handle.read(0, ALL).expect("read");
        assert_eq!(read.events.len(), 1);
        assert_eq!(read.events[0].event_type(), "plugin:alpha/beta");
    }

    /// P1-8: a resumed session must carry the ordinary constructor end-seed
    /// marker. Two consumers depend on it — the compaction stale-owner check
    /// (`latest_end_seed_seq > unmatched_start_seq`) and the permission-preset
    /// fold (`seeded`) — so a resume that omits it leaves a crashed compaction
    /// permanently busy and lets a resumed session be treated as brand new.
    #[test]
    fn resume_appends_the_ordinary_end_seed_marker() {
        let root = temp_root("resume-marker");
        let mut service = make_service_at(root.path());
        call(
            &mut service,
            METHOD_SESSION_CREATE,
            &serde_json::json!({ "id": "m1", "meta": { "cwd": "/repo" } }),
        )
        .expect("create");
        call(
            &mut service,
            METHOD_SESSION_APPEND,
            &serde_json::json!({
                "id": "m1", "type": "turn/start", "data": { "turn": 1 }
            }),
        )
        .expect("turn start");
        call(
            &mut service,
            METHOD_SESSION_APPEND,
            &serde_json::json!({
                "id": "m1", "type": "turn/end",
                "data": { "turn": 1, "reason": { "kind": "completed" } }
            }),
        )
        .expect("turn end");
        call(
            &mut service,
            METHOD_SESSION_FLUSH,
            &serde_json::json!({ "id": "m1" }),
        )
        .expect("flush");
        service.teardown().expect("teardown");
        drop(service);

        let mut resumed = make_service_at(root.path());
        call(
            &mut resumed,
            METHOD_SESSION_RESUME,
            &serde_json::json!({ "id": "m1" }),
        )
        .expect("resume");
        let live = resumed.store().get(&SessionId::new("m1")).expect("live");
        let types: Vec<&str> = live.events().iter().map(SessionEvent::event_type).collect();
        assert_eq!(
            types.last().copied(),
            Some("session/end-seed"),
            "resume must close the log with the ordinary marker, got {types:?}"
        );
        // The marker is untagged: an `inherited` flag here would claim a fork
        // cut this session never had, and the reader refuses an unseeded log
        // carrying a tagged marker.
        let last = live.events().last().expect("marker");
        let SessionEventData::SessionEndSeed(data) = &last.data else {
            panic!("last event must be the end-seed marker");
        };
        assert!(
            data.inherited.is_none(),
            "the resume marker is untagged, not an inherited cut"
        );
        // A second resume of the same stored log is refused by the write
        // claim, so the marker is appended exactly once per lifecycle.
        let error = call(
            &mut resumed,
            METHOD_SESSION_RESUME,
            &serde_json::json!({ "id": "m1" }),
        )
        .expect_err("second resume");
        assert!(error.contains("already owned"), "{error}");
    }

    /// The resume write must start past what the handle already stores: the
    /// seed itself was just read back from disk, so replaying it re-emits
    /// stored seqs and the contiguous append check refuses with
    /// `expected N at index 0, got N+1`. This pins the fix that keeps only the
    /// constructor's own suffix on the wire.
    #[test]
    fn resume_persists_only_the_constructor_suffix() {
        let root = temp_root("resume-suffix");
        let mut service = make_service_at(root.path());
        call(
            &mut service,
            METHOD_SESSION_CREATE,
            &serde_json::json!({ "id": "sf1", "meta": { "cwd": "/repo" } }),
        )
        .expect("create");
        call(
            &mut service,
            METHOD_SESSION_APPEND,
            &serde_json::json!({
                "id": "sf1", "type": "turn/start", "data": { "turn": 1 }
            }),
        )
        .expect("turn start");
        call(
            &mut service,
            METHOD_SESSION_APPEND,
            &serde_json::json!({
                "id": "sf1", "type": "turn/end",
                "data": { "turn": 1, "reason": { "kind": "completed" } }
            }),
        )
        .expect("turn end");
        call(
            &mut service,
            METHOD_SESSION_FLUSH,
            &serde_json::json!({ "id": "sf1" }),
        )
        .expect("flush");
        service.teardown().expect("teardown");
        drop(service);

        let mut resumed = make_service_at(root.path());
        call(
            &mut resumed,
            METHOD_SESSION_RESUME,
            &serde_json::json!({ "id": "sf1" }),
        )
        .expect("resume with an existing stored log");
        // Flushing the resumed session must succeed: a full-seed replay would
        // fail the contiguous append check here instead.
        call(
            &mut resumed,
            METHOD_SESSION_FLUSH,
            &serde_json::json!({ "id": "sf1" }),
        )
        .expect("flush after resume");
        service = resumed;
        service.teardown().expect("teardown twice");
        drop(service);

        // Reopen and confirm the on-disk log is dense and ends in the marker.
        let mut reopened = make_service_at(root.path());
        call(
            &mut reopened,
            METHOD_SESSION_RESUME,
            &serde_json::json!({ "id": "sf1" }),
        )
        .expect("reopen");
        let live = reopened.store().get(&SessionId::new("sf1")).expect("live");
        let seqs: Vec<u64> = live.events().iter().map(|event| event.seq.get()).collect();
        assert_eq!(
            seqs,
            (0..seqs.len() as u64).collect::<Vec<_>>(),
            "the stored log stays dense across resume+flush cycles"
        );
        assert_eq!(
            live.events().last().map(SessionEvent::event_type),
            Some("session/end-seed"),
            "the marker survives the round trip"
        );
    }

    /// The marker is not re-appended when the stored log already ends in one,
    /// which is what makes a resume of a resumed-and-flushed session stable.
    #[test]
    fn resume_does_not_duplicate_an_existing_end_seed() {
        let root = temp_root("resume-marker-once");
        let mut service = make_service_at(root.path());
        call(
            &mut service,
            METHOD_SESSION_CREATE,
            &serde_json::json!({ "id": "m2", "meta": { "cwd": "/repo" } }),
        )
        .expect("create");
        call(
            &mut service,
            METHOD_SESSION_APPEND,
            &serde_json::json!({
                "id": "m2", "type": "session/end-seed", "data": {}
            }),
        )
        .expect("marker");
        for _ in 0..2 {
            call(
                &mut service,
                METHOD_SESSION_FLUSH,
                &serde_json::json!({ "id": "m2" }),
            )
            .expect("flush");
            service.teardown().expect("teardown");
            drop(service);
            service = make_service_at(root.path());
            call(
                &mut service,
                METHOD_SESSION_RESUME,
                &serde_json::json!({ "id": "m2" }),
            )
            .expect("resume");
        }
        let live = service.store().get(&SessionId::new("m2")).expect("live");
        let markers = live
            .events()
            .iter()
            .filter(|event| event.event_type() == "session/end-seed")
            .count();
        assert_eq!(markers, 1, "a resume must not stack markers: {markers}");
    }

    #[test]
    fn resume_repairs_interrupted_turn() {
        let root = temp_root("resume");
        let mut service = make_service_at(root.path());
        call(
            &mut service,
            METHOD_SESSION_CREATE,
            &serde_json::json!({ "id": "s1", "meta": { "cwd": "/repo" } }),
        )
        .expect("create");
        call(
            &mut service,
            METHOD_SESSION_APPEND,
            &serde_json::json!({ "id": "s1", "type": "turn/start", "data": { "turn": 1 } }),
        )
        .expect("append");
        call(
            &mut service,
            METHOD_SESSION_FLUSH,
            &serde_json::json!({ "id": "s1" }),
        )
        .expect("flush");
        service.teardown().expect("teardown");
        drop(service);

        let mut resumed = make_service_at(root.path());
        call(
            &mut resumed,
            METHOD_SESSION_RESUME,
            &serde_json::json!({ "id": "s1" }),
        )
        .expect("resume");
        let live = resumed.store().get(&SessionId::new("s1")).expect("live");
        // turn/start + the synthetic turn/end closer + the ordinary end-seed
        // marker the dsh restore constructor appends (the log did not end in
        // one), in that order.
        assert_eq!(live.seq(), 3);
        assert_eq!(
            live.event_at(1).map(SessionEvent::event_type),
            Some("turn/end")
        );
        assert_eq!(
            live.event_at(2).map(SessionEvent::event_type),
            Some("session/end-seed")
        );

        // A live session refuses a second resume; another claimant refuses
        // while the resumed handle holds the write claim.
        let error = call(
            &mut resumed,
            METHOD_SESSION_RESUME,
            &serde_json::json!({ "id": "s1" }),
        )
        .expect_err("double resume");
        assert!(error.contains("already owned"));
        let mut third = make_service_at(root.path());
        let error = call(
            &mut third,
            METHOD_SESSION_RESUME,
            &serde_json::json!({ "id": "s1" }),
        )
        .expect_err("concurrent claim");
        assert!(error.contains("already owned"));
    }

    #[test]
    fn fork_stores_child_and_inherits() {
        let root = temp_root("fork");
        let mut service = make_service_at(root.path());
        call(
            &mut service,
            METHOD_SESSION_CREATE,
            &serde_json::json!({ "id": "p", "meta": { "cwd": "/repo" } }),
        )
        .expect("create");
        for body in [
            serde_json::json!({ "id": "p", "type": "turn/start", "data": { "turn": 1 } }),
            serde_json::json!({
                "id": "p", "type": "user/message",
                "data": user_message("hi"), "surfaceOp": "append"
            }),
            serde_json::json!({
                "id": "p", "type": "turn/end",
                "data": { "turn": 1, "reason": { "kind": "completed" } }
            }),
        ] {
            call(&mut service, METHOD_SESSION_APPEND, &body).expect("append");
        }
        call(
            &mut service,
            METHOD_SESSION_FLUSH,
            &serde_json::json!({ "id": "p" }),
        )
        .expect("flush");

        let reply = call(
            &mut service,
            METHOD_SESSION_FORK,
            &serde_json::json!({ "source": "p", "childId": "c1", "boundary": 1 }),
        )
        .expect("fork");
        assert_eq!(reply["sessionId"], "c1");
        // The seed carries the fork protocol: the inherited prefix, the
        // tagged end-seed cut marker, and the forked closer for the open
        // turn the boundary cut (build_fork_seed).
        let child = service.store().get(&SessionId::new("c1")).expect("child");
        let child_types: Vec<&str> = child
            .events()
            .iter()
            .map(SessionEvent::event_type)
            .collect();
        assert_eq!(
            child_types,
            vec!["turn/start", "user/message", "session/end-seed", "turn/end"]
        );
        assert_eq!(child.inherited_event_count(), 2);

        call(
            &mut service,
            METHOD_SESSION_FLUSH,
            &serde_json::json!({ "id": "c1" }),
        )
        .expect("child flush");
        let handle = service
            .backend()
            .open(&SessionId::new("c1"), SessionAccess::Read)
            .expect("child read open");
        assert!(handle.header().is_seeded);
        assert_eq!(
            handle
                .header()
                .parent_session
                .as_ref()
                .map(SessionId::as_str),
            Some("p")
        );
        assert_eq!(handle.inherited_event_count(), 2);
    }

    #[test]
    fn fork_mints_child_when_absent() {
        let root = temp_root("fork-mint");
        let mut service = make_service_at(root.path());
        call(
            &mut service,
            METHOD_SESSION_CREATE,
            &serde_json::json!({ "id": "p", "meta": { "cwd": "/repo" } }),
        )
        .expect("create");
        let reply = call(
            &mut service,
            METHOD_SESSION_FORK,
            &serde_json::json!({ "source": "p" }),
        )
        .expect("fork mints");
        let child = SessionId::new(reply["sessionId"].as_str().expect("id"));
        let live = service.store().get(&child).expect("minted child live");
        assert_eq!(live.seq(), 0);
        assert_eq!(
            live.header().parent_session.as_ref().map(SessionId::as_str),
            Some("p")
        );
    }

    #[test]
    fn fork_seed_cuts_an_explicit_boundary_and_marks_the_seed() {
        let root = temp_root("fork-seed-explicit");
        let mut service = make_service_at(root.path());
        call(
            &mut service,
            METHOD_SESSION_CREATE,
            &serde_json::json!({ "id": "p", "meta": { "cwd": "/repo" } }),
        )
        .expect("create");
        for body in [
            serde_json::json!({ "id": "p", "type": "turn/start", "data": { "turn": 1 } }),
            serde_json::json!({
                "id": "p", "type": "user/message",
                "data": user_message("hi"), "surfaceOp": "append"
            }),
            serde_json::json!({
                "id": "p", "type": "turn/end",
                "data": { "turn": 1, "reason": { "kind": "completed" } }
            }),
            serde_json::json!({ "id": "p", "type": "session/title", "data": { "title": "after" } }),
        ] {
            call(&mut service, METHOD_SESSION_APPEND, &body).expect("append");
        }
        let reply = call(
            &mut service,
            METHOD_SESSION_FORK_SEED,
            &serde_json::json!({ "source": "p", "boundary": 2 }),
        )
        .expect("fork seed");
        assert_eq!(reply["inheritedEventCount"], 3);
        assert_eq!(reply["parentSession"], "p");
        assert_eq!(reply["cwd"], "/repo");
        let seed = reply["seed"].as_array().expect("seed array");
        let last = seed.last().expect("seed non-empty");
        assert_eq!(last["type"], "session/end-seed");
        assert_eq!(last["data"]["inherited"], true);
    }

    #[test]
    fn fork_seed_closes_an_open_turn_with_forked_closers() {
        let root = temp_root("fork-seed-closers");
        let mut service = make_service_at(root.path());
        call(
            &mut service,
            METHOD_SESSION_CREATE,
            &serde_json::json!({ "id": "p", "meta": { "cwd": "/repo" } }),
        )
        .expect("create");
        for body in [
            serde_json::json!({ "id": "p", "type": "turn/start", "data": { "turn": 1 } }),
            serde_json::json!({
                "id": "p", "type": "user/message",
                "data": user_message("hi"), "surfaceOp": "append"
            }),
        ] {
            call(&mut service, METHOD_SESSION_APPEND, &body).expect("append");
        }
        let reply = call(
            &mut service,
            METHOD_SESSION_FORK_SEED,
            &serde_json::json!({ "source": "p", "boundary": 1 }),
        )
        .expect("fork seed");
        assert_eq!(reply["inheritedEventCount"], 2);
        let seed = reply["seed"].as_array().expect("seed array");
        let marker = seed
            .iter()
            .position(|row| row["type"] == "session/end-seed")
            .expect("marker present");
        assert_eq!(marker, 2, "the marker sits right after the copied prefix");
        let closer = seed.last().expect("closer");
        assert_eq!(closer["type"], "turn/end");
        assert_eq!(closer["data"]["reason"]["kind"], "forked");
    }

    #[test]
    fn fork_seed_default_boundary_swallows_standalone_tail_events() {
        let root = temp_root("fork-seed-default-tail");
        let mut service = make_service_at(root.path());
        call(
            &mut service,
            METHOD_SESSION_CREATE,
            &serde_json::json!({ "id": "p", "meta": { "cwd": "/repo" } }),
        )
        .expect("create");
        for body in [
            serde_json::json!({ "id": "p", "type": "turn/start", "data": { "turn": 1 } }),
            serde_json::json!({
                "id": "p", "type": "turn/end",
                "data": { "turn": 1, "reason": { "kind": "completed" } }
            }),
            serde_json::json!({ "id": "p", "type": "session/title", "data": { "title": "after" } }),
        ] {
            call(&mut service, METHOD_SESSION_APPEND, &body).expect("append");
        }
        let reply = call(
            &mut service,
            METHOD_SESSION_FORK_SEED,
            &serde_json::json!({ "source": "p" }),
        )
        .expect("fork seed");
        assert_eq!(
            reply["inheritedEventCount"], 3,
            "the standalone session/title after the completed turn stays in the prefix"
        );
    }

    #[test]
    fn fork_seed_default_boundary_stops_at_the_next_turn_start() {
        let root = temp_root("fork-seed-default-stop");
        let mut service = make_service_at(root.path());
        call(
            &mut service,
            METHOD_SESSION_CREATE,
            &serde_json::json!({ "id": "p", "meta": { "cwd": "/repo" } }),
        )
        .expect("create");
        for body in [
            serde_json::json!({ "id": "p", "type": "turn/start", "data": { "turn": 1 } }),
            serde_json::json!({
                "id": "p", "type": "turn/end",
                "data": { "turn": 1, "reason": { "kind": "completed" } }
            }),
            serde_json::json!({ "id": "p", "type": "turn/start", "data": { "turn": 2 } }),
        ] {
            call(&mut service, METHOD_SESSION_APPEND, &body).expect("append");
        }
        let reply = call(
            &mut service,
            METHOD_SESSION_FORK_SEED,
            &serde_json::json!({ "source": "p" }),
        )
        .expect("fork seed");
        assert_eq!(
            reply["inheritedEventCount"], 2,
            "the next turn/start is not swallowed into the prefix"
        );
    }

    #[test]
    fn fork_seed_default_boundary_stops_at_pending_input() {
        let root = temp_root("fork-seed-default-pending");
        let mut service = make_service_at(root.path());
        call(
            &mut service,
            METHOD_SESSION_CREATE,
            &serde_json::json!({ "id": "p", "meta": { "cwd": "/repo" } }),
        )
        .expect("create");
        for body in [
            serde_json::json!({ "id": "p", "type": "turn/start", "data": { "turn": 1 } }),
            serde_json::json!({
                "id": "p", "type": "turn/end",
                "data": { "turn": 1, "reason": { "kind": "completed" } }
            }),
            serde_json::json!({
                "id": "p", "type": "user/message",
                "data": user_message("queued"), "surfaceOp": "append"
            }),
        ] {
            call(&mut service, METHOD_SESSION_APPEND, &body).expect("append");
        }
        let reply = call(
            &mut service,
            METHOD_SESSION_FORK_SEED,
            &serde_json::json!({ "source": "p" }),
        )
        .expect("fork seed");
        assert_eq!(
            reply["inheritedEventCount"], 2,
            "an appended user/message is not swallowed into the prefix"
        );
    }

    #[test]
    fn fork_seed_reports_no_completed_turn() {
        let root = temp_root("fork-seed-no-turn");
        let mut service = make_service_at(root.path());
        call(
            &mut service,
            METHOD_SESSION_CREATE,
            &serde_json::json!({ "id": "p", "meta": { "cwd": "/repo" } }),
        )
        .expect("create");
        call(
            &mut service,
            METHOD_SESSION_APPEND,
            &serde_json::json!({ "id": "p", "type": "turn/start", "data": { "turn": 1 } }),
        )
        .expect("append");
        let error = call(
            &mut service,
            METHOD_SESSION_FORK_SEED,
            &serde_json::json!({ "source": "p" }),
        )
        .expect_err("no completed turn");
        assert_eq!(error, "session \"p\" has no completed turn to fork from");
    }

    #[test]
    fn fork_seed_rejects_a_boundary_past_the_log() {
        let root = temp_root("fork-seed-past");
        let mut service = make_service_at(root.path());
        call(
            &mut service,
            METHOD_SESSION_CREATE,
            &serde_json::json!({ "id": "p", "meta": { "cwd": "/repo" } }),
        )
        .expect("create");
        for body in [
            serde_json::json!({ "id": "p", "type": "turn/start", "data": { "turn": 1 } }),
            serde_json::json!({
                "id": "p", "type": "turn/end",
                "data": { "turn": 1, "reason": { "kind": "completed" } }
            }),
        ] {
            call(&mut service, METHOD_SESSION_APPEND, &body).expect("append");
        }
        let error = call(
            &mut service,
            METHOD_SESSION_FORK_SEED,
            &serde_json::json!({ "source": "p", "boundary": 999 }),
        )
        .expect_err("past the log");
        assert_eq!(
            error,
            "event 999 does not exist in session \"p\" (last seq: 1)"
        );
    }

    #[test]
    fn fork_seed_reads_a_cold_source_without_writing_it() {
        let root = temp_root("fork-seed-cold");
        let mut service = make_service_at(root.path());
        call(
            &mut service,
            METHOD_SESSION_CREATE,
            &serde_json::json!({ "id": "p", "meta": { "cwd": "/repo" } }),
        )
        .expect("create");
        for body in [
            serde_json::json!({ "id": "p", "type": "turn/start", "data": { "turn": 1 } }),
            serde_json::json!({
                "id": "p", "type": "user/message",
                "data": user_message("hi"), "surfaceOp": "append"
            }),
            serde_json::json!({
                "id": "p", "type": "turn/end",
                "data": { "turn": 1, "reason": { "kind": "completed" } }
            }),
        ] {
            call(&mut service, METHOD_SESSION_APPEND, &body).expect("append");
        }
        call(
            &mut service,
            METHOD_SESSION_FLUSH,
            &serde_json::json!({ "id": "p" }),
        )
        .expect("flush");
        service.teardown().expect("teardown");
        drop(service);

        let mut cold = make_service_at(root.path());
        let reply = call(
            &mut cold,
            METHOD_SESSION_FORK_SEED,
            &serde_json::json!({ "source": "p" }),
        )
        .expect("cold fork seed");
        assert_eq!(reply["inheritedEventCount"], 3);
        assert!(
            cold.store().get(&SessionId::new("p")).is_none(),
            "the cold read must not make the source live"
        );
        let stored = cold
            .backend()
            .cold_read(&SessionId::new("p"))
            .expect("cold read")
            .expect("still stored");
        assert_eq!(stored.events.len(), 3, "the port must not write the source");
    }

    #[test]
    fn fork_seed_inherits_the_source_preset_advanced_by_a_selection() {
        // The creation header names "reviewer"; a later `agent-preset/selected`
        // switches to "review"; the child must inherit the CURRENT preset (the
        // dsh `presetForObservation` reads the projected value, not the header).
        let root = temp_root("fork-seed-preset");
        let mut service = make_service_at(root.path());
        call(
            &mut service,
            METHOD_SESSION_CREATE,
            &serde_json::json!({
                "id": "p",
                "meta": { "cwd": "/repo", "agentPreset": "reviewer" }
            }),
        )
        .expect("create");
        for body in [
            serde_json::json!({
                "id": "p", "type": "agent-preset/selected",
                "data": { "agentPreset": "review" }
            }),
            serde_json::json!({ "id": "p", "type": "turn/start", "data": { "turn": 1 } }),
            serde_json::json!({
                "id": "p", "type": "turn/end",
                "data": { "turn": 1, "reason": { "kind": "completed" } }
            }),
        ] {
            call(&mut service, METHOD_SESSION_APPEND, &body).expect("append");
        }
        let reply = call(
            &mut service,
            METHOD_SESSION_FORK_SEED,
            &serde_json::json!({ "source": "p" }),
        )
        .expect("fork seed");
        assert_eq!(reply["agentPreset"], "review");
    }

    #[test]
    fn fork_seed_reports_a_missing_source() {
        let root = temp_root("fork-seed-missing");
        let mut service = make_service_at(root.path());
        let error = call(
            &mut service,
            METHOD_SESSION_FORK_SEED,
            &serde_json::json!({ "source": "nope" }),
        )
        .expect_err("missing source");
        assert_eq!(error, "session \"nope\" not found");
    }

    #[test]
    fn restore_rebuilds_in_memory_without_persistence() {
        let root = temp_root("restore");
        let mut service = make_service_at(root.path());
        // The dsh constructor refuses an inherited cut whose next event is
        // not the tagged marker: the marker sits at the cut index, so the
        // seed leads with the copied event and marks the cut behind it.
        call(
            &mut service,
            METHOD_SESSION_RESTORE,
            &serde_json::json!({
                "id": "r1", "meta": { "cwd": "/repo", "isSeeded": true }, "inheritedEventCount": 1,
                "seed": [
                    { "type": "turn/start", "seq": 0, "time": 5, "data": { "turn": 0 } },
                    { "type": "session/end-seed", "seq": 1, "time": 6, "data": { "inherited": true } }
                ]
            }),
        )
        .expect("restore");
        let live = service.store().get(&SessionId::new("r1")).expect("live");
        assert_eq!(live.seq(), 2);
        assert_eq!(live.inherited_event_count(), 1);
        let snapshot = service.backend().stat(&SessionId::new("r1")).expect("stat");
        assert!(snapshot.is_none());
    }

    #[test]
    fn drain_cursor_floors_are_per_session() {
        let root = temp_root("drain");
        let mut service = make_service_at(root.path());
        for id in ["a", "b"] {
            call(
                &mut service,
                METHOD_SESSION_CREATE,
                &serde_json::json!({ "id": id }),
            )
            .expect("create");
        }
        call(
            &mut service,
            METHOD_SESSION_APPEND,
            &serde_json::json!({ "id": "a", "type": "turn/start", "data": { "turn": 1 } }),
        )
        .expect("append a1");
        call(
            &mut service,
            METHOD_SESSION_APPEND,
            &serde_json::json!({ "id": "a", "type": "turn/end", "data": { "turn": 1, "reason": { "kind": "completed" } } }),
        )
        .expect("append a2");
        call(
            &mut service,
            METHOD_SESSION_APPEND,
            &serde_json::json!({ "id": "b", "type": "turn/start", "data": { "turn": 1 } }),
        )
        .expect("append b1");

        // a's floor 2 drops a's created(1) and first event(2) but keeps its
        // second event(3); b's lane is untouched.
        let drained = call(
            &mut service,
            METHOD_SESSION_DRAIN,
            &serde_json::json!({ "cursors": { "a": 2 } }),
        )
        .expect("drain");
        let seen: Vec<(String, &str, u64)> = drained["records"]
            .as_array()
            .expect("records")
            .iter()
            .map(|record| {
                (
                    record["sessionId"].as_str().expect("id").to_owned(),
                    record["kind"].as_str().expect("kind"),
                    record["cursor"].as_u64().expect("cursor"),
                )
            })
            .collect();
        assert_eq!(
            seen,
            vec![
                ("b".to_owned(), "created", 1),
                ("a".to_owned(), "event", 3),
                ("b".to_owned(), "event", 2),
            ]
        );
        assert_eq!(drained["cursors"]["a"], 3);
        assert_eq!(drained["cursors"]["b"], 2);

        let emptied = call(
            &mut service,
            METHOD_SESSION_DRAIN,
            &serde_json::json!({ "cursors": { "a": 3, "b": 2 } }),
        )
        .expect("second drain");
        assert_eq!(emptied["records"], serde_json::json!([]));
    }

    #[test]
    fn unknown_methods_and_malformed_payloads_fail_with_text() {
        let root = temp_root("unknown");
        let mut service = make_service_at(root.path());
        let error = dispatch(99, b"{}", &mut service).expect_err("unknown method");
        assert!(error.contains("unknown session-persistence method 99"));
        let error =
            dispatch(METHOD_SESSION_FLUSH, b"not json", &mut service).expect_err("bad json");
        assert!(error.contains("session service payload must be JSON"));
    }
    #[test]
    fn service_face_constants_match_the_wire_table() {
        use super::{
            METHOD_DECLARE_EVENT_TYPES, METHOD_DECLARE_EVENT_TYPES_ENSURE, METHOD_DESCRIBE,
            METHOD_SESSION_APPEND, METHOD_SESSION_CREATE, METHOD_SESSION_DRAIN,
            METHOD_SESSION_FLUSH, METHOD_SESSION_FORK, METHOD_SESSION_READ, METHOD_SESSION_RESTORE,
            METHOD_SESSION_RESUME, SERVICE_NAME,
        };
        use fr_wire::services::session_persistence as wire;
        assert_eq!(SERVICE_NAME, wire::SERVICE_NAME);
        assert_eq!(METHOD_DECLARE_EVENT_TYPES, wire::METHOD_DECLARE_EVENT_TYPES);
        assert_eq!(
            METHOD_DECLARE_EVENT_TYPES_ENSURE,
            wire::METHOD_DECLARE_EVENT_TYPES_ENSURE
        );
        assert_eq!(METHOD_DESCRIBE, wire::METHOD_DESCRIBE);
        assert_eq!(METHOD_SESSION_CREATE, wire::METHOD_SESSION_CREATE);
        assert_eq!(METHOD_SESSION_APPEND, wire::METHOD_SESSION_APPEND);
        assert_eq!(METHOD_SESSION_FLUSH, wire::METHOD_SESSION_FLUSH);
        assert_eq!(METHOD_SESSION_FORK, wire::METHOD_SESSION_FORK);
        assert_eq!(METHOD_SESSION_RESUME, wire::METHOD_SESSION_RESUME);
        assert_eq!(METHOD_SESSION_RESTORE, wire::METHOD_SESSION_RESTORE);
        assert_eq!(METHOD_SESSION_DISPOSE, wire::METHOD_SESSION_DISPOSE);
        assert_eq!(METHOD_SESSION_DRAIN, wire::METHOD_SESSION_DRAIN);
        assert_eq!(METHOD_SESSION_READ, wire::METHOD_SESSION_READ);
        assert_eq!(super::METHOD_PERSISTED_LIST, wire::METHOD_PERSISTED_LIST);
        assert_eq!(
            super::METHOD_PERSISTED_COLD_READ,
            wire::METHOD_PERSISTED_COLD_READ
        );
        assert_eq!(
            super::METHOD_PERSISTED_COLD_APPEND,
            wire::METHOD_PERSISTED_COLD_APPEND
        );
        assert_eq!(super::METHOD_REQUEST_CONTEXT, wire::METHOD_REQUEST_CONTEXT);
        assert_eq!(super::METHOD_SYSTEM_NODES, wire::METHOD_SYSTEM_NODES);
    }

    /// Stores one session whose log ends on an open turn (the
    /// persisted-face fixtures' builder; the flush checkpoints the open
    /// tail the same way a crashed writer would).
    fn store_session(service: &mut SessionService, id: &str) {
        call(
            service,
            METHOD_SESSION_CREATE,
            &serde_json::json!({ "id": id, "meta": { "cwd": "/repo" } }),
        )
        .expect("create");
        call(
            service,
            METHOD_SESSION_APPEND,
            &serde_json::json!({
                "id": id, "type": "user/message",
                "data": user_message("stored text"), "surfaceOp": "append"
            }),
        )
        .expect("append");
        call(
            service,
            METHOD_SESSION_APPEND,
            &serde_json::json!({ "id": id, "type": "turn/start", "data": { "turn": 1 } }),
        )
        .expect("open turn");
        call(
            service,
            METHOD_SESSION_FLUSH,
            &serde_json::json!({ "id": id }),
        )
        .expect("flush");
    }

    #[test]
    fn persisted_list_answers_stored_headers_and_empty_deployments() {
        let root = temp_root("persisted-list");
        let mut service = make_service_at(root.path());
        let empty = call(
            &mut service,
            super::METHOD_PERSISTED_LIST,
            &serde_json::json!({}),
        )
        .expect("empty listing");
        assert_eq!(empty["sessions"], serde_json::json!([]));

        store_session(&mut service, "s1");
        let listing = call(
            &mut service,
            super::METHOD_PERSISTED_LIST,
            &serde_json::json!({}),
        )
        .expect("listing");
        let rows = listing["sessions"].as_array().expect("rows");
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0]["header"]["id"], "s1");
        assert_eq!(rows[0]["header"]["cwd"], "/repo");
    }

    #[test]
    fn persisted_cold_read_answers_balanced_log_and_absence() {
        let root = temp_root("persisted-cold");
        let mut service = make_service_at(root.path());
        call(
            &mut service,
            super::METHOD_PERSISTED_COLD_READ,
            &serde_json::json!({ "id": "gone" }),
        )
        .expect("absence");

        store_session(&mut service, "s1");
        let reply = call(
            &mut service,
            super::METHOD_PERSISTED_COLD_READ,
            &serde_json::json!({ "id": "s1" }),
        )
        .expect("cold read");
        let log = &reply["log"];
        assert_eq!(log["header"]["id"], "s1");
        assert_eq!(log["inheritedEventCount"], 0);
        let events = log["events"].as_array().expect("events");
        let types: Vec<&str> = events
            .iter()
            .map(|event| event["type"].as_str().expect("type"))
            .collect();
        assert_eq!(
            types.last().copied(),
            Some("turn/end"),
            "the interrupted closer balances the open turn: {types:?}"
        );
        assert_eq!(types.first().copied(), Some("user/message"));
        assert!(
            log.get("total").is_none(),
            "the legacy {{id}} reply keeps its exact shape"
        );
        assert!(
            log.get("revision").is_none(),
            "the legacy {{id}} reply keeps its exact shape"
        );

        let probe = call(
            &mut service,
            super::METHOD_PERSISTED_COLD_READ,
            &serde_json::json!({ "id": "s1", "includeEvents": false }),
        )
        .expect("cold probe");
        assert_eq!(
            probe["log"]["total"],
            serde_json::json!(events.len() as u64)
        );
        assert_eq!(probe["log"]["events"], serde_json::json!([]));
        assert_eq!(probe["log"]["header"]["id"], "s1");
        let revision = probe["log"]["revision"]
            .as_str()
            .expect("paged cold read reports its artifact revision");
        assert_ne!(revision, "");

        let page = call(
            &mut service,
            super::METHOD_PERSISTED_COLD_READ,
            &serde_json::json!({ "id": "s1", "from": 1, "to": 2 }),
        )
        .expect("cold page");
        let page_events = page["log"]["events"].as_array().expect("page events");
        assert_eq!(page_events.len(), 1);
        assert_eq!(page_events[0]["seq"], events[1]["seq"]);
        assert_eq!(page["log"]["total"], serde_json::json!(events.len() as u64));
        assert_eq!(page["log"]["revision"].as_str(), Some(revision));

        let tail_start = events.len() - 1;
        let tail = call(
            &mut service,
            super::METHOD_PERSISTED_COLD_READ,
            &serde_json::json!({ "id": "s1", "from": tail_start, "to": events.len() }),
        )
        .expect("closer-only cold tail");
        let tail_events = tail["log"]["events"].as_array().expect("tail events");
        assert_eq!(tail_events.len(), 1);
        assert_eq!(tail_events[0]["seq"], events[tail_start]["seq"]);
        assert_eq!(tail["log"]["revision"].as_str(), Some(revision));

        let outside = call(
            &mut service,
            super::METHOD_PERSISTED_COLD_READ,
            &serde_json::json!({ "id": "s1", "from": 0, "to": 99 }),
        )
        .expect_err("out-of-range page refuses");
        assert!(outside.contains("outside the log"), "{outside}");
    }

    /// The cold append persists a log-only event on a stored session and
    /// the value reads back through the cold read: the messageFeedback
    /// write arm's postcondition. A declared plugin-owned type stays
    /// verbatim (`Unknown` retention), an absent id refuses with the
    /// persistence not-found family, and the live claim excludes the
    /// arm until the dispose released it. The fixture log ends closed
    /// (turn/end appended), so the cold read's balanced view and the
    /// raw stored length agree — the dsh cold-read/cold-append seq
    /// base split is invisible.
    #[test]
    fn persisted_cold_append_lands_and_reads_back() {
        let root = temp_root("persisted-cold-append");
        let mut service = make_service_at(root.path());
        service
            .declare_types(&["feedback/message-put".to_owned()])
            .expect("declare");
        let refused = call(
            &mut service,
            super::METHOD_PERSISTED_COLD_APPEND,
            &serde_json::json!({
                "id": "gone", "type": "feedback/message-put",
                "data": { "sessionId": "gone", "item": {} },
            }),
        )
        .expect_err("absent id refuses");
        assert!(refused.contains("not found"), "{refused}");

        store_session(&mut service, "s1");
        call(
            &mut service,
            super::METHOD_SESSION_APPEND,
            &serde_json::json!({ "id": "s1", "type": "turn/end", "data": { "turn": 1, "reason": { "kind": "completed" } } }),
        )
        .expect("close turn");
        call(
            &mut service,
            super::METHOD_SESSION_FLUSH,
            &serde_json::json!({ "id": "s1" }),
        )
        .expect("flush");
        let cold = call(
            &mut service,
            super::METHOD_PERSISTED_COLD_READ,
            &serde_json::json!({ "id": "s1" }),
        )
        .expect("cold read");
        let before = cold["log"]["events"].as_array().expect("events").len();
        // The cold arm takes the same single-writer lease the live owner
        // holds, so the created session's claim refuses first (the dsh
        // claimWrite exclusion) and the append lands after the dispose
        // released it.
        let claimed = call(
            &mut service,
            super::METHOD_PERSISTED_COLD_APPEND,
            &serde_json::json!({
                "id": "s1", "type": "feedback/message-put",
                "data": { "sessionId": "s1", "item": {} },
            }),
        )
        .expect_err("live claim refuses");
        assert!(claimed.contains("already owned"), "{claimed}");
        call(
            &mut service,
            super::METHOD_SESSION_DISPOSE,
            &serde_json::json!({ "id": "s1" }),
        )
        .expect("dispose releases the claim");
        let reply = call(
            &mut service,
            super::METHOD_PERSISTED_COLD_APPEND,
            &serde_json::json!({
                "id": "s1", "type": "feedback/message-put",
                "data": {
                    "sessionId": "s1",
                    "item": { "messageId": "msg-1", "rating": "positive", "version": "v-1" },
                },
            }),
        )
        .expect("cold append");
        assert_eq!(reply["seq"], serde_json::json!(before as u64));

        let reread = call(
            &mut service,
            super::METHOD_PERSISTED_COLD_READ,
            &serde_json::json!({ "id": "s1" }),
        )
        .expect("reread");
        let events = reread["log"]["events"].as_array().expect("events");
        assert_eq!(events.len(), before + 1);
        let last = events.last().expect("appended event");
        assert_eq!(last["type"], serde_json::json!("feedback/message-put"));
        assert_eq!(last["seq"], serde_json::json!(before as u64));
        assert_eq!(
            last["data"]["item"]["messageId"],
            serde_json::json!("msg-1")
        );
    }

    /// The cold append's admission gates: an undeclared event type
    /// refuses at the wire decode (before any lease is taken), and a
    /// surface-eligible type without a marker refuses the log-only gate.
    /// The write-lease exclusion itself is pinned by
    /// [`Self::persisted_cold_append_lands_and_reads_back`] (the claim
    /// refusal against a live session).
    #[test]
    fn persisted_cold_append_refuses_undeclared_and_ungated() {
        let root = temp_root("persisted-cold-append-gates");
        let mut service = make_service_at(root.path());
        store_session(&mut service, "s1");
        call(
            &mut service,
            super::METHOD_SESSION_DISPOSE,
            &serde_json::json!({ "id": "s1" }),
        )
        .expect("dispose releases the claim");

        let undeclared = call(
            &mut service,
            super::METHOD_PERSISTED_COLD_APPEND,
            &serde_json::json!({
                "id": "s1", "type": "feedback/message-delete",
                "data": { "sessionId": "s1", "messageId": "msg-1" },
            }),
        )
        .expect_err("undeclared type refuses");
        assert!(undeclared.contains("unknown event type"), "{undeclared}");

        let surfaced = call(
            &mut service,
            super::METHOD_PERSISTED_COLD_APPEND,
            &serde_json::json!({
                "id": "s1", "type": "user/message",
                "data": user_message("cold write"),
            }),
        )
        .expect_err("surface-eligible type refuses");
        assert!(surfaced.contains("surfaceOp"), "{surfaced}");
    }

    /// The export face answers the canonical JSONL text the backend
    /// reads back: a physical header line (with `type` and the constant
    /// version) plus one line per event, balanced by the interrupted-turn
    /// closer, and the empty object for an absent session.
    #[test]
    fn persisted_export_text_answers_a_readable_log() {
        let root = temp_root("persisted-export");
        let mut service = make_service_at(root.path());
        let absent = call(
            &mut service,
            super::METHOD_PERSISTED_EXPORT_TEXT,
            &serde_json::json!({ "id": "gone" }),
        )
        .expect("absence");
        assert_eq!(absent, serde_json::json!({}));

        store_session(&mut service, "s1");
        let reply = call(
            &mut service,
            super::METHOD_PERSISTED_EXPORT_TEXT,
            &serde_json::json!({ "id": "s1" }),
        )
        .expect("export");
        let text = reply["text"]
            .as_str()
            .expect("the reply carries the log text");
        let lines: Vec<&str> = text.lines().collect();
        assert!(lines.len() >= 2, "header plus events: {text}");
        let header: serde_json::Value = serde_json::from_str(lines[0]).expect("header json");
        assert_eq!(
            header["type"],
            serde_json::json!("session"),
            "the exported header carries the physical discriminant"
        );
        assert_eq!(
            header["version"],
            serde_json::json!(crate::persist::SESSION_FORMAT_VERSION)
        );
        assert_eq!(header["delegationDepth"], serde_json::json!(0));
        assert!(text.ends_with('\n'), "the log ends with a newline");
        // The text is a log the backend reads back: strict scanning
        // recovers the same session and every event line is typed.
        let scan = crate::persist::read::scan_log(
            text.as_bytes(),
            crate::persist::read::Recovery::Strict,
            crate::vocabulary::EventVocabulary::core(),
        )
        .expect("the exported text scans as a stored log");
        assert_eq!(scan.meta.id.as_str(), "s1");
        let last = serde_json::from_str::<serde_json::Value>(lines.last().expect("last"))
            .expect("last line json");
        assert_eq!(
            last["type"],
            serde_json::json!("turn/end"),
            "the closer balances the open turn"
        );
    }

    /// The stored request-header face folds the cold log's last snapshot
    /// and answers the empty object for an absent session (the ACP resume
    /// route preference).
    #[test]
    fn persisted_request_header_folds_the_last_snapshot() {
        let root = temp_root("persisted-req-header");
        let mut service = make_service_at(root.path());
        let absent = call(
            &mut service,
            super::METHOD_PERSISTED_REQUEST_HEADER,
            &serde_json::json!({ "id": "gone" }),
        )
        .expect("absence");
        assert_eq!(absent, serde_json::json!({}));

        call(
            &mut service,
            METHOD_SESSION_CREATE,
            &serde_json::json!({ "id": "s1", "meta": { "cwd": "/repo" } }),
        )
        .expect("create");
        call(
            &mut service,
            METHOD_SESSION_APPEND,
            &serde_json::json!({ "id": "s1", "type": "turn/start", "data": { "turn": 1 } }),
        )
        .expect("open turn");
        for (model, reason) in [("first", "initial"), ("second", "change")] {
            call(
                &mut service,
                METHOD_SESSION_APPEND,
                &serde_json::json!({
                    "id": "s1", "type": "request/header",
                    "data": {
                        "header": { "config": { "provider": "p", "model": model } },
                        "reason": reason
                    }
                }),
            )
            .expect("header");
        }
        call(
            &mut service,
            METHOD_SESSION_FLUSH,
            &serde_json::json!({ "id": "s1" }),
        )
        .expect("flush");

        let reply = call(
            &mut service,
            super::METHOD_PERSISTED_REQUEST_HEADER,
            &serde_json::json!({ "id": "s1" }),
        )
        .expect("persisted header");
        assert_eq!(reply["header"]["config"]["provider"], "p");
        assert_eq!(reply["header"]["config"]["model"], "second");
    }

    #[test]
    fn persisted_cold_read_refuses_unknown_methods_only() {
        let root = temp_root("persisted-bands");
        let mut service = make_service_at(root.path());
        let error = call(&mut service, 1004, &serde_json::json!({}))
            .expect_err("unknown session-persistence method");
        assert_eq!(error, "unknown session-persistence method 1004");
    }
    /// P2-10: on the suffix-sync failure path the create returns a STILL
    /// LIVE, announced session whose detach capability never reached
    /// `service.detaches`; `roll_back_creation` must detach that local
    /// handle so a same-id retry succeeds instead of answering "already
    /// exists" forever (session.md item 10). Reproduces the real failure
    /// shape: `create_with`'s detach is in hand, not in the map.
    #[test]
    fn a_failed_creation_rolls_back_so_a_same_id_retry_succeeds() {
        let root = temp_root("ghost-rollback");
        let mut service = make_service_at(root.path());
        // The failure-path pre-state: create_with returned the detach but
        // the suffix sync (which would insert it) did not run.
        let backend = Arc::clone(&service.backend);
        let handles = Arc::clone(&service.handles);
        let (ghost_id, ghost_detach) = service
            .store
            .create_with(
                Some(SessionId::new("ghost")),
                &crate::store::SessionMeta::default(),
                Vec::new(),
                0,
                |session, inherited| {
                    backend
                        .create(session.header(), inherited)
                        .map(|handle| {
                            lock(&handles).insert(session.header().id.clone(), handle);
                        })
                        .map_err(|error| persistence_text(&error))
                },
            )
            .expect("the half-created session");
        // The rollback (the exact call the sync-failure arm makes).
        service.roll_back_creation(&ghost_id, ghost_detach);
        // The id is free again: a same-id create succeeds.
        let retry = call(
            &mut service,
            METHOD_SESSION_CREATE,
            &serde_json::json!({ "id": "ghost" }),
        )
        .expect("a same-id retry after the rollback succeeds");
        assert_eq!(retry["sessionId"], "ghost");
    }
}
