//! The in-memory session: append-only log, incremental surface fold, the
//! derived-message cache, and the request-header fold (dsh core/session
//! index.ts Session semantics on the typed fr-wire event model).
//!
//! Append-time reentrancy is impossible by construction: `&mut self` serializes
//! every mutation. The event timestamp is an explicit parameter (the clock
//! seam; the host supplies wall time).

#![forbid(unsafe_code)]
use std::collections::HashMap;

use crate::admission::{is_plugin_record_type, validate_event_data};
use crate::error::SessionError;
use crate::log::SessionLog;
use crate::message_projection::built_in_projections;
use crate::surface::{SurfaceFoldResult, apply_plan, plan_event};
use fr_wire::content::{RawObject, TrueOnly};
use fr_wire::event::{
    EndSeedData, EpochHeader, SessionEvent, SessionEventData, SurfaceOp, UnknownEventData,
};
use fr_wire::ids::SessionSeq;
use fr_wire::message::Message;

/// How a constructor seed relates to the caller's intent (the dsh constructor
/// `mode` parameter).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SeedMode {
    /// The seed is the complete intended log (fresh creation, fork, replay):
    /// no lifecycle marker is synthesized.
    Snapshot,
    /// The seed came back from storage (resume/cold read): dsh appends an
    /// ordinary end-seed marker when the log does not already end in one.
    Restore,
}

/// How a surface-eligible event joins the ordered surface.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SurfaceIntent {
    /// How the event joins the surface.
    pub surface_op: SurfaceOp,
    /// Complete set of earlier source-event seqs this event cites.
    pub source_event_seqs: Option<Vec<SessionSeq>>,
}

/// The derived-message cache: projecting surface nodes plus the content
/// generation it was built under.
#[derive(Debug, Default)]
struct DerivedCache {
    generation: u64,
    projecting: Vec<SessionSeq>,
    /// Surface nodes already scanned for projection (dsh `derivedNodes`).
    /// The resume cursor is the consumed NODE count, not the projecting
    /// count: nodes that project to no message (empty assistant/system/
    /// developer carriers) would otherwise be rescanned and re-pushed on
    /// every later append.
    consumed: usize,
}

/// An append-only, event-sourced session over typed events.
#[derive(Debug)]
pub struct Session {
    data: Box<dyn SessionLog>,
    surface: SurfaceFoldResult,
    derived: DerivedCache,
    header_fold: Option<EpochHeader>,
    header_fold_seq: usize,
    inherited_event_count: u64,
    /// The last `request/context` event's data, folded incrementally as the
    /// log grows (the driver reads it once per request assembly; a full-log
    /// scan per step was a measured cost — bug.md R1).
    request_context: Option<fr_wire::event::RequestContextData>,
    request_context_seq: usize,
    /// The tool-history projection, folded once as each event commits (the
    /// read face is then a snapshot clone, never a full-log rescan).
    tool_history: crate::tool_history::ToolHistoryProjection,
}

impl Session {
    /// Creates a session over its event-log backing, validating every
    /// event to the same invariants `append` enforces (contiguity from zero,
    /// admission, surface fold).
    ///
    /// # Errors
    ///
    /// Returns the owning check's message when an event is non-contiguous,
    /// fails admission, or violates the surface fold.
    pub fn from_data(data: Box<dyn SessionLog>) -> Result<Self, SessionError> {
        let mut session = Self {
            data,
            surface: SurfaceFoldResult::default(),
            derived: DerivedCache::default(),
            header_fold: None,
            header_fold_seq: 0,
            inherited_event_count: 0,
            request_context: None,
            request_context_seq: 0,
            tool_history: crate::tool_history::ToolHistoryProjection::default(),
        };
        session.inherited_event_count = session.data.inherited_event_count();
        session.replay_surface()?;
        Ok(session)
    }

    /// Creates an empty session with the supplied header (the in-memory
    /// constructor used by tests and detached sessions).
    #[must_use]
    pub fn new(header: fr_wire::event::SessionHeader) -> Self {
        Self {
            data: Box::new(VecLog {
                data_id: next_log_id(),
                header,
                events: Vec::new(),
                inherited_event_count: 0,
            }),
            surface: SurfaceFoldResult::default(),
            derived: DerivedCache::default(),
            header_fold: None,
            header_fold_seq: 0,
            inherited_event_count: 0,
            request_context: None,
            request_context_seq: 0,
            tool_history: crate::tool_history::ToolHistoryProjection::default(),
        }
    }

