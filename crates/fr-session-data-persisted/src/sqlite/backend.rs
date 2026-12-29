//! The SQLite persistence backend: routing records, legacy JSONL takeover,
//! write leases, live-event buffering, and the `PersistedBackend` seam.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, OnceLock, Weak};
use std::time::{Duration, Instant};

use fr_session::check_session_log;
use fr_session::persist::lease::SessionWriteLease;
use fr_session::persist::read::ReadOutcome;
use fr_session::persist::{
    HandleRead, JsonlBackend, JsonlCompression, PersistError, SessionAccess,
    SessionPersistenceCapabilities, SessionSnapshot, filename,
};
use fr_session::session::SeedMode;
use fr_timeout::WaitToken;
use fr_wire::event::{SessionEvent, SessionHeader};
use fr_wire::ids::SessionId;
use sha2::{Digest, Sha256};

use super::super::backend::{
    PersistedBackend, PersistedHandle, RecoveryMode, Reservation, SqliteSettings,
};
use super::handle::{SqliteHandleInner, SqliteSessionHandle, lock};
use super::row::decode_event;
use super::store::{
    SqliteStore, StoreOpenOptions, ensure_directory, now_ms, parse_header, validate_header,
};
use crate::provider::SharedVocabulary;

/// The batch window before a routed live session batch starts writing.
const LIVE_WRITE_BATCH_MAX_DELAY_MS: u64 = 200;

/// The SQLite persistence backend.
pub struct SqliteBackend {
    root: PathBuf,
    db_path: PathBuf,
    archive_dir: PathBuf,
    legacy: Arc<JsonlBackend>,
    settings: SqliteSettings,
    compression: JsonlCompression,
    known: SharedVocabulary,
    warn: Arc<dyn Fn(String) + Send + Sync>,
    store: Mutex<Option<SqliteStore>>,
    writers: Arc<Mutex<HashMap<SessionId, Arc<SqliteHandleInner>>>>,
    published: Mutex<HashSet<SessionId>>,
    flusher: Flusher,
    closed: AtomicBool,
    self_weak: OnceLock<Weak<Self>>,
}

impl std::fmt::Debug for SqliteBackend {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SqliteBackend")
            .field("root", &self.root)
            .field("db_path", &self.db_path)
            .finish_non_exhaustive()
    }
}

impl SqliteBackend {
    /// Builds the SQLite backend over `root`.
    ///
    /// # Errors
    ///
    /// Returns the legacy JSONL backend build failure.
    pub fn new(
        root: &Path,
        known: SharedVocabulary,
        warn: Arc<dyn Fn(String) + Send + Sync>,
        settings: SqliteSettings,
        compression: JsonlCompression,
    ) -> Result<Arc<Self>, PersistError> {
        let root = if root.is_absolute() {
            root.to_path_buf()
        } else {
            std::env::current_dir()
                .map_err(PersistError::Io)?
                .join(root)
        };
        let db_path = root.join(".segments").join("sessions.sqlite");
        let archive_dir = PathBuf::from(format!("{}.cold", db_path.display()));
        let legacy = JsonlBackend::builder(&root, Arc::clone(&known))
            .compression(compression)
            .list_concurrency(settings.list_concurrency)
            .warn_hook(Arc::clone(&warn))
            .build()?;
        let writers: Arc<Mutex<HashMap<SessionId, Arc<SqliteHandleInner>>>> =
            Arc::new(Mutex::new(HashMap::new()));
        let flusher = Flusher::spawn(Arc::clone(&writers));
        let backend = Arc::new(Self {
            root,
            db_path,
            archive_dir,
            legacy,
            settings,
            compression,
            known,
            warn,
            store: Mutex::new(None),
            writers,
            published: Mutex::new(HashSet::new()),
            flusher,
            closed: AtomicBool::new(false),
            self_weak: OnceLock::new(),
        });
        let _ = backend.self_weak.set(Arc::downgrade(&backend));
        Ok(backend)
    }

    fn self_arc(&self) -> Result<Arc<Self>, PersistError> {
        self.self_weak
            .get()
            .and_then(Weak::upgrade)
            .ok_or_else(|| PersistError::Storage("SQLite backend is gone".to_owned()))
    }

    fn check_open(&self) -> Result<(), PersistError> {
        if self.closed.load(Ordering::Acquire) {
            return Err(PersistError::Storage(
                "SQLite persistence is closing".to_owned(),
            ));
        }
        Ok(())
    }

    fn busy_timeout(&self) -> Duration {
        Duration::from_millis(self.settings.busy_timeout_ms).min(Duration::from_secs(3_600))
    }

