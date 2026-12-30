//! Shared test seams: one std-fs directory leg plus the fake
//! log/inject pair (the in-process fakes the fr-tools-builtin arm
//! carried; the leg stands in for the wire carrier).

use super::{AgentInject, ColdLog, DirectoryLeg, ExecutionHost, ROOT_CHANGE_EVENT, SessionLog};
use serde_json::Value;
use std::path::Path;
use std::sync::Mutex;

/// The std-fs directory leg (the dsh `resolveLocalTarget` algebra
/// for the test shapes: absolute inputs pass through, relative
/// inputs join the cwd; existence is a plain metadata probe).
#[derive(Debug, Default)]
pub struct StdLeg;

impl DirectoryLeg for StdLeg {
    fn resolve(&self, path: &str, cwd: Option<&str>) -> Result<String, String> {
        if Path::new(path).is_absolute() {
            return Ok(path.to_owned());
        }
        let Some(cwd) = cwd else {
            return Err("relative path without a cwd".to_owned());
        };
        Ok(Path::new(cwd).join(path).to_string_lossy().into_owned())
    }

    fn stat_is_directory(&self, target: &str) -> Result<Option<bool>, String> {
        Ok(std::fs::metadata(target)
            .ok()
            .map(|metadata| metadata.is_dir()))
    }

    fn process_path(&self, target: &str) -> String {
        std::fs::canonicalize(target).map_or_else(
            |_| target.to_owned(),
            |path| path.to_string_lossy().into_owned(),
        )
    }
}

/// One fake log: a fixed header and an appendable change list.
#[derive(Debug, Default)]
pub struct FakeLog {
    header: Mutex<Option<Value>>,
    seed: Mutex<Vec<String>>,
    changes: Mutex<Vec<String>>,
    hosts: Mutex<Vec<Option<ExecutionHost>>>,
    /// The `from` index of every read, so a test can prove the
    /// committed read asks for the tail instead of the whole log.
    reads: Mutex<Vec<u64>>,
    /// The current incarnation's creation instant (a `reset_to` call
    /// advances it, simulating a re-created session).
    created_at: Mutex<i64>,
}

impl FakeLog {
    #[must_use]
    pub fn with_header(cwd: &str) -> Self {
        Self {
            header: Mutex::new(Some(serde_json::json!({ "cwd": cwd }))),
            ..Self::default()
        }
    }

    #[must_use]
    pub fn with_changes(paths: &[&str]) -> Self {
        Self {
            seed: Mutex::new(paths.iter().map(|path| (*path).to_owned()).collect()),
            ..Self::default()
        }
    }

    /// The committed change count (the append assertions).
    ///
    /// # Panics
    ///
    /// Panics when the change lock is poisoned.
    pub fn change_count(&self) -> usize {
        self.changes.lock().expect("changes").len()
    }

    /// Replaces the header (a re-created incarnation can record a
    /// different original project).
    pub fn set_header_cwd(&self, cwd: &str) {
        *self.header.lock().expect("header") = Some(serde_json::json!({ "cwd": cwd.to_owned() }));
    }

    /// Replaces the seeded history and appends with a fresh one (the
    /// resume-over-a-fresh-log case).
    ///
    /// # Panics
    ///
    /// Panics when either log lock is poisoned.
    pub fn reset_to(&self, paths: &[&str]) {
        *self.seed.lock().expect("seed") = paths.iter().map(|path| (*path).to_owned()).collect();
        self.changes.lock().expect("changes").clear();
        self.hosts.lock().expect("hosts").clear();
        // A re-created session is a different incarnation, so its
        // header differs even when its id and shape do not.
        *self.created_at.lock().expect("created_at") += 1;
    }

    /// The `from` index of every read so far (the tail-read pin).
    ///
    /// # Panics
    ///
    /// Panics when the read-log lock is poisoned.
    pub fn reads(&self) -> Vec<u64> {
        self.reads.lock().expect("reads").clone()
    }
}

