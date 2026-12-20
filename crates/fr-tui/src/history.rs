// Rust guideline compliant 2026-12-20
//! Workspace-scoped composer history.
//!
//! The TUI's ↑/↓ prompt history follows the workspace, not the session: every
//! line submitted in a workspace (prompts and slash commands) is appended to a
//! bounded JSONL file under `$FR_HOME/tui-history/`, keyed by the workspace
//! cwd. Booting, `/resume`, `/fork` and `/new` reload that file so earlier
//! conversations in the same workspace stay reachable. When a session log is
//! already read for boot or resume, its direct human prompts are folded into
//! the same history (deduplicated against lines this TUI already recorded).

use std::collections::{BTreeSet, HashMap};
use std::fmt::Write as _;
use std::io::Write as _;
#[cfg(unix)]
use std::os::unix::fs::{DirBuilderExt as _, OpenOptionsExt as _};
use std::path::{Path, PathBuf};

use fr_wire::event::{SessionEvent, SessionEventData};
use serde::{Deserialize, Serialize};

use crate::model::Model;
use crate::plugin_shell::HostLink;

/// Maximum retained history entries per workspace.
///
/// Keeps the composer file small (well under the 16 MiB service reply ceiling
/// and cheap to parse at boot) while preserving a long interactive session's
/// recent recall depth; trimming happens on load and on log import.
pub const MAX_HISTORY_ENTRIES: usize = 1000;

/// One persisted history record.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "kebab-case")]
enum Record {
    /// One submitted prompt or command line.
    Entry {
        /// Unix epoch milliseconds.
        time: i64,
        /// The submitting session, when known (used to dedupe log imports).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        session: Option<String>,
        /// The submitted text.
        text: String,
    },
    /// One session log whose human prompts were already folded in.
    Imported {
        /// The imported session id.
        session: String,
    },
}

/// One in-memory history entry.
#[derive(Debug, Clone)]
struct Entry {
    /// Unix epoch milliseconds.
    time: i64,
    /// The submitting session, when known.
    session: Option<String>,
    /// The submitted text.
    text: String,
}

/// The per-workspace history store attached to the model.
#[derive(Debug, Clone)]
pub struct Store {
    /// The backing file path (none when `FR_HOME` cannot be resolved).
    path: Option<PathBuf>,
    /// Retained entries in chronological order.
    entries: Vec<Entry>,
    /// Session ids whose logs were already imported.
    imported: BTreeSet<String>,
}

impl Store {
    /// Loads one store from its backing path, ignoring absent or malformed
    /// files (history must never block the TUI from starting).
    fn load(path: Option<PathBuf>) -> Self {
        let mut store = Self {
            path,
            entries: Vec::new(),
            imported: BTreeSet::new(),
        };
        let Some(path) = store.path.as_deref() else {
            return store;
        };
        let Ok(text) = std::fs::read_to_string(path) else {
            return store;
        };
        for line in text.lines() {
            let Ok(record) = serde_json::from_str::<Record>(line) else {
                continue;
            };
            match record {
                Record::Entry {
                    time,
                    session,
                    text,
                } => store.entries.push(Entry {
                    time,
                    session,
                    text,
                }),
                Record::Imported { session } => {
                    store.imported.insert(session);
                }
            }
        }
        store.entries.sort_by_key(|entry| entry.time);
        store.trim();
        store
    }

    /// The retained texts in chronological order.
    fn texts(&self) -> Vec<String> {
        self.entries
            .iter()
            .map(|entry| entry.text.clone())
            .collect()
    }

    /// Caps the in-memory entry list to the newest entries.
    fn trim(&mut self) {
        if self.entries.len() > MAX_HISTORY_ENTRIES {
            let overflow = self.entries.len() - MAX_HISTORY_ENTRIES;
            self.entries.drain(0..overflow);
        }
    }

    /// Appends one submitted line and mirrors it to disk.
    fn record(&mut self, time: i64, session: &str, text: String) {
        let record = Record::Entry {
            time,
            session: Some(session.to_owned()),
            text: text.clone(),
        };
        self.entries.push(Entry {
            time,
            session: Some(session.to_owned()),
            text,
        });
        self.trim();
        let Some(path) = self.path.as_deref() else {
            return;
        };
        let _ = append_record(path, &record);
    }

    /// Folds one session log's human prompts into the store.
    ///
    /// Prompts already recorded by this TUI under the same session id are
    /// consumed first so a resumed session cannot duplicate them; the session
    /// is then marked imported so a later load never re-scans its log.
    fn import_prompts(&mut self, session: &str, prompts: &[(i64, String)]) {
        if self.imported.contains(session) {
            return;
        }
        let mut recorded: HashMap<String, usize> = HashMap::new();
        for entry in &self.entries {
            if entry.session.as_deref() == Some(session) {
                *recorded.entry(entry.text.clone()).or_default() += 1;
            }
        }
        for (time, text) in prompts {
            if text.trim().is_empty() {
                continue;
            }
            if let Some(count) = recorded.get_mut(text)
                && *count > 0
            {
                *count -= 1;
                continue;
            }
            self.entries.push(Entry {
                time: *time,
                session: Some(session.to_owned()),
                text: text.clone(),
            });
        }
        let _ = self.imported.insert(session.to_owned());
        self.entries.sort_by_key(|entry| entry.time);
        self.trim();
        let _ = self.write_all();
    }

