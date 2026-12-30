// Rust guideline compliant 2026-12-19
//! The remote subprocess bridge for the `execution-backend: ssh` fr-shell
//! row.
//!
//! It covers executor spawns, observed output mirrors and bounded control
//! wait over the granted `'subprocess-ssh'` provider face (PRD 19.2 entry
//! 141).

use std::collections::HashMap;
use std::io::{self, Read};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex, PoisonError, mpsc};
use std::time::Duration;

use serde_json::{Value, json};

use crate::executors::{PolicyResolve, SandboxConfine};
use crate::subprocess::{
    ManagedProcess, Outcome, OutputMode, OutputRead, OutputSource, SpawnSpec, StdinMode,
};
use crate::terminal::{TerminalForeground, TerminalOutcome, signal_number};
use crate::terminal_bash::{
    ResolvedBackendConfig, child_environment, confined_argv, observe_fence, startup_session,
};
use crate::terminal_registry::{
    BackendSession, BackendSpawnError, BackendSpawnSpec, TerminalBackend, TerminalRegistry,
};
use crate::terminal_session::{LocalPtySession, TerminalSessionHandle};
use fr_wire::services::subprocess_ssh as face;

/// One synchronous cross-plugin call into the remote subprocess provider.
pub trait RemoteSubprocess: Send + Sync {
    /// Calls one `'subprocess-ssh'` method with a JSON payload.
    ///
    /// # Errors
    ///
    /// Returns the provider/transport failure text.
    fn call(&self, method: u32, payload: &Value) -> Result<Value, String>;
}

#[derive(Debug, Default)]
struct MirrorState {
    tail: Vec<u8>,
    total: u64,
    base: u64,
    spill_path: Option<String>,
    sealed: bool,
}

/// One provider read reply, including the raw tail when the provider
/// supplies it (byte offsets stay exact across invalid UTF-8).
#[derive(Debug, serde::Deserialize)]
struct MirrorRead {
    text: String,
    next_offset: u64,
    #[serde(default)]
    lossy: bool,
    #[serde(default)]
    spill_path: Option<String>,
    #[serde(default)]
    tail_base64: Option<String>,
    #[serde(default)]
    tail_base: Option<u64>,
}

/// A bounded local mirror of the remote collected output (snapshot
/// coordinates preserved: absolute total bytes and tail base).
#[derive(Debug)]
struct RemoteOutput {
    state: Mutex<MirrorState>,
}

impl RemoteOutput {
    fn new() -> Self {
        Self {
            state: Mutex::new(MirrorState::default()),
        }
    }

    fn update(&self, read: &MirrorRead) {
        let fallback = || {
            (
                read.text.as_bytes().to_vec(),
                read.next_offset.saturating_sub(read.text.len() as u64),
            )
        };
        let (tail, base) = match (&read.tail_base64, read.tail_base) {
            (Some(encoded), Some(base)) => fr_wire::base64::decode_base64(encoded)
                .map_or_else(|_| fallback(), |bytes| (bytes, base)),
            _ if read.lossy => (read.text.as_bytes().to_vec(), 0),
            _ => fallback(),
        };
        let mut state = self.state.lock().unwrap_or_else(PoisonError::into_inner);
        state.tail = tail;
        state.total = read.next_offset;
        state.base = base.min(state.total);
        state.spill_path.clone_from(&read.spill_path);
    }

    fn seal(&self) {
        self.state
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .sealed = true;
    }
}

impl OutputSource for RemoteOutput {
    fn read_from(&self, from: u64) -> OutputRead {
        let state = self.state.lock().unwrap_or_else(PoisonError::into_inner);
        if from < state.base {
            return OutputRead {
                text: String::from_utf8_lossy(&state.tail).into_owned(),
                next_offset: state.total,
                lossy: true,
                spill_path: state.spill_path.clone(),
            };
        }
        let skip = usize::try_from(from - state.base).unwrap_or(usize::MAX);
        let slice = if skip >= state.tail.len() {
            &[][..]
        } else {
            &state.tail[skip..]
        };
        OutputRead {
            text: String::from_utf8_lossy(slice).into_owned(),
            next_offset: state.total,
            lossy: false,
            spill_path: state.spill_path.clone(),
        }
    }
}

/// One remote process handle: a monitor thread polls the provider's
/// bounded wait slices while mirroring the collected streams.
struct RemoteProcess {
    state: Mutex<Option<Result<Outcome, String>>>,
    ready: Condvar,
    termination_started: Mutex<bool>,
    handle: String,
    requester: Arc<dyn RemoteSubprocess>,
}

impl std::fmt::Debug for RemoteProcess {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("RemoteProcess")
            .field("handle", &self.handle)
            .finish_non_exhaustive()
    }
}

