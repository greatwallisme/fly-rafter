// Rust guideline compliant 2027-01-02
//! Output collection and raw-pipe reading for the local subprocess service.
//!
//! The bounded tail-keep collector with private spill files (dsh
//! `subprocess-local/src/output.ts`) and the backpressured raw pipe channel
//! behind the streamed (`pipe`) disposition and `readStream`.

use std::io::Write;
#[cfg(unix)]
use std::os::unix::fs::PermissionsExt;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Condvar, Mutex, OnceLock};
use std::time::{Duration, Instant};

use crate::recover;
use crate::subprocess::SpillCap;

/// One captured stream: the (possibly truncated) text plus recovery info
/// (dsh `CollectedOutput`).
#[derive(Debug, Clone, Default, serde::Serialize, serde::Deserialize)]
pub struct CollectedOutput {
    /// Collected text — the tail of the stream when truncated.
    pub text: String,
    /// True when bytes were dropped from `text`.
    pub truncated: bool,
    /// Path to a file holding the complete stream, when truncated and
    /// available.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub spill_path: Option<String>,
}

/// One incremental read from a collected stream (dsh
/// `SubprocessOutputRead`).
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct OutputRead {
    /// Stream text from the requested offset (the whole retained tail
    /// when lossy).
    pub text: String,
    /// Whole-stream offset to resume from.
    pub next_offset: u64,
    /// True when the requested offset slid out of the in-memory tail
    /// window.
    pub lossy: bool,
    /// Path to the full-stream spill file, when one remains intact.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub spill_path: Option<String>,
}

/// The private spill directory's exit cleanup needs the same cell the
/// accessor fills, so it lives at module scope rather than inside the
/// function body.
static PRIVATE_SPILL_DIR: OnceLock<String> = OnceLock::new();

/// The per-process private spill directory (dsh `privateSpillDir`):
/// created once per process, never recreated; a cleaner removing it while
/// empty only degrades the next spill to the in-memory tail.
fn private_spill_dir() -> &'static str {
    PRIVATE_SPILL_DIR.get_or_init(|| {
        let base = std::env::temp_dir();
        let candidate = loop {
            let suffix = uuid::Uuid::new_v4().simple().to_string()[..12].to_owned();
            let path: PathBuf = base.join(format!("fr-subprocess-{suffix}"));
            match std::fs::create_dir(&path) {
                Ok(()) => break path,
                Err(_) if base.is_dir() => {}
                Err(_) => break base.join(format!("fr-subprocess-fallback-{suffix}")),
            }
        };
        // The private-directory tightening is the POSIX permission model;
        // Windows roots carry no mode bits.
        #[cfg(unix)]
        let _ignored = std::fs::set_permissions(&candidate, std::fs::Permissions::from_mode(0o700));
        let text = candidate.to_string_lossy().into_owned();
        // dsh removes the private spill directory in its `process.once('exit')`
        // arm; without the twin the directory outlives the process on every
        // run that spilled at least once.
        #[cfg(unix)]
        crate::host_exit::register_cleanup(remove_private_spill_dir);
        text
    })
}

/// The exit leg: removes the private spill directory when it is empty
/// (dsh `rmdirSync`, best-effort). A surviving spill file keeps the
/// directory, exactly like dsh.
#[cfg(unix)]
fn remove_private_spill_dir() {
    let Some(dir) = PRIVATE_SPILL_DIR.get() else {
        return;
    };
    let _ignored = std::fs::remove_dir(dir);
}

/// The monotonically increasing spill-file counter (dsh `spillCounter`).
static SPILL_COUNTER: AtomicU64 = AtomicU64::new(0);

/// Collects one stream with a bounded in-memory tail (dsh
/// `OutputCollector`).
///
/// On first overflow a spill file is created and every chunk (including
/// those already collected) is appended there while the full stream
/// remains within the spill cap; spilling is best-effort and a failure
/// degrades to the in-memory tail.
#[derive(Debug)]
pub struct OutputCollector {
    inner: Mutex<CollectorState>,
    /// Wakes slice readers on append and seal (the `wait-output` face).
    signal: std::sync::Condvar,
    /// In-memory tail cap in bytes.
    max_bytes: u64,
    /// Stream label used in spill file names.
    label: &'static str,
    /// Spill storage; `None` disables spilling entirely.
    spill_cap: Option<u64>,
}

