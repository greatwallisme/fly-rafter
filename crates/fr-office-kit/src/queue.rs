// Rust guideline compliant 2026-12-30
//! Bounded source admission, shared content conversion, and caller-owned
//! output delivery (dsh `office-kit/src/queue.ts` 1:1).

use std::collections::{HashMap, HashSet, VecDeque};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex, MutexGuard};

use sha2::{Digest, Sha256};

use crate::config::Config;
use crate::error::{OfficeKitError, OfficeKitErrorCode, WireError};
use crate::fs_seam::{FsFailure, FsSeam};
use crate::types::{
    OfficeKitPriority, OfficeOperation, OfficeOperationOutput, OfficeSource, StoredOutput,
};

/// The conversion callback: runs one admitted conversion and settles
/// after scratch cleanup.
pub trait Convert: Send + Sync {
    /// Executes one operation over the admitted source bytes.
    ///
    /// # Errors
    ///
    /// The classified conversion failure.
    fn convert(
        &self,
        bytes: &[u8],
        extension: &str,
        operation: &OfficeOperation,
        cancelled: &AtomicBool,
    ) -> Result<OfficeOperationOutput, OfficeKitError>;
}

/// One admitted queue request.
#[derive(Debug, Clone)]
pub struct QueueRequest {
    /// Input extension word.
    pub extension: String,
    /// Scheduling priority.
    pub priority: OfficeKitPriority,
    /// Authorized source descriptor.
    pub source: OfficeSource,
    /// The operation.
    pub operation: OfficeOperation,
}

/// One job shared by the readers of one source alias.
struct Job {
    result: Mutex<Option<Result<StoredOutput, WireError>>>,
    condvar: Condvar,
}

impl Job {
    const fn new() -> Self {
        Self {
            result: Mutex::new(None),
            condvar: Condvar::new(),
        }
    }

    fn settle(&self, result: Result<StoredOutput, WireError>) {
        let mut slot = lock(&self.result);
        if slot.is_none() {
            *slot = Some(result);
        }
        drop(slot);
        self.condvar.notify_all();
    }

    fn wait(&self) -> Result<StoredOutput, WireError> {
        let mut slot = lock(&self.result);
        loop {
            if let Some(result) = slot.as_ref() {
                return result.clone();
            }
            slot = self
                .condvar
                .wait(slot)
                .unwrap_or_else(std::sync::PoisonError::into_inner);
        }
    }
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

/// One waiting admission ticket.
struct Ticket {
    id: u64,
    priority: OfficeKitPriority,
    reservation: u64,
}

struct QueueState {
    ready: VecDeque<(String, StoredOutput)>,
    aliases: VecDeque<(String, String)>,
    inflight_sources: HashMap<String, Arc<Job>>,
    inflight_digests: HashMap<String, Arc<Job>>,
    waiting: Vec<Ticket>,
    running: u64,
    background: u64,
    source_bytes: u64,
    readers: u64,
    cached_bytes: u64,
    disposed: bool,
    next_ticket: u64,
}

impl QueueState {
    fn ready_get(&mut self, key: &str) -> Option<StoredOutput> {
        let position = self.ready.iter().position(|(cached, _)| cached == key)?;
        let entry = self.ready.remove(position)?;
        let output = entry.1.copy();
        self.ready.push_back(entry);
        Some(output)
    }

    fn alias_get(&mut self, alias: &str) -> Option<StoredOutput> {
        let position = self.aliases.iter().position(|(key, _)| key == alias)?;
        let entry = self.aliases.remove(position)?;
        let key = entry.1.clone();
        self.aliases.push_back(entry);
        self.ready_get(&key)
    }

    fn alias_set(&mut self, alias: &str, key: &str, max_entries: u64) {
        if let Some(position) = self.aliases.iter().position(|(name, _)| name == alias) {
            self.aliases.remove(position);
        }
        self.aliases.push_back((alias.to_owned(), key.to_owned()));
        let max_entries = usize::try_from(max_entries).unwrap_or(usize::MAX);
        while self.aliases.len() > max_entries {
            self.aliases.pop_front();
        }
    }

