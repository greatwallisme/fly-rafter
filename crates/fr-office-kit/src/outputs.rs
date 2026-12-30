// Rust guideline compliant 2026-12-30
//! Private, bounded, Session-owned files for converted and recalculated
//! Office outputs (dsh `office-kit/src/outputs.ts` 1:1).

use std::collections::VecDeque;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex, MutexGuard};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use sha2::{Digest, Sha256};

use crate::error::{OfficeKitError, OfficeKitErrorCode};

/// Limits and location of the output store.
#[derive(Debug, Clone)]
pub struct OutputStoreOptions {
    /// Absolute directory owned by the store.
    pub root: String,
    /// Milliseconds a saved file is kept before deletion.
    pub retention_ms: u64,
    /// Inclusive bytes across retained files.
    pub max_bytes: u64,
}

#[derive(Clone)]
struct Entry {
    path: PathBuf,
    directory: PathBuf,
    owner: String,
    bytes: u64,
    expires_at_ms: u64,
}

struct StoreState {
    entries: VecDeque<Entry>,
    bytes: u64,
    disposed: bool,
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

/// The private output store over one provider lifetime.
pub struct OutputStore {
    options: OutputStoreOptions,
    state: Arc<Mutex<StoreState>>,
    saving: Mutex<()>,
    disposed: AtomicBool,
    reaper_wake: Arc<(Mutex<bool>, Condvar)>,
    reaper: Mutex<Option<std::thread::JoinHandle<()>>>,
}

impl std::fmt::Debug for OutputStore {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("OutputStore")
            .field("root", &self.options.root)
            .finish_non_exhaustive()
    }
}

fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |elapsed| {
            u64::try_from(elapsed.as_millis()).unwrap_or(u64::MAX)
        })
}

/// Directory name for one owner, independent of characters the owner id
/// may contain (dsh `ownerDirectory`).
fn owner_directory(owner: &str) -> String {
    let digest = Sha256::digest(owner.as_bytes());
    let mut hex = String::with_capacity(24);
    for byte in digest.iter().take(12) {
        use std::fmt::Write as _;
        let _ = write!(hex, "{byte:02x}");
    }
    format!("session-{hex}")
}

/// The final path component of `name` (dsh `basename`).
fn base_name(name: &str) -> String {
    Path::new(name)
        .file_name()
        .and_then(|value| value.to_str())
        .filter(|value| !value.is_empty())
        .unwrap_or("output")
        .to_owned()
}

/// Creates one owner-only directory (`0700`).
fn create_private_dir(path: &Path) -> std::io::Result<()> {
    let mut builder = std::fs::DirBuilder::new();
    builder.recursive(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt as _;
        builder.mode(0o700);
    }
    builder.create(path)
}

/// Writes one output file exclusively (`0600`).
fn write_private_file(path: &Path, data: &[u8]) -> std::io::Result<()> {
    use std::io::Write as _;
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt as _;
        options.mode(0o600);
    }
    let mut file = options.open(path)?;
    file.write_all(data)?;
    let _ = file.sync_all();
    Ok(())
}

/// Whether an error is a missing path (`ENOENT`).
fn is_missing(error: &std::io::Error) -> bool {
    error.kind() == std::io::ErrorKind::NotFound
}

/// Whether `name` is one of the store's generated owner directory names.
fn is_owner_directory(name: &str) -> bool {
    let Some(hex) = name.strip_prefix("session-") else {
        return false;
    };
    hex.len() == 24
        && hex
            .bytes()
            .all(|byte| byte.is_ascii_hexdigit() && !byte.is_ascii_uppercase())
}

/// Whether `name` is a lowercase UUID v4 directory name.
fn is_output_directory(name: &str) -> bool {
    uuid::Uuid::parse_str(name)
        .is_ok_and(|uuid| uuid.get_version_num() == 4 && uuid.to_string() == name)
}

/// Removes one directory recursively, ignoring a missing path.
fn remove_directory(path: &Path) -> std::io::Result<()> {
    match std::fs::remove_dir_all(path) {
        Ok(()) => Ok(()),
        Err(error) if is_missing(&error) => Ok(()),
        Err(error) => Err(error),
    }
}

