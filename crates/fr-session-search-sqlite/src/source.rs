//! Index source over the `session-persistence` service (dsh
//! `session-search-sqlite/source-persistence.ts` 1:1).
//!
//! Live sessions of this process are indexed from their events as they are
//! appended; other sessions are read through the persistence service when
//! their revision changes. The source is synchronous: each `update` runs one
//! bounded slice, and queries answer from the part of the index built so far
//! while reporting `complete: false`.

use std::collections::{HashMap, HashSet};
use std::time::{Duration, Instant};

use fr_wire::event::SessionEvent;
use fr_wire::header::SessionHeader;
use fr_wire::session_search::{SessionSearchError, SessionSearchErrorCode};
use rusqlite::Connection;
use serde_json::Value;
use sha2::{Digest, Sha256};

use crate::database::{process_runs, transaction};
use crate::extract::{ExtractionConfig, extract_event_fields, indexed_event_types};
use crate::sql;
use crate::text::TextFolder;
use crate::writer::{IndexPath, IndexWriter};

/// Exclusive end of a session's own history.
const OPEN_END: i64 = i64::MAX;

/// One stored session's header and revision (dsh
/// `SessionPersistenceSnapshot`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SessionSnapshot {
    /// The stored header.
    pub header: SessionHeader,
    /// The persistence revision token.
    pub revision: String,
}

/// One stored session's full log (dsh `handle.read()`).
#[derive(Debug, Clone)]
pub struct SessionRead {
    /// The stored header.
    pub header: SessionHeader,
    /// Number of inherited events at the fork cut.
    pub inherited_event_count: u64,
    /// The stored events.
    pub events: Vec<SessionEvent>,
    /// The persistence revision token.
    pub revision: String,
}

/// The persistence seam the source reads through.
pub trait PersistenceWire: Send + Sync {
    /// Lists every stored session with its revision.
    ///
    /// # Errors
    ///
    /// The persistence service failure text.
    fn list(&self) -> Result<Vec<SessionSnapshot>, String>;
    /// Reads one stored session's header and revision.
    ///
    /// # Errors
    ///
    /// The persistence service failure text.
    fn stat(&self, id: &str) -> Result<Option<SessionSnapshot>, String>;
    /// Reads one stored session's full log.
    ///
    /// # Errors
    ///
    /// The persistence service failure text.
    fn read(&self, id: &str) -> Result<Option<SessionRead>, String>;
    /// Reads the store identity used to key the default index path.
    ///
    /// # Errors
    ///
    /// The persistence service failure text.
    fn persistence_id(&self) -> Result<Option<String>, String>;
}

/// Pacing and buffering configuration of the source.
#[derive(Debug, Clone, Copy)]
pub struct SourceConfig {
    /// Minimum time between full listings after the first.
    pub refresh_interval_ms: u64,
    /// Shorter minimum interval while a caller actively searches (`0`
    /// disables opportunistic active-search scans).
    pub active_search_refresh_ms: u64,
    /// Sessions one build slice reads before yielding.
    pub build_sessions: usize,
    /// Milliseconds of indexing after which one build slice stops.
    pub build_slice_ms: u64,
    /// Searchable live events one session buffers before falling back to
    /// persistence reads.
    pub max_live_buffer_events: usize,
}

/// What an update of the index left outstanding (dsh `IndexProgress`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct IndexProgress {
    /// Whether nothing more can be indexed now.
    pub idle: bool,
    /// Whether the index covers the whole stored history of every stored
    /// session.
    pub complete: bool,
    /// Incomplete coverage progress (`indexing`/`settled`/`failed`).
    pub progress: Option<(String, Option<(u64, u64)>)>,
}

/// Events of one live session received since the last flush.
#[derive(Debug, Default, Clone)]
struct LiveBuffer {
    /// First sequence the buffer covers, or `None` when nothing waits.
    first: Option<u64>,
    /// Last flush found a gap only persistence can fill.
    waiting: bool,
    /// Sequence of the last event received, or `None` before the first.
    through: Option<u64>,
    /// Received events that carry searchable text.
    events: Vec<IndexedEvent>,
}

/// One event reduced to the fields the index reads.
#[derive(Debug, Clone)]
pub struct IndexedEvent {
    /// Event sequence.
    pub seq: u64,
    /// Event type word.
    pub event_type: String,
    /// Event timestamp in epoch milliseconds.
    pub time: i64,
    /// Decoded event data payload.
    pub data: Value,
}

impl IndexedEvent {
    /// Reduces one typed session event to its index fields.
    #[must_use]
    pub fn from_session_event(event: &SessionEvent) -> Self {
        Self {
            seq: event.seq.get(),
            event_type: event.event_type().to_owned(),
            time: event.time,
            data: serde_json::to_value(&event.data).unwrap_or(Value::Null),
        }
    }
}