    fn open_store(&self) -> Result<SqliteStore, PersistError> {
        let options = StoreOpenOptions {
            root: &self.root,
            path: &self.db_path,
            archive_dir: &self.archive_dir,
            compression: self.compression,
            busy_timeout: self.busy_timeout(),
            cold_after_days: self.settings.cold_after_days,
        };
        let result = SqliteStore::open(&options, Arc::clone(&self.known), &self.warn);
        match result {
            Ok(store) => Ok(store),
            Err(PersistError::Corruption(message))
                if self.settings.recovery == RecoveryMode::Replace =>
            {
                if self.set_aside() {
                    SqliteStore::open(&options, Arc::clone(&self.known), &self.warn)
                } else {
                    Err(PersistError::Corruption(message))
                }
            }
            Err(error) => Err(error),
        }
    }

    fn ensure_open(&self) -> Result<(), PersistError> {
        self.check_open()?;
        let mut guard = lock(&self.store);
        if guard.is_some() {
            return Ok(());
        }
        let store = self.open_store()?;
        *guard = Some(store);
        drop(guard);
        let _ = self.run_archive_pass(now_ms());
        Ok(())
    }

    fn ensure_open_if_exists(&self) -> Result<bool, PersistError> {
        self.check_open()?;
        let mut guard = lock(&self.store);
        if guard.is_some() {
            return Ok(true);
        }
        if !self.db_path.exists() {
            return Ok(false);
        }
        let store = self.open_store()?;
        *guard = Some(store);
        drop(guard);
        let _ = self.run_archive_pass(now_ms());
        Ok(true)
    }

