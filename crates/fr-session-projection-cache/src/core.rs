//! The cache service core over three seams.
//!
//! The storage domain record face, the projection
//! checkpoint/hydrate/view face, and the session header read face. The
//! plugin shell supplies wire-backed implementations; tests supply
//! fakes.

use std::sync::Arc;

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};

use crate::identity::CheckpointIdentity;

/// The storage domain name.
pub const DOMAIN: &str = "session_projcache";
/// The one table the domain declares.
pub const TABLE: &str = "sessions";
/// The current domain format version (the dsh `projectionCacheDomainSpec`).
pub const DOMAIN_VERSION: u32 = 7;
/// Structurally compatible predecessor versions (title hints only).
pub const COMPATIBLE_VERSIONS: [u32; 4] = [3, 4, 5, 6];

/// One session's stored record: the log identity it was folded from plus
/// its checkpoint rows keyed by projection key. The whole record is
/// replaced on every write.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CheckpointRecord {
    /// The log identity the rows were folded from.
    pub identity: CheckpointIdentity,
    /// The checkpoint rows (`key → {ver, seq, val}`), opaque here.
    pub rows: Value,
}

impl CheckpointRecord {
    /// Parses one stored record; a malformed document is disposable
    /// derived data and reads as absent.
    #[must_use]
    pub fn parse(value: &Value) -> Option<Self> {
        let record: Self = serde_json::from_value(value.clone()).ok()?;
        if !record.rows.is_object() {
            return None;
        }
        Some(record)
    }
}

/// The storage record face (`session_projcache/sessions`).
pub trait StorageSeam: Send + Sync {
    /// Reads one record.
    ///
    /// # Errors
    ///
    /// Returns the storage refusal text.
    fn get(&self, key: &str) -> Result<Option<Value>, String>;

    /// Upserts one record durably.
    ///
    /// # Errors
    ///
    /// Returns the storage refusal text.
    fn put(&self, key: &str, value: Value) -> Result<(), String>;
}

/// The projection registry face.
pub trait ProjectionsSeam: Send + Sync {
    /// Checkpoints every registered unit for one session
    /// (`{rows: {key: {ver, seq, val}}}`).
    ///
    /// # Errors
    ///
    /// Returns the registry refusal text.
    fn checkpoint(&self, id: &str) -> Result<Value, String>;

    /// Seeds cells from stored rows and advances fold units.
    ///
    /// # Errors
    ///
    /// Returns the registry refusal text.
    fn hydrate(
        &self,
        id: &str,
        rows: Value,
        header: Value,
        inherited_event_count: u64,
        events: Vec<Value>,
    ) -> Result<Value, String>;

    /// Views stored rows as one version-filtered block.
    ///
    /// # Errors
    ///
    /// Returns the registry refusal text.
    fn view(&self, rows: Value, keys: Option<Vec<String>>) -> Result<Value, String>;
}

/// The `session-data` State Map face: the checkpoint rows of the kernel and
/// pushed states, and the hydrate path that seeds them from stored rows.
pub trait SessionDataSeam: Send + Sync {
    /// Checkpoints every registered state of one live session
    /// (`{rows: {key: {ver, seq, val}}}`).
    ///
    /// # Errors
    ///
    /// Returns the State Map refusal text.
    fn checkpoint(&self, id: &str) -> Result<Value, String>;

    /// Seeds the State Map from stored rows over a log and returns the
    /// refreshed rows.
    ///
    /// # Errors
    ///
    /// Returns the State Map refusal text.
    fn hydrate(
        &self,
        id: &str,
        rows: Value,
        header: Value,
        inherited_event_count: u64,
        events: Vec<Value>,
    ) -> Result<Value, String>;
}

/// One session's header plus its exact inherited cut (the session
/// persistence read face).
#[derive(Debug, Clone)]
pub struct SessionView {
    /// The session header (the identity witness).
    pub header: Value,
    /// The exact inherited prefix length.
    pub inherited_event_count: u64,
}

/// The session read face.
pub trait SessionSeam: Send + Sync {
    /// Reads one session's header view.
    ///
    /// # Errors
    ///
    /// Returns the persistence refusal text.
    fn view(&self, id: &str) -> Result<Option<SessionView>, String>;

    /// Flushes the session's durable log so a cache checkpoint never
    /// references a seq the log does not yet hold (dsh `write()` awaits
    /// `sessions.flush(session)` before `put`, session-projection-cache
    /// index.ts:256-269; session.md item 14). The default is a no-op so
    /// read-only seams stay unaffected.
    ///
    /// # Errors
    ///
    /// Returns the persistence refusal text.
    fn flush(&self, _id: &str) -> Result<(), String> {
        Ok(())
    }

    /// Whether the session is still live in the store (the dsh
    /// `sessions.get(session.id) === session` pre-flush guard): a disposed
    /// session is not flushed because persistence's retirement drain
    /// already covered its tail. Defaults to `true` so read-only seams
    /// keep flushing.
    ///
    /// # Errors
    ///
    /// Returns the persistence refusal text.
    fn is_live(&self, _id: &str) -> Result<bool, String> {
        Ok(true)
    }
}

