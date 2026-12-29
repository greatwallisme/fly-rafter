//! The SQLite Segment store: schema preparation, event rows, Segment chains,
//! derived tables, cold archives, and routing records (dsh `sqlite.ts`).

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use fr_session::persist::header_line::{
    assert_no_retired_header_fields, from_header_line, logical_header_value, to_header_line,
};
use fr_session::persist::read::ReadOutcome;
use fr_session::persist::v4_checks::{
    V4CheckError, assert_released_v4_header, restore_released_v4_artifact,
};
use fr_session::persist::{
    JsonlCompression, PersistError, SessionSnapshot, session_format_version_refusal,
};
use fr_session::session::Session;
use fr_wire::event::{SessionEvent, SessionHeader};
use fr_wire::ids::SessionId;
use rusqlite::types::Value;
use rusqlite::{Connection, TransactionBehavior, params};
use serde_json::Value as JsonValue;

use super::cold::ColdArchive;
use super::derive::{DerivedEvent, DerivedTables};
use super::row::{EVENT_CODEC_COLD, EventRow, RowData, decode_event, decode_row, encode_row};
use super::schema;
use super::sql;

/// One pending created-but-unmaterialized session.
#[derive(Debug, Clone)]
pub struct PendingCreate {
    /// The validated header.
    pub header: SessionHeader,
    /// The exact inherited prefix length.
    pub inherited_count: u64,
    /// The minted head Segment UUID.
    pub head_uuid: String,
}

/// One stored Session's metadata row.
#[derive(Debug, Clone)]
pub struct Metadata {
    /// The stored header JSON text.
    pub header: String,
    /// The Session's event count across its whole history.
    pub event_count: i64,
    /// The Session sequence of the head Segment's first event.
    pub base_seq: i64,
    /// The head Segment row id.
    pub head_segment_id: i64,
    /// The head Segment UUID.
    pub head_segment_uuid: String,
    /// The exact inherited prefix length.
    pub inherited_count: i64,
}

/// One stored Segment row.
#[derive(Debug, Clone)]
pub struct Segment {
    /// The Segment row id.
    pub segment_id: i64,
    /// The Segment UUID.
    pub segment_uuid: String,
    /// The parent Segment row id.
    pub parent_id: Option<i64>,
    /// The Session sequence of the Segment's first event.
    pub base_seq: i64,
    /// The Segment's stored event count.
    pub event_count: i64,
}

/// The result of one event-range read.
#[derive(Debug)]
pub enum ReadResult {
    /// Inline rows were read.
    Rows {
        /// The selected rows.
        rows: Vec<EventRow>,
        /// The exact inherited prefix length.
        inherited_count: i64,
        /// Whether the read covered the complete log.
        complete: bool,
    },
    /// The Session's payloads are in a cold archive.
    Cold {
        /// The archive locator.
        archive: ColdArchive,
        /// The Session metadata.
        meta: Metadata,
    },
}

/// One cold-archive candidate row.
#[derive(Debug, Clone)]
pub struct ArchiveCandidate {
    /// The Session key for paging.
    pub session_key: i64,
    /// The Session identity.
    pub session_id: SessionId,
    /// The stored header JSON text.
    pub header: String,
    /// The head Segment row id.
    pub head_segment_id: i64,
    /// The exact inherited prefix length.
    pub inherited_count: i64,
    /// The tracked open watermark.
    pub last_opened_at: i64,
    /// The Session event count.
    pub event_count: i64,
}

/// Byte measurements from one explicit compaction run.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Compaction {
    /// Total database and WAL bytes before compaction.
    pub before_bytes: u64,
    /// Total database and WAL bytes after compaction.
    pub after_bytes: u64,
    /// Whether an active reader prevented final journal truncation.
    pub checkpoint_pending: bool,
}

/// The paths and settings one store open needs.
#[derive(Debug, Clone, Copy)]
pub struct StoreOpenOptions<'a> {
    /// The resolved storage root.
    pub root: &'a Path,
    /// The database file path.
    pub path: &'a Path,
    /// The cold archive directory.
    pub archive_dir: &'a Path,
    /// Physical encoding for new event rows.
    pub compression: JsonlCompression,
    /// Busy handler wait for a locked database.
    pub busy_timeout: Duration,
    /// Days of inactivity before archiving; `0` disables archiving.
    pub cold_after_days: u32,
}

/// The SQLite Segment store (one connection behind the backend mutex).
pub struct SqliteStore {
    pub(super) path: PathBuf,
    pub(super) root: PathBuf,
    pub(super) archive_dir: PathBuf,
    pub(super) compression: JsonlCompression,
    pub(super) cold_after_days: u32,
    pub(super) known: crate::provider::SharedVocabulary,
    pub(super) warn: Arc<dyn Fn(String) + Send + Sync>,
    pub(super) conn: Connection,
    pub(super) derived: DerivedTables,
    pub(super) pending: HashMap<SessionId, PendingCreate>,
    pub(super) failure: Option<PersistError>,
    pub(super) closed: bool,
}

impl std::fmt::Debug for SqliteStore {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SqliteStore")
            .field("path", &self.path)
            .field("pending", &self.pending.len())
            .finish_non_exhaustive()
    }
}

