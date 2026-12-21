//! Bounded per-reference request-text cache for the token meter.
//!
//! The key is the durable [`fr_wire::content::FileAttachmentRef`]: the
//! resolved handle text is immutable for one reference. Bounding the
//! cache keeps a long-lived activation from retaining every handle text
//! it ever measured; eviction only re-resolves through the LLM face.

use std::collections::{HashMap, VecDeque};
use std::sync::PoisonError;

use fr_wire::content::FileAttachmentRef;

/// The per-reference request-text cache bound: enough for a session's
/// live file attachments; eviction only re-resolves through the llm face.
pub const FILE_TEXT_CACHE_CAPACITY: usize = 256;

/// The per-reference request-text cache answer bound.
#[derive(Debug, Default)]
pub struct FileTextCache {
    map: HashMap<FileAttachmentRef, String>,
    order: VecDeque<FileAttachmentRef>,
}

impl FileTextCache {
    /// Returns the cached answer and refreshes the reference to
    /// most-recently-used.
    pub fn get(&mut self, reference: &FileAttachmentRef) -> Option<String> {
        let text = self.map.get(reference)?.clone();
        if let Some(position) = self.order.iter().position(|seen| seen == reference) {
            self.order.remove(position);
        }
        self.order.push_back(reference.clone());
        Some(text)
    }

    /// Stores one resolved answer, evicting the oldest reference past the
    /// bound so the activation-lifetime cache cannot grow without limit.
    pub fn insert(&mut self, reference: FileAttachmentRef, text: String) {
        if self.map.contains_key(&reference) {
            if let Some(position) = self.order.iter().position(|seen| seen == &reference) {
                self.order.remove(position);
            }
        } else if self.order.len() >= FILE_TEXT_CACHE_CAPACITY
            && let Some(evicted) = self.order.pop_front()
        {
            self.map.remove(&evicted);
        }
        self.order.push_back(reference.clone());
        self.map.insert(reference, text);
    }

    /// The number of retained reference answers.
    pub fn len(&self) -> usize {
        self.map.len()
    }
}

/// Locks one cache mutex, recovering the guard after a worker panic
/// (the cache is plain data, so a poisoned lock keeps serving).
pub fn lock(cache: &std::sync::Mutex<FileTextCache>) -> std::sync::MutexGuard<'_, FileTextCache> {
    cache.lock().unwrap_or_else(PoisonError::into_inner)
}
