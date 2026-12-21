//! Lock-file discovery and parsing for the IDE extension's loopback servers.
//!
//! Each `VSCode` window writes `<FR_HOME>/ide/<port>.lock` with its pid,
//! workspace folders, transport and per-activation auth token. Stale locks
//! (dead pid) and malformed entries are skipped rather than failing the scan.

use std::fmt;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

/// The directory name under `FR_HOME` where IDE extensions write lock files.
pub const LOCK_DIR: &str = "ide";

/// Lock files are small JSON documents; this bound keeps a corrupt file
/// from being slurped whole.
const LOCK_FILE_LIMIT: u64 = 64 * 1024;

/// Errors from lock-file operations.
#[derive(Debug)]
pub enum LockFileError {
    /// The lock directory does not exist (no extension has ever written).
    DirectoryNotFound,
    /// A lock file's directory could not be read.
    Io {
        /// The path that failed.
        path: PathBuf,
        /// The underlying error text.
        reason: String,
    },
}

impl fmt::Display for LockFileError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::DirectoryNotFound => write!(f, "lock directory not found"),
            Self::Io { path, reason } => write!(f, "lock directory `{}`: {reason}", path.display()),
        }
    }
}

impl std::error::Error for LockFileError {}

/// One parsed lock file.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LockFile {
    /// IDE process ID — used to detect stale lock files.
    pub pid: u32,
    /// Workspace folders open in the IDE.
    #[serde(default)]
    pub workspace_folders: Vec<String>,
    /// Human-readable IDE name (e.g. "VS Code").
    #[serde(default)]
    pub ide_name: String,
    /// Transport — always "ws" in v1.
    #[serde(default)]
    pub transport: String,
    /// Per-activation auth token (32 lowercase hex characters).
    pub auth_token: String,
}

impl LockFile {
    /// Parses one lock file document.
    ///
    /// # Errors
    ///
    /// Returns the serde error text when the JSON does not match the shape.
    pub fn parse(content: &str) -> Result<Self, String> {
        serde_json::from_str(content).map_err(|error| format!("malformed lock file: {error}"))
    }

    /// True when the token and pid have the contract shape: a 32-character
    /// lowercase hex token and a nonzero pid.
    #[must_use]
    pub fn is_valid(&self) -> bool {
        self.pid > 0
            && self.auth_token.len() == 32
            && self
                .auth_token
                .chars()
                .all(|ch| ch.is_ascii_digit() || ('a'..='f').contains(&ch))
    }
}

/// One parsed lock file plus the WebSocket port recovered from its name.
#[derive(Debug, Clone)]
pub struct DiscoveredLock {
    /// Full path of the lock file (kept for diagnostics).
    pub path: PathBuf,
    /// The WebSocket port (parsed from the `<port>.lock` stem).
    pub port: u16,
    /// Parsed lock-file content.
    pub lock: LockFile,
}

/// Returns the default lock directory: `<FR_HOME>/ide/`.
#[must_use]
pub fn default_lock_dir() -> Option<PathBuf> {
    fr_config::resolve_home(None)
        .ok()
        .map(|home| home.join(LOCK_DIR))
}

/// Scans one lock directory and returns valid, live entries.
///
/// # Errors
///
/// Returns [`LockFileError::DirectoryNotFound`] when the directory does not
/// exist (not an error state for callers) or [`LockFileError::Io`] when the
/// directory cannot be read.
pub fn scan_lock_directory(dir: &Path) -> Result<Vec<DiscoveredLock>, LockFileError> {
    let entries = std::fs::read_dir(dir).map_err(|error| {
        if error.kind() == std::io::ErrorKind::NotFound {
            LockFileError::DirectoryNotFound
        } else {
            LockFileError::Io {
                path: dir.to_path_buf(),
                reason: error.to_string(),
            }
        }
    })?;
    let mut results = Vec::new();
    for entry in entries {
        let Ok(entry) = entry else { continue };
        let path = entry.path();
        if path.extension().and_then(|ext| ext.to_str()) != Some("lock") {
            continue;
        }
        let Some(port) = lock_file_port(&path) else {
            continue;
        };
        let Ok(bytes) = fr_fs_util::read_bounded(&path, LOCK_FILE_LIMIT, "fr-ide lock file") else {
            continue;
        };
        let Ok(content) = String::from_utf8(bytes) else {
            continue;
        };
        let Ok(lock) = LockFile::parse(&content) else {
            continue;
        };
        if !lock.is_valid() || !pid_alive(lock.pid) {
            continue;
        }
        results.push(DiscoveredLock { path, port, lock });
    }
    results.sort_by_key(|entry| entry.port);
    Ok(results)
}

/// Scans the default lock directory, returning an empty list when absent.
#[must_use]
pub fn discover_lock_files() -> Vec<DiscoveredLock> {
    let Some(dir) = default_lock_dir() else {
        return Vec::new();
    };
    scan_lock_directory(&dir).unwrap_or_default()
}

/// Extracts the port from a `<port>.lock` file name.
fn lock_file_port(path: &Path) -> Option<u16> {
    path.file_stem()
        .and_then(|stem| stem.to_str())
        .and_then(|stem| stem.parse::<u16>().ok())
        .filter(|port| *port != 0)
}

/// Checks whether a process with the given PID is alive.
fn pid_alive(pid: u32) -> bool {
    #[cfg(unix)]
    {
        let Ok(signed) = libc::pid_t::try_from(pid) else {
            return false;
        };
        // SAFETY: signal 0 performs no action on the target process and only
        // checks for existence/permission.
        unsafe { libc::kill(signed, 0) == 0 }
    }
    #[cfg(not(unix))]
    {
        let _ = pid;
        true
    }
}
