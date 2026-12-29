// Rust guideline compliant 2026-10-29
//! The sandbox-enforcing local filesystem backend (dsh `fs-local` +
//! `fs-sandbox` composed, the single-arm bundle truth).
//!
//! dsh loads `fs-sandbox` INSTEAD OF `fs-local` in its bundle (a
//! double `ctx.fs` registration fails the load), so the fr port lands
//! one composed backend: the local storage mechanics with the per-call
//! policy fence on the two mutations. Reads pass through untouched:
//! every mode permits reading.
//!
//! The per-target lock chain serializes mutating ops so the
//! read→guard→write window cannot interleave; concurrent writes/edits
//! are deterministically ordered (one wins, the rest see the new
//! version and reject as stale).

use std::collections::HashMap;
use std::sync::Arc;
use std::sync::Mutex;

use serde_json::Value;
use serde_json::json;

use crate::fence;
use crate::fs_patch;
use crate::fs_patch::PatchHunk;
use crate::fs_types::FsDeleteOutcome;
use crate::fs_types::FsDirEntry;
use crate::fs_types::FsEditOutcome;
use crate::fs_types::FsEditRequest;
use crate::fs_types::FsError;
use crate::fs_types::FsErrorCode;
use crate::fs_types::FsInfo;
use crate::fs_types::FsKind;
use crate::fs_types::FsMoveOptions;
use crate::fs_types::FsMoveOutcome;
use crate::fs_types::FsPathInfo;
use crate::fs_types::FsTarget;
use crate::fs_types::FsWriteIntent;
use crate::fs_types::FsWriteOutcome;
use crate::fs_types::WriteOperation;
use crate::fsio;

/// The backend configuration (the dsh `Config` with kebab-case keys).
#[derive(Debug, Clone)]
pub struct FsDomainConfig {
    /// Base directory for relative paths (defaults to the process cwd).
    pub cwd: String,
    /// Exclusive UTF-8 byte limit on each overwrite-diff side.
    pub diff_basis_max_bytes: u64,
}

impl FsDomainConfig {
    /// The default configuration over the process cwd.
    ///
    /// # Errors
    ///
    /// The process-cwd read failure.
    pub fn new() -> Result<Self, String> {
        Ok(Self {
            cwd: std::env::current_dir()
                .map_err(|error| format!("fs-local: the process cwd is unreadable: {error}"))?
                .to_string_lossy()
                .into_owned(),
            diff_basis_max_bytes: fsio::DEFAULT_DIFF_BASIS_MAX_BYTES,
        })
    }
}

/// The standing-policy resolution seam (the dsh
/// `ctx.sandboxPolicy.resolve()` consumption; the wire implementation
/// rides the plugin's vtable, tests inject fakes).
pub trait StandingPolicy: Send + Sync {
    /// Resolves the deployment's standing policy for one session.
    ///
    /// # Errors
    ///
    /// The resolution refusal.
    fn resolve(&self, session: Option<&str>) -> Result<Value, String>;
}

/// The remote filesystem backend seam consumed when the builtin row selects
/// the SSH backend (the `'fs-ssh'` provider face, PRD 19.2 entry 141).
pub trait RemoteFs: Send + Sync {
    /// Resolves one path in the remote world.
    ///
    /// # Errors
    ///
    /// The mapped remote filesystem refusal.
    fn resolve(&self, path: &str, cwd: Option<&str>) -> Result<FsTarget, FsError>;
    /// Follows a target's metadata.
    ///
    /// # Errors
    ///
    /// The mapped remote filesystem refusal.
    fn stat(&self, target: &FsTarget) -> Result<Option<FsInfo>, FsError>;
    /// Probes path metadata without following a final symlink.
    ///
    /// # Errors
    ///
    /// The mapped remote filesystem refusal.
    fn lstat(&self, path: &str, cwd: Option<&str>) -> Result<Option<FsPathInfo>, FsError>;
    /// Reads whole decoded UTF-8 text.
    ///
    /// # Errors
    ///
    /// The mapped remote filesystem refusal.
    fn read_text(&self, target: &FsTarget) -> Result<String, FsError>;
    /// Opens one remote pull text stream.
    ///
    /// # Errors
    ///
    /// The mapped remote filesystem refusal.
    fn stream_open(&self, target: &FsTarget) -> Result<String, FsError>;
    /// Pulls one remote text chunk (`done`, `value`).
    ///
    /// # Errors
    ///
    /// The mapped remote filesystem refusal.
    fn stream_next(&self, id: &str) -> Result<(bool, String), FsError>;
    /// Closes one remote text stream (best effort).
    fn stream_close(&self, id: &str);
    /// Reads raw bytes under an inclusive cap.
    ///
    /// # Errors
    ///
    /// The mapped remote filesystem refusal.
    fn read_bytes(&self, target: &FsTarget, max_bytes: u64) -> Result<Vec<u8>, FsError>;
    /// Reads one raw byte window.
    ///
    /// # Errors
    ///
    /// The mapped remote filesystem refusal.
    fn read_byte_range(
        &self,
        target: &FsTarget,
        offset: u64,
        length: u64,
    ) -> Result<Vec<u8>, FsError>;
    /// Lists direct children.
    ///
    /// # Errors
    ///
    /// The mapped remote filesystem refusal.
    fn list_dir(&self, target: &FsTarget) -> Result<Vec<FsDirEntry>, FsError>;
    /// Creates one non-recursive directory behind the policy fence.
    ///
    /// # Errors
    ///
    /// The mapped remote filesystem refusal.
    fn mkdir(
        &self,
        path: &str,
        cwd: Option<&str>,
        policy: Option<&Value>,
    ) -> Result<String, FsError>;
    /// Executes one guarded atomic write on the remote host.
    ///
    /// # Errors
    ///
    /// The mapped remote filesystem refusal.
    fn write_text(
        &self,
        target: &FsTarget,
        content: &str,
        expected: Option<&FsWriteIntent>,
        policy: Option<&Value>,
    ) -> Result<FsWriteOutcome, FsError>;
    /// Executes one guarded atomic literal edit on the remote host.
    ///
    /// # Errors
    ///
    /// The mapped remote filesystem refusal.
    fn edit_text(
        &self,
        target: &FsTarget,
        edit: &FsEditRequest,
        expected: Option<&str>,
        policy: Option<&Value>,
    ) -> Result<FsEditOutcome, FsError>;
    /// Executes one guarded atomic hunk patch on the remote host.
    ///
    /// # Errors
    ///
    /// The mapped remote filesystem refusal.
    fn patch_text(
        &self,
        target: &FsTarget,
        hunks: &[PatchHunk],
        expected: Option<&str>,
        policy: Option<&Value>,
    ) -> Result<FsEditOutcome, FsError>;
    /// Executes one guarded removal on the remote host.
    ///
    /// # Errors
    ///
    /// The mapped remote filesystem refusal.
    fn delete_file(
        &self,
        target: &FsTarget,
        expected: Option<&str>,
        policy: Option<&Value>,
    ) -> Result<FsDeleteOutcome, FsError>;
    /// Executes one guarded move on the remote host.
    ///
    /// # Errors
    ///
    /// The mapped remote filesystem refusal.
    fn move_file(
        &self,
        source: &FsTarget,
        destination: &FsTarget,
        options: &FsMoveOptions,
        policy: Option<&Value>,
    ) -> Result<FsMoveOutcome, FsError>;
}