/// A stored log read once and indexed in part.
#[derive(Debug)]
struct PartialRead {
    id: String,
    revision: String,
    inherited: u64,
    events: Vec<IndexedEvent>,
    through: usize,
    hash: Sha256,
}

/// Indexing time one update may still spend.
#[derive(Debug, Clone, Copy)]
struct SliceBudget {
    ms: u64,
    spent: bool,
}

/// The state row of one indexed session.
#[derive(Debug, Clone)]
struct StateRow {
    session_key: i64,
    revision: Option<String>,
    stored_count: usize,
    prefix_hash: String,
    header_hash: String,
    indexed_count: usize,
    inherited: usize,
    live_writer: Option<String>,
}

/// One stored log read's inputs for the index transaction.
struct ReadInput<'a> {
    header: &'a SessionHeader,
    revision: &'a str,
    inherited: u64,
    events: &'a [IndexedEvent],
    kept_through: Option<usize>,
    kept_hash: Option<Sha256>,
}

/// Indexes sessions read through the persistence wire and live session
/// events.
pub struct PersistenceSource {
    extraction: ExtractionConfig,
    config: SourceConfig,
    indexed_types: HashSet<String>,
    live: HashMap<String, LiveBuffer>,
    dirty: HashMap<String, LiveBuffer>,
    dropped: HashSet<String>,
    unstored: HashSet<String>,
    failed: HashMap<String, String>,
    known: HashSet<String>,
    outstanding: HashSet<String>,
    read_during_listing: HashMap<String, bool>,
    instance: String,
    listed_at: Option<Instant>,
    listing_failed: bool,
    pending: Vec<SessionSnapshot>,
    partial: Option<PartialRead>,
    warn: Box<dyn Fn(&str) + Send + Sync>,
}

impl std::fmt::Debug for PersistenceSource {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("PersistenceSource")
            .field("known", &self.known.len())
            .field("pending", &self.pending.len())
            .field("dirty", &self.dirty.len())
            .finish_non_exhaustive()
    }
}

impl PersistenceSource {
    /// Builds a source over the extraction and pacing configuration.
    #[must_use]
    pub fn new(
        extraction: ExtractionConfig,
        config: SourceConfig,
        warn: Box<dyn Fn(&str) + Send + Sync>,
    ) -> Self {
        let indexed_types = indexed_event_types(&extraction)
            .into_iter()
            .map(str::to_owned)
            .collect();
        let instance = format!(
            "{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map_or(0, |elapsed| elapsed.as_nanos())
        );
        Self {
            extraction,
            config,
            indexed_types,
            live: HashMap::new(),
            dirty: HashMap::new(),
            dropped: HashSet::new(),
            unstored: HashSet::new(),
            failed: HashMap::new(),
            known: HashSet::new(),
            outstanding: HashSet::new(),
            read_during_listing: HashMap::new(),
            instance,
            listed_at: None,
            listing_failed: false,
            pending: Vec::new(),
            partial: None,
            warn,
        }
    }

    /// The instance identity recorded on live progress and in `writers`.
    #[must_use]
    pub fn instance(&self) -> &str {
        &self.instance
    }

    /// Resets the per-index state when a new index connection is bound.
    pub fn attach(&mut self) {
        self.listed_at = None;
        self.listing_failed = false;
        self.pending.clear();
        self.partial = None;
        self.known.clear();
        self.outstanding.clear();
        self.failed.clear();
        self.unstored.clear();
    }

    /// Records a newly announced session that already carries seed or fork
    /// history so the next update indexes it by point `stat`.
    pub fn created(&mut self, session_id: &str, seq: u64) {
        if self.unstored.contains(session_id) || seq == 0 {
            return;
        }
        self.dropped.insert(session_id.to_owned());
    }

    /// Records durable persistence writes, restorations, or removals so
    /// non-live sessions reconcile by point `stat`.
    pub fn flushed(&mut self, session_ids: &[String]) {
        for id in session_ids {
            self.unstored.remove(id);
            if !self.live.contains_key(id) {
                self.dropped.insert(id.clone());
            }
        }
    }

    /// Buffers one appended live event.
    pub fn observe(&mut self, session_id: &str, event: IndexedEvent) {
        if self.unstored.contains(session_id) {
            return;
        }
        self.dropped.remove(session_id);
        let buffer = self.live.entry(session_id.to_owned()).or_default();
        if buffer.first.is_none()
            || buffer
                .through
                .is_none_or(|through| event.seq != through + 1)
        {
            buffer.first = Some(event.seq);
            buffer.events.clear();
        }
        buffer.waiting = false;
        let seq = event.seq;
        buffer.through = Some(seq);
        if self.indexed_types.contains(&event.event_type) {
            buffer.events.push(event);
        }
        if buffer.events.len() > self.config.max_live_buffer_events {
            buffer.events.clear();
            buffer.first = Some(seq + 1);
        }
        let snapshot = LiveBuffer {
            first: buffer.first,
            waiting: buffer.waiting,
            through: buffer.through,
            events: buffer.events.clone(),
        };
        self.dirty.insert(session_id.to_owned(), snapshot);
    }

