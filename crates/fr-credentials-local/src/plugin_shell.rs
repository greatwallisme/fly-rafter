//! The dylib shell: the `credentials` service face over the document store
//! (dsh `credentials-local` 1:1).
//!
//! The reference half resolves through the managed file over the injected
//! launch-environment layers; the record half serves the CAS-projected
//! modify; writes run the cross-process flock + locked read-modify-write +
//! atomic-write path; the watch thread hot-publishes external edits.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use std::io::Write as _;
#[cfg(unix)]
use std::os::fd::AsRawFd;
#[cfg(unix)]
use std::os::unix::fs::PermissionsExt;

use dougong_abi::{ABI_VERSION, HostExports, STATUS_CAPACITY, STATUS_FAILED, STATUS_OK, write_out};
use fr_credentials::{
    CredentialInfo, CredentialKey, CredentialRecord, CredentialRecordEntry, CredentialRef,
    ResolvedCredential, SOURCE_ENV, SOURCE_FILE, SOURCE_PROJECT_ENV, SOURCE_USER_ENV,
};
use fr_wire::services::credentials::{
    METHOD_DELETE_RECORD, METHOD_DESCRIBE, METHOD_DESCRIBE_RECORD, METHOD_LIST_RECORDS,
    METHOD_MODIFY_RECORD, METHOD_READ_RECORD, METHOD_RESOLVE, METHOD_SET, METHOD_UNSET,
};
use fr_wire::services::events::{
    EVENT_CREDENTIALS_RECORD_UPDATED, EVENT_CREDENTIALS_REFERENCE_UPDATED,
};

use crate::document::{
    CREDENTIALS_FILENAME, assert_owner_only, parse_document, render_record, render_ref,
};

/// The operator diagnostic on stderr (the shell has no logger face; a
/// deliberate log line, not debug output — the projection-cache warn-sink
/// judgment).
fn warn(message: std::fmt::Arguments<'_>) {
    let _ = writeln!(std::io::stderr(), "{message}");
}

/// The plugin name (the loader row's `name` field).
const PLUGIN_NAME: &str = "fr-credentials-local";

/// The descriptor: provide `credentials`, consume nothing (the resolve
/// fallback rides the config-injected launch snapshot, not a service).
const DESCRIPTOR: &str = concat!(
    r#"{"name":"","#,
    r#""version":""#,
    env!("CARGO_PKG_VERSION"),
    r#"","provide":["credentials"],"inject":[]}"#
);

/// How long a record write waits for the cross-process writer lock (dsh
/// `DOCUMENT_LOCK_WAIT_MS`): a contender's wait is sized by the longest
/// holder it can meet, and refs and records share one file and one lock.
const DOCUMENT_LOCK_WAIT_MS: u64 = 30_000;

/// The frozen launch-environment layers the host injects at compose time
/// (dsh `launchEnvironmentOf`; the 36e launcher-injection judgment). The
/// reference fallback order is managed file > process > project > user.
#[derive(Debug, Clone, Default, serde::Deserialize)]
struct LaunchEnvironment {
    /// The inherited process environment.
    #[serde(default)]
    process: BTreeMap<String, String>,
    /// The invoking directory's `.env`.
    #[serde(default)]
    project: BTreeMap<String, String>,
    /// The harness home's `.env`.
    #[serde(default)]
    user: BTreeMap<String, String>,
}