    #[expect(
        clippy::significant_drop_tightening,
        reason = "the store mutex must stay held across the operation"
    )]
    fn with_store<T>(
        &self,
        operation: impl FnOnce(&mut SqliteStore) -> Result<T, PersistError>,
    ) -> Result<T, PersistError> {
        self.ensure_open()?;
        let mut guard = lock(&self.store);
        let Some(store) = guard.as_mut() else {
            return Err(PersistError::Storage("SQLite store is not open".to_owned()));
        };
        operation(store)
    }

    #[expect(
        clippy::significant_drop_tightening,
        reason = "the store mutex must stay held across the operation"
    )]
    fn with_store_if_exists<T>(
        &self,
        operation: impl FnOnce(&mut SqliteStore) -> Result<T, PersistError>,
    ) -> Result<Option<T>, PersistError> {
        if !self.ensure_open_if_exists()? {
            return Ok(None);
        }
        let mut guard = lock(&self.store);
        let Some(store) = guard.as_mut() else {
            return Ok(None);
        };
        operation(store).map(Some)
    }

    fn run_archive_pass(&self, now: i64) -> Result<(), PersistError> {
        // Open first: `ensure_open_if_exists` may itself run the pass once after
        // opening, and taking the writers lock before the open would re-enter it
        // (writers → store order).
        if !self.ensure_open_if_exists()? {
            return Ok(());
        }
        // Hold the writers lock across the pass (lock order: writers → store):
        // a writer registered after a pre-snapshot could buffer events while the
        // archive evicts the stored prefix (dsh's single-threaded event loop
        // makes the check and the eviction atomic). Holding the guard keeps
        // registration out of the window without locking it again from the
        // `is_open` closure.
        let writers = lock(&self.writers);
        let _ = self.with_store_if_exists(|store| {
            store.archive_pass(now, &|id| writers.contains_key(id))
        })?;
        Ok(())
    }

    /// Runs one cold-archive pass over idle sessions (test/internal face).
    ///
    /// # Errors
    ///
    /// Returns the SQL refusal.
    pub fn archive_pass(&self, now: i64) -> Result<(), PersistError> {
        self.run_archive_pass(now)
    }

    /// Compacts the database on a separate connection (internal capability).
    ///
    /// # Errors
    ///
    /// Returns the lock or storage refusal.
    pub fn compact_storage(&self) -> Result<super::store::Compaction, PersistError> {
        self.with_store(|store| store.compact_storage())
    }

    fn marker_path(&self, id: &SessionId) -> PathBuf {
        self.root
            .join(".segments")
            .join(format!("{}.json", sha256_hex(id.as_str())))
    }

    fn validate_marker(&self, text: &str, path: &Path, id: &SessionId) -> Result<(), PersistError> {
        let value: serde_json::Value = serde_json::from_str(text).map_err(|error| {
            PersistError::Corruption(format!(
                "Stored Segment routing record is invalid: {}: {error}",
                path.display()
            ))
        })?;
        let stored_id = value.get("id").and_then(serde_json::Value::as_str);
        let database = value.get("database").and_then(serde_json::Value::as_str);
        if stored_id.is_none() || database.is_none() {
            return Err(PersistError::Corruption(format!(
                "Stored Segment routing record is invalid: {}",
                path.display()
            )));
        }
        if stored_id != Some(id.as_str())
            || database != Some(self.db_path.to_string_lossy().as_ref())
        {
            return Err(PersistError::Storage(
                "Recorded Segment storage differs from the configured database; restore the original configuration"
                    .to_owned(),
            ));
        }
        Ok(())
    }

    fn publish(&self, id: &SessionId) -> Result<(), PersistError> {
        if lock(&self.published).contains(id) {
            return Ok(());
        }
        let directory = self.root.join(".segments");
        ensure_directory(&directory)?;
        let path = self.marker_path(id);
        if path.exists() {
            let text = read_marker_text(&path)?;
            self.validate_marker(&text, &path, id)?;
            lock(&self.published).insert(id.clone());
            return Ok(());
        }
        let temporary = directory.join(format!(".route-{}.tmp", uuid::Uuid::new_v4()));
        {
            use std::io::Write;
            use std::os::unix::fs::OpenOptionsExt;
            let mut file = std::fs::OpenOptions::new()
                .write(true)
                .create_new(true)
                .mode(0o600)
                .open(&temporary)
                .map_err(PersistError::Io)?;
            let body = serde_json::json!({
                "id": id.as_str(),
                "database": self.db_path.to_string_lossy(),
            });
            file.write_all(body.to_string().as_bytes())
                .and_then(|()| file.write_all(b"\n"))
                .and_then(|()| file.sync_all())
                .map_err(PersistError::Io)?;
        }
        let link_result = std::fs::hard_link(&temporary, &path);
        let _ = std::fs::remove_file(&temporary);
        match link_result {
            Ok(()) => {}
            Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {
                let text = read_marker_text(&path)?;
                self.validate_marker(&text, &path, id)?;
            }
            Err(error) => return Err(PersistError::Io(error)),
        }
        if let Ok(handle) = std::fs::File::open(&directory) {
            let _ = handle.sync_all();
        }
        lock(&self.published).insert(id.clone());
        Ok(())
    }

    fn assert_routing_database(&self) -> Result<(), PersistError> {
        if self.db_path.exists() || lock(&self.store).is_some() {
            return Ok(());
        }
        let directory = self.root.join(".segments");
        let records: Vec<String> = match std::fs::read_dir(&directory) {
            Ok(entries) => entries
                .filter_map(Result::ok)
                .filter_map(|entry| entry.file_name().into_string().ok())
                .filter(|name| is_json_record(name))
                .collect(),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(()),
            Err(error) => return Err(PersistError::Io(error)),
        };
        if records.is_empty() {
            return Ok(());
        }
        if self.settings.recovery == RecoveryMode::Replace {
            (self.warn)(format!(
                "SQLite Session database \"{}\" is missing while {} routing record(s) remain; \
a new empty database replaces it. The Sessions those records name stay recoverable from a backup, \
because the records are kept and a restored database is read through them",
                self.db_path.display(),
                records.len()
            ));
            return Ok(());
        }
        Err(PersistError::Storage(
            "The Segment database is missing but routing records remain; restore the database before using Sessions"
                .to_owned(),
        ))
    }

    fn set_aside(&self) -> bool {
        let stamp = now_ms().to_string();
        let aside = PathBuf::from(format!("{}.unreadable-{stamp}", self.db_path.display()));
        let pairs = [
            (self.db_path.clone(), aside.clone()),
            (
                PathBuf::from(format!("{}-wal", self.db_path.display())),
                PathBuf::from(format!("{}-wal", aside.display())),
            ),
            (
                PathBuf::from(format!("{}-shm", self.db_path.display())),
                PathBuf::from(format!("{}-shm", aside.display())),
            ),
            (
                self.archive_dir.clone(),
                PathBuf::from(format!("{}.cold", aside.display())),
            ),
        ];
        for (from, to) in pairs {
            match std::fs::rename(&from, &to) {
                Ok(()) => {}
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
                Err(_) => return false,
            }
        }
        let records = self.root.join(".segments");
        if let Ok(entries) = std::fs::read_dir(&records) {
            for entry in entries.filter_map(Result::ok) {
                let name = entry.file_name();
                let Some(name) = name.to_str() else {
                    continue;
                };
                if !is_json_record(name) {
                    continue;
                }
                let from = entry.path();
                let to = records.join(format!("{name}.unreadable-{stamp}"));
                match std::fs::rename(&from, &to) {
                    Ok(()) => {}
                    Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
                    Err(_) => return false,
                }
            }
        }
        (self.warn)(format!(
            "SQLite Session database \"{}\" cannot be read; it and the routing records naming its \
Sessions were moved to \"{}\". A new empty database replaces it, and the moved files hold every \
stored Session",
            self.db_path.display(),
            aside
                .file_name()
                .map_or_else(String::new, |name| name.to_string_lossy().into_owned())
        ));
        true
    }

    pub(super) fn acquire_write_lease(
        &self,
        header: &SessionHeader,
        created: bool,
    ) -> Result<WriteLease, PersistError> {
        let lock_root = PathBuf::from(format!("{}.session-locks", self.db_path.display()));
        let dir = lock_root.join(sha256_hex(header.id.as_str()));
        ensure_directory(&dir)?;
        let db_lease = SessionWriteLease::acquire(&dir, &header.id)?;
        if created && self.legacy.stat(&header.id)?.is_some() {
            let mut db_lease = db_lease;
            let _ = db_lease.release();
            return Err(PersistError::AlreadyExists(format!(
                "session \"{}\" already exists",
                header.id.as_str()
            )));
        }
        let artifact_dir = filename::session_dir(&self.root, header.cwd.as_deref(), &header.id)?;
        let artifact_lease = match SessionWriteLease::acquire(&artifact_dir, &header.id) {
            Ok(lease) => lease,
            Err(error) => {
                let mut db_lease = db_lease;
                let _ = db_lease.release();
                return Err(error);
            }
        };
        Ok(WriteLease {
            db_lease,
            artifact_lease,
        })
    }

    fn register_writer(&self, inner: Arc<SqliteHandleInner>) {
        lock(&self.writers).insert(inner.header.id.clone(), inner);
    }

    pub(super) fn unregister_writer(&self, id: &SessionId, inner: &SqliteHandleInner) {
        let mut writers = lock(&self.writers);
        if writers
            .get(id)
            .is_some_and(|existing| std::ptr::eq(Arc::as_ptr(existing), inner))
        {
            writers.remove(id);
        }
    }

    pub(super) fn discard_pending(&self, id: &SessionId) {
        let mut guard = lock(&self.store);
        if let Some(store) = guard.as_mut() {
            store.discard_pending(id);
        }
    }

    pub(super) fn append_events(
        &self,
        header: &SessionHeader,
        events: &[SessionEvent],
    ) -> Result<(), PersistError> {
        self.with_store(|store| store.append_events(header, events))?;
        self.publish(&header.id)?;
        Ok(())
    }

    pub(super) fn materialize(&self, header: &SessionHeader) -> Result<(), PersistError> {
        self.with_store(|store| store.materialize(header))?;
        self.publish(&header.id)?;
        Ok(())
    }

    pub(super) fn read_events(
        &self,
        header: &SessionHeader,
        offset: u64,
        length: u64,
    ) -> Result<HandleRead, PersistError> {
        let result = self.with_store(|store| store.read_events(header, offset, length))?;
        let rows = match result {
            super::store::ReadResult::Rows { rows, .. } => rows,
            super::store::ReadResult::Cold { .. } => {
                self.with_store(|store| {
                    let meta = store.row(&header.id)?.ok_or_else(|| {
                        PersistError::NotFound(format!(
                            "session \"{}\" not found",
                            header.id.as_str()
                        ))
                    })?;
                    store.warm(header, &meta)
                })?;
                match self.with_store(|store| store.read_events(header, offset, length))? {
                    super::store::ReadResult::Rows { rows, .. } => rows,
                    super::store::ReadResult::Cold { .. } => {
                        return Err(PersistError::Corruption(
                            "Cold Session payloads were not restored".to_owned(),
                        ));
                    }
                }
            }
        };
        let known = lock(&self.known).clone();
        let mut events = Vec::with_capacity(rows.len());
        for row in &rows {
            events.push(decode_event(row, &known)?);
        }
        Ok(HandleRead { events })
    }

    fn import_legacy(
        &self,
        id: &SessionId,
        access: SessionAccess,
    ) -> Result<(SessionHeader, Option<WriteLease>), PersistError> {
        let snapshot = self.legacy.stat(id)?.ok_or_else(|| {
            PersistError::NotFound(format!("session \"{}\" not found", id.as_str()))
        })?;
        let header = snapshot.header;
        let deadline = Instant::now() + self.busy_timeout();
        let lease = loop {
            match self.acquire_write_lease(&header, false) {
                Ok(lease) => break lease,
                Err(PersistError::AlreadyOwned(_))
                    if access == SessionAccess::Read && Instant::now() < deadline =>
                {
                    super::store::backoff();
                }
                Err(error) => return Err(error),
            }
        };
        let outcome = match self.legacy.cold_read(id) {
            Ok(Some(outcome)) => outcome,
            Ok(None) => {
                let mut lease = lease;
                let _ = lease.release();
                return Err(PersistError::NotFound(format!(
                    "session \"{}\" not found",
                    id.as_str()
                )));
            }
            Err(error) => {
                let mut lease = lease;
                let _ = lease.release();
                return Err(error);
            }
        };
        if outcome.torn_truncate_to.is_some() || !outcome.recovered_tail.is_empty() {
            let mut lease = lease;
            let _ = lease.release();
            return Err(PersistError::Corruption(
                "session import: the JSONL file has a torn tail; repair it before importing"
                    .to_owned(),
            ));
        }
        let log = match check_session_log(
            outcome.meta.clone(),
            outcome.events.clone(),
            outcome.inherited_event_count,
            SeedMode::Snapshot,
        ) {
            Ok(log) => log,
            Err(error) => {
                let mut lease = lease;
                let _ = lease.release();
                return Err(PersistError::Corruption(error.to_string()));
            }
        };
        let imported = self.with_store(|store| {
            store.import_legacy(&log.header, log.inherited_event_count, &log.events)
        });
        if let Err(error) = imported {
            let mut lease = lease;
            let _ = lease.release();
            return Err(error);
        }
        if let Err(error) = self.publish(id) {
            let mut lease = lease;
            let _ = lease.release();
            return Err(error);
        }
        if access == SessionAccess::Write {
            Ok((log.header, Some(lease)))
        } else {
            let mut lease = lease;
            lease.release()?;
            Ok((log.header, None))
        }
    }

    fn ensure_sqlite_session(&self, id: &SessionId) -> Result<Option<SessionHeader>, PersistError> {
        let existing = self.with_store_if_exists(|store| store.row(id))?.flatten();
        if let Some(meta) = existing {
            let header = parse_header(id, &meta.header)?;
            if header.id != *id {
                return Err(PersistError::Corruption(
                    "SQLite Session identity mismatch".to_owned(),
                ));
            }
            return Ok(Some(header));
        }
        if self.legacy.stat(id)?.is_some() {
            let (header, _) = self.import_legacy(id, SessionAccess::Read)?;
            return Ok(Some(header));
        }
        Ok(None)
    }

    fn open_sqlite(
        &self,
        header: SessionHeader,
        meta: &super::store::Metadata,
        access: SessionAccess,
        lease: Option<WriteLease>,
    ) -> Result<Box<dyn PersistedHandle>, PersistError> {
        let stored_count = u64::try_from(meta.event_count).unwrap_or(0);
        if access == SessionAccess::Write {
            if lock(&self.writers).contains_key(&header.id) {
                return Err(PersistError::AlreadyOwned(format!(
                    "session \"{}\" is already owned by an active write handle",
                    header.id.as_str()
                )));
            }
            let lease = match lease {
                Some(lease) => lease,
                None => self.acquire_write_lease(&header, false)?,
            };
            let cold = self.with_store(|store| store.cold_row(&header.id))?;
            if cold.is_some() {
                self.with_store(|store| store.warm(&header, meta))?;
            }
            let _ = self.with_store(|store| store.touch(&header.id));
            let inner = SqliteHandleInner::new(
                self.self_arc()?,
                header,
                access,
                u64::try_from(meta.inherited_count).unwrap_or(0),
                false,
                stored_count,
                Some(lease),
            );
            self.register_writer(Arc::clone(&inner));
            Ok(Box::new(SqliteSessionHandle::new(inner)))
        } else {
            if let Some(mut lease) = lease {
                lease.release()?;
            }
            let inner = SqliteHandleInner::new(
                self.self_arc()?,
                header,
                access,
                u64::try_from(meta.inherited_count).unwrap_or(0),
                false,
                stored_count,
                None,
            );
            Ok(Box::new(SqliteSessionHandle::new(inner)))
        }
    }

    fn open_pending(
        &self,
        pending: super::store::PendingCreate,
        access: SessionAccess,
    ) -> Result<Box<dyn PersistedHandle>, PersistError> {
        if access == SessionAccess::Write && lock(&self.writers).contains_key(&pending.header.id) {
            return Err(PersistError::AlreadyOwned(format!(
                "session \"{}\" is already owned by an active write handle",
                pending.header.id.as_str()
            )));
        }
        let inner = SqliteHandleInner::new(
            self.self_arc()?,
            pending.header,
            access,
            pending.inherited_count,
            access == SessionAccess::Write,
            0,
            None,
        );
        if access == SessionAccess::Write {
            self.register_writer(Arc::clone(&inner));
        }
        Ok(Box::new(SqliteSessionHandle::new(inner)))
    }

    fn stat_sqlite(&self, id: &SessionId) -> Result<Option<SessionSnapshot>, PersistError> {
        Ok(self.with_store_if_exists(|store| store.stat(id))?.flatten())
    }

    fn read_full_outcome(&self, id: &SessionId) -> Result<Option<ReadOutcome>, PersistError> {
        let Some(header) = self.ensure_sqlite_session(id)? else {
            return Ok(None);
        };
        let outcome = self.with_store(|store| store.cold_read(&header))?;
        Ok(Some(outcome))
    }
}

