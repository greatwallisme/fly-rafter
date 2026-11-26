// Rust guideline compliant 2026-11-26
//! Whole-file captures around file-tool edits (the dsh `capture.ts`
//! port).
//!
//! The content of a path before the turn's first mutation of it and at
//! turn end, stored content-addressed under the session's temporary
//! directory so both sides of a comparison survive later edits without
//! depending on git.

use sha1::{Digest, Sha1};
use std::io::Read;
use std::path::Path;

/// Bytes git inspects for a NUL byte before treating content as binary
/// (the dsh `BINARY_PROBE_BYTES`).
const BINARY_PROBE_BYTES: usize = 8000;

/// One captured side of a path (the dsh `Capture`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Capture {
    /// No file at the path.
    Absent,
    /// A regular file larger than the configured cap; its content is
    /// not stored.
    Oversized,
    /// A stored copy, named by the SHA-1 of its bytes.
    File {
        /// The content-addressed copy's absolute path.
        file: String,
        /// Whether the first probe window holds a NUL byte.
        binary: bool,
    },
}

/// Whether one filesystem error names a missing path (the dsh
/// `isMissing`'s `ENOENT` arm).
fn is_missing(error: &std::io::Error) -> bool {
    error.kind() == std::io::ErrorKind::NotFound
}

/// Stores the current content of one path (the dsh `captureFile`).
///
/// At most `max_bytes + 1` bytes are read, so a file that grows past
/// the cap while it is read costs no more memory than the cap.
///
/// # Errors
///
/// The path cannot be opened or read for a reason other than absence,
/// or the copy cannot be written.
pub fn capture_file(
    absolute: &str,
    directory: &str,
    max_bytes: usize,
) -> Result<Option<Capture>, String> {
    let mut handle = match std::fs::File::open(Path::new(absolute)) {
        Ok(handle) => handle,
        Err(error) if is_missing(&error) => return Ok(Some(Capture::Absent)),
        Err(error) => return Err(error.to_string()),
    };
    let metadata = match handle.metadata() {
        Ok(metadata) => metadata,
        Err(error) => return Err(error.to_string()),
    };
    if !metadata.is_file() {
        return Ok(None);
    }
    let probe_length = max_bytes.saturating_add(1);
    let mut probe = vec![0_u8; probe_length];
    let mut length = 0_usize;
    while length < probe.len() {
        let read = handle
            .read(&mut probe[length..])
            .map_err(|error| error.to_string())?;
        if read == 0 {
            break;
        }
        length += read;
    }
    if length > max_bytes {
        return Ok(Some(Capture::Oversized));
    }
    let bytes = &probe[..length];
    let digest = Sha1::digest(bytes);
    let file = Path::new(directory).join(hex(&digest));
    std::fs::create_dir_all(directory).map_err(|error| error.to_string())?;
    // Identical content across paths and turns shares one copy; an
    // existing copy stays as is (the dsh `wx` flag).
    if let Err(error) = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&file)
    {
        if error.kind() != std::io::ErrorKind::AlreadyExists {
            return Err(error.to_string());
        }
    } else if let Err(error) = std::fs::write(&file, bytes) {
        return Err(error.to_string());
    }
    Ok(Some(Capture::File {
        file: file.to_string_lossy().into_owned(),
        binary: bytes[..length.min(BINARY_PROBE_BYTES)].contains(&0),
    }))
}

/// Whether two captures are known to hold the same content (the dsh
/// `sameCapture`).
///
/// Two absent sides are the same; two stored copies are the same when
/// their bytes hash alike; an oversized side is never known to match
/// anything, since its content was not read.
#[must_use]
pub fn same_capture(a: &Capture, b: &Capture) -> bool {
    match (a, b) {
        (Capture::Absent, Capture::Absent) => true,
        (Capture::File { file: a_file, .. }, Capture::File { file: b_file, .. }) => {
            a_file == b_file
        }
        _ => false,
    }
}