    /// Replays a seed (replay or fork history) into a session, validating
    /// every event to the same invariants `append` enforces (dsh constructor
    /// seed contract: contiguity from zero, admission, surface fold).
    ///
    /// # Errors
    ///
    /// Returns the owning check's message when a seed event is
    /// non-contiguous, fails admission, or violates the surface fold.
    pub fn from_seed(
        header: fr_wire::event::SessionHeader,
        seed: Vec<SessionEvent>,
    ) -> Result<Self, SessionError> {
        Self::from_seed_parts(header, seed, 0)
    }

    /// Like [`Self::from_seed`], also recording the fork-inherited prefix
    /// length (dsh `inheritedEventCount`: the tagged end-seed seq of a fork
    /// seed; zero for fresh or fully-restored sessions).
    ///
    /// This is the dsh constructor's `snapshot` mode: the seed is the
    /// caller's complete intent, so no marker is synthesized.
    ///
    /// # Errors
    ///
    /// Same contract as [`Self::from_seed`].
    pub fn from_seed_parts(
        header: fr_wire::event::SessionHeader,
        seed: Vec<SessionEvent>,
        inherited_event_count: u64,
    ) -> Result<Self, SessionError> {
        Self::from_seed_mode(header, seed, inherited_event_count, SeedMode::Snapshot)
    }

    /// The dsh constructor with an explicit seed mode.
    ///
    /// `seed` non-empty in [`SeedMode::Restore`] is the dsh `fromRestore`
    /// shape (a log read back from storage): unless the log already ends in a
    /// `session/end-seed`, the constructor appends the ordinary
    /// newline-then-`{}` marker (index.ts:696-697). That marker is what the
    /// compaction stale-owner check reads — `latest_end_seed_seq >
    /// unmatched_start_seq` proves a later constructor boundary owns the
    /// unfinished region — and what the permission-preset fold reads to stop
    /// treating a resumed session as brand new.
    ///
    /// # Errors
    ///
    /// Same contract as [`Self::from_seed`].
    pub fn from_seed_mode(
        header: fr_wire::event::SessionHeader,
        seed: Vec<SessionEvent>,
        inherited_event_count: u64,
        mode: SeedMode,
    ) -> Result<Self, SessionError> {
        let log = check_session_log(header, seed, inherited_event_count, mode)?;
        let data = VecLog {
            data_id: next_log_id(),
            header: log.header,
            events: log.events,
            inherited_event_count: log.inherited_event_count,
        };
        Self::from_data(Box::new(data))
    }

    /// Replays the surface fold and incremental folds over the data's
    /// events (the constructor's validation pass).
    fn replay_surface(&mut self) -> Result<(), SessionError> {
        let events = self.data.events().to_vec();
        for (index, event) in events.iter().enumerate() {
            let expected = index as u64;
            if event.seq.get() != expected {
                return Err(SessionError::Other(format!(
                    "seed event at index {expected} has seq {} (expected {expected}); seed must be contiguous from 0",
                    event.seq.get()
                )));
            }
            validate_event_data(event)?;
            self.fold_in(event)?;
        }
        Ok(())
    }

    /// Refuses an append on read-only data before any fold state changes.
    fn ensure_writable(&self) -> Result<(), SessionError> {
        if self.data.is_writable() {
            Ok(())
        } else {
            Err(SessionError::Other(format!(
                "SESSION_DATA_READONLY: session \"{}\" data is read-only",
                self.data.header().id
            )))
        }
    }

    /// Folds one already-admitted event into the incremental surface state
    /// (validate-then-apply; a failed plan never mutates the fold).
    fn fold_in(&mut self, event: &SessionEvent) -> Result<(), SessionError> {
        let plan = plan_event(
            &self.surface,
            event,
            self.data.events(),
            built_in_projections(),
        )?;
        if let Some(replacement) = apply_plan(&mut self.surface, event, plan) {
            self.surface.replacements.push(replacement);
        }
        self.tool_history.apply(event);
        Ok(())
    }
}