impl SqliteStore {
    /// Opens or creates the database at `path`, prepares its schema, installs
    /// derived tables, and rebuilds any behind tables.
    ///
    /// # Errors
    ///
    /// Returns the lock, format, upgrade, corruption, or I/O refusal.
    pub fn open(
        options: &StoreOpenOptions<'_>,
        known: crate::provider::SharedVocabulary,
        warn: &Arc<dyn Fn(String) + Send + Sync>,
    ) -> Result<Self, PersistError> {
        let StoreOpenOptions {
            root,
            path,
            archive_dir,
            compression,
            busy_timeout,
            cold_after_days,
        } = *options;
        let busy_timeout = busy_timeout.min(Duration::from_secs(3_600));
        ensure_directory(path.parent().unwrap_or(root))?;
        ensure_directory(&root.join(".segments"))?;
        create_database_file(path)?;
        let conn = Connection::open(path).map_err(sqlite_error)?;
        conn.busy_timeout(busy_timeout).map_err(sqlite_error)?;
        conn.execute_batch(
            "PRAGMA foreign_keys = ON; PRAGMA synchronous = FULL; PRAGMA page_size = 16384; \
PRAGMA journal_size_limit = 67108864; PRAGMA temp_store = MEMORY;",
        )
        .map_err(sqlite_error)?;
        let deadline = std::time::Instant::now() + busy_timeout;
        loop {
            match conn.execute_batch("PRAGMA journal_mode = WAL") {
                Ok(()) => break,
                Err(error) if is_busy(&error) => {
                    if std::time::Instant::now() >= deadline {
                        return Err(lock_outcome(path, &error));
                    }
                    backoff();
                }
                Err(error) => return Err(sqlite_error(error)),
            }
        }
        let mut store = Self {
            path: path.to_path_buf(),
            root: root.to_path_buf(),
            archive_dir: archive_dir.to_path_buf(),
            compression,
            cold_after_days,
            known,
            warn: Arc::clone(warn),
            conn,
            derived: DerivedTables::new(Arc::clone(warn)),
            pending: HashMap::new(),
            failure: None,
            closed: false,
        };
        store.initialize()?;
        Ok(store)
    }

    fn initialize(&mut self) -> Result<(), PersistError> {
        let path = self.path.clone();
        let compression = self.compression;
        let Self {
            conn,
            derived,
            warn,
            ..
        } = self;
        let warn = Arc::clone(warn);
        let tx = conn
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(sqlite_error)?;
        let mut on_step = |from: i64, to: i64| {
            warn(format!(
                "Upgrading the Session database from schema version {from} to {to}; Sessions open when it finishes"
            ));
        };
        let mut on_set_aside = |detail: &str, error: String| {
            warn(format!(
                "The Session database upgrade set aside the {detail}, which holds data that cannot be read; reads that reach it are refused: {error}"
            ));
        };
        schema::prepare_schema(&tx, &path, compression, &mut on_step, &mut on_set_aside)?;
        let populated = tx
            .query_row(sql::SQL_STORE_ANY_EVENT, [], |_| Ok(true))
            .unwrap_or(false);
        derived.install(&tx, populated).map_err(sqlite_error)?;
        tx.commit().map_err(sqlite_error)?;
        self.rebuild_derived()?;
        Ok(())
    }

    fn rebuild_derived(&mut self) -> Result<(), PersistError> {
        loop {
            let Self { conn, derived, .. } = self;
            let tx = conn
                .transaction_with_behavior(TransactionBehavior::Immediate)
                .map_err(sqlite_error)?;
            let more = derived.rebuild(&tx).map_err(sqlite_error)?;
            tx.commit().map_err(sqlite_error)?;
            if !more {
                return Ok(());
            }
        }
    }

    fn assert_healthy(&self) -> Result<(), PersistError> {
        if let Some(failure) = &self.failure {
            return Err(failure.clone());
        }
        if self.closed {
            return Err(PersistError::Storage(
                "SQLite persistence is closing".to_owned(),
            ));
        }
        Ok(())
    }

    /// Records a pending created session.
    ///
    /// # Errors
    ///
    /// Returns `AlreadyExists` when the id is already stored or pending.
    pub fn create_pending(
        &mut self,
        header: &SessionHeader,
        inherited_event_count: u64,
    ) -> Result<(), PersistError> {
        self.assert_healthy()?;
        validate_header(header, inherited_event_count)?;
        if self.pending.contains_key(&header.id) || self.row(&header.id)?.is_some() {
            return Err(PersistError::AlreadyExists(format!(
                "session \"{}\" already exists",
                header.id.as_str()
            )));
        }
        self.pending.insert(
            header.id.clone(),
            PendingCreate {
                header: header.clone(),
                inherited_count: inherited_event_count,
                head_uuid: uuid::Uuid::new_v4().to_string(),
            },
        );
        Ok(())
    }

    /// Whether a session has a pending creation.
    #[must_use]
    pub fn pending_header(&self, id: &SessionId) -> Option<&PendingCreate> {
        self.pending.get(id)
    }

    /// Drops an unmaterialized pending creation (a closed create handle).
    pub fn discard_pending(&mut self, id: &SessionId) {
        self.pending.remove(id);
    }

    /// Reads one Session's metadata row.
    ///
    /// # Errors
    ///
    /// Returns the SQL failure.
    pub fn row(&self, id: &SessionId) -> Result<Option<Metadata>, PersistError> {
        let mut statement = self
            .conn
            .prepare_cached(sql::SQL_STORE_SESSION_BY_ID)
            .map_err(sqlite_error)?;
        let mut rows = statement
            .query(params![id.as_str()])
            .map_err(sqlite_error)?;
        let Some(row) = rows.next().map_err(sqlite_error)? else {
            return Ok(None);
        };
        Ok(Some(parse_metadata_row(row).map_err(sqlite_error)?))
    }

    pub(super) fn encode_batch(
        &mut self,
        events: &[SessionEvent],
    ) -> Result<Vec<EncodedEvent>, PersistError> {
        let mut encoded = Vec::with_capacity(events.len());
        for event in events {
            let row = encode_row(event, self.compression)?;
            let derived_event = derived_event_from_event(event)?;
            let derived = self.derived.rows(&derived_event, |_| true);
            encoded.push(EncodedEvent { row, derived });
        }
        Ok(encoded)
    }

