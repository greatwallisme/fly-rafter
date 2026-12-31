// Rust guideline compliant 2026-11-26
//! The scripted seams the registry tests drive (the fr-tools-builtin
//! schedule test-support judgment: one recording double per trait,
//! shared through `Arc` and bridged into the trait objects).
#![expect(
    clippy::redundant_pub_crate,
    reason = "the doubles live in this private test-support module; the sibling tests module reads them across the module boundary"
)]

use std::sync::Arc;
use std::sync::Mutex;

use serde_json::Value;

use crate::domain::WorkspaceDomainState;
use crate::seams::{
    ArchiveAdmission, ChangePublisher, Clock, PathResolver, SessionHeaderRow, SessionHeaders,
    WorkspaceStorage,
};

/// The recording storage double.
#[derive(Debug, Default)]
pub(crate) struct ScriptStorage {
    pub(crate) rows: Mutex<Vec<(String, Value)>>,
    pub(crate) environments: Mutex<Vec<(String, Value)>>,
    pub(crate) global: Mutex<Value>,
}

impl ScriptStorage {
    #[must_use]
    pub(crate) fn new() -> Self {
        Self::default()
    }

    /// Replaces the global document outright (the test seed arm).
    pub(crate) fn set_global_raw(&self, value: Value) {
        *self
            .global
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = value;
    }

    /// Upserts one row outright (the test seed arm).
    pub(crate) fn set_row(&self, id: &str, value: Value) {
        let mut rows = self
            .rows
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if let Some(slot) = rows.iter_mut().find(|(key, _)| key == id) {
            slot.1 = value;
        } else {
            rows.push((id.to_owned(), value));
        }
    }
}

impl WorkspaceStorage for ScriptStorage {
    fn table_entries(&self) -> Result<Vec<(String, Value)>, String> {
        Ok(self
            .rows
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clone())
    }

    fn put_record(&self, id: &str, record: &Value) -> Result<(), String> {
        let mut rows = self
            .rows
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if let Some(slot) = rows.iter_mut().find(|(key, _)| key == id) {
            slot.1 = record.clone();
        } else {
            rows.push((id.to_owned(), record.clone()));
        }
        drop(rows);
        Ok(())
    }

    fn delete_record(&self, id: &str) -> Result<bool, String> {
        let mut rows = self
            .rows
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let before = rows.len();
        rows.retain(|(key, _)| key != id);
        Ok(rows.len() != before)
    }

    fn environment_entries(&self) -> Result<Vec<(String, Value)>, String> {
        Ok(self
            .environments
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clone())
    }

    fn put_environment(&self, id: &str, record: &Value) -> Result<(), String> {
        let mut rows = self
            .environments
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if let Some(slot) = rows.iter_mut().find(|(key, _)| key == id) {
            slot.1 = record.clone();
        } else {
            rows.push((id.to_owned(), record.clone()));
        }
        drop(rows);
        Ok(())
    }

    fn delete_environment(&self, id: &str) -> Result<bool, String> {
        let mut rows = self
            .environments
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let before = rows.len();
        rows.retain(|(key, _)| key != id);
        Ok(rows.len() != before)
    }

    fn global_get(&self) -> Result<Value, String> {
        Ok(self
            .global
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clone())
    }

    fn global_set(&self, state: &WorkspaceDomainState) -> Result<(), String> {
        *self
            .global
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = state.to_value();
        Ok(())
    }
}

/// The storage trait-object bridge (forwards to the shared double).
struct StorageBridge(Arc<ScriptStorage>);

impl WorkspaceStorage for StorageBridge {
    fn table_entries(&self) -> Result<Vec<(String, Value)>, String> {
        Ok(self
            .0
            .rows
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clone())
    }

    fn put_record(&self, id: &str, record: &Value) -> Result<(), String> {
        let mut rows = self
            .0
            .rows
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if let Some(slot) = rows.iter_mut().find(|(key, _)| key == id) {
            slot.1 = record.clone();
        } else {
            rows.push((id.to_owned(), record.clone()));
        }
        drop(rows);
        Ok(())
    }

    fn delete_record(&self, id: &str) -> Result<bool, String> {
        let mut rows = self
            .0
            .rows
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let before = rows.len();
        rows.retain(|(key, _)| key != id);
        Ok(rows.len() != before)
    }

    fn environment_entries(&self) -> Result<Vec<(String, Value)>, String> {
        Ok(self
            .0
            .environments
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clone())
    }

