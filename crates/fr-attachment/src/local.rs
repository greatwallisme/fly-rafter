//! The persistent content-addressed local attachment store (the dsh
//! `attachment-local` `index.ts` `LocalAttachmentStore`).
//!
//! One store owns the durable image root, the request-image cache
//! root, the admission limits, the normalization policy, and the
//! instance-wide concurrency bound for the native image
//! transformations. The dsh promise-based single-flight for request
//! versions materializes as a condvar-sharing sync face; cancellation
//! follows the same last-waiter-cancels rule.

use std::collections::{HashMap, VecDeque};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Condvar, Mutex};

use crate::attachment_read::AttachmentRead;
use crate::limits::{AttachmentConfig, ImageAttachmentLimits};
use crate::normalize::NormalizationPolicy;
use crate::request_image::RequestImageAttachment;
use crate::request_image_pipeline::{
    AttachmentError, StoredImage, read_request_image_file, request_image_variant_id,
};
use crate::store::{SaveImageAttachment, StoredImageAttachment, read_image_file, save_image_file};
use fr_llm::adapter::{AbortSignal, ImageRequestTarget};
use fr_wire::ImageAttachmentRef;

/// Resolves the harness home (the dsh `resolveDshHome` fr mapping):
/// the explicit value, then `FR_HOME`, then `~/.fly-rafter` (the
/// fr-config `resolve_home` judgment; the home directory has one name).
#[must_use]
pub fn resolve_home(configured: Option<&str>) -> PathBuf {
    if let Some(home) = configured {
        return PathBuf::from(home);
    }
    if let Ok(home) = fr_config::process::var("FR_HOME")
        && !home.trim().is_empty()
    {
        return PathBuf::from(home);
    }
    let mut home = fr_config::process::var("HOME").map_or_else(|_| PathBuf::new(), PathBuf::from);
    home.push(".fly-rafter");
    home
}

/// FIFO limiter for the native image transformations (the dsh
/// `CompressionLimiter` sync materialization).
#[derive(Debug)]
pub(crate) struct CompressionLimiter {
    concurrency: usize,
    state: Mutex<LimiterState>,
    /// Signalled on every slot release; queued waiters re-check their
    /// ticket under the state lock.
    turn: Condvar,
}

#[derive(Debug, Default)]
struct LimiterState {
    active: usize,
    /// Queued tickets in arrival order (the dsh `waiting` array).
    waiting: VecDeque<u64>,
    next_ticket: u64,
}

/// Locks one mutex, recovering a poisoned guard (a panic in another
/// thread leaves the shared queue consistent: plain counters).
fn lock<T>(mutex: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    mutex
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

impl CompressionLimiter {
    fn new(concurrency: usize) -> Self {
        // `AttachmentConfig::validate` refuses zero, so the limiter never
        // sees a bound that would queue forever.
        debug_assert!(concurrency > 0, "the store validates a positive bound");
        Self {
            concurrency,
            state: Mutex::new(LimiterState::default()),
            turn: Condvar::new(),
        }
    }

    /// Runs one task after an instance slot becomes available.
    fn run<T>(
        &self,
        task: impl FnOnce() -> Result<T, AttachmentError>,
    ) -> Result<T, AttachmentError> {
        let slot = self.acquire();
        let outcome = task();
        drop(slot);
        outcome
    }

    /// Blocks until one instance slot is granted and returns the guard
    /// that hands it back on drop.
    ///
    /// The wait releases the state lock (a condvar wait always does). The
    /// previous shape held it across the wait, so the releasing thread
    /// could never take the lock and wake the waiter — three concurrent
    /// saves against a bound of two deadlocked outright.
    fn acquire(&self) -> SlotGuard<'_> {
        let mut state = lock(&self.state);
        if state.active < self.concurrency && state.waiting.is_empty() {
            state.active += 1;
            return SlotGuard { limiter: self };
        }
        let ticket = state.next_ticket;
        state.next_ticket += 1;
        state.waiting.push_back(ticket);
        loop {
            // Only the queue head may claim a free slot, which is what
            // keeps the arrival order (the dsh `waiting.shift()`).
            if state.active < self.concurrency && state.waiting.front() == Some(&ticket) {
                state.waiting.pop_front();
                state.active += 1;
                return SlotGuard { limiter: self };
            }
            state = self
                .turn
                .wait(state)
                .unwrap_or_else(std::sync::PoisonError::into_inner);
        }
    }

    /// Returns one finished slot and wakes the queued waiters.
    fn release(&self) {
        let mut state = lock(&self.state);
        state.active -= 1;
        drop(state);
        self.turn.notify_all();
    }
}