impl ManagedProcess for RemoteProcess {
    fn done(&self) -> Result<Outcome, String> {
        let mut state = self.state.lock().unwrap_or_else(PoisonError::into_inner);
        loop {
            if let Some(result) = state.as_ref() {
                return result.clone();
            }
            let (next, _timeout) = self
                .ready
                .wait_timeout(state, Duration::from_millis(50))
                .unwrap_or_else(PoisonError::into_inner);
            state = next;
        }
    }

    fn terminate(&self) {
        let mut started = self
            .termination_started
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        if *started {
            return;
        }
        *started = true;
        drop(started);
        let requester = Arc::clone(&self.requester);
        let handle = self.handle.clone();
        let _ignored = std::thread::Builder::new()
            .name("fr-shell-remote-terminate".to_owned())
            .spawn(move || {
                let _ = requester.call(face::METHOD_TERMINATE, &json!({ "handle": handle }));
            });
    }
}

fn output_payload(mode: &OutputMode) -> Value {
    match mode {
        OutputMode::Inherit | OutputMode::Pipe => json!("inherit"),
        OutputMode::Collect(collect) => {
            let mut object = json!({ "max_bytes": collect.max_bytes });
            if let Some(spill) = &collect.spill {
                object["spill"] = json!({ "max_bytes": spill.max_bytes });
            }
            object
        }
    }
}

fn stdin_payload(mode: &StdinMode) -> Value {
    match mode {
        StdinMode::Ignore => json!("ignore"),
        StdinMode::Data(data) => json!({ "data": data }),
        StdinMode::Stream => json!({ "stream": true }),
    }
}

/// The managed handle plus the two observed output mirrors returned by
/// [`spawn_remote`].
pub type RemoteSpawn = (
    Arc<dyn ManagedProcess>,
    Arc<dyn OutputSource>,
    Arc<dyn OutputSource>,
);

fn terminate_and_dispose(requester: &Arc<dyn RemoteSubprocess>, handle: &str) {
    let _ignored = requester.call(face::METHOD_TERMINATE, &json!({ "handle": handle }));
    let _ignored = requester.call(face::METHOD_DISPOSE, &json!({ "handle": handle }));
}

/// Terminates one remote terminal handle and disposes its provider record,
/// returning the cleanup failure text when either call failed.
fn terminate_and_dispose_terminal(
    requester: &Arc<dyn RemoteSubprocess>,
    handle: &str,
) -> Option<String> {
    let mut failures = Vec::new();
    if let Err(error) = requester.call(
        face::METHOD_TERMINAL_TERMINATE,
        &json!({ "handle": handle }),
    ) {
        failures.push(format!("remote terminal terminate failed: {error}"));
    }
    if let Err(error) = requester.call(face::METHOD_DISPOSE, &json!({ "handle": handle })) {
        failures.push(format!("remote terminal dispose failed: {error}"));
    }
    (!failures.is_empty()).then(|| failures.join("; "))
}