/// One remote text iterator over the pull protocol.
struct RemoteTextStream {
    remote: Arc<dyn RemoteFs>,
    id: String,
    signal: Box<dyn Fn() -> bool + Send>,
    ended: bool,
}

impl Iterator for RemoteTextStream {
    type Item = Result<String, FsError>;

    fn next(&mut self) -> Option<Self::Item> {
        loop {
            if self.ended {
                return None;
            }
            if (self.signal)() {
                self.ended = true;
                self.remote.stream_close(&self.id);
                return Some(Err(FsError::new(FsErrorCode::Aborted, "read aborted")));
            }
            match self.remote.stream_next(&self.id) {
                Ok((done, value)) => {
                    if value.is_empty() {
                        if done {
                            self.ended = true;
                            return None;
                        }
                        continue;
                    }
                    if done {
                        self.ended = true;
                    }
                    return Some(Ok(value));
                }
                Err(error) => {
                    self.ended = true;
                    self.remote.stream_close(&self.id);
                    return Some(Err(error));
                }
            }
        }
    }
}

impl Drop for RemoteTextStream {
    fn drop(&mut self) {
        if !self.ended {
            self.remote.stream_close(&self.id);
        }
    }
}

/// The local filesystem domain (the dsh `LocalFileSystem` + fence
/// composition).
pub struct FsDomain {
    config: FsDomainConfig,
    locks: Mutex<HashMap<String, Arc<Mutex<()>>>>,
    policy: Box<dyn StandingPolicy>,
    default_mode: Option<String>,
    remote: Option<Arc<dyn RemoteFs>>,
}

impl std::fmt::Debug for FsDomain {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("FsDomain")
            .field("config", &self.config)
            .field("default_mode", &self.default_mode)
            .finish_non_exhaustive()
    }
}

impl FsDomain {
    /// Assembles the backend over its config and the standing-policy
    /// seam.
    #[must_use]
    pub fn new(
        config: FsDomainConfig,
        policy: Box<dyn StandingPolicy>,
        default_mode: Option<String>,
    ) -> Self {
        Self {
            config,
            locks: Mutex::new(HashMap::new()),
            policy,
            default_mode,
            remote: None,
        }
    }

    /// Attaches one remote backend, switching every filesystem operation to
    /// the SSH helper while keeping the local standing-policy seam (the
    /// fr-tools-builtin row's `fs-backend: ssh` selector).
    #[must_use]
    pub fn with_remote(mut self, remote: Arc<dyn RemoteFs>) -> Self {
        self.remote = Some(remote);
        self
    }

    /// Whether this domain delegates to a remote backend.
    #[must_use]
    pub const fn is_remote(&self) -> bool {
        self.remote.is_some()
    }

    /// The deployment default mode — the capability fact the tool layer
    /// reads to advertise escalation (the dsh `sandboxMode` getter).
    #[must_use]
    pub fn sandbox_mode(&self) -> Option<&str> {
        self.default_mode.as_deref()
    }

    /// Run `op` with exclusive access to `target_key` (FIFO per key;
    /// entries persist for the process lifetime per the dylib
    /// teardown-only judgment).
    fn with_lock<T>(&self, target_key: &str, op: impl FnOnce() -> T) -> T {
        self.with_locks(&[target_key], op)
    }