#[derive(Debug, Default)]
struct CollectorState {
    chunks: Vec<Vec<u8>>,
    bytes: u64,
    dropped: bool,
    spill_file: Option<String>,
    spill_fd: Option<std::fs::File>,
    spill_disabled: bool,
    total: u64,
    /// The stream ended (the process exited and the drain sealed it).
    sealed: bool,
}

impl OutputCollector {
    /// Creates one collector.
    #[must_use]
    pub fn new(max_bytes: u64, label: &'static str, spill: Option<SpillCap>) -> Self {
        Self {
            inner: Mutex::new(CollectorState::default()),
            signal: std::sync::Condvar::new(),
            max_bytes,
            label,
            spill_cap: spill.map(|spill| spill.max_bytes),
        }
    }

    /// Ingests one stream chunk, counting it toward the whole-stream
    /// total (the dsh `push` semantics: spill on first overflow, tail
    /// keeps the last `max_bytes` byte-exact).
    pub fn push(&self, chunk: &[u8]) {
        let mut state = recover(&self.inner);
        let chunk_len = u64::try_from(chunk.len()).unwrap_or(u64::MAX);
        state.total = state.total.saturating_add(chunk_len);
        let overflows = state.bytes.saturating_add(chunk_len) > self.max_bytes;
        if let Some(spill_max) = self.spill_cap
            && !state.spill_disabled
            && (overflows || state.spill_fd.is_some())
        {
            Self::spill_all(&mut state, spill_max, chunk, self.label);
        }
        state.chunks.push(chunk.to_vec());
        state.bytes = state.bytes.saturating_add(chunk_len);
        while state.bytes > self.max_bytes {
            let Some(head_len) = state.chunks.first().map(Vec::len) else {
                break;
            };
            let head_len = u64::try_from(head_len).unwrap_or(u64::MAX);
            let excess = state.bytes - self.max_bytes;
            if head_len <= excess {
                let head = state.chunks.remove(0);
                state.bytes = state
                    .bytes
                    .saturating_sub(u64::try_from(head.len()).unwrap_or(0));
            } else {
                // Trim the head so the retained window is byte-exact at
                // the cap: keep the tail portion of the head chunk.
                if let Some(head) = state.chunks.first_mut() {
                    let keep = usize::try_from(head_len - excess).unwrap_or(0);
                    let start = head.len().saturating_sub(keep);
                    *head = head[start..].to_vec();
                }
                state.bytes = state.bytes.saturating_sub(excess);
            }
            state.dropped = true;
        }
        drop(state);
        self.signal.notify_all();
    }