impl SessionLog for FakeLog {
    fn read_from(&self, _id: &str, from: u64) -> Result<ColdLog, String> {
        self.reads.lock().expect("reads").push(from);
        let mut header = self
            .header
            .lock()
            .expect("header")
            .clone()
            .unwrap_or_else(|| serde_json::json!({}));
        if let Value::Object(fields) = &mut header {
            let created_at = *self.created_at.lock().expect("created_at");
            fields
                .entry("id")
                .or_insert_with(|| Value::String("s1".to_owned()));
            fields
                .entry("createdAt")
                .or_insert_with(|| Value::from(created_at));
        }
        // Chronology: the seeded history precedes every append.
        let mut changes = self.seed.lock().expect("seed").clone();
        let seed_len = changes.len();
        changes.extend(self.changes.lock().expect("changes").iter().cloned());
        let hosts = self.hosts.lock().expect("hosts").clone();
        let total = u64::try_from(changes.len()).unwrap_or(u64::MAX);
        if from > total {
            // The session face refuses an out-of-range window; the
            // fake mirrors that contract so the restart arm is pinned
            // against the real refusal shape.
            return Err(format!(
                "session read range {from}..{total} is outside the log (0..{total})"
            ));
        }
        let skip = usize::try_from(from).unwrap_or(usize::MAX);
        let events = Value::Array(
            changes
                .into_iter()
                .enumerate()
                .skip(skip)
                .map(|(index, cwd)| {
                    let host = if index >= seed_len {
                        hosts.get(index - seed_len).cloned().flatten()
                    } else {
                        None
                    };
                    host.map_or_else(
                        || {
                            serde_json::json!({
                                "type": ROOT_CHANGE_EVENT,
                                "data": { "cwd": cwd },
                            })
                        },
                        |host| {
                            serde_json::json!({
                                "type": ROOT_CHANGE_EVENT,
                                "data": { "cwd": cwd, "host": host },
                            })
                        },
                    )
                })
                .collect(),
        );
        Ok(ColdLog {
            header,
            inherited_event_count: 0,
            events,
            total: Some(total),
        })
    }

    fn append(&self, _id: &str, cwd: &str) -> Result<(), String> {
        self.changes.lock().expect("changes").push(cwd.to_owned());
        self.hosts.lock().expect("hosts").push(None);
        Ok(())
    }

    fn append_host(
        &self,
        _id: &str,
        cwd: &str,
        host: Option<&ExecutionHost>,
    ) -> Result<(), String> {
        self.changes.lock().expect("changes").push(cwd.to_owned());
        self.hosts.lock().expect("hosts").push(host.cloned());
        Ok(())
    }
}

/// One fake inject: records the queued notice messages and can be
/// armed to refuse.
#[derive(Debug, Default)]
pub struct FakeInject {
    refused: std::sync::atomic::AtomicBool,
    notices: Mutex<Vec<String>>,
    /// The queued messages themselves (the source-kind assertions).
    messages: Mutex<Vec<Value>>,
}

impl FakeInject {
    /// Arms the transport refusal.
    #[must_use]
    pub fn refusing() -> Self {
        Self {
            refused: std::sync::atomic::AtomicBool::new(true),
            notices: Mutex::new(Vec::new()),
            messages: Mutex::new(Vec::new()),
        }
    }

    /// The recorded notice texts (the variant assertions).
    ///
    /// # Panics
    ///
    /// Panics when the notice lock is poisoned.
    pub fn notices(&self) -> std::sync::MutexGuard<'_, Vec<String>> {
        self.notices.lock().expect("notices")
    }

    /// The queued messages themselves.
    ///
    /// # Panics
    ///
    /// Panics when the message lock is poisoned.
    pub fn messages(&self) -> std::sync::MutexGuard<'_, Vec<Value>> {
        self.messages.lock().expect("messages")
    }
}

impl AgentInject for FakeInject {
    fn inject(&self, _agent: &str, message: &Value) -> Result<(), String> {
        if self.refused.load(std::sync::atomic::Ordering::SeqCst) {
            return Err("inject transport down".to_owned());
        }
        let text = message
            .pointer("/content/0/text")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_owned();
        self.notices.lock().expect("notices").push(text);
        self.messages
            .lock()
            .expect("messages")
            .push(message.clone());
        Ok(())
    }
}

/// One unique scratch root per test (cleaned on drop); the
/// scripted directory set becomes real directories under it.
pub struct Scratch(std::path::PathBuf);

impl Scratch {
    #[must_use]
    pub fn new(tag: &str) -> Self {
        let dir = std::env::temp_dir().join(format!(
            "fr-wd-{tag}-{}-{}",
            std::process::id(),
            uuid::Uuid::new_v4().simple()
        ));
        std::fs::create_dir_all(&dir).expect("scratch dir creates");
        Self(dir)
    }

    #[must_use]
    pub fn path(&self, name: &str) -> String {
        self.0.join(name).to_string_lossy().into_owned()
    }

    #[must_use]
    pub fn make(&self, name: &str) -> String {
        std::fs::create_dir_all(self.0.join(name)).expect("scratch subdir creates");
        self.path(name)
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}