    /// Drops a disposed live session's buffer and queues a point `stat`
    /// reconciliation on the next update.
    pub fn disposed(&mut self, session_id: &str) {
        self.dirty.remove(session_id);
        if self.live.remove(session_id).is_some() {
            self.dropped.insert(session_id.to_owned());
        }
    }

    /// Indexes one bounded slice of the outstanding work, newest sessions
    /// first.
    ///
    /// # Errors
    ///
    /// `SESSION_SEARCH_SOURCE_UNAVAILABLE` when the store cannot be read.
    pub fn update(
        &mut self,
        wire: &dyn PersistenceWire,
        conn: &Connection,
        folder: &TextFolder,
        compress_from_bytes: usize,
        stopped: &dyn Fn() -> bool,
        active_search: bool,
    ) -> Result<IndexProgress, SessionSearchError> {
        let mut budget = SliceBudget {
            ms: self.config.build_slice_ms,
            spent: false,
        };
        self.flush(wire, conn, folder, compress_from_bytes, stopped)?;
        self.read_dropped(
            wire,
            conn,
            folder,
            compress_from_bytes,
            stopped,
            &mut budget,
        )?;
        let interval = if active_search
            && self.config.active_search_refresh_ms > 0
            && !self.has_pending_work()
        {
            self.config
                .refresh_interval_ms
                .min(self.config.active_search_refresh_ms)
        } else {
            self.config.refresh_interval_ms
        };
        let due = self
            .listed_at
            .is_none_or(|listed| listed.elapsed() >= Duration::from_millis(interval));
        if due {
            self.list(wire, conn, folder, compress_from_bytes)?;
        }
        self.build_slice(
            wire,
            conn,
            folder,
            compress_from_bytes,
            stopped,
            &mut budget,
        )?;
        let buffers: Vec<&LiveBuffer> = self.dirty.values().collect();
        let idle = !stopped()
            && !self.has_pending_work()
            && self.dropped.is_empty()
            && buffers.iter().all(|buffer| buffer.waiting);
        let complete = idle && !self.listing_failed && self.failed.is_empty() && buffers.is_empty();
        if complete {
            return Ok(IndexProgress {
                idle,
                complete,
                progress: None,
            });
        }
        if self.listing_failed {
            return Ok(IndexProgress {
                idle,
                complete,
                progress: Some(("failed".to_owned(), None)),
            });
        }
        if !self.dropped.is_empty() || !buffers.is_empty() {
            return Ok(IndexProgress {
                idle,
                complete,
                progress: Some(("indexing".to_owned(), None)),
            });
        }
        let total = self.known.len() as u64;
        let indexed = total.saturating_sub(self.outstanding.len() as u64);
        Ok(IndexProgress {
            idle,
            complete,
            progress: Some((
                if idle { "failed" } else { "indexing" }.to_owned(),
                Some((indexed, total)),
            )),
        })
    }

    /// Indexes the events of one session that a single-session query names
    /// and the index lacks.
    ///
    /// # Errors
    ///
    /// `SESSION_SEARCH_SOURCE_UNAVAILABLE` when the store cannot be read.
    pub fn ensure(
        &mut self,
        wire: &dyn PersistenceWire,
        conn: &Connection,
        folder: &TextFolder,
        compress_from_bytes: usize,
        session_id: &str,
    ) -> Result<bool, SessionSearchError> {
        self.dropped.remove(session_id);
        if let Some(buffer) = self.live.get(session_id)
            && buffer.first.is_some()
        {
            let buffer = self.dirty.get(session_id).cloned();
            if let Some(buffer) = buffer {
                return self.flush_buffer(
                    wire,
                    conn,
                    folder,
                    compress_from_bytes,
                    session_id,
                    &buffer,
                );
            }
        }
        let state = Self::state(conn, session_id)?;
        if self.live.contains_key(session_id)
            && state
                .as_ref()
                .is_some_and(|state| state.live_writer.as_deref() == Some(self.instance.as_str()))
        {
            return Ok(true);
        }
        let snapshot = from_store(wire.stat(session_id))?;
        match snapshot {
            None => {
                self.forget(
                    conn,
                    folder,
                    compress_from_bytes,
                    session_id,
                    state.as_ref(),
                )?;
            }
            Some(snapshot) => {
                if self.stored_changed(conn, &snapshot, state.as_ref())? {
                    self.read_whole(wire, conn, folder, compress_from_bytes, &snapshot)?;
                }
            }
        }
        Ok(true)
    }

    /// Records a point read that a running listing's older snapshot must not
    /// override.
    fn point_read(&mut self, id: &str, stored: bool) {
        if self.listed_at.is_some() {
            self.read_during_listing.insert(id.to_owned(), stored);
        }
    }