/// Spawns one remote process through the provider, returning its managed
/// handle and observed stdio mirrors.
///
/// # Errors
///
/// Returns the provider's spawn refusal text.
pub fn spawn_remote(
    requester: Arc<dyn RemoteSubprocess>,
    spec: &SpawnSpec,
) -> Result<RemoteSpawn, String> {
    let env: Option<HashMap<String, Option<String>>> = spec.env.clone();
    let payload = json!({
        "argv": spec.argv,
        "cwd": spec.cwd,
        "stdio": {
            "stdin": stdin_payload(&spec.stdio.stdin),
            "stdout": output_payload(&spec.stdio.stdout),
            "stderr": output_payload(&spec.stdio.stderr),
        },
        "grace_ms": spec.grace_ms,
        "env": env,
    });
    let reply = requester.call(face::METHOD_SPAWN, &payload)?;
    let handle = reply
        .get("handle")
        .and_then(Value::as_str)
        .ok_or_else(|| "subprocess-ssh spawn reply requires handle".to_owned())?
        .to_owned();
    let stdout = Arc::new(RemoteOutput::new());
    let stderr = Arc::new(RemoteOutput::new());
    let process = Arc::new(RemoteProcess {
        state: Mutex::new(None),
        ready: Condvar::new(),
        termination_started: Mutex::new(false),
        handle: handle.clone(),
        requester: Arc::clone(&requester),
    });
    let (sender, receiver) = mpsc::channel::<()>();
    let monitor_process = Arc::clone(&process);
    let monitor_stdout = Arc::clone(&stdout);
    let monitor_stderr = Arc::clone(&stderr);
    let monitor_handle = handle.clone();
    let cleanup_requester = Arc::clone(&requester);
    let cleanup_handle = handle;
    let spawn = std::thread::Builder::new()
        .name("fr-shell-remote-monitor".to_owned())
        .spawn(move || {
            let poll_outputs = |stdout: &RemoteOutput, stderr: &RemoteOutput| {
                for (name, output) in [("stdout", stdout), ("stderr", stderr)] {
                    if let Ok(reply) = requester.call(
                        face::METHOD_READ,
                        &json!({
                            "handle": monitor_handle,
                            "stream": name,
                            "from": 0,
                            "raw": true,
                        }),
                    ) && let Ok(read) = serde_json::from_value::<MirrorRead>(reply)
                    {
                        output.update(&read);
                    }
                }
            };
            let result = loop {
                poll_outputs(&monitor_stdout, &monitor_stderr);
                let wait = requester.call(
                    face::METHOD_WAIT,
                    &json!({ "handle": monitor_handle, "timeout_ms": 20.0 }),
                );
                match wait {
                    Ok(reply) => {
                        if reply.get("settled").and_then(Value::as_bool) == Some(true) {
                            poll_outputs(&monitor_stdout, &monitor_stderr);
                            let outcome = Outcome {
                                exit_code: reply
                                    .get("exit_code")
                                    .and_then(Value::as_i64)
                                    .and_then(|code| i32::try_from(code).ok()),
                                signal: reply
                                    .get("signal")
                                    .and_then(Value::as_str)
                                    .map(str::to_owned),
                            };
                            break Ok(outcome);
                        }
                    }
                    Err(error) => break Err(error),
                }
            };
            monitor_stdout.seal();
            monitor_stderr.seal();
            {
                let mut state = monitor_process
                    .state
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner);
                *state = Some(result);
            }
            monitor_process.ready.notify_all();
            let _ignored = sender.send(());
        });
    if let Err(error) = spawn {
        terminate_and_dispose(&cleanup_requester, &cleanup_handle);
        return Err(format!(
            "remote subprocess monitor thread spawn failed: {error}"
        ));
    }
    drop(receiver);
    Ok((process, stdout, stderr))
}

/// The shared monitor/reader state for one remote terminal.
#[derive(Debug, Default)]
struct RemoteTerminalShared {
    state: Mutex<RemoteTerminalState>,
    ready: Condvar,
}

/// The bounded local staging buffer for remote terminal output (matches the
/// provider's 4 MiB retained tail; reading pauses above this so memory stays
/// bounded while the pump drains).
const MAX_TERMINAL_PENDING_BYTES: usize = 4 * 1024 * 1024;
/// The terminal monitor's per-call provider wait (short so the dougong
/// plugin instance lock is not held continuously).
const TERMINAL_MONITOR_DONE_TIMEOUT_MS: f64 = 1.0;
/// The terminal monitor's idle poll interval between provider calls.
const TERMINAL_MONITOR_POLL_MS: u64 = 5;

/// The remote terminal's cross-thread state.
#[derive(Debug, Default)]
struct RemoteTerminalState {
    pending: Vec<u8>,
    read_offset: u64,
    eof: bool,
    outcome: Option<TerminalOutcome>,
    error: Option<String>,
    termination: Option<Result<(), String>>,
    terminating: bool,
    truncated: bool,
}

/// A terminal transport backed by the `'subprocess-ssh'` terminal methods.
struct RemoteTerminalHandle {
    requester: Arc<dyn RemoteSubprocess>,
    handle: String,
    pid: u32,
    shared: Arc<RemoteTerminalShared>,
    reader_taken: AtomicBool,
}

impl std::fmt::Debug for RemoteTerminalHandle {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("RemoteTerminalHandle")
            .field("handle", &self.handle)
            .field("pid", &self.pid)
            .finish_non_exhaustive()
    }
}

impl RemoteTerminalHandle {
    /// Starts the remote terminal monitor over one spawned provider handle.
    ///
    /// # Errors
    ///
    /// The monitor thread spawn failure.
    fn new(
        requester: Arc<dyn RemoteSubprocess>,
        handle: String,
        pid: u32,
    ) -> Result<Arc<Self>, String> {
        let terminal = Arc::new(Self {
            requester,
            handle,
            pid,
            shared: Arc::new(RemoteTerminalShared::default()),
            reader_taken: AtomicBool::new(false),
        });
        let monitor = Arc::clone(&terminal);
        std::thread::Builder::new()
            .name("fr-shell-remote-terminal-monitor".to_owned())
            .spawn(move || monitor.monitor())
            .map_err(|error| format!("remote terminal monitor thread spawn failed: {error}"))?;
        Ok(terminal)
    }

    fn offset(&self) -> u64 {
        self.shared
            .state
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .read_offset
    }