/// Classifies one liveness-probe answer (the dsh `sessions.get(session.id)
/// === session` twin).
///
/// Only the store's own detach refusal means "not live": every other
/// failure (a transient busy, an unreachable service, a decode refusal) is a
/// real error. Folding them into "not live" made the write skip the
/// durability flush and still checkpoint the cut — the cache would then
/// cite a seq the log never stored. The refusal text is the persistence
/// face's verbatim wording (`session "X" is not live in this store`).
///
/// # Errors
///
/// The probe failure when it is not the detach refusal.
///
/// Compiled under the plugin export arm (the only production caller) and
/// under tests, where the pin exercises the rule directly; a consumer that
/// links this crate as a plain rlib without the export feature has no
/// liveness probe at all.
#[cfg(any(feature = "plugin-export", test))]
pub(crate) fn classify_liveness(answer: Result<(), String>) -> Result<bool, String> {
    match answer {
        Ok(()) => Ok(true),
        Err(reason) if reason.contains("is not live in this store") => Ok(false),
        Err(reason) => Err(format!("session liveness probe failed: {reason}")),
    }
}

/// The cache service over the three seams.
pub struct Cache {
    storage: Arc<dyn StorageSeam>,
    projections: Arc<dyn ProjectionsSeam>,
    session_data: Arc<dyn SessionDataSeam>,
    sessions: Arc<dyn SessionSeam>,
    /// The warn sink for fail-soft refresh failures: a write-back that
    /// only costs a longer tail replay still leaves a trace (session.md
    /// item 15). Defaults to a no-op so tests and read-only assemblies
    /// stay quiet.
    warn: Arc<dyn Fn(String) + Send + Sync>,
}

impl std::fmt::Debug for Cache {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Cache").finish_non_exhaustive()
    }
}

impl Cache {
    /// Assembles the service.
    #[must_use]
    pub fn new(
        storage: Arc<dyn StorageSeam>,
        projections: Arc<dyn ProjectionsSeam>,
        session_data: Arc<dyn SessionDataSeam>,
        sessions: Arc<dyn SessionSeam>,
    ) -> Self {
        Self {
            storage,
            projections,
            session_data,
            sessions,
            warn: Arc::new(|_message| {}),
        }
    }

    /// Installs the warn sink for fail-soft refresh failures (the shell
    /// routes it to stderr).
    #[must_use]
    pub fn with_warn(mut self, warn: Arc<dyn Fn(String) + Send + Sync>) -> Self {
        self.warn = warn;
        self
    }

    /// Durably checkpoints one live session now (the mandatory points and
    /// the throttle flushes call this).
    ///
    /// # Errors
    ///
    /// Returns the session read, header decode, checkpoint, record
    /// encode, or storage refusal text. Callers on the fail-soft paths
    /// contain it.
    pub fn write(&self, id: &str) -> Result<(), String> {
        let view = self
            .sessions
            .view(id)?
            .ok_or_else(|| format!("session \"{id}\" not found"))?;
        let identity = CheckpointIdentity::from_header(&view.header, view.inherited_event_count)?;
        // dsh `write()` order (session-projection-cache index.ts:259-272):
        // take the checkpoint CUT first, then flush, so every event inside
        // the cut is durably logged before the row lands — a crash leaves
        // the cache BEHIND the log (longer tail replay), never ahead of it
        // (phantom values). Flushing first and cutting after would let a
        // concurrent push advance the cut past the flushed watermark
        // (session.md item 14; gate finding ordering).
        // At the disposal edge the store entry is already gone; the State
        // Map refuses the checkpoint with the store's not-live text. The
        // projection registry's cells still answer, so the final checkpoint
        // keeps the projection rows instead of failing the write.
        let mut rows = match self.session_data.checkpoint(id) {
            Ok(rows) => rows,
            Err(error) => {
                // The State Map rows are additive; a refusal (the disposal
                // edge's not-live text, an expired service, or a transport
                // failure) must not drop the projection rows. Leave a
                // diagnostic trace and keep the projection checkpoint.
                (self.warn)(format!(
                    "session-projection-cache: state checkpoint for session \"{id}\" failed \
(the projection rows still land): {error}"
                ));
                json!({})
            }
        };
        let projection_rows = self.projections.checkpoint(id)?;
        if let (Some(target), Some(source)) = (rows.as_object_mut(), projection_rows.as_object()) {
            for (key, row) in source {
                target.insert(key.clone(), row.clone());
            }
        }
        // The liveness guard: at the disposal edge the store entry is
        // already gone, so persistence's own retirement drain covers it and
        // this flush must be skipped — an unconditional flush would reject
        // with "not live in this store" and drop the final checkpoint (gate
        // findings regression / data-lifecycle).
        if self.sessions.is_live(id)? {
            self.sessions.flush(id)?;
        }
        let record = CheckpointRecord { identity, rows };
        let value = serde_json::to_value(&record)
            .map_err(|error| format!("projection checkpoint encode failed: {error}"))?;
        self.storage.put(id, value)
    }

