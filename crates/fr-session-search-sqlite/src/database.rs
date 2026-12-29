//! Search index lifecycle: owner-only file creation, an application-id guard
//! against clobbering other databases, and schema initialization (dsh
//! `session-search-sqlite/database.ts` 1:1).

use std::fs::OpenOptions;
use std::os::unix::fs::OpenOptionsExt;
use std::path::Path;

use fr_wire::session_search::{SessionSearchError, SessionSearchErrorCode};
use rusqlite::Connection;

use crate::sql;

/// Schema version of the disposable FTS5 search database; an index of another
/// version is reset in place.
pub const SESSION_SEARCH_SQLITE_SCHEMA_VERSION: i64 = 2;

/// SQLite `application_id` (`DSHS`) protecting canonical databases from
/// derived resets.
pub const SESSION_SEARCH_SQLITE_APPLICATION_ID: i64 = 0x4453_4853;

/// Largest WAL or rollback journal SQLite keeps after a checkpoint or commit:
/// 4 MiB.
const INDEX_JOURNAL_LIMIT_BYTES: i64 = 4 * 1024 * 1024;

/// WAL pages between automatic checkpoints: 256 pages of 16 KiB.
const INDEX_WAL_AUTOCHECKPOINT_PAGES: i64 = 256;

/// Free pages below which the index keeps its free space for reuse.
const RECLAIM_MIN_FREE_PAGES: i64 = 256;

/// Share of the file that free pages must reach before reclaiming.
const RECLAIM_MIN_FREE_SHARE: i64 = 20;

/// Free pages one reclaim pass returns at most.
const RECLAIM_PAGES_PER_PASS: i64 = 256;

/// Supported SQLite journal modes for the derived search database.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SearchJournalMode {
    /// Write-ahead logging.
    Wal,
    /// Rollback journal deleted at commit.
    Delete,
    /// Rollback journal truncated at commit.
    Truncate,
    /// Rollback journal kept after commit.
    Persist,
}

impl SearchJournalMode {
    /// Parses one wire word; `None` for an unknown mode.
    #[must_use]
    pub fn from_wire(word: &str) -> Option<Self> {
        match word {
            "wal" => Some(Self::Wal),
            "delete" => Some(Self::Delete),
            "truncate" => Some(Self::Truncate),
            "persist" => Some(Self::Persist),
            _ => None,
        }
    }

    /// The SQLite pragma word.
    #[must_use]
    pub const fn as_sql(self) -> &'static str {
        match self {
            Self::Wal => "WAL",
            Self::Delete => "DELETE",
            Self::Truncate => "TRUNCATE",
            Self::Persist => "PERSIST",
        }
    }
}

/// Tables of the schema, including the FTS5 shadow tables.
const OWNED_TABLES: [&str; 17] = [
    "search_meta",
    "sessions",
    "paths",
    "docs",
    "titles",
    "docs_fts",
    "docs_fts_data",
    "docs_fts_idx",
    "docs_fts_docsize",
    "docs_fts_config",
    "cjk_fts",
    "cjk_fts_data",
    "cjk_fts_idx",
    "cjk_fts_docsize",
    "cjk_fts_config",
    "stored_sessions",
    "writers",
];

fn index_error(message: impl Into<String>) -> SessionSearchError {
    SessionSearchError::new(SessionSearchErrorCode::IndexFailed, message)
}

/// Creates a missing index file with owner-only permissions and leaves an
/// existing one unchanged.
/// Creates the index directory with owner-only permissions (dsh
/// `mkdir(dirname(indexPath), { recursive: true, mode: 0o700 })`); an
/// existing directory keeps its mode.
#[cfg(unix)]
fn create_owner_only_directory(path: &Path) -> Result<(), SessionSearchError> {
    use std::os::unix::fs::DirBuilderExt as _;
    std::fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(path)
        .map_err(|error| {
            index_error(format!(
                "failed to create session-search index directory: {error}"
            ))
        })
}

/// Creates the index directory on non-Unix targets (no mode bits).
#[cfg(not(unix))]
fn create_owner_only_directory(path: &Path) -> Result<(), SessionSearchError> {
    std::fs::create_dir_all(path).map_err(|error| {
        index_error(format!(
            "failed to create session-search index directory: {error}"
        ))
    })
}

fn create_owner_only_file(path: &Path) -> Result<(), SessionSearchError> {
    OpenOptions::new()
        .append(true)
        .create(true)
        .mode(0o600)
        .open(path)
        .map(|_| ())
        .map_err(|error| {
            index_error(format!(
                "failed to create session-search index file: {error}"
            ))
        })
}