    fn retain(&mut self, result: StoredOutput, config: &Config) {
        let bytes = result.output.bytes();
        if bytes > config.max_cached_bytes {
            return;
        }
        let max_entries = usize::try_from(config.max_cached_entries).unwrap_or(usize::MAX);
        while self.ready.len() >= max_entries
            || self.cached_bytes.saturating_add(bytes) > config.max_cached_bytes
        {
            let Some((key, oldest)) = self.ready.pop_front() else {
                break;
            };
            self.cached_bytes = self.cached_bytes.saturating_sub(oldest.output.bytes());
            self.aliases.retain(|(_, digest)| digest != &key);
        }
        self.cached_bytes = self.cached_bytes.saturating_add(bytes);
        self.ready.push_back((result.cache_key.clone(), result));
    }

    fn eligible_ticket(&self, config: &Config) -> Option<u64> {
        let foreground_waiting = self
            .waiting
            .iter()
            .any(|ticket| ticket.priority == OfficeKitPriority::Foreground);
        let background_limit = config
            .max_background_conversions
            .min(config.max_concurrent_conversions.saturating_sub(1).max(1));
        for ticket in &self.waiting {
            if foreground_waiting && ticket.priority != OfficeKitPriority::Foreground {
                continue;
            }
            if self.running >= config.max_concurrent_conversions {
                continue;
            }
            if self.source_bytes.saturating_add(ticket.reservation) > config.max_source_bytes {
                continue;
            }
            if ticket.priority == OfficeKitPriority::Background
                && self.background >= background_limit
            {
                continue;
            }
            return Some(ticket.id);
        }
        None
    }
}

/// Outcome of the content-addressed digest lookup.
enum DigestLookup {
    Cached(StoredOutput),
    Joined(Arc<Job>),
    Owner,
}

/// The conversion queue over one provider lifetime.
pub struct Queue {
    config: Config,
    generation: String,
    converter: Arc<dyn Convert>,
    state: Mutex<QueueState>,
    condvar: Condvar,
    cancelled: Arc<AtomicBool>,
}

impl std::fmt::Debug for Queue {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Queue")
            .field("generation", &self.generation)
            .finish_non_exhaustive()
    }
}

impl Queue {
    /// Builds the queue for one provider lifetime.
    #[must_use]
    pub fn new(config: Config, generation: String, converter: Arc<dyn Convert>) -> Self {
        Self {
            config,
            generation,
            converter,
            state: Mutex::new(QueueState {
                ready: VecDeque::new(),
                aliases: VecDeque::new(),
                inflight_sources: HashMap::new(),
                inflight_digests: HashMap::new(),
                waiting: Vec::new(),
                running: 0,
                background: 0,
                source_bytes: 0,
                readers: 0,
                cached_bytes: 0,
                disposed: false,
                next_ticket: 0,
            }),
            condvar: Condvar::new(),
            cancelled: Arc::new(AtomicBool::new(false)),
        }
    }

    /// Cancels all work and clears retained outputs.
    pub fn dispose(&self) {
        let jobs: Vec<Arc<Job>> = {
            let mut state = lock(&self.state);
            state.disposed = true;
            self.cancelled.store(true, Ordering::SeqCst);
            let mut seen = HashSet::new();
            let mut jobs = Vec::new();
            for job in state
                .inflight_sources
                .values()
                .chain(state.inflight_digests.values())
            {
                if seen.insert(Arc::as_ptr(job) as usize) {
                    jobs.push(Arc::clone(job));
                }
            }
            state.ready.clear();
            state.aliases.clear();
            state.cached_bytes = 0;
            drop(state);
            self.condvar.notify_all();
            jobs
        };
        for job in jobs {
            job.settle(Err(WireError::office(&OfficeKitError::unavailable(
                "The document converter is unavailable.",
            ))));
        }
    }

    fn cached_alias(&self, source_alias: &str) -> Result<Option<StoredOutput>, WireError> {
        let mut state = lock(&self.state);
        if state.disposed {
            return Err(
                OfficeKitError::unavailable("The document converter is unavailable.").into(),
            );
        }
        Ok(state.alias_get(source_alias))
    }