    /// Materializes a pending created session at its explicit durability
    /// barrier.
    ///
    /// # Errors
    ///
    /// Returns the SQL failure.
    pub fn materialize(&mut self, header: &SessionHeader) -> Result<(), PersistError> {
        self.assert_healthy()?;
        if !self.pending.contains_key(&header.id) {
            return Ok(());
        }
        let cold_after_days = self.cold_after_days;
        let Self { conn, pending, .. } = self;
        let tx = conn
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(sqlite_error)?;
        let pending_entry = pending.get(&header.id).cloned();
        if let Some(entry) = pending_entry {
            {
                let mut statement = tx
                    .prepare_cached(sql::SQL_STORE_INSERT_SEGMENT)
                    .map_err(sqlite_error)?;
                statement
                    .execute(params![entry.head_uuid, Option::<i64>::None, 0_i64])
                    .map_err(sqlite_error)?;
            }
            let head = tx.last_insert_rowid();
            let opened_at = if cold_after_days == 0 { 0 } else { now_ms() };
            let header_json = serde_json::to_string(&logical_header_value(&entry.header))
                .map_err(|error| PersistError::Corruption(format!("header encode: {error}")))?;
            {
                let mut insert = tx
                    .prepare_cached(sql::SQL_STORE_INSERT_SESSION)
                    .map_err(sqlite_error)?;
                insert
                    .execute(params![
                        entry.header.id.as_str(),
                        header_json,
                        head,
                        i64::try_from(entry.inherited_count).unwrap_or(i64::MAX),
                        opened_at
                    ])
                    .map_err(sqlite_error)?;
            }
            tx.commit().map_err(sqlite_error)?;
            pending.remove(&header.id);
        } else {
            tx.commit().map_err(sqlite_error)?;
        }
        Ok(())
    }

    /// Appends one contiguous batch to a stored or pending session.
    ///
    /// # Errors
    ///
    /// Returns the contiguity, not-found, or SQL refusal.
    pub fn append_events(
        &mut self,
        header: &SessionHeader,
        events: &[SessionEvent],
    ) -> Result<(), PersistError> {
        self.assert_healthy()?;
        if events.is_empty() {
            return Ok(());
        }
        let encoded = self.encode_batch(events)?;
        let Self {
            conn,
            pending,
            derived,
            ..
        } = self;
        let tx = conn
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(sqlite_error)?;
        let meta = ensure_row(&tx, pending, header)?;
        assert_contiguous(header, events, meta.event_count)?;
        let segment = meta.head_segment_id;
        insert_encoded_events(&tx, derived, segment, &encoded)?;
        tx.commit().map_err(sqlite_error)?;
        pending.remove(&header.id);
        Ok(())
    }

    /// Creates a fork child sharing the parent's persisted prefix and storing
    /// the continuation in a new Segment.
    ///
    /// # Errors
    ///
    /// Returns the parent, contiguity, or SQL refusal.
    pub fn create_fork(
        &mut self,
        header: &SessionHeader,
        inherited_count: u64,
        parent: &fr_session_data::ParentSource,
        continuation: &[SessionEvent],
    ) -> Result<(), PersistError> {
        self.assert_healthy()?;
        validate_header(header, inherited_count)?;
        if self.pending.contains_key(&header.id) || self.row(&header.id)?.is_some() {
            return Err(PersistError::AlreadyExists(format!(
                "session \"{}\" already exists",
                header.id.as_str()
            )));
        }
        let encoded = self.encode_batch(continuation)?;
        let cold_after_days = self.cold_after_days;
        let Self {
            conn,
            pending,
            derived,
            ..
        } = self;
        let tx = conn
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(sqlite_error)?;
        if row_in_tx(&tx, &header.id)?.is_some() {
            return Err(PersistError::AlreadyExists(format!(
                "session \"{}\" already exists",
                header.id.as_str()
            )));
        }
        let parent_meta = row_in_tx(&tx, &parent.session_id)?.ok_or_else(|| {
            PersistError::NotFound(format!(
                "session \"{}\" not found",
                parent.session_id.as_str()
            ))
        })?;
        if has_cold_row_in_tx(&tx, &parent.session_id)? {
            return Err(PersistError::Storage(
                "Parent Session became cold during fork creation; retry".to_owned(),
            ));
        }
        if parent.end_seq > u64::try_from(parent_meta.event_count).unwrap_or(0) {
            return Err(PersistError::InvalidInput(format!(
                "Parent Session \"{}\" is not persisted through {} events",
                parent.session_id.as_str(),
                parent.end_seq
            )));
        }
        let cut = cut_in_tx(&tx, &parent_meta, parent.end_seq)?;
        let base = cut.0.as_ref().map_or(0, |parent| parent.base_seq + cut.1);
        {
            let mut insert_segment = tx
                .prepare_cached(sql::SQL_STORE_INSERT_SEGMENT)
                .map_err(sqlite_error)?;
            insert_segment
                .execute(params![
                    uuid::Uuid::new_v4().to_string(),
                    cut.0.as_ref().map(|parent| parent.segment_id),
                    base
                ])
                .map_err(sqlite_error)?;
        }
        let head = tx.last_insert_rowid();
        let opened_at = if cold_after_days == 0 { 0 } else { now_ms() };
        let header_json = serde_json::to_string(&logical_header_value(header))
            .map_err(|error| PersistError::Corruption(format!("header encode: {error}")))?;
        {
            let mut insert_session = tx
                .prepare_cached(sql::SQL_STORE_INSERT_SESSION)
                .map_err(sqlite_error)?;
            insert_session
                .execute(params![
                    header.id.as_str(),
                    header_json,
                    head,
                    i64::try_from(inherited_count).unwrap_or(i64::MAX),
                    opened_at
                ])
                .map_err(sqlite_error)?;
        }
        if !continuation.is_empty() {
            assert_contiguous(
                header,
                continuation,
                i64::try_from(inherited_count).unwrap_or(i64::MAX),
            )?;
            insert_encoded_events(&tx, derived, head, &encoded)?;
        }
        tx.commit().map_err(sqlite_error)?;
        pending.remove(&header.id);
        Ok(())
    }