fn list_user_tables(conn: &Connection) -> Result<Vec<String>, SessionSearchError> {
    let mut statement = conn
        .prepare(sql::TABLES)
        .map_err(|error| index_error(format!("failed to list session-search tables: {error}")))?;
    let rows = statement
        .query_map([], |row| row.get::<_, String>(0))
        .map_err(|error| index_error(format!("failed to list session-search tables: {error}")))?;
    let mut tables = Vec::new();
    for row in rows {
        tables.push(row.map_err(|error| {
            index_error(format!("failed to read session-search table: {error}"))
        })?);
    }
    Ok(tables)
}

fn quote_identifier(name: &str) -> String {
    format!("\"{}\"", name.replace('"', "\"\""))
}

/// Opens and validates the search index (dsh `openSearchDatabase`).
///
/// # Errors
///
/// `SESSION_SEARCH_INDEX_FAILED` for an unusable path, a foreign database, or
/// a schema initialization failure.
pub fn open_search_database(
    path: &str,
    journal_mode: SearchJournalMode,
    busy_timeout_ms: u64,
) -> Result<Connection, SessionSearchError> {
    if path != ":memory:" {
        let file = Path::new(path);
        if let Some(parent) = file.parent()
            && !parent.as_os_str().is_empty()
        {
            create_owner_only_directory(parent)?;
        }
        create_owner_only_file(file)?;
    }
    let conn = Connection::open(path).map_err(|error| {
        index_error(format!(
            "failed to open SQLite session-search index: {error}"
        ))
    })?;
    match initialize(&conn, path, journal_mode, busy_timeout_ms) {
        Ok(()) => Ok(conn),
        Err(error) => Err(error),
    }
}

fn initialize(
    conn: &Connection,
    path: &str,
    journal_mode: SearchJournalMode,
    busy_timeout_ms: u64,
) -> Result<(), SessionSearchError> {
    let busy = busy_timeout_ms.min(3_600_000);
    conn.execute_batch(&format!(
        "PRAGMA page_size = 16384; PRAGMA auto_vacuum = INCREMENTAL; PRAGMA busy_timeout = {busy}; PRAGMA temp_store = MEMORY;"
    ))
    .map_err(|error| index_error(format!("failed to configure session-search index: {error}")))?;
    transaction(conn, || {
        let app_id: i64 = conn
            .query_row("PRAGMA application_id", [], |row| row.get(0))
            .map_err(|error| index_error(format!("failed to read application_id: {error}")))?;
        let version: i64 = conn
            .query_row("PRAGMA user_version", [], |row| row.get(0))
            .map_err(|error| index_error(format!("failed to read user_version: {error}")))?;
        let tables = list_user_tables(conn)?;
        if app_id != 0 && app_id != SESSION_SEARCH_SQLITE_APPLICATION_ID {
            return Err(index_error(format!(
                "session-search index at \"{path}\" belongs to another SQLite application"
            )));
        }
        if app_id == 0 && !tables.is_empty() {
            return Err(index_error(format!(
                "session-search index at \"{path}\" contains unrecognized non-empty tables"
            )));
        }
        if app_id == SESSION_SEARCH_SQLITE_APPLICATION_ID {
            let unknown: Vec<&String> = tables
                .iter()
                .filter(|name| !OWNED_TABLES.contains(&name.as_str()))
                .collect();
            if !unknown.is_empty() {
                let names: Vec<&str> = unknown.iter().map(|name| name.as_str()).collect();
                return Err(index_error(format!(
                    "session-search index at \"{path}\" contains foreign tables: {}",
                    names.join(", ")
                )));
            }
            if version != SESSION_SEARCH_SQLITE_SCHEMA_VERSION {
                if tables.iter().any(|name| name == "writers") {
                    assert_no_writers(conn)?;
                }
                reset_derived_tables(conn, &tables)?;
            }
        }
        if app_id != SESSION_SEARCH_SQLITE_APPLICATION_ID
            || version != SESSION_SEARCH_SQLITE_SCHEMA_VERSION
        {
            conn.execute_batch(&format!(
                "PRAGMA application_id = {SESSION_SEARCH_SQLITE_APPLICATION_ID};"
            ))
            .map_err(|error| index_error(format!("failed to set application_id: {error}")))?;
            conn.execute_batch(sql::SCHEMA).map_err(|error| {
                index_error(format!("failed to create session-search schema: {error}"))
            })?;
            conn.execute_batch(&format!(
                "PRAGMA user_version = {SESSION_SEARCH_SQLITE_SCHEMA_VERSION};"
            ))
            .map_err(|error| index_error(format!("failed to set user_version: {error}")))?;
        }
        Ok(())
    })?;
    conn.execute_batch(&format!(
        "PRAGMA journal_mode = {}; PRAGMA synchronous = NORMAL; PRAGMA journal_size_limit = {INDEX_JOURNAL_LIMIT_BYTES}; PRAGMA wal_autocheckpoint = {INDEX_WAL_AUTOCHECKPOINT_PAGES};",
        journal_mode.as_sql()
    ))
    .map_err(|error| index_error(format!("failed to configure session-search journal: {error}")))?;
    Ok(())
}

