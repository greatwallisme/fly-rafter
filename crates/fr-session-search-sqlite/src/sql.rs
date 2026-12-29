//! Fixed SQL statements of the search index (dsh
//! `session-search-sqlite/resources/sql/**` verbatim).

/// The index schema (dsh `resources/sql/schema.sql` verbatim).
pub const SCHEMA: &str = include_str!("../resources/sql/schema.sql");

/// List owned tables before accepting or rebuilding an index.
pub const TABLES: &str = "SELECT name FROM sqlite_master WHERE type = 'table' AND name NOT GLOB 'sqlite_*' ORDER BY name";

/// Read the identity of the store and the extraction settings the index
/// describes.
pub const READ_META: &str = "SELECT source_tag, options_key FROM search_meta WHERE singleton = 1";

/// Record the identity of the store and the extraction settings.
pub const WRITE_META: &str =
    "INSERT INTO search_meta (singleton, source_tag, options_key) VALUES (1, ?, ?)";

/// Register a process that may index events ahead of persistence.
pub const ADD_WRITER: &str = "INSERT INTO writers (instance, pid) VALUES (?, ?)";

/// Release the current writer registration.
pub const REMOVE_WRITER: &str = "DELETE FROM writers WHERE instance = ?";

/// Check whether an index writer still owns a live suffix.
pub const WRITER_PID: &str = "SELECT pid FROM writers WHERE instance = ?";

/// Find processes that may still be writing to this index.
pub const WRITER_PIDS: &str = "SELECT DISTINCT pid FROM writers";

/// Register immutable session metadata without changing an existing key.
pub const ADD_SESSION: &str = "INSERT INTO sessions (session_id, cwd, created_at, origin, parent_session) VALUES (?, ?, ?, ?, ?) ON CONFLICT (session_id) DO NOTHING";

/// Find the local key of a session by its public id.
pub const SESSION_KEY: &str = "SELECT session_key FROM sessions WHERE session_id = ?";

/// Set the exclusive history end for one session and document owner.
pub const WRITE_PATH: &str =
    "INSERT OR REPLACE INTO paths (owner, session_key, end_seq) VALUES (?, ?, ?)";

/// Fetch the history paths of one indexed session.
pub const SESSION_PATHS: &str = "SELECT owner, end_seq FROM paths WHERE session_key = ?";

/// Store original text or a compressed payload and assign its posting id.
pub const ADD_DOC: &str = "INSERT INTO docs (owner, seq, time, field, text) VALUES (?, ?, ?, ?, ?)";

/// Index folded trigrams using the document id as the posting id.
pub const ADD_TRIGRAMS: &str = "INSERT INTO docs_fts (rowid, text) VALUES (?, ?)";

/// Index short CJK terms using the same document id.
pub const ADD_BIGRAMS: &str = "INSERT INTO cjk_fts (rowid, grams) VALUES (?, ?)";

/// Use a new title for all inheriting sessions unless they have a later one.
pub const UPDATE_TITLES: &str = "INSERT INTO titles (session_key, doc_id) SELECT p.session_key, ? FROM paths AS p LEFT JOIN titles AS t ON t.session_key = p.session_key LEFT JOIN docs AS current ON current.doc_id = t.doc_id WHERE p.owner = ? AND ? < p.end_seq AND (current.seq IS NULL OR current.seq < ?) ON CONFLICT (session_key) DO UPDATE SET doc_id = excluded.doc_id";

/// Pick the latest title within the exclusive path limits.
pub const LATEST_TITLE: &str = "SELECT d.doc_id FROM paths AS p JOIN docs AS d ON d.owner = p.owner AND d.seq < p.end_seq AND d.field = 0 WHERE p.session_key = ? ORDER BY d.seq DESC LIMIT 1";

/// Store the winning title pointer for a session.
pub const WRITE_TITLE: &str = "INSERT INTO titles (session_key, doc_id) VALUES (?, ?) ON CONFLICT (session_key) DO UPDATE SET doc_id = excluded.doc_id";

/// Clear the title pointer when no title survives.
pub const DELETE_TITLE: &str = "DELETE FROM titles WHERE session_key = ?";

/// Identify postings to remove before deleting their source documents.
pub const REMOVED_DOCS: &str =
    "SELECT doc_id, field FROM docs WHERE owner = ? AND seq >= ? AND seq < ?";

/// Remove the folded text postings for one document.
pub const DELETE_TRIGRAMS: &str = "DELETE FROM docs_fts WHERE rowid = ?";

/// Remove the short CJK postings for one document.
pub const DELETE_BIGRAMS: &str = "DELETE FROM cjk_fts WHERE rowid = ?";

/// Delete the replaced sequence interval of one document owner.
pub const DELETE_DOCS: &str = "DELETE FROM docs WHERE owner = ? AND seq >= ? AND seq < ?";

/// Find sessions whose current title may need recomputing.
pub const AFFECTED_SESSIONS: &str = "SELECT session_key FROM paths WHERE owner = ?";

/// Copy inherited history before removing its owner, parents first.
pub const SHARING_SESSIONS: &str = "SELECT session_key, end_seq FROM paths WHERE owner = ? AND session_key <> ? ORDER BY session_key";