impl LaunchEnvironment {
    /// The fallback for a reference below the managed store (dsh
    /// `inherited` + `dotenvFallback`); empty values are absent.
    fn fallback(&self, r#ref: &str) -> Option<(&str, &str)> {
        for (source, values) in [
            (SOURCE_ENV, &self.process),
            (SOURCE_PROJECT_ENV, &self.project),
            (SOURCE_USER_ENV, &self.user),
        ] {
            if let Some(value) = values.get(r#ref)
                && !value.is_empty()
            {
                return Some((value.as_str(), source));
            }
        }
        None
    }
}

/// The resolved provider parameters (dsh `ResolvedSpec`).
#[derive(Debug, Clone)]
struct ResolvedSpec {
    /// Absolute document path.
    filename: PathBuf,
    /// Whether the watch thread runs.
    watch: bool,
    /// The write-settle window in milliseconds.
    debounce_ms: u64,
}

/// The runtime config (dsh `Config`; kebab-case keys, the dsh camelCase
/// wire spelling converted per the naming discipline).
#[derive(Debug, serde::Deserialize)]
#[serde(rename_all = "kebab-case")]
struct PluginConfig {
    /// Explicit document path; omitted = `<home>/.credentials.yaml`.
    path: Option<String>,
    /// Harness home for the default path; omitted = `$FR_HOME`, then
    /// `~/.fly-rafter`.
    dsh_home: Option<String>,
    /// Watch the document and hot-publish external edits (default true).
    watch: Option<bool>,
    /// The write-settle window (default 100).
    debounce_ms: Option<u64>,
    /// The host-injected launch snapshot (never set by patch files).
    launch_environment: Option<LaunchEnvironment>,
}

/// Resolves the runtime spec from the plugin config (dsh `resolveSpec`).
fn resolve_spec(config: &PluginConfig) -> ResolvedSpec {
    let filename = config.path.as_ref().map_or_else(
        || home_dir(config.dsh_home.as_deref()).join(CREDENTIALS_FILENAME),
        PathBuf::from,
    );
    ResolvedSpec {
        filename,
        watch: config.watch.unwrap_or(true),
        debounce_ms: config.debounce_ms.unwrap_or(100),
    }
}

/// The harness home (dsh `resolveDshHome`): explicit config, then
/// `$FR_HOME`, then `~/.fly-rafter`.
fn home_dir(configured: Option<&str>) -> PathBuf {
    if let Some(home) = configured {
        return PathBuf::from(home);
    }
    if let Ok(home) = fr_config::process::var("FR_HOME")
        && !home.is_empty()
    {
        return PathBuf::from(home);
    }
    fr_config::process::var_os("HOME")
        .map_or_else(|| PathBuf::from("."), PathBuf::from)
        .join(".fly-rafter")
}

/// The in-memory document snapshot (dsh `values`/`records`/`text`).
#[derive(Debug, Default)]
struct Snapshot {
    /// Raw text of the last read or persisted document; `None` while the
    /// file is absent (also the self-write suppression cache).
    text: Option<String>,
    /// Parsed reference snapshot.
    refs: BTreeMap<String, String>,
    /// Parsed record snapshot.
    records: BTreeMap<String, CredentialRecord>,
}

/// The activation's shared core: the watch thread and the call entries
/// meet here (the Arc keeps the sharing free of `&mut ShellState`
/// aliasing — the 36e judgment).
#[derive(Debug)]
struct Shared {
    /// The copied vtable (the emit face).
    outbound: Outbound,
    /// The resolved provider parameters.
    spec: ResolvedSpec,
    /// The frozen launch-environment layers.
    environment: LaunchEnvironment,
    /// The document snapshot (replaced wholesale on every reload).
    snapshot: Mutex<Snapshot>,
    /// The single exclusive operation chain: watcher reloads and writes
    /// run one at a time, so an edit can never render from text a
    /// concurrent reload is busy replacing (dsh `operations`).
    operations: Mutex<()>,
    /// Set at dispose: refuse new writes and let in-flight work no-op.
    closed: AtomicBool,
    /// The watch thread's stop flag and join handle.
    watch: Mutex<Option<(Arc<AtomicBool>, std::thread::JoinHandle<()>)>>,
}

/// One copied vtable: the emit face the service events ride (PRD
/// decision 46).
#[derive(Debug, Clone, Copy)]
struct Outbound {
    /// The copied host exports.
    host: HostExports,
}

// SAFETY: the copied vtable is plain function pointers plus an opaque
// host handle the host itself threads; the struct is `Copy`, `Send`, and
// `Sync` because the vtable contract allows calls from any plugin-owned
// thread (the fr-agent-loop outbound judgment).
unsafe impl Send for Outbound {}
// SAFETY: same contract as the `Send` impl.
unsafe impl Sync for Outbound {}

impl Outbound {
    /// Copies the vtable for the activation's lifetime.
    const fn new(host: HostExports) -> Self {
        Self { host }
    }

    /// Publishes one event to the kernel bus (enqueue-and-return).
    ///
    /// # Errors
    ///
    /// Returns the host status for an invalid payload or rejection.
    fn emit(&self, event: &str, payload: &[u8]) -> Result<(), i32> {
        // SAFETY: the copied vtable is live until this activation's
        // `teardown` returns; every caller is joined before `teardown`
        // (the v3 thread discipline).
        let status = unsafe {
            (self.host.emit)(
                self.host.host_handle,
                event.as_ptr(),
                event.len(),
                payload.as_ptr(),
                payload.len(),
            )
        };
        if status == STATUS_OK {
            Ok(())
        } else {
            Err(status)
        }
    }
}

impl Shared {
    /// Locks the snapshot, recovering a poisoned mutex (the M3 poison policy).
    fn snapshot_guard(&self) -> std::sync::MutexGuard<'_, Snapshot> {
        self.snapshot
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }
}

