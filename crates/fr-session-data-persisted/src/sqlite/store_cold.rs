//! Cold archive, restore, and explicit compaction for the SQLite store.

use std::path::PathBuf;

use fr_session::persist::lease::SessionWriteLease;
use fr_session::persist::{PersistError, filename};
use fr_wire::event::SessionHeader;
use fr_wire::ids::SessionId;
use rusqlite::types::Value;
use rusqlite::{Connection, TransactionBehavior, params};
use sha2::{Digest, Sha256};

use super::cold::{ColdArchive, archive_session, read_archive};
use super::row::RowData;
use super::schema::{APPLICATION_ID, SCHEMA_VERSION};
use super::sql;
use super::store::{
    ArchiveCandidate, Compaction, Metadata, SqliteStore, ensure_directory, now_ms, parse_header,
    sqlite_error,
};

impl SqliteStore {
    /// Reads the cold archive locator of one Session's unshared root Segment.
    ///
    /// # Errors
    ///
    /// Returns the SQL refusal.
    pub fn cold_row(&self, id: &SessionId) -> Result<Option<ColdArchive>, PersistError> {
        let mut statement = self
            .conn
            .prepare_cached(sql::SQL_COLD_ARCHIVE_BY_SESSION)
            .map_err(sqlite_error)?;
        let mut rows = statement
            .query(params![id.as_str()])
            .map_err(sqlite_error)?;
        let Some(row) = rows.next().map_err(sqlite_error)? else {
            return Ok(None);
        };
        Ok(Some(ColdArchive {
            archive: row.get(1).map_err(sqlite_error)?,
            sha256: row.get(2).map_err(sqlite_error)?,
            bytes: u64::try_from(row.get::<_, i64>(3).map_err(sqlite_error)?).unwrap_or(0),
        }))
    }

    /// Restores one cold Session's payloads into SQLite.
    ///
    /// # Errors
    ///
    /// Returns the archive, corruption, or SQL refusal.
    pub fn warm(&mut self, header: &SessionHeader, meta: &Metadata) -> Result<(), PersistError> {
        let Some(locator) = self.cold_row(&header.id)? else {
            return Ok(());
        };
        let known = self
            .known
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clone();
        let snapshot = read_archive(&self.archive_dir, &locator, &known)?;
        if snapshot.meta != *header
            || i64::try_from(snapshot.inherited_event_count).unwrap_or(-1) != meta.inherited_count
            || i64::try_from(snapshot.events.len()).unwrap_or(-1) != meta.event_count
        {
            return Err(PersistError::Corruption(format!(
                "Session \"{}\" cold archive does not match its SQLite metadata",
                header.id.as_str()
            )));
        }
        let encoded = self.encode_batch(&snapshot.events)?;
        let warn = std::sync::Arc::clone(&self.warn);
        let Self {
            conn,
            derived,
            archive_dir,
            ..
        } = self;
        let tx = conn
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(sqlite_error)?;
        let current = {
            let mut statement = tx
                .prepare_cached(sql::SQL_COLD_ARCHIVE_BY_SESSION)
                .map_err(sqlite_error)?;
            let mut rows = statement
                .query(params![header.id.as_str()])
                .map_err(sqlite_error)?;
            match rows.next().map_err(sqlite_error)? {
                Some(row) => Some(row.get::<_, String>(1).map_err(sqlite_error)?),
                None => None,
            }
        };
        if current.as_deref() != Some(locator.archive.as_str()) {
            tx.commit().map_err(sqlite_error)?;
            return Ok(());
        }
        let segment_id = meta.head_segment_id;
        {
            let mut restore = tx
                .prepare_cached(sql::SQL_COLD_RESTORE)
                .map_err(sqlite_error)?;
            for event in &encoded {
                let row = &event.row;
                let data = match &row.data {
                    RowData::Text(text) => Value::Text(text.clone()),
                    RowData::Blob(bytes) => Value::Blob(bytes.clone()),
                };
                let changed = restore
                    .execute(params![
                        row.codec,
                        data,
                        segment_id,
                        i64::try_from(row.seq).unwrap_or(i64::MAX),
                        row.type_name,
                        row.time,
                        row.surface_op,
                        row.source_seqs,
                        row.ignorable,
                    ])
                    .map_err(sqlite_error)?;
                if changed != 1 {
                    return Err(PersistError::Corruption(
                        "Cold Segment is incomplete".to_owned(),
                    ));
                }
                derived
                    .insert(&tx, segment_id, row.seq, &event.derived)
                    .map_err(sqlite_error)?;
            }
        }
        tx.execute(sql::SQL_COLD_FORGET, params![segment_id])
            .map_err(sqlite_error)?;
        let now = now_ms();
        tx.execute(sql::SQL_COLD_TOUCH, params![now, header.id.as_str(), now])
            .map_err(sqlite_error)?;
        tx.commit().map_err(sqlite_error)?;
        let path = archive_dir.join(format!("{}.jsonl.zst", locator.archive));
        match std::fs::remove_file(&path) {
            Ok(()) => {}
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(error) => {
                (warn)(format!(
                    "SQLite Session archive cleanup failed for {}: {error}",
                    path.display()
                ));
            }
        }
        Ok(())
    }

