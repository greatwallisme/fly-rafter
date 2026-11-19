// Rust guideline compliant 2026-11-19
//! The spill-file lifecycle: a discarded spill unlinks its file instead of
//! leaving an orphan in the private directory (the `shell.md` P1-4 defect).
//!
//! dsh's `discardSpill` closes and unlinks; fr used to drop the handle and
//! forget the path, leaving up to `max-spill-bytes` per overflowing command
//! on disk while the tool result still handed that path to the model.
//!
//! The assertions count files in the private spill directory rather than
//! trusting the advertised path: a discarded spill also stops advertising its
//! path, so "no path" alone would pass even when the file survives.

use fr_shell::subprocess::{OutputCollector, SpillCap};
use std::path::Path;
use std::sync::Mutex;

/// The suite runs in one process and shares one private spill directory;
/// serializing keeps each test's file census attributable to its own spill.
static SPILL_GATE: Mutex<()> = Mutex::new(());

/// Spill files currently present in the private directory.
fn spill_files() -> Vec<std::path::PathBuf> {
    let dir = std::env::temp_dir();
    let mut found = Vec::new();
    let Ok(entries) = std::fs::read_dir(&dir) else {
        return found;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_dir() {
            let name = path.file_name().unwrap_or_default().to_string_lossy();
            if !name.starts_with("fr-subprocess-") {
                continue;
            }
            if let Ok(inner) = std::fs::read_dir(&path) {
                for file in inner.flatten() {
                    found.push(file.path());
                }
            }
        }
    }
    found
}

/// A stream that outgrows the spill cap discards the spill and removes the
/// file it had written.
#[test]
fn an_over_cap_stream_leaves_no_spill_file() {
    let _gate = SPILL_GATE
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let before = spill_files();
    // 11 keeps the first chunk (10 bytes) inside the cap so the file is
    // created; the second chunk puts the whole stream over it.
    let spill = SpillCap { max_bytes: 11 };
    let collector = OutputCollector::new(4, "stdout", Some(spill));
    // First chunk overflows the in-memory tail and opens the spill file.
    collector.push(b"0123456789");
    // The spill exists right now: the second push has not happened yet.
    let during = spill_files();
    assert!(
        during.len() > before.len(),
        "the first overflow must actually create a spill file"
    );
    // Second chunk pushes the whole stream past the spill cap, discarding the
    // spill.
    collector.push(b"abcdefghij");
    let output = collector.finalize();
    assert!(
        output.spill_path.is_none(),
        "a discarded spill must not advertise a path: {:?}",
        output.spill_path
    );
    let after = spill_files();
    let leaked: Vec<&std::path::PathBuf> =
        after.iter().filter(|path| !before.contains(path)).collect();
    assert!(
        leaked.is_empty(),
        "a discarded spill file must be unlinked, not orphaned: {leaked:?}"
    );
}

/// The control: a stream within the spill cap keeps its file, and that path
/// stays readable for the consumer.
#[test]
fn an_in_cap_stream_keeps_a_readable_spill_file() {
    let _gate = SPILL_GATE
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let spill = SpillCap { max_bytes: 1 << 20 };
    let collector = OutputCollector::new(4, "stdout", Some(spill));
    // Overflow the in-memory tail (4 bytes) so the spill opens, but stay well
    // under the spill cap.
    collector.push(b"0123456789");
    let output = collector.finalize();
    let path = output
        .spill_path
        .as_deref()
        .expect("an in-cap stream keeps its spill file");
    assert!(
        Path::new(path).exists(),
        "the kept spill file stays on disk"
    );
    let contents = std::fs::read_to_string(path).expect("the spill file is readable");
    assert_eq!(contents, "0123456789", "the spill carries the whole stream");
    let _ignored = std::fs::remove_file(path);
}