impl PersistedBackend for SqliteBackend {
    fn create(
        &self,
        header: &SessionHeader,
        inherited_event_count: u64,
    ) -> Result<Box<dyn PersistedHandle>, PersistError> {
        validate_header(header, inherited_event_count)?;
        if self.legacy.stat(&header.id)?.is_some() {
            return Err(PersistError::AlreadyExists(format!(
                "session \"{}\" already exists",
                header.id.as_str()
            )));
        }
        self.with_store(|store| store.create_pending(header, inherited_event_count))?;
        let inner = SqliteHandleInner::new(
            self.self_arc()?,
            header.clone(),
            SessionAccess::Write,
            inherited_event_count,
            true,
            0,
            None,
        );
        self.register_writer(Arc::clone(&inner));
        Ok(Box::new(SqliteSessionHandle::new(inner)))
    }

    fn create_fork(
        &self,
        header: &SessionHeader,
        inherited_event_count: u64,
        parent: &fr_session_data::ParentSource,
        continuation: &[SessionEvent],
    ) -> Result<Box<dyn PersistedHandle>, PersistError> {
        validate_header(header, inherited_event_count)?;
        if self.legacy.stat(&header.id)?.is_some() {
            return Err(PersistError::AlreadyExists(format!(
                "session \"{}\" already exists",
                header.id.as_str()
            )));
        }
        let parent_row = self.with_store(|store| store.row(&parent.session_id))?;
        if let Some(parent_meta) = parent_row
            && self
                .with_store(|store| store.cold_row(&parent.session_id))?
                .is_some()
        {
            let parent_header = parse_header(&parent.session_id, &parent_meta.header)?;
            self.with_store(|store| store.warm(&parent_header, &parent_meta))?;
        }
        self.with_store(|store| {
            store.create_fork(header, inherited_event_count, parent, continuation)
        })?;
        self.publish(&header.id)?;
        let stored_count = inherited_event_count
            .saturating_add(u64::try_from(continuation.len()).unwrap_or(u64::MAX));
        let inner = SqliteHandleInner::new(
            self.self_arc()?,
            header.clone(),
            SessionAccess::Write,
            inherited_event_count,
            true,
            stored_count,
            None,
        );
        self.register_writer(Arc::clone(&inner));
        Ok(Box::new(SqliteSessionHandle::new(inner)))
    }