impl Session {
    /// Appends one surface-eligible event with its surface intent.
    ///
    /// # Errors
    ///
    /// Returns the owning check's message when the payload is not
    /// surface-eligible, fails admission, or violates the surface fold.
    pub fn append_surface(
        &mut self,
        time: i64,
        data: SessionEventData,
        intent: SurfaceIntent,
    ) -> Result<(), SessionError> {
        self.ensure_writable()?;
        let event = SessionEvent {
            seq: SessionSeq::new(self.data.seq())
                .map_err(|e| SessionError::Other(e.to_string()))?,
            time,
            data,
            ignorable: None,
            surface_op: Some(intent.surface_op),
            source_event_seqs: intent.source_event_seqs,
        };
        if !crate::surface::is_surface_eligible(&event) {
            return Err(SessionError::Other(format!(
                "session event \"{}\" is not surface-eligible and cannot carry surfaceOp",
                event.event_type()
            )));
        }
        validate_event_data(&event)?;
        self.fold_in(&event)?;
        self.data.append(std::slice::from_ref(&event))?;
        Ok(())
    }

    /// Appends one log-only event (turn/step boundaries, attempts,
    /// `request/header`, and the like). Log-only events carry no surface
    /// metadata.
    ///
    /// # Errors
    ///
    /// Returns the owning check's message when the payload fails admission
    /// or the surface fold rejects the event's metadata.
    pub fn append_log_only(
        &mut self,
        time: i64,
        data: SessionEventData,
    ) -> Result<(), SessionError> {
        self.ensure_writable()?;
        let event = SessionEvent {
            seq: SessionSeq::new(self.data.seq())
                .map_err(|e| SessionError::Other(e.to_string()))?,
            time,
            data,
            ignorable: None,
            surface_op: None,
            source_event_seqs: None,
        };
        if crate::surface::is_surface_eligible(&event) {
            return Err(SessionError::Other(format!(
                "session event \"{}\" is surface-eligible and requires a surfaceOp marker",
                event.event_type()
            )));
        }
        validate_event_data(&event)?;
        self.fold_in(&event)?;
        self.data.append(std::slice::from_ref(&event))?;
        Ok(())
    }
    /// Appends log-only rows under one store append. Any failed validation or
    /// fold rejects the whole batch before the log changes.
    ///
    /// # Errors
    /// Returns the first event's owning-surface validation failure without committing a suffix.
    pub fn append_log_only_batch(
        &mut self,
        time: i64,
        rows: Vec<SessionEventData>,
    ) -> Result<Vec<SessionEvent>, SessionError> {
        self.ensure_writable()?;
        let mut events = Vec::with_capacity(rows.len());
        for data in rows {
            let event = SessionEvent {
                seq: SessionSeq::new(self.data.seq() + events.len() as u64)
                    .map_err(|error| SessionError::Other(error.to_string()))?,
                time,
                data,
                ignorable: None,
                surface_op: None,
                source_event_seqs: None,
            };
            if crate::surface::is_surface_eligible(&event) {
                return Err(SessionError::Other(format!(
                    "session event \"{}\" is surface-eligible and requires a surfaceOp marker",
                    event.event_type()
                )));
            }
            validate_event_data(&event)?;
            self.fold_in(&event)?;
            events.push(event);
        }
        self.data.append(&events)?;
        Ok(events)
    }