    fn admit_reader(&self, priority: OfficeKitPriority) -> Result<(), WireError> {
        let mut state = lock(&self.state);
        if state.disposed {
            return Err(
                OfficeKitError::unavailable("The document converter is unavailable.").into(),
            );
        }
        let limit = if priority == OfficeKitPriority::Background {
            self.config.max_readers.saturating_sub(1)
        } else {
            self.config.max_readers
        };
        if state.readers >= limit {
            return Err(OfficeKitError::busy(
                "The document converter has reached its admission limit.",
            )
            .into());
        }
        if priority == OfficeKitPriority::Background && self.config.max_background_conversions == 0
        {
            return Err(OfficeKitError::busy(
                "The document converter has reached its admission limit.",
            )
            .into());
        }
        state.readers += 1;
        drop(state);
        Ok(())
    }

    fn join_job(&self, source_alias: &str) -> Result<(Arc<Job>, bool), WireError> {
        let mut state = lock(&self.state);
        if state.disposed {
            return Err(
                OfficeKitError::unavailable("The document converter is unavailable.").into(),
            );
        }
        let existing = state.inflight_sources.get(source_alias).cloned();
        let result = existing.map_or_else(
            || {
                let job = Arc::new(Job::new());
                state
                    .inflight_sources
                    .insert(source_alias.to_owned(), Arc::clone(&job));
                (job, true)
            },
            |job| (job, false),
        );
        drop(state);
        Ok(result)
    }

    fn digest_cache_key(
        &self,
        request: &QueueRequest,
        operation_json: &str,
        bytes: &[u8],
    ) -> String {
        let mut hasher = Sha256::new();
        hasher.update(request.extension.as_bytes());
        hasher.update([0]);
        hasher.update(operation_json.as_bytes());
        hasher.update([0]);
        hasher.update(bytes);
        let digest = format!("{:x}", hasher.finalize());
        format!("{}:{digest}", self.generation)
    }

    fn lookup_digest(
        &self,
        job: &Arc<Job>,
        source_alias: &str,
        cache_key: &str,
    ) -> Result<DigestLookup, WireError> {
        let mut state = lock(&self.state);
        if state.disposed {
            let error = WireError::office(&OfficeKitError::unavailable(
                "The document converter is unavailable.",
            ));
            drop(state);
            return Err(error);
        }
        if let Some(cached) = state.ready_get(cache_key) {
            drop(state);
            self.finish_ok(job, source_alias, cached.clone());
            return Ok(DigestLookup::Cached(cached));
        }
        let existing = state.inflight_digests.get(cache_key).cloned();
        if let Some(existing) = existing
            && !Arc::ptr_eq(&existing, job)
        {
            return Ok(DigestLookup::Joined(existing));
        }
        state
            .inflight_digests
            .insert(cache_key.to_owned(), Arc::clone(job));
        drop(state);
        Ok(DigestLookup::Owner)
    }