    fn open(
        &self,
        id: &SessionId,
        access: SessionAccess,
    ) -> Result<Box<dyn PersistedHandle>, PersistError> {
        self.ensure_open()?;
        let pending = self.with_store(|store| Ok(store.pending_header(id).cloned()))?;
        if let Some(pending) = pending {
            return self.open_pending(pending, access);
        }
        let row = self.with_store(|store| store.row(id))?;
        if let Some(meta) = row {
            let header = parse_header(id, &meta.header)?;
            if header.id != *id {
                return Err(PersistError::Corruption(
                    "SQLite Session identity mismatch".to_owned(),
                ));
            }
            return self.open_sqlite(header, &meta, access, None);
        }
        if self.legacy.stat(id)?.is_some() {
            let (header, lease) = self.import_legacy(id, access)?;
            let meta = self.with_store(|store| store.row(id))?.ok_or_else(|| {
                PersistError::NotFound(format!("session \"{}\" not found", id.as_str()))
            })?;
            return self.open_sqlite(header, &meta, access, lease);
        }
        Err(PersistError::NotFound(format!(
            "session \"{}\" not found",
            id.as_str()
        )))
    }

    fn list(&self) -> Result<Vec<SessionSnapshot>, PersistError> {
        self.assert_routing_database()?;
        let directory = self.root.join(".segments");
        let (segmented, omitted) = self
            .with_store_if_exists(|store| store.scan())?
            .unwrap_or_default();
        let legacy_entries = self.legacy.list()?;
        let mut known: HashSet<SessionId> = segmented
            .iter()
            .map(|snapshot| snapshot.header.id.clone())
            .collect();
        known.extend(omitted);
        let routed: HashSet<String> = known
            .iter()
            .map(|id| format!("{}.json", sha256_hex(id.as_str())))
            .collect();
        let names: Vec<String> = std::fs::read_dir(&directory).map_or_else(
            |_| Vec::new(),
            |entries| {
                entries
                    .filter_map(Result::ok)
                    .filter_map(|entry| entry.file_name().into_string().ok())
                    .collect()
            },
        );
        for name in names {
            if is_json_record(&name) && !routed.contains(&name) {
                return Err(PersistError::Storage(
                    "Recorded Segment Session is missing; restore its database before listing Sessions"
                        .to_owned(),
                ));
            }
        }
        let mut result: Vec<SessionSnapshot> = legacy_entries
            .into_iter()
            .filter(|entry| !known.contains(&entry.header.id))
            .collect();
        result.extend(segmented);
        Ok(result)
    }

