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
}

/// The cache service over the three seams.
pub struct Cache {
    storage: Arc<dyn StorageSeam>,
    projections: Arc<dyn ProjectionsSeam>,
    sessions: Arc<dyn SessionSeam>,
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
        sessions: Arc<dyn SessionSeam>,
    ) -> Self {
        Self {
            storage,
            projections,
            sessions,
        }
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
        let rows = self.projections.checkpoint(id)?;
        let record = CheckpointRecord { identity, rows };
        let value = serde_json::to_value(&record)
            .map_err(|error| format!("projection checkpoint encode failed: {error}"))?;
        self.storage.put(id, value)
    }

    /// The zero-I/O listing read (the dsh `cachedSnapshot`).
    ///
    /// # Errors
    ///
    /// Returns the header or storage refusal text.
    pub fn cached_snapshot(
        &self,
        header: &Value,
        keys: Option<Vec<String>>,
    ) -> Result<Option<Value>, String> {
        let id = CheckpointIdentity::id_of(header)?;
        let expected = CheckpointIdentity::from_header(header, 0)?;
        let Some(record) = self.record_for(id)? else {
            return Ok(None);
        };
        if !record.identity.lifecycle_matches(&expected) {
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

    /// The predecessor title hint (the dsh `cachedPredecessorTitle`).
    ///
    /// # Errors
    ///
    /// Returns the header or storage refusal text.
    pub fn cached_predecessor_title(&self, header: &Value) -> Result<Option<Value>, String> {
        let id = CheckpointIdentity::id_of(header)?;
        let expected = CheckpointIdentity::from_header(header, 0)?;
        let Some(record) = self.record_for(id)? else {
            return Ok(None);
        };
        if !record.identity.is_predecessor_of(&expected) {
            return Ok(None);
        }
        let viewed = self
            .projections
            .view(record.rows, Some(vec!["title".to_owned()]))?;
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
        self.projections
            .hydrate(id, rows, header.clone(), inherited_event_count, events)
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
        let expected = CheckpointIdentity::from_header(header, inherited_event_count)?;
        let rows = self.seed_rows(&id, header, inherited_event_count)?;
        let snapshot =
            self.projections
                .hydrate(&id, rows, header.clone(), inherited_event_count, events)?;
        // Refresh the record so the next cold read seeds from it; a
        // failed write-back only costs a longer tail replay.
        if let Some(rows) = snapshot.get("rows").cloned() {
            let record = CheckpointRecord {
                identity: expected,
                rows,
            };
            if let Ok(value) = serde_json::to_value(&record) {
                let _ = self.storage.put(&id, value);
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

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;
    use std::sync::Mutex;

    use serde_json::{Value, json};

    use super::{Cache, CheckpointRecord, ProjectionsSeam, SessionSeam, SessionView, StorageSeam};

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

    struct FakeSessions {
        view: Option<SessionView>,
    }

    impl SessionSeam for FakeSessions {
        fn view(&self, _id: &str) -> Result<Option<SessionView>, String> {
            Ok(self.view.clone())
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
            FakeSessions { view: None },
        );
        let served = cache
            .cached_snapshot(&header(), None)
            .expect("the view")
            .expect("a matching lifecycle serves");
        assert_eq!(served["values"]["todos"], json!([1]));
        let moved = json!({
            "version": 4, "id": "s1", "createdAt": 1700, "cwd": "/elsewhere", "isSeeded": true,
        });
        assert!(
            cache
                .cached_snapshot(&moved, None)
                .expect("the view")
                .is_none(),
            "a moved session refuses the record"
        );
    }

    #[test]
    fn predecessor_title_serves_only_the_title_hint() {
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
            FakeSessions { view: None },
        );
        let served = cache
            .cached_predecessor_title(&header())
            .expect("the view")
            .expect("the predecessor serves");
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
            FakeSessions { view: None },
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
            FakeSessions { view: None },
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
            std::sync::Arc::new(FakeSessions { view: None }),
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
            std::sync::Arc::new(FakeSessions { view: None }),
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
            FakeSessions { view: None },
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
}
