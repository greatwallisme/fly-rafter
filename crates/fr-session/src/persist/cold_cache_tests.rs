// Rust guideline compliant 2026-12-24
//! Unit tests for the bounded cold-read cache.

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use fr_wire::content::RawObject;
use fr_wire::event::{
    SessionEvent, SessionEventData, SessionHeader, TurnEndData, TurnEndReason, TurnEndReasonKind,
    TurnStartData,
};
use fr_wire::ids::{SessionId, SessionSeq};

use super::SESSION_FORMAT_VERSION;
use super::backend::JsonlBackend;
use super::cold_cache::ColdCache;
use super::io::FileIdentity;
use super::read::ReadOutcome;
use crate::vocabulary::EventVocabulary;

fn identity() -> FileIdentity {
    FileIdentity {
        dev: 1,
        ino: 1,
        size: 0,
        mtime_ns: 0,
        ctime_ns: 0,
    }
}

fn outcome(id: &str, decoded_bytes: u64) -> Arc<ReadOutcome> {
    Arc::new(ReadOutcome {
        meta: SessionHeader {
            version: SESSION_FORMAT_VERSION,
            id: SessionId::new(id.to_owned()),
            created_at: 1,
            cwd: None,
            parent_session: None,
            is_seeded: false,
            origin: None,
            delegation_depth: None,
            agent_preset: None,
        },
        inherited_event_count: 0,
        events: Vec::new(),
        torn_truncate_to: None,
        recovered_tail: Vec::new(),
        decoded_bytes,
    })
}

fn store(cache: &mut ColdCache, id: &str, decoded_bytes: u64) {
    cache.store(
        SessionId::new(id.to_owned()),
        identity(),
        PathBuf::from(id),
        outcome(id, decoded_bytes),
    );
}

#[test]
fn cold_cache_enforces_byte_budget_and_lru_eviction() {
    const BLOCK: u64 = 4 * 1024 * 1024;
    let mut cache = ColdCache::default();
    store(&mut cache, "cache-a", BLOCK);
    store(&mut cache, "cache-b", BLOCK);
    let id_a = SessionId::new("cache-a".to_owned());
    let id_b = SessionId::new("cache-b".to_owned());
    assert!(
        cache
            .lookup(&id_a, &identity(), &PathBuf::from("cache-a"))
            .is_some()
    );
    store(&mut cache, "cache-c", BLOCK);
    assert!(cache.contains(&id_a));
    assert!(!cache.contains(&id_b));
    assert_eq!(cache.len(), 2);
    assert_eq!(cache.estimated_bytes(), 24 * 1024 * 1024);

    let big = SessionId::new("cache-big".to_owned());
    store(&mut cache, "cache-big", 3 * BLOCK);
    assert!(!cache.contains(&big));
    assert!(cache.contains(&id_a));
    assert_eq!(cache.estimated_bytes(), 24 * 1024 * 1024);
}

#[test]
fn cold_cache_oversize_tier_slices_the_retained_decode() {
    let mut cache = ColdCache::default();
    let big = SessionId::new("cache-big".to_owned());
    // 12MB decoded -> 36MB estimated: over the regular budget, inside the
    // oversize slot.
    store(&mut cache, "cache-big", 12 * 1024 * 1024);
    assert!(
        cache
            .lookup(&big, &identity(), &PathBuf::from("cache-big"))
            .is_some(),
        "an oversize outcome must be retained for windowed slicing"
    );
    // A changed identity invalidates the slot like a regular entry.
    let mut stale = identity();
    stale.size = 7;
    assert!(
        cache
            .lookup(&big, &stale, &PathBuf::from("cache-big"))
            .is_none()
    );
    // An outcome past the oversize budget is not kept at all (the heap
    // factor is 3: this decoded size estimates just past the budget).
    let huge = SessionId::new("cache-huge".to_owned());
    store(
        &mut cache,
        "cache-huge",
        super::cold_cache::COLD_CACHE_OVERSIZE_BYTE_BUDGET / 3 + 1,
    );
    assert!(
        cache
            .lookup(&huge, &identity(), &PathBuf::from("cache-huge"))
            .is_none(),
        "an outcome past the oversize budget is not kept"
    );
    // Removal clears the slot.
    store(&mut cache, "cache-big", 12 * 1024 * 1024);
    cache.remove(&big);
    assert!(
        cache
            .lookup(&big, &identity(), &PathBuf::from("cache-big"))
            .is_none()
    );
}