    /// Opens the spill file lazily and appends the chunk (and any prior
    /// chunks once); every filesystem failure discards the spill and
    /// collection continues (the dsh contained-failure shape).
    fn spill_all(state: &mut CollectorState, spill_max: u64, chunk: &[u8], label: &'static str) {
        if state.total > spill_max {
            Self::discard_spill(state);
            return;
        }
        let result = (|| -> std::io::Result<()> {
            if state.spill_fd.is_none() {
                let counter = SPILL_COUNTER.fetch_add(1, Ordering::Relaxed) + 1;
                let pid = std::process::id();
                let hex = hex6();
                let file = std::path::Path::new(private_spill_dir())
                    .join(format!("fr-subprocess-{pid}-{counter}-{hex}-{label}.log"));
                // The create-new mode fails on any existing path, symlink
                // or not; the path is published only after the open
                // succeeded.
                let mut fd = std::fs::OpenOptions::new()
                    .write(true)
                    .create_new(true)
                    .open(&file)?;
                // The spill file stays owner-only on POSIX; Windows
                // descriptors carry no mode bits.
                #[cfg(unix)]
                std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o600))?;
                for prior in &state.chunks {
                    fd.write_all(prior)?;
                }
                state.spill_file = Some(file.to_string_lossy().into_owned());
                state.spill_fd = Some(fd);
            }
            if let Some(fd) = state.spill_fd.as_mut() {
                fd.write_all(chunk)?;
            }
            Ok(())
        })();
        if result.is_err() {
            Self::discard_spill(state);
        }
    }

    /// Stops spilling and removes the file once it can no longer hold the
    /// complete stream.
    ///
    /// The file is unlinked, not merely forgotten: dropping the handle alone
    /// leaves an orphan of up to `max-spill-bytes` (64 MiB by default) in the
    /// private directory for the rest of the process's life, and the tool
    /// result hands that path to the model. dsh's `discardSpill` closes and
    /// unlinks for the same reason.
    fn discard_spill(state: &mut CollectorState) {
        let path = state.spill_file.take();
        state.spill_fd = None;
        state.spill_disabled = true;
        if let Some(path) = path {
            // Best-effort, exactly like dsh: a failed unlink must not turn a
            // contained spill failure into a collection failure.
            let _ignored = std::fs::remove_file(path);
        }
    }

    /// Incremental read in whole-stream byte coordinates (the dsh `readFrom`).
    #[must_use]
    pub fn read_from(&self, from_byte: u64) -> OutputRead {
        self.read_from_bounded(from_byte, usize::MAX)
    }

    /// Bounded incremental read; `next_offset` resumes after the raw slice.
    #[must_use]
    pub fn read_from_bounded(&self, from_byte: u64, max_bytes: usize) -> OutputRead {
        let state = recover(&self.inner);
        let window_start = state.total.saturating_sub(state.bytes);
        let lossy = from_byte < window_start;
        let retained = usize::try_from(state.bytes).unwrap_or(usize::MAX);
        let start_byte = from_byte.max(window_start).min(state.total);
        let skip = usize::try_from(start_byte.saturating_sub(window_start))
            .unwrap_or(0)
            .min(retained);
        let end = skip.saturating_add(max_bytes).min(retained);
        let mut slice = Vec::with_capacity(end.saturating_sub(skip));
        let mut position = 0_usize;
        for chunk in &state.chunks {
            let chunk_end = position + chunk.len();
            if chunk_end > skip && position < end {
                slice.extend_from_slice(
                    &chunk[skip.saturating_sub(position)..(end - position).min(chunk.len())],
                );
            }
            position = chunk_end;
            if position >= end {
                break;
            }
        }
        let taken = u64::try_from(slice.len()).unwrap_or(u64::MAX);
        OutputRead {
            text: String::from_utf8_lossy(&slice).into_owned(),
            next_offset: start_byte.saturating_add(taken),
            lossy,
            spill_path: state.spill_file.clone(),
        }
    }

    /// Raw retained tail bytes and whole-stream total (SSH snapshot projection).
    #[must_use]
    pub fn snapshot_bytes(&self) -> (Vec<u8>, u64) {
        let state = recover(&self.inner);
        (state.chunks.concat(), state.total)
    }

    /// Replaces the advertised spill path without touching any local file
    /// (the remote collector's spill lives on the SSH host).
    pub fn set_spill_path(&self, path: Option<String>) {
        let mut state = recover(&self.inner);
        state.spill_file = path;
    }

    /// Closes the spill file once the stream has ended; a failed close
    /// stops advertising the path while every read keeps working.
    pub fn seal(&self) {
        let mut state = recover(&self.inner);
        state.spill_fd = None;
        state.sealed = true;
        drop(state);
        self.signal.notify_all();
    }

    /// Whether the collector sealed (the process ended and the drain
    /// finished): no further growth can arrive.
    #[must_use]
    pub fn is_sealed(&self) -> bool {
        recover(&self.inner).sealed
    }

    /// One bounded slice wait (the `wait-output` face): parks until the
    /// stream grows past `from_byte` or the collector seals, then answers
    /// whether data arrived. Event-driven: appends and seals notify.
    #[must_use]
    pub fn wait_for_growth(&self, from_byte: u64, timeout: std::time::Duration) -> bool {
        let deadline = std::time::Instant::now() + timeout;
        let mut state = recover(&self.inner);
        loop {
            if state.total > from_byte {
                return true;
            }
            if state.sealed {
                return false;
            }
            let remaining = deadline.saturating_duration_since(std::time::Instant::now());
            if remaining.is_zero() {
                return false;
            }
            let (guard, wait) = self
                .signal
                .wait_timeout(state, remaining)
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            state = guard;
            if wait.timed_out() && state.total <= from_byte {
                return false;
            }
        }
    }

    /// Seals and returns the final output (the dsh `finalize`).
    #[must_use]
    pub fn finalize(&self) -> CollectedOutput {
        self.seal();
        let state = recover(&self.inner);
        CollectedOutput {
            text: String::from_utf8_lossy(&state.chunks.concat()).into_owned(),
            truncated: state.dropped,
            spill_path: state.spill_file.clone(),
        }
    }
}