    fn poll_read(&self, limited: bool) -> bool {
        if limited {
            let state = self
                .shared
                .state
                .lock()
                .unwrap_or_else(PoisonError::into_inner);
            if state.pending.len() >= MAX_TERMINAL_PENDING_BYTES {
                return false;
            }
        }
        let from = self.offset();
        let reply = match self.requester.call(
            face::METHOD_TERMINAL_READ,
            &json!({ "handle": self.handle, "from": from }),
        ) {
            Ok(reply) => reply,
            Err(error) => {
                let mut state = self
                    .shared
                    .state
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner);
                if state.error.is_none() {
                    state.error = Some(error);
                }
                drop(state);
                return false;
            }
        };
        let text = reply
            .get("text")
            .and_then(Value::as_str)
            .unwrap_or_default();
        let next = reply.get("next_offset").and_then(Value::as_u64);
        let lossy = reply.get("lossy").and_then(Value::as_bool).unwrap_or(false);
        let mut state = self
            .shared
            .state
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        if lossy {
            state.truncated = true;
        }
        if let Some(next) = next
            && next >= state.read_offset
        {
            state.read_offset = next;
        }
        drop(state);
        if !text.is_empty() {
            let mut state = self
                .shared
                .state
                .lock()
                .unwrap_or_else(PoisonError::into_inner);
            state.pending.extend_from_slice(text.as_bytes());
            drop(state);
            self.shared.ready.notify_all();
            return true;
        }
        false
    }

    fn drain_reads(&self) {
        for _ in 0..8 {
            if !self.poll_read(false) {
                break;
            }
        }
    }

    fn poll_done(&self) -> bool {
        match self.requester.call(
            face::METHOD_TERMINAL_DONE,
            &json!({
                "handle": self.handle,
                "timeout_ms": TERMINAL_MONITOR_DONE_TIMEOUT_MS,
            }),
        ) {
            Ok(reply) => {
                if reply.get("settled").and_then(Value::as_bool) != Some(true) {
                    return false;
                }
                self.drain_reads();
                let outcome = TerminalOutcome {
                    exit_code: reply.get("exit_code").and_then(Value::as_i64),
                    signal: reply
                        .get("signal")
                        .and_then(Value::as_str)
                        .map(str::to_owned),
                };
                let mut state = self
                    .shared
                    .state
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner);
                state.outcome = Some(outcome);
                state.eof = true;
                drop(state);
                self.shared.ready.notify_all();
                true
            }
            Err(error) => {
                let mut state = self
                    .shared
                    .state
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner);
                if state.error.is_none() {
                    state.error = Some(error);
                }
                if state.outcome.is_none() {
                    state.outcome = Some(TerminalOutcome {
                        exit_code: None,
                        signal: None,
                    });
                }
                state.eof = true;
                drop(state);
                self.shared.ready.notify_all();
                true
            }
        }
    }

    fn monitor(&self) {
        loop {
            let _ = self.poll_read(true);
            if self.poll_done() {
                break;
            }
            let _outcome = fr_timeout::WaitToken::new()
                .wait_for(Duration::from_millis(TERMINAL_MONITOR_POLL_MS));
        }
    }

    fn terminated_ok(&self) -> bool {
        self.shared
            .state
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .termination
            .as_ref()
            .is_some_and(std::result::Result::is_ok)
    }

    fn exited(&self) -> bool {
        self.shared
            .state
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .outcome
            .is_some()
    }
}

/// The blocking reader over the remote terminal's captured output.
struct RemoteTerminalReader {
    shared: Arc<RemoteTerminalShared>,
}

impl Read for RemoteTerminalReader {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        let mut state = self
            .shared
            .state
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        loop {
            if !state.pending.is_empty() {
                let count = buf.len().min(state.pending.len());
                if count == 0 {
                    return Ok(0);
                }
                buf[..count].copy_from_slice(&state.pending[..count]);
                state.pending.drain(..count);
                return Ok(count);
            }
            if state.eof {
                return Ok(0);
            }
            let (next, _timeout) = self
                .shared
                .ready
                .wait_timeout(state, Duration::from_millis(200))
                .unwrap_or_else(PoisonError::into_inner);
            state = next;
        }
    }
}

impl TerminalSessionHandle for RemoteTerminalHandle {
    fn pid(&self) -> u32 {
        self.pid
    }

    fn take_reader(&self) -> Option<Box<dyn Read + Send>> {
        if self.reader_taken.swap(true, Ordering::AcqRel) {
            return None;
        }
        Some(Box::new(RemoteTerminalReader {
            shared: Arc::clone(&self.shared),
        }))
    }