    /// Commits one experimental plugin record: an event marked `ignorable`
    /// whose type follows the `plugin:` grammar (PRD 7.1, Q33A). A reader
    /// that does not recognize the type retains and skips the record; it
    /// never enters the model-visible surface.
    ///
    /// # Errors
    ///
    /// Returns an error when the type is outside the plugin-record grammar
    /// or the payload is not valid JSON (it arrives pre-parsed here).
    pub fn append_record(
        &mut self,
        time: i64,
        type_name: &str,
        data: serde_json::Value,
    ) -> Result<(), SessionError> {
        self.ensure_writable()?;
        if !is_plugin_record_type(type_name) {
            return Err(SessionError::Other(format!(
                "plugin record type \"{type_name}\" must be \"plugin:\" followed by lowercase slash-separated segments"
            )));
        }
        let serde_json::Value::Object(object) = data else {
            return Err(SessionError::Other(
                "plugin record data must be a JSON object".to_owned(),
            ));
        };
        let event = SessionEvent {
            seq: SessionSeq::new(self.data.seq())
                .map_err(|e| SessionError::Other(e.to_string()))?,
            time,
            data: SessionEventData::Unknown(UnknownEventData {
                type_name: type_name.to_owned(),
                data: object,
            }),
            ignorable: Some(TrueOnly),
            surface_op: None,
            source_event_seqs: None,
        };
        self.fold_in(&event)?;
        self.data.append(std::slice::from_ref(&event))?;
        Ok(())
    }
}

impl Session {
    /// The event count; also the next event's sequence number.
    #[must_use]
    pub fn seq(&self) -> u64 {
        self.data.seq()
    }

    /// The immutable event stored at one exact sequence number.
    #[must_use]
    pub fn event_at(&self, seq: u64) -> Option<&SessionEvent> {
        self.data.event_at(seq)
    }

    /// The full committed log, in order.
    #[must_use]
    pub fn events(&self) -> &[SessionEvent] {
        self.data.events()
    }

    /// The session's durable header.
    #[must_use]
    pub fn header(&self) -> &fr_wire::event::SessionHeader {
        self.data.header()
    }

    /// The current surface event sequences in model-visible order.
    #[must_use]
    pub fn surface_nodes(&self) -> &[SessionSeq] {
        &self.surface.nodes
    }

    /// The surface content generation counter (the dsh
    /// `session.surfaceGeneration` read: it bumps on every committed
    /// surface mutation, so a consumer can detect surface changes).
    #[must_use]
    pub const fn content_generation(&self) -> u64 {
        self.surface.content_generation
    }

    /// The number of leading events inherited from a fork parent.
    #[must_use]
    pub const fn inherited_event_count(&self) -> u64 {
        self.inherited_event_count
    }

    /// Derives the LLM message history by walking the ordered surface.
    ///
    /// Cached: a pure tail growth costs only the new nodes; a replacement
    /// (content-generation change) rebuilds the projecting list from every
    /// node. Empty-content system/developer/assistant nodes project to no
    /// message; an empty assistant (a max-tokens step's usage carrier) must
    /// not inject a content-less turn into the provider transcript.
    #[must_use]
    pub fn derive_messages(&mut self) -> Vec<&Message> {
        if self.surface.content_generation != self.derived.generation {
            self.derived.projecting.clear();
            self.derived.consumed = 0;
            self.derived.generation = self.surface.content_generation;
        }
        let start = self.derived.consumed;
        for &seq_value in self.surface.nodes.get(start..).unwrap_or_default() {
            if self.projects_message(seq_value) {
                self.derived.projecting.push(seq_value);
            }
        }
        self.derived.consumed = self.surface.nodes.len();
        self.derived
            .projecting
            .iter()
            .filter_map(|node| {
                let event = self.data.event_at(node.get())?;
                derive_event_message_with(event, Some(&self.surface.projected_messages))
            })
            .collect()
    }

    fn projects_message(&self, seq_value: SessionSeq) -> bool {
        self.data
            .event_at(seq_value.get())
            .and_then(|event| {
                derive_event_message_with(event, Some(&self.surface.projected_messages))
            })
            .is_some()
    }

    /// The [`EpochHeader`] in force after the log's last header event, or
    /// `None` before the first `request/header`. Incremental: each header
    /// event folds once (last snapshot wins).
    pub fn request_header_ref(&mut self) -> Option<&EpochHeader> {
        if self.header_fold_seq < usize::try_from(self.data.seq()).unwrap_or(usize::MAX) {
            for event in &self.data.events()[self.header_fold_seq..] {
                if let SessionEventData::RequestHeader(data) = &event.data {
                    self.header_fold = Some(canonical_header(&data.header));
                }
            }
            self.header_fold_seq = usize::try_from(self.data.seq()).unwrap_or(usize::MAX);
        }
        self.header_fold.as_ref()
    }

