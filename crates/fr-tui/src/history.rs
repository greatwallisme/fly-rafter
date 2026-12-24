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
use sha2::{Digest, Sha256};

use crate::model::Model;
use crate::plugin_shell::HostLink;

/// Maximum retained history entries per workspace.
///
/// Keeps the composer recall depth bounded while trimming on load, record,
/// and log import.
pub const MAX_HISTORY_ENTRIES: usize = 1000;

/// Maximum approximate serialized bytes retained per workspace history file.
///
/// Leaves headroom under the 16 MiB ABI reply ceiling and keeps startup
/// parsing cheap even when prompts carry large pastes.
const MAX_HISTORY_BYTES: usize = 8 * 1024 * 1024;

/// Approximate JSONL envelope overhead per entry beyond its text and session.
const ENTRY_OVERHEAD_BYTES: usize = 64;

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
        let Ok(text) =
            fr_fs_util::read_to_string_bounded(path, fr_fs_util::TOOL_READ_LIMIT, "tui file read")
        else {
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

    /// Caps the entry list to the newest entries, returning whether anything
    /// was trimmed (so the caller compacts the backing file).
    fn trim(&mut self) -> bool {
        let mut trimmed = if self.entries.len() > MAX_HISTORY_ENTRIES {
            let overflow = self.entries.len() - MAX_HISTORY_ENTRIES;
            self.entries.drain(0..overflow);
            true
        } else {
            false
        };
        let mut bytes: usize = self.entries.iter().map(entry_bytes).sum();
        while bytes > MAX_HISTORY_BYTES && !self.entries.is_empty() {
            let removed = self.entries.remove(0);
            bytes = bytes.saturating_sub(entry_bytes(&removed));
            trimmed = true;
        }
        trimmed
    }

    /// Appends one submitted line and mirrors it to disk, rewriting the file
    /// when the bounded entry or byte limit evicted older rows.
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
        let trimmed = self.trim();
        let Some(path) = self.path.as_deref() else {
            return;
        };
        let result = if trimmed {
            self.write_all()
        } else {
            append_record(path, &record)
        };
        if let Err(error) = result {
            warn_write_error(Some(path), &error);
        }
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
        let _ = self.trim();
        if let Err(error) = self.write_all() {
            warn_write_error(self.path.as_deref(), &error);
        }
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

/// Approximate serialized size of one history entry.
fn entry_bytes(entry: &Entry) -> usize {
    entry
        .text
        .len()
        .saturating_add(entry.session.as_ref().map_or(0, String::len))
        .saturating_add(ENTRY_OVERHEAD_BYTES)
}

/// Caps the detached in-memory vector to the same entry and byte bounds.
fn trim_texts(lines: &mut Vec<String>) {
    if lines.len() > MAX_HISTORY_ENTRIES {
        let overflow = lines.len() - MAX_HISTORY_ENTRIES;
        lines.drain(0..overflow);
    }
    let mut bytes: usize = lines
        .iter()
        .map(|text| text.len().saturating_add(ENTRY_OVERHEAD_BYTES))
        .sum();
    while bytes > MAX_HISTORY_BYTES && !lines.is_empty() {
        let removed = lines.remove(0);
        bytes = bytes.saturating_sub(removed.len().saturating_add(ENTRY_OVERHEAD_BYTES));
    }
}

/// Reports one failed history persistence write on stderr.
fn warn_write_error(path: Option<&Path>, error: &std::io::Error) {
    let target = path.map_or_else(
        || "<unresolved>".to_owned(),
        |path| path.display().to_string(),
    );
    let _ = crate::plugin_shell::writeln_stderr(&format!(
        "fr: tui: history write failed for {target}: {error}"
    ));
}

/// Attaches a store for the model's current workspace and loads its history.
pub fn attach(model: &mut Model) {
    let path = workspace_history_path(&model.cwd);
    let store = Store::load(path);
    crate::keys::restore_history_draft(model);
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

/// Records one submitted line in the attached workspace history (or in the
/// in-memory vector when no store is attached).
pub fn record(model: &mut Model, line: String) {
    let session = model.session_id.clone();
    if let Some(store) = model.history_store.as_mut() {
        store.record(now_ms(), &session, line);
        let texts = store.texts();
        model.history = texts;
    } else {
        model.history.push(line);
        trim_texts(&mut model.history);
    }
    model.history_cursor = None;
}

/// One direct human prompt extracted from a session log.
#[derive(Debug, Clone)]
pub struct SessionPrompt {
    /// The workspace active when the prompt was submitted.
    pub cwd: String,
    /// Event time in Unix epoch milliseconds.
    pub time: i64,
    /// The operator's submitted text.
    pub text: String,
}

/// Extracts direct human prompts from one session log, skipping the inherited
/// fork prefix and attributing each prompt to the workspace active at its
/// event.
pub fn session_prompts(
    events: &[SessionEvent],
    initial_cwd: &str,
    inherited_event_count: usize,
) -> Vec<SessionPrompt> {
    let inherited = u64::try_from(inherited_event_count).unwrap_or(u64::MAX);
    let mut cwd = initial_cwd.to_owned();
    let mut prompts = Vec::new();
    for event in events {
        if let SessionEventData::Unknown(unknown) = &event.data
            && unknown.type_name == "working-directory/change"
            && let Some(next) = unknown
                .data
                .get("cwd")
                .and_then(serde_json::Value::as_str)
                .filter(|cwd| !cwd.trim().is_empty())
        {
            next.clone_into(&mut cwd);
        }
        // Filtered prompt imports omit non-prompt events, so the inherited
        // prefix is recognized by the durable event sequence rather than by
        // the position in the projected slice.
        if event.seq.get() < inherited {
            continue;
        }
        let SessionEventData::UserMessage(message) = &event.data else {
            continue;
        };
        if let Some(text) = crate::model::direct_user_prompt(message) {
            prompts.push(SessionPrompt {
                cwd: cwd.clone(),
                time: event.time,
                text,
            });
        }
    }
    prompts
}

/// Imports one already-read session log's direct human prompts into each
/// workspace history they belong to.
pub fn import_session(
    model: &mut Model,
    session_id: &str,
    events: &[SessionEvent],
    initial_cwd: &str,
    inherited_event_count: usize,
) {
    let prompts = session_prompts(events, initial_cwd, inherited_event_count);
    import_workspace_groups(model, session_id, &prompts);
}

/// Folds prompts grouped by their submission workspace into the matching
/// history stores, refreshing the attached model when it is the current one.
fn import_workspace_groups(model: &mut Model, session_id: &str, prompts: &[SessionPrompt]) {
    let mut groups: Vec<(String, Vec<(i64, String)>)> = Vec::new();
    for prompt in prompts {
        if let Some((_, group)) = groups.iter_mut().find(|(cwd, _)| *cwd == prompt.cwd) {
            group.push((prompt.time, prompt.text.clone()));
        } else {
            groups.push((prompt.cwd.clone(), vec![(prompt.time, prompt.text.clone())]));
        }
    }
    for (cwd, group) in groups {
        if model.cwd == cwd {
            import_prompts(model, session_id, &group);
        } else if let Some(path) = workspace_history_path(&cwd) {
            let mut store = Store::load(Some(path));
            store.import_prompts(session_id, &group);
        }
    }
}

/// Folds one session's already-extracted prompts into the model's workspace
/// history and refreshes the composer vector from the store.
pub fn import_prompts(model: &mut Model, session_id: &str, prompts: &[(i64, String)]) {
    if model
        .history_store
        .as_ref()
        .is_none_or(|store| store.imported.contains(session_id))
    {
        return;
    }
    crate::keys::restore_history_draft(model);
    let texts = if let Some(store) = model.history_store.as_mut() {
        store.import_prompts(session_id, prompts);
        store.texts()
    } else {
        return;
    };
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

/// Hashes one cwd string into a fixed-width, filesystem-safe file stem.
fn workspace_key(cwd: &str) -> String {
    let digest = Sha256::digest(cwd.as_bytes());
    let mut key = String::with_capacity(digest.len() * 2);
    for byte in digest {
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

    fn seq(value: u64) -> fr_wire::ids::SessionSeq {
        fr_wire::ids::SessionSeq::new(value).expect("seq")
    }

    fn user_event(sequence: u64, time: i64, text: &str) -> SessionEvent {
        use fr_wire::content::{ContentBlock, KnownContentBlock, RawObject};
        use fr_wire::ids::MessageId;
        use fr_wire::message::{KnownMessage, KnownMessageSource, Message, MessageSource};

        SessionEvent {
            seq: seq(sequence),
            time,
            data: SessionEventData::UserMessage(Message::Known(Box::new(KnownMessage::User {
                id: MessageId::new(format!("m{sequence}")),
                content: vec![ContentBlock::Known(KnownContentBlock::Text {
                    text: text.to_owned(),
                })],
                source: MessageSource::Known(KnownMessageSource::User {
                    extra: RawObject::new(),
                }),
                extra: RawObject::new(),
            }))),
            ignorable: None,
            surface_op: None,
            source_event_seqs: None,
        }
    }

    fn cwd_event(sequence: u64, cwd: &str) -> SessionEvent {
        SessionEvent {
            seq: seq(sequence),
            time: 0,
            data: SessionEventData::Unknown(fr_wire::event::UnknownEventData {
                type_name: "working-directory/change".to_owned(),
                data: serde_json::json!({ "cwd": cwd })
                    .as_object()
                    .cloned()
                    .expect("map"),
            }),
            ignorable: None,
            surface_op: None,
            source_event_seqs: None,
        }
    }

    #[test]
    fn prompts_skip_inherited_prefix_and_follow_cwd_changes() {
        let events = vec![
            user_event(0, 10, "alpha"),
            cwd_event(1, "/b"),
            user_event(2, 30, "beta"),
            cwd_event(3, "/c"),
            user_event(4, 40, "gamma"),
        ];
        let prompts = session_prompts(&events, "/a", 2);
        assert_eq!(prompts.len(), 2);
        assert_eq!(prompts[0].cwd, "/b");
        assert_eq!(prompts[0].time, 30);
        assert_eq!(prompts[0].text, "beta");
        assert_eq!(prompts[1].cwd, "/c");
        assert_eq!(prompts[1].time, 40);
        assert_eq!(prompts[1].text, "gamma");
    }

    #[test]
    fn filtered_prompt_events_keep_inherited_prefix_boundary_by_seq() {
        // A filtered read keeps only prompts and cwd markers, so slice
        // positions no longer equal durable event sequences.
        let events = vec![
            cwd_event(1, "/inherited"),
            user_event(2, 20, "inherited prompt"),
            cwd_event(5, "/b"),
            user_event(10, 100, "kept"),
        ];
        let prompts = session_prompts(&events, "/a", 3);
        assert_eq!(prompts.len(), 1);
        assert_eq!(prompts[0].cwd, "/b");
        assert_eq!(prompts[0].time, 100);
        assert_eq!(prompts[0].text, "kept");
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
        let long_cwd = format!("/work/{}", "segment/".repeat(80));
        assert_eq!(workspace_key(&long_cwd).len(), 64);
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
        let on_disk_lines = std::fs::read_to_string(&path)
            .map(|text| text.lines().count())
            .unwrap_or_default();
        assert_eq!(on_disk_lines, MAX_HISTORY_ENTRIES);
        if let Some(dir) = path.parent() {
            let _ = std::fs::remove_dir_all(dir);
        }
    }
}
