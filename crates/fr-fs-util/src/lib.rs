//! Shared bounded filesystem reads for Fly Rafter.
//!
//! Every external-input file read goes through one helper that checks
//! `metadata().len()` first and then reads at most `max_bytes + 1`, so a
//! corrupt oversized file cannot be slurped whole. The tiered limits live
//! here instead of being re-invented per crate.

use std::fmt;
use std::fs::{self, File};
use std::io::Read;
use std::path::{Path, PathBuf};

/// Configuration/settings file ceiling (1–8 MiB tier; the upper bound).
pub const CONFIG_LIMIT: u64 = 8 * 1024 * 1024;
/// Settings document ceiling (same 1–8 MiB tier).
pub const SETTINGS_LIMIT: u64 = 8 * 1024 * 1024;
/// Compaction/checkpoint snapshot ceiling (64 MiB tier).
pub const COMPACTION_SNAPSHOT_LIMIT: u64 = 64 * 1024 * 1024;
/// Whole-session snapshot ceiling (64 MiB tier; streaming readers keep
/// line-level limits separately).
pub const SESSION_SNAPSHOT_LIMIT: u64 = 64 * 1024 * 1024;
/// Tool file-read ceiling for whole-file helper reads (large files still
/// use the tools' paged/truncated faces).
pub const TOOL_READ_LIMIT: u64 = 64 * 1024 * 1024;
/// Helper/binary artifact ceiling for SSH artifact hashing/staging (debug
/// builds of the helper binary can exceed the tool-read tier).
pub const ARTIFACT_READ_LIMIT: u64 = 512 * 1024 * 1024;
/// The session JSONL single-line ceiling (the streaming reader's bound).
pub const SESSION_LINE_LIMIT: usize = 64 * 1024 * 1024;

/// A bounded file read failure preserving the caller's context and path.
#[derive(Debug)]
pub enum BoundedReadError {
    /// The filesystem operation failed (missing, permission, directory...).
    Io {
        /// Caller-supplied context label.
        context: String,
        /// The path that was read.
        path: PathBuf,
        /// The underlying I/O error.
        source: std::io::Error,
    },
    /// The file exceeds the caller's byte limit.
    TooLarge {
        /// Caller-supplied context label.
        context: String,
        /// The path that was read.
        path: PathBuf,
        /// The configured byte ceiling.
        limit: u64,
        /// Observed size (metadata size when known, else the read length).
        actual: Option<u64>,
    },
    /// The bytes are not valid UTF-8.
    NotUtf8 {
        /// Caller-supplied context label.
        context: String,
        /// The path that was read.
        path: PathBuf,
        /// The first invalid byte offset.
        valid_up_to: usize,
    },
}

impl BoundedReadError {
    /// The underlying I/O error kind when this is an [`Self::Io`] failure.
    #[must_use]
    pub fn io_kind(&self) -> Option<std::io::ErrorKind> {
        match self {
            Self::Io { source, .. } => Some(source.kind()),
            Self::TooLarge { .. } | Self::NotUtf8 { .. } => None,
        }
    }

    /// Whether the failure is a missing path.
    #[must_use]
    pub fn is_not_found(&self) -> bool {
        self.io_kind() == Some(std::io::ErrorKind::NotFound)
    }

    /// The caller-supplied context label.
    #[must_use]
    pub fn context(&self) -> &str {
        match self {
            Self::Io { context, .. }
            | Self::TooLarge { context, .. }
            | Self::NotUtf8 { context, .. } => context,
        }
    }

    /// The path that failed.
    #[must_use]
    pub fn path(&self) -> &Path {
        match self {
            Self::Io { path, .. } | Self::TooLarge { path, .. } | Self::NotUtf8 { path, .. } => {
                path
            }
        }
    }
}

impl BoundedReadError {
    /// Converts the failure into an [`std::io::Error`], preserving the
    /// original source error (and its kind) for [`Self::Io`] failures.
    #[must_use]
    pub fn into_io(self) -> std::io::Error {
        match self {
            Self::Io { source, .. } => source,
            other => std::io::Error::new(std::io::ErrorKind::InvalidData, other.to_string()),
        }
    }
}

impl From<BoundedReadError> for std::io::Error {
    fn from(error: BoundedReadError) -> Self {
        error.into_io()
    }
}

impl fmt::Display for BoundedReadError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Io {
                context,
                path,
                source,
            } => write!(f, "{context} {}: {source}", path.display()),
            Self::TooLarge {
                context,
                path,
                limit,
                actual,
            } => match actual {
                Some(actual) => write!(
                    f,
                    "{context} {}: file is {actual} bytes, exceeding the {limit}-byte limit",
                    path.display()
                ),
                None => write!(
                    f,
                    "{context} {}: file exceeds the {limit}-byte limit",
                    path.display()
                ),
            },
            Self::NotUtf8 {
                context,
                path,
                valid_up_to,
            } => write!(
                f,
                "{context} {}: invalid UTF-8 at byte {valid_up_to}",
                path.display()
            ),
        }
    }
}

impl std::error::Error for BoundedReadError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Io { source, .. } => Some(source),
            Self::TooLarge { .. } | Self::NotUtf8 { .. } => None,
        }
    }
}

impl From<BoundedReadError> for String {
    fn from(error: BoundedReadError) -> Self {
        error.to_string()
    }
}