    /// Advances the idle watermark when unset or older than one hour.
    ///
    /// # Errors
    ///
    /// Returns the SQL refusal.
    pub fn touch(&mut self, id: &SessionId) -> Result<(), PersistError> {
        if self.cold_after_days == 0 {
            return Ok(());
        }
        let now = now_ms();
        let result = self.conn.execute(
            sql::SQL_COLD_TOUCH,
            params![now, id.as_str(), now - 3_600_000],
        );
        match result {
            Ok(_) => Ok(()),
            Err(error) if super::store::is_busy(&error) => {
                (self.warn)(format!(
                    "SQLite Session archive maintenance failed: {error}"
                ));
                Ok(())
            }
            Err(error) => Err(sqlite_error(error)),
        }
    }

    /// Runs one cold-archive pass over idle Sessions.
    ///
    /// # Errors
    ///
    /// Returns the SQL refusal.
    pub fn archive_pass(
        &mut self,
        now: i64,
        is_open: &dyn Fn(&SessionId) -> bool,
    ) -> Result<(), PersistError> {
        if self.cold_after_days == 0 {
            return Ok(());
        }
        let age_ms = i64::from(self.cold_after_days).saturating_mul(86_400_000);
        let cutoff = now.saturating_sub(age_ms);
        let mut after = 0_i64;
        loop {
            let candidates = self.cold_candidates(after, cutoff, 32)?;
            for candidate in &candidates {
                after = candidate.session_key;
                if is_open(&candidate.session_id) {
                    continue;
                }
                if let Err(error) = self.archive_candidate(candidate, is_open) {
                    (self.warn)(format!(
                        "SQLite Session archive maintenance failed: {error}"
                    ));
                }
            }
            if candidates.len() < 32 {
                return Ok(());
            }
        }
    }

    fn cold_candidates(
        &self,
        after: i64,
        cutoff: i64,
        limit: i64,
    ) -> Result<Vec<ArchiveCandidate>, PersistError> {
        let mut statement = self
            .conn
            .prepare_cached(sql::SQL_COLD_CANDIDATES)
            .map_err(sqlite_error)?;
        let rows = statement
            .query_map(params![after, cutoff, cutoff, limit], |row| {
                Ok(ArchiveCandidate {
                    session_key: row.get(0)?,
                    session_id: SessionId::new(row.get::<_, String>(1)?),
                    header: row.get(2)?,
                    head_segment_id: row.get(3)?,
                    inherited_count: row.get(4)?,
                    last_opened_at: row.get(5)?,
                    event_count: row.get(6)?,
                })
            })
            .map_err(sqlite_error)?;
        let mut candidates = Vec::new();
        for row in rows {
            candidates.push(row.map_err(sqlite_error)?);
        }
        Ok(candidates)
    }

    fn archive_candidate(
        &mut self,
        candidate: &ArchiveCandidate,
        is_open: &dyn Fn(&SessionId) -> bool,
    ) -> Result<(), PersistError> {
        if is_open(&candidate.session_id) {
            return Ok(());
        }
        let header = parse_header(&candidate.session_id, &candidate.header)?;
        let mut lease = self.acquire_lease(&header)?;
        let result = self.archive_candidate_locked(candidate, &header, is_open);
        let release = lease.release();
        result?;
        release
    }

