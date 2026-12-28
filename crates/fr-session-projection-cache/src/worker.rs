//! The write-behind worker.
//!
//! Mandatory session edges flush immediately; every other committed event
//! rides the count/interval throttle. The worker owns the dirty
//! bookkeeping and calls the cache's durable write; failures are contained
//! (a lost write only costs a longer tail replay).

use std::collections::HashMap;
use std::sync::Arc;
use std::sync::mpsc::{Receiver, RecvTimeoutError};
use std::time::{Duration, Instant};

#[cfg(test)]
use serde_json::Value;

use crate::config::CacheConfig;
use crate::core::Cache;

const EV_SESSION_CREATED: u32 = 1;
const EV_SESSION_EVENT: u32 = 2;
const EV_SESSION_DISPOSED: u32 = 3;

pub(crate) enum Msg {
    Event { id: String, lenient: bool },
    Stop,
}

pub(crate) struct Dirty {
    pub(crate) pending: u64,
    pub(crate) deadline: Option<Instant>,
}

pub(crate) struct Worker {
    pub(crate) cache: Arc<Cache>,
    pub(crate) config: CacheConfig,
    pub(crate) rx: Receiver<Msg>,
    pub(crate) warn: Arc<dyn Fn(String) + Send + Sync>,
    pub(crate) dirty: HashMap<String, Dirty>,
}

impl Worker {
    pub(crate) fn run(mut self) {
        loop {
            let timeout = self
                .dirty
                .values()
                .filter_map(|state| state.deadline)
                .min()
                .map_or(Duration::from_secs(3_600), |deadline| {
                    deadline.saturating_duration_since(Instant::now())
                });
            match self.rx.recv_timeout(timeout) {
                Ok(Msg::Event { id, lenient }) => {
                    if lenient {
                        self.flush(&id);
                        continue;
                    }
                    let threshold = self.config.write_every_events;
                    let interval = Duration::from_millis(self.config.write_interval_ms);
                    let state = self.dirty.entry(id.clone()).or_insert(Dirty {
                        pending: 0,
                        deadline: None,
                    });
                    state.pending += 1;
                    if state.pending >= threshold {
                        self.flush(&id);
                    } else if state.deadline.is_none() {
                        state.deadline = Some(Instant::now() + interval);
                        let _ = &id;
                    }
                }
                Ok(Msg::Stop) | Err(RecvTimeoutError::Disconnected) => return,
                Err(RecvTimeoutError::Timeout) => {
                    let now = Instant::now();
                    let due: Vec<String> = self
                        .dirty
                        .iter()
                        .filter(|(_, state)| state.deadline.is_some_and(|deadline| deadline <= now))
                        .map(|(id, _)| id.clone())
                        .collect();
                    for id in due {
                        self.flush(&id);
                    }
                }
            }
        }
    }

    fn flush(&mut self, id: &str) {
        self.dirty.remove(id);
        if let Err(error) = self.cache.write(id) {
            (self.warn)(format!(
                "fr-session-projection-cache: write for \"{id}\" failed (cache stays stale): {error}"
            ));
        }
    }
}

/// Maps one kernel event onto the worker message: the created/disposed
/// edges and turn/end are mandatory (immediate flush); every other
/// committed event rides the count/interval throttle.
#[cfg(test)]
pub(crate) fn classify_event(event: u32, request: &Value) -> Result<Msg, String> {
    let id = request
        .get("sessionId")
        .and_then(Value::as_str)
        .ok_or_else(|| "sessionId must be a string".to_owned())?
        .to_owned();
    let kind = request.pointer("/event/type").and_then(Value::as_str);
    classify_event_fields(event, id, kind)
}

