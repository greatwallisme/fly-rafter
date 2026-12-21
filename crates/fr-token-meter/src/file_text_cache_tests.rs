//! Bounds test for the token-meter per-reference request-text cache.

use crate::file_text_cache::{FILE_TEXT_CACHE_CAPACITY, FileTextCache};
use fr_wire::content::FileAttachmentRef;
use fr_wire::ids::AttachmentId;

fn reference(index: usize) -> FileAttachmentRef {
    FileAttachmentRef {
        attachment_id: AttachmentId::new(format!("att-{index}")),
        name: format!("file-{index}.md"),
        bytes: 1,
    }
}

#[test]
fn file_text_cache_evicts_past_its_bound() {
    let mut cache = FileTextCache::default();
    for index in 0..=FILE_TEXT_CACHE_CAPACITY {
        cache.insert(reference(index), format!("text-{index}"));
    }
    assert_eq!(cache.len(), FILE_TEXT_CACHE_CAPACITY);
    assert!(
        cache.get(&reference(0)).is_none(),
        "the oldest reference must evict past the bound"
    );
    assert_eq!(
        cache.get(&reference(FILE_TEXT_CACHE_CAPACITY)),
        Some(format!("text-{FILE_TEXT_CACHE_CAPACITY}"))
    );
}