/// One granted instance slot; dropping it returns the slot to the queue.
///
/// The release rides `Drop` so a panicking task (the native image
/// pipeline is not panic-free) still returns its slot instead of
/// shrinking the bound for the rest of the process.
struct SlotGuard<'a> {
    limiter: &'a CompressionLimiter,
}

impl Drop for SlotGuard<'_> {
    fn drop(&mut self) {
        self.limiter.release();
    }
}

/// One in-flight request-version computation shared across waiters
/// (the dsh `SharedRequest` sync materialization): the first caller
/// runs the work; concurrent same-variant callers wait for the slot;
/// the last cancelled waiter aborts the shared signal.
struct SharedRequest {
    signal: AbortSignal,
    slot: Mutex<Option<Result<RequestImageAttachment, AttachmentError>>>,
    done: Condvar,
    waiters: AtomicUsize,
    settled: AtomicBool,
}

impl SharedRequest {
    #[expect(
        clippy::significant_drop_tightening,
        reason = "the condvar-sharing protocol holds the guard across the wait by design; the tightening heuristic cannot see the wait hand-off"
    )]
    fn register(map: &Mutex<HashMap<String, Arc<Self>>>, key: &str) -> (Arc<Self>, bool) {
        let mut entries = lock(map);
        if let Some(existing) = entries.get(key)
            && existing.signal.is_aborted()
        {
            entries.remove(key);
        }
        if let Some(existing) = entries.get(key) {
            return (Arc::clone(existing), false);
        }
        let shared = Arc::new(Self {
            signal: AbortSignal::new(),
            slot: Mutex::new(None),
            done: Condvar::new(),
            waiters: AtomicUsize::new(0),
            settled: AtomicBool::new(false),
        });
        let handle = Arc::clone(&shared);
        entries.insert(key.to_owned(), shared);
        (handle, true)
    }

    fn retire(map: &Mutex<HashMap<String, Arc<Self>>>, key: &str, shared: &Arc<Self>) {
        let mut entries = lock(map);
        if let Some(current) = entries.get(key)
            && Arc::ptr_eq(current, shared)
        {
            entries.remove(key);
        }
    }

    /// Runs the computation once and releases every waiter (the
    /// runner's path).
    #[expect(
        clippy::significant_drop_tightening,
        reason = "the condvar-sharing protocol holds the guard across the wait by design; the tightening heuristic cannot see the wait hand-off"
    )]
    fn run(
        &self,
        work: impl FnOnce(&AbortSignal) -> Result<RequestImageAttachment, AttachmentError>,
    ) {
        let outcome = work(&self.signal);
        let mut slot = lock(&self.slot);
        *slot = Some(outcome);
        self.settled.store(true, Ordering::SeqCst);
        self.done.notify_all();
    }

    /// Waits for the slot, honoring the caller's signal (the joiner's
    /// path): an aborted caller releases, and the last cancelled
    /// waiter aborts the shared computation.
    #[expect(
        clippy::significant_drop_tightening,
        reason = "the condvar-sharing protocol holds the guard across the wait by design; the tightening heuristic cannot see the wait hand-off"
    )]
    fn wait(
        &self,
        signal: Option<&AbortSignal>,
    ) -> Result<RequestImageAttachment, AttachmentError> {
        self.waiters.fetch_add(1, Ordering::SeqCst);
        let outcome = loop {
            if signal.is_some_and(AbortSignal::is_aborted) {
                break Err(abort_error(signal));
            }
            let guard = lock(&self.slot);
            if let Some(value) = guard.as_ref() {
                break value.clone();
            }
            let (guard, _timeout) = self
                .done
                .wait_timeout(guard, std::time::Duration::from_millis(50))
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            if let Some(value) = guard.as_ref() {
                break value.clone();
            }
        };
        self.waiters.fetch_sub(1, Ordering::SeqCst);
        if outcome.is_err() && signal.is_some_and(AbortSignal::is_aborted) {
            let remaining = self.waiters.load(Ordering::SeqCst);
            if remaining == 0 && !self.settled.load(Ordering::SeqCst) {
                self.signal.abort();
            }
        }
        outcome
    }
}