    const fn has_pending_work(&self) -> bool {
        !self.pending.is_empty()
    }

    fn state(conn: &Connection, session_id: &str) -> Result<Option<StateRow>, SessionSearchError> {
        let mut statement = conn
            .prepare(sql::SESSION_STATE)
            .map_err(|error| index_error(error.to_string()))?;
        let row = statement
            .query_row([session_id], |row| {
                Ok(StateRow {
                    session_key: row.get(0)?,
                    revision: row.get(1)?,
                    stored_count: usize::try_from(row.get::<_, i64>(2)?).unwrap_or(0),
                    prefix_hash: row.get(3)?,
                    header_hash: row.get(4)?,
                    indexed_count: usize::try_from(row.get::<_, i64>(5)?).unwrap_or(0),
                    inherited: usize::try_from(row.get::<_, i64>(6)?).unwrap_or(0),
                    live_writer: row.get(7)?,
                })
            })
            .map(Some)
            .or_else(|error| match error {
                rusqlite::Error::QueryReturnedNoRows => Ok(None),
                other => Err(index_error(other.to_string())),
            })?;
        Ok(row)
    }

    fn forget(
        &mut self,
        conn: &Connection,
        folder: &TextFolder,
        compress_from_bytes: usize,
        id: &str,
        state: Option<&StateRow>,
    ) -> Result<(), SessionSearchError> {
        if let Some(state) = state {
            let writer = IndexWriter::new(conn, folder, compress_from_bytes);
            transaction(conn, || writer.remove_session(state.session_key))?;
        }
        self.point_read(id, false);
        if self
            .partial
            .as_ref()
            .is_some_and(|partial| partial.id == id)
        {
            self.partial = None;
        }
        self.known.remove(id);
        self.outstanding.remove(id);
        self.failed.remove(id);
        Ok(())
    }

    fn writer_runs(
        &self,
        conn: &Connection,
        instance: Option<&str>,
    ) -> Result<bool, SessionSearchError> {
        let Some(instance) = instance else {
            return Ok(false);
        };
        if instance == self.instance {
            return Ok(false);
        }
        let mut statement = conn
            .prepare(sql::WRITER_PID)
            .map_err(|error| index_error(error.to_string()))?;
        let pid: Option<i64> = statement
            .query_row([instance], |row| row.get(0))
            .map(Some)
            .or_else(|error| match error {
                rusqlite::Error::QueryReturnedNoRows => Ok(None),
                other => Err(index_error(other.to_string())),
            })?;
        Ok(pid.is_some_and(process_runs))
    }

    fn flush(
        &mut self,
        wire: &dyn PersistenceWire,
        conn: &Connection,
        folder: &TextFolder,
        compress_from_bytes: usize,
        stopped: &dyn Fn() -> bool,
    ) -> Result<(), SessionSearchError> {
        let ids: Vec<String> = self.dirty.keys().cloned().collect();
        for id in ids {
            if stopped() {
                return Ok(());
            }
            let Some(buffer) = self.dirty.get(&id).cloned() else {
                continue;
            };
            self.flush_buffer(wire, conn, folder, compress_from_bytes, &id, &buffer)?;
        }
        Ok(())
    }

    fn read_dropped(
        &mut self,
        wire: &dyn PersistenceWire,
        conn: &Connection,
        folder: &TextFolder,
        compress_from_bytes: usize,
        stopped: &dyn Fn() -> bool,
        budget: &mut SliceBudget,
    ) -> Result<(), SessionSearchError> {
        let ids: Vec<String> = self
            .dropped
            .iter()
            .take(self.config.build_sessions)
            .cloned()
            .collect();
        for id in ids {
            if stopped() || budget.spent {
                return Ok(());
            }
            if !self.dropped.remove(&id) {
                continue;
            }
            let snapshot = from_store(wire.stat(&id))?;
            match snapshot {
                None => {
                    let state = Self::state(conn, &id)?;
                    self.forget(conn, folder, compress_from_bytes, &id, state.as_ref())?;
                }
                Some(snapshot) => {
                    if !self.read_listed(
                        wire,
                        conn,
                        folder,
                        compress_from_bytes,
                        &snapshot,
                        budget,
                    )? {
                        self.dropped.insert(id);
                    }
                }
            }
        }
        Ok(())
    }

