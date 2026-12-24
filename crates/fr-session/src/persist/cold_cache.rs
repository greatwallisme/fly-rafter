// Rust guideline compliant 2026-12-24
//! Bounded cache of decoded cold-read session logs.
//!
//! The decode+validate pass is the expensive part of a cold read (bug.md R2
//! — one resume issued 15 cold reads of the same log), so an unchanged
//! artifact's decoded outcome is retained. The cache is bounded by entry
//! count and estimated parsed-heap bytes with LRU eviction: a 24MB
//! decompressed JSONL session decodes to ~66MB of typed events, so an
//! unbounded-count cache pins tens of MB per session.

use std::collections::{HashMap, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use fr_wire::ids::SessionId;

use super::io::FileIdentity;
use super::read::ReadOutcome;

/// The cold-read cache cap: a small multiple of the sessions one resume or
/// a concurrent projection batch touches.
pub(super) const COLD_CACHE_CAP: usize = 16;
/// Estimated parsed-heap budget for all cached cold logs.
pub(super) const COLD_CACHE_BYTE_BUDGET: u64 = 32 * 1024 * 1024;
/// Measured heap amplification of the decoded event tree over its
/// decompressed JSONL source (24.15MB JSONL -> ~66MB parsed).
const COLD_CACHE_HEAP_FACTOR: u64 = 3;

/// The bounded cold-read cache: an id→entry map, LRU insertion order, and
/// the running estimated heap total.
#[derive(Default)]
pub(super) struct ColdCache {
    entries: HashMap<SessionId, CachedColdRead>,
    order: VecDeque<SessionId>,
    estimated_bytes: u64,
}

impl ColdCache {
    /// Returns one unchanged artifact's cached outcome and marks it most
    /// recently used.
    pub(super) fn lookup(
        &mut self,
        id: &SessionId,
        identity: &FileIdentity,
        path: &Path,
    ) -> Option<Arc<ReadOutcome>> {
        let matched = self
            .entries
            .get(id)
            .filter(|cached| cached.identity == *identity && cached.path == path)
            .map(|cached| Arc::clone(&cached.outcome));
        if matched.is_some() {
            self.touch(id);
        }
        matched
    }

    /// Stores one decoded outcome under the configured entry and byte
    /// budgets. An outcome larger than the whole byte budget is not kept.
    pub(super) fn store(
        &mut self,
        id: SessionId,
        identity: FileIdentity,
        path: PathBuf,
        outcome: Arc<ReadOutcome>,
    ) {
        let estimated_bytes = outcome.decoded_bytes.saturating_mul(COLD_CACHE_HEAP_FACTOR);
        self.insert(
            COLD_CACHE_CAP,
            COLD_CACHE_BYTE_BUDGET,
            id,
            CachedColdRead {
                path,
                identity,
                outcome,
                estimated_bytes,
            },
        );
    }

    /// Drops one session's entry and its ordering slot.
    pub(super) fn remove(&mut self, id: &SessionId) {
        if let Some(entry) = self.entries.remove(id) {
            self.estimated_bytes = self.estimated_bytes.saturating_sub(entry.estimated_bytes);
        }
        self.order.retain(|existing| existing != id);
    }

    /// Inserts one entry, evicting the least-recently-used entries while
    /// either the entry count or the estimated-byte budget is exceeded.
    fn insert(&mut self, cap: usize, byte_budget: u64, id: SessionId, entry: CachedColdRead) {
        self.remove(&id);
        if entry.estimated_bytes > byte_budget {
            return;
        }
        self.estimated_bytes = self.estimated_bytes.saturating_add(entry.estimated_bytes);
        self.order.push_back(id.clone());
        self.entries.insert(id, entry);
        while self.entries.len() > cap || self.estimated_bytes > byte_budget {
            let Some(oldest) = self.order.pop_front() else {
                break;
            };
            self.remove(&oldest);
        }
    }

    /// Marks one cached entry as most recently used.
    fn touch(&mut self, id: &SessionId) {
        if self.entries.contains_key(id) {
            self.order.retain(|existing| existing != id);
            self.order.push_back(id.clone());
        }
    }

    #[cfg(test)]
    pub(super) fn len(&self) -> usize {
        self.entries.len()
    }

    #[cfg(test)]
    pub(super) fn contains(&self, id: &SessionId) -> bool {
        self.entries.contains_key(id)
    }

    #[cfg(test)]
    pub(super) const fn estimated_bytes(&self) -> u64 {
        self.estimated_bytes
    }
}

/// One cached cold-read outcome plus the file identity it was decoded from;
/// a changed identity (append, rewrite, generation swap) invalidates the
/// entry on the next read.
struct CachedColdRead {
    path: PathBuf,
    identity: FileIdentity,
    outcome: Arc<ReadOutcome>,
    estimated_bytes: u64,
}
