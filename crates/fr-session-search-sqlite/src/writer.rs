//! Index writes (dsh `session-search-sqlite/writer.ts` 1:1).
//!
//! Session headers, history paths, docs with their trigram postings, and
//! each session's latest title. Every method runs synchronously inside the
//! caller's transaction.

use fr_wire::session_search::{SessionSearchError, SessionSearchErrorCode, SessionSearchField};
use rusqlite::Connection;
use rusqlite::types::Value as SqlValue;

use crate::sql;
use crate::text::{StoredText, TextFolder, cjk_grams, decode_stored_text, encode_stored_text};

/// Stored code of a field in `docs.field`; titles carry no postings.
#[must_use]
pub const fn field_code(field: SessionSearchField) -> i64 {
    match field {
        SessionSearchField::Title => 0,
        SessionSearchField::Prompt => 1,
        SessionSearchField::Response => 2,
        SessionSearchField::Thinking => 3,
        SessionSearchField::ToolCall => 4,
        SessionSearchField::ToolResult => 5,
    }
}

/// Reads a stored field code back.
///
/// # Errors
///
/// `SESSION_SEARCH_INDEX_FAILED` for a code no field stores.
pub fn field_of_code(code: i64) -> Result<SessionSearchField, SessionSearchError> {
    match code {
        0 => Ok(SessionSearchField::Title),
        1 => Ok(SessionSearchField::Prompt),
        2 => Ok(SessionSearchField::Response),
        3 => Ok(SessionSearchField::Thinking),
        4 => Ok(SessionSearchField::ToolCall),
        5 => Ok(SessionSearchField::ToolResult),
        other => Err(SessionSearchError::new(
            SessionSearchErrorCode::IndexFailed,
            format!("unknown field code {other} in the session search index"),
        )),
    }
}

/// Header facts of one indexed session.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct IndexedSessionHeader {
    /// Public session id.
    pub session_id: String,
    /// Canonical working directory.
    pub cwd: Option<String>,
    /// Creation timestamp in epoch milliseconds.
    pub created_at: i64,
    /// Session origin (`subagent`/`side`/`rewind`).
    pub origin: Option<String>,
    /// Direct parent session id.
    pub parent_session: Option<String>,
}

/// One history path entry: docs of `owner` below `end_seq` belong to the
/// session.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct IndexPath {
    /// Document owner key.
    pub owner: i64,
    /// Exclusive sequence end.
    pub end_seq: i64,
}

fn index_error(error: impl std::fmt::Display) -> SessionSearchError {
    SessionSearchError::new(
        SessionSearchErrorCode::IndexFailed,
        format!("session search index write failed: {error}"),
    )
}

/// Index writer bound to one open search database.
pub struct IndexWriter<'a> {
    conn: &'a Connection,
    folder: &'a TextFolder,
    compress_from_bytes: usize,
}

impl std::fmt::Debug for IndexWriter<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("IndexWriter")
            .field("compress_from_bytes", &self.compress_from_bytes)
            .finish_non_exhaustive()
    }
}

impl<'a> IndexWriter<'a> {
    /// Builds a writer over one open connection.
    #[must_use]
    pub const fn new(
        conn: &'a Connection,
        folder: &'a TextFolder,
        compress_from_bytes: usize,
    ) -> Self {
        Self {
            conn,
            folder,
            compress_from_bytes,
        }
    }

    /// Records a session's header once; later calls keep the first header.
    ///
    /// # Errors
    ///
    /// The index write failure.
    pub fn add_session(&self, header: &IndexedSessionHeader) -> Result<i64, SessionSearchError> {
        self.conn
            .execute(
                sql::ADD_SESSION,
                rusqlite::params![
                    header.session_id,
                    header.cwd,
                    header.created_at,
                    header.origin,
                    header.parent_session,
                ],
            )
            .map_err(index_error)?;
        self.conn
            .query_row(sql::SESSION_KEY, [&header.session_id], |row| row.get(0))
            .map_err(index_error)
    }