    fn write(&self, data: &str) -> Result<(), String> {
        if self.exited() {
            return Err("terminal process has exited".to_owned());
        }
        let _reply = self.requester.call(
            face::METHOD_TERMINAL_WRITE,
            &json!({ "handle": self.handle, "data": data }),
        )?;
        Ok(())
    }

    fn resize(&self, cols: u16, rows: u16) -> Result<(), String> {
        if self.exited() {
            return Err("terminal process has exited".to_owned());
        }
        let _reply = self.requester.call(
            face::METHOD_TERMINAL_RESIZE,
            &json!({ "handle": self.handle, "cols": cols, "rows": rows }),
        )?;
        Ok(())
    }

    fn inspect_foreground(&self) -> Result<Option<TerminalForeground>, String> {
        let reply = self.requester.call(
            face::METHOD_TERMINAL_INSPECT,
            &json!({ "handle": self.handle }),
        )?;
        if reply.is_null() {
            return Ok(None);
        }
        let group = reply
            .get("processGroupId")
            .or_else(|| reply.get("process_group_id"))
            .and_then(Value::as_i64)
            .ok_or_else(|| "terminal inspect reply lacks processGroupId".to_owned())?;
        let waiting = reply
            .get("inputWaiting")
            .or_else(|| reply.get("input_waiting"))
            .and_then(Value::as_bool)
            .unwrap_or(false);
        Ok(Some(TerminalForeground {
            process_group_id: group,
            input_waiting: waiting,
            input_waiting_tid: None,
        }))
    }

    fn signal_foreground(&self, signal: &str) -> Result<i64, String> {
        let Some(foreground) = self.inspect_foreground()? else {
            return Err(format!(
                "cannot resolve foreground process group for terminal {}",
                self.pid
            ));
        };
        if signal == "SIGKILL" && foreground.process_group_id == i64::from(self.pid) {
            return Err(
                "refusing to SIGKILL the terminal shell; terminate the terminal session instead"
                    .to_owned(),
            );
        }
        if signal_number(signal).is_none() {
            return Err(format!("signal {signal} is unsupported"));
        }
        let reply = self.requester.call(
            face::METHOD_TERMINAL_SIGNAL,
            &json!({ "handle": self.handle, "signal": signal }),
        )?;
        reply
            .as_i64()
            .or_else(|| reply.get("pid").and_then(Value::as_i64))
            .ok_or_else(|| "terminal signal reply carried no process id".to_owned())
    }

    fn terminate(&self) {
        if self.terminated_ok() {
            return;
        }
        {
            let mut state = self
                .shared
                .state
                .lock()
                .unwrap_or_else(PoisonError::into_inner);
            if state.terminating
                || state
                    .termination
                    .as_ref()
                    .is_some_and(std::result::Result::is_ok)
            {
                return;
            }
            state.terminating = true;
            // Clear any prior failed result so a retry's wait_termination
            // waits for the fresh attempt.
            state.termination = None;
        }
        let requester = Arc::clone(&self.requester);
        let handle = self.handle.clone();
        let shared = Arc::clone(&self.shared);
        let builder =
            std::thread::Builder::new().name("fr-shell-remote-terminal-terminate".to_owned());
        if let Err(error) = builder.spawn(move || {
            let result = requester
                .call(
                    face::METHOD_TERMINAL_TERMINATE,
                    &json!({ "handle": &handle }),
                )
                .map(|_reply| ());
            if result.is_ok() {
                // Wait until the monitor has observed the settled outcome so
                // no terminal_done/read call is in flight before the provider
                // record is disposed.
                let mut state = shared.state.lock().unwrap_or_else(PoisonError::into_inner);
                while state.outcome.is_none() {
                    let (next, _timeout) = shared
                        .ready
                        .wait_timeout(state, Duration::from_millis(200))
                        .unwrap_or_else(PoisonError::into_inner);
                    state = next;
                }
                drop(state);
                let _ignored = requester.call(face::METHOD_DISPOSE, &json!({ "handle": &handle }));
            }
            let mut state = shared.state.lock().unwrap_or_else(PoisonError::into_inner);
            state.terminating = false;
            state.termination = Some(result);
            drop(state);
            shared.ready.notify_all();
        }) {
            let mut state = self
                .shared
                .state
                .lock()
                .unwrap_or_else(PoisonError::into_inner);
            state.terminating = false;
            state.termination = Some(Err(format!(
                "remote terminal terminate thread spawn failed: {error}"
            )));
            drop(state);
            self.shared.ready.notify_all();
        }
    }

    fn terminate_for_host_exit(&self) {
        let _ignored = self.requester.call(
            face::METHOD_TERMINAL_TERMINATE,
            &json!({ "handle": self.handle }),
        );
    }