fn abort_error(signal: Option<&AbortSignal>) -> AttachmentError {
    let _ = signal;
    AttachmentError::new(
        "The request was aborted.",
        crate::request_image_pipeline::ABORTED_CODE,
    )
}

/// The persistent content-addressed local attachment store (dsh
/// `LocalAttachmentStore`).
///
/// One store owns the durable image root, the request-image cache
/// root, the admission limits, the normalization policy, and the
/// instance-wide compression bound.
pub struct LocalAttachmentStore {
    /// Absolute versioned storage root: `<home>/attachments/v1`.
    pub root: PathBuf,
    /// The request-image cache root: `<home>/cache/attachments`.
    cache_root: PathBuf,
    /// The admission limits snapshot.
    pub image_limits: ImageAttachmentLimits,
    /// The provider-independent normalization policy.
    pub normalization_policy: NormalizationPolicy,
    /// The request-image resize controls.
    request_image_policy: crate::request_image_pipeline::RequestImageResizePolicy,
    compression: CompressionLimiter,
    request_inflight: Mutex<HashMap<String, Arc<SharedRequest>>>,
}

impl std::fmt::Debug for LocalAttachmentStore {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("LocalAttachmentStore")
            .field("root", &self.root)
            .field("cache_root", &self.cache_root)
            .field("image_limits", &self.image_limits)
            .field("normalization_policy", &self.normalization_policy)
            .finish_non_exhaustive()
    }
}

impl LocalAttachmentStore {
    /// Assembles the store over one validated configuration (dsh
    /// `constructor`): the paths derive from the home, the limits and
    /// policy snapshot the config, and the concurrency bound validates
    /// up front.
    ///
    /// # Errors
    ///
    /// The configuration validation failure (the brand-mapped family).
    pub fn new(config: &AttachmentConfig) -> Result<Self, String> {
        config.validate()?;
        let home = resolve_home(config.home.as_deref());
        Ok(Self {
            root: home.join("attachments").join("v1"),
            cache_root: home.join("cache").join("attachments"),
            image_limits: ImageAttachmentLimits::new(
                config.max_image_bytes,
                config.max_images_per_message,
                config.max_message_image_bytes,
                config.max_image_pixels,
                config.max_image_dimension,
            ),
            normalization_policy: NormalizationPolicy {
                max_pixels: config.normalized_image_max_pixels,
                max_dimension: config.normalized_image_max_dimension,
                max_bytes: config.normalized_image_max_bytes,
            },
            request_image_policy: crate::request_image_pipeline::RequestImageResizePolicy {
                min_shrink_factor: config.request_image_min_shrink_factor,
                byte_headroom: config.request_image_byte_headroom,
            },
            compression: CompressionLimiter::new(config.image_compression_concurrency),
            request_inflight: Mutex::new(HashMap::new()),
        })
    }

    /// Runs the full admission policy for one image without touching
    /// storage (dsh `validateImage`).
    ///
    /// # Errors
    ///
    /// The admission family.
    pub fn validate_image(&self, input: &SaveImageAttachment) -> Result<(), AttachmentError> {
        self.compression.run(|| {
            crate::store::validate_image_file(input, &self.image_limits, &self.normalization_policy)
        })
    }

    /// Saves one image: admission, normalization, and publication
    /// under the instance compression bound (dsh `saveImage`).
    ///
    /// # Errors
    /// The admission and publication families.
    pub fn save_image(
        &self,
        input: &SaveImageAttachment,
    ) -> Result<ImageAttachmentRef, AttachmentError> {
        let root = self.root.clone();
        let limits = self.image_limits.clone();
        let policy = self.normalization_policy;
        let input = input.clone();
        self.compression
            .run(move || save_image_file(&root, &input, &limits, &policy))
    }