    /// Run `op` holding the distinct keys in lexical order (the dsh
    /// `withLocks`; release inner locks before outer locks).
    fn with_locks<T>(&self, keys: &[&str], op: impl FnOnce() -> T) -> T {
        let mut ordered: Vec<String> = keys.iter().map(|key| (*key).to_owned()).collect();
        ordered.sort();
        ordered.dedup();
        let mut locks = Vec::with_capacity(ordered.len());
        for key in ordered {
            let mut table = self
                .locks
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            locks.push(Arc::clone(table.entry(key).or_default()));
        }
        let _guards: Vec<_> = locks
            .iter()
            .map(|lock| {
                lock.lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner)
            })
            .collect();
        op()
    }

    /// Resolve a model/plugin-supplied path into a stable target
    /// (the dsh `resolve`; relative paths resolve against `opts.cwd`).
    ///
    /// # Errors
    ///
    /// The `resolveLocalTarget` refusal family.
    pub fn resolve(&self, path: &str, cwd: Option<&str>) -> Result<FsTarget, FsError> {
        if let Some(remote) = &self.remote {
            return remote.resolve(path, cwd);
        }
        let local = fsio::resolve_local_target(cwd.unwrap_or(&self.config.cwd), path)?;
        Ok(FsTarget {
            target_key: local.target_key,
            display_path: local.display_path,
        })
    }

    /// The canonical absolute path a subprocess in this execution world
    /// can open (the dsh `processPath` — the opaque key spelled out).
    #[must_use]
    pub fn process_path(target: &FsTarget) -> String {
        target.target_key.clone()
    }

    /// Map an absolute harness-host path into this execution world (the
    /// dsh `processPathFromHostPath`; the local backend resolves
    /// absolute spellings, else `None`).
    #[must_use]
    pub fn process_path_from_host_path(host_path: &str) -> Option<String> {
        std::path::Path::new(host_path)
            .is_absolute()
            .then(|| fsio::lexical_resolve("/", host_path))
    }

    /// The backend-aware host-path mapping: remote worlds never map host
    /// paths (dsh fs-ssh `processPathFromHostPath()` stays unavailable).
    #[must_use]
    pub fn process_path_from_host_path_backend(&self, host_path: &str) -> Option<String> {
        if self.remote.is_some() {
            None
        } else {
            Self::process_path_from_host_path(host_path)
        }
    }

    /// The canonical `file:` URI for a target (the dsh `fileUrl`; the
    /// percent-encoding set matches `pathToFileURL`).
    #[must_use]
    pub fn file_url(target: &FsTarget) -> String {
        let path = Self::process_path(target);
        let mut out = String::from("file://");
        for byte in path.as_bytes() {
            match byte {
                b'A'..=b'Z'
                | b'a'..=b'z'
                | b'0'..=b'9'
                | b'-'
                | b'_'
                | b'.'
                | b'~'
                | b'/'
                | b'!'
                | b'$'
                | b'&'
                | b'\''
                | b'('
                | b')'
                | b'*'
                | b'+'
                | b','
                | b';'
                | b'='
                | b':'
                | b'@' => out.push(char::from(*byte)),
                other => {
                    use std::fmt::Write as _;
                    let _ = write!(out, "%{other:02X}");
                }
            }
        }
        out
    }

    /// The containment prefix for one canonical directory (the slash
    /// suffix form).
    #[must_use]
    fn prefix_of(dir: &str) -> String {
        if dir.ends_with('/') {
            return dir.to_owned();
        }
        let mut prefix = String::with_capacity(dir.len() + 1);
        prefix.push_str(dir);
        prefix.push('/');
        prefix
    }

    /// Test canonical containment without exposing target keys (the
    /// dsh `contains`).
    #[must_use]
    pub fn contains(parent: &FsTarget, child: &FsTarget) -> bool {
        let parent = Self::process_path(parent);
        let child = Self::process_path(child);
        child == parent || child.starts_with(&Self::prefix_of(&parent))
    }

    /// Return target metadata, or `None` when the target does not exist
    /// (the dsh `stat`).
    ///
    /// # Errors
    ///
    /// A non-missing metadata fault.
    pub fn stat(&self, target: &FsTarget) -> Result<Option<FsInfo>, FsError> {
        if let Some(remote) = &self.remote {
            return remote.stat(target);
        }
        let info = fsio::probe(&target.target_key)?;
        Ok(info.map(|info| FsInfo {
            version: info.version,
            kind: info.kind,
            size: Some(info.size),
        }))
    }

    /// Return path metadata without following the final path component
    /// when it is a symbolic link (the dsh `lstat`).
    ///
    /// # Errors
    ///
    /// An empty path or a non-missing metadata fault.
    pub fn lstat(&self, path: &str, cwd: Option<&str>) -> Result<Option<FsPathInfo>, FsError> {
        if let Some(remote) = &self.remote {
            return remote.lstat(path, cwd);
        }
        if path.trim().is_empty() {
            return Err(FsError::new(
                FsErrorCode::NotFound,
                "file_path must be a non-empty string",
            ));
        }
        let spelling = fsio::local_display_path(cwd.unwrap_or(&self.config.cwd), path);
        let info = fsio::probe_no_follow(&spelling)?;
        Ok(info.map(|info| FsPathInfo {
            version: info.version,
            kind: info.kind,
            size: Some(info.size),
        }))
    }

    /// Read the whole regular text file as a single decoded string (the
    /// dsh `readText`).
    ///
    /// # Errors
    ///
    /// The read-family refusals.
    pub fn read_text(&self, target: &FsTarget) -> Result<String, FsError> {
        if let Some(remote) = &self.remote {
            return remote.read_text(target);
        }
        let local = fsio::LocalTarget {
            display_path: target.display_path.clone(),
            target_key: target.target_key.clone(),
        };
        fsio::read_whole_text(&local, &|| false)
    }

    /// Stream the whole regular text file as decoded text chunks (the
    /// dsh `streamText`; the caller drives the pull iterator).
    ///
    /// # Errors
    ///
    /// The open-preflight refusal.
    pub fn stream_text(
        &self,
        target: &FsTarget,
        signal: Box<dyn Fn() -> bool + Send>,
    ) -> Result<Box<dyn Iterator<Item = Result<String, FsError>> + Send>, FsError> {
        if let Some(remote) = &self.remote {
            let id = remote.stream_open(target)?;
            return Ok(Box::new(RemoteTextStream {
                remote: Arc::clone(remote),
                id,
                signal,
                ended: false,
            }));
        }
        let local = fsio::LocalTarget {
            display_path: target.display_path.clone(),
            target_key: target.target_key.clone(),
        };
        let stream = fsio::StreamWholeText::open(&local, signal)?;
        Ok(Box::new(stream))
    }

    /// Read the whole regular file as raw bytes with an inclusive byte
    /// cap (the dsh `readBytes`).
    ///
    /// # Errors
    ///
    /// The cap or preflight refusals.
    pub fn read_bytes(&self, target: &FsTarget, max_bytes: u64) -> Result<Vec<u8>, FsError> {
        if let Some(remote) = &self.remote {
            return remote.read_bytes(target, max_bytes);
        }
        let local = fsio::LocalTarget {
            display_path: target.display_path.clone(),
            target_key: target.target_key.clone(),
        };
        fsio::read_whole_bytes(&local, &|| false, max_bytes)
    }

    /// Read one byte window of the regular file (the dsh
    /// `readByteRange`).
    ///
    /// # Errors
    ///
    /// The preflight refusal.
    pub fn read_byte_range(
        &self,
        target: &FsTarget,
        offset: u64,
        length: u64,
    ) -> Result<Vec<u8>, FsError> {
        if let Some(remote) = &self.remote {
            return remote.read_byte_range(target, offset, length);
        }
        let local = fsio::LocalTarget {
            display_path: target.display_path.clone(),
            target_key: target.target_key.clone(),
        };
        fsio::read_byte_window(&local, offset, length, &|| false)
    }

    /// List direct children of a directory in stable name order (the
    /// dsh `listDir`).
    ///
    /// # Errors
    ///
    /// The listing refusal family.
    pub fn list_dir(&self, target: &FsTarget) -> Result<Vec<FsDirEntry>, FsError> {
        if let Some(remote) = &self.remote {
            return remote.list_dir(target);
        }
        let local = fsio::LocalTarget {
            display_path: target.display_path.clone(),
            target_key: target.target_key.clone(),
        };
        let entries = fsio::list_directory(&local, &|| false)?;
        Ok(entries
            .into_iter()
            .map(|entry| FsDirEntry {
                name: entry.name,
                kind: entry.kind,
                target: FsTarget {
                    target_key: entry.target.target_key,
                    display_path: entry.target.display_path,
                },
                version: entry.version,
                size: entry.size,
            })
            .collect())
    }

    /// Creates one directory (the dsh browse backend's `mkdir(target)`
    /// primitive): non-recursive, an existing entry refuses with the
    /// dsh `directory-exists` classification input, a missing parent
    /// fails the create.
    ///
    /// # Errors
    ///
    /// The typed fs refusal (the fence's sandbox denial, the existing
    /// entry, or the create failure).
    pub fn mkdir(&self, path: &str, cwd: Option<&str>) -> Result<String, FsError> {
        if let Some(remote) = &self.remote {
            let policy = self.effective_policy(None)?;
            return remote.mkdir(path, cwd, Some(&policy));
        }
        let target = self.resolve(path, cwd)?;
        let policy = self.effective_policy(None)?;
        let fresh = fence::checked_target(&target, Some(&policy))?;
        self.with_lock(&fresh.target_key, || {
            if fsio::probe(&fresh.target_key)?.is_some() {
                return Err(FsError::new(
                    FsErrorCode::IoError,
                    format!("{} already exists", fresh.display_path),
                ));
            }
            std::fs::create_dir(&fresh.target_key).map_err(|error| {
                FsError::new(
                    FsErrorCode::IoError,
                    format!("cannot create {}: {error}", fresh.display_path),
                )
            })?;
            Ok(fresh.target_key.clone())
        })
    }

    /// Atomically create or replace UTF-8 text behind the per-call
    /// policy fence (the dsh `SandboxedFileSystem.writeText` over the
    /// local mechanics).
    ///
    /// # Errors
    ///
    /// The fence refusal, the guarded-mutation refusals, or the write
    /// fault.
    pub fn write_text(
        &self,
        target: &FsTarget,
        content: &str,
        expected: Option<&FsWriteIntent>,
        policy: Option<&Value>,
    ) -> Result<FsWriteOutcome, FsError> {
        if let Some(remote) = &self.remote {
            let resolved = self.effective_policy(policy)?;
            return remote.write_text(target, content, expected, Some(&resolved));
        }
        let policy = self.effective_policy(policy)?;
        let fresh = fence::checked_target(target, Some(&policy))?;
        let signal = || false;
        self.with_lock(&fresh.target_key, || {
            let existing = fsio::probe(&fresh.target_key)?;
            if existing
                .as_ref()
                .is_some_and(|info| info.kind != FsKind::File)
            {
                return Err(FsError::new(
                    FsErrorCode::NotRegularFile,
                    format!(
                        "cannot write \"{}\": not a regular file",
                        fresh.display_path
                    ),
                ));
            }
            match expected {
                Some(FsWriteIntent::ReplaceIfVersion { version }) => {
                    let Some(existing) = &existing else {
                        return Err(FsError::new(
                            FsErrorCode::StaleVersion,
                            format!(
                                "cannot write \"{}\": file no longer exists",
                                fresh.display_path
                            ),
                        ));
                    };
                    if existing.version != *version {
                        return Err(FsError::new(
                            FsErrorCode::StaleVersion,
                            format!(
                                "cannot write \"{}\": file changed since it was read",
                                fresh.display_path
                            ),
                        ));
                    }
                }
                Some(FsWriteIntent::CreateIfAbsent) if existing.is_some() => {
                    return Err(FsError::new(
                        FsErrorCode::NotObserved,
                        format!(
                            "cannot overwrite existing \"{}\" without reading it first",
                            fresh.display_path
                        ),
                    ));
                }
                // No expectation means an unconditional but still
                // atomic write.
                _ => {}
            }
            // Capture an optional contextual-diff basis before the
            // write; either side at/above the limit yields `None` and
            // consumers retain their whole-file fallback.
            let diffable =
                existing.is_some() && (content.len() as u64) < self.config.diff_basis_max_bytes;
            let before = if diffable {
                fsio::read_text_for_diff(
                    &fresh.target_key,
                    self.config.diff_basis_max_bytes,
                    &signal,
                )?
            } else {
                None
            };
            let create_guard = match expected {
                Some(FsWriteIntent::CreateIfAbsent) => Some(fresh.display_path.as_str()),
                _ => None,
            };
            fsio::write_file_atomic(
                &fresh.target_key,
                content,
                existing.as_ref().map(|info| info.mode),
                &signal,
                create_guard,
            )?;
            let after = fsio::probe(&fresh.target_key)?;
            Ok(FsWriteOutcome {
                operation: if existing.is_some() {
                    WriteOperation::Update
                } else {
                    WriteOperation::Create
                },
                version: version_after_write(after.as_ref(), &fresh),
                before,
                after: fsio::normalize_line_endings(content),
            })
        })
    }

    /// Atomically edit literal text behind the per-call policy fence
    /// (the dsh `SandboxedFileSystem.editText` over the local
    /// mechanics; the version guard is checked before matching inside
    /// the per-target lock).
    ///
    /// # Errors
    ///
    /// The fence refusal, the stale/regular-file refusals, the literal
    /// match refusals, or the write fault.
    pub fn edit_text(
        &self,
        target: &FsTarget,
        edit: &FsEditRequest,
        expected: Option<&str>,
        policy: Option<&Value>,
    ) -> Result<FsEditOutcome, FsError> {
        if let Some(remote) = &self.remote {
            let resolved = self.effective_policy(policy)?;
            return remote.edit_text(target, edit, expected, Some(&resolved));
        }
        let policy = self.effective_policy(policy)?;
        let fresh = fence::checked_target(target, Some(&policy))?;
        let signal = || false;
        self.with_lock(&fresh.target_key, || {
            let existing = fsio::probe(&fresh.target_key)?;
            // Stale guard before literal matching: an edit based on an
            // old read reports stale, not a match refusal against newer
            // content. Missing targets use the same stale code on
            // guarded and unconditional edit paths.
            let Some(existing) = existing else {
                return Err(FsError::new(
                    FsErrorCode::StaleVersion,
                    format!(
                        "cannot edit \"{}\": file changed since it was read",
                        fresh.display_path
                    ),
                ));
            };
            if existing.kind != FsKind::File {
                return Err(FsError::new(
                    FsErrorCode::NotRegularFile,
                    format!("cannot edit \"{}\": not a regular file", fresh.display_path),
                ));
            }
            if expected.is_some_and(|version| existing.version != version) {
                return Err(FsError::new(
                    FsErrorCode::StaleVersion,
                    format!(
                        "cannot edit \"{}\": file changed since it was read",
                        fresh.display_path
                    ),
                ));
            }
            let (original, endings) =
                fsio::read_for_edit(&fresh.target_key, &fresh.display_path, &signal)?;
            let (edited, _replacements) = fsio::apply_literal_edit(
                &original,
                &edit.old_string,
                &edit.new_string,
                edit.replace_all,
                &fresh.display_path,
            )?;
            let content = fsio::restore_line_endings(&edited, endings);
            fsio::write_file_atomic(
                &fresh.target_key,
                &content,
                Some(existing.mode),
                &signal,
                None,
            )?;
            let after = fsio::probe(&fresh.target_key)?;
            Ok(FsEditOutcome {
                version: version_after_write(after.as_ref(), &fresh),
                before: original,
                after: edited,
            })
        })
    }

    /// Atomically apply parsed hunks to the LF-normalized text behind
    /// the per-call policy fence (the dsh `SandboxedFileSystem.patchText`
    /// over the local mechanics).
    ///
    /// # Errors
    ///
    /// The fence refusal, the stale/regular-file/binary refusals, the
    /// unmatched-hunk refusal, or the write fault.
    pub fn patch_text(
        &self,
        target: &FsTarget,
        hunks: &[PatchHunk],
        expected: Option<&str>,
        policy: Option<&Value>,
    ) -> Result<FsEditOutcome, FsError> {
        if let Some(remote) = &self.remote {
            let resolved = self.effective_policy(policy)?;
            return remote.patch_text(target, hunks, expected, Some(&resolved));
        }
        let policy = self.effective_policy(policy)?;
        let fresh = fence::checked_target(target, Some(&policy))?;
        let signal = || false;
        self.with_lock(&fresh.target_key, || {
            let existing = fsio::probe(&fresh.target_key)?;
            let Some(existing) = existing else {
                return Err(FsError::new(
                    FsErrorCode::StaleVersion,
                    format!(
                        "cannot patch \"{}\": file changed since it was read",
                        fresh.display_path
                    ),
                ));
            };
            if existing.kind != FsKind::File {
                return Err(FsError::new(
                    FsErrorCode::NotRegularFile,
                    format!(
                        "cannot patch \"{}\": not a regular file",
                        fresh.display_path
                    ),
                ));
            }
            if expected.is_some_and(|version| existing.version != version) {
                return Err(FsError::new(
                    FsErrorCode::StaleVersion,
                    format!(
                        "cannot patch \"{}\": file changed since it was read",
                        fresh.display_path
                    ),
                ));
            }
            let (original, endings) =
                fsio::read_for_edit(&fresh.target_key, &fresh.display_path, &signal)?;
            let edited = fs_patch::apply_hunks(&original, hunks).map_err(|failure| {
                FsError::new(
                    FsErrorCode::PatchMismatch,
                    failure.provider_message(&fresh.display_path),
                )
            })?;
            let content = fsio::restore_line_endings(&edited, endings);
            fsio::write_file_atomic(
                &fresh.target_key,
                &content,
                Some(existing.mode),
                &signal,
                None,
            )?;
            let after = fsio::probe(&fresh.target_key)?;
            Ok(FsEditOutcome {
                version: version_after_write(after.as_ref(), &fresh),
                before: original,
                after: edited,
            })
        })
    }

    /// Remove a regular file behind the per-call policy fence (the dsh
    /// `SandboxedFileSystem.deleteFile`).
    ///
    /// # Errors
    ///
    /// The fence refusal, the stale/regular-file refusals, or the removal
    /// fault.
    pub fn delete_file(
        &self,
        target: &FsTarget,
        expected: Option<&str>,
        policy: Option<&Value>,
    ) -> Result<FsDeleteOutcome, FsError> {
        if let Some(remote) = &self.remote {
            let resolved = self.effective_policy(policy)?;
            return remote.delete_file(target, expected, Some(&resolved));
        }
        let policy = self.effective_policy(policy)?;
        let fresh = fence::checked_target(target, Some(&policy))?;
        let signal = || false;
        self.with_lock(&fresh.target_key, || {
            let existing = fsio::probe(&fresh.target_key)?;
            let Some(existing) = existing else {
                return Err(stale_file_error("delete", &fresh.display_path));
            };
            if existing.kind != FsKind::File {
                return Err(FsError::new(
                    FsErrorCode::NotRegularFile,
                    format!(
                        "cannot delete \"{}\": not a regular file",
                        fresh.display_path
                    ),
                ));
            }
            if expected.is_some_and(|version| existing.version != version) {
                return Err(stale_file_error("delete", &fresh.display_path));
            }
            let before = fsio::read_text_for_diff(
                &fresh.target_key,
                self.config.diff_basis_max_bytes,
                &signal,
            )?;
            std::fs::remove_file(&fresh.target_key)
                .map_err(|error| remove_failure(&fresh.display_path, &error))?;
            Ok(FsDeleteOutcome { before })
        })
    }

    /// Publish the source text, optionally patched, at the destination,
    /// then remove the source (the dsh
    /// `SandboxedFileSystem.moveFile`; both targets stay locked in
    /// canonical order).
    ///
    /// # Errors
    ///
    /// The fence refusal, the same-target refusal, the source or
    /// destination guards, the hunk mismatch, or the publication fault.
    pub fn move_file(
        &self,
        source: &FsTarget,
        destination: &FsTarget,
        options: &FsMoveOptions,
        policy: Option<&Value>,
    ) -> Result<FsMoveOutcome, FsError> {
        if let Some(remote) = &self.remote {
            let resolved = self.effective_policy(policy)?;
            return remote.move_file(source, destination, options, Some(&resolved));
        }
        let policy = self.effective_policy(policy)?;
        let fresh_source = fence::checked_target(source, Some(&policy))?;
        let fresh_destination = fence::checked_target(destination, Some(&policy))?;
        if fresh_source.target_key == fresh_destination.target_key {
            return Err(FsError::new(
                FsErrorCode::SameTarget,
                format!("cannot move \"{}\" to itself", fresh_source.display_path),
            ));
        }
        let signal = || false;
        self.with_locks(
            &[&fresh_source.target_key, &fresh_destination.target_key],
            || {
                let existing =
                    Self::move_source_guard(&fresh_source, options.expected_source.as_deref())?;
                let destination_existing = Self::move_destination_guard(
                    &fresh_destination,
                    options.expected_destination.as_ref(),
                )?;
                let (original, endings) = fsio::read_for_edit(
                    &fresh_source.target_key,
                    &fresh_source.display_path,
                    &signal,
                )?;
                let after = match &options.hunks {
                    Some(hunks) => fs_patch::apply_hunks(&original, hunks).map_err(|failure| {
                        FsError::new(
                            FsErrorCode::PatchMismatch,
                            failure.provider_message(&fresh_source.display_path),
                        )
                    })?,
                    None => original.clone(),
                };
                let stored = fsio::restore_line_endings(&after, endings);
                let destination_before = if destination_existing.is_some()
                    && (stored.len() as u64) < self.config.diff_basis_max_bytes
                {
                    fsio::read_text_for_diff(
                        &fresh_destination.target_key,
                        self.config.diff_basis_max_bytes,
                        &signal,
                    )?
                } else {
                    None
                };
                let create_guard = match &options.expected_destination {
                    Some(FsWriteIntent::CreateIfAbsent) => {
                        Some(fresh_destination.display_path.as_str())
                    }
                    _ => None,
                };
                fsio::write_file_atomic(
                    &fresh_destination.target_key,
                    &stored,
                    Some(existing.mode),
                    &signal,
                    create_guard,
                )?;
                let destination_after = fsio::probe(&fresh_destination.target_key)?;
                let destination = FsWriteOutcome {
                    operation: if destination_existing.is_some() {
                        WriteOperation::Update
                    } else {
                        WriteOperation::Create
                    },
                    version: version_after_write(destination_after.as_ref(), &fresh_destination),
                    before: destination_before,
                    after,
                };
                let source_before = ((original.len() as u64) < self.config.diff_basis_max_bytes)
                    .then_some(original);
                match std::fs::remove_file(&fresh_source.target_key) {
                    Ok(()) => Ok(FsMoveOutcome {
                        source_before,
                        destination,
                        source_deleted: true,
                        source_failure: None,
                    }),
                    Err(error) => Ok(FsMoveOutcome {
                        source_before,
                        destination,
                        source_deleted: false,
                        source_failure: Some(remove_failure(&fresh_source.display_path, &error)),
                    }),
                }
            },
        )
    }

    /// The move source guard (the dsh `move` arm's `requireFile`).
    fn move_source_guard(
        fresh: &FsTarget,
        expected: Option<&str>,
    ) -> Result<fsio::PathInfo, FsError> {
        let Some(existing) = fsio::probe(&fresh.target_key)? else {
            return Err(stale_file_error("move", &fresh.display_path));
        };
        if existing.kind != FsKind::File {
            return Err(FsError::new(
                FsErrorCode::NotRegularFile,
                format!("cannot move \"{}\": not a regular file", fresh.display_path),
            ));
        }
        if expected.is_some_and(|version| existing.version != version) {
            return Err(stale_file_error("move", &fresh.display_path));
        }
        Ok(existing)
    }

    /// The move destination guard (the dsh `writeTarget`).
    fn move_destination_guard(
        fresh: &FsTarget,
        expected: Option<&FsWriteIntent>,
    ) -> Result<Option<fsio::PathInfo>, FsError> {
        let existing = fsio::probe(&fresh.target_key)?;
        if existing
            .as_ref()
            .is_some_and(|info| info.kind != FsKind::File)
        {
            return Err(FsError::new(
                FsErrorCode::NotRegularFile,
                format!(
                    "cannot write \"{}\": not a regular file",
                    fresh.display_path
                ),
            ));
        }
        match expected {
            Some(FsWriteIntent::ReplaceIfVersion { version }) => {
                let Some(info) = &existing else {
                    return Err(FsError::new(
                        FsErrorCode::StaleVersion,
                        format!(
                            "cannot write \"{}\": file no longer exists",
                            fresh.display_path
                        ),
                    ));
                };
                if info.version != *version {
                    return Err(stale_file_error("write", &fresh.display_path));
                }
            }
            Some(FsWriteIntent::CreateIfAbsent) if existing.is_some() => {
                return Err(FsError::new(
                    FsErrorCode::NotObserved,
                    format!(
                        "cannot overwrite existing \"{}\" without reading it first",
                        fresh.display_path
                    ),
                ));
            }
            _ => {}
        }
        Ok(existing)
    }

    /// The effective policy: the per-call stamp, else the standing
    /// resolution (the dsh `sandboxPolicy ?? this.ctx.sandboxPolicy.resolve()`).
    fn effective_policy(&self, policy: Option<&Value>) -> Result<Value, FsError> {
        policy.map_or_else(
            || {
                self.policy.resolve(None).map_err(|error| {
                    FsError::new(
                        FsErrorCode::IoError,
                        format!("the standing sandbox policy failed to resolve: {error}"),
                    )
                })
            },
            |policy| Ok(policy.clone()),
        )
    }
}