impl Shared {
    /// The current snapshot's resolved reference (dsh `resolve`): the
    /// managed store first, then the launch-environment fallback.
    fn resolve(&self, r#ref: &str) -> Option<ResolvedCredential> {
        let snapshot = self
            .snapshot
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if let Some(value) = snapshot.refs.get(r#ref) {
            return Some(ResolvedCredential {
                value: value.clone(),
                source: SOURCE_FILE.to_owned(),
            });
        }
        drop(snapshot);
        self.environment
            .fallback(r#ref)
            .map(|(value, source)| ResolvedCredential {
                value: value.to_owned(),
                source: source.to_owned(),
            })
    }

    /// The reference's presence facts (dsh `describe`).
    fn describe(&self, r#ref: &str) -> CredentialInfo {
        let configured_file = self
            .snapshot
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .refs
            .contains_key(r#ref);
        if configured_file {
            return CredentialInfo {
                configured: true,
                source: Some(SOURCE_FILE.to_owned()),
                writable: true,
            };
        }
        match self.environment.fallback(r#ref) {
            Some((_value, source)) => CredentialInfo {
                configured: true,
                source: Some(source.to_owned()),
                writable: true,
            },
            None => CredentialInfo {
                configured: false,
                source: None,
                writable: true,
            },
        }
    }

    /// The boot read (dsh `loadInitial`): populates the snapshot without
    /// publishing — consumers see the initial state as the baseline, not
    /// as changes.
    ///
    /// # Errors
    ///
    /// Returns the permission or parse refusal (the activation is refused).
    fn load_initial(&self) -> Result<(), String> {
        self.reload(false)
    }

    /// Re-reads the document and publishes any difference (dsh
    /// `reconcileFromDisk`): unchanged content is a no-op; absence
    /// publishes the empty store; an unreadable or invalid document
    /// throws, so each caller picks its policy.
    ///
    /// # Errors
    ///
    /// Returns the permission or parse refusal (a reload warns and keeps
    /// the last good snapshot; a write fails loud).
    fn reconcile_from_disk(&self) -> Result<(), String> {
        self.reload(true)
    }

    /// The shared reload core; `notify` publishes the changed keys (the
    /// boot read passes `false`).
    fn reload(&self, notify: bool) -> Result<(), String> {
        assert_owner_only(&self.spec.filename)?;
        let text = match fr_fs_util::read_to_string_bounded(
            &self.spec.filename,
            fr_fs_util::CONFIG_LIMIT,
            "credentials read",
        ) {
            Ok(text) => Some(text),
            Err(error) if error.is_not_found() => None,
            Err(error) => {
                return Err(format!(
                    "credentials-local: {}: {error}",
                    self.spec.filename.display()
                ));
            }
        };
        let mut snapshot = self
            .snapshot
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if text == snapshot.text || self.closed.load(Ordering::SeqCst) {
            return Ok(());
        }
        let next = match &text {
            None => Snapshot::default(),
            Some(text) => {
                let document = parse_document(text, &self.spec.filename)?;
                if !document.ignored_keys.is_empty() {
                    warn(format_args!(
                        "credentials-local: ignoring unknown top-level keys {} in {}; only `refs` and `records` entries resolve",
                        document
                            .ignored_keys
                            .iter()
                            .map(|key| format!("\"{key}\""))
                            .collect::<Vec<_>>()
                            .join(", "),
                        self.spec.filename.display()
                    ));
                }
                Snapshot {
                    text: Some(text.clone()),
                    refs: document.refs,
                    records: document.records,
                }
            }
        };
        let changed_refs: Vec<String> = snapshot
            .refs
            .keys()
            .chain(next.refs.keys())
            .filter(|key| snapshot.refs.get(*key) != next.refs.get(*key))
            .cloned()
            .collect::<std::collections::BTreeSet<_>>()
            .into_iter()
            .collect();
        let changed_records: Vec<String> = snapshot
            .records
            .keys()
            .chain(next.records.keys())
            .filter(|key| snapshot.records.get(*key) != next.records.get(*key))
            .cloned()
            .collect::<std::collections::BTreeSet<_>>()
            .into_iter()
            .collect();
        *snapshot = next;
        drop(snapshot);
        if notify {
            for reference in changed_refs {
                self.emit_reference_updated(&reference);
            }
            for key in changed_records {
                self.emit_record_updated(&key);
            }
        }
        Ok(())
    }

    /// Emits the reference-updated event (dsh `notifyUpdated`: after the
    /// commit, so a broken observer can never make a durable change look
    /// failed).
    fn emit_reference_updated(&self, r#ref: &str) {
        let payload = format!("\"{ref}\"").into_bytes();
        if let Err(status) = self
            .outbound
            .emit(EVENT_CREDENTIALS_REFERENCE_UPDATED, &payload)
        {
            warn(format_args!(
                "credentials-local: reference-updated emit failed: {status}"
            ));
        }
    }

    /// Emits the record-updated event (dsh `notifyRecordUpdated`).
    fn emit_record_updated(&self, key: &str) {
        let payload = format!("\"{key}\"").into_bytes();
        if let Err(status) = self
            .outbound
            .emit(EVENT_CREDENTIALS_RECORD_UPDATED, &payload)
        {
            warn(format_args!(
                "credentials-local: record-updated emit failed: {status}"
            ));
        }
    }
}

/// The cross-process writer lock (the dsh `withFileLock` protocol over a
/// sidecar lock file; the flock(2) judgment is fr-session's
/// `persist/lease.rs` precedent). Returns the held lock; the write runs
/// with it held.
struct DocumentLock {
    /// The sidecar lock file handle (the flock rides it).
    _file: std::fs::File,
}

impl DocumentLock {
    /// Takes the exclusive lock with the 30s retry budget.
    ///
    /// # Errors
    ///
    /// Returns the open or exhaustion refusal.
    fn acquire(filename: &Path) -> Result<Self, String> {
        let lock_path = filename.with_extension("yaml.lock");
        let file = std::fs::OpenOptions::new()
            .create(true)
            .truncate(false)
            .write(true)
            .open(&lock_path)
            .map_err(|error| format!("credentials-local: {}: {error}", lock_path.display()))?;
        let deadline =
            std::time::Instant::now() + std::time::Duration::from_millis(DOCUMENT_LOCK_WAIT_MS);
        loop {
            match flock_exclusive(&file) {
                Ok(()) => return Ok(Self { _file: file }),
                Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {
                    if std::time::Instant::now() >= deadline {
                        return Err(format!(
                            "credentials-local: timed out waiting for the writer lock on {}",
                            filename.display()
                        ));
                    }
                    let _outcome =
                        fr_timeout::WaitToken::new().wait_for(std::time::Duration::from_millis(10));
                }
                Err(error) => {
                    return Err(format!(
                        "credentials-local: {}: {error}",
                        lock_path.display()
                    ));
                }
            }
        }
    }
}

/// Takes an exclusive flock(2) (the fr-session lease.rs primitive).
#[cfg(unix)]
fn flock_exclusive(file: &std::fs::File) -> std::io::Result<()> {
    // SAFETY: `file` is an open lock-file descriptor owned by this call;
    // flock takes the fd by value and borrows it for the call only.
    let result = unsafe { libc::flock(file.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) };
    if result == 0 {
        Ok(())
    } else {
        Err(std::io::Error::last_os_error())
    }
}

/// The non-unix fallback: no flock(2) on this platform; the operation
/// chain still serializes in-process writers (the dsh win32 arm skips
/// rather than fakes).
#[cfg(not(unix))]
fn flock_exclusive(_file: &std::fs::File) -> std::io::Result<()> {
    Ok(())
}

/// Atomically replaces the document (tmp + rename; 0600, dir 0700).
///
/// # Errors
///
/// Returns the write or rename failure.
fn atomic_write(filename: &Path, text: &str) -> Result<(), String> {
    let parent = filename.parent().ok_or_else(|| {
        format!(
            "credentials-local: {} has no parent directory",
            filename.display()
        )
    })?;
    std::fs::create_dir_all(parent)
        .map_err(|error| format!("credentials-local: {}: {error}", parent.display()))?;
    let mut dir_perms = std::fs::metadata(parent)
        .map_err(|error| format!("credentials-local: {}: {error}", parent.display()))?
        .permissions();
    dir_perms.set_mode(0o700);
    std::fs::set_permissions(parent, dir_perms)
        .map_err(|error| format!("credentials-local: {}: {error}", parent.display()))?;
    let tmp = parent.join(format!(
        ".{}.tmp-{}",
        CREDENTIALS_FILENAME,
        std::process::id()
    ));
    std::fs::write(&tmp, text)
        .map_err(|error| format!("credentials-local: {}: {error}", tmp.display()))?;
    let mut perms = std::fs::metadata(&tmp)
        .map_err(|error| format!("credentials-local: {}: {error}", tmp.display()))?
        .permissions();
    perms.set_mode(0o600);
    std::fs::set_permissions(&tmp, perms)
        .map_err(|error| format!("credentials-local: {}: {error}", tmp.display()))?;
    std::fs::rename(&tmp, filename)
        .map_err(|error| format!("credentials-local: {}: {error}", filename.display()))
}

impl Shared {
    /// The dsh `write` path for one reference: serialized through the
    /// operation chain, taken under the cross-process lock with a fresh
    /// reconcile, rendered comment-preserving, and published after the
    /// commit.
    ///
    /// # Errors
    ///
    /// Returns the disposed, empty-value, lock, reconcile, or write
    /// refusal.
    fn write_ref(&self, reference: &str, value: Option<&str>) -> Result<(), String> {
        let verb = if value.is_none() { "unset" } else { "set" };
        if self.closed.load(Ordering::SeqCst) {
            return Err(format!(
                "credentials-local is disposed: cannot {verb} \"{reference}\""
            ));
        }
        if let Some(value) = value
            && value.is_empty()
        {
            return Err(format!(
                "credentials-local: an empty value cannot be stored for \"{reference}\"; use unset"
            ));
        }
        let _operations = self
            .operations
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if self.closed.load(Ordering::SeqCst) {
            return Err(format!(
                "credentials-local was disposed before the queued \"{reference}\" {verb} ran"
            ));
        }
        if let Some(parent) = self.spec.filename.parent() {
            std::fs::create_dir_all(parent)
                .map_err(|error| format!("credentials-local: {}: {error}", parent.display()))?;
        }
        let _lock = DocumentLock::acquire(&self.spec.filename)?;
        // Read-modify-write: fold in any on-disk state this process has not
        // observed yet, so the edit can never resurrect a stale document.
        self.reconcile_from_disk()?;
        let existing = self
            .snapshot
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .refs
            .get(reference)
            .cloned();
        if value.is_none() && existing.is_none() {
            return Ok(());
        }
        let text = {
            let snapshot = self
                .snapshot
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            render_ref(snapshot.text.as_deref(), reference, value)?
        };
        atomic_write(&self.spec.filename, &text)?;
        {
            let mut snapshot = self
                .snapshot
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            snapshot.text = Some(text);
            match value {
                Some(value) => {
                    snapshot.refs.insert(reference.to_owned(), value.to_owned());
                }
                None => {
                    snapshot.refs.remove(reference);
                }
            }
        }
        self.emit_reference_updated(reference);
        Ok(())
    }

    /// The CAS projection of the dsh `modifyRecord`: `expected` must match
    /// the record as it stands under the lock, then `next` replaces it
    /// (`None` leaves the entry untouched and returns the current one).
    ///
    /// # Errors
    ///
    /// Returns the disposed, lock, reconcile, validation, or write
    /// refusal.
    fn modify_record(
        &self,
        key: &str,
        expected: Option<&CredentialRecord>,
        next: Option<&CredentialRecord>,
    ) -> Result<ModifyOutcome, String> {
        if self.closed.load(Ordering::SeqCst) {
            return Err(format!(
                "credentials-local is disposed: cannot modify \"{key}\""
            ));
        }
        let _operations = self
            .operations
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if self.closed.load(Ordering::SeqCst) {
            return Err(format!(
                "credentials-local was disposed before the queued \"{key}\" modify ran"
            ));
        }
        if let Some(parent) = self.spec.filename.parent() {
            std::fs::create_dir_all(parent)
                .map_err(|error| format!("credentials-local: {}: {error}", parent.display()))?;
        }
        let _lock = DocumentLock::acquire(&self.spec.filename)?;
        self.reconcile_from_disk()?;
        let current = self
            .snapshot
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .records
            .get(key)
            .cloned();
        if current.as_ref() != expected {
            return Ok(ModifyOutcome::Conflict { current });
        }
        let Some(next) = next else {
            return Ok(ModifyOutcome::Applied { record: current });
        };
        validate_storable(key, next)?;
        let text = {
            let snapshot = self
                .snapshot
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            render_record(snapshot.text.as_deref(), key, Some(next))?
        };
        atomic_write(&self.spec.filename, &text)?;
        {
            let mut snapshot = self
                .snapshot
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            snapshot.text = Some(text);
            snapshot.records.insert(key.to_owned(), next.clone());
        }
        self.emit_record_updated(key);
        Ok(ModifyOutcome::Applied {
            record: Some(next.clone()),
        })
    }

    /// The dsh `deleteRecord` path; removing an absent record is a no-op.
    ///
    /// # Errors
    ///
    /// Returns the disposed, lock, reconcile, or write refusal.
    fn delete_record(&self, key: &str) -> Result<(), String> {
        if self.closed.load(Ordering::SeqCst) {
            return Err(format!(
                "credentials-local is disposed: cannot delete \"{key}\""
            ));
        }
        let _operations = self
            .operations
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if self.closed.load(Ordering::SeqCst) {
            return Err(format!(
                "credentials-local was disposed before the queued \"{key}\" delete ran"
            ));
        }
        if let Some(parent) = self.spec.filename.parent() {
            std::fs::create_dir_all(parent)
                .map_err(|error| format!("credentials-local: {}: {error}", parent.display()))?;
        }
        let _lock = DocumentLock::acquire(&self.spec.filename)?;
        self.reconcile_from_disk()?;
        if !self
            .snapshot
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .records
            .contains_key(key)
        {
            return Ok(());
        }
        let text = {
            let snapshot = self
                .snapshot
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            render_record(snapshot.text.as_deref(), key, None)?
        };
        atomic_write(&self.spec.filename, &text)?;
        {
            let mut snapshot = self
                .snapshot
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            snapshot.text = Some(text);
            snapshot.records.remove(key);
        }
        self.emit_record_updated(key);
        Ok(())
    }
}

/// The CAS outcome (the dsh `modifyRecord` return projection).
#[derive(Debug, Clone, PartialEq)]
enum ModifyOutcome {
    /// The compare matched; the record after the write.
    Applied {
        /// The record after the write.
        record: Option<CredentialRecord>,
    },
    /// The compare failed; the record as it stands under the lock (the
    /// caller retries its decision against this).
    Conflict {
        /// The current record.
        current: Option<CredentialRecord>,
    },
}

/// Admits a record before it is rendered (dsh `assertStorableApiKey`): what
/// the read path would refuse is refused at the write, so a caller can
/// never persist a document the next boot rejects. A grant payload is
/// always JSON-representable on the wire (the dsh `assertJsonValue` guards
/// JS-only shapes the wire cannot carry).
fn validate_storable(key: &str, record: &CredentialRecord) -> Result<(), String> {
    if let CredentialRecord::ApiKey(api_key) = record {
        if api_key.key.as_deref() == Some("") {
            return Err(format!(
                "credentials-local: record \"{key}\" has an empty key; omit the field instead"
            ));
        }
        if let Some(env) = &api_key.env {
            for (name, value) in env {
                CredentialRef::new(name)?;
                if value.is_empty() {
                    return Err(format!(
                        "credentials-local: record \"{key}\" env \"{name}\" must be a non-empty string"
                    ));
                }
            }
        }
    }
    Ok(())
}

/// The watch thread (dsh `chokidarWatch` + `awaitWriteFinish`): one
/// reconcile at ready closes the boot race, then every settle window
/// reloads; a reload failure warns and keeps the last good snapshot.
fn spawn_watch(
    shared: &Arc<Shared>,
) -> Result<(Arc<AtomicBool>, std::thread::JoinHandle<()>), String> {
    let (tx, rx) = std::sync::mpsc::channel();
    let mut watcher = notify::recommended_watcher(move |event| {
        let _ = tx.send(event);
    })
    .map_err(|error| format!("credentials-local: watcher init failed: {error}"))?;
    let parent = shared
        .spec
        .filename
        .parent()
        .ok_or_else(|| "credentials-local: the document path has no parent directory".to_owned())?
        .to_path_buf();
    notify::Watcher::watch(&mut watcher, &parent, notify::RecursiveMode::NonRecursive).map_err(
        |error| {
            format!(
                "credentials-local: watch {} failed: {error}",
                parent.display()
            )
        },
    )?;
    let stop = Arc::new(AtomicBool::new(false));
    let stop_thread = Arc::clone(&stop);
    let shared_thread = Arc::clone(shared);
    let debounce = std::time::Duration::from_millis(shared.spec.debounce_ms.max(1));
    let filename = shared.spec.filename.clone();
    let handle = std::thread::spawn(move || {
        let _watcher = watcher;
        // The initial load raced the watcher's own setup: one reconcile at
        // ready closes the gap (dsh's ready reconcile). The ready arm honours
        // the same settle window as the event arm: a non-atomic external
        // write can expose a truncated document whose empty body parses as
        // the empty store, and publishing that transient would drop every
        // known credential. Both arms reload only after one full quiet
        // window (chokidar `awaitWriteFinish`).
        let mut reconcile_pending = true;
        loop {
            if stop_thread.load(Ordering::SeqCst) {
                break;
            }
            match rx.recv_timeout(debounce) {
                Ok(_event) => {
                    while rx.recv_timeout(debounce).is_ok() {}
                    reconcile_pending = true;
                }
                Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {}
                Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => break,
            }
            if !reconcile_pending {
                continue;
            }
            if stop_thread.load(Ordering::SeqCst) {
                break;
            }
            reconcile_pending = false;
            if let Err(error) = shared_thread.reconcile_from_disk() {
                warn(format_args!(
                    "credentials-local: reload failed at {}; keeping the last good document",
                    filename.display()
                ));
                warn(format_args!("{error}"));
            }
        }
    });
    Ok((stop, handle))
}

/// The wire payload decodings (camelCase keys, the dsh wire spelling).
mod wire {
    use super::{CredentialKey, CredentialRecord};

    /// `{ref}` — a reference name.
    #[derive(serde::Deserialize)]
    #[serde(rename_all = "camelCase")]
    pub struct RefRequest {
        /// The reference to act on.
        pub r#ref: String,
    }

    /// `{ref, value}` — the set payload.
    #[derive(serde::Deserialize)]
    #[serde(rename_all = "camelCase")]
    pub struct SetRequest {
        /// The reference to store.
        pub r#ref: String,
        /// The non-empty secret value.
        pub value: String,
    }

    /// `{key}` — a record address.
    #[derive(serde::Deserialize)]
    #[serde(rename_all = "camelCase")]
    pub struct KeyRequest {
        /// The record key in joined form.
        pub key: String,
    }

    /// `{key, expected, next}` — the CAS modify payload.
    #[derive(serde::Deserialize)]
    #[serde(rename_all = "camelCase")]
    pub struct ModifyRequest {
        /// The record key in joined form.
        pub key: String,
        /// The record the caller decided against (`null` = expect absent).
        pub expected: Option<CredentialRecord>,
        /// The replacement (`null` = leave untouched).
        pub next: Option<CredentialRecord>,
    }

    impl KeyRequest {
        /// Validates the joined key.
        ///
        /// # Errors
        ///
        /// Returns the grammar refusal.
        pub fn parse_key(&self) -> Result<CredentialKey, String> {
            CredentialKey::parse(&self.key)
        }
    }
}

/// The `call` entry's dispatch: one method over the shared core.
fn dispatch(shared: &Shared, method: u32, payload: &[u8]) -> Result<Vec<u8>, String> {
    match method {
        METHOD_RESOLVE => {
            let request: wire::RefRequest = parse(payload, "resolve")?;
            let reply = shared.resolve(&request.r#ref);
            encode(&reply)
        }
        METHOD_DESCRIBE => {
            let request: wire::RefRequest = parse(payload, "describe")?;
            encode(&shared.describe(&request.r#ref))
        }
        METHOD_SET => {
            let request: wire::SetRequest = parse(payload, "set")?;
            CredentialRef::new(&request.r#ref)?;
            shared.write_ref(&request.r#ref, Some(&request.value))?;
            encode(&())
        }
        METHOD_UNSET => {
            let request: wire::RefRequest = parse(payload, "unset")?;
            CredentialRef::new(&request.r#ref)?;
            shared.write_ref(&request.r#ref, None)?;
            encode(&())
        }
        METHOD_READ_RECORD => {
            let request: wire::KeyRequest = parse(payload, "readRecord")?;
            request.parse_key()?;
            let record = {
                let snapshot = shared.snapshot_guard();
                snapshot.records.get(&request.key).cloned()
            };
            encode(&record)
        }
        METHOD_DESCRIBE_RECORD => {
            let request: wire::KeyRequest = parse(payload, "describeRecord")?;
            request.parse_key()?;
            let reply = {
                let snapshot = shared.snapshot_guard();
                snapshot.records.get(&request.key).map_or(
                    fr_credentials::CredentialRecordInfo {
                        configured: false,
                        kind: None,
                        writable: true,
                    },
                    |record| fr_credentials::CredentialRecordInfo {
                        configured: true,
                        kind: Some(record.kind().to_owned()),
                        writable: true,
                    },
                )
            };
            encode(&reply)
        }
        METHOD_LIST_RECORDS => {
            let reply: Vec<CredentialRecordEntry> = {
                let snapshot = shared.snapshot_guard();
                snapshot
                    .records
                    .iter()
                    .filter_map(|(key, record)| {
                        CredentialKey::parse(key)
                            .ok()
                            .map(|key| CredentialRecordEntry {
                                key,
                                kind: record.kind().to_owned(),
                            })
                    })
                    .collect()
            };
            encode(&reply)
        }
        METHOD_MODIFY_RECORD => {
            let request: wire::ModifyRequest = parse(payload, "modifyRecord")?;
            CredentialKey::parse(&request.key)?;
            let outcome = shared.modify_record(
                &request.key,
                request.expected.as_ref(),
                request.next.as_ref(),
            )?;
            let reply = match outcome {
                ModifyOutcome::Applied { record } => ModifyReply {
                    applied: true,
                    record,
                    current: None,
                },
                ModifyOutcome::Conflict { current } => ModifyReply {
                    applied: false,
                    record: None,
                    current,
                },
            };
            encode(&reply)
        }
        METHOD_DELETE_RECORD => {
            let request: wire::KeyRequest = parse(payload, "deleteRecord")?;
            request.parse_key()?;
            shared.delete_record(&request.key)?;
            encode(&())
        }
        _ => Err(format!("unknown method {method}")),
    }
}

/// Parses one call payload with the entry's name in the refusal.
fn parse<T: serde::de::DeserializeOwned>(payload: &[u8], entry: &str) -> Result<T, String> {
    serde_json::from_slice(payload).map_err(|error| format!("{entry} payload is invalid: {error}"))
}

/// Encodes one reply body.
fn encode(reply: &impl serde::Serialize) -> Result<Vec<u8>, String> {
    serde_json::to_vec(reply).map_err(|error| format!("reply encode failed: {error}"))
}

/// The modify reply's wire shape.
#[derive(Debug, Clone, PartialEq, serde::Serialize)]
#[serde(rename_all = "camelCase")]
struct ModifyReply {
    /// Whether the compare matched and the write applied.
    applied: bool,
    /// The record after the write (applied arm).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    record: Option<CredentialRecord>,
    /// The record as it stands under the lock (conflict arm).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    current: Option<CredentialRecord>,
}

/// The activation handle: the thin shell over the shared core.
#[derive(Debug)]
pub struct ShellState {
    /// The shared core (the watch thread holds the other Arc).
    shared: Arc<Shared>,
}

unsafe extern "C" fn plugin_name(out: *mut u8, cap: usize, len: *mut usize) -> i32 {
    // SAFETY: the host guarantees a `cap`-sized out-buffer and a writable
    // `len` slot (export-table contract).
    if unsafe { write_out(PLUGIN_NAME.as_bytes(), out, cap, len) } {
        STATUS_OK
    } else {
        STATUS_CAPACITY
    }
}

unsafe extern "C" fn descriptor(out: *mut u8, cap: usize, len: *mut usize) -> i32 {
    // SAFETY: same host buffer contract as `plugin_name`.
    if unsafe { write_out(DESCRIPTOR.as_bytes(), out, cap, len) } {
        STATUS_OK
    } else {
        STATUS_CAPACITY
    }
}

unsafe extern "C" fn setup(
    host: *const HostExports,
    config: *const u8,
    config_len: usize,
) -> *mut std::os::raw::c_void {
    if host.is_null() {
        return std::ptr::null_mut();
    }
    let config_bytes: &[u8] = if config.is_null() {
        b"null"
    } else {
        // SAFETY: the activation contract keeps `config` readable for this
        // call; absent config arrives as null.
        unsafe { fr_host_link::read_host_slice(config, config_len) }
    };
    let Ok(config_value) = serde_json::from_slice::<serde_json::Value>(config_bytes) else {
        return std::ptr::null_mut();
    };
    if fr_schema::validate_plugin_config(PLUGIN_NAME, &config_value).is_err() {
        return std::ptr::null_mut();
    }
    let Ok(plugin_config) = serde_json::from_value::<PluginConfig>(config_value) else {
        return std::ptr::null_mut();
    };
    // SAFETY: the host exports pointer is valid for the duration of
    // `setup`; the vtable is copied by value (v3 contract).
    let host = unsafe { *host };
    let shared = Arc::new(Shared {
        outbound: Outbound::new(host),
        spec: resolve_spec(&plugin_config),
        environment: plugin_config.launch_environment.unwrap_or_default(),
        snapshot: Mutex::new(Snapshot::default()),
        operations: Mutex::new(()),
        closed: AtomicBool::new(false),
        watch: Mutex::new(None),
    });
    // The boot read: an absent file is an empty store; an invalid one
    // fails the activation (fail-closed — a credentials document that
    // exists but cannot be trusted must never read as "no credentials").
    if let Err(error) = shared.load_initial() {
        warn(format_args!("{error}"));
        return std::ptr::null_mut();
    }
    if shared.spec.watch
        && let Ok((stop, handle)) = spawn_watch(&shared)
    {
        *shared
            .watch
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = Some((stop, handle));
    }
    Box::into_raw(Box::new(ShellState { shared })).cast::<std::os::raw::c_void>()
}

unsafe extern "C" fn call(
    handle: *mut std::os::raw::c_void,
    method: u32,
    in_data: *const u8,
    in_len: usize,
    out: *mut u8,
    cap: usize,
    out_len: *mut usize,
) -> i32 {
    if handle.is_null() {
        return STATUS_FAILED;
    }
    // SAFETY: the host passes back a handle previously returned by `setup`
    // and not yet released via `teardown`.
    let state = unsafe { &*(handle.cast::<ShellState>()) };
    // An empty payload arrives as null/0 and never dereferences the
    // pointer.
    let payload: &[u8] = if in_len == 0 || in_data.is_null() {
        &[]
    } else {
        // SAFETY: the host contract delivers `in_data` valid for `in_len`
        // readable bytes.
        unsafe { fr_host_link::read_host_slice(in_data, in_len) }
    };
    let reply = match dispatch(&state.shared, method, payload) {
        Ok(reply) => reply,
        Err(message) => {
            let body = serde_json::json!({ "error": message }).to_string();
            // SAFETY: host buffer contract.
            let _ = unsafe { write_out(body.as_bytes(), out, cap, out_len) };
            return STATUS_FAILED;
        }
    };
    // SAFETY: host buffer contract.
    if unsafe { write_out(&reply, out, cap, out_len) } {
        STATUS_OK
    } else {
        STATUS_CAPACITY
    }
}

unsafe extern "C" fn teardown(handle: *mut std::os::raw::c_void) {
    if handle.is_null() {
        return;
    }
    // SAFETY: the handle was produced by `setup` and torn down exactly once.
    let state = unsafe { Box::from_raw(handle.cast::<ShellState>()) };
    // Quiesce: stop accepting work, stop and join the watch thread, then
    // wait out any in-flight operation so nothing publishes after disposal.
    state.shared.closed.store(true, Ordering::SeqCst);
    let watch = state
        .shared
        .watch
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .take();
    if let Some((stop, handle)) = watch {
        stop.store(true, Ordering::SeqCst);
        let _joined = handle.join();
    }
    let _drain = state
        .shared
        .operations
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
}

const unsafe extern "C" fn on_event(
    _handle: *mut std::os::raw::c_void,
    _event: u32,
    _mode: u32,
    _in_data: *const u8,
    _in_len: usize,
    _next_available: u32,
    _out: *mut u8,
    _cap: usize,
    _out_len: *mut usize,
) -> i32 {
    // No listeners are declared; the descriptor's listen map stays empty,
    // so the host never routes events here.
    STATUS_FAILED
}

const unsafe extern "C" fn on_next(
    _handle: *mut std::os::raw::c_void,
    _event: u32,
    _chain_status: i32,
    _data: *const u8,
    _len: usize,
    _out: *mut u8,
    _cap: usize,
    _out_len: *mut usize,
) -> i32 {
    // No waterfall is declared (the CPS continuation never arrives).
    STATUS_FAILED
}

mod export;

#[cfg(test)]
mod tests;