impl OutputStore {
    /// Builds the store and starts its retention reaper (the startup
    /// expired-leftover sweep runs synchronously before the reaper).
    #[must_use]
    pub fn new(options: OutputStoreOptions) -> Self {
        let state = Arc::new(Mutex::new(StoreState {
            entries: VecDeque::new(),
            bytes: 0,
            disposed: false,
        }));
        let store = Self {
            options,
            state: Arc::clone(&state),
            saving: Mutex::new(()),
            disposed: AtomicBool::new(false),
            reaper_wake: Arc::new((Mutex::new(false), Condvar::new())),
            reaper: Mutex::new(None),
        };
        sweep_root(
            Path::new(&store.options.root),
            store.options.retention_ms,
            None,
        );
        let wake = Arc::clone(&store.reaper_wake);
        let root = store.options.root.clone();
        let retention_ms = store.options.retention_ms;
        let handle = std::thread::spawn(move || {
            let interval = Duration::from_millis(retention_ms.clamp(50, 60_000));
            loop {
                let (flag, condvar) = &*wake;
                let (mut guard, _timeout) = condvar
                    .wait_timeout(lock(flag), interval)
                    .unwrap_or_else(std::sync::PoisonError::into_inner);
                let stop = *guard;
                *guard = false;
                drop(guard);
                if stop {
                    return;
                }
                sweep_expired_state(&state);
                sweep_root(Path::new(&root), retention_ms, None);
            }
        });
        *lock(&store.reaper) = Some(handle);
        store
    }

    /// Saves one output for an owner (serialized so the byte budget covers
    /// every retained file).
    ///
    /// # Errors
    ///
    /// `output-too-large` for an oversized file, `unavailable` after
    /// disposal or when earlier files cannot be deleted to make room, and
    /// the filesystem write failure.
    pub fn save(&self, owner: &str, name: &str, data: &[u8]) -> Result<String, OfficeKitError> {
        let _saving = lock(&self.saving);
        if self.disposed.load(Ordering::SeqCst) {
            return Err(OfficeKitError::unavailable(
                "The document converter is unavailable.",
            ));
        }
        let bytes = u64::try_from(data.len()).unwrap_or(u64::MAX);
        if bytes > self.options.max_bytes {
            return Err(OfficeKitError::new(
                OfficeKitErrorCode::OutputTooLarge,
                format!(
                    "The output exceeds the {}-byte output store limit.",
                    self.options.max_bytes
                ),
            ));
        }
        // Evict oldest retained outputs until the new file fits.
        {
            let mut state = lock(&self.state);
            while state.bytes.saturating_add(bytes) > self.options.max_bytes {
                let Some(entry) = state.entries.front().cloned() else {
                    break;
                };
                Self::remove_locked(&mut state, &entry);
                if state
                    .entries
                    .front()
                    .is_some_and(|first| first.path == entry.path)
                {
                    // Deletion failed; stop evicting this entry and let the
                    // remaining budget decide.
                    break;
                }
            }
            if state.bytes.saturating_add(bytes) > self.options.max_bytes {
                return Err(OfficeKitError::unavailable(
                    "Earlier outputs could not be deleted to make room for this output.",
                ));
            }
        }
        let directory = Path::new(&self.options.root)
            .join(owner_directory(owner))
            .join(uuid::Uuid::new_v4().to_string());
        let path = directory.join(base_name(name));
        let write = || -> std::io::Result<()> {
            create_private_dir(&directory)?;
            write_private_file(&path, data)
        };
        if let Err(error) = write() {
            let _ = remove_directory(&directory);
            if !is_missing(&error) {
                return Err(OfficeKitError::new(
                    OfficeKitErrorCode::Failed,
                    format!("The output could not be saved: {error}"),
                ));
            }
            write().map_err(|error| {
                OfficeKitError::new(
                    OfficeKitErrorCode::Failed,
                    format!("The output could not be saved: {error}"),
                )
            })?;
        }
        let expires_at_ms = now_ms().saturating_add(self.options.retention_ms);
        {
            let mut state = lock(&self.state);
            if state.disposed {
                let _ = remove_directory(&directory);
                return Err(OfficeKitError::unavailable(
                    "The document converter is unavailable.",
                ));
            }
            state.entries.push_back(Entry {
                path: path.clone(),
                directory,
                owner: owner.to_owned(),
                bytes,
                expires_at_ms,
            });
            state.bytes = state.bytes.saturating_add(bytes);
        }
        Ok(path.display().to_string())
    }