    fn done(&self) -> TerminalOutcome {
        let mut state = self
            .shared
            .state
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        loop {
            if let Some(outcome) = &state.outcome {
                return outcome.clone();
            }
            let (next, _timeout) = self
                .shared
                .ready
                .wait_timeout(state, Duration::from_millis(200))
                .unwrap_or_else(PoisonError::into_inner);
            state = next;
        }
    }

    fn wait_termination(&self) -> Result<(), String> {
        let mut state = self
            .shared
            .state
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        loop {
            if let Some(result) = &state.termination {
                return result.clone();
            }
            let (next, _timeout) = self
                .shared
                .ready
                .wait_timeout(state, Duration::from_millis(200))
                .unwrap_or_else(PoisonError::into_inner);
            state = next;
        }
    }

    fn truncated(&self) -> bool {
        self.shared
            .state
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .truncated
    }

    fn failure(&self) -> Option<String> {
        self.shared
            .state
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .error
            .clone()
    }
}

/// The persistent-shell backend over the remote subprocess terminal face
/// (`execution-backend: ssh`; PRD 19.2 entry 141(g)).
pub struct RemoteTerminalBackend {
    type_word: String,
    config: ResolvedBackendConfig,
    confine: Arc<dyn SandboxConfine>,
    policy: Arc<dyn PolicyResolve>,
    registry: Arc<TerminalRegistry>,
    fences: Mutex<HashMap<String, String>>,
    remote: Arc<dyn RemoteSubprocess>,
}

impl std::fmt::Debug for RemoteTerminalBackend {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("RemoteTerminalBackend")
            .field("type", &self.type_word)
            .field("config", &self.config)
            .finish_non_exhaustive()
    }
}

impl RemoteTerminalBackend {
    /// Assembles the remote terminal backend over the resolved terminal
    /// configuration and the granted `'subprocess-ssh'` provider face.
    #[must_use]
    pub fn new(
        config: ResolvedBackendConfig,
        confine: Arc<dyn SandboxConfine>,
        policy: Arc<dyn PolicyResolve>,
        registry: Arc<TerminalRegistry>,
        remote: Arc<dyn RemoteSubprocess>,
    ) -> Self {
        Self {
            type_word: config.backend_type.clone(),
            config,
            confine,
            policy,
            registry,
            fences: Mutex::new(HashMap::new()),
            remote,
        }
    }

    fn spawn_session(
        &self,
        spec: &BackendSpawnSpec,
    ) -> Result<Arc<LocalPtySession>, BackendSpawnError> {
        let dialect = self.config.session.shell_dialect;
        let standing = self
            .policy
            .resolve_policy()
            .map_err(|error| BackendSpawnError {
                message: format!("terminal-bash: policy resolution failed: {error}"),
                cleanup: None,
            })?;
        observe_fence(
            &self.fences,
            &self.registry,
            &spec.owner,
            standing.mode.as_str(),
        )?;
        let argv = confined_argv(&self.config, &standing, self.confine.as_ref())?;
        // The remote helper resolves `.` against its own working directory;
        // the local host's current_dir is not a remote path.
        let cwd = spec.cwd.clone().unwrap_or_else(|| ".".to_owned());
        let env: serde_json::Map<String, Value> = child_environment(spec, dialect)
            .into_iter()
            .map(|(key, value)| (key, Value::String(value)))
            .collect();
        #[expect(
            clippy::cast_precision_loss,
            reason = "dispose_grace_ms is bounded by the config validation, well inside the f64 mantissa"
        )]
        let grace = self.config.session.dispose_grace_ms as f64;
        let payload = json!({
            "argv": argv,
            "cwd": cwd,
            "terminal_type": "dumb",
            "rows": self.config.session.rows,
            "cols": self.config.session.cols,
            "grace_ms": grace,
            "env": env,
        });
        let reply = self
            .remote
            .call(face::METHOD_TERMINAL_SPAWN, &payload)
            .map_err(|error| BackendSpawnError {
                message: error,
                cleanup: None,
            })?;
        let handle = reply
            .get("handle")
            .and_then(Value::as_str)
            .ok_or_else(|| BackendSpawnError {
                message: "remote terminal spawn reply requires handle".to_owned(),
                cleanup: None,
            })?
            .to_owned();
        let pid = reply
            .get("pid")
            .and_then(Value::as_u64)
            .and_then(|pid| u32::try_from(pid).ok())
            .ok_or_else(|| {
                let cleanup = terminate_and_dispose_terminal(&self.remote, &handle);
                BackendSpawnError {
                    message: "remote terminal spawn reply requires a valid pid".to_owned(),
                    cleanup,
                }
            })?;
        let remote_handle =
            match RemoteTerminalHandle::new(Arc::clone(&self.remote), handle.clone(), pid) {
                Ok(remote_handle) => remote_handle,
                Err(error) => {
                    let cleanup = terminate_and_dispose_terminal(&self.remote, &handle);
                    return Err(BackendSpawnError {
                        message: error,
                        cleanup,
                    });
                }
            };
        let session = LocalPtySession::new(remote_handle, self.config.session.clone());
        match startup_session(&session, dialect, self.config.session.timeout_ms) {
            Ok(()) => Ok(session),
            Err(error) => {
                let slot = LocalPtySession::close(&session);
                let cleanup = crate::terminal_session::wait_close(&slot)
                    .err()
                    .map(|error| format!("terminal-bash: startup cleanup failed: {error}"));
                Err(BackendSpawnError {
                    message: error,
                    cleanup,
                })
            }
        }
    }
}