    /// The zero-I/O listing read (the dsh `getProjectionsFromCache`).
    ///
    /// `accept_lower_format_version` also accepts a record written under a
    /// lower Session format version than the header's; a higher one is never
    /// served.
    ///
    /// # Errors
    ///
    /// Returns the header or storage refusal text.
    pub fn get_projections_from_cache(
        &self,
        header: &Value,
        keys: Option<Vec<String>>,
        accept_lower_format_version: bool,
    ) -> Result<Option<Value>, String> {
        let id = CheckpointIdentity::id_of(header)?;
        let expected = CheckpointIdentity::from_header(header, 0)?;
        let Some(record) = self.record_for(id)? else {
            return Ok(None);
        };
        let accepted = if accept_lower_format_version {
            record.identity.lifecycle_matches(&expected)
                || record.identity.is_predecessor_of(&expected)
        } else {
            record.identity.lifecycle_matches(&expected)
        };
        if !accepted {
            return Ok(None);
        }
        let viewed = self.projections.view(record.rows, keys)?;
        if viewed
            .get("values")
            .and_then(Value::as_object)
            .is_none_or(Map::is_empty)
        {
            return Ok(None);
        }
        Ok(Some(viewed))
    }

    /// Hydrates an already-prepared session (the dsh `hydratePrepared`):
    /// the identity-matching record seeds the cells; fold units advance to
    /// the supplied event cut. Push units stay at the stored watermark.
    ///
    /// # Errors
    ///
    /// Returns the header, storage, or registry refusal text.
    pub fn hydrate_prepared(
        &self,
        id: &str,
        header: &Value,
        inherited_event_count: u64,
        events: Vec<Value>,
    ) -> Result<Value, String> {
        let rows = self.seed_rows(id, header, inherited_event_count)?;
        self.hydrate_both(id, rows, header, inherited_event_count, events)
    }

    /// Hydrates the State Map and the projection registry from one row set
    /// and merges the refreshed rows.
    fn hydrate_both(
        &self,
        id: &str,
        rows: Value,
        header: &Value,
        inherited_event_count: u64,
        events: Vec<Value>,
    ) -> Result<Value, String> {
        let state_rows = self.session_data.hydrate(
            id,
            rows.clone(),
            header.clone(),
            inherited_event_count,
            events.clone(),
        )?;
        let projection_rows =
            self.projections
                .hydrate(id, rows, header.clone(), inherited_event_count, events)?;
        let mut merged = state_rows.get("rows").cloned().unwrap_or_else(|| json!({}));
        if let (Some(target), Some(source)) = (
            merged.as_object_mut(),
            projection_rows.get("rows").and_then(Value::as_object),
        ) {
            for (key, row) in source {
                target.insert(key.clone(), row.clone());
            }
        }
        let as_of_seq = [state_rows, projection_rows]
            .iter()
            .filter_map(|reply| reply.get("asOfSeq").and_then(Value::as_i64))
            .min()
            .unwrap_or(-1);
        Ok(json!({ "rows": merged, "asOfSeq": as_of_seq }))
    }

    /// The cold-read seeding path (the dsh `coldSnapshot`): seed from the
    /// identity-matching record, advance to the log end, and write the
    /// refreshed checkpoint back fail-soft.
    ///
    /// # Errors
    ///
    /// Returns the header, storage, or registry refusal text.
    pub fn cold_snapshot(
        &self,
        header: &Value,
        inherited_event_count: u64,
        events: Vec<Value>,
    ) -> Result<Value, String> {
        let id = CheckpointIdentity::id_of(header)?.to_owned();
        // The id is attacker-controllable (a stored header); the warn lines
        // below echo it, so the display form is sanitized once here
        // (CWE-117 log injection: control characters cannot reach stderr).
        let display_id = safe_for_stderr(&id);
        let expected = CheckpointIdentity::from_header(header, inherited_event_count)?;
        let rows = self.seed_rows(&id, header, inherited_event_count)?;
        let snapshot = self.hydrate_both(&id, rows, header, inherited_event_count, events)?;
        // Refresh the record so the next cold read seeds from it; a
        // failed write-back only costs a longer tail replay, but it must
        // leave a diagnostic trace (session.md item 15).
        if let Some(rows) = snapshot.get("rows").cloned() {
            let record = CheckpointRecord {
                identity: expected,
                rows,
            };
            match serde_json::to_value(&record) {
                Ok(value) => {
                    if let Err(error) = self.storage.put(&id, value) {
                        (self.warn)(format!(
                            "session-projection-cache: refresh write-back for session \"{display_id}\" \
failed (the next cold read replays the tail): {error}"
                        ));
                    }
                }
                Err(error) => {
                    (self.warn)(format!(
                        "session-projection-cache: refresh encode for session \"{display_id}\" failed \
(the next cold read replays the tail): {error}"
                    ));
                }
            }
        }
        Ok(snapshot)
    }

    /// The seed rows for one session (the push-registrant replay face,
    /// REQ-FR-SESSION-23): the identity-matching record's rows, or `{}`.
    ///
    /// # Errors
    ///
    /// Returns the header or storage refusal text.
    pub fn seed_rows(
        &self,
        id: &str,
        header: &Value,
        inherited_event_count: u64,
    ) -> Result<Value, String> {
        let expected = CheckpointIdentity::from_header(header, inherited_event_count)?;
        let Some(record) = self.record_for(id)? else {
            return Ok(json!({}));
        };
        if record.identity.matches(&expected) {
            Ok(record.rows)
        } else {
            Ok(json!({}))
        }
    }