    /// Imports a validated legacy JSONL log as one independent root Segment.
    ///
    /// # Errors
    ///
    /// Returns the contiguity, already-exists, or SQL refusal.
    pub fn import_legacy(
        &mut self,
        header: &SessionHeader,
        inherited_count: u64,
        events: &[SessionEvent],
    ) -> Result<(), PersistError> {
        self.assert_healthy()?;
        validate_header(header, inherited_count)?;
        assert_contiguous(header, events, 0)?;
        let encoded = self.encode_batch(events)?;
        let cold_after_days = self.cold_after_days;
        let Self {
            conn,
            pending,
            derived,
            ..
        } = self;
        let tx = conn
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(sqlite_error)?;
        if row_in_tx(&tx, &header.id)?.is_some() {
            return Err(PersistError::AlreadyExists(format!(
                "session \"{}\" already exists",
                header.id.as_str()
            )));
        }
        {
            let mut insert_segment = tx
                .prepare_cached(sql::SQL_STORE_INSERT_SEGMENT)
                .map_err(sqlite_error)?;
            insert_segment
                .execute(params![
                    uuid::Uuid::new_v4().to_string(),
                    Option::<i64>::None,
                    0_i64
                ])
                .map_err(sqlite_error)?;
        }
        let head = tx.last_insert_rowid();
        let opened_at = if cold_after_days == 0 { 0 } else { now_ms() };
        let header_json = serde_json::to_string(&logical_header_value(header))
            .map_err(|error| PersistError::Corruption(format!("header encode: {error}")))?;
        {
            let mut insert_session = tx
                .prepare_cached(sql::SQL_STORE_INSERT_SESSION)
                .map_err(sqlite_error)?;
            insert_session
                .execute(params![
                    header.id.as_str(),
                    header_json,
                    head,
                    i64::try_from(inherited_count).unwrap_or(i64::MAX),
                    opened_at
                ])
                .map_err(sqlite_error)?;
        }
        insert_encoded_events(&tx, derived, head, &encoded)?;
        tx.commit().map_err(sqlite_error)?;
        pending.remove(&header.id);
        Ok(())
    }

    /// Reads one Session's event slice.
    ///
    /// # Errors
    ///
    /// Returns the not-found, corruption, or SQL refusal.
    pub fn read_events(
        &self,
        header: &SessionHeader,
        offset: u64,
        length: u64,
    ) -> Result<ReadResult, PersistError> {
        self.assert_healthy()?;
        if self.pending.contains_key(&header.id) {
            return Ok(ReadResult::Rows {
                rows: Vec::new(),
                inherited_count: self.pending.get(&header.id).map_or(0, |pending| {
                    i64::try_from(pending.inherited_count).unwrap_or(0)
                }),
                complete: true,
            });
        }
        let tx = self.conn.unchecked_transaction().map_err(sqlite_error)?;
        let meta = row_in_tx(&tx, &header.id)?.ok_or_else(|| {
            PersistError::NotFound(format!("session \"{}\" not found", header.id.as_str()))
        })?;
        let mut cached: HashMap<i64, Segment> = HashMap::new();
        let mut visited: HashSet<i64> = HashSet::new();
        let mut ranges: Vec<(Segment, i64)> = Vec::new();
        let mut current = segment_in_tx(&tx, meta.head_segment_id)?;
        let mut end = meta.event_count - current.base_seq;
        cached.insert(current.segment_id, current.clone());
        loop {
            if visited.contains(&current.segment_id) || end < 0 || end > current.event_count {
                return Err(PersistError::Corruption(
                    "Invalid Session segment chain".to_owned(),
                ));
            }
            visited.insert(current.segment_id);
            ranges.push((current.clone(), end));
            if current.parent_id.is_none()
                || current.base_seq <= i64::try_from(offset).unwrap_or(i64::MAX)
            {
                break;
            }
            let child = current;
            let parent_id = child.parent_id.ok_or_else(|| {
                PersistError::Corruption("Invalid Session segment chain".to_owned())
            })?;
            if !cached.contains_key(&parent_id) {
                parents_in_tx(
                    &tx,
                    child.segment_id,
                    i64::try_from(offset).unwrap_or(i64::MAX),
                    &mut cached,
                )?;
            }
            current = match cached.get(&parent_id) {
                Some(parent) => parent.clone(),
                None => segment_in_tx(&tx, parent_id)?,
            };
            cached.insert(current.segment_id, current.clone());
            end = child.base_seq - current.base_seq;
        }
        let stop = i64::try_from(offset)
            .unwrap_or(i64::MAX)
            .saturating_add(i64::try_from(length).unwrap_or(i64::MAX))
            .min(meta.event_count);
        let mut rows = Vec::new();
        let mut select = tx
            .prepare_cached(sql::SQL_STORE_EVENTS_IN_RANGE)
            .map_err(sqlite_error)?;
        for (segment, end) in ranges.iter().rev() {
            let start = segment
                .base_seq
                .max(i64::try_from(offset).unwrap_or(i64::MAX));
            let finish = (segment.base_seq + end).min(stop);
            if finish <= start {
                continue;
            }
            let mut expected = start;
            let mut cursor = select
                .query(params![segment.segment_id, start, finish])
                .map_err(sqlite_error)?;
            while let Some(row) = cursor.next().map_err(sqlite_error)? {
                let event_row = parse_event_row(row).map_err(sqlite_error)?;
                if i64::try_from(event_row.seq).unwrap_or(i64::MAX) != expected {
                    break;
                }
                if event_row.codec == EVENT_CODEC_COLD {
                    let archive = cold_row_in_tx(&tx, &header.id)?;
                    return Ok(ReadResult::Cold { archive, meta });
                }
                rows.push(event_row);
                expected += 1;
            }
            if expected != finish {
                return Err(PersistError::Corruption(
                    "SQLite segment is incomplete".to_owned(),
                ));
            }
        }
        let complete = offset == 0 && stop == meta.event_count;
        Ok(ReadResult::Rows {
            rows,
            inherited_count: meta.inherited_count,
            complete,
        })
    }