    /// Owned convenience twin of [`Self::request_header_ref`].
    pub fn request_header(&mut self) -> Option<EpochHeader> {
        self.request_header_ref().cloned()
    }

    /// The last `request/context` data, or `None` before any such event.
    /// Incremental: each `request/context` folds once as the log grows (the
    /// driver compares it per request assembly; a full-log scan per step was
    /// a measured cost — bug.md R1).
    pub fn request_context(&mut self) -> Option<&fr_wire::event::RequestContextData> {
        if self.request_context_seq < usize::try_from(self.data.seq()).unwrap_or(usize::MAX) {
            for event in &self.data.events()[self.request_context_seq..] {
                if let SessionEventData::RequestContext(data) = &event.data {
                    self.request_context = Some(data.clone());
                }
            }
            self.request_context_seq = usize::try_from(self.data.seq()).unwrap_or(usize::MAX);
        }
        self.request_context.as_ref()
    }

    /// The tool declaration history snapshot, folded incrementally as the
    /// log grew (the driver reads it once per request assembly).
    #[must_use]
    pub fn tool_history(&self) -> fr_wire::call_config::ToolHistory {
        self.tool_history.snapshot()
    }

    /// Borrowed tool-history snapshot for the service encoder; the stable
    /// case avoids cloning the full tool declaration list.
    #[must_use]
    pub fn tool_history_snapshot(&self) -> std::borrow::Cow<'_, fr_wire::call_config::ToolHistory> {
        self.tool_history.snapshot_cow()
    }

    /// Every surviving surface node in surface order, as `(seq, event)`
    /// pairs. Borrowed from the current surface fold, so the caller pays no
    /// log copy; the caller filters by event kind (the system-nodes arm keeps
    /// only `SystemMessage`).
    #[must_use]
    pub fn surface_events(&self) -> Vec<(SessionSeq, &SessionEvent)> {
        self.surface
            .nodes
            .iter()
            .filter_map(|seq| {
                let event = self.data.event_at(seq.get())?;
                Some((*seq, event))
            })
            .collect()
    }
}

/// The validated result of [`check_session_log`]: the header, the complete
/// event log (with the restore marker appended when the mode requires one),
/// and the exact inherited cut.
#[derive(Debug, Clone)]
pub struct CheckSessionLogResult {
    /// The validated header.
    pub header: fr_wire::event::SessionHeader,
    /// The validated events, contiguous from seq 0.
    pub events: Vec<SessionEvent>,
    /// The exact inherited prefix length.
    pub inherited_event_count: u64,
}

/// Validates a header and seed without constructing a Session (dsh
/// `checkSessionLog`): contiguity from zero, admission, surface fold, the
/// inherited-cut invariants, and the restore marker.
///
/// # Errors
///
/// Returns the owning check's message when any invariant fails.
pub fn check_session_log(
    header: fr_wire::event::SessionHeader,
    mut events: Vec<SessionEvent>,
    inherited_event_count: u64,
    mode: SeedMode,
) -> Result<CheckSessionLogResult, SessionError> {
    for (index, event) in events.iter().enumerate() {
        let expected = index as u64;
        if event.seq.get() != expected {
            return Err(SessionError::Other(format!(
                "seed event at index {expected} has seq {} (expected {expected}); seed must be contiguous from 0",
                event.seq.get()
            )));
        }
        validate_event_data(event)?;
    }
    // Surface replay over the seed (validate-then-apply; a failed plan never
    // mutates the fold).
    let mut surface = SurfaceFoldResult::default();
    for event in &events {
        let plan = plan_event(&surface, event, &events, built_in_projections())?;
        if let Some(replacement) = apply_plan(&mut surface, event, plan) {
            surface.replacements.push(replacement);
        }
    }
    if !header.is_seeded && inherited_event_count != 0 {
        return Err(SessionError::Other(
            "unseeded session inherited event count must be 0".to_owned(),
        ));
    }
    if inherited_event_count > events.len() as u64 {
        return Err(SessionError::Other(
            "session inherited event count exceeds its event log".to_owned(),
        ));
    }
    let marked_cut = events
        .get(usize::try_from(inherited_event_count).unwrap_or(usize::MAX))
        .is_some_and(|event| {
            matches!(&event.data, SessionEventData::SessionEndSeed(data) if data.inherited.is_some())
        });
    if header.is_seeded && inherited_event_count != events.len() as u64 && !marked_cut {
        return Err(SessionError::Other(
            "seeded session constructor seed must equal its inherited prefix or mark its inherited cut"
                .to_owned(),
        ));
    }
    if marked_cut {
        let cut = usize::try_from(inherited_event_count).unwrap_or(usize::MAX);
        if events[cut + 1..].iter().any(|event| {
            matches!(&event.data, SessionEventData::SessionEndSeed(data) if data.inherited.is_some())
        }) {
            return Err(SessionError::Other(
                "session inherited event count must identify the final inherited marker".to_owned(),
            ));
        }
    }
    if mode == SeedMode::Restore && !events.is_empty() {
        let ends_with_marker = events
            .last()
            .is_some_and(|event| matches!(event.data, SessionEventData::SessionEndSeed(_)));
        if !ends_with_marker {
            let time = events.last().map_or(0, |event| event.time);
            let seq = SessionSeq::new(events.len() as u64)
                .map_err(|error| SessionError::Other(error.to_string()))?;
            events.push(SessionEvent {
                seq,
                time,
                data: SessionEventData::SessionEndSeed(EndSeedData {
                    inherited: None,
                    extra: RawObject::new(),
                }),
                ignorable: None,
                surface_op: None,
                source_event_seqs: None,
            });
        }
    }
    Ok(CheckSessionLogResult {
        header,
        events,
        inherited_event_count,
    })
}