    /// Rewrites the bounded backing file atomically.
    fn write_all(&self) -> std::io::Result<()> {
        let Some(path) = self.path.as_deref() else {
            return Ok(());
        };
        ensure_parent(path)?;
        let mut contents = String::new();
        for entry in &self.entries {
            let record = Record::Entry {
                time: entry.time,
                session: entry.session.clone(),
                text: entry.text.clone(),
            };
            contents.push_str(&serde_json::to_string(&record).map_err(std::io::Error::other)?);
            contents.push('\n');
        }
        for session in &self.imported {
            let record = Record::Imported {
                session: session.clone(),
            };
            contents.push_str(&serde_json::to_string(&record).map_err(std::io::Error::other)?);
            contents.push('\n');
        }
        write_atomic(path, contents.as_bytes())
    }
}

/// Attaches a store for the model's current workspace and loads its history.
pub fn attach(model: &mut Model) {
    let path = workspace_history_path(&model.cwd);
    let store = Store::load(path);
    model.history = store.texts();
    model.history_cursor = None;
    model.history_store = Some(store);
}

/// Reloads the workspace history when a folded cwd change crossed workspaces.
pub fn sync_workspace(model: &mut Model) {
    let Some(store) = &model.history_store else {
        return;
    };
    let current = store.path.clone();
    let next = workspace_history_path(&model.cwd);
    if current != next {
        attach(model);
    }
}

/// Records one submitted line in the attached workspace history.
pub fn record(model: &mut Model, line: String) {
    let session = model.session_id.clone();
    let Some(store) = &mut model.history_store else {
        return;
    };
    store.record(now_ms(), &session, line);
}

/// Extracts the direct human prompts from one session log, with event times.
pub fn session_prompts(events: &[SessionEvent]) -> Vec<(i64, String)> {
    events
        .iter()
        .filter_map(|event| {
            let SessionEventData::UserMessage(message) = &event.data else {
                return None;
            };
            crate::model::direct_user_prompt(message).map(|text| (event.time, text))
        })
        .collect()
}

/// Imports one already-read session log's direct human prompts.
pub fn import_session(model: &mut Model, session_id: &str, events: &[SessionEvent]) {
    let prompts = session_prompts(events);
    import_prompts(model, session_id, &prompts);
}

/// Folds one session's already-extracted prompts into the model's workspace
/// history and refreshes the composer vector from the store.
pub fn import_prompts(model: &mut Model, session_id: &str, prompts: &[(i64, String)]) {
    let Some(store) = model.history_store.as_mut() else {
        return;
    };
    if store.imported.contains(session_id) {
        return;
    }
    store.import_prompts(session_id, prompts);
    let texts = store.texts();
    model.history = texts;
    model.history_cursor = None;
}

/// The session ids already imported into one workspace's history file.
pub fn imported_sessions(cwd: &str) -> BTreeSet<String> {
    Store::load(workspace_history_path(cwd)).imported
}

/// Lists persisted non-subagent sessions in one workspace, newest first.
pub fn workspace_session_ids(link: &HostLink, cwd: &str) -> Vec<String> {
    use fr_wire::services::session_persistence;
    let Ok(reply) = link.require(
        session_persistence::SERVICE_NAME,
        session_persistence::METHOD_PERSISTED_LIST,
        b"{}",
    ) else {
        return Vec::new();
    };
    let Ok(value) = serde_json::from_slice::<serde_json::Value>(&reply) else {
        return Vec::new();
    };
    let mut candidates: Vec<(i64, String)> = value
        .get("sessions")
        .and_then(serde_json::Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|row| {
            let header = row.get("header").filter(|header| !header.is_null())?;
            if header.get("cwd").and_then(serde_json::Value::as_str) != Some(cwd) {
                return None;
            }
            if header
                .pointer("/origin")
                .and_then(serde_json::Value::as_str)
                == Some("subagent")
            {
                return None;
            }
            let id = header
                .get("id")
                .and_then(serde_json::Value::as_str)?
                .to_owned();
            let created = header
                .get("createdAt")
                .and_then(serde_json::Value::as_i64)
                .unwrap_or_default();
            Some((created, id))
        })
        .collect();
    candidates.sort_by(|left, right| right.0.cmp(&left.0).then_with(|| left.1.cmp(&right.1)));
    candidates.into_iter().map(|(_, id)| id).collect()
}

/// The current wall clock in Unix epoch milliseconds.
fn now_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |duration| {
            i64::try_from(duration.as_millis()).unwrap_or(i64::MAX)
        })
}