/// Copy only inherited events not already available through another path.
pub const INHERITED_DOCS: &str = "SELECT d.seq, d.time, d.field, d.text FROM docs AS d WHERE d.owner = ? AND d.seq < ? AND NOT EXISTS (SELECT 1 FROM paths AS p JOIN docs AS held ON held.owner = p.owner AND held.seq = d.seq AND held.seq < p.end_seq WHERE p.session_key = ? AND p.owner <> ?) ORDER BY d.doc_id";

/// Remove paths that refer to a disappearing document owner.
pub const DELETE_PATHS: &str = "DELETE FROM paths WHERE owner = ?";

/// List indexed identities to evict sessions absent from a complete listing.
pub const INDEXED_SESSIONS: &str = "SELECT session_key, session_id FROM sessions";

/// Compare stored and live progress with the source revision.
pub const SESSION_STATE: &str = "SELECT st.session_key, st.revision, st.stored_count, st.prefix_hash, st.header_hash, st.indexed_count, st.inherited, st.live_writer FROM sessions AS s JOIN stored_sessions AS st ON st.session_key = s.session_key WHERE s.session_id = ?";

/// Advance live progress without claiming that it is durable.
pub const RECORD_LIVE: &str = "UPDATE stored_sessions SET indexed_count = max(indexed_count, ?), live_writer = ? WHERE session_key = ?";

/// Commit the verified prefix and revision together with the new documents.
pub const RECORD_REVISION: &str = "INSERT INTO stored_sessions (session_key, revision, stored_count, prefix_hash, header_hash, indexed_count, inherited, live_writer) VALUES (?, ?, ?, ?, ?, ?, ?, ?) ON CONFLICT (session_key) DO UPDATE SET revision = excluded.revision, stored_count = excluded.stored_count, prefix_hash = excluded.prefix_hash, indexed_count = excluded.indexed_count, live_writer = excluded.live_writer";

/// Read the matching text and the latest title in that order.
pub const EXCERPT: &str = "SELECT d.doc_id, d.text FROM docs AS d WHERE d.doc_id = ? UNION ALL SELECT d.doc_id, d.text FROM titles AS t JOIN docs AS d ON d.doc_id = t.doc_id WHERE t.session_key = ?";

/// Read the immutable header for an individual search.
pub const HEADER: &str = "SELECT s.session_key, s.session_id, s.cwd, s.created_at, s.parent_session FROM sessions AS s WHERE s.session_id = ?";

/// The posting table is selected by query type. The query and depth are bound
/// values.
pub const POSTINGS: &str = "SELECT posting.rowid AS doc_id FROM {{table}} AS posting CROSS JOIN docs AS ranked ON ranked.doc_id = posting.rowid WHERE {{table}} MATCH ? ORDER BY ranked.time DESC, ranked.doc_id DESC LIMIT ?";

/// Continue a short-term scan by recency without using a growing offset.
pub const RECENT: &str = "SELECT doc_id, time FROM docs WHERE (time, doc_id) < (?, ?) ORDER BY time DESC, doc_id DESC LIMIT ?";

/// Score current titles after applying session and event filters.
pub const TITLES: &str = "SELECT s.session_key, s.session_id, s.cwd, s.created_at, s.parent_session, d.doc_id, d.seq, d.time, d.field, d.text FROM titles AS t CROSS JOIN docs AS d ON d.doc_id = t.doc_id CROSS JOIN sessions AS s ON s.session_key = t.session_key WHERE /*sessions*//*ranges*/";

/// Verify each candidate once before matching it to its session and forks.
pub const VERIFY: &str = "SELECT s.session_key, s.session_id, s.cwd, s.created_at, s.parent_session, d.doc_id, d.seq, d.time, d.field, d.text FROM docs AS d CROSS JOIN paths AS p ON p.owner = d.owner AND d.seq < p.end_seq CROSS JOIN sessions AS s ON s.session_key = p.session_key WHERE d.doc_id IN (SELECT value FROM json_each(?)) AND d.field IN (SELECT value FROM json_each(?))/*ranges*/ AND /*sessions*/";

/// Restrict body rows to matching postings while retaining title candidates.
pub const WITHIN_POSTINGS: &str =
    "(d.field = 0 OR d.doc_id IN (SELECT rowid FROM {{table}} WHERE {{table}} MATCH ?))";

/// Score one session's visible fields and return one extra hit to detect
/// overflow.
pub const WITHIN: &str = "SELECT d.doc_id, d.seq, d.time, d.field, d.text FROM paths AS p CROSS JOIN docs AS d ON d.owner = p.owner AND d.seq < p.end_seq WHERE p.session_key = ? AND d.field IN (SELECT value FROM json_each(?))/*ranges*/ AND (d.field != 0 OR d.doc_id = (SELECT doc_id FROM titles WHERE session_key = p.session_key)) ORDER BY d.seq ASC";

/// Remove a session row from a table selected by the writer.
pub const REMOVE_SESSION_ROW: &str = "DELETE FROM {{table}} WHERE session_key = ?";