/// The typed-envelope classifier shared by the shell's event entry (no
/// `Value` tree for large event bodies) and the compatibility wrapper.
pub(crate) fn classify_event_fields(
    event: u32,
    id: String,
    kind: Option<&str>,
) -> Result<Msg, String> {
    match event {
        EV_SESSION_CREATED | EV_SESSION_DISPOSED => Ok(Msg::Event { id, lenient: true }),
        EV_SESSION_EVENT => Ok(Msg::Event {
            id,
            lenient: kind == Some("turn/end"),
        }),
        other => Err(format!("unknown event id {other}")),
    }
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
    use std::sync::mpsc;
    use std::sync::{Arc, Mutex};
    use std::time::{Duration, Instant};

    use serde_json::json;

    use super::{Msg, Worker};
    use crate::config::CacheConfig;
    use crate::core::{Cache, ProjectionsSeam, SessionSeam, SessionView, StorageSeam};

    struct CountingStorage {
        puts: Arc<AtomicUsize>,
        fail: Arc<AtomicBool>,
    }

    impl StorageSeam for CountingStorage {
        fn get(&self, _key: &str) -> Result<Option<serde_json::Value>, String> {
            Ok(None)
        }

        fn put(&self, _key: &str, _value: serde_json::Value) -> Result<(), String> {
            if self.fail.load(Ordering::SeqCst) {
                return Err("storage unavailable".to_owned());
            }
            self.puts.fetch_add(1, Ordering::SeqCst);
            Ok(())
        }
    }

    struct FixedProjections;

    impl ProjectionsSeam for FixedProjections {
        fn checkpoint(&self, _id: &str) -> Result<serde_json::Value, String> {
            Ok(json!({"todos": {"ver": 2, "seq": 1, "val": []}}))
        }

        fn hydrate(
            &self,
            _id: &str,
            _rows: serde_json::Value,
            _header: serde_json::Value,
            _inherited_event_count: u64,
            _events: Vec<serde_json::Value>,
        ) -> Result<serde_json::Value, String> {
            Ok(json!({"rows": {}, "asOfSeq": -1}))
        }

        fn view(
            &self,
            _rows: serde_json::Value,
            _keys: Option<Vec<String>>,
        ) -> Result<serde_json::Value, String> {
            Ok(json!({"values": {}, "asOfSeq": -1}))
        }
    }

    struct FixedSessionData;

    impl crate::core::SessionDataSeam for FixedSessionData {
        fn checkpoint(&self, _id: &str) -> Result<serde_json::Value, String> {
            Ok(json!({}))
        }

        fn hydrate(
            &self,
            _id: &str,
            rows: serde_json::Value,
            _header: serde_json::Value,
            _inherited_event_count: u64,
            _events: Vec<serde_json::Value>,
        ) -> Result<serde_json::Value, String> {
            Ok(json!({"rows": rows, "asOfSeq": -1}))
        }
    }

    struct FixedSessions;

    impl SessionSeam for FixedSessions {
        fn view(&self, _id: &str) -> Result<Option<SessionView>, String> {
            Ok(Some(SessionView {
                header: json!({
                    "version": 4, "id": "s1", "createdAt": 1, "isSeeded": false,
                }),
                inherited_event_count: 0,
            }))
        }
    }

    struct Harness {
        tx: mpsc::Sender<Msg>,
        puts: Arc<AtomicUsize>,
        handle: std::thread::JoinHandle<()>,
        warn: Arc<Mutex<Vec<String>>>,
    }

    fn harness(fail: Arc<AtomicBool>) -> Harness {
        let puts = Arc::new(AtomicUsize::new(0));
        let cache = Arc::new(Cache::new(
            Arc::new(CountingStorage {
                puts: Arc::clone(&puts),
                fail,
            }),
            Arc::new(FixedProjections),
            Arc::new(FixedSessionData),
            Arc::new(FixedSessions),
        ));
        let (tx, rx) = mpsc::channel();
        let warn = Arc::new(Mutex::new(Vec::new()));
        let sink = Arc::clone(&warn);
        let worker = Worker {
            cache,
            config: CacheConfig {
                write_every_events: 2,
                write_interval_ms: 40,
            },
            rx,
            warn: Arc::new(move |message| sink.lock().expect("lock").push(message)),
            dirty: std::collections::HashMap::new(),
        };
        let handle = std::thread::spawn(move || worker.run());
        Harness {
            tx,
            puts,
            handle,
            warn,
        }
    }

    fn wait_until(mut condition: impl FnMut() -> bool) {
        let deadline = Instant::now() + Duration::from_secs(2);
        while !condition() {
            assert!(Instant::now() < deadline, "condition not reached in time");
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    #[test]
    fn created_disposed_and_turn_end_are_mandatory_while_other_events_throttle() {
        let created = super::classify_event(1, &json!({"sessionId": "s1"})).expect("created");
        let disposed = super::classify_event(3, &json!({"sessionId": "s1"})).expect("disposed");
        let end = super::classify_event(
            2,
            &json!({"sessionId": "s1", "event": {"type": "turn/end"}}),
        )
        .expect("turn end");
        let other = super::classify_event(
            2,
            &json!({"sessionId": "s1", "event": {"type": "assistant/message"}}),
        )
        .expect("other");
        for message in [&created, &disposed, &end] {
            assert!(matches!(message, super::Msg::Event { lenient: true, .. }));
        }
        assert!(matches!(other, super::Msg::Event { lenient: false, .. }));
    }

    #[test]
    fn created_and_disposed_mandatory_edges_write_through_the_worker() {
        let Harness {
            tx, puts, handle, ..
        } = harness(Arc::new(AtomicBool::new(false)));
        for (event, expected) in [(1u32, 1usize), (3u32, 2usize)] {
            let message = super::classify_event(event, &json!({"sessionId": "s1"}))
                .expect("the mandatory edge");
            tx.send(message).expect("the mandatory event");
            wait_until(|| puts.load(Ordering::SeqCst) == expected);
        }
        tx.send(Msg::Stop).expect("stop");
        let _ = handle.join();
    }

    #[test]
    fn worker_writes_on_the_count_and_interval_triggers_and_mandatory_edges() {
        let Harness {
            tx, puts, handle, ..
        } = harness(Arc::new(AtomicBool::new(false)));
        tx.send(Msg::Event {
            id: "s1".to_owned(),
            lenient: false,
        })
        .expect("first event");
        assert_eq!(puts.load(Ordering::SeqCst), 0, "one event stays dirty");
        tx.send(Msg::Event {
            id: "s1".to_owned(),
            lenient: false,
        })
        .expect("second event");
        wait_until(|| puts.load(Ordering::SeqCst) == 1);
        tx.send(Msg::Event {
            id: "s1".to_owned(),
            lenient: false,
        })
        .expect("interval event");
        wait_until(|| puts.load(Ordering::SeqCst) == 2);
        tx.send(Msg::Event {
            id: "s1".to_owned(),
            lenient: true,
        })
        .expect("mandatory event");
        wait_until(|| puts.load(Ordering::SeqCst) == 3);
        tx.send(Msg::Stop).expect("stop");
        let _ = handle.join();
    }

    #[test]
    fn worker_contains_a_failed_write_and_self_heals() {
        let fail = Arc::new(AtomicBool::new(true));
        let Harness {
            tx,
            puts,
            handle,
            warn,
        } = harness(Arc::clone(&fail));
        tx.send(Msg::Event {
            id: "s1".to_owned(),
            lenient: true,
        })
        .expect("failed event");
        wait_until(|| warn.lock().expect("lock").len() == 1);
        assert_eq!(
            puts.load(Ordering::SeqCst),
            0,
            "the failed write is contained"
        );
        fail.store(false, Ordering::SeqCst);
        tx.send(Msg::Event {
            id: "s1".to_owned(),
            lenient: true,
        })
        .expect("healing event");
        wait_until(|| puts.load(Ordering::SeqCst) == 1);
        tx.send(Msg::Stop).expect("stop");
        let _ = handle.join();
    }
}