    fn stat(&self, id: &SessionId) -> Result<Option<SessionSnapshot>, PersistError> {
        let marker = self.marker_path(id);
        if marker.exists() {
            let text = read_marker_text(&marker)?;
            self.validate_marker(&text, &marker, id)?;
            self.assert_routing_database()?;
            let snapshot = self.stat_sqlite(id)?;
            return snapshot.map_or_else(
                || {
                    if self.db_path.exists() {
                        Err(PersistError::NotFound(format!(
                            "session \"{}\" not found",
                            id.as_str()
                        )))
                    } else {
                        Err(PersistError::Storage(
                            "Recorded Segment database is missing; restore it before opening the Session"
                                .to_owned(),
                        ))
                    }
                },
                |snapshot| Ok(Some(snapshot)),
            );
        }
        self.assert_routing_database()?;
        if let Some(snapshot) = self.stat_sqlite(id)? {
            return Ok(Some(snapshot));
        }
        self.legacy.stat(id)
    }

    fn delete(&self, id: &SessionId) -> Result<bool, PersistError> {
        Err(PersistError::Unsupported(format!(
            "session \"{}\" cannot be deleted: {}",
            id.as_str(),
            SessionPersistenceCapabilities::UNSUPPORTED_MESSAGE
        )))
    }