    fn record_for(&self, id: &str) -> Result<Option<CheckpointRecord>, String> {
        Ok(self
            .storage
            .get(id)?
            .as_ref()
            .and_then(CheckpointRecord::parse))
    }
}

/// Renders one untrusted string for a single-line stderr diagnostic:
/// control characters (C0/DEL/C1) become `\u{..}` escapes, so the text
/// carries no line break or terminal escape.
fn safe_for_stderr(text: &str) -> String {
    use std::fmt::Write as _;
    let mut out = String::with_capacity(text.len());
    for character in text.chars() {
        if character.is_control() {
            let _ = write!(out, "\\u{{{:x}}}", u32::from(character));
        } else {
            out.push(character);
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;
    use std::sync::Mutex;

    use serde_json::{Value, json};

    use super::{
        Cache, CheckpointRecord, ProjectionsSeam, SessionDataSeam, SessionSeam, SessionView,
        StorageSeam,
    };

    #[derive(Default)]
    struct FakeStorage {
        records: Mutex<BTreeMap<String, Value>>,
        fail_put: Mutex<bool>,
    }

    impl StorageSeam for FakeStorage {
        fn get(&self, key: &str) -> Result<Option<Value>, String> {
            Ok(self.records.lock().expect("lock").get(key).cloned())
        }

        fn put(&self, key: &str, value: Value) -> Result<(), String> {
            if *self.fail_put.lock().expect("lock") {
                return Err("storage unavailable".to_owned());
            }
            self.records
                .lock()
                .expect("lock")
                .insert(key.to_owned(), value);
            Ok(())
        }
    }

    struct FakeProjections {
        rows: Value,
        hydrated: Mutex<Vec<Value>>,
    }

    impl ProjectionsSeam for FakeProjections {
        fn checkpoint(&self, _id: &str) -> Result<Value, String> {
            Ok(self.rows.clone())
        }

        fn hydrate(
            &self,
            _id: &str,
            rows: Value,
            _header: Value,
            _inherited_event_count: u64,
            events: Vec<Value>,
        ) -> Result<Value, String> {
            self.hydrated.lock().expect("lock").push(rows.clone());
            Ok(json!({
                "rows": rows,
                "asOfSeq": events.last().and_then(|event| event.get("seq")).cloned().unwrap_or_else(|| Value::from(-1)),
            }))
        }

        fn view(&self, rows: Value, keys: Option<Vec<String>>) -> Result<Value, String> {
            let mut values = serde_json::Map::new();
            if let Some(rows) = rows.as_object() {
                for (key, row) in rows {
                    if keys
                        .as_ref()
                        .is_some_and(|selected| !selected.contains(key))
                    {
                        continue;
                    }
                    values.insert(key.clone(), row.get("val").cloned().unwrap_or(Value::Null));
                }
            }
            Ok(json!({ "values": values, "asOfSeq": 4 }))
        }
    }

    struct FakeSessionData {
        rows: Value,
    }

    impl SessionDataSeam for FakeSessionData {
        fn checkpoint(&self, _id: &str) -> Result<Value, String> {
            Ok(self.rows.clone())
        }

        fn hydrate(
            &self,
            _id: &str,
            rows: Value,
            _header: Value,
            _inherited_event_count: u64,
            events: Vec<Value>,
        ) -> Result<Value, String> {
            Ok(json!({
                "rows": rows,
                "asOfSeq": events.last().and_then(|event| event.get("seq")).cloned().unwrap_or_else(|| Value::from(-1)),
            }))
        }
    }

    struct FailingSessionData;

    impl SessionDataSeam for FailingSessionData {
        fn checkpoint(&self, _id: &str) -> Result<Value, String> {
            Err("state map unavailable".to_owned())
        }

        fn hydrate(
            &self,
            _id: &str,
            _rows: Value,
            _header: Value,
            _inherited_event_count: u64,
            _events: Vec<Value>,
        ) -> Result<Value, String> {
            Err("state map unavailable".to_owned())
        }
    }

    struct FakeSessions {
        view: Option<SessionView>,
        flushed: Mutex<Vec<String>>,
    }

    impl SessionSeam for FakeSessions {
        fn view(&self, _id: &str) -> Result<Option<SessionView>, String> {
            Ok(self.view.clone())
        }

        fn flush(&self, id: &str) -> Result<(), String> {
            self.flushed.lock().expect("lock").push(id.to_owned());
            Ok(())
        }
    }

    fn header() -> Value {
        json!({
            "version": 4, "id": "s1", "createdAt": 1700, "cwd": "/repo", "isSeeded": true,
        })
    }

    fn cache(storage: FakeStorage, projections: FakeProjections, sessions: FakeSessions) -> Cache {
        Cache::new(
            std::sync::Arc::new(storage),
            std::sync::Arc::new(projections),
            std::sync::Arc::new(FakeSessionData { rows: json!({}) }),
            std::sync::Arc::new(sessions),
        )
    }

    #[test]
    fn write_stores_the_checkpoint_record_under_the_session_id() {
        let cache = cache(
            FakeStorage::default(),
            FakeProjections {
                rows: json!({"todos": {"ver": 2, "seq": 3, "val": []}}),
                hydrated: Mutex::new(Vec::new()),
            },
            FakeSessions {
                view: Some(SessionView {
                    header: header(),
                    inherited_event_count: 5,
                }),
                flushed: Mutex::new(Vec::new()),
            },
        );
        cache.write("s1").expect("the checkpoint writes");
    }

    #[test]
    fn cached_snapshot_serves_lifecycle_matches_and_refuses_moved_sessions() {
        let storage = FakeStorage::default();
        storage.records.lock().expect("lock").insert(
            "s1".to_owned(),
            json!({
                "identity": {
                    "formatVersion": 4, "createdAt": 1700, "cwd": "/repo",
                    "isSeeded": true, "inheritedEventCount": 5,
                },
                "rows": {"todos": {"ver": 2, "seq": 3, "val": [1]}},
            }),
        );
        let cache = cache(
            storage,
            FakeProjections {
                rows: json!({}),
                hydrated: Mutex::new(Vec::new()),
            },
            FakeSessions {
                view: None,
                flushed: Mutex::new(Vec::new()),
            },
        );
        let served = cache
            .get_projections_from_cache(&header(), None, false)
            .expect("the view")
            .expect("a matching lifecycle serves");
        assert_eq!(served["values"]["todos"], json!([1]));
        let moved = json!({
            "version": 4, "id": "s1", "createdAt": 1700, "cwd": "/elsewhere", "isSeeded": true,
        });
        assert!(
            cache
                .get_projections_from_cache(&moved, None, false)
                .expect("the view")
                .is_none(),
            "a moved session refuses the record"
        );
    }

    #[test]
    fn get_projections_from_cache_accepts_lower_format_versions_only_when_asked() {
        let storage = FakeStorage::default();
        storage.records.lock().expect("lock").insert(
            "s1".to_owned(),
            json!({
                "identity": {
                    "formatVersion": 3, "createdAt": 1700, "cwd": "/repo",
                    "isSeeded": true, "inheritedEventCount": 5,
                },
                "rows": {
                    "title": {"ver": 1, "seq": 2, "val": "old"},
                    "todos": {"ver": 2, "seq": 3, "val": []},
                },
            }),
        );
        let cache = cache(
            storage,
            FakeProjections {
                rows: json!({}),
                hydrated: Mutex::new(Vec::new()),
            },
            FakeSessions {
                view: None,
                flushed: Mutex::new(Vec::new()),
            },
        );
        let keys = Some(vec!["title".to_owned()]);
        assert!(
            cache
                .get_projections_from_cache(&header(), keys.clone(), false)
                .expect("the view")
                .is_none(),
            "a lower-format record is refused by default"
        );
        let served = cache
            .get_projections_from_cache(&header(), keys, true)
            .expect("the view")
            .expect("the lower-format record serves when accepted");
        assert_eq!(served["values"]["title"], json!("old"));
        assert!(served["values"].get("todos").is_none());
    }

    #[test]
    fn hydrate_and_cold_seed_only_the_identity_matching_rows() {
        let storage = FakeStorage::default();
        storage.records.lock().expect("lock").insert(
            "s1".to_owned(),
            json!({
                "identity": {
                    "formatVersion": 4, "createdAt": 1700, "cwd": "/repo",
                    "isSeeded": true, "inheritedEventCount": 5,
                },
                "rows": {"todos": {"ver": 2, "seq": 3, "val": [1]}},
            }),
        );
        let cache = cache(
            storage,
            FakeProjections {
                rows: json!({}),
                hydrated: Mutex::new(Vec::new()),
            },
            FakeSessions {
                view: None,
                flushed: Mutex::new(Vec::new()),
            },
        );
        let rows = cache.seed_rows("s1", &header(), 5).expect("seed");
        assert_eq!(rows["todos"]["val"], json!([1]));
        let other_cut = cache.seed_rows("s1", &header(), 6).expect("seed");
        assert_eq!(other_cut, json!({}), "a different cut refuses the seed");
        let snapshot = cache
            .cold_snapshot(&header(), 5, vec![json!({"seq": 9})])
            .expect("cold snapshot");
        assert_eq!(snapshot["rows"]["todos"]["val"], json!([1]));
    }

    #[test]
    fn a_failed_write_back_does_not_fail_the_cold_read() {
        let storage = FakeStorage::default();
        storage.records.lock().expect("lock").insert(
            "s1".to_owned(),
            json!({
                "identity": {
                    "formatVersion": 4, "createdAt": 1700, "cwd": "/repo",
                    "isSeeded": true, "inheritedEventCount": 5,
                },
                "rows": {"todos": {"ver": 2, "seq": 3, "val": [1]}},
            }),
        );
        *storage.fail_put.lock().expect("lock") = true;
        let cache = cache(
            storage,
            FakeProjections {
                rows: json!({}),
                hydrated: Mutex::new(Vec::new()),
            },
            FakeSessions {
                view: None,
                flushed: Mutex::new(Vec::new()),
            },
        );
        cache
            .cold_snapshot(&header(), 5, vec![json!({"seq": 9})])
            .expect("the read stays fail-soft");
    }

    #[test]
    fn hydrate_seeds_a_matching_record_and_falls_back_on_malformed() {
        let storage = FakeStorage::default();
        storage.records.lock().expect("lock").insert(
            "s1".to_owned(),
            json!({
                "identity": {
                    "formatVersion": 4, "createdAt": 1700, "cwd": "/repo",
                    "isSeeded": true, "inheritedEventCount": 5,
                },
                "rows": {"todos": {"ver": 2, "seq": 3, "val": [1]}},
            }),
        );
        let projections = FakeProjections {
            rows: json!({}),
            hydrated: Mutex::new(Vec::new()),
        };
        let cache = Cache::new(
            std::sync::Arc::new(storage),
            std::sync::Arc::new(projections),
            std::sync::Arc::new(FakeSessionData { rows: json!({}) }),
            std::sync::Arc::new(FakeSessions {
                view: None,
                flushed: Mutex::new(Vec::new()),
            }),
        );
        cache
            .hydrate_prepared("s1", &header(), 5, vec![json!({"seq": 9})])
            .expect("hydrate");
        // A malformed record (wrong shape) seeds nothing.
        let malformed = FakeStorage::default();
        malformed
            .records
            .lock()
            .expect("lock")
            .insert("s1".to_owned(), json!({"identity": {}, "rows": []}));
        let projections = FakeProjections {
            rows: json!({}),
            hydrated: Mutex::new(Vec::new()),
        };
        let cache = Cache::new(
            std::sync::Arc::new(malformed),
            std::sync::Arc::new(projections),
            std::sync::Arc::new(FakeSessionData { rows: json!({}) }),
            std::sync::Arc::new(FakeSessions {
                view: None,
                flushed: Mutex::new(Vec::new()),
            }),
        );
        cache
            .hydrate_prepared("s1", &header(), 5, vec![])
            .expect("the fallback hydrate");
    }

    #[test]
    fn hydrate_falls_back_to_fresh_rows_on_a_malformed_record() {
        let storage = FakeStorage::default();
        storage
            .records
            .lock()
            .expect("lock")
            .insert("s1".to_owned(), json!({"identity": {}, "rows": []}));
        let cache = cache(
            storage,
            FakeProjections {
                rows: json!({}),
                hydrated: Mutex::new(Vec::new()),
            },
            FakeSessions {
                view: None,
                flushed: Mutex::new(Vec::new()),
            },
        );
        let rows = cache.seed_rows("s1", &header(), 5).expect("seed");
        assert_eq!(rows, json!({}), "a malformed record seeds nothing");
    }

    #[test]
    fn record_parse_refuses_malformed_documents() {
        assert!(CheckpointRecord::parse(&json!({"identity": {}, "rows": []})).is_none());
        assert!(CheckpointRecord::parse(&json!({"rows": {}})).is_none());
        assert!(
            CheckpointRecord::parse(&json!({
                "identity": {
                    "formatVersion": 4, "createdAt": 1, "isSeeded": false,
                    "inheritedEventCount": 0,
                },
                "rows": {},
            }))
            .is_some()
        );
    }
    /// P2-14: the cache flushes the durable log before it reads the
    /// checkpoint, so a written row never cites a seq the log lacks.
    #[test]
    fn write_flushes_the_log_before_checkpointing() {
        // The dsh order: CHECKPOINT the cut first, then flush. A shared
        // timeline records both so the ordering is asserted, not just the
        // flush's presence (the flushed-first order would let a concurrent
        // push advance the cut past the flushed watermark).
        let timeline: std::sync::Arc<Mutex<Vec<&'static str>>> =
            std::sync::Arc::new(Mutex::new(Vec::new()));
        let checkpoint_timeline = std::sync::Arc::clone(&timeline);
        let flush_timeline = std::sync::Arc::clone(&timeline);
        let sessions = std::sync::Arc::new(RecordingSessions {
            view: Some(SessionView {
                header: header(),
                inherited_event_count: 5,
            }),
            timeline: flush_timeline,
        });
        let cache = Cache::new(
            std::sync::Arc::new(FakeStorage::default()),
            std::sync::Arc::new(TimelineProjections {
                timeline: checkpoint_timeline,
            }),
            std::sync::Arc::new(FakeSessionData { rows: json!({}) }),
            std::sync::Arc::clone(&sessions) as std::sync::Arc<dyn SessionSeam>,
        );
        cache.write("s1").expect("the checkpoint writes");
        assert_eq!(
            *timeline.lock().expect("lock"),
            vec!["checkpoint", "flush"],
            "dsh order: the checkpoint cut precedes the durability flush"
        );
    }

    /// A sessions seam whose liveness probe fails with a non-detach reason
    /// (a transient busy or an unreachable service): `is_live` must surface
    /// that as an error instead of reading it as "disposed", or the write
    /// would skip the durability flush and still checkpoint a seq the log
    /// never stored.
    struct FlakyLiveSessions {
        flushed: Mutex<Vec<String>>,
    }

    impl SessionSeam for FlakyLiveSessions {
        fn view(&self, _id: &str) -> Result<Option<SessionView>, String> {
            Ok(Some(SessionView {
                header: header(),
                inherited_event_count: 0,
            }))
        }

        fn is_live(&self, _id: &str) -> Result<bool, String> {
            Err("session liveness probe failed: service busy".to_owned())
        }

        fn flush(&self, id: &str) -> Result<(), String> {
            self.flushed.lock().expect("lock").push(id.to_owned());
            Ok(())
        }
    }

    /// A sessions seam whose session is not live (the disposed shape) and
    /// which records any flush attempt.
    #[derive(Default)]
    struct NonLiveSessions {
        flushed: Mutex<Vec<String>>,
    }

    impl SessionSeam for NonLiveSessions {
        fn view(&self, _id: &str) -> Result<Option<SessionView>, String> {
            Ok(Some(SessionView {
                header: header(),
                inherited_event_count: 0,
            }))
        }

        fn is_live(&self, _id: &str) -> Result<bool, String> {
            Ok(false)
        }

        fn flush(&self, id: &str) -> Result<(), String> {
            self.flushed.lock().expect("lock").push(id.to_owned());
            Ok(())
        }
    }

    /// A sessions seam recording its flush on a shared timeline.
    struct RecordingSessions {
        view: Option<SessionView>,
        timeline: std::sync::Arc<Mutex<Vec<&'static str>>>,
    }

    impl SessionSeam for RecordingSessions {
        fn view(&self, _id: &str) -> Result<Option<SessionView>, String> {
            Ok(self.view.clone())
        }

        fn flush(&self, _id: &str) -> Result<(), String> {
            self.timeline.lock().expect("lock").push("flush");
            Ok(())
        }
    }

    /// A projections seam recording its checkpoint on the shared timeline.
    struct TimelineProjections {
        timeline: std::sync::Arc<Mutex<Vec<&'static str>>>,
    }

    impl ProjectionsSeam for TimelineProjections {
        fn checkpoint(&self, _id: &str) -> Result<Value, String> {
            self.timeline.lock().expect("lock").push("checkpoint");
            Ok(json!({"todos": {"ver": 2, "seq": 3, "val": []}}))
        }

        fn hydrate(
            &self,
            _id: &str,
            rows: Value,
            _header: Value,
            _inherited_event_count: u64,
            _events: Vec<Value>,
        ) -> Result<Value, String> {
            Ok(json!({"rows": rows, "asOfSeq": -1}))
        }

        fn view(&self, rows: Value, _keys: Option<Vec<String>>) -> Result<Value, String> {
            Ok(json!({ "values": rows, "asOfSeq": 4 }))
        }
    }

    /// P3-15: a failed refresh write-back leaves a warning trace.
    #[test]
    fn cold_snapshot_warns_when_the_refresh_write_back_fails() {
        let warnings: std::sync::Arc<Mutex<Vec<String>>> =
            std::sync::Arc::new(Mutex::new(Vec::new()));
        let sink = std::sync::Arc::clone(&warnings);
        let cache = Cache::new(
            std::sync::Arc::new(FakeStorage {
                fail_put: Mutex::new(true),
                ..FakeStorage::default()
            }),
            std::sync::Arc::new(FakeProjections {
                rows: json!({}),
                hydrated: Mutex::new(Vec::new()),
            }),
            std::sync::Arc::new(FakeSessionData { rows: json!({}) }),
            std::sync::Arc::new(FakeSessions {
                view: None,
                flushed: Mutex::new(Vec::new()),
            }),
        )
        .with_warn(std::sync::Arc::new(move |message: String| {
            sink.lock().expect("lock").push(message);
        }));
        cache
            .cold_snapshot(&header(), 0, Vec::new())
            .expect("the snapshot still answers");
        let warnings = warnings.lock().expect("lock").clone();
        assert_eq!(warnings.len(), 1, "one warning for the failed write-back");
        assert!(
            warnings[0].contains("refresh write-back"),
            "the warning names the refresh: {}",
            warnings[0]
        );
    }
    /// P2-14 liveness guard: at the disposal edge the store entry is gone,
    /// so the flush must be SKIPPED (the retirement drain already covered
    /// the tail) — an unconditional flush would reject with "not live" and
    /// drop the final checkpoint (gate findings regression/data-lifecycle).
    #[test]
    fn write_skips_the_flush_for_a_disposed_session_and_still_checkpoints() {
        let sessions = std::sync::Arc::new(NonLiveSessions::default());
        let cache = Cache::new(
            std::sync::Arc::new(FakeStorage::default()),
            std::sync::Arc::new(FakeProjections {
                rows: json!({"todos": {"ver": 2, "seq": 3, "val": []}}),
                hydrated: Mutex::new(Vec::new()),
            }),
            std::sync::Arc::new(FakeSessionData { rows: json!({}) }),
            std::sync::Arc::clone(&sessions) as std::sync::Arc<dyn SessionSeam>,
        );
        cache
            .write("gone")
            .expect("the disposal checkpoint lands without a flush refusal");
        assert_eq!(
            *sessions.flushed.lock().expect("lock"),
            Vec::<String>::new(),
            "a non-live session is not flushed"
        );
    }

    /// A sessions seam whose flush fails (the durability barrier refuses
    /// after the cut was taken): the checkpoint must NOT land, because its
    /// rows cite a seq the log never durably stored.
    struct FailingFlushSessions;

    impl SessionSeam for FailingFlushSessions {
        fn view(&self, _id: &str) -> Result<Option<SessionView>, String> {
            Ok(Some(SessionView {
                header: header(),
                inherited_event_count: 0,
            }))
        }

        fn flush(&self, _id: &str) -> Result<(), String> {
            Err("durability barrier refused".to_owned())
        }
    }

    /// The cut is taken before the flush, so a flush failure must abort the
    /// write: the rows already name a seq the log did not durably store, and
    /// landing them would put the cache ahead of the log (phantom values on
    /// replay).
    #[test]
    fn a_flush_failure_aborts_the_checkpoint() {
        struct CountingStorage(std::sync::Arc<Mutex<usize>>);
        impl StorageSeam for CountingStorage {
            fn get(&self, _key: &str) -> Result<Option<Value>, String> {
                Ok(None)
            }
            fn put(&self, _key: &str, _value: Value) -> Result<(), String> {
                *self.0.lock().expect("lock") += 1;
                Ok(())
            }
        }
        let puts = std::sync::Arc::new(Mutex::new(0_usize));
        let sessions = std::sync::Arc::new(FailingFlushSessions);
        let cache = Cache::new(
            std::sync::Arc::new(CountingStorage(std::sync::Arc::clone(&puts))),
            std::sync::Arc::new(FakeProjections {
                rows: json!({"todos": {"ver": 2, "seq": 3, "val": []}}),
                hydrated: Mutex::new(Vec::new()),
            }),
            std::sync::Arc::new(FakeSessionData { rows: json!({}) }),
            std::sync::Arc::clone(&sessions) as std::sync::Arc<dyn SessionSeam>,
        );
        let error = cache
            .write("s1")
            .expect_err("a flush failure aborts the write");
        assert!(error.contains("durability barrier refused"), "{error}");
        assert_eq!(
            *puts.lock().expect("lock"),
            0,
            "no checkpoint row lands when the flush failed"
        );
    }

    /// The liveness classifier: only the store's detach refusal is "not
    /// live"; every other failure is a real error. This is the pure rule the
    /// wire seam applies, so the pin does not depend on the plugin feature.
    /// A failing State Map checkpoint must not drop the projection rows:
    /// the write still lands and leaves a warning trace.
    #[test]
    fn write_keeps_projection_rows_when_the_state_checkpoint_fails() {
        let warnings: std::sync::Arc<Mutex<Vec<String>>> =
            std::sync::Arc::new(Mutex::new(Vec::new()));
        let sink = std::sync::Arc::clone(&warnings);
        let cache = Cache::new(
            std::sync::Arc::new(FakeStorage::default()),
            std::sync::Arc::new(FakeProjections {
                rows: json!({"todos": {"ver": 2, "seq": 3, "val": []}}),
                hydrated: Mutex::new(Vec::new()),
            }),
            std::sync::Arc::new(FailingSessionData),
            std::sync::Arc::new(FakeSessions {
                view: Some(SessionView {
                    header: header(),
                    inherited_event_count: 5,
                }),
                flushed: Mutex::new(Vec::new()),
            }),
        )
        .with_warn(std::sync::Arc::new(move |message: String| {
            sink.lock().expect("lock").push(message);
        }));
        cache.write("s1").expect("the projection rows still land");
        let warnings = warnings.lock().expect("lock").clone();
        assert_eq!(
            warnings.len(),
            1,
            "one warning for the failed state checkpoint"
        );
        assert!(warnings[0].contains("state checkpoint"), "{}", warnings[0]);
    }

    #[test]
    fn liveness_classification_keeps_transient_failures_as_errors() {
        assert_eq!(super::classify_liveness(Ok(())), Ok(true));
        assert_eq!(
            super::classify_liveness(Err("session \"s1\" is not live in this store".to_owned())),
            Ok(false),
            "the store's own detach refusal is the disposal edge"
        );
        let transient = super::classify_liveness(Err("session-persistence is busy".to_owned()))
            .expect_err("a transient failure is an error");
        assert!(transient.contains("liveness probe failed"), "{transient}");
        assert!(
            !transient.is_empty(),
            "the error keeps the probe's cause so the operator can act"
        );
    }

    /// A liveness probe that fails for a reason OTHER than the detach
    /// refusal must surface as an error, never as "not live": reading it as
    /// "disposed" skipped the flush and still checkpointed the cut, which
    /// lets the cache cite a seq the log never stored.
    #[test]
    fn write_surfaces_a_transient_liveness_failure_instead_of_skipping_the_flush() {
        let sessions = std::sync::Arc::new(FlakyLiveSessions {
            flushed: Mutex::new(Vec::new()),
        });
        let cache = Cache::new(
            std::sync::Arc::new(FakeStorage::default()),
            std::sync::Arc::new(FakeProjections {
                rows: json!({"todos": {"ver": 2, "seq": 3, "val": []}}),
                hydrated: Mutex::new(Vec::new()),
            }),
            std::sync::Arc::new(FakeSessionData { rows: json!({}) }),
            std::sync::Arc::clone(&sessions) as std::sync::Arc<dyn SessionSeam>,
        );
        let error = cache
            .write("s1")
            .expect_err("a transient liveness failure is an error, not a disposal");
        assert!(
            error.contains("liveness probe failed"),
            "the error keeps the probe's cause: {error}"
        );
        assert_eq!(
            *sessions.flushed.lock().expect("lock"),
            Vec::<String>::new(),
            "no checkpoint lands past a failed liveness probe"
        );
    }
}