    fn flush_buffer(
        &mut self,
        wire: &dyn PersistenceWire,
        conn: &Connection,
        folder: &TextFolder,
        compress_from_bytes: usize,
        id: &str,
        buffer: &LiveBuffer,
    ) -> Result<bool, SessionSearchError> {
        let current = Self::state(conn, id)?;
        let state = if current.as_ref().is_some_and(|state| {
            state.live_writer.as_deref() == Some(self.instance.as_str())
                && buffer
                    .first
                    .is_some_and(|first| first <= state.indexed_count as u64)
        }) {
            current
        } else {
            self.read_missing(wire, conn, folder, compress_from_bytes, id)?
        };
        let Some(state) = state else {
            return Ok(false);
        };
        if buffer
            .first
            .is_some_and(|first| first > state.indexed_count as u64)
        {
            if let Some(live) = self.live.get_mut(id) {
                live.waiting = true;
            }
            if let Some(dirty) = self.dirty.get_mut(id) {
                dirty.waiting = true;
            }
            return Ok(false);
        }
        let writer = IndexWriter::new(conn, folder, compress_from_bytes);
        transaction(conn, || {
            for event in &buffer.events {
                if usize::try_from(event.seq).unwrap_or(usize::MAX) < state.indexed_count {
                    continue;
                }
                let fields = extract_event_fields(&event.event_type, &event.data, &self.extraction);
                writer.add_event(
                    state.session_key,
                    i64::try_from(event.seq).unwrap_or(i64::MAX),
                    event.time,
                    &fields,
                )?;
            }
            conn.execute(
                sql::RECORD_LIVE,
                rusqlite::params![
                    i64::try_from(buffer.through.unwrap_or(0) + 1).unwrap_or(i64::MAX),
                    self.instance,
                    state.session_key,
                ],
            )
            .map_err(|error| index_error(error.to_string()))?;
            Ok(())
        })?;
        self.dirty.remove(id);
        if let Some(live) = self.live.get_mut(id) {
            live.first = None;
            live.events.clear();
        }
        Ok(true)
    }

    fn read_missing(
        &mut self,
        wire: &dyn PersistenceWire,
        conn: &Connection,
        folder: &TextFolder,
        compress_from_bytes: usize,
        id: &str,
    ) -> Result<Option<StateRow>, SessionSearchError> {
        let snapshot = from_store(wire.stat(id))?;
        let Some(snapshot) = snapshot else {
            let state = Self::state(conn, id)?;
            self.forget(conn, folder, compress_from_bytes, id, state.as_ref())?;
            self.unstored.insert(id.to_owned());
            self.dirty.remove(id);
            self.live.remove(id);
            return Ok(None);
        };
        let state = Self::state(conn, id)?;
        if !self.stored_changed(conn, &snapshot, state.as_ref())? {
            return Ok(state);
        }
        if self.failed.get(id) == Some(&snapshot.revision) {
            return Ok(None);
        }
        if let Err(error) = self.read_whole(wire, conn, folder, compress_from_bytes, &snapshot) {
            self.skip_unreadable(id, &snapshot.revision, error)?;
            return Ok(None);
        }
        Self::state(conn, id)
    }

    fn list(
        &mut self,
        wire: &dyn PersistenceWire,
        conn: &Connection,
        folder: &TextFolder,
        compress_from_bytes: usize,
    ) -> Result<(), SessionSearchError> {
        let started = Instant::now();
        // The listing is synchronous: no point read can race it, so any
        // recorded read belongs to the previous listing window.
        self.read_during_listing.clear();
        let listed = from_store(wire.list())?;
        let touched: HashSet<String> = self
            .dropped
            .iter()
            .chain(self.read_during_listing.keys())
            .cloned()
            .collect();
        let mut known: HashSet<String> = listed
            .iter()
            .map(|snapshot| snapshot.header.id.as_str().to_owned())
            .collect();
        known.extend(self.dropped.iter().cloned());
        for (id, stored) in &self.read_during_listing {
            if *stored {
                known.insert(id.clone());
            } else {
                known.remove(id);
            }
        }
        self.forget_absent(conn, folder, compress_from_bytes, &known, &touched)?;
        self.known = known;
        self.listing_failed = false;
        let mut pending: Vec<SessionSnapshot> = Vec::new();
        for snapshot in listed {
            if touched.contains(snapshot.header.id.as_str()) {
                continue;
            }
            if self.needs_read(conn, &snapshot)? {
                pending.push(snapshot);
            }
        }
        pending.sort_by(|left, right| {
            left.header
                .created_at
                .cmp(&right.header.created_at)
                .then_with(|| left.header.id.cmp(&right.header.id))
        });
        self.pending = pending;
        self.outstanding = self.failed.keys().cloned().collect();
        for snapshot in &self.pending {
            self.outstanding
                .insert(snapshot.header.id.as_str().to_owned());
        }
        self.listed_at = Some(started);
        self.read_during_listing.clear();
        Ok(())
    }

    fn needs_read(
        &self,
        conn: &Connection,
        snapshot: &SessionSnapshot,
    ) -> Result<bool, SessionSearchError> {
        let id = snapshot.header.id.as_str();
        if self.live.contains_key(id) || self.failed.get(id) == Some(&snapshot.revision) {
            return Ok(false);
        }
        let state = Self::state(conn, id)?;
        self.stored_changed(conn, snapshot, state.as_ref())
    }