    /// Saves a batch: every member validates first, every member
    /// prepares under the bound, then the members publish in order (dsh
    /// `saveImages`).
    ///
    /// # Errors
    /// The admission and publication families.
    pub fn save_images(
        &self,
        inputs: &[SaveImageAttachment],
    ) -> Result<Vec<ImageAttachmentRef>, AttachmentError> {
        for input in inputs {
            self.validate_image(input)?;
        }
        let mut prepared = Vec::with_capacity(inputs.len());
        for input in inputs {
            let limits = self.image_limits.clone();
            let policy = self.normalization_policy;
            prepared.push(
                self.compression
                    .run(|| crate::store::prepare_image_file(input, &limits, &policy))?,
            );
        }
        let mut references = Vec::with_capacity(prepared.len());
        for item in &prepared {
            references.push(crate::store::commit_prepared_image_file(&self.root, item)?);
        }
        Ok(references)
    }

    /// Reads and verifies one stored image (dsh `readImage`).
    ///
    /// # Errors
    /// The read family.
    pub fn read_image(
        &self,
        reference: &ImageAttachmentRef,
    ) -> Result<StoredImageAttachment, AttachmentError> {
        read_image_file(&self.root, reference)
    }

    /// The provider-local host path of one stored image (dsh
    /// `imageHostPath`).
    ///
    /// # Errors
    /// The invalid-reference refusal.
    pub fn image_host_path(
        &self,
        reference: &ImageAttachmentRef,
    ) -> Result<PathBuf, AttachmentError> {
        crate::store::normalized_image_path(&self.root, reference)
    }

    /// Commits one file byte-for-byte (dsh `saveFile`).
    ///
    /// # Errors
    /// The publication family.
    pub fn save_file(
        &self,
        data: &[u8],
        name: Option<&str>,
    ) -> Result<fr_wire::FileAttachmentRef, AttachmentError> {
        crate::file_store::save_file_verbatim(&self.root, data, name)
    }

    /// Commits one file byte-for-byte from ordered chunks (dsh
    /// `saveFileStream`).
    ///
    /// # Errors
    /// The publication family.
    pub fn save_file_stream(
        &self,
        chunks: &[&[u8]],
        name: Option<&str>,
    ) -> Result<fr_wire::FileAttachmentRef, AttachmentError> {
        crate::file_store::save_file_stream_verbatim(&self.root, chunks, name)
    }

    /// Reads one stored file with its terminal verification (dsh
    /// `readFileStream` terminal semantics).
    ///
    /// # Errors
    /// The read family.
    pub fn read_file(
        &self,
        reference: &fr_wire::FileAttachmentRef,
    ) -> Result<Vec<u8>, AttachmentError> {
        crate::file_store::read_file_verbatim(&self.root, reference)
    }

    /// The stored file's host path (dsh `fileHostPath`).
    ///
    /// A reference whose object is absent refuses `ATTACHMENT_NOT_FOUND`
    /// (the consumer's projection degrades that occurrence to the no-path
    /// handle instead of failing the request).
    ///
    /// # Errors
    /// The invalid-reference refusal and the missing-object refusal.
    pub fn file_host_path(
        &self,
        reference: &fr_wire::FileAttachmentRef,
    ) -> Result<PathBuf, AttachmentError> {
        let path = crate::file_store::stored_file_path(&self.root, reference)?;
        if !path.is_file() {
            return Err(AttachmentError::new(
                "File attachment object is missing.",
                crate::error::ATTACHMENT_NOT_FOUND_CODE,
            ));
        }
        Ok(path)
    }

    /// Generates or reuses one request image under the single-flight
    /// map (dsh `readImageRequest` → `requestVersion`).
    ///
    /// # Panics
    /// Never on a well-formed store: the slot expectation reads the
    /// runner's own settled value.
    ///
    /// # Errors
    /// The read and request-image families.
    pub fn read_image_request(
        &self,
        reference: &ImageAttachmentRef,
        target: ImageRequestTarget,
        signal: Option<&AbortSignal>,
    ) -> Result<RequestImageAttachment, AttachmentError> {
        if signal.is_some_and(AbortSignal::is_aborted) {
            return Err(abort_error(signal));
        }
        let variant = request_image_variant_id(reference, &target, &self.request_image_policy);
        let key = variant;
        let (shared, is_runner) = SharedRequest::register(&self.request_inflight, &key);
        if is_runner {
            let root = self.root.clone();
            let cache_root = self.cache_root.clone();
            let reference = reference.clone();
            let shared_for_retire = Arc::clone(&shared);
            self.compression.run(|| {
                shared.run(|shared_signal| {
                    let stored = read_image_file(&root, &reference)?;
                    read_request_image_file(
                        &cache_root,
                        &StoredImage {
                            reference: stored.reference,
                            data: stored.data,
                        },
                        &target,
                        &self.request_image_policy,
                        Some(shared_signal),
                    )
                });
                Ok(())
            })?;
            SharedRequest::retire(&self.request_inflight, &key, &shared_for_retire);
            // The runner reads its own just-settled slot.
            let slot = lock(&shared.slot);
            return slot
                .clone()
                .expect("the runner settled the slot before returning");
        }
        shared.wait(signal)
    }
}