    fn cold_read(&self, id: &SessionId) -> Result<Option<Arc<ReadOutcome>>, PersistError> {
        Ok(self.read_full_outcome(id)?.map(Arc::new))
    }

    fn cold_read_with_revision(
        &self,
        id: &SessionId,
    ) -> Result<Option<(Arc<ReadOutcome>, String)>, PersistError> {
        let Some(header) = self.ensure_sqlite_session(id)? else {
            return Ok(None);
        };
        let (outcome, revision) = self.with_store(|store| {
            let outcome = store.cold_read(&header)?;
            let snapshot = store.stat(&header.id)?.ok_or_else(|| {
                PersistError::NotFound(format!("session \"{}\" not found", header.id.as_str()))
            })?;
            Ok((outcome, snapshot.revision))
        })?;
        Ok(Some((Arc::new(outcome), revision)))
    }

    fn cold_read_with_revision_uncached(
        &self,
        id: &SessionId,
    ) -> Result<Option<(Arc<ReadOutcome>, String)>, PersistError> {
        self.cold_read_with_revision(id)
    }

    fn route_live(&self, id: &SessionId, event: &SessionEvent) {
        let handle = lock(&self.writers).get(id).cloned();
        if let Some(handle) = handle
            && handle.enqueue_live(event)
        {
            self.flusher.wake();
        }
    }

    fn flush_session(&self, id: &SessionId) -> Result<(), PersistError> {
        let handle = lock(&self.writers).get(id).cloned();
        handle.map_or(Ok(()), |handle| handle.flush())
    }

    fn append_suffix(&self, id: &SessionId, suffix: &[SessionEvent]) -> Result<(), PersistError> {
        let handle = lock(&self.writers).get(id).cloned();
        handle.map_or(Ok(()), |handle| handle.append(suffix))
    }

    fn close_session(&self, id: &SessionId) -> Result<(), PersistError> {
        let handle = lock(&self.writers).get(id).cloned();
        handle.map_or(Ok(()), |handle| handle.close())
    }

    fn close_all(&self) -> Result<(), PersistError> {
        self.flusher.stop();
        let handles: Vec<Arc<SqliteHandleInner>> = lock(&self.writers).values().cloned().collect();
        let mut failures = Vec::new();
        for handle in handles {
            if let Err(error) = handle.close() {
                failures.push(error);
            }
        }
        self.closed.store(true, Ordering::Release);
        let close_result = {
            let mut guard = lock(&self.store);
            guard.take().map_or(Ok(()), |mut store| store.close())
        };
        if let Err(error) = close_result {
            failures.push(error);
        }
        if let Err(error) = self.legacy.close_all() {
            failures.push(error);
        }
        if failures.is_empty() {
            Ok(())
        } else {
            Err(PersistError::Aggregate {
                message: "SQLite disposal failed".to_owned(),
                errors: failures,
            })
        }
    }