    /// Admits one request and returns an independent output copy.
    ///
    /// # Errors
    ///
    /// The classified conversion failure or a pass-through filesystem
    /// failure.
    pub fn read(&self, request: &QueueRequest, fs: &dyn FsSeam) -> Result<StoredOutput, WireError> {
        if request
            .source
            .bytes
            .is_some_and(|bytes| bytes > self.config.max_input_bytes)
        {
            return Err(OfficeKitError::new(
                OfficeKitErrorCode::InputTooLarge,
                "The Office source exceeds maxInputBytes.",
            )
            .into());
        }
        let operation_json = serde_json::to_string(&request.operation).map_err(|error| {
            WireError::office(&OfficeKitError::new(
                OfficeKitErrorCode::Failed,
                format!("operation encode failed: {error}"),
            ))
        })?;
        let source_alias = serde_json::to_string(&(
            &request.source.key,
            &request.source.version,
            &request.extension,
            &operation_json,
        ))
        .unwrap_or_default();
        if let Some(cached) = self.cached_alias(&source_alias)? {
            return Ok(cached);
        }
        self.admit_reader(request.priority)?;
        let _reader_guard = ReaderGuard { queue: self };
        let (job, created) = self.join_job(&source_alias)?;
        if !created {
            return job.wait();
        }
        let reservation = request
            .source
            .bytes
            .unwrap_or(self.config.max_input_bytes)
            .max(1);
        if let Err(error) = self.acquire(request.priority, reservation) {
            self.finish_failed(&job, &source_alias, &error);
            return Err(error);
        }
        let slot_guard = SlotGuard {
            queue: self,
            reservation,
            background: request.priority == OfficeKitPriority::Background,
        };
        let bytes = match read_source(fs, &request.source, reservation) {
            Ok(bytes) => bytes,
            Err(error) => {
                self.finish_failed(&job, &source_alias, &error);
                return Err(error);
            }
        };
        let cache_key = self.digest_cache_key(request, &operation_json, &bytes);
        match self.lookup_digest(&job, &source_alias, &cache_key)? {
            DigestLookup::Cached(cached) => return Ok(cached),
            DigestLookup::Joined(existing) => {
                drop(slot_guard);
                let result = existing.wait();
                match result {
                    Ok(stored) => {
                        let copy = stored.copy();
                        self.finish_ok(&job, &source_alias, copy.clone());
                        return Ok(copy);
                    }
                    Err(error) => {
                        self.finish_failed(&job, &source_alias, &error);
                        return Err(error);
                    }
                }
            }
            DigestLookup::Owner => {}
        }
        self.convert_and_retain(&job, &source_alias, cache_key, &bytes, request)
    }

    fn convert_and_retain(
        &self,
        job: &Arc<Job>,
        source_alias: &str,
        cache_key: String,
        bytes: &[u8],
        request: &QueueRequest,
    ) -> Result<StoredOutput, WireError> {
        let converted = self.converter.convert(
            bytes,
            &request.extension,
            &request.operation,
            &self.cancelled,
        );
        {
            let mut state = lock(&self.state);
            if state
                .inflight_digests
                .get(&cache_key)
                .is_some_and(|current| Arc::ptr_eq(current, job))
            {
                state.inflight_digests.remove(&cache_key);
            }
        }
        match converted {
            Ok(output) => {
                let stored = StoredOutput {
                    output,
                    cache_key,
                    generation: self.generation.clone(),
                };
                {
                    let mut state = lock(&self.state);
                    if state.disposed {
                        let error = WireError::office(&OfficeKitError::unavailable(
                            "The document converter is unavailable.",
                        ));
                        drop(state);
                        self.finish_failed(job, source_alias, &error);
                        return Err(error);
                    }
                    state.retain(stored.clone(), &self.config);
                }
                let copy = stored.copy();
                self.finish_ok(job, source_alias, copy.clone());
                Ok(copy)
            }
            Err(error) => {
                let wire = WireError::office(&error);
                self.finish_failed(job, source_alias, &wire);
                Err(wire)
            }
        }
    }

    fn acquire(&self, priority: OfficeKitPriority, reservation: u64) -> Result<(), WireError> {
        let mut state = lock(&self.state);
        if state.disposed {
            return Err(
                OfficeKitError::unavailable("The document converter is unavailable.").into(),
            );
        }
        let max_queued = usize::try_from(self.config.max_queued_jobs).unwrap_or(usize::MAX);
        if state.waiting.len() >= max_queued {
            if priority == OfficeKitPriority::Foreground
                && let Some(position) = state
                    .waiting
                    .iter()
                    .position(|ticket| ticket.priority == OfficeKitPriority::Background)
            {
                state.waiting.remove(position);
                // Wake the evicted waiter so it observes its eviction.
                self.condvar.notify_all();
            } else {
                return Err(OfficeKitError::busy(
                    "The document converter has reached its admission limit.",
                )
                .into());
            }
        }
        let id = state.next_ticket;
        state.next_ticket += 1;
        state.waiting.push(Ticket {
            id,
            priority,
            reservation,
        });
        loop {
            let position = state.waiting.iter().position(|ticket| ticket.id == id);
            let Some(position) = position else {
                return Err(OfficeKitError::busy(
                    "The document converter has reached its admission limit.",
                )
                .into());
            };
            if state.disposed {
                state.waiting.remove(position);
                return Err(
                    OfficeKitError::unavailable("The document converter is unavailable.").into(),
                );
            }
            if state.eligible_ticket(&self.config) == Some(id) {
                state.waiting.remove(position);
                state.running += 1;
                if priority == OfficeKitPriority::Background {
                    state.background += 1;
                }
                state.source_bytes = state.source_bytes.saturating_add(reservation);
                return Ok(());
            }
            state = self
                .condvar
                .wait(state)
                .unwrap_or_else(std::sync::PoisonError::into_inner);
        }
    }

