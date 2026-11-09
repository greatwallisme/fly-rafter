// Rust guideline compliant 2026-11-08
// The doubles are pub(crate) on purpose: the module is cfg(test)-only
// and shared between the runtime and kernel suites.
#![expect(
    clippy::redundant_pub_crate,
    reason = "test-only shared doubles, crate-internal by design"
)]
//! The scripted execution doubles shared by the runtime and kernel test
//! suites: in-memory pipes, scripted output streams and exits, the
//! child-side frame driver, and the scripted [`ExecSeams`] seam.
//!
//! Extracted from `runtime.rs`'s test module so the persistent kernel
//! tests drive the same protocol fixtures without a second copy.

use std::collections::VecDeque;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::Condvar;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use serde_json::Value;

use crate::channel::ByteTransport;
use crate::runtime::{
    ConfineError, ConfinedArgv, ExecSeams, ExitOutcome, ExitWaiter, PolicyRequest,
    ResolveExecutableError, RunnerFailureRule, SpawnRequest, SpawnedChild, Terminator,
};

/// One boolean wake latch: the flag a held reader, the exit
/// state, or a release gate waits on, paired with its condvar.
pub(crate) type BoolLatch = Arc<(Mutex<bool>, Condvar)>;

/// One counting latch: the invocation counter the pending-cap
/// helper threads report into, paired with its condvar.
pub(crate) type CountLatch = Arc<(Mutex<u32>, Condvar)>;

/// One single-direction in-memory pipe end; the writer appends to
/// the shared queue, the reader blocks on it (a scripted control
/// pipe or output stream).
#[derive(Debug, Clone)]
pub(crate) struct PipeEnd {
    shared: Arc<(Mutex<VecDeque<u8>>, Condvar, AtomicBool)>,
}

impl PipeEnd {
    /// A connected pair: bytes written to either end are read from
    /// the other.
    pub(crate) fn pair() -> (Self, Self) {
        let shared = Arc::new((
            Mutex::new(VecDeque::new()),
            Condvar::new(),
            AtomicBool::new(false),
        ));
        (
            Self {
                shared: Arc::clone(&shared),
            },
            Self { shared },
        )
    }

    /// Closes the pipe: pending and future reads return EOF once
    /// the queue drains.
    pub(crate) fn close(&self) {
        self.shared.2.store(true, Ordering::Release);
        self.shared.1.notify_all();
    }

    /// Appends bytes through a shared reference (the test-double
    /// write path; the `ByteTransport` face stays `&mut` for the
    /// host pumps).
    pub(crate) fn push_bytes(&self, bytes: &[u8]) {
        {
            let mut queue = self
                .shared
                .0
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            queue.extend(bytes.iter().copied());
        }
        self.shared.1.notify_all();
    }

    /// Reads exactly `count` bytes, blocking as needed.
    pub(crate) fn read_full(&self, count: usize) -> Vec<u8> {
        let mut out = Vec::with_capacity(count);
        while out.len() < count {
            let mut queue = self
                .shared
                .0
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            while queue.is_empty() {
                if self.shared.2.load(Ordering::Acquire) {
                    return out;
                }
                queue = self
                    .shared
                    .1
                    .wait(queue)
                    .unwrap_or_else(std::sync::PoisonError::into_inner);
            }
            let take = (count - out.len()).min(queue.len());
            out.extend(queue.drain(..take));
            if out.len() == count {
                drop(queue);
                return out;
            }
        }
        out
    }
}