/// The history file path for one workspace cwd, when `FR_HOME` resolves.
fn workspace_history_path(cwd: &str) -> Option<PathBuf> {
    let home = fr_config::resolve_home(None).ok()?;
    Some(
        home.join("tui-history")
            .join(format!("{}.jsonl", workspace_key(cwd))),
    )
}

/// Encodes one cwd string into a filesystem-safe, collision-free file stem.
fn workspace_key(cwd: &str) -> String {
    let mut key = String::with_capacity(cwd.len() * 2);
    for byte in cwd.as_bytes() {
        let _ = write!(key, "{byte:02x}");
    }
    key
}

/// Appends one JSONL record, creating the private parent directory as needed.
fn append_record(path: &Path, record: &Record) -> std::io::Result<()> {
    ensure_parent(path)?;
    let mut line = serde_json::to_string(record).map_err(std::io::Error::other)?;
    line.push('\n');
    let mut options = std::fs::OpenOptions::new();
    options.create(true).append(true);
    #[cfg(unix)]
    options.mode(0o600);
    let mut file = options.open(path)?;
    file.write_all(line.as_bytes())
}

/// Writes a file atomically under the private history directory.
fn write_atomic(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    let temporary = path.with_file_name(format!(
        ".{}.tmp-{}",
        path.file_name()
            .and_then(|name| name.to_str())
            .unwrap_or("history"),
        uuid::Uuid::new_v4()
    ));
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    options.mode(0o600);
    let write_result = options.open(&temporary).and_then(|mut file| {
        file.write_all(bytes)?;
        file.flush()
    });
    if let Err(error) = write_result {
        let _ = std::fs::remove_file(&temporary);
        return Err(error);
    }
    if let Err(error) = std::fs::rename(&temporary, path) {
        let _ = std::fs::remove_file(&temporary);
        return Err(error);
    }
    Ok(())
}

/// Creates the history parent directory with private permissions.
fn ensure_parent(path: &Path) -> std::io::Result<()> {
    let Some(parent) = path.parent() else {
        return Ok(());
    };
    #[cfg(unix)]
    {
        let mut builder = std::fs::DirBuilder::new();
        builder.recursive(true).mode(0o700);
        builder.create(parent)
    }
    #[cfg(not(unix))]
    {
        std::fs::create_dir_all(parent)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_path(name: &str) -> PathBuf {
        std::env::temp_dir()
            .join(format!("fr-tui-history-{name}-{}", uuid::Uuid::new_v4()))
            .join("history.jsonl")
    }

    #[test]
    fn records_persist_across_reload_and_workspace_keys_differ() {
        let path = temp_path("reload");
        let mut store = Store::load(Some(path.clone()));
        store.record(10, "s1", "first".to_owned());
        store.record(20, "s1", "/compact".to_owned());

        let loaded = Store::load(Some(path.clone()));
        assert_eq!(
            loaded.texts(),
            vec!["first".to_owned(), "/compact".to_owned()]
        );
        assert_ne!(workspace_key("/work/a"), workspace_key("/work/b"));
        if let Some(dir) = path.parent() {
            let _ = std::fs::remove_dir_all(dir);
        }
    }

    #[test]
    fn imports_dedupe_recorded_lines_and_mark_the_session() {
        let path = temp_path("import");
        let mut store = Store::load(Some(path.clone()));
        store.record(20, "s1", "already typed".to_owned());
        store.import_prompts(
            "s1",
            &[
                (10, "earlier".to_owned()),
                (20, "already typed".to_owned()),
                (30, "later".to_owned()),
            ],
        );
        assert_eq!(
            store.texts(),
            vec![
                "earlier".to_owned(),
                "already typed".to_owned(),
                "later".to_owned()
            ]
        );
        assert!(store.imported.contains("s1"));

        let loaded = Store::load(Some(path.clone()));
        assert_eq!(
            loaded.texts(),
            vec![
                "earlier".to_owned(),
                "already typed".to_owned(),
                "later".to_owned()
            ]
        );
        assert!(loaded.imported.contains("s1"));
        if let Some(dir) = path.parent() {
            let _ = std::fs::remove_dir_all(dir);
        }
    }

    #[test]
    fn trims_to_the_newest_entries() {
        let path = temp_path("trim");
        let mut store = Store::load(Some(path.clone()));
        for index in 0..=MAX_HISTORY_ENTRIES {
            store.record(
                i64::try_from(index).unwrap_or(0),
                "s1",
                format!("line-{index}"),
            );
        }
        let loaded = Store::load(Some(path.clone()));
        assert_eq!(loaded.entries.len(), MAX_HISTORY_ENTRIES);
        assert_eq!(
            loaded.entries.first().map(|entry| entry.text.as_str()),
            Some("line-1")
        );
        if let Some(dir) = path.parent() {
            let _ = std::fs::remove_dir_all(dir);
        }
    }
}