    /// Decodes and validates a complete stored log.
    ///
    /// # Errors
    ///
    /// Returns the corruption, unsupported, or SQL refusal.
    pub fn read_full(
        &mut self,
        header: &SessionHeader,
    ) -> Result<(Vec<SessionEvent>, u64, u64), PersistError> {
        let known = self
            .known
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clone();
        let meta = self.row(&header.id)?.ok_or_else(|| {
            PersistError::NotFound(format!("session \"{}\" not found", header.id.as_str()))
        })?;
        let mut rows = Vec::new();
        let mut inherited_count = 0_i64;
        let mut complete = false;
        for _attempt in 0..3 {
            if self.cold_row(&header.id)?.is_some() {
                self.warm(header, &meta)?;
            }
            match self.read_events(header, 0, u64::MAX)? {
                ReadResult::Rows {
                    rows: read_rows,
                    inherited_count: read_inherited,
                    complete: read_complete,
                } => {
                    rows = read_rows;
                    inherited_count = read_inherited;
                    complete = read_complete;
                    break;
                }
                ReadResult::Cold { .. } => {}
            }
        }
        if rows.is_empty() && !complete && meta.event_count > 0 {
            return Err(PersistError::Corruption(
                "Cold Session payloads were not restored".to_owned(),
            ));
        }
        let mut events = Vec::with_capacity(rows.len());
        let mut values = Vec::with_capacity(rows.len());
        let mut decoded_bytes = 0_u64;
        for row in &rows {
            let value = decode_row(row)?;
            decoded_bytes = decoded_bytes
                .saturating_add(u64::try_from(value.to_string().len()).unwrap_or(u64::MAX));
            let event = decode_event(row, &known)?;
            events.push(event);
            values.push(value);
        }
        if complete {
            let header_value = logical_header_value(header);
            restore_released_v4_artifact(
                &header_value,
                u64::try_from(inherited_count).unwrap_or(0),
                &values,
                &known,
            )
            .map_err(v4_error)?;
            Session::from_seed_parts(
                header.clone(),
                events.clone(),
                u64::try_from(inherited_count).unwrap_or(0),
            )
            .map_err(|error| PersistError::Corruption(error.to_string()))?;
        }
        Ok((
            events,
            u64::try_from(inherited_count).unwrap_or(0),
            decoded_bytes,
        ))
    }

    /// Builds one cold-read outcome for a stored session.
    ///
    /// # Errors
    ///
    /// Returns the read refusal.
    pub fn cold_read(&mut self, header: &SessionHeader) -> Result<ReadOutcome, PersistError> {
        let (events, inherited_event_count, decoded_bytes) = self.read_full(header)?;
        Ok(ReadOutcome {
            meta: header.clone(),
            inherited_event_count,
            events,
            torn_truncate_to: None,
            recovered_tail: Vec::new(),
            decoded_bytes,
        })
    }

    /// Stats one stored session.
    ///
    /// # Errors
    ///
    /// Returns the header parse or SQL refusal.
    pub fn stat(&self, id: &SessionId) -> Result<Option<SessionSnapshot>, PersistError> {
        self.assert_healthy()?;
        if let Some(pending) = self.pending.get(id) {
            return Ok(Some(SessionSnapshot {
                header: pending.header.clone(),
                revision: format!("pending:{}", pending.head_uuid),
                size_bytes: None,
            }));
        }
        let Some(meta) = self.row(id)? else {
            return Ok(None);
        };
        let header = parse_header(id, &meta.header)?;
        Ok(Some(snapshot(id, &meta, header)?))
    }

    /// Lists every stored session, omitting rows whose header is corrupt or
    /// unsupported.
    ///
    /// # Errors
    ///
    /// Returns the SQL refusal.
    pub fn scan(&self) -> Result<(Vec<SessionSnapshot>, HashSet<SessionId>), PersistError> {
        self.assert_healthy()?;
        let mut entries = Vec::new();
        let mut omitted = HashSet::new();
        let tx = self.conn.unchecked_transaction().map_err(sqlite_error)?;
        let mut statement = tx
            .prepare_cached(sql::SQL_STORE_SESSIONS)
            .map_err(sqlite_error)?;
        let mut cursor = statement.query([]).map_err(sqlite_error)?;
        while let Some(row) = cursor.next().map_err(sqlite_error)? {
            let meta = parse_metadata_row(row).map_err(sqlite_error)?;
            let id = SessionId::new(row.get::<_, String>(0).map_err(sqlite_error)?);
            match parse_header(&id, &meta.header) {
                Ok(header) => entries.push(snapshot(&id, &meta, header)?),
                Err(PersistError::Corruption(_) | PersistError::Unsupported(_)) => {
                    omitted.insert(id);
                }
                Err(error) => return Err(error),
            }
        }
        drop(cursor);
        drop(statement);
        tx.commit().map_err(sqlite_error)?;
        for pending in self.pending.values() {
            entries.push(SessionSnapshot {
                header: pending.header.clone(),
                revision: format!("pending:{}", pending.head_uuid),
                size_bytes: None,
            });
        }
        Ok((entries, omitted))
    }