    /// Records where a session's history lives and derives its title from it.
    ///
    /// # Errors
    ///
    /// The index write failure.
    pub fn set_paths(
        &self,
        session_key: i64,
        paths: &[IndexPath],
    ) -> Result<(), SessionSearchError> {
        for path in paths {
            self.conn
                .execute(
                    sql::WRITE_PATH,
                    rusqlite::params![path.owner, session_key, path.end_seq],
                )
                .map_err(index_error)?;
        }
        self.refresh_title(session_key)
    }

    /// Reads a session's history paths.
    ///
    /// # Errors
    ///
    /// The index read failure.
    pub fn paths(&self, session_key: i64) -> Result<Vec<IndexPath>, SessionSearchError> {
        let mut statement = self.conn.prepare(sql::SESSION_PATHS).map_err(index_error)?;
        let rows = statement
            .query_map([session_key], |row| {
                Ok(IndexPath {
                    owner: row.get(0)?,
                    end_seq: row.get(1)?,
                })
            })
            .map_err(index_error)?;
        let mut paths = Vec::new();
        for row in rows {
            paths.push(row.map_err(index_error)?);
        }
        Ok(paths)
    }

    /// Indexes the fields of one event. A title updates every session whose
    /// history includes the event and has no later title.
    ///
    /// # Errors
    ///
    /// The index write failure.
    pub fn add_event(
        &self,
        owner: i64,
        seq: i64,
        time: i64,
        fields: &[(SessionSearchField, String)],
    ) -> Result<bool, SessionSearchError> {
        for (field, text) in fields {
            let stored = if *field == SessionSearchField::Title {
                StoredText::Text(text.clone())
            } else {
                encode_stored_text(text, self.compress_from_bytes)
            };
            let doc_id = self.insert_doc(owner, seq, time, field_code(*field), &stored, text)?;
            if *field == SessionSearchField::Title {
                self.conn
                    .execute(
                        sql::UPDATE_TITLES,
                        rusqlite::params![doc_id, owner, seq, seq],
                    )
                    .map_err(index_error)?;
            }
        }
        Ok(!fields.is_empty())
    }

    /// Removes an owner's docs in a sequence range and re-derives the titles
    /// that pointed at them.
    ///
    /// # Errors
    ///
    /// The index write failure.
    pub fn remove_docs(
        &self,
        owner: i64,
        from_seq: i64,
        end_seq: i64,
    ) -> Result<(), SessionSearchError> {
        let mut statement = self.conn.prepare(sql::REMOVED_DOCS).map_err(index_error)?;
        let removed: Vec<(i64, i64)> = statement
            .query_map(rusqlite::params![owner, from_seq, end_seq], |row| {
                Ok((row.get(0)?, row.get(1)?))
            })
            .map_err(index_error)?
            .collect::<Result<_, _>>()
            .map_err(index_error)?;
        for (doc_id, field) in removed {
            if field == 0 {
                continue;
            }
            self.conn
                .execute(sql::DELETE_TRIGRAMS, [doc_id])
                .map_err(index_error)?;
            self.conn
                .execute(sql::DELETE_BIGRAMS, [doc_id])
                .map_err(index_error)?;
        }
        self.conn
            .execute(
                sql::DELETE_DOCS,
                rusqlite::params![owner, from_seq, end_seq],
            )
            .map_err(index_error)?;
        let affected: Vec<i64> = {
            let mut statement = self
                .conn
                .prepare(sql::AFFECTED_SESSIONS)
                .map_err(index_error)?;
            let rows = statement
                .query_map([owner], |row| row.get(0))
                .map_err(index_error)?;
            rows.collect::<Result<_, _>>().map_err(index_error)?
        };
        for session_key in affected {
            self.refresh_title(session_key)?;
        }
        Ok(())
    }