/// The minimal in-memory log backing a detached or seeded Session.
#[derive(Debug)]
struct VecLog {
    data_id: u64,
    header: fr_wire::event::SessionHeader,
    events: Vec<SessionEvent>,
    inherited_event_count: u64,
}

fn next_log_id() -> u64 {
    static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
    NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
}

impl SessionLog for VecLog {
    fn log_id(&self) -> u64 {
        self.data_id
    }

    fn header(&self) -> &fr_wire::event::SessionHeader {
        &self.header
    }

    fn inherited_event_count(&self) -> u64 {
        self.inherited_event_count
    }

    fn seq(&self) -> u64 {
        self.events.len() as u64
    }

    fn events(&self) -> &[SessionEvent] {
        &self.events
    }

    fn append(&mut self, events: &[SessionEvent]) -> Result<(), SessionError> {
        self.events.extend(events.iter().cloned());
        Ok(())
    }

    fn flush(&mut self) -> Result<(), SessionError> {
        Ok(())
    }

    fn close(&mut self) -> Result<(), SessionError> {
        Ok(())
    }
}

/// Projects one event to the message it contributes to derived history,
/// or `None` when it produces none.
///
/// The dsh `deriveEventMessage` import shape: the token-meter folds
/// price the exact derived messages cross-plugin.
#[must_use]
pub fn derive_event_message(event: &SessionEvent) -> Option<&Message> {
    derive_event_message_with(
        event,
        None::<&std::collections::HashMap<SessionSeq, Message>>,
    )
}

/// Projects one event with the committed message projections applied
/// (the dsh `deriveEventMessage(event, projectedMessages)` shape).
///
/// A projected value for the event's seq wins, else the event's own
/// derivation answers.
#[must_use]
pub fn derive_event_message_with<'a, S: std::hash::BuildHasher>(
    event: &'a SessionEvent,
    projected: Option<&'a HashMap<SessionSeq, Message, S>>,
) -> Option<&'a Message> {
    if let Some(projected) = projected
        && let Some(message) = projected.get(&event.seq)
    {
        return Some(message);
    }
    match &event.data {
        SessionEventData::UserMessage(message) => Some(message),
        SessionEventData::SystemMessage(data) => non_empty(&data.message),
        SessionEventData::DeveloperMessage(data) => non_empty(&data.message),
        SessionEventData::AssistantMessage(data) => non_empty(&data.message),
        SessionEventData::ToolResult(data) => Some(&data.message),
        _ => None,
    }
}