/// The raw-pipe read chunk ceiling (64 KiB; one chunk in flight per stream).
pub const PIPE_CHUNK_BYTES: usize = 65_536;

/// One chunk read from a streamed (`pipe`) output disposition.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PipeChunk {
    /// The raw bytes (empty on EOF or a bounded wait timeout).
    pub data: Vec<u8>,
    /// Whether the pipe reached EOF (no further data can arrive).
    pub eof: bool,
}

/// A bounded raw-pipe reader over one streamed child stdout/stderr.
///
/// The dsh `'pipe'` output disposition: the child blocks when the consumer is
/// slower than the stream — one chunk in flight, no unbounded buffer. The
/// reader thread owns the child pipe and parks while the consumer still holds
/// the previous chunk (backpressure); a consumer read takes the chunk and
/// wakes the reader for the next one. Termination of the child closes the
/// pipe, which publishes EOF and ends the thread.
#[derive(Debug)]
pub struct PipeChannel {
    inner: Mutex<PipeChannelState>,
    signal: Condvar,
}

#[derive(Debug, Default)]
struct PipeChannelState {
    chunk: Option<Vec<u8>>,
    eof: bool,
    closed: bool,
}

impl PipeChannel {
    /// Spawns the reader thread over one raw pipe (the background read is
    /// bounded to one chunk in flight).
    ///
    /// # Errors
    ///
    /// Returns the thread-spawn failure text (the channel is dropped and the
    /// pipe closes with it).
    pub fn spawn<R: std::io::Read + Send + 'static>(
        mut reader: R,
        label: &str,
    ) -> Result<Arc<Self>, String> {
        let channel = Arc::new(Self {
            inner: Mutex::new(PipeChannelState::default()),
            signal: Condvar::new(),
        });
        let worker = Arc::clone(&channel);
        std::thread::Builder::new()
            .name(format!("fr-pipe-{label}"))
            .spawn(move || {
                let mut buffer = vec![0_u8; PIPE_CHUNK_BYTES];
                loop {
                    {
                        let mut state = recover(&worker.inner);
                        while state.chunk.is_some() && !state.closed {
                            state = worker
                                .signal
                                .wait(state)
                                .unwrap_or_else(std::sync::PoisonError::into_inner);
                        }
                        if state.closed {
                            break;
                        }
                    }
                    match reader.read(&mut buffer) {
                        Ok(0) | Err(_) => {
                            let mut state = recover(&worker.inner);
                            state.eof = true;
                            drop(state);
                            worker.signal.notify_all();
                            break;
                        }
                        Ok(count) => {
                            let mut state = recover(&worker.inner);
                            if state.closed {
                                break;
                            }
                            state.chunk = Some(buffer[..count].to_vec());
                            drop(state);
                            worker.signal.notify_all();
                        }
                    }
                }
            })
            .map_err(|error| format!("cannot spawn the {label} pipe reader thread: {error}"))?;
        Ok(channel)
    }

    /// Waits up to `timeout` for the next raw chunk; EOF (or a closed
    /// channel) answers `{data: [], eof: true}` and a timeout answers
    /// `{data: [], eof: false}` (the caller re-polls).
    #[must_use]
    pub fn read_chunk(&self, timeout: Duration) -> PipeChunk {
        let deadline = Instant::now() + timeout;
        let mut state = recover(&self.inner);
        loop {
            if let Some(data) = state.chunk.take() {
                drop(state);
                self.signal.notify_all();
                return PipeChunk { data, eof: false };
            }
            if state.eof || state.closed {
                return PipeChunk {
                    data: Vec::new(),
                    eof: true,
                };
            }
            let remaining = deadline.saturating_duration_since(Instant::now());
            if remaining.is_zero() {
                return PipeChunk {
                    data: Vec::new(),
                    eof: false,
                };
            }
            let (next, _timeout) = self
                .signal
                .wait_timeout(state, remaining)
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            state = next;
        }
    }

    /// Stops the reader (a best-effort dispose; the blocked read ends when
    /// the child pipe closes).
    pub fn close(&self) {
        let mut state = recover(&self.inner);
        state.closed = true;
        drop(state);
        self.signal.notify_all();
    }
}

/// Six random hex characters for one spill file name.
fn hex6() -> String {
    uuid::Uuid::new_v4().simple().to_string()[..6].to_owned()
}