/// Reads one file as bytes with a byte ceiling.
///
/// # Errors
///
/// Returns [`BoundedReadError::TooLarge`] when the metadata or the read
/// exceeds `max_bytes`, [`BoundedReadError::Io`] for filesystem failures.
pub fn read_bounded(
    path: impl AsRef<Path>,
    max_bytes: u64,
    context: &str,
) -> Result<Vec<u8>, BoundedReadError> {
    let path = path.as_ref();
    let context = context.to_owned();
    if let Ok(metadata) = fs::metadata(path)
        && metadata.len() > max_bytes
    {
        return Err(BoundedReadError::TooLarge {
            context,
            path: path.to_path_buf(),
            limit: max_bytes,
            actual: Some(metadata.len()),
        });
    }
    let file = File::open(path).map_err(|source| BoundedReadError::Io {
        context: context.clone(),
        path: path.to_path_buf(),
        source,
    })?;
    let read_cap = max_bytes.saturating_add(1);
    let mut bytes = Vec::new();
    file.take(read_cap)
        .read_to_end(&mut bytes)
        .map_err(|source| BoundedReadError::Io {
            context: context.clone(),
            path: path.to_path_buf(),
            source,
        })?;
    if let Ok(read_len) = u64::try_from(bytes.len())
        && read_len > max_bytes
    {
        return Err(BoundedReadError::TooLarge {
            context,
            path: path.to_path_buf(),
            limit: max_bytes,
            actual: u64::try_from(bytes.len()).ok(),
        });
    }
    Ok(bytes)
}

/// Reads one UTF-8 file with a byte ceiling.
///
/// # Errors
///
/// Returns [`BoundedReadError::TooLarge`] past `max_bytes`,
/// [`BoundedReadError::Io`] for filesystem failures, or
/// [`BoundedReadError::NotUtf8`] when the bytes are not valid UTF-8.
pub fn read_to_string_bounded(
    path: impl AsRef<Path>,
    max_bytes: u64,
    context: &str,
) -> Result<String, BoundedReadError> {
    let path = path.as_ref();
    let bytes = read_bounded(path, max_bytes, context)?;
    String::from_utf8(bytes).map_err(|error| BoundedReadError::NotUtf8 {
        context: context.to_owned(),
        path: path.to_path_buf(),
        valid_up_to: error.utf8_error().valid_up_to(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;
    use std::sync::atomic::{AtomicU64, Ordering};

    static SEQ: AtomicU64 = AtomicU64::new(0);

    fn temp_path(label: &str) -> PathBuf {
        let seq = SEQ.fetch_add(1, Ordering::Relaxed);
        std::env::temp_dir().join(format!("fr-fs-util-{label}-{}-{seq}", std::process::id()))
    }

    fn write_fixture(label: &str, bytes: &[u8]) -> PathBuf {
        let path = temp_path(label);
        let mut file = File::create(&path).expect("fixture create");
        file.write_all(bytes).expect("fixture write");
        path
    }

    #[test]
    fn reads_within_limit() {
        let path = write_fixture("ok", b"hello");
        assert_eq!(
            read_to_string_bounded(&path, 5, "config").expect("fits"),
            "hello"
        );
        let _ = fs::remove_file(path);
    }

    #[test]
    fn refuses_oversized_file_from_metadata_and_read() {
        let path = write_fixture("big", b"0123456789");
        // metadata precheck catches it
        let error = read_bounded(&path, 4, "config").expect_err("too large");
        assert!(matches!(error, BoundedReadError::TooLarge { limit: 4, .. }));
        assert!(error.to_string().contains("exceeding the 4-byte limit"));
        let _ = fs::remove_file(path);
    }

    #[test]
    fn missing_path_preserves_context_and_kind() {
        let path = temp_path("missing");
        let error = read_to_string_bounded(&path, 16, "config").expect_err("missing");
        assert!(error.is_not_found());
        assert_eq!(error.context(), "config");
        assert!(error.to_string().contains("config"));
    }

    #[test]
    fn invalid_utf8_reports_offset() {
        let path = write_fixture("utf8", &[0x66, 0x6f, 0xff]);
        let error = read_to_string_bounded(&path, 16, "config").expect_err("bad utf8");
        assert!(matches!(
            error,
            BoundedReadError::NotUtf8 { valid_up_to: 2, .. }
        ));
        let _ = fs::remove_file(path);
    }

    #[test]
    fn directory_read_is_an_io_error() {
        let dir = temp_path("dir");
        fs::create_dir_all(&dir).expect("dir create");
        let error = read_bounded(&dir, CONFIG_LIMIT, "dir").expect_err("directory read fails");
        assert!(matches!(error, BoundedReadError::Io { .. }));
        let _ = fs::remove_dir_all(dir);
    }

    #[cfg(unix)]
    #[test]
    fn symlink_follows_or_reports_broken_target() {
        use std::os::unix::fs::symlink;
        let target = write_fixture("target", b"linked");
        let link = temp_path("link");
        symlink(&target, &link).expect("symlink");
        assert_eq!(
            read_to_string_bounded(&link, 16, "link").expect("follows"),
            "linked"
        );
        let broken = temp_path("broken-link");
        symlink(temp_path("gone"), &broken).expect("broken symlink");
        let error = read_to_string_bounded(&broken, 16, "fixture").expect_err("broken");
        assert!(error.is_not_found());
        let _ = fs::remove_file(link);
        let _ = fs::remove_file(broken);
        let _ = fs::remove_file(target);
    }
}