/// The stale-guard refusal for a missing or mismatched target (the dsh
/// `changed` helper).
fn stale_file_error(verb: &str, display_path: &str) -> FsError {
    FsError::new(
        FsErrorCode::StaleVersion,
        format!("cannot {verb} \"{display_path}\": file changed since it was read"),
    )
}

/// The removal failure (the dsh `remove` helper: permission vs I/O).
fn remove_failure(display_path: &str, error: &std::io::Error) -> FsError {
    let code = if error.kind() == std::io::ErrorKind::PermissionDenied {
        FsErrorCode::PermissionDenied
    } else {
        FsErrorCode::IoError
    };
    FsError::new(code, format!("cannot delete \"{display_path}\": {error}"))
}

/// The version token after a write (the dsh `versionAfterWrite`; a
/// concurrent unlink between rename and stat falls back to the
/// sentinel spelling).
fn version_after_write(after: Option<&fsio::PathInfo>, target: &FsTarget) -> String {
    after.map_or_else(
        || format!("missing:{}", target.target_key),
        |info| info.version.clone(),
    )
}

/// The `'fs'` wire face served over the domain (the Q16b-3B full-table
/// seam; method selectors are the fr-wire `services::fs` constants).
impl FsDomain {
    /// Serves one `'fs'` method invocation; `plugin_name` is echoed by the
    /// describe reply so the shared domain stays owner-agnostic.
    ///
    /// # Errors
    ///
    /// The payload decode refusal, an unknown method, or the domain
    /// operation's own failure (the typed body-error shape).
    pub fn serve(&self, plugin_name: &str, method: u32, payload: &[u8]) -> Result<Vec<u8>, String> {
        let request: Value = if payload.is_empty() {
            json!({})
        } else {
            serde_json::from_slice(payload)
                .map_err(|error| format!("fs payload must be JSON: {error}"))?
        };
        // The body protocol: a domain failure rides back as a
        // successful wire reply carrying the `{error}` body (the
        // 16a `{value}|{error}` judgment); only a decode refusal or an
        // unknown method fails the wire call itself.
        if !(fr_wire::services::fs::METHOD_DESCRIBE..=fr_wire::services::fs::METHOD_MKDIR)
            .contains(&method)
        {
            return Err(format!("unknown fs method {method}"));
        }
        let reply = match self.serve_op(plugin_name, method, &request) {
            Ok(value) => value,
            Err(error) => json!({ "error": fs_body_error_value(&error) }),
        };
        serde_json::to_vec(&reply).map_err(|error| format!("fs reply encode failed: {error}"))
    }