    /// Deletes every file saved for one owner.
    pub fn release(&self, owner: &str) {
        let mut state = lock(&self.state);
        let entries: Vec<Entry> = state
            .entries
            .iter()
            .filter(|entry| entry.owner == owner)
            .cloned()
            .collect();
        for entry in entries {
            Self::remove_locked(&mut state, &entry);
        }
        drop(state);
        let owner_dir = Path::new(&self.options.root).join(owner_directory(owner));
        let _ = std::fs::remove_dir(&owner_dir);
    }

    /// Refuses further saves, stops the reaper, and deletes every file this
    /// store saved.
    pub fn dispose(&self) {
        self.disposed.store(true, Ordering::SeqCst);
        {
            let mut state = lock(&self.state);
            state.disposed = true;
        }
        {
            let (flag, condvar) = &*self.reaper_wake;
            *lock(flag) = true;
            condvar.notify_all();
        }
        let handle = lock(&self.reaper).take();
        if let Some(handle) = handle {
            let _ = handle.join();
        }
        let owners: Vec<String> = {
            let state = lock(&self.state);
            let mut owners = Vec::new();
            for entry in &state.entries {
                if !owners.contains(&entry.owner) {
                    owners.push(entry.owner.clone());
                }
            }
            drop(state);
            owners
        };
        for owner in owners {
            self.release(&owner);
        }
    }

    /// Removes one entry (already cloned) from the store; keeps it on
    /// deletion failure so a later retry can succeed.
    fn remove_locked(state: &mut StoreState, entry: &Entry) {
        match remove_directory(&entry.directory) {
            Ok(()) => {
                if let Some(position) = state
                    .entries
                    .iter()
                    .position(|item| item.path == entry.path)
                {
                    state.entries.remove(position);
                    state.bytes = state.bytes.saturating_sub(entry.bytes);
                }
            }
            Err(error) => {
                eprintln!(
                    "office-kit: could not delete output {}: {error}",
                    entry.path.display()
                );
            }
        }
    }
}

/// Removes in-memory entries whose retention elapsed (retrying failed
/// deletions on the way).
fn sweep_expired_state(state: &Mutex<StoreState>) {
    let cutoff = now_ms();
    let mut guard = lock(state);
    let expired: Vec<Entry> = guard
        .entries
        .iter()
        .filter(|entry| entry.expires_at_ms <= cutoff)
        .cloned()
        .collect();
    for entry in expired {
        OutputStore::remove_locked(&mut guard, &entry);
    }
    drop(guard);
}

/// Sweeps expired store-generated directories under `root` (the dsh
/// `sweepExpired`: only real directories with generated names).
fn sweep_root(root: &Path, retention_ms: u64, max_age_ms: Option<u64>) {
    let cutoff = now_ms().saturating_sub(max_age_ms.unwrap_or(retention_ms));
    let Ok(entries) = std::fs::read_dir(root) else {
        return;
    };
    for entry in entries.flatten() {
        let name = entry.file_name();
        let Some(name) = name.to_str() else {
            continue;
        };
        if !is_owner_directory(name) {
            continue;
        }
        let Ok(file_type) = entry.file_type() else {
            continue;
        };
        if !file_type.is_dir() {
            continue;
        }
        let owner_dir = entry.path();
        if let Ok(children) = std::fs::read_dir(&owner_dir) {
            for child in children.flatten() {
                let Some(child_name) = child.file_name().to_str().map(str::to_owned) else {
                    continue;
                };
                if !is_output_directory(&child_name) {
                    continue;
                }
                let Ok(child_type) = child.file_type() else {
                    continue;
                };
                if !child_type.is_dir() {
                    continue;
                }
                let modified = child
                    .metadata()
                    .ok()
                    .and_then(|metadata| metadata.modified().ok())
                    .and_then(|time| time.duration_since(UNIX_EPOCH).ok())
                    .map_or(0, |elapsed| {
                        u64::try_from(elapsed.as_millis()).unwrap_or(u64::MAX)
                    });
                if modified < cutoff
                    && let Err(error) = remove_directory(&child.path())
                {
                    eprintln!(
                        "office-kit: could not sweep output {}: {error}",
                        child.path().display()
                    );
                }
            }
        }
        let _ = std::fs::remove_dir(&owner_dir);
    }
}