impl TerminalBackend for RemoteTerminalBackend {
    fn backend_type(&self) -> &str {
        &self.type_word
    }

    fn spawn(&self, spec: &BackendSpawnSpec) -> Result<Arc<dyn BackendSession>, BackendSpawnError> {
        self.spawn_session(spec).map(|session| session as _)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use fr_wire::base64::encode_base64;

    #[test]
    fn mirror_preserves_byte_offsets_across_invalid_utf8() {
        let output = RemoteOutput::new();
        let raw = vec![0xff_u8, 0xfe, 0x41];
        output.update(&MirrorRead {
            text: String::from_utf8_lossy(&raw).into_owned(),
            next_offset: raw.len() as u64,
            lossy: false,
            spill_path: None,
            tail_base64: Some(encode_base64(&raw)),
            tail_base: Some(0),
        });
        let full = output.read_from(0);
        assert_eq!(full.text, String::from_utf8_lossy(&raw));
        assert_eq!(full.next_offset, raw.len() as u64);
        assert!(!full.lossy);
        let at_end = output.read_from(raw.len() as u64);
        assert_eq!(at_end.text, "");
        assert_eq!(at_end.next_offset, raw.len() as u64);

        // A tail whose base slid forward reports the dropped prefix lossily.
        output.update(&MirrorRead {
            text: "A".to_owned(),
            next_offset: 5,
            lossy: false,
            spill_path: None,
            tail_base64: Some(encode_base64(b"A")),
            tail_base: Some(4),
        });
        let lossy = output.read_from(0);
        assert_eq!(lossy.text, "A");
        assert!(lossy.lossy);
        assert_eq!(lossy.next_offset, 5);
    }
}

#[cfg(test)]
mod remote_terminal_tests {
    use std::collections::HashMap;
    use std::sync::{Arc, Mutex};
    use std::time::Duration;

    use fr_sandbox::seam::{SandboxExecutionPolicy, SandboxMode, SandboxPolicy};
    use serde_json::{Value, json};

    use super::{RemoteSubprocess, RemoteTerminalBackend};
    use crate::executors::{PolicyResolve, SandboxConfine};
    use crate::terminal_registry::{BackendSpawnSpec, TerminalBackend, TerminalRegistry};
    use crate::terminal_sanitize::CONTROLLED_PROMPT;
    use crate::terminal_session::wait_close;

    #[derive(Debug, Default)]
    struct FakeState {
        settled: bool,
        calls: Vec<(u32, Value)>,
    }

    #[derive(Debug, Default)]
    struct FakeRemote {
        state: Mutex<FakeState>,
    }

    impl FakeRemote {
        fn calls(&self) -> Vec<(u32, Value)> {
            self.state.lock().expect("lock").calls.clone()
        }
    }

    impl RemoteSubprocess for FakeRemote {
        fn call(&self, method: u32, payload: &Value) -> Result<Value, String> {
            let settled = {
                let mut state = self.state.lock().expect("lock");
                state.calls.push((method, payload.clone()));
                state.settled
            };
            match method {
                fr_wire::services::subprocess_ssh::METHOD_TERMINAL_SPAWN => {
                    Ok(json!({ "handle": "remote-terminal-1", "pid": 4242 }))
                }
                fr_wire::services::subprocess_ssh::METHOD_TERMINAL_READ => {
                    let from = payload.get("from").and_then(Value::as_u64).unwrap_or(0);
                    let text = if from == 0 {
                        format!("\u{1b}]133;D;0\u{7}{CONTROLLED_PROMPT}")
                    } else {
                        String::new()
                    };
                    Ok(json!({
                        "text": text,
                        "next_offset": if from == 0 { format!("\u{1b}]133;D;0\u{7}{CONTROLLED_PROMPT}").len() as u64 } else { from },
                        "lossy": false,
                    }))
                }
                fr_wire::services::subprocess_ssh::METHOD_TERMINAL_INSPECT => {
                    Ok(json!({ "processGroupId": 4242, "inputWaiting": false }))
                }
                fr_wire::services::subprocess_ssh::METHOD_TERMINAL_DONE => {
                    if settled {
                        Ok(json!({ "settled": true, "exit_code": 0 }))
                    } else {
                        std::thread::sleep(Duration::from_millis(5));
                        Ok(json!({ "settled": false }))
                    }
                }
                fr_wire::services::subprocess_ssh::METHOD_TERMINAL_TERMINATE => {
                    self.state.lock().expect("lock").settled = true;
                    Ok(json!({}))
                }
                fr_wire::services::subprocess_ssh::METHOD_TERMINAL_SIGNAL => Ok(json!(4242)),
                fr_wire::services::subprocess_ssh::METHOD_TERMINAL_WRITE
                | fr_wire::services::subprocess_ssh::METHOD_TERMINAL_RESIZE => Ok(json!({})),
                other => Err(format!("unexpected remote terminal method {other}")),
            }
        }
    }