fn non_empty(message: &Message) -> Option<&Message> {
    let known = match message {
        Message::Known(known) => known,
        Message::Other(_) => return Some(message),
    };
    if known.content().is_empty() {
        None
    } else {
        Some(message)
    }
}

/// Normalizes a header to canonical form: empty tool lists and empty
/// adapter-default markers become absent fields.
#[must_use]
pub fn canonical_header(header: &EpochHeader) -> EpochHeader {
    let adapter_defaults = header
        .adapter_defaults
        .filter(|defaults| defaults.reasoning_effort.is_some() || defaults.max_tokens.is_some());
    let tools = header.tools.as_ref().and_then(|tools| {
        if tools.is_empty() {
            None
        } else {
            Some(tools.clone())
        }
    });
    EpochHeader {
        config: header.config.clone(),
        adapter_defaults,
        tools,
    }
}

/// Field-wise equality over canonical headers (the dsh `headerEquals`,
/// core/session/src/request-header.ts:43-52).
///
/// Config, adapter defaults, and tool schemas compare in order; a tool
/// schema compares through its exact wire JSON, so a key-order-only
/// difference is unequal (dsh `JSON.stringify` semantics). Canonical
/// absent and empty tool lists are equivalent.
#[must_use]
pub fn header_equals(a: &EpochHeader, b: &EpochHeader) -> bool {
    if !call_config_equal(&a.config, &b.config) {
        return false;
    }
    let defaults_equal = match (&a.adapter_defaults, &b.adapter_defaults) {
        (None, None) => true,
        (Some(left), Some(right)) => {
            left.reasoning_effort == right.reasoning_effort && left.max_tokens == right.max_tokens
        }
        _ => false,
    };
    if !defaults_equal {
        return false;
    }
    let empty: [fr_wire::call_config::ToolSchema; 0] = [];
    let at = a.tools.as_deref().unwrap_or(&empty);
    let bt = b.tools.as_deref().unwrap_or(&empty);
    tool_lists_equal(at, bt)
}

/// The dsh `toolsChanged` comparison: the logged tool list canonicalized
/// against the freshly assembled schemas, without cloning the whole header.
#[must_use]
pub fn header_tools_equal(
    logged: Option<&[fr_wire::call_config::ToolSchema]>,
    candidate: &[fr_wire::call_config::ToolSchema],
) -> bool {
    tool_lists_equal(logged.unwrap_or(&[]), candidate)
}

/// Tool schemas compare in order by exact wire JSON, so a key-order-only
/// parameter difference still counts as a change (dsh `JSON.stringify`).
fn tool_lists_equal(
    left: &[fr_wire::call_config::ToolSchema],
    right: &[fr_wire::call_config::ToolSchema],
) -> bool {
    if left.len() != right.len() {
        return false;
    }
    // Reuse two scratch buffers across the tool list instead of allocating a
    // fresh String per schema pair on every step's header comparison.
    let mut left_json = Vec::new();
    let mut right_json = Vec::new();
    left.iter().zip(right.iter()).all(|(left, right)| {
        left_json.clear();
        right_json.clear();
        serde_json::to_writer(&mut left_json, left).is_ok()
            && serde_json::to_writer(&mut right_json, right).is_ok()
            && left_json == right_json
    })
}

/// Compare optional envelopes so a headerless estimate can track later
/// surface deltas (the dsh `optionalHeaderEquals`).
#[must_use]
pub fn optional_header_equals(left: Option<&EpochHeader>, right: Option<&EpochHeader>) -> bool {
    match (left, right) {
        (None, None) => true,
        (Some(left), Some(right)) => header_equals(left, right),
        _ => false,
    }
}

/// The dsh `callConfigEquals`: provider, model, and the four control
/// fields (the `LlmCallConfig` face without the agent-loop mark).
fn call_config_equal(
    a: &fr_wire::call_config::CallConfig,
    b: &fr_wire::call_config::CallConfig,
) -> bool {
    a.provider == b.provider
        && a.model == b.model
        && a.controls.reasoning_effort == b.controls.reasoning_effort
        && a.controls.temperature == b.controls.temperature
        && a.controls.max_tokens == b.controls.max_tokens
        && a.controls.stop == b.controls.stop
}

#[cfg(test)]
mod tests;
