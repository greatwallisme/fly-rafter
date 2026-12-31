// Rust guideline compliant 2026-11-26
//! The seams the workspace registry drives (the fr-tools-builtin
//! schedule `ScheduleSeams` judgment shape).
//!
//! Every cross-plugin fact the registry reads or writes rides one
//! trait, so the wire shell implements them over the copied host
//! vtable and the tests script them directly.

use serde_json::Value;

use crate::domain::WorkspaceDomainState;

/// The canonical-path resolution the registry uses as its one uniqueness
/// canon (the dsh `realpathNormalize` arm over the `fs` face).
pub trait PathResolver: Send + Sync {
    /// Resolves one absolute path to its canonical spelling.
    ///
    /// # Errors
    ///
    /// The resolution refusal (missing path, not absolute, transport).
    fn canonicalize(&self, path: &str) -> Result<String, String>;

    /// Whether one canonical path currently exists and is a directory
    /// (the dsh `stat().isDirectory()` check).
    ///
    /// # Errors
    ///
    /// The stat transport refusal.
    fn is_directory(&self, canonical: &str) -> Result<bool, String>;

    /// The final path segment, or the whole root spelling for a
    /// filesystem root (the dsh `defaultWorkspaceTitle`).
    fn default_title(&self, canonical: &str) -> String;
}

/// The storage-domain read/write face (the dsh open domain's global +
/// `workspaces` table).
pub trait WorkspaceStorage: Send + Sync {
    /// Snapshots the workspaces table's rows in insertion order.
    ///
    /// # Errors
    ///
    /// The storage refusal text.
    fn table_entries(&self) -> Result<Vec<(String, Value)>, String>;

    /// Upserts one workspace row durably.
    ///
    /// # Errors
    ///
    /// The storage refusal text.
    fn put_record(&self, id: &str, record: &Value) -> Result<(), String>;

    /// Deletes one workspace row durably (answers whether it existed).
    ///
    /// # Errors
    ///
    /// The storage refusal text.
    fn delete_record(&self, id: &str) -> Result<bool, String>;

    /// Snapshots the environments table's rows in insertion order.
    ///
    /// # Errors
    ///
    /// The storage refusal text.
    fn environment_entries(&self) -> Result<Vec<(String, Value)>, String>;

    /// Upserts one environment row durably.
    ///
    /// # Errors
    ///
    /// The storage refusal text.
    fn put_environment(&self, id: &str, record: &Value) -> Result<(), String>;

    /// Deletes one environment row durably (answers whether it existed).
    ///
    /// # Errors
    ///
    /// The storage refusal text.
    fn delete_environment(&self, id: &str) -> Result<bool, String>;

    /// Reads the global singleton (the prepared-open value when the
    /// open has not committed yet).
    ///
    /// # Errors
    ///
    /// The storage refusal text.
    fn global_get(&self) -> Result<Value, String>;

    /// Writes the global singleton durably.
    ///
    /// # Errors
    ///
    /// The storage refusal text.
    fn global_set(&self, state: &WorkspaceDomainState) -> Result<(), String>;
}

/// The stored-session header read (the dsh `sessionPersistence.list()`
/// header projection; the bootstrap groups and the membership checks
/// read it).
pub trait SessionHeaders: Send + Sync {
    /// Lists every stored session's header fact: id, cwd (`None` when
    /// the header carries none), and the epoch-millisecond creation
    /// instant (the bootstrap's newest-at ordering reads it; a missing
    /// instant falls to 0).
    ///
    /// # Errors
    ///
    /// The persistence transport refusal.
    fn list(&self) -> Result<Vec<SessionHeaderRow>, String>;
}

/// One stored session's header fact (the `SessionHeaders` row).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SessionHeaderRow {
    /// The session id.
    pub id: String,
    /// The header cwd, when present.
    pub cwd: Option<String>,
    /// The epoch-millisecond creation instant.
    pub created_at: i64,
    /// The header origin (`"subagent"` for a child session), when present.
    pub origin: Option<String>,
}

/// The durable change notification publisher (the fr-storage
/// `domain/changed` bus emit rides the host emit vtable; tests capture
/// directly). The feed's increment frames derive from these.
pub trait ChangePublisher: Send + Sync {
    /// Publishes one workspace-domain change (fire-and-forget).
    fn changed(&self, change: &Value);
}

/// The wall clock (the ISO-8601 timestamp source; the dsh `new Date()`
/// sites).
pub trait Clock: Send + Sync {
    /// The current epoch milliseconds.
    fn now_ms(&self) -> i64;
}

/// The archive admission/stop provider face (the dsh
/// `workspace/session-activity` waterfall, `workspace/session-stop`,
/// `workspace/session-archived`, and `workspace/session-unarchiving`
/// dispatches).
pub trait ArchiveAdmission: Send + Sync {
    /// Asks the composed providers what still runs for one session (the
    /// `workspace/session-activity` waterfall; the base answer is empty).
    ///
    /// # Errors
    ///
    /// The dispatch refusal text.
    fn activity(&self, session_id: &str) -> Result<Vec<Value>, String>;

    /// Requests every provider to stop the sessions' work (the
    /// `workspace/session-stop` parallel dispatch).
    ///
    /// # Errors
    ///
    /// The dispatch refusal text.
    fn stop(&self, session_ids: &[String]) -> Result<(), String>;

    /// Admits optional follow-up work after durable archival (the
    /// `workspace/session-archived` parallel dispatch). The fr event
    /// payload carries the post-write archive set snapshot beside
    /// `sessionId` so follow-up providers can evaluate references
    /// without calling back into the registry (dsh reads the in-process
    /// set directly).
    ///
    /// # Errors
    ///
    /// The dispatch refusal text.
    fn archived(&self, session_id: &str, archived_session_ids: &[String]) -> Result<(), String>;

    /// Cancels or settles archive follow-up work before a session leaves
    /// the archive set (the `workspace/session-unarchiving` parallel
    /// dispatch).
    ///
    /// # Errors
    ///
    /// The dispatch refusal text.
    fn unarchiving(&self, session_id: &str) -> Result<(), String>;
}