    /// Serves one `'fs'` operation to its reply value.
    #[expect(
        clippy::too_many_lines,
        reason = "the dispatch table mirrors the fs face one arm per method"
    )]
    fn serve_op(&self, plugin_name: &str, method: u32, request: &Value) -> Result<Value, FsError> {
        use fr_wire::services::fs as face;
        Ok(match method {
            face::METHOD_DESCRIBE => json!({
                "plugin": plugin_name,
                "service": face::SERVICE_NAME,
                "methods": describe_methods(),
            }),
            face::METHOD_RESOLVE => {
                let path = require_str(request, "path")?;
                let cwd = request.get("cwd").and_then(Value::as_str);
                let target = self.resolve(path, cwd)?;
                json!({ "target": target })
            }
            face::METHOD_PROCESS_PATH => {
                let target: FsTarget = parse_target(request)?;
                json!({ "path": Self::process_path(&target) })
            }
            face::METHOD_PROCESS_PATH_FROM_HOST_PATH => {
                // The wire contract names the key in camelCase (the dsh
                // `processPathFromHostPath` payload; every consumer sends
                // `hostPath`), so the snake_case spelling would silently
                // refuse every call and degrade every host-path chain to
                // its no-path arm.
                let path = require_str(request, "hostPath")?;
                json!({ "path": self.process_path_from_host_path_backend(path) })
            }
            face::METHOD_FILE_URL => {
                let target: FsTarget = parse_target(request)?;
                json!({ "url": Self::file_url(&target) })
            }
            face::METHOD_CONTAINS => {
                let parent: FsTarget = serde_json::from_value(
                    request
                        .get("parent")
                        .cloned()
                        .ok_or_else(|| "parent target missing".to_owned())?,
                )
                .map_err(|error| format!("parent target decode failed: {error}"))?;
                let child: FsTarget = serde_json::from_value(
                    request
                        .get("child")
                        .cloned()
                        .ok_or_else(|| "child target missing".to_owned())?,
                )
                .map_err(|error| format!("child target decode failed: {error}"))?;
                json!({ "contained": Self::contains(&parent, &child) })
            }
            face::METHOD_STAT => {
                let target: FsTarget = parse_target(request)?;
                let info = self.stat(&target)?;
                json!({ "info": info })
            }
            face::METHOD_LSTAT => {
                let info = self.lstat(
                    require_str(request, "path")?,
                    request.get("cwd").and_then(Value::as_str),
                )?;
                json!({ "info": info })
            }
            face::METHOD_READ_TEXT => {
                let target: FsTarget = parse_target(request)?;
                json!({ "text": self.read_text(&target)? })
            }
            face::METHOD_STREAM_TEXT => {
                let target: FsTarget = parse_target(request)?;
                let stream = self.stream_text(&target, Box::new(|| false))?;
                let mut chunks: Vec<String> = Vec::new();
                for chunk in stream {
                    chunks.push(chunk?);
                }
                json!({ "chunks": chunks })
            }
            face::METHOD_READ_BYTES => {
                let target: FsTarget = parse_target(request)?;
                let max_bytes = request
                    .get("max_bytes")
                    .and_then(Value::as_u64)
                    .ok_or_else(|| "max_bytes must be a non-negative integer".to_owned())?;
                let bytes = self.read_bytes(&target, max_bytes)?;
                json!({ "bytes": encode_base64(&bytes) })
            }
            face::METHOD_READ_BYTE_RANGE => {
                let target: FsTarget = parse_target(request)?;
                let offset = request
                    .get("offset")
                    .and_then(Value::as_u64)
                    .ok_or_else(|| "offset must be a non-negative integer".to_owned())?;
                let length = request
                    .get("length")
                    .and_then(Value::as_u64)
                    .ok_or_else(|| "length must be a non-negative integer".to_owned())?;
                let bytes = self.read_byte_range(&target, offset, length)?;
                json!({ "bytes": encode_base64(&bytes) })
            }
            face::METHOD_LIST_DIR => {
                let target: FsTarget = parse_target(request)?;
                json!({ "entries": self.list_dir(&target)? })
            }
            face::METHOD_WRITE_TEXT
            | face::METHOD_EDIT_TEXT
            | face::METHOD_WATCH
            | face::METHOD_MKDIR => {
                return self.serve_write_op(method, request);
            }
            // The band pre-check in `serve` rejects everything else.
            _ => unreachable!("the band pre-check rejected the unknown method"),
        })
    }

    /// Serves one write-family `'fs'` operation.
    fn serve_write_op(&self, method: u32, request: &Value) -> Result<Value, FsError> {
        use fr_wire::services::fs as face;
        let reply = match method {
            face::METHOD_WRITE_TEXT => {
                let target: FsTarget = parse_target(request)?;
                let content = require_str(request, "content")?;
                let expected: Option<FsWriteIntent> = request
                    .get("expected")
                    .filter(|value| !value.is_null())
                    .map(|value| {
                        serde_json::from_value(value.clone())
                            .map_err(|error| format!("write intent decode failed: {error}"))
                    })
                    .transpose()?;
                let outcome =
                    self.write_text(&target, content, expected.as_ref(), request.get("policy"))?;
                json!({ "outcome": outcome })
            }
            face::METHOD_EDIT_TEXT => {
                let target: FsTarget = parse_target(request)?;
                let edit: FsEditRequest = serde_json::from_value(
                    request
                        .get("edit")
                        .cloned()
                        .ok_or_else(|| "edit request missing".to_owned())?,
                )
                .map_err(|error| format!("edit request decode failed: {error}"))?;
                let expected = request
                    .get("expected")
                    .filter(|value| !value.is_null())
                    .and_then(Value::as_str)
                    .map(str::to_owned);
                let outcome =
                    self.edit_text(&target, &edit, expected.as_deref(), request.get("policy"))?;
                json!({ "outcome": outcome })
            }
            face::METHOD_WATCH => {
                return Err(FsError::new(
                    FsErrorCode::IoError,
                    "Filesystem watching is not supported by this provider.",
                ));
            }
            face::METHOD_MKDIR => {
                let path = require_str(request, "path")?;
                let created = self.mkdir(path, request.get("cwd").and_then(Value::as_str))?;
                json!({ "created": true, "target": created })
            }
            // The band pre-check above makes this arm unreachable; it
            // stays for match exhaustion.
            _ => unreachable!("the band pre-check rejected the unknown method"),
        };
        Ok(reply)
    }
}