    fn stored_changed(
        &self,
        conn: &Connection,
        snapshot: &SessionSnapshot,
        state: Option<&StateRow>,
    ) -> Result<bool, SessionSearchError> {
        let id = snapshot.header.id.as_str();
        let Some(state) = state else {
            return Ok(true);
        };
        if state.revision.as_deref() != Some(snapshot.revision.as_str()) {
            return Ok(true);
        }
        if let Some(writer) = state.live_writer.as_deref()
            && !(writer == self.instance && self.live.contains_key(id))
            && !self.writer_runs(conn, Some(writer))?
        {
            return Ok(true);
        }
        Ok(false)
    }

    fn build_slice(
        &mut self,
        wire: &dyn PersistenceWire,
        conn: &Connection,
        folder: &TextFolder,
        compress_from_bytes: usize,
        stopped: &dyn Fn() -> bool,
        budget: &mut SliceBudget,
    ) -> Result<(), SessionSearchError> {
        let mut remaining = self.config.build_sessions;
        while remaining > 0 && !budget.spent && !self.pending.is_empty() {
            if stopped() {
                return Ok(());
            }
            let Some(snapshot) = self.pending.pop() else {
                break;
            };
            if !self.outstanding.contains(snapshot.header.id.as_str()) {
                continue;
            }
            remaining -= 1;
            let whole =
                self.read_listed(wire, conn, folder, compress_from_bytes, &snapshot, budget)?;
            if !whole {
                self.pending.push(snapshot);
            }
        }
        Ok(())
    }

    fn read_listed(
        &mut self,
        wire: &dyn PersistenceWire,
        conn: &Connection,
        folder: &TextFolder,
        compress_from_bytes: usize,
        snapshot: &SessionSnapshot,
        budget: &mut SliceBudget,
    ) -> Result<bool, SessionSearchError> {
        if !self.needs_read(conn, snapshot)? {
            return Ok(true);
        }
        match self.read(
            wire,
            conn,
            folder,
            compress_from_bytes,
            &snapshot.header,
            &snapshot.revision,
            budget,
        ) {
            Ok(whole) => Ok(whole),
            Err(error) => {
                self.skip_unreadable(snapshot.header.id.as_str(), &snapshot.revision, error)?;
                Ok(true)
            }
        }
    }

    fn skip_unreadable(
        &mut self,
        id: &str,
        revision: &str,
        error: SessionSearchError,
    ) -> Result<(), SessionSearchError> {
        if error.code != SessionSearchErrorCode::SourceUnavailable {
            return Err(error);
        }
        (self.warn)(&format!(
            "session search skipped Session {id}, which could not be read: {}",
            error.message
        ));
        self.point_read(id, true);
        self.known.insert(id.to_owned());
        self.outstanding.insert(id.to_owned());
        self.failed.insert(id.to_owned(), revision.to_owned());
        Ok(())
    }

    fn forget_absent(
        &mut self,
        conn: &Connection,
        folder: &TextFolder,
        compress_from_bytes: usize,
        present: &HashSet<String>,
        touched: &HashSet<String>,
    ) -> Result<(), SessionSearchError> {
        let indexed: Vec<(i64, String)> = {
            let mut statement = conn
                .prepare(sql::INDEXED_SESSIONS)
                .map_err(|error| index_error(error.to_string()))?;
            let rows = statement
                .query_map([], |row| Ok((row.get(0)?, row.get(1)?)))
                .map_err(|error| index_error(error.to_string()))?;
            rows.collect::<Result<_, _>>()
                .map_err(|error| index_error(error.to_string()))?
        };
        self.failed.retain(|id, _| present.contains(id));
        let absent: Vec<i64> = indexed
            .into_iter()
            .filter(|(_, id)| {
                !present.contains(id) && !self.live.contains_key(id) && !touched.contains(id)
            })
            .map(|(key, _)| key)
            .collect();
        if !absent.is_empty() {
            let writer = IndexWriter::new(conn, folder, compress_from_bytes);
            transaction(conn, || {
                for key in absent {
                    writer.remove_session(key)?;
                }
                Ok(())
            })?;
        }
        Ok(())
    }

    fn read_whole(
        &mut self,
        wire: &dyn PersistenceWire,
        conn: &Connection,
        folder: &TextFolder,
        compress_from_bytes: usize,
        snapshot: &SessionSnapshot,
    ) -> Result<(), SessionSearchError> {
        loop {
            let mut budget = SliceBudget {
                ms: self.config.build_slice_ms,
                spent: false,
            };
            if self.read(
                wire,
                conn,
                folder,
                compress_from_bytes,
                &snapshot.header,
                &snapshot.revision,
                &mut budget,
            )? {
                return Ok(());
            }
        }
    }