    /// Forgets a session: its header, paths, title, and the docs it owns.
    /// Each other session whose history includes those docs, such as a fork,
    /// first receives its own copy of the part it includes.
    ///
    /// # Errors
    ///
    /// The index write failure.
    pub fn remove_session(&self, session_key: i64) -> Result<(), SessionSearchError> {
        let sharing: Vec<(i64, i64)> = {
            let mut statement = self
                .conn
                .prepare(sql::SHARING_SESSIONS)
                .map_err(index_error)?;
            let rows = statement
                .query_map(rusqlite::params![session_key, session_key], |row| {
                    Ok((row.get(0)?, row.get(1)?))
                })
                .map_err(index_error)?;
            rows.collect::<Result<_, _>>().map_err(index_error)?
        };
        for (shared_key, end_seq) in &sharing {
            self.copy_docs(session_key, *shared_key, *end_seq)?;
        }
        self.conn
            .execute(sql::DELETE_PATHS, [session_key])
            .map_err(index_error)?;
        self.remove_docs(session_key, 0, i64::MAX)?;
        for table in ["paths", "titles", "stored_sessions", "sessions"] {
            let statement = sql::REMOVE_SESSION_ROW.replace("{{table}}", table);
            self.conn
                .execute(&statement, [session_key])
                .map_err(index_error)?;
        }
        for (shared_key, _) in sharing {
            self.refresh_title(shared_key)?;
        }
        Ok(())
    }

    /// Points a session at its latest title doc along its paths.
    fn refresh_title(&self, session_key: i64) -> Result<(), SessionSearchError> {
        let latest: Option<i64> = self
            .conn
            .query_row(sql::LATEST_TITLE, [session_key], |row| row.get(0))
            .map(Some)
            .or_else(|error| match error {
                rusqlite::Error::QueryReturnedNoRows => Ok(None),
                other => Err(index_error(other)),
            })?;
        match latest {
            Some(doc_id) => {
                self.conn
                    .execute(sql::WRITE_TITLE, rusqlite::params![session_key, doc_id])
                    .map_err(index_error)?;
            }
            None => {
                self.conn
                    .execute(sql::DELETE_TITLE, [session_key])
                    .map_err(index_error)?;
            }
        }
        Ok(())
    }

    /// Copies an owner's docs below `end_seq` to a session that shares them,
    /// as docs the session owns.
    fn copy_docs(
        &self,
        owner: i64,
        session_key: i64,
        end_seq: i64,
    ) -> Result<(), SessionSearchError> {
        let mut statement = self
            .conn
            .prepare(sql::INHERITED_DOCS)
            .map_err(index_error)?;
        let rows: Vec<(i64, i64, i64, SqlValue)> = statement
            .query_map(
                rusqlite::params![owner, end_seq, session_key, owner],
                |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?)),
            )
            .map_err(index_error)?
            .collect::<Result<_, _>>()
            .map_err(index_error)?;
        for (seq, time, field, stored) in rows {
            let stored = stored_from_sql(stored);
            let text = decode_stored_text(&stored);
            self.insert_doc(session_key, seq, time, field, &stored, &text)?;
        }
        Ok(())
    }

    /// Stores one doc and, unless it is a title, its postings.
    fn insert_doc(
        &self,
        owner: i64,
        seq: i64,
        time: i64,
        field: i64,
        stored: &StoredText,
        text: &str,
    ) -> Result<i64, SessionSearchError> {
        let value = match stored {
            StoredText::Text(text) => SqlValue::Text(text.clone()),
            StoredText::Blob(bytes) => SqlValue::Blob(bytes.clone()),
        };
        self.conn
            .execute(
                sql::ADD_DOC,
                rusqlite::params![owner, seq, time, field, value],
            )
            .map_err(index_error)?;
        let doc_id = self.conn.last_insert_rowid();
        if field != field_code(SessionSearchField::Title) {
            let folded = self.folder.fold_text(text);
            self.conn
                .execute(sql::ADD_TRIGRAMS, rusqlite::params![doc_id, folded])
                .map_err(index_error)?;
            let grams = cjk_grams(&folded);
            if !grams.is_empty() {
                self.conn
                    .execute(sql::ADD_BIGRAMS, rusqlite::params![doc_id, grams])
                    .map_err(index_error)?;
            }
        }
        Ok(doc_id)
    }
}

/// Converts one stored SQLite value back into [`StoredText`].
#[must_use]
pub fn stored_from_sql(value: SqlValue) -> StoredText {
    match value {
        SqlValue::Blob(bytes) => StoredText::Blob(bytes),
        SqlValue::Text(text) => StoredText::Text(text),
        SqlValue::Null => StoredText::Text(String::new()),
        SqlValue::Integer(number) => StoredText::Text(number.to_string()),
        SqlValue::Real(number) => StoredText::Text(number.to_string()),
    }
}