    fn archive_candidate_locked(
        &mut self,
        candidate: &ArchiveCandidate,
        header: &SessionHeader,
        is_open: &dyn Fn(&SessionId) -> bool,
    ) -> Result<(), PersistError> {
        if is_open(&candidate.session_id) {
            return Ok(());
        }
        let (events, inherited, _) = self.read_full(header)?;
        let event_count = u64::try_from(candidate.event_count).unwrap_or(0);
        ensure_directory(&self.archive_dir)?;
        let Some(archive) =
            archive_session(&self.archive_dir, header, inherited, &events, event_count)?
        else {
            return Ok(());
        };
        let Self {
            conn, archive_dir, ..
        } = self;
        let tx = conn
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(sqlite_error)?;
        let recorded = tx
            .execute(
                sql::SQL_COLD_RECORD,
                params![
                    archive.archive,
                    archive.sha256,
                    i64::try_from(archive.bytes).unwrap_or(i64::MAX),
                    candidate.session_id.as_str(),
                    candidate.head_segment_id,
                    candidate.event_count,
                    candidate.last_opened_at,
                ],
            )
            .map_err(sqlite_error)?;
        if recorded == 0 {
            tx.commit().map_err(sqlite_error)?;
            let path = archive_dir.join(format!("{}.jsonl.zst", archive.archive));
            let _ = std::fs::remove_file(path);
            return Ok(());
        }
        let evicted = tx
            .execute(sql::SQL_COLD_EVICT, params![candidate.head_segment_id])
            .map_err(sqlite_error)?;
        if evicted != usize::try_from(candidate.event_count).unwrap_or(usize::MAX) {
            drop(tx);
            let path = archive_dir.join(format!("{}.jsonl.zst", archive.archive));
            let _ = std::fs::remove_file(path);
            return Err(PersistError::Corruption(
                "Cold Segment changed during eviction".to_owned(),
            ));
        }
        tx.commit().map_err(sqlite_error)?;
        Ok(())
    }

    fn acquire_lease(&self, header: &SessionHeader) -> Result<ArchiveLease, PersistError> {
        let lock_root = PathBuf::from(format!("{}.session-locks", self.path.display()));
        let dir = lock_root.join(sha256_hex(header.id.as_str()));
        ensure_directory(&dir)?;
        let db_lease = SessionWriteLease::acquire(&dir, &header.id)?;
        let artifact_dir = filename::session_dir(&self.root, header.cwd.as_deref(), &header.id)?;
        let artifact_lease = match SessionWriteLease::acquire(&artifact_dir, &header.id) {
            Ok(lease) => lease,
            Err(error) => {
                let mut db_lease = db_lease;
                let _ = db_lease.release();
                return Err(error);
            }
        };
        Ok(ArchiveLease {
            db_lease,
            artifact_lease,
        })
    }

    /// Compacts the database on a separate connection.
    ///
    /// # Errors
    ///
    /// Returns `Locked` when another connection prevents compaction and
    /// `Storage` when the rewrite fails.
    pub fn compact_storage(&self) -> Result<Compaction, PersistError> {
        let before_bytes = database_storage_bytes(&self.path);
        let conn = Connection::open(&self.path).map_err(sqlite_error)?;
        conn.busy_timeout(std::time::Duration::from_millis(1_000))
            .map_err(sqlite_error)?;
        let application: i64 = conn
            .query_row("PRAGMA application_id", [], |row| row.get(0))
            .map_err(sqlite_error)?;
        let version: i64 = conn
            .query_row("PRAGMA user_version", [], |row| row.get(0))
            .map_err(sqlite_error)?;
        if application != APPLICATION_ID || version != SCHEMA_VERSION {
            return Err(PersistError::Storage(
                "Database identity changed before compaction".to_owned(),
            ));
        }
        conn.execute_batch("PRAGMA synchronous = FULL")
            .map_err(sqlite_error)?;
        let checkpoint = |conn: &Connection| -> Result<bool, PersistError> {
            let busy: i64 = conn
                .query_row(sql::SQL_STORE_CHECKPOINT, [], |row| row.get(0))
                .map_err(sqlite_error)?;
            Ok(busy != 0)
        };
        if checkpoint(&conn)? {
            return Err(PersistError::Locked(
                "Another SQLite connection prevents compaction; close it and retry".to_owned(),
            ));
        }
        conn.execute_batch(sql::SQL_STORE_VACUUM)
            .map_err(sqlite_error)?;
        let checkpoint_pending = checkpoint(&conn)?;
        let after_bytes = database_storage_bytes(&self.path);
        Ok(Compaction {
            before_bytes,
            after_bytes,
            checkpoint_pending,
        })
    }
}

struct ArchiveLease {
    db_lease: SessionWriteLease,
    artifact_lease: SessionWriteLease,
}

impl ArchiveLease {
    fn release(&mut self) -> Result<(), PersistError> {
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

fn sha256_hex(text: &str) -> String {
    let mut hasher = Sha256::new();
    hasher.update(text.as_bytes());
    format!("{:x}", hasher.finalize())
}

fn database_storage_bytes(path: &std::path::Path) -> u64 {
    let main = std::fs::metadata(path).map_or(0, |metadata| metadata.len());
    let wal_path = PathBuf::from(format!("{}-wal", path.display()));
    let wal = std::fs::metadata(wal_path).map_or(0, |metadata| metadata.len());
    main.saturating_add(wal)
}