impl ByteTransport for PipeEnd {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        // The EOF probe runs before the guard's live range; the
        // locked re-check orders the close flag against queued
        // bytes.
        if self.shared.2.load(Ordering::Acquire) {
            let mut queue = self
                .shared
                .0
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            if queue.is_empty() {
                return Ok(0);
            }
            let take = buf.len().min(queue.len());
            for (slot, byte) in buf.iter_mut().zip(queue.drain(..take)) {
                *slot = byte;
            }
            drop(queue);
            return Ok(take);
        }
        let mut queue = self
            .shared
            .0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        while queue.is_empty() {
            queue = self
                .shared
                .1
                .wait(queue)
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            if self.shared.2.load(Ordering::Acquire) && queue.is_empty() {
                return Ok(0);
            }
        }
        let take = buf.len().min(queue.len());
        for (slot, byte) in buf.iter_mut().zip(queue.drain(..take)) {
            *slot = byte;
        }
        drop(queue);
        Ok(take)
    }

    fn write_all(&mut self, buf: &[u8]) -> std::io::Result<()> {
        {
            let mut queue = self
                .shared
                .0
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            queue.extend(buf.iter().copied());
        }
        self.shared.1.notify_all();
        Ok(())
    }
}

/// A scripted stdout/stderr stream: queued read results plus an
/// optional hold-until-terminated latch (the OS EOF the production
/// pipes deliver after the kill).
#[derive(Debug)]
pub(crate) struct ScriptedReader {
    chunks: VecDeque<std::io::Result<Vec<u8>>>,
    hold: bool,
    terminated: BoolLatch,
}

impl ScriptedReader {
    /// A stream that EOFs immediately.
    pub(crate) fn eof() -> Self {
        Self {
            chunks: VecDeque::new(),
            hold: false,
            terminated: Arc::new((Mutex::new(false), Condvar::new())),
        }
    }

    /// A stream that yields one transport error immediately.
    pub(crate) fn failing(message: &str) -> Self {
        let mut chunks = VecDeque::new();
        chunks.push_back(Err(std::io::Error::other(message)));
        Self {
            chunks,
            ..Self::eof()
        }
    }

    /// A stream that blocks until termination, then EOFs cleanly.
    pub(crate) fn held() -> Self {
        Self {
            hold: true,
            ..Self::eof()
        }
    }

    /// A stream that blocks until termination, then fails (the
    /// cleanup-failure arm).
    pub(crate) fn failing_after_terminate(message: &str) -> Self {
        Self {
            hold: true,
            chunks: {
                let mut chunks = VecDeque::new();
                chunks.push_back(Err(std::io::Error::other(message)));
                chunks
            },
            ..Self::eof()
        }
    }
}

impl Read for ScriptedReader {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        if self.hold {
            // A held stream blocks until the child's termination
            // wakes it, then delivers its queued result (a clean
            // EOF or the scripted cleanup failure).
            let (lock, condvar) = &*self.terminated;
            let mut terminated = lock
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            while !*terminated {
                terminated = condvar
                    .wait(terminated)
                    .unwrap_or_else(std::sync::PoisonError::into_inner);
            }
            drop(terminated);
        }
        if let Some(next) = self.chunks.pop_front() {
            let chunk = next?;
            let take = buf.len().min(chunk.len());
            buf[..take].copy_from_slice(&chunk[..take]);
            if take < chunk.len() {
                let rest = chunk[take..].to_vec();
                self.chunks.push_front(Ok(rest));
            }
            return Ok(take);
        }
        Ok(0)
    }
}

/// The shared exit state of a scripted child.
#[derive(Debug)]
pub(crate) struct ScriptedExit {
    outcome: ExitOutcome,
    state: BoolLatch,
    wake: Mutex<Vec<BoolLatch>>,
}

impl ScriptedExit {
    /// Exits the moment it is observed.
    pub(crate) fn immediate(code: Option<i32>) -> Arc<Self> {
        Arc::new(Self {
            outcome: ExitOutcome { code, signal: None },
            state: Arc::new((Mutex::new(true), Condvar::new())),
            wake: Mutex::new(Vec::new()),
        })
    }

    /// Exits once terminated.
    pub(crate) fn on_terminate(code: Option<i32>) -> Arc<Self> {
        Arc::new(Self {
            outcome: ExitOutcome { code, signal: None },
            state: Arc::new((Mutex::new(false), Condvar::new())),
            wake: Mutex::new(Vec::new()),
        })
    }