#[test]
fn cold_cache_oversize_lru_keeps_two_sessions_and_drops_the_stale_regular_entry() {
    let mut cache = ColdCache::default();
    // A regular-tier entry that later grows past the budget: the stale
    // regular entry must not survive the oversize promotion.
    let grown = SessionId::new("cache-grown".to_owned());
    store(&mut cache, "cache-grown", 9 * 1024 * 1024);
    store(&mut cache, "cache-grown", 12 * 1024 * 1024);
    assert_eq!(
        cache.len(),
        0,
        "the identity-dead regular entry is dropped on the oversize promotion"
    );
    // One interleaved large session joins it (tier holds two).
    store(&mut cache, "cache-big", 12 * 1024 * 1024);
    assert!(
        cache
            .lookup(&grown, &identity(), &PathBuf::from("cache-grown"))
            .is_some()
    );
    // A third oversize store evicts the oldest slot (LRU).
    let other = SessionId::new("cache-big2".to_owned());
    store(&mut cache, "cache-big2", 12 * 1024 * 1024);
    assert!(
        cache
            .lookup(&grown, &identity(), &PathBuf::from("cache-grown"))
            .is_none(),
        "the oldest oversize slot is evicted beyond the cap"
    );
    assert!(
        cache
            .lookup(&other, &identity(), &PathBuf::from("cache-big2"))
            .is_some()
    );
}

#[test]
fn cold_cache_evicts_when_the_entry_cap_is_reached() {
    let mut cache = ColdCache::default();
    for index in 0..=super::cold_cache::COLD_CACHE_CAP {
        store(&mut cache, &format!("cap-{index}"), 1);
    }
    assert_eq!(cache.len(), super::cold_cache::COLD_CACHE_CAP);
    assert!(!cache.contains(&SessionId::new("cap-0".to_owned())));
    assert!(cache.contains(&SessionId::new(format!(
        "cap-{}",
        super::cold_cache::COLD_CACHE_CAP
    ))));
}

fn header(id: &str) -> SessionHeader {
    SessionHeader {
        version: SESSION_FORMAT_VERSION,
        id: SessionId::new(id.to_owned()),
        created_at: 1,
        cwd: None,
        parent_session: None,
        is_seeded: false,
        origin: None,
        delegation_depth: None,
        agent_preset: None,
    }
}

fn turn(seq: u64, index: u64) -> Vec<SessionEvent> {
    let event = |seq: u64, data: SessionEventData| SessionEvent {
        seq: SessionSeq::new(seq).expect("seq"),
        time: 1_000 + i64::try_from(seq).expect("seq fits i64"),
        data,
        ignorable: None,
        surface_op: None,
        source_event_seqs: None,
    };
    vec![
        event(
            seq,
            SessionEventData::TurnStart(TurnStartData {
                turn: index,
                extra: RawObject::new(),
            }),
        ),
        event(
            seq + 1,
            SessionEventData::TurnEnd(TurnEndData {
                turn: index,
                reason: TurnEndReason::Known(TurnEndReasonKind::Completed),
                extra: RawObject::new(),
            }),
        ),
    ]
}

fn temp_root(tag: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!(
        "fr-session-{tag}-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |duration| duration.as_nanos())
    ));
    let _ = fs::remove_dir_all(&dir);
    dir
}

#[test]
fn uncached_cold_read_reuses_but_does_not_populate_the_cache() {
    let root = temp_root("cold-uncached");
    let backend = JsonlBackend::builder(
        Path::new(&root),
        Arc::new(Mutex::new(EventVocabulary::core())),
    )
    .batch_max_delay(Duration::from_millis(30))
    .build()
    .expect("backend builds");
    let handle = backend
        .create(&header("s-cold-uncached"), 0)
        .expect("create");
    handle.append(&turn(0, 1)).expect("append");
    handle.flush().expect("flush");
    let id = handle.id().clone();
    let first = backend
        .cold_read_with_revision_uncached(&id)
        .expect("uncached read")
        .expect("stored")
        .0;
    let cached = backend
        .cold_read_with_revision(&id)
        .expect("cached read")
        .expect("stored")
        .0;
    assert!(
        !Arc::ptr_eq(&first, &cached),
        "an uncached miss must not populate the cache"
    );
    let reused = backend
        .cold_read_with_revision_uncached(&id)
        .expect("uncached reuse")
        .expect("stored")
        .0;
    assert!(
        Arc::ptr_eq(&cached, &reused),
        "an existing cache entry is still reused"
    );
    let _ = fs::remove_dir_all(&root);
}