    fn put_environment(&self, id: &str, record: &Value) -> Result<(), String> {
        let mut rows = self
            .0
            .environments
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if let Some(slot) = rows.iter_mut().find(|(key, _)| key == id) {
            slot.1 = record.clone();
        } else {
            rows.push((id.to_owned(), record.clone()));
        }
        drop(rows);
        Ok(())
    }

    fn delete_environment(&self, id: &str) -> Result<bool, String> {
        let mut rows = self
            .0
            .environments
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let before = rows.len();
        rows.retain(|(key, _)| key != id);
        Ok(rows.len() != before)
    }

    fn global_get(&self) -> Result<Value, String> {
        Ok(self
            .0
            .global
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clone())
    }

    fn global_set(&self, state: &WorkspaceDomainState) -> Result<(), String> {
        *self
            .0
            .global
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = state.to_value();
        Ok(())
    }
}

/// The path resolver double: one canonicalization table plus a
/// directory set.
#[derive(Debug, Default)]
pub(crate) struct ScriptPaths {
    pub(crate) canonical: Mutex<std::collections::BTreeMap<String, String>>,
    pub(crate) directories: Mutex<std::collections::BTreeSet<String>>,
    pub(crate) failures: Mutex<Vec<(String, String)>>,
}

impl ScriptPaths {
    #[must_use]
    pub(crate) fn new() -> Self {
        Self::default()
    }

    pub(crate) fn canonical_map(&self, alias: &str, canonical: &str) {
        self.canonical
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .insert(alias.to_owned(), canonical.to_owned());
    }

    pub(crate) fn directory(&self, canonical: &str) {
        self.directories
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .insert(canonical.to_owned());
    }

    pub(crate) fn file(&self, canonical: &str) {
        self.directories
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .remove(canonical);
    }

    pub(crate) fn refuse(&self, path: &str, reason: &str) {
        self.failures
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .push((path.to_owned(), reason.to_owned()));
    }
}

/// The path trait-object bridge.
struct PathsBridge(Arc<ScriptPaths>);

impl PathResolver for PathsBridge {
    fn canonicalize(&self, path: &str) -> Result<String, String> {
        for (bad, reason) in self
            .0
            .failures
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .iter()
        {
            if bad == path {
                return Err(reason.clone());
            }
        }
        Ok(self
            .0
            .canonical
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .get(path)
            .cloned()
            .unwrap_or_else(|| path.to_owned()))
    }

    fn is_directory(&self, canonical: &str) -> Result<bool, String> {
        Ok(self
            .0
            .directories
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .contains(canonical))
    }

    fn default_title(&self, canonical: &str) -> String {
        canonical
            .rsplit('/')
            .find(|segment| !segment.is_empty())
            .unwrap_or(canonical)
            .to_owned()
    }
}

/// The header listing double.
#[derive(Debug, Default)]
pub(crate) struct ScriptHeaders {
    pub(crate) rows: Mutex<Vec<SessionHeaderRow>>,
}

impl ScriptHeaders {
    #[must_use]
    pub(crate) fn new() -> Self {
        Self::default()
    }

    pub(crate) fn push(&self, id: &str, cwd: Option<&str>, created_at: i64) {
        self.push_origin(id, cwd, created_at, None);
    }

    pub(crate) fn push_origin(
        &self,
        id: &str,
        cwd: Option<&str>,
        created_at: i64,
        origin: Option<&str>,
    ) {
        self.rows
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .push(SessionHeaderRow {
                id: id.to_owned(),
                cwd: cwd.map(str::to_owned),
                created_at,
                origin: origin.map(str::to_owned),
            });
    }
}

/// The headers trait-object bridge.
struct HeadersBridge(Arc<ScriptHeaders>);

impl SessionHeaders for HeadersBridge {
    fn list(&self) -> Result<Vec<SessionHeaderRow>, String> {
        Ok(self
            .0
            .rows
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clone())
    }
}

/// The change publisher double (records the bus payloads).
#[derive(Debug, Default)]
pub(crate) struct ScriptChanges {
    pub(crate) payloads: Mutex<Vec<Value>>,
}

impl ScriptChanges {
    #[must_use]
    pub(crate) fn new() -> Self {
        Self::default()
    }
}

/// The changes trait-object bridge.
struct ChangesBridge(Arc<ScriptChanges>);

impl ChangePublisher for ChangesBridge {
    fn changed(&self, change: &Value) {
        self.0
            .payloads
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .push(change.clone());
    }
}

/// The fixed clock double.
#[derive(Debug)]
struct ScriptClock(Mutex<i64>);