/// Runs one write transaction on the derived index, rolling back when `body`
/// returns an error (dsh `transaction`).
///
/// # Errors
///
/// The body's failure or a transaction control failure.
pub fn transaction<T>(
    conn: &Connection,
    body: impl FnOnce() -> Result<T, SessionSearchError>,
) -> Result<T, SessionSearchError> {
    conn.execute_batch("BEGIN IMMEDIATE").map_err(|error| {
        index_error(format!(
            "failed to begin session-search transaction: {error}"
        ))
    })?;
    match body() {
        Ok(value) => {
            conn.execute_batch("COMMIT").map_err(|error| {
                let _ = conn.execute_batch("ROLLBACK");
                index_error(format!(
                    "failed to commit session-search transaction: {error}"
                ))
            })?;
            Ok(value)
        }
        Err(error) => {
            let _ = conn.execute_batch("ROLLBACK");
            Err(error)
        }
    }
}

/// Returns free pages to the file system after deletions (dsh
/// `reclaimFreePages`).
///
/// # Errors
///
/// The pragma read or vacuum failure.
pub fn reclaim_free_pages(conn: &Connection) -> Result<bool, SessionSearchError> {
    if !reclaimable(conn)? {
        return Ok(false);
    }
    conn.execute_batch(&format!(
        "PRAGMA incremental_vacuum({RECLAIM_PAGES_PER_PASS})"
    ))
    .map_err(|error| index_error(format!("failed to reclaim session-search pages: {error}")))?;
    reclaimable(conn)
}

fn reclaimable(conn: &Connection) -> Result<bool, SessionSearchError> {
    let free: i64 = conn
        .query_row("PRAGMA freelist_count", [], |row| row.get(0))
        .map_err(|error| index_error(format!("failed to read freelist_count: {error}")))?;
    let pages: i64 = conn
        .query_row("PRAGMA page_count", [], |row| row.get(0))
        .map_err(|error| index_error(format!("failed to read page_count: {error}")))?;
    Ok(free >= RECLAIM_MIN_FREE_PAGES && free * RECLAIM_MIN_FREE_SHARE >= pages)
}

/// Drops and recreates every index table in place when the session store or
/// the field-indexing options change (dsh `rebuildDerivedTables`).
///
/// # Errors
///
/// `SESSION_SEARCH_INDEX_FAILED` when another provider still writes the index
/// or the schema reset fails.
pub fn rebuild_derived_tables(conn: &Connection) -> Result<(), SessionSearchError> {
    assert_no_writers(conn)?;
    let tables = list_user_tables(conn)?;
    reset_derived_tables(conn, &tables)?;
    conn.execute_batch(sql::SCHEMA).map_err(|error| {
        index_error(format!("failed to rebuild session-search schema: {error}"))
    })?;
    conn.execute_batch(&format!(
        "PRAGMA user_version = {SESSION_SEARCH_SQLITE_SCHEMA_VERSION};"
    ))
    .map_err(|error| index_error(format!("failed to set user_version: {error}")))?;
    Ok(())
}

fn assert_no_writers(conn: &Connection) -> Result<(), SessionSearchError> {
    let mut statement = conn
        .prepare(sql::WRITER_PIDS)
        .map_err(|error| index_error(format!("failed to read index writers: {error}")))?;
    let rows = statement
        .query_map([], |row| row.get::<_, i64>(0))
        .map_err(|error| index_error(format!("failed to read index writers: {error}")))?;
    for row in rows {
        let pid =
            row.map_err(|error| index_error(format!("failed to read index writer: {error}")))?;
        if process_runs(pid) {
            return Err(index_error(
                "another provider is using this index with a different Session store or extraction configuration; stop it or select another indexPath",
            ));
        }
    }
    Ok(())
}

fn reset_derived_tables(conn: &Connection, tables: &[String]) -> Result<(), SessionSearchError> {
    for name in ["docs_fts", "cjk_fts"] {
        conn.execute_batch(&format!("DROP TABLE IF EXISTS {name}"))
            .map_err(|error| index_error(format!("failed to drop {name}: {error}")))?;
    }
    for name in tables {
        conn.execute_batch(&format!("DROP TABLE IF EXISTS {}", quote_identifier(name)))
            .map_err(|error| index_error(format!("failed to drop {name}: {error}")))?;
    }
    Ok(())
}

/// Whether a recorded index writer still runs on this host (dsh
/// `processRuns`).
#[must_use]
pub fn process_runs(pid: i64) -> bool {
    pid > 0 && Path::new("/proc").join(pid.to_string()).exists()
}

#[cfg(test)]
mod tests;