/// Lowercase hex of one digest (the dsh `digest('hex')`).
fn hex(bytes: &[u8]) -> String {
    use std::fmt::Write as _;
    let mut out = String::with_capacity(bytes.len() * 2);
    for byte in bytes {
        // Writing into a String cannot fail.
        let _ = write!(out, "{byte:02x}");
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Scratch(std::path::PathBuf);

    impl Scratch {
        fn new(tag: &str) -> Self {
            let dir = std::env::temp_dir().join(format!(
                "fr-changes-capture-{tag}-{}-{}",
                std::process::id(),
                std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .map(|value| value.as_nanos())
                    .unwrap_or_default()
            ));
            std::fs::create_dir_all(&dir).expect("scratch dir creates");
            Self(dir)
        }

        fn path(&self, name: &str) -> String {
            self.0.join(name).to_string_lossy().into_owned()
        }

        fn dir(&self) -> String {
            self.0.to_string_lossy().into_owned()
        }
    }

    impl Drop for Scratch {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn captures_content_content_addressed_and_detects_binary() {
        let scratch = Scratch::new("basic");
        let path = scratch.path("a.txt");
        std::fs::write(&path, b"hello\nworld\n").expect("file writes");
        let captures_dir = scratch.path("captures");
        let Some(Capture::File { file, binary }) =
            capture_file(&path, &captures_dir, 1024).expect("capture succeeds")
        else {
            panic!("a regular file captures as a file copy");
        };
        assert!(!binary);
        let stored = std::fs::read(&file).expect("stored copy reads");
        assert_eq!(stored, b"hello\nworld\n");
        // The name is the SHA-1 of the bytes.
        let expected = {
            use sha1::Digest as _;
            let digest = sha1::Sha1::digest(b"hello\nworld\n");
            hex(&digest)
        };
        assert!(file.ends_with(&expected));
    }

    #[test]
    fn identical_content_shares_one_copy() {
        let scratch = Scratch::new("share");
        let captures_dir = scratch.path("captures");
        let a = scratch.path("a.txt");
        let b = scratch.path("b.txt");
        std::fs::write(&a, b"same").expect("a writes");
        std::fs::write(&b, b"same").expect("b writes");
        let first = capture_file(&a, &captures_dir, 1024).expect("a captures");
        let second = capture_file(&b, &captures_dir, 1024).expect("b captures");
        assert_eq!(first, second, "identical bytes share the copy");
        assert!(same_capture(
            first.as_ref().expect("file"),
            second.as_ref().expect("file")
        ));
    }

    #[test]
    fn absent_and_non_regular_files_classify() {
        let scratch = Scratch::new("absent");
        let captures_dir = scratch.path("captures");
        assert_eq!(
            capture_file(&scratch.path("missing"), &captures_dir, 1024)
                .expect("absence is a result"),
            Some(Capture::Absent)
        );
        assert_eq!(
            capture_file(&scratch.dir(), &captures_dir, 1024).expect("directory probe"),
            None
        );
    }

    #[test]
    fn oversized_files_are_flagged_without_content() {
        let scratch = Scratch::new("oversized");
        let path = scratch.path("big.bin");
        std::fs::write(&path, vec![7_u8; 300]).expect("big file writes");
        assert_eq!(
            capture_file(&path, &scratch.path("captures"), 100).expect("oversize is a result"),
            Some(Capture::Oversized)
        );
    }

    #[test]
    fn nul_probe_marks_binary_and_same_capture_rejects_mixed_sides() {
        let scratch = Scratch::new("binary");
        let captures_dir = scratch.path("captures");
        let path = scratch.path("bin.dat");
        std::fs::write(&path, [0_u8, 1, 2]).expect("binary writes");
        let Some(Capture::File { binary, .. }) =
            capture_file(&path, &captures_dir, 1024).expect("binary captures")
        else {
            panic!("binary file captures as a copy");
        };
        assert!(binary);
        assert!(!same_capture(&Capture::Absent, &Capture::Oversized));
        assert!(!same_capture(&Capture::Oversized, &Capture::Oversized));
        assert!(same_capture(&Capture::Absent, &Capture::Absent));
    }
}