    /// Closes the store, refreshing planner statistics.
    ///
    /// # Errors
    ///
    /// Returns the SQL refusal.
    pub fn close(&mut self) -> Result<(), PersistError> {
        if self.closed {
            return Ok(());
        }
        self.closed = true;
        if let Err(error) = self.conn.execute_batch(sql::SQL_STORE_REOPTIMIZE) {
            return Err(sqlite_error(error));
        }
        Ok(())
    }
}

fn snapshot(
    id: &SessionId,
    meta: &Metadata,
    header: SessionHeader,
) -> Result<SessionSnapshot, PersistError> {
    if header.id != *id {
        return Err(PersistError::Corruption(
            "SQLite Session identity mismatch".to_owned(),
        ));
    }
    Ok(SessionSnapshot {
        header,
        revision: format!("{}:{}", meta.head_segment_uuid, meta.event_count),
        size_bytes: None,
    })
}

/// One event encoded before its transaction.
#[derive(Debug)]
pub struct EncodedEvent {
    /// The event row.
    pub row: EventRow,
    /// The derived rows written beside it.
    pub derived: Vec<(&'static str, Vec<Value>)>,
}

/// Validates a creation/import header's seeded/cut invariants.
///
/// # Errors
///
/// Returns `Corruption` for a seeded header without a cut or an unseeded
/// header with a nonzero cut.
pub fn validate_header(
    header: &SessionHeader,
    inherited_event_count: u64,
) -> Result<(), PersistError> {
    if header.created_at < 0
        || i128::from(header.created_at) > i128::from(fr_wire::ids::SAFE_INTEGER_MAX)
    {
        return Err(PersistError::InvalidInput(
            "session metadata createdAt must be a non-negative safe integer".to_owned(),
        ));
    }
    let _ = to_header_line(header, header.is_seeded.then_some(inherited_event_count))?;
    Ok(())
}

/// Parses one stored SQLite header JSON text.
///
/// # Errors
///
/// Returns `Unsupported` for a foreign format version and `Corruption` for
/// malformed or invalid headers.
pub fn parse_header(id: &SessionId, text: &str) -> Result<SessionHeader, PersistError> {
    let value: JsonValue = serde_json::from_str(text).map_err(|error| {
        PersistError::Corruption(format!(
            "session \"{}\": stored SQLite header is not valid JSON: {error}",
            id.as_str()
        ))
    })?;
    let version = value
        .get("version")
        .and_then(fr_session::persist::v4_checks::safe_u64);
    let Some(version) = version else {
        return Err(PersistError::Corruption(format!(
            "session \"{}\": stored SQLite header has no valid version",
            id.as_str()
        )));
    };
    if version != 4 {
        #[expect(
            clippy::cast_precision_loss,
            reason = "format versions are small whole numbers"
        )]
        let version = version as f64;
        return Err(PersistError::Unsupported(session_format_version_refusal(
            id.as_str(),
            version,
        )));
    }
    assert_no_retired_header_fields(&value)?;
    assert_released_v4_header(&value).map_err(v4_error)?;
    Ok(from_header_line(&value))
}

fn v4_error(error: V4CheckError) -> PersistError {
    match error {
        V4CheckError::UnsupportedMigration(message) => PersistError::Unsupported(message),
        V4CheckError::Format(message) => PersistError::Corruption(message),
    }
}

fn ensure_row(
    tx: &rusqlite::Transaction<'_>,
    pending: &mut HashMap<SessionId, PendingCreate>,
    header: &SessionHeader,
) -> Result<Metadata, PersistError> {
    if let Some(meta) = row_in_tx(tx, &header.id)? {
        if pending.contains_key(&header.id) {
            return Err(PersistError::AlreadyExists(format!(
                "session \"{}\" already exists",
                header.id.as_str()
            )));
        }
        return Ok(meta);
    }
    let Some(entry) = pending.get(&header.id).cloned() else {
        return Err(PersistError::NotFound(format!(
            "session \"{}\" not found",
            header.id.as_str()
        )));
    };
    let mut insert_segment = tx
        .prepare_cached(sql::SQL_STORE_INSERT_SEGMENT)
        .map_err(sqlite_error)?;
    insert_segment
        .execute(params![entry.head_uuid, Option::<i64>::None, 0_i64])
        .map_err(sqlite_error)?;
    let head = tx.last_insert_rowid();
    let opened_at = now_ms();
    let header_json = serde_json::to_string(&logical_header_value(&entry.header))
        .map_err(|error| PersistError::Corruption(format!("header encode: {error}")))?;
    let mut insert_session = tx
        .prepare_cached(sql::SQL_STORE_INSERT_SESSION)
        .map_err(sqlite_error)?;
    insert_session
        .execute(params![
            entry.header.id.as_str(),
            header_json,
            head,
            i64::try_from(entry.inherited_count).unwrap_or(i64::MAX),
            opened_at
        ])
        .map_err(sqlite_error)?;
    let meta = row_in_tx(tx, &header.id)?.ok_or_else(|| {
        PersistError::Corruption("Committed Session metadata is unavailable".to_owned())
    })?;
    pending.remove(&header.id);
    Ok(meta)
}