    #[expect(
        clippy::too_many_arguments,
        reason = "the read path threads the wire, connection, folder, and compression settings"
    )]
    fn read(
        &mut self,
        wire: &dyn PersistenceWire,
        conn: &Connection,
        folder: &TextFolder,
        compress_from_bytes: usize,
        header: &SessionHeader,
        revision: &str,
        budget: &mut SliceBudget,
    ) -> Result<bool, SessionSearchError> {
        let header_id = header.id.as_str();
        let kept = self
            .partial
            .take()
            .filter(|partial| partial.id == header_id && partial.revision == revision);
        let (inherited, events, kept_through, kept_hash) = if let Some(partial) = kept {
            (
                partial.inherited,
                partial.events,
                Some(partial.through),
                Some(partial.hash),
            )
        } else {
            let Some(read) = from_store(wire.read(header_id))? else {
                return Err(SessionSearchError::new(
                    SessionSearchErrorCode::SourceUnavailable,
                    format!(
                        "the Session store could not be read: session \"{header_id}\" is not stored"
                    ),
                ));
            };
            (
                read.inherited_event_count,
                read.events
                    .iter()
                    .map(IndexedEvent::from_session_event)
                    .collect::<Vec<_>>(),
                None,
                None,
            )
        };
        let input = ReadInput {
            header,
            revision,
            inherited,
            events: &events,
            kept_through,
            kept_hash,
        };
        let (whole, through, prefix) =
            self.read_transaction(conn, folder, compress_from_bytes, &input, budget)?;
        self.partial = if whole {
            None
        } else {
            Some(PartialRead {
                id: header_id.to_owned(),
                revision: revision.to_owned(),
                inherited,
                events,
                through,
                hash: prefix,
            })
        };
        self.point_read(header_id, true);
        self.known.insert(header_id.to_owned());
        if whole {
            self.outstanding.remove(header_id);
        } else {
            self.outstanding.insert(header_id.to_owned());
        }
        self.failed.remove(header_id);
        Ok(whole)
    }

    fn read_transaction(
        &self,
        conn: &Connection,
        folder: &TextFolder,
        compress_from_bytes: usize,
        input: &ReadInput<'_>,
        budget: &mut SliceBudget,
    ) -> Result<(bool, usize, Sha256), SessionSearchError> {
        let header = input.header;
        let header_id = header.id.as_str();
        let events = input.events;
        let inherited = input.inherited;
        let writer = IndexWriter::new(conn, folder, compress_from_bytes);
        transaction(conn, || {
            let started = Instant::now();
            let mut state = Self::state(conn, header_id)?;
            let mut indexed = state.as_ref().map_or(0, |state| state.stored_count);
            let mut hashed = indexed.min(events.len());
            let mut hash = match (&input.kept_hash, input.kept_through) {
                (Some(kept_hash), Some(through)) if through == hashed => kept_hash.clone(),
                _ => self.hash_events(events, 0, hashed),
            };
            let header_hash = header_hash(header, inherited);
            let matches = state.as_ref().is_some_and(|state| {
                indexed <= events.len()
                    && state.header_hash == header_hash
                    && hex_bytes(hash.clone().finalize().as_slice()) == state.prefix_hash
            });
            if state.is_some() && !matches {
                if let Some(state) = &state {
                    writer.remove_session(state.session_key)?;
                }
                state = None;
                indexed = 0;
                hashed = 0;
                hash = Sha256::new();
            }
            let key = writer.add_session(&crate::writer::IndexedSessionHeader {
                session_id: header_id.to_owned(),
                cwd: header.cwd.clone(),
                created_at: header.created_at,
                origin: header.origin.map(|origin| origin.as_str().to_owned()),
                parent_session: header
                    .parent_session
                    .as_ref()
                    .map(|parent| parent.as_str().to_owned()),
            })?;
            let start = match &state {
                Some(state) => state.inherited,
                None => self.register_paths(
                    conn,
                    folder,
                    compress_from_bytes,
                    key,
                    header,
                    inherited,
                    events,
                )?,
            };
            let live = self.live_state(conn, state.as_ref(), events.len())?;
            if let Some(state) = &state
                && state.indexed_count > indexed
            {
                let end = if live.is_some() {
                    i64::try_from(events.len()).unwrap_or(i64::MAX)
                } else {
                    OPEN_END
                };
                writer.remove_docs(key, i64::try_from(indexed).unwrap_or(i64::MAX), end)?;
            }
            let end =
                self.index_events(&writer, key, events, indexed.max(start), started, budget)?;
            let prefix = self.hash_events_from(events, hashed, end, hash);
            let digest = hex_bytes(prefix.clone().finalize().as_slice());
            let whole = end == events.len();
            let live_count = live.as_ref().map_or(end, |state| state.indexed_count);
            let live_writer = live.as_ref().and_then(|state| state.live_writer.clone());
            conn.execute(
                sql::RECORD_REVISION,
                rusqlite::params![
                    key,
                    whole.then(|| input.revision.to_owned()),
                    i64::try_from(end).unwrap_or(i64::MAX),
                    digest,
                    header_hash,
                    i64::try_from(live_count).unwrap_or(i64::MAX),
                    i64::try_from(start).unwrap_or(i64::MAX),
                    live_writer,
                ],
            )
            .map_err(|error| index_error(error.to_string()))?;
            let elapsed = u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX);
            budget.ms = budget.ms.saturating_sub(elapsed);
            Ok((whole, end, prefix))
        })
    }

    fn live_state(
        &self,
        conn: &Connection,
        state: Option<&StateRow>,
        event_count: usize,
    ) -> Result<Option<StateRow>, SessionSearchError> {
        let Some(state) = state else {
            return Ok(None);
        };
        if state.indexed_count > event_count
            && self.writer_runs(conn, state.live_writer.as_deref())?
        {
            return Ok(Some(state.clone()));
        }
        Ok(None)
    }

    fn index_events(
        &self,
        writer: &IndexWriter<'_>,
        key: i64,
        events: &[IndexedEvent],
        from: usize,
        started: Instant,
        budget: &mut SliceBudget,
    ) -> Result<usize, SessionSearchError> {
        let mut end = from;
        while end < events.len() {
            let event = &events[end];
            let fields = extract_event_fields(&event.event_type, &event.data, &self.extraction);
            writer.add_event(
                key,
                i64::try_from(event.seq).unwrap_or(i64::MAX),
                event.time,
                &fields,
            )?;
            end += 1;
            if started.elapsed() >= Duration::from_millis(budget.ms) {
                budget.spent = true;
                break;
            }
        }
        Ok(end)
    }

    #[expect(
        clippy::too_many_arguments,
        reason = "the path registration threads the connection, folder, compression, key, header, and events"
    )]
    fn register_paths(
        &self,
        conn: &Connection,
        folder: &TextFolder,
        compress_from_bytes: usize,
        key: i64,
        header: &SessionHeader,
        inherited: u64,
        events: &[IndexedEvent],
    ) -> Result<usize, SessionSearchError> {
        let writer = IndexWriter::new(conn, folder, compress_from_bytes);
        let mut paths = vec![IndexPath {
            owner: key,
            end_seq: OPEN_END,
        }];
        let mut start = 0usize;
        let inherited_len = usize::try_from(inherited).unwrap_or(usize::MAX);
        let parent = match &header.parent_session {
            Some(parent_id) if inherited > 0 => Self::state(conn, parent_id.as_str())?,
            _ => None,
        };
        if let Some(parent) = parent
            && parent.stored_count == inherited_len
            && hex_bytes(
                self.hash_events(events, 0, inherited_len)
                    .finalize()
                    .as_slice(),
            ) == parent.prefix_hash
        {
            for path in writer.paths(parent.session_key)? {
                paths.push(IndexPath {
                    owner: path.owner,
                    end_seq: path
                        .end_seq
                        .min(i64::try_from(inherited).unwrap_or(i64::MAX)),
                });
            }
            start = inherited_len;
        }
        writer.set_paths(key, &paths)?;
        Ok(start)
    }

    fn hash_events(&self, events: &[IndexedEvent], from: usize, end: usize) -> Sha256 {
        self.hash_events_from(events, from, end, Sha256::new())
    }

    fn hash_events_from(
        &self,
        events: &[IndexedEvent],
        from: usize,
        end: usize,
        mut hash: Sha256,
    ) -> Sha256 {
        for event in events.iter().take(end).skip(from) {
            if !self.indexed_types.contains(&event.event_type) {
                continue;
            }
            let encoded = serde_json::to_vec(&serde_json::json!({
                "seq": event.seq,
                "type": event.event_type,
                "time": event.time,
                "data": event.data,
            }))
            .unwrap_or_default();
            hash.update(&encoded);
            hash.update(b"\n");
        }
        hash
    }
}

fn from_store<T>(result: Result<T, String>) -> Result<T, SessionSearchError> {
    result.map_err(|error| {
        SessionSearchError::new(
            SessionSearchErrorCode::SourceUnavailable,
            format!("the Session store could not be read: {error}"),
        )
    })
}

fn header_hash(header: &SessionHeader, inherited: u64) -> String {
    let value = serde_json::to_value(header).unwrap_or(Value::Null);
    let encoded = serde_json::to_vec(&serde_json::json!([value, inherited])).unwrap_or_default();
    hex_bytes(Sha256::digest(&encoded).as_slice())
}

fn hex_bytes(digest: &[u8]) -> String {
    use std::fmt::Write as _;
    let mut hex = String::with_capacity(digest.len() * 2);
    for byte in digest {
        let _ = write!(hex, "{byte:02x}");
    }
    hex
}

fn index_error(message: String) -> SessionSearchError {
    SessionSearchError::new(SessionSearchErrorCode::IndexFailed, message)
}