/// The typed failure mapped onto the fr body-error wire shape.
fn fs_body_error_value(error: &FsError) -> Value {
    json!({
        "code": error.code,
        "message": error.message,
        "name": "FsError",
    })
}

impl From<String> for FsError {
    fn from(message: String) -> Self {
        // The serve-face payload-shape refusals ride the typed channel
        // and surface as the generic I/O arm.
        Self::new(FsErrorCode::IoError, message)
    }
}

/// Reads one required string field off the request.
fn require_str<'a>(request: &'a Value, field: &str) -> Result<&'a str, String> {
    request
        .get(field)
        .and_then(Value::as_str)
        .ok_or_else(|| format!("{field} must be a string"))
}

/// Parses one target off the request.
fn parse_target(request: &Value) -> Result<FsTarget, String> {
    serde_json::from_value(
        request
            .get("target")
            .cloned()
            .ok_or_else(|| "target missing".to_owned())?,
    )
    .map_err(|error| format!("target decode failed: {error}"))
}

/// The face metadata echo (the describe method table).
fn describe_methods() -> Value {
    use fr_wire::services::fs as face;
    json!({
        "describe": face::METHOD_DESCRIBE,
        "resolve": face::METHOD_RESOLVE,
        "process_path": face::METHOD_PROCESS_PATH,
        "process_path_from_host_path": face::METHOD_PROCESS_PATH_FROM_HOST_PATH,
        "file_url": face::METHOD_FILE_URL,
        "contains": face::METHOD_CONTAINS,
        "stat": face::METHOD_STAT,
        "lstat": face::METHOD_LSTAT,
        "read_text": face::METHOD_READ_TEXT,
        "stream_text": face::METHOD_STREAM_TEXT,
        "read_bytes": face::METHOD_READ_BYTES,
        "read_byte_range": face::METHOD_READ_BYTE_RANGE,
        "list_dir": face::METHOD_LIST_DIR,
        "write_text": face::METHOD_WRITE_TEXT,
        "edit_text": face::METHOD_EDIT_TEXT,
        "watch": face::METHOD_WATCH,
        "mkdir": face::METHOD_MKDIR,
    })
}

/// The standard base64 encoding (RFC 4648, padded) for byte payloads
/// (the fr byte-transport spelling; the shared fr-wire codec).
#[must_use]
pub fn encode_base64(bytes: &[u8]) -> String {
    fr_wire::base64::encode_base64(bytes)
}

#[cfg(test)]
mod tests;