    /// Registers held-stream latches to wake at termination (the
    /// OS EOF the production pipes deliver after the kill).
    pub(crate) fn register_wake(&self, latches: Vec<Arc<(Mutex<bool>, Condvar)>>) {
        if let Ok(mut wake) = self.wake.lock() {
            wake.extend(latches);
        }
    }

    pub(crate) fn observe_terminated(&self) {
        {
            let (lock, condvar) = &*self.state;
            let mut terminated = lock
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            *terminated = true;
            drop(terminated);
            condvar.notify_all();
        }
        if let Ok(wake) = self.wake.lock() {
            for latch in wake.iter() {
                let (lock, condvar) = &**latch;
                let mut terminated = lock
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner);
                *terminated = true;
                drop(terminated);
                condvar.notify_all();
            }
        }
    }

    pub(crate) fn wait_terminated(&self) {
        let (lock, condvar) = &*self.state;
        let mut terminated = lock
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        while !*terminated {
            terminated = condvar
                .wait(terminated)
                .unwrap_or_else(std::sync::PoisonError::into_inner);
        }
        drop(terminated);
    }
}

impl Terminator for ScriptedExit {
    fn terminate(&self) {
        self.observe_terminated();
    }
}

/// The moved reap face handed to the exit-waiter thread.
pub(crate) struct ExitHandle(Arc<ScriptedExit>);

impl ExitWaiter for ExitHandle {
    fn wait(&mut self) -> ExitOutcome {
        self.0.wait_terminated();
        self.0.outcome
    }
}

/// The host-side halves of one scripted child.
#[derive(Debug)]
pub(crate) struct HostHalves {
    pub(crate) control_read: PipeEnd,
    pub(crate) control_write: PipeEnd,
    pub(crate) stdout: ScriptedReader,
    pub(crate) stderr: ScriptedReader,
    pub(crate) exit: Arc<ScriptedExit>,
    pub(crate) held_terminated: Vec<Arc<(Mutex<bool>, Condvar)>>,
}

/// The test-side double: writes child frames, reads host frames,
/// and scripts the output streams and the exit.
#[derive(Debug)]
pub(crate) struct ChildDouble {
    /// The child→host control pipe (test writes frames here).
    pub(crate) to_host: PipeEnd,
    /// The host→child control pipe (test reads host frames here).
    from_host: PipeEnd,
}

impl ChildDouble {
    /// One connected child with the given stream and exit scripts.
    pub(crate) fn new(
        stdout: ScriptedReader,
        stderr: ScriptedReader,
        exit: Arc<ScriptedExit>,
    ) -> (Self, HostHalves) {
        let (to_host, control_read) = PipeEnd::pair();
        let (control_write, from_host) = PipeEnd::pair();
        let held: Vec<BoolLatch> = [
            stdout.hold.then(|| Arc::clone(&stdout.terminated)),
            stderr.hold.then(|| Arc::clone(&stderr.terminated)),
        ]
        .into_iter()
        .flatten()
        .collect();
        (
            Self { to_host, from_host },
            HostHalves {
                control_read,
                control_write,
                stdout,
                stderr,
                exit,
                held_terminated: held,
            },
        )
    }

    /// Closes both pipes so the host pumps observe EOF and wind
    /// down.
    pub(crate) fn close(&self) {
        self.to_host.close();
        self.from_host.close();
    }

    /// Queues one control frame the host parses.
    pub(crate) fn send(&self, value: &Value) {
        let frame = crate::channel::encode_frame(value);
        self.to_host.push_bytes(&frame);
    }

    /// Reads one host frame (the boot handshake or a binding
    /// reply).
    pub(crate) fn recv(&self) -> Value {
        let header = self.from_host.read_full(4);
        assert_eq!(header.len(), 4, "host wrote a frame header");
        let length = u32::from_be_bytes([header[0], header[1], header[2], header[3]]) as usize;
        let body = self.from_host.read_full(length);
        assert_eq!(body.len(), length, "host wrote a complete frame");
        serde_json::from_slice(&body).expect("host frame is JSON")
    }
}