fn row_in_tx(
    tx: &rusqlite::Transaction<'_>,
    id: &SessionId,
) -> Result<Option<Metadata>, PersistError> {
    let mut statement = tx
        .prepare_cached(sql::SQL_STORE_SESSION_BY_ID)
        .map_err(sqlite_error)?;
    let mut rows = statement
        .query(params![id.as_str()])
        .map_err(sqlite_error)?;
    let Some(row) = rows.next().map_err(sqlite_error)? else {
        return Ok(None);
    };
    Ok(Some(parse_metadata_row(row).map_err(sqlite_error)?))
}

fn segment_in_tx(tx: &rusqlite::Transaction<'_>, id: i64) -> Result<Segment, PersistError> {
    let mut statement = tx
        .prepare_cached(sql::SQL_STORE_SEGMENT_BY_ID)
        .map_err(sqlite_error)?;
    let mut rows = statement.query(params![id]).map_err(sqlite_error)?;
    let Some(row) = rows.next().map_err(sqlite_error)? else {
        return Err(PersistError::Corruption(
            "Session references a missing segment".to_owned(),
        ));
    };
    parse_segment_row(row).map_err(sqlite_error)
}

fn parents_in_tx(
    tx: &rusqlite::Transaction<'_>,
    id: i64,
    offset: i64,
    nodes: &mut HashMap<i64, Segment>,
) -> Result<(), PersistError> {
    let mut statement = tx
        .prepare_cached(sql::SQL_STORE_SEGMENT_ANCESTORS)
        .map_err(sqlite_error)?;
    let rows = statement
        .query_map(params![id, offset], parse_segment_row)
        .map_err(sqlite_error)?;
    for row in rows {
        let segment = row.map_err(sqlite_error)?;
        nodes.insert(segment.segment_id, segment);
    }
    Ok(())
}

fn cut_in_tx(
    tx: &rusqlite::Transaction<'_>,
    source: &Metadata,
    end: u64,
) -> Result<(Option<Segment>, i64), PersistError> {
    if end == 0 {
        return Ok((None, 0));
    }
    let end = i64::try_from(end).unwrap_or(i64::MAX);
    let tail = segment_in_tx(tx, source.head_segment_id)?;
    if end >= tail.base_seq {
        return Ok((Some(tail.clone()), end - tail.base_seq));
    }
    let mut statement = tx
        .prepare_cached(sql::SQL_STORE_FORK_ATTACHMENT)
        .map_err(sqlite_error)?;
    let mut rows = statement
        .query(params![tail.segment_id, end])
        .map_err(sqlite_error)?;
    let Some(row) = rows.next().map_err(sqlite_error)? else {
        return Err(PersistError::Corruption(
            "Invalid Session segment chain".to_owned(),
        ));
    };
    let parent = parse_segment_row(row).map_err(sqlite_error)?;
    let visible_end: i64 = row.get(5).map_err(sqlite_error)?;
    let within = end - parent.base_seq;
    if within > visible_end || within > parent.event_count {
        return Err(PersistError::Corruption(
            "Invalid segment offset".to_owned(),
        ));
    }
    Ok((Some(parent), within))
}

fn has_cold_row_in_tx(
    tx: &rusqlite::Transaction<'_>,
    id: &SessionId,
) -> Result<bool, PersistError> {
    let mut statement = tx
        .prepare_cached(
            "SELECT 1 FROM sessions s JOIN cold_segments c ON c.segment_id = s.head_segment_id \
WHERE s.session_id = ? LIMIT 1",
        )
        .map_err(sqlite_error)?;
    let mut rows = statement
        .query(params![id.as_str()])
        .map_err(sqlite_error)?;
    Ok(rows.next().map_err(sqlite_error)?.is_some())
}

fn cold_row_in_tx(
    tx: &rusqlite::Transaction<'_>,
    id: &SessionId,
) -> Result<ColdArchive, PersistError> {
    let mut statement = tx
        .prepare_cached(sql::SQL_COLD_ARCHIVE_BY_SESSION)
        .map_err(sqlite_error)?;
    let mut rows = statement
        .query(params![id.as_str()])
        .map_err(sqlite_error)?;
    let Some(row) = rows.next().map_err(sqlite_error)? else {
        return Err(PersistError::Corruption(
            "Cold event has no archive record".to_owned(),
        ));
    };
    Ok(ColdArchive {
        archive: row.get(1).map_err(sqlite_error)?,
        sha256: row.get(2).map_err(sqlite_error)?,
        bytes: u64::try_from(row.get::<_, i64>(3).map_err(sqlite_error)?).unwrap_or(0),
    })
}

fn parse_metadata_row(row: &rusqlite::Row<'_>) -> rusqlite::Result<Metadata> {
    Ok(Metadata {
        header: row.get(1)?,
        head_segment_id: row.get(2)?,
        head_segment_uuid: row.get(3)?,
        inherited_count: row.get(4)?,
        base_seq: row.get(5)?,
        event_count: row.get(6)?,
    })
}

fn parse_segment_row(row: &rusqlite::Row<'_>) -> rusqlite::Result<Segment> {
    Ok(Segment {
        segment_id: row.get(0)?,
        segment_uuid: row.get(1)?,
        parent_id: row.get(2)?,
        base_seq: row.get(3)?,
        event_count: row.get(4)?,
    })
}

fn parse_event_row(row: &rusqlite::Row<'_>) -> rusqlite::Result<EventRow> {
    let data: Value = row.get(7)?;
    let data = match data {
        Value::Text(text) => RowData::Text(text),
        Value::Blob(bytes) => RowData::Blob(bytes),
        _ => RowData::Blob(Vec::new()),
    };
    Ok(EventRow {
        seq: u64::try_from(row.get::<_, i64>(0)?).unwrap_or(0),
        type_name: row.get(1)?,
        time: row.get(2)?,
        surface_op: row.get(3)?,
        source_seqs: row.get(4)?,
        ignorable: row.get(5)?,
        codec: row.get(6)?,
        data,
    })
}