impl ScriptClock {
    #[must_use]
    fn at(ms: i64) -> Self {
        Self(Mutex::new(ms))
    }
}

/// The clock trait-object bridge.
struct ClockBridge(Arc<ScriptClock>);

impl Clock for ClockBridge {
    fn now_ms(&self) -> i64 {
        *self
            .0
            .0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }
}

/// The archive admission double: scripted activity per session, a
/// scripted unarchiving refusal, and the recorded dispatches.
#[derive(Debug, Default)]
pub(crate) struct ScriptAdmission {
    pub(crate) activity: Mutex<std::collections::BTreeMap<String, Vec<Value>>>,
    pub(crate) unarchiving_error: Mutex<Option<String>>,
    pub(crate) calls: Mutex<Vec<String>>,
    pub(crate) archived_snapshots: Mutex<Vec<Vec<String>>>,
}

impl ScriptAdmission {
    #[must_use]
    pub(crate) fn new() -> Self {
        Self::default()
    }

    /// Scripts the activity one session reports (the waterfall result).
    pub(crate) fn set_activity(&self, session_id: &str, activity: Vec<Value>) {
        self.activity
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .insert(session_id.to_owned(), activity);
    }

    /// The recorded dispatches in order (`activity:<id>`, `stop:<ids>`,
    /// `archived:<id>`, `unarchiving:<id>`).
    pub(crate) fn calls(&self) -> Vec<String> {
        self.calls
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clone()
    }
}

/// The admission trait-object bridge.
struct AdmissionBridge(Arc<ScriptAdmission>);

impl ArchiveAdmission for AdmissionBridge {
    fn activity(&self, session_id: &str) -> Result<Vec<Value>, String> {
        self.0
            .calls
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .push(format!("activity:{session_id}"));
        Ok(self
            .0
            .activity
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .get(session_id)
            .cloned()
            .unwrap_or_default())
    }

    fn stop(&self, session_ids: &[String]) -> Result<(), String> {
        self.0
            .calls
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .push(format!("stop:{}", session_ids.join(",")));
        Ok(())
    }

    fn archived(&self, session_id: &str, archived_session_ids: &[String]) -> Result<(), String> {
        self.0
            .calls
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .push(format!("archived:{session_id}"));
        self.0
            .archived_snapshots
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .push(archived_session_ids.to_vec());
        Ok(())
    }

    fn unarchiving(&self, session_id: &str) -> Result<(), String> {
        self.0
            .calls
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .push(format!("unarchiving:{session_id}"));
        let error = self
            .0
            .unarchiving_error
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clone();
        if let Some(error) = error {
            return Err(error);
        }
        Ok(())
    }
}

/// The assembled test harness (the registry plus its doubles).
pub(crate) struct Harness {
    pub(crate) registry: crate::registry::WorkspaceRegistry,
    pub(crate) storage: Arc<ScriptStorage>,
    pub(crate) paths: Arc<ScriptPaths>,
    pub(crate) headers: Arc<ScriptHeaders>,
    pub(crate) changes: Arc<ScriptChanges>,
    pub(crate) admission: Arc<ScriptAdmission>,
}

impl Harness {
    /// The id path (a workspace record row's value by id).
    pub(crate) fn row_of(&self, id: &str) -> Option<Value> {
        self.storage
            .table_entries()
            .expect("rows read")
            .into_iter()
            .find(|(key, _)| key == id)
            .map(|(_, value)| value)
    }

    /// The global state value.
    pub(crate) fn global(&self) -> Value {
        self.storage.global_get().expect("global read")
    }
}

/// Assembles a registry over fresh scripted doubles.
#[must_use]
pub(crate) fn harness() -> Harness {
    let storage = Arc::new(ScriptStorage::new());
    let paths = Arc::new(ScriptPaths::new());
    let headers = Arc::new(ScriptHeaders::new());
    let changes = Arc::new(ScriptChanges::new());
    let admission = Arc::new(ScriptAdmission::new());
    let registry = crate::registry::WorkspaceRegistry::new(
        Box::new(StorageBridge(Arc::clone(&storage))),
        Box::new(PathsBridge(Arc::clone(&paths))),
        Box::new(HeadersBridge(Arc::clone(&headers))),
        Box::new(ChangesBridge(Arc::clone(&changes))),
        Box::new(ClockBridge(Arc::new(ScriptClock::at(1_795_651_200_000)))),
        Box::new(AdmissionBridge(Arc::clone(&admission))),
    );
    Harness {
        registry,
        storage,
        paths,
        headers,
        changes,
        admission,
    }
}