    fn release(&self, reservation: u64, background: bool) {
        let mut state = lock(&self.state);
        state.running = state.running.saturating_sub(1);
        if background {
            state.background = state.background.saturating_sub(1);
        }
        state.source_bytes = state.source_bytes.saturating_sub(reservation);
        drop(state);
        self.condvar.notify_all();
    }

    fn finish_failed(&self, job: &Job, source_alias: &str, error: &WireError) {
        {
            let mut state = lock(&self.state);
            if state
                .inflight_sources
                .get(source_alias)
                .is_some_and(|current| std::ptr::eq(Arc::as_ptr(current), job))
            {
                state.inflight_sources.remove(source_alias);
            }
        }
        job.settle(Err(error.clone()));
    }

    fn finish_ok(&self, job: &Job, source_alias: &str, result: StoredOutput) {
        {
            let mut state = lock(&self.state);
            if state
                .inflight_sources
                .get(source_alias)
                .is_some_and(|current| std::ptr::eq(Arc::as_ptr(current), job))
            {
                state.inflight_sources.remove(source_alias);
            }
            if state.ready.iter().any(|(key, _)| key == &result.cache_key) {
                state.alias_set(
                    source_alias,
                    &result.cache_key,
                    self.config.max_source_entries,
                );
            }
        }
        job.settle(Ok(result));
    }
}

/// Decrements the outstanding reader count on every return path.
struct ReaderGuard<'a> {
    queue: &'a Queue,
}

impl Drop for ReaderGuard<'_> {
    fn drop(&mut self) {
        let mut state = lock(&self.queue.state);
        state.readers = state.readers.saturating_sub(1);
        drop(state);
        self.queue.condvar.notify_all();
    }
}

/// Releases the admission slot on every return path.
struct SlotGuard<'a> {
    queue: &'a Queue,
    reservation: u64,
    background: bool,
}

impl Drop for SlotGuard<'_> {
    fn drop(&mut self) {
        self.queue.release(self.reservation, self.background);
    }
}

/// Reads the authorized source with version assertions before and after
/// the bounded read (dsh `officeSource.read`).
fn read_source(
    fs: &dyn FsSeam,
    source: &OfficeSource,
    max_bytes: u64,
) -> Result<Vec<u8>, WireError> {
    let fs_error = |failure: FsFailure| WireError::fs(failure.code, failure.message);
    let target = fs
        .resolve(&source.path, source.cwd.as_deref())
        .map_err(fs_error)?;
    let assert_unchanged = |fs: &dyn FsSeam| -> Result<(), WireError> {
        let info = fs.stat(&target).map_err(fs_error)?;
        match info {
            Some(info) if info.kind == "file" && info.version == source.version => Ok(()),
            _ => Err(OfficeKitError::source_changed("The source changed.").into()),
        }
    };
    assert_unchanged(fs)?;
    let bytes = match fs.read_bytes(&target, max_bytes) {
        Ok(bytes) => bytes,
        Err(failure) if failure.code == "FS_TOO_LARGE" => {
            return Err(OfficeKitError::new(
                OfficeKitErrorCode::InputTooLarge,
                "The source exceeds the reserved byte capacity.",
            )
            .into());
        }
        Err(failure) => return Err(fs_error(failure)),
    };
    assert_unchanged(fs)?;
    if u64::try_from(bytes.len()).unwrap_or(u64::MAX) > max_bytes {
        return Err(OfficeKitError::new(
            OfficeKitErrorCode::InputTooLarge,
            "The source exceeds its reserved read capacity.",
        )
        .into());
    }
    Ok(bytes)
}