    struct DangerPolicy;

    impl PolicyResolve for DangerPolicy {
        fn resolve_policy(&self) -> Result<SandboxExecutionPolicy, String> {
            Ok(SandboxExecutionPolicy {
                mode: SandboxMode::DangerFullAccess,
                workspace_root: "/".to_owned(),
                session_id: None,
                additional_writable_roots: None,
            })
        }

        fn default_mode(&self) -> Result<SandboxMode, String> {
            Ok(SandboxMode::DangerFullAccess)
        }
    }

    struct NoConfine;

    impl SandboxConfine for NoConfine {
        fn confine(
            &self,
            _argv: &[String],
            _policy: &SandboxPolicy,
        ) -> Result<fr_sandbox::seam::ConfinedArgv, String> {
            Err("the danger policy never confines".to_owned())
        }
    }

    #[test]
    fn remote_backend_spawns_and_closes_over_the_subprocess_terminal_face() {
        let remote = Arc::new(FakeRemote::default());
        let registry = Arc::new(TerminalRegistry::new(Box::new(|_owner| true)));
        let config =
            crate::terminal_bash::resolve_config(&crate::terminal_bash::RawBackendConfig {
                timeout_ms: Some(2_000),
                ..crate::terminal_bash::RawBackendConfig::default()
            })
            .expect("terminal config");
        let backend = RemoteTerminalBackend::new(
            config,
            Arc::new(NoConfine),
            Arc::new(DangerPolicy),
            registry,
            Arc::clone(&remote) as Arc<dyn RemoteSubprocess>,
        );
        let session = backend
            .spawn(&BackendSpawnSpec {
                session_id: "pty-1".to_owned(),
                owner: "owner-1".to_owned(),
                backend_type: "shell".to_owned(),
                name: None,
                cwd: Some("/tmp".to_owned()),
                interactive: false,
            })
            .expect("remote terminal spawns");
        assert_eq!(session.pid(), Some(4242));
        session.write_input("echo hi").expect("write");
        assert_eq!(session.signal("SIGINT").expect("signal"), 4242);
        let page = session.read(None, Some(10)).expect("read");
        assert!(page.text.contains(CONTROLLED_PROMPT), "{page:?}");
        let slot = crate::terminal_registry::BackendSession::close(session, "test");
        wait_close(&slot).expect("remote terminal closes");

        let calls = remote.calls();
        let spawn = calls
            .iter()
            .find(|(method, _)| *method == fr_wire::services::subprocess_ssh::METHOD_TERMINAL_SPAWN)
            .expect("spawn call");
        let argv = spawn.1["argv"].as_array().expect("argv array");
        assert_eq!(argv[0], json!("/bin/bash"));
        assert_eq!(spawn.1["cwd"], json!("/tmp"));
        assert_eq!(spawn.1["terminal_type"], json!("dumb"));
        let env: HashMap<String, String> = spawn.1["env"]
            .as_object()
            .expect("env object")
            .iter()
            .map(|(key, value)| {
                (
                    key.clone(),
                    value.as_str().expect("string env value").to_owned(),
                )
            })
            .collect();
        assert_eq!(
            env.get("FR_SESSION_ID").map(String::as_str),
            Some("owner-1")
        );
        assert_eq!(
            env.get("FR_PTY_SESSION_ID").map(String::as_str),
            Some("pty-1")
        );
        assert!(calls.iter().any(|(method, payload)| {
            *method == fr_wire::services::subprocess_ssh::METHOD_TERMINAL_WRITE
                && payload["data"] == json!("echo hi")
        }));
        assert!(calls.iter().any(|(method, payload)| {
            *method == fr_wire::services::subprocess_ssh::METHOD_TERMINAL_SIGNAL
                && payload["signal"] == json!("SIGINT")
        }));
    }
}