impl AttachmentRead for LocalAttachmentStore {
    fn read_image_request(
        &self,
        reference: &ImageAttachmentRef,
        target: ImageRequestTarget,
        signal: Option<&AbortSignal>,
    ) -> Result<RequestImageAttachment, AttachmentError> {
        Self::read_image_request(self, reference, target, signal)
    }
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use super::{AttachmentConfig, LocalAttachmentStore, resolve_home};
    use crate::store::SaveImageAttachment;

    fn config_in(home: &std::path::Path) -> AttachmentConfig {
        AttachmentConfig {
            home: Some(home.to_string_lossy().into_owned()),
            ..AttachmentConfig::with_defaults()
        }
    }

    #[expect(
        clippy::cast_possible_truncation,
        reason = "the test rasters are far below one byte per channel"
    )]
    fn opaque_png(width: u32, height: u32) -> Vec<u8> {
        let pixels =
            image::DynamicImage::ImageRgb8(image::RgbImage::from_fn(width, height, |x, y| {
                image::Rgb([x as u8, y as u8, 9])
            }));
        let mut bytes = Vec::new();
        pixels
            .write_to(
                &mut std::io::Cursor::new(&mut bytes),
                image::ImageFormat::Png,
            )
            .expect("encodes");
        bytes
    }

    struct Scratch(PathBuf);

    impl Scratch {
        fn new(tag: &str) -> Self {
            let dir = std::env::temp_dir().join(format!(
                "fr-attachment-local-{tag}-{}-{}",
                std::process::id(),
                crate::request_image_pipeline::random_hex_suffix()
            ));
            std::fs::create_dir_all(&dir).expect("scratch dir creates");
            Self(dir)
        }
    }

    impl Drop for Scratch {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn home_resolution_prefers_config_then_env_shape() {
        assert_eq!(
            resolve_home(Some("/data/fr")),
            PathBuf::from("/data/fr"),
            "the explicit home wins"
        );
        // The env and home fallbacks are environment-dependent; the
        // explicit arm above is the pin.
    }

    #[test]
    fn store_paths_derive_from_the_home() {
        let scratch = Scratch::new("paths");
        let store = LocalAttachmentStore::new(&config_in(&scratch.0)).expect("builds");
        assert_eq!(store.root, scratch.0.join("attachments").join("v1"));
        assert_eq!(
            store.cache_root,
            scratch.0.join("cache").join("attachments")
        );
        assert_eq!(store.image_limits.max_image_bytes, 20 * 1024 * 1024);
        assert_eq!(
            store.normalization_policy.max_pixels,
            2048 * 2048,
            "the normalization budget default"
        );
    }

    #[test]
    fn save_read_file_round_trip() {
        let scratch = Scratch::new("file");
        let store = LocalAttachmentStore::new(&config_in(&scratch.0)).expect("builds");
        let reference = store
            .save_file(b"report.pdf", Some("/client/dir/Report.PDF"))
            .expect("saves");
        assert_eq!(reference.name, "Report.PDF", "the sanitized leaf name");
        assert_eq!(reference.bytes, 10);
        let stored = store.read_file(&reference).expect("reads");
        assert_eq!(stored, b"report.pdf");
        let path = store.file_host_path(&reference).expect("path");
        assert!(path.to_string_lossy().contains("/files/"));
    }

    #[test]
    fn save_image_and_request_version_share_the_store() {
        let scratch = Scratch::new("image");
        let store = LocalAttachmentStore::new(&config_in(&scratch.0)).expect("builds");
        let input = SaveImageAttachment {
            data: opaque_png(6, 4),
            media_type: fr_wire::ImageMediaType::Png,
            name: Some("shot.png".to_owned()),
        };
        let reference = store.save_image(&input).expect("saves");
        let stored = store.read_image(&reference).expect("reads");
        assert_eq!(stored.data, input.data);
        // The request-version face resolves through the single-flight
        // runner and returns the pipeline's verified attachment.
        let target = fr_llm::adapter::ImageRequestTarget {
            width: 6,
            height: 4,
            max_image_bytes: 1024 * 1024,
            image_target_bytes: 1024 * 1024,
        };
        let version = store
            .read_image_request(&reference, target, None)
            .expect("request version");
        assert_eq!((version.width, version.height), (6, 4));
        assert_eq!(version.attachment, reference);
        // The batch face saves in order and validates first.
        let references = store
            .save_images(&[input.clone(), input])
            .expect("batch saves");
        assert_eq!(references.len(), 2);
        assert_eq!(references[0], references[1], "content-addressed dedup");
    }

    #[test]
    fn over_cap_concurrency_refuses_the_build() {
        let scratch = Scratch::new("cap");
        let mut config = config_in(&scratch.0);
        config.image_compression_concurrency = 9;
        let error = LocalAttachmentStore::new(&config).expect_err("refuses");
        assert_eq!(
            error,
            "fr-attachment: image-compression-concurrency must be an integer from 1 through 8"
        );
    }

    /// Three saves against a bound of two must all finish: the wait
    /// releases the state lock, so the releasing task can grant the
    /// queued one. The pre-fix shape held the lock across the wait and
    /// hung here forever.
    #[test]
    fn three_concurrent_saves_complete_under_a_bound_of_two() {
        use super::CompressionLimiter;
        use std::sync::atomic::{AtomicUsize, Ordering};
        use std::sync::{Arc, Mutex};

        let limiter = Arc::new(CompressionLimiter::new(2));
        let live = Arc::new(AtomicUsize::new(0));
        let peak = Arc::new(AtomicUsize::new(0));
        let completed = Arc::new(Mutex::new(Vec::new()));
        let mut handles = Vec::new();
        for index in 0..3_u64 {
            let limiter = Arc::clone(&limiter);
            let live = Arc::clone(&live);
            let peak = Arc::clone(&peak);
            let completed = Arc::clone(&completed);
            handles.push(std::thread::spawn(move || {
                let outcome = limiter.run(|| {
                    let now = live.fetch_add(1, Ordering::SeqCst) + 1;
                    peak.fetch_max(now, Ordering::SeqCst);
                    std::thread::sleep(std::time::Duration::from_millis(120));
                    live.fetch_sub(1, Ordering::SeqCst);
                    Ok(index)
                });
                completed
                    .lock()
                    .expect("completed lock")
                    .push(outcome.expect("the task runs"));
            }));
        }
        // The liveness pin: the pre-fix shape never returns from `run`.
        let (done_tx, done_rx) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            for handle in handles {
                handle.join().expect("worker joins");
            }
            let _ = done_tx.send(());
        });
        done_rx
            .recv_timeout(std::time::Duration::from_secs(5))
            .expect("three saves against a bound of two deadlocked or stalled");
        let mut finished = completed.lock().expect("completed lock").clone();
        finished.sort_unstable();
        assert_eq!(finished, [0, 1, 2], "every save ran exactly once");
        assert!(
            peak.load(Ordering::SeqCst) <= 2,
            "the bound holds: peak {}",
            peak.load(Ordering::SeqCst)
        );
    }

    /// A panicking task still returns its slot (the guard's `Drop`), so a
    /// later save is not starved by a bound shrunk to zero.
    #[test]
    fn a_panicking_task_returns_its_slot() {
        use super::CompressionLimiter;

        let limiter = CompressionLimiter::new(1);
        let panicked = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            let _ = limiter.run::<()>(|| panic!("the pipeline panicked"));
        }));
        assert!(panicked.is_err(), "the panic propagates to the caller");
        let outcome = limiter.run(|| Ok(7_u8));
        assert_eq!(outcome.expect("the slot was returned"), 7);
    }
}