impl Drop for ChildDouble {
    fn drop(&mut self) {
        self.close();
    }
}

/// The scripted execution seams: fixed resolutions plus request
/// recordings.
#[derive(Debug, Default)]
pub(crate) struct ScriptedSeams {
    pub(crate) node: Option<Result<PathBuf, ResolveExecutableError>>,
    pub(crate) confined: Option<Result<ConfinedArgv, ConfineError>>,
    pub(crate) spawn_error: Option<std::io::Error>,
    pub(crate) spawn_failure: bool,
    pub(crate) classify: Option<String>,
    pub(crate) halves: Mutex<VecDeque<HostHalves>>,
    pub(crate) confine_calls: Mutex<Vec<(Vec<String>, PolicyRequest)>>,
    pub(crate) spawn_calls: Mutex<Vec<SpawnRequest>>,
}

impl ScriptedSeams {
    /// The default happy-path seams holding the given child.
    pub(crate) fn with_child(halves: HostHalves) -> Arc<Self> {
        Arc::new(Self {
            node: Some(Ok(PathBuf::from("/usr/bin/node"))),
            confined: Some(Ok(ConfinedArgv {
                argv: Vec::new(),
                enforcement: None,
                runner_failure_rules: Vec::new(),
                denial_signatures: Vec::new(),
            })),
            halves: Mutex::new(VecDeque::from([halves])),
            ..Self::default()
        })
    }

    /// Queues one more scripted child for a later spawn (the
    /// persistent kernel's respawn arms).
    pub(crate) fn queue_child(&self, halves: HostHalves) {
        self.halves
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .push_back(halves);
    }

    pub(crate) fn confine_calls(&self) -> Vec<(Vec<String>, PolicyRequest)> {
        self.confine_calls
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clone()
    }

    pub(crate) fn spawn_calls(&self) -> Vec<SpawnRequest> {
        self.spawn_calls
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clone()
    }
}

impl ExecSeams for ScriptedSeams {
    fn resolve_executable(&self, _name: &str) -> Result<PathBuf, ResolveExecutableError> {
        self.node.clone().expect("scripted executable resolution")
    }

    fn spawn(&self, request: &SpawnRequest) -> Result<SpawnedChild, std::io::Error> {
        self.spawn_calls
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .push(request.clone());
        if let Some(error) = &self.spawn_error {
            return Err(std::io::Error::new(error.kind(), error.to_string()));
        }
        let mut halves = self
            .halves
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .pop_front()
            .expect("one scripted child per run");
        halves
            .exit
            .register_wake(std::mem::take(&mut halves.held_terminated));
        let terminator = Arc::clone(&halves.exit);
        Ok(SpawnedChild {
            control_read: Box::new(halves.control_read),
            control_write: Box::new(halves.control_write),
            stdout: Box::new(halves.stdout),
            stderr: Box::new(halves.stderr),
            terminator,
            exit_waiter: Box::new(ExitHandle(halves.exit)),
        })
    }

    fn confine(
        &self,
        argv: Vec<String>,
        policy: &PolicyRequest,
    ) -> Result<ConfinedArgv, ConfineError> {
        self.confine_calls
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .push((argv.clone(), policy.clone()));
        let confined =
            self.confined
                .clone()
                .expect("scripted confine")
                .map_err(|error| match error {
                    ConfineError::Unavailable(message) => ConfineError::Unavailable(message),
                    ConfineError::Other(message) => ConfineError::Other(message),
                })?;
        Ok(ConfinedArgv { argv, ..confined })
    }

    fn classify_runner_failure(
        &self,
        _exit_code: Option<i32>,
        _stderr_tail: &str,
        _rules: &[RunnerFailureRule],
    ) -> Option<String> {
        self.classify.clone()
    }

    fn is_spawn_failure(
        &self,
        _error: &std::io::Error,
        _runner: Option<&str>,
        _workdir: &Path,
    ) -> bool {
        self.spawn_failure
    }
}