    fn has_writer(&self, id: &SessionId) -> bool {
        if lock(&self.writers).contains_key(id) {
            return true;
        }
        lock(&self.store)
            .as_ref()
            .is_some_and(|store| store.pending_header(id).is_some())
    }

    fn capabilities(&self) -> SessionPersistenceCapabilities {
        SessionPersistenceCapabilities { delete: false }
    }

    fn reserve_deletion(&self, id: &SessionId) -> Result<Box<dyn Reservation>, PersistError> {
        Err(PersistError::Unsupported(format!(
            "session \"{}\" cannot be deleted: {}",
            id.as_str(),
            SessionPersistenceCapabilities::UNSUPPORTED_MESSAGE
        )))
    }

    fn declare_types(&self, types: &[String]) -> Result<(), String> {
        lock(&self.known)
            .declare(types)
            .map_err(|error| error.to_string())
    }

    fn ensure_event_types(&self, types: &[String]) -> Result<(), String> {
        let mut known = lock(&self.known);
        let fresh: Vec<String> = types
            .iter()
            .filter(|name| !known.knows(name))
            .cloned()
            .collect();
        known.declare(&fresh).map_err(|error| error.to_string())
    }

    fn knows_type(&self, name: &str) -> bool {
        lock(&self.known).knows(name)
    }

    fn run_archive_pass(&self, now: i64) -> Result<(), PersistError> {
        self.archive_pass(now)
    }

    fn compact_storage(&self) -> Result<(), PersistError> {
        Self::compact_storage(self).map(|_| ())
    }
}

/// One held SQLite write lease: database-wide Session ownership plus the
/// artifact lease.
pub(super) struct WriteLease {
    db_lease: SessionWriteLease,
    artifact_lease: SessionWriteLease,
}

impl WriteLease {
    pub(super) fn release(&mut self) -> Result<(), PersistError> {
        let db = self.db_lease.release();
        let artifact = self.artifact_lease.release();
        match (db, artifact) {
            (Ok(()), Ok(())) => Ok(()),
            (Err(error), Ok(())) | (Ok(()), Err(error)) => Err(error),
            (Err(first), Err(second)) => Err(PersistError::Aggregate {
                message: "SQLite write ownership release failed".to_owned(),
                errors: vec![first, second],
            }),
        }
    }
}

/// The background live-write flusher.
struct Flusher {
    token: Arc<WaitToken>,
    closed: Arc<AtomicBool>,
    thread: Option<std::thread::JoinHandle<()>>,
}

impl Flusher {
    fn spawn(writers: Arc<Mutex<HashMap<SessionId, Arc<SqliteHandleInner>>>>) -> Self {
        let token = Arc::new(WaitToken::new());
        let closed = Arc::new(AtomicBool::new(false));
        let thread_token = Arc::clone(&token);
        let thread_closed = Arc::clone(&closed);
        let thread = std::thread::Builder::new()
            .name("fr-sqlite-flusher".to_owned())
            .spawn(move || {
                loop {
                    thread_token.reset();
                    let deadline =
                        Instant::now() + Duration::from_millis(LIVE_WRITE_BATCH_MAX_DELAY_MS);
                    let _ = thread_token.wait_until(deadline);
                    if thread_closed.load(Ordering::Acquire) {
                        break;
                    }
                    let handles: Vec<Arc<SqliteHandleInner>> =
                        lock(&writers).values().cloned().collect();
                    for handle in handles {
                        let _ = handle.drain_live();
                    }
                }
            })
            .ok();
        Self {
            token,
            closed,
            thread,
        }
    }

    fn wake(&self) {
        self.token.signal();
    }

    fn stop(&self) {
        self.closed.store(true, Ordering::Release);
        self.token.signal();
    }
}

impl Drop for Flusher {
    fn drop(&mut self) {
        self.closed.store(true, Ordering::Release);
        self.token.signal();
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

fn read_marker_text(path: &Path) -> Result<String, PersistError> {
    let bytes = fr_fs_util::read_bounded(path, fr_fs_util::CONFIG_LIMIT, "session routing record")
        .map_err(|error| PersistError::Io(error.into_io()))?;
    String::from_utf8(bytes)
        .map_err(|error| PersistError::Corruption(format!("routing record is not UTF-8: {error}")))
}

fn is_json_record(name: &str) -> bool {
    std::path::Path::new(name)
        .extension()
        .is_some_and(|extension| extension.eq_ignore_ascii_case("json"))
}

fn sha256_hex(text: &str) -> String {
    let mut hasher = Sha256::new();
    hasher.update(text.as_bytes());
    format!("{:x}", hasher.finalize())
}