fn insert_encoded_events(
    conn: &Connection,
    derived: &mut DerivedTables,
    segment: i64,
    encoded: &[EncodedEvent],
) -> Result<(), PersistError> {
    let mut statement = conn
        .prepare_cached(sql::SQL_STORE_INSERT_EVENT)
        .map_err(sqlite_error)?;
    for event in encoded {
        let row = &event.row;
        let data = match &row.data {
            RowData::Text(text) => Value::Text(text.clone()),
            RowData::Blob(bytes) => Value::Blob(bytes.clone()),
        };
        statement
            .execute(params![
                segment,
                i64::try_from(row.seq).unwrap_or(i64::MAX),
                row.type_name,
                row.time,
                row.surface_op,
                row.source_seqs,
                row.ignorable,
                row.codec,
                data,
            ])
            .map_err(sqlite_error)?;
        derived
            .insert(conn, segment, row.seq, &event.derived)
            .map_err(sqlite_error)?;
    }
    Ok(())
}

fn assert_contiguous(
    header: &SessionHeader,
    events: &[SessionEvent],
    start: i64,
) -> Result<(), PersistError> {
    let start = u64::try_from(start).unwrap_or(0);
    for (offset, event) in events.iter().enumerate() {
        let expected = start.saturating_add(u64::try_from(offset).unwrap_or(u64::MAX));
        if event.seq.get() != expected {
            return Err(PersistError::InvalidInput(format!(
                "session \"{}\": append batch is not contiguous from seq {expected} (got {})",
                header.id.as_str(),
                event.seq.get()
            )));
        }
    }
    Ok(())
}

fn derived_event_from_event(event: &SessionEvent) -> Result<DerivedEvent, PersistError> {
    let data = serde_json::to_value(&event.data)
        .map_err(|error| PersistError::Corruption(format!("event data encode: {error}")))?;
    let surface_op = match &event.surface_op {
        None => None,
        Some(fr_wire::event::SurfaceOp::Append(_)) => Some("append".to_owned()),
        Some(fr_wire::event::SurfaceOp::Replace(_)) => Some("replace".to_owned()),
    };
    Ok(DerivedEvent {
        type_name: event.event_type().to_owned(),
        seq: event.seq.get(),
        time: event.time,
        data,
        source_event_seqs: event
            .source_event_seqs
            .as_ref()
            .map(|seqs| seqs.iter().map(|seq| seq.get()).collect()),
        surface_op,
    })
}

/// Maps one rusqlite failure to the persistence error vocabulary.
#[must_use]
pub fn sqlite_error(error: rusqlite::Error) -> PersistError {
    match error {
        rusqlite::Error::SqliteFailure(code, message) => {
            let text = message.unwrap_or_else(|| format!("SQLite error {:?}", code.code));
            match code.code {
                rusqlite::ErrorCode::DatabaseBusy | rusqlite::ErrorCode::DatabaseLocked => {
                    PersistError::Locked(text)
                }
                rusqlite::ErrorCode::DatabaseCorrupt | rusqlite::ErrorCode::NotADatabase => {
                    PersistError::Corruption(text)
                }
                _ => PersistError::Storage(text),
            }
        }
        other => PersistError::Storage(other.to_string()),
    }
}

/// Whether one rusqlite failure reports a locked database.
#[must_use]
pub const fn is_busy(error: &rusqlite::Error) -> bool {
    matches!(
        error,
        rusqlite::Error::SqliteFailure(code, _)
            if matches!(
                code.code,
                rusqlite::ErrorCode::DatabaseBusy | rusqlite::ErrorCode::DatabaseLocked
            )
    )
}

/// Whether one rusqlite failure reports unreadable database bytes.
#[must_use]
pub const fn is_unreadable(error: &rusqlite::Error) -> bool {
    matches!(
        error,
        rusqlite::Error::SqliteFailure(code, _)
            if matches!(
                code.code,
                rusqlite::ErrorCode::DatabaseCorrupt | rusqlite::ErrorCode::NotADatabase
            )
    )
}

/// Builds the lock refusal naming the configured database path.
#[must_use]
pub fn lock_outcome(path: &Path, error: &rusqlite::Error) -> PersistError {
    PersistError::Locked(format!(
        "SQLite Session database \"{}\" is locked by another process, which may be writing it; \
close every other DSH process that uses this storage root and open the Session again: {error}",
        path.display()
    ))
}

/// Ensures a directory exists with owner-only permissions.
///
/// # Errors
///
/// Returns the filesystem failure.
pub fn ensure_directory(path: &Path) -> Result<(), PersistError> {
    use std::os::unix::fs::DirBuilderExt;
    std::fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(path)
        .map_err(PersistError::Io)
}

fn create_database_file(path: &Path) -> Result<(), PersistError> {
    use std::os::unix::fs::OpenOptionsExt;
    match std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(path)
    {
        Ok(_) => Ok(()),
        Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => Ok(()),
        Err(error) => Err(PersistError::Io(error)),
    }
}

/// A short bounded backoff through the shared wait token.
pub fn backoff() {
    let token = fr_timeout::WaitToken::new();
    let _ = token.wait_until(std::time::Instant::now() + Duration::from_millis(1));
}

/// The current Unix time in milliseconds.
#[must_use]
pub fn now_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |elapsed| {
            i64::try_from(elapsed.as_millis()).unwrap_or(i64::MAX)
        })
}
