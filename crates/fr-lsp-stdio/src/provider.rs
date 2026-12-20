// Rust guideline compliant 2026-11-14
//! The provider core (dsh `lsp-stdio/instance.ts` + `connection.ts` +
//! `index.ts`'s pool).
//!
//! One JSON-RPC connection over the subprocess face, one initialized
//! instance per canonical workspace, the transient `didOpen` → request →
//! `didClose` cycle, the cancel/teardown ladder, and the single
//! transport-failure retry.
//!
//! Every face is a trait so the whole ladder runs against a scripted fake
//! in tests; the plugin shell adapts the real vtable.

use std::collections::{BTreeMap, HashMap};
use std::sync::atomic::{AtomicBool, AtomicI64, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};

use fr_wire::services::lsp::LspOperation;
use serde_json::{Value, json};

use crate::config::ServerConfig;
use crate::framing::{MessageDecoder, encode_message};
use crate::translate::{
    negotiate_position_encoding, normalize_hover, normalize_locations, supports_operation,
    supports_transient_open,
};

/// One canonical workspace in the execution world (the fs face identity).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Workspace {
    /// Stable identity used for provider pooling.
    pub target_key: String,
    /// The canonical absolute path accepted as a subprocess cwd.
    pub canonical_path: String,
    /// The canonical `file:` URI sent at initialization.
    pub file_url: String,
}

/// One validated source and the exact URI sent to the server.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Source {
    /// Canonical file URI in the execution world's platform syntax.
    pub file_url: String,
    /// The complete UTF-8 text.
    pub text: String,
}

/// The filesystem seam (the plugin adapts the `fs` service face).
pub trait FsFace: Send + Sync {
    /// Resolve, validate, and canonicalize one workspace root.
    ///
    /// # Errors
    ///
    /// The resolution, stat, or directory-refusal text.
    fn canonicalize_workspace(&self, root: &str) -> Result<Workspace, String>;
    /// Resolve, contain, and read one byte-bounded source.
    ///
    /// # Errors
    ///
    /// The resolution, containment, read, or size-cap text.
    fn read_source(
        &self,
        path: &str,
        workspace: &Workspace,
        max_document_bytes: u64,
    ) -> Result<Source, String>;
}

/// One bounded read slice from a collected stream.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OutputSlice {
    /// The stream text from the requested offset.
    pub text: String,
    /// The whole-stream offset to resume from.
    pub next_offset: u64,
    /// Whether the stream has sealed (the process exited).
    pub sealed: bool,
}

/// The subprocess seam (the plugin adapts the `subprocess` service face).
pub trait SubprocessFace: Send + Sync {
    /// Spawn one fully-specified child; returns the handle id.
    ///
    /// # Errors
    ///
    /// The spawn refusal text.
    fn spawn(
        &self,
        argv: &[String],
        cwd: &str,
        env: &BTreeMap<String, String>,
        max_stdout_bytes: u64,
        max_stderr_bytes: u64,
        grace_ms: u64,
    ) -> Result<String, String>;
    /// Write one chunk to the streamed stdin pipe.
    ///
    /// # Errors
    ///
    /// The write refusal text.
    fn write_stdin(&self, handle: &str, data: &[u8]) -> Result<(), String>;
    /// Read one bounded stdout slice at an absolute offset.
    ///
    /// # Errors
    ///
    /// The read refusal text.
    fn read_output(&self, handle: &str, from: u64, timeout_ms: u64) -> Result<OutputSlice, String>;
    /// Wait for the child to settle within the budget.
    ///
    /// # Errors
    ///
    /// The wait refusal text.
    fn wait(&self, handle: &str, timeout_ms: u64) -> Result<bool, String>;
    /// Begin the managed-range termination.
    fn terminate(&self, handle: &str);
    /// Retire one settled handle row (the caller is done with it).
    fn dispose(&self, handle: &str);
    /// Resolve a bare PATH name or absolute path to an executable.
    ///
    /// # Errors
    ///
    /// The resolution refusal text.
    fn resolve_executable(&self, command: &str) -> Result<String, String>;
}

/// The cancellation probe (the tools `abort-state` read) for one call.
pub trait AbortProbe: Send + Sync {
    /// `(aborted, timeout_code)`, or the refusal text when the probe cannot
    /// reach the tools face.
    ///
    /// Unreachable is deliberately distinct from "not cancelled": cancellation
    /// is an optimization, and the body deadline is the bound that guarantees
    /// a query ends. Folding both into "not cancelled" hides the outage; folding
    /// both into a query failure turns a *different* plugin's outage into an
    /// LSP outage. The caller latches the probe off on the first refusal and
    /// lets the deadline be the sole bound.
    ///
    /// # Errors
    ///
    /// The refusal text when the probe cannot reach the tools face.
    fn state(&self, token: u64) -> Result<(bool, Option<String>), String>;
}

/// One call's cancellation watch over the probe.
///
/// The first unreachable answer latches the probe off, so an absent tools
/// service costs one cross-plugin call and one diagnostic instead of a poll
/// per wait slice for the rest of the query.
struct AbortWatch<'a> {
    probe: Option<(&'a dyn AbortProbe, u64)>,
    unavailable: bool,
}

impl<'a> AbortWatch<'a> {
    const fn new(probe: Option<(&'a dyn AbortProbe, u64)>) -> Self {
        Self {
            probe,
            unavailable: false,
        }
    }

    /// Whether the call was cancelled (or was cancelled with a timeout code,
    /// reported separately). `false` also covers "the probe cannot answer":
    /// the body deadline then owns the bound.
    fn cancelled(&mut self) -> Option<(bool, Option<String>)> {
        let (probe, token) = self.probe?;
        if self.unavailable {
            return None;
        }
        match probe.state(token) {
            Ok(verdict) => Some(verdict),
            Err(reason) => {
                self.unavailable = true;
                crate::diagnostics::line(format!(
                    "abort probe unavailable ({reason}); \
                     the query budget is the only cancellation bound for this call"
                ));
                None
            }
        }
    }
}

/// One query as the provider receives it.
#[derive(Debug, Clone)]
pub struct QueryRequest {
    /// Which semantic query to run.
    pub operation: LspOperation,
    /// The source file to query.
    pub file_path: String,
    /// The zero-based line.
    pub line: i64,
    /// The zero-based UTF-16 character.
    pub character: i64,
    /// The caller-supplied workspace root.
    pub workspace_root: String,
    /// The derived language id.
    pub language_id: String,
    /// The budget for the whole lifecycle (ms).
    pub timeout_ms: u64,
    /// The execution token the abort probe reads (`None`: no probe; the
    /// caller did not run under a tool dispatch).
    pub abort_token: Option<u64>,
}

/// How long one queue-acquire attempt parks before the abort probe is
/// re-checked (the queue wait must stay cancellable).
const QUEUE_POLL_SLICE_MS: Duration = Duration::from_millis(10);

/// How long one reply wait parks when an abort probe must be re-checked.
const WAIT_SLICE_MS: Duration = Duration::from_millis(50);

/// One reader poll window (ms): the subprocess face blocks at most this long
/// per `read_output`, so the reader loop re-checks its shutdown flag at this
/// cadence instead of spinning.
const READ_SLICE_MS: u64 = 100;

/// One provider failure (the dsh `LspError` codes).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProviderError {
    /// The stable routing code.
    pub code: &'static str,
    /// The message text.
    pub message: String,
    /// Whether the selected transport failed (the retry gate).
    pub transport: bool,
}

impl ProviderError {
    fn new(code: &'static str, message: impl Into<String>) -> Self {
        Self {
            code,
            message: message.into(),
            transport: false,
        }
    }

    fn transport(message: impl Into<String>) -> Self {
        Self {
            code: "LSP_TRANSPORT",
            message: message.into(),
            transport: true,
        }
    }

    /// A capability negotiation failure: not a transport fault, so retrying
    /// the same server would fail identically (the retry gate reads
    /// `transport`).
    fn unsupported_encoding(message: impl Into<String>) -> Self {
        Self::new("LSP_UNSUPPORTED_ENCODING", message)
    }
}

/// The numeric pending-table key of a response id: a number renders as
/// itself, a string only when it is the decimal spelling of one.
fn response_id_number(id: &Value) -> Option<i64> {
    match id {
        Value::Number(number) => number.as_i64(),
        Value::String(text) => text.parse::<i64>().ok(),
        _ => None,
    }
}

/// One in-flight JSON-RPC call.
#[derive(Debug, Default)]
struct Pending {
    result: Mutex<Option<Result<Value, String>>>,
    ready: Condvar,
}

impl Pending {
    /// Settles one in-flight call. **First completion wins**: a later
    /// completion (a response racing `mark_closed`, or a retry's drop) is
    /// discarded, because the caller may already have consumed the first
    /// outcome. `mark_closed` therefore never overwrites a reply that
    /// arrived first, and a reply never overwrites the close reason.
    fn complete(&self, outcome: Result<Value, String>) {
        {
            // Poison recovery: a panicked holder leaves plain data behind,
            // and a panic here would abort the host's `extern "C"` call.
            let mut slot = self
                .result
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            if slot.is_none() {
                *slot = Some(outcome);
            }
        }
        self.ready.notify_all();
    }

    fn wait(&self, timeout: Duration) -> Option<Result<Value, String>> {
        let deadline = Instant::now() + timeout;
        // Poison recovery: see `complete`.
        let mut slot = self
            .result
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        loop {
            if let Some(outcome) = slot.take() {
                return Some(outcome);
            }
            let now = Instant::now();
            if now >= deadline {
                return None;
            }
            // Poison recovery: the condvar may inherit a poisoned mutex
            // after a panicked waiter; the guarded data is plain.
            let (guard, _timeout) = self
                .ready
                .wait_timeout(slot, deadline - now)
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            slot = guard;
        }
    }
}

/// The wait terms of one request: the reply budget, the cancel probe, and
/// the caller-bounded cancel-grace (a dispose ladder bounds the grace; a
/// plain query keeps the configured kill grace).
struct WaitTerms<'a> {
    /// The reply budget.
    timeout: Duration,
    /// The execution token the abort probe reads.
    abort: Option<(&'a dyn AbortProbe, u64)>,
    /// The caller-bounded cancel-grace (`None`: the configured kill
    /// grace).
    grace_override: Option<Duration>,
}

/// The shared JSON-RPC endpoint state one connection and its reader thread
/// both hold.
struct ConnectionState {
    handle: String,
    decoder: Mutex<MessageDecoder>,
    pending: Mutex<HashMap<i64, Arc<Pending>>>,
    next_id: AtomicI64,
    close_reason: Mutex<Option<String>>,
    stop: Arc<AtomicBool>,
    subprocess: Arc<dyn SubprocessFace>,
    configuration: Value,
    kill_grace_ms: u64,
    shutdown_timeout_ms: u64,
    /// Serializes whole-frame stdin writes: the query thread (requests,
    /// cancel notices) and the reader thread (answers to server requests)
    /// share one pipe, and interleaved frames corrupt the stream
    /// (session.md item 29).
    write_lock: Mutex<()>,
}

impl ConnectionState {
    /// The pending table (poison-tolerant: plain data keyed by request id,
    /// and a panic must not escape the `extern "C"` entries that reach it).
    fn pending(&self) -> std::sync::MutexGuard<'_, HashMap<i64, Arc<Pending>>> {
        self.pending
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    fn close_reason(&self) -> Option<String> {
        self.close_reason
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clone()
    }

    fn mark_closed(&self, reason: String) {
        {
            // Poison recovery: plain `Option<String>` data (see
            // `ConnectionState::pending`).
            let mut slot = self
                .close_reason
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            if slot.is_none() {
                *slot = Some(reason);
            }
        }
        let pending: Vec<Arc<Pending>> =
            self.pending().drain().map(|(_, pending)| pending).collect();
        for pending in pending {
            pending.complete(Err("language server exited".to_owned()));
        }
    }

    fn write(&self, message: &Value) -> Result<(), String> {
        if let Some(reason) = self.close_reason() {
            return Err(reason);
        }
        let bytes = encode_message(message)?;
        // The encode happens outside the lock; only the byte write is
        // serialized, so a slow encode never blocks the other writer.
        let _serialized = self
            .write_lock
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        self.subprocess.write_stdin(&self.handle, &bytes)
    }

    /// Applies one frame (used by the reader thread).
    fn dispatch(&self, frame: &Value) {
        let id = frame.get("id");
        let method = frame.get("method").and_then(Value::as_str);
        match (method, id) {
            (Some(method), Some(id)) => self.answer_server_request(method, id, frame.get("params")),
            // LSP allows a response id to be a number OR a string. This
            // client only ever issues numeric ids, so a string id can only
            // be a server echoing its own request id shape; matching on the
            // numeric rendering keeps such a reply from being dropped on the
            // floor (it resolves no pending row, which is correct).
            (None, Some(id)) if id.is_number() || id.is_string() => {
                let Some(id) = response_id_number(id) else {
                    return;
                };
                let pending = self.pending().remove(&id);
                let Some(pending) = pending else {
                    return;
                };
                if let Some(error) = frame.get("error") {
                    let message = error
                        .get("message")
                        .and_then(Value::as_str)
                        .unwrap_or("LSP error response")
                        .to_owned();
                    pending.complete(Err(message));
                } else {
                    pending.complete(Ok(frame.get("result").cloned().unwrap_or(Value::Null)));
                }
            }
            _ => {}
        }
    }

    /// Answers one server request (dsh `answerServerRequest`).
    fn answer_server_request(&self, method: &str, id: &Value, params: Option<&Value>) {
        let (result, error) = match method {
            "workspace/configuration" => {
                let items = params
                    .and_then(|params| params.get("items"))
                    .and_then(Value::as_array)
                    .map_or(0, Vec::len);
                let answers: Vec<Value> = (0..items).map(|_| self.configuration.clone()).collect();
                (Some(Value::Array(answers)), None)
            }
            "window/workDoneProgress/create"
            | "client/registerCapability"
            | "client/unregisterCapability" => (Some(Value::Null), None),
            "workspace/applyEdit" => (
                None,
                Some("workspace/applyEdit is not permitted by this host".to_owned()),
            ),
            other => (None, Some(format!("unsupported server request: {other}"))),
        };
        let response = error.map_or_else(
            || json!({ "jsonrpc": "2.0", "id": id, "result": result }),
            |message| {
                json!({
                    "jsonrpc": "2.0",
                    "id": id,
                    "error": { "code": -32601, "message": message },
                })
            },
        );
        let _ = self.write(&response);
    }
}

/// One JSON-RPC endpoint over a spawned child (dsh `LspConnection`).
struct Connection {
    state: Arc<ConnectionState>,
    reader: Mutex<Option<std::thread::JoinHandle<()>>>,
}

impl Connection {
    fn spawn(
        executable: &str,
        config: &ServerConfig,
        workspace: &Workspace,
        subprocess: Arc<dyn SubprocessFace>,
    ) -> Result<Self, String> {
        let mut argv = vec![executable.to_owned()];
        argv.extend(config.args.iter().cloned());
        let handle = subprocess.spawn(
            &argv,
            &workspace.canonical_path,
            &config.env,
            config.max_message_bytes,
            config.max_stderr_bytes,
            config.kill_grace_ms,
        )?;
        let state = Arc::new(ConnectionState {
            handle,
            decoder: Mutex::new(MessageDecoder::new(config.max_message_bytes)),
            pending: Mutex::new(HashMap::new()),
            next_id: AtomicI64::new(1),
            close_reason: Mutex::new(None),
            stop: Arc::new(AtomicBool::new(false)),
            subprocess,
            configuration: config.configuration.clone(),
            kill_grace_ms: config.kill_grace_ms,
            shutdown_timeout_ms: config.shutdown_timeout_ms,
            write_lock: Mutex::new(()),
        });
        let reader_state = Arc::clone(&state);
        let stop = Arc::clone(&state.stop);
        let reader = match std::thread::Builder::new()
            .name("fr-lsp-stdio-reader".to_owned())
            .spawn(move || read_loop(&reader_state, &stop))
        {
            Ok(reader) => reader,
            Err(error) => {
                // The child is already running: a failed reader spawn must
                // retire it, or the process leaks for the host's lifetime
                // with no thread left to drain its pipes.
                retire_unread_child(&state);
                return Err(format!("reader spawn failed: {error}"));
            }
        };
        Ok(Self {
            state,
            reader: Mutex::new(Some(reader)),
        })
    }

    fn request(
        &self,
        method: &str,
        params: &Value,
        timeout: Duration,
        abort: Option<(&dyn AbortProbe, u64)>,
    ) -> Result<Value, ProviderError> {
        self.request_with_grace(method, params, timeout, abort, None)
    }

    /// One request whose cancel-grace can be bounded by the caller (the
    /// dispose ladder passes the remaining total budget; a plain query
    /// keeps the configured kill grace).
    fn request_with_grace(
        &self,
        method: &str,
        params: &Value,
        timeout: Duration,
        abort: Option<(&dyn AbortProbe, u64)>,
        grace_override: Option<Duration>,
    ) -> Result<Value, ProviderError> {
        let id = self.state.next_id.fetch_add(1, Ordering::Relaxed);
        let pending = Arc::new(Pending::default());
        self.state.pending().insert(id, Arc::clone(&pending));
        // Every return path retires its own row. A response removes it in
        // `dispatch`; a write failure, an expired budget, and the cancel
        // grace all leave the entry behind, which used to leak one
        // Mutex+Condvar per failed call for the lifetime of the instance.
        let outcome = self.await_reply(
            id,
            &pending,
            method,
            params,
            &WaitTerms {
                timeout,
                abort,
                grace_override,
            },
        );
        self.state.pending().remove(&id);
        outcome
    }

    /// Sends one request and waits for its reply (see [`Connection::request`]
    /// for the row lifetime).
    fn await_reply(
        &self,
        id: i64,
        pending: &Arc<Pending>,
        method: &str,
        params: &Value,
        terms: &WaitTerms<'_>,
    ) -> Result<Value, ProviderError> {
        let grace = terms
            .grace_override
            .unwrap_or_else(|| Duration::from_millis(self.state.kill_grace_ms));
        let mut watch = AbortWatch::new(terms.abort);
        self.state
            .write(&json!({
                "jsonrpc": "2.0",
                "id": id,
                "method": method,
                "params": params,
            }))
            .map_err(ProviderError::transport)?;
        let deadline = Instant::now() + terms.timeout;
        loop {
            let remaining = deadline.saturating_duration_since(Instant::now());
            if remaining.is_zero() {
                // The budget expired: cancel, give the server the bounded
                // grace, and tear the instance down when it does not
                // settle (the dsh cancel ladder). The error is not a
                // transport failure, so the caller's retry never doubles
                // a spent budget.
                let _ = self.state.write(&json!({
                    "jsonrpc": "2.0",
                    "method": "$/cancelRequest",
                    "params": { "id": id },
                }));
                if pending.wait(grace).is_none() {
                    self.state.subprocess.terminate(&self.state.handle);
                    self.state
                        .mark_closed("request cancelled past the grace".to_owned());
                }
                return Err(ProviderError::new(
                    "LSP_CANCEL_GRACE",
                    format!("{method} did not settle within the budget"),
                ));
            }
            // A 50 ms wake is only useful when an abort probe must be
            // re-checked; without one the wait can cover the whole remaining
            // budget in one park (session.md item 27).
            let slice = if terms.abort.is_some() {
                remaining.min(WAIT_SLICE_MS)
            } else {
                remaining
            };
            if let Some(outcome) = pending.wait(slice) {
                return outcome.map_err(ProviderError::transport);
            }
            if let Some((true, timeout_code)) = watch.cancelled() {
                let _ = self.state.write(&json!({
                    "jsonrpc": "2.0",
                    "method": "$/cancelRequest",
                    "params": { "id": id },
                }));
                // A bounded grace for the server to honor the cancel; an
                // unacknowledged request tears the instance down.
                if pending.wait(grace).is_none() {
                    self.state.subprocess.terminate(&self.state.handle);
                    self.state
                        .mark_closed("request cancelled past the grace".to_owned());
                }
                return Err(timeout_code.map_or_else(
                    || ProviderError::new("LSP_ABORTED", format!("{method} aborted")),
                    |code| {
                        ProviderError::new(
                            "LSP_CANCEL_GRACE",
                            format!("{method} aborted by timeout {code}"),
                        )
                    },
                ));
            }
        }
    }

    fn notify(&self, method: &str, params: &Value) -> Result<(), ProviderError> {
        self.state
            .write(&json!({ "jsonrpc": "2.0", "method": method, "params": params }))
            .map_err(ProviderError::transport)
    }

    /// The graceful teardown leg (the dsh `tearDown` shutdown/exit pair):
    /// the `shutdown` request with a zero cancel-grace (a server that never
    /// answers gets no second wait — the kill ladder is the bounded
    /// response), then the `exit` notification.
    ///
    /// Runs on its own thread from [`Connection::dispose`] so a wedged
    /// stdin write cannot park the whole ladder.
    fn run_graceful_shutdown(&self, timeout: Duration) {
        let _ = self.request_with_grace(
            "shutdown",
            &Value::Null,
            timeout,
            None,
            Some(Duration::ZERO),
        );
        let _ = self.notify("exit", &Value::Null);
    }

    fn dispose(&self) {
        // The whole ladder is bounded by the operator's own configured
        // budgets plus the reader-join bound — never a hard-coded ceiling
        // that would silently cut a configured graceful share (the dsh
        // `tearDown` arms `shutdownTimeoutMs`, then the kill graces, and
        // the fr join bound caps the one stage that used to be unbounded).
        // A best-effort bounded graceful shutdown, then termination. The
        // reader keeps running through the handshake (it delivers the
        // shutdown response) and stops right before the kill.
        //
        // The graceful leg carries its own budget (dsh `tearDown` arms
        // `shutdownTimeoutMs` for `shutdown`/`exit`/close and only then
        // falls through to `killGraceMs`); clamping it under a shared
        // timer made the configured graceful budget dead and shortened
        // the ladder for large servers.
        //
        // The graceful leg also runs on its own thread behind a join
        // bound. Its first step is a stdin write, and a write blocked on a
        // full pipe never consults the request deadline (the deadline only
        // starts once the frame is out), so awaiting it inline would park
        // teardown indefinitely while holding `write_lock` — the kill
        // ladder below would never start. A wedged leg is abandoned with a
        // diagnostic, exactly like the reader join.
        let timeout = Duration::from_millis(self.state.shutdown_timeout_ms.max(1));
        let graceful = Self {
            state: Arc::clone(&self.state),
            reader: Mutex::new(None),
        };
        let spawned = std::thread::Builder::new()
            .name("fr-lsp-graceful-shutdown".to_owned())
            .spawn(move || graceful.run_graceful_shutdown(timeout));
        match spawned {
            Ok(handle) => {
                let join_deadline =
                    Instant::now() + timeout + Duration::from_millis(READER_JOIN_BUDGET_MS);
                while !handle.is_finished() {
                    if Instant::now() >= join_deadline {
                        crate::diagnostics::line(format!(
                            "lsp-stdio graceful shutdown for {} did not settle within {:?}; \
                             proceeding to the kill ladder (a wedged stdin write is expected \
                             when the server stopped draining its pipe)",
                            self.state.handle,
                            timeout + Duration::from_millis(READER_JOIN_BUDGET_MS)
                        ));
                        break;
                    }
                    let _outcome = fr_timeout::WaitToken::new().wait_for(Duration::from_millis(5));
                }
                if handle.is_finished() {
                    let _ = handle.join();
                }
            }
            Err(error) => crate::diagnostics::line(format!(
                "lsp-stdio graceful shutdown thread for {} could not start ({error}); \
                 proceeding to the kill ladder",
                self.state.handle
            )),
        }
        self.state.stop.store(true, Ordering::Release);
        let _ = self
            .state
            .subprocess
            .wait(&self.state.handle, self.state.kill_grace_ms);
        self.state.subprocess.terminate(&self.state.handle);
        let _ = self
            .state
            .subprocess
            .wait(&self.state.handle, self.state.kill_grace_ms);
        // The connection is over: retire its handle row (dsh releases its
        // live entry with the connection; nothing else observes the end).
        self.state.subprocess.dispose(&self.state.handle);
        // The reader join is bounded: it exits on the stop flag once its
        // current read slice returns (the read slice is 100 ms), so the
        // poll covers every well-behaved reader. A reader still running
        // at the bound is parked inside a wedged host call; joining it
        // unbounded would hang the host teardown (the defect this ladder
        // exists to close), so it is abandoned with a diagnostic. The
        // residual: the abandoned thread's next `SubprocessFace` call
        // runs after this activation's teardown returned — outside the
        // seam's lifetime contract — logged here so the operator knows
        // why a late subprocess error can surface and that it is safe to
        // ignore.
        let reader = self
            .reader
            .lock()
            .unwrap_or_else(|error| {
                crate::diagnostics::line(format!(
                    "lsp-stdio reader lock poisoned during dispose of {}: \
                     recovering with the guarded handle",
                    self.state.handle
                ));
                std::sync::PoisonError::into_inner(error)
            })
            .take();
        if let Some(reader) = reader {
            let join_deadline = Instant::now() + Duration::from_millis(READER_JOIN_BUDGET_MS);
            while !reader.is_finished() {
                if Instant::now() >= join_deadline {
                    crate::diagnostics::line(format!(
                        "lsp-stdio reader thread for {} did not stop within \
                         {READER_JOIN_BUDGET_MS} ms; abandoning it (the child \
                         is terminated; a late subprocess error from it is \
                         expected and safe to ignore)",
                        self.state.handle
                    ));
                    return;
                }
                let _outcome = fr_timeout::WaitToken::new().wait_for(Duration::from_millis(5));
            }
            let _ = reader.join();
        }
    }
}

/// The reader-thread join's upper bound (the reader exits on the stop
/// flag within one 100 ms read slice; this bound covers a wedged reader
/// and abandons it, with a diagnostic, instead of hanging the teardown).
const READER_JOIN_BUDGET_MS: u64 = 500;

/// The reader thread: bounded stdout slices into the decoder, frames into
/// the dispatcher; a sealed stream (or a read failure) closes the
/// connection and fails every pending request.
fn read_loop(state: &Arc<ConnectionState>, stop: &AtomicBool) {
    let mut offset = 0_u64;
    while !stop.load(Ordering::Acquire) {
        match state
            .subprocess
            .read_output(&state.handle, offset, READ_SLICE_MS)
        {
            Ok(slice) => {
                offset = slice.next_offset;
                if !slice.text.is_empty() {
                    // Poison recovery: a panic mid-`push` can leave a torn
                    // frame in the buffer, so the guard itself stays but
                    // the breach is logged before decoding continues (the
                    // recovered decoder is the same plain buffer state the
                    // pre-panic stream had; a torn tail surfaces as a
                    // decode error that fails the connection).
                    let frames = {
                        let mut decoder = state.decoder.lock().unwrap_or_else(|error| {
                            crate::diagnostics::line(format!(
                                "lsp-stdio decoder lock poisoned ({error}); a \
                                 torn frame tail would surface as a decode error"
                            ));
                            std::sync::PoisonError::into_inner(error)
                        });
                        decoder.push(slice.text.as_bytes())
                    };
                    match frames {
                        Ok(frames) => {
                            for frame in frames {
                                state.dispatch(&frame);
                            }
                        }
                        Err(error) => {
                            state.mark_closed(error);
                            state.subprocess.terminate(&state.handle);
                            return;
                        }
                    }
                }
                if slice.sealed {
                    state.mark_closed("language server exited".to_owned());
                    return;
                }
            }
            Err(error) => {
                state.mark_closed(error);
                return;
            }
        }
    }
}

/// One initialized server process (dsh `LspInstance`).
struct Instance {
    connection: Connection,
    capabilities: Value,
    workspace_uri: String,
    disposed: AtomicBool,
    /// The next transient-open document version (each cycle advances it).
    open_versions: AtomicI64,
}

impl Instance {
    fn start(
        executable: &str,
        config: &ServerConfig,
        workspace: &Workspace,
        subprocess: Arc<dyn SubprocessFace>,
        timeout: Duration,
    ) -> Result<Self, ProviderError> {
        let connection = Connection::spawn(executable, config, workspace, subprocess)
            .map_err(ProviderError::transport)?;
        let result = connection
            .request(
                "initialize",
                &json!({
                    "processId": Value::Null,
                    "rootUri": workspace.file_url,
                    "workspaceFolders": [{ "uri": workspace.file_url, "name": "workspace" }],
                    "capabilities": client_capabilities(),
                    "initializationOptions": config.initialization_options,
                }),
                timeout,
                None,
            )
            .and_then(|result| {
                let capabilities = result.get("capabilities").cloned().unwrap_or(Value::Null);
                negotiate_position_encoding(
                    capabilities.get("positionEncoding").and_then(Value::as_str),
                )
                .map_err(ProviderError::unsupported_encoding)?;
                Ok(capabilities)
            });
        let capabilities = match result {
            Ok(capabilities) => capabilities,
            Err(error) => {
                connection.dispose();
                return Err(error);
            }
        };
        if let Err(error) = connection.notify("initialized", &json!({})) {
            connection.dispose();
            return Err(error);
        }
        Ok(Self {
            connection,
            capabilities,
            workspace_uri: workspace.file_url.clone(),
            disposed: AtomicBool::new(false),
            open_versions: AtomicI64::new(0),
        })
    }

    fn query(
        &self,
        request: &QueryRequest,
        source: &Source,
        timeout: Duration,
        abort: Option<(&dyn AbortProbe, u64)>,
    ) -> Result<Value, ProviderError> {
        if self.disposed.load(Ordering::Acquire) {
            return Err(ProviderError::new(
                "LSP_DISPOSED",
                "LSP instance was disposed",
            ));
        }
        if !supports_operation(&self.capabilities, request.operation) {
            return Err(ProviderError::new(
                "LSP_UNSUPPORTED_OPERATION",
                format!("server does not support {}", request.operation.label()),
            ));
        }
        if !supports_transient_open(self.capabilities.get("textDocumentSync")) {
            return Err(ProviderError::new(
                "LSP_UNSUPPORTED_OPERATION",
                "server does not support the transient textDocument/didOpen this host requires",
            ));
        }
        // Each transient open advances the document version: a server that
        // tracks open documents treats a repeated `version: 1` as a no-op
        // edit and can answer from the previous document's state.
        let version = self.open_versions.fetch_add(1, Ordering::Relaxed) + 1;
        self.connection
            .notify(
                "textDocument/didOpen",
                &json!({
                    "textDocument": {
                        "uri": source.file_url,
                        "languageId": request.language_id,
                        "version": version,
                        "text": source.text,
                    },
                }),
            )
            .inspect_err(|_| {
                self.disposed.store(true, Ordering::Release);
            })?;
        let mut params = json!({
            "textDocument": { "uri": source.file_url },
            "position": { "line": request.line, "character": request.character },
        });
        if request.operation == LspOperation::FindReferences {
            params["context"] = json!({ "includeDeclaration": true });
        }
        let outcome =
            self.connection
                .request(request.operation.request_method(), &params, timeout, abort);
        // The close notification does not replace the settled outcome, but a
        // failed close means the server still holds the document open: the
        // instance must not serve the next request from that stale state.
        if self
            .connection
            .notify(
                "textDocument/didClose",
                &json!({ "textDocument": { "uri": source.file_url } }),
            )
            .is_err()
        {
            self.disposed.store(true, Ordering::Release);
        }
        let payload = outcome?;
        if request.operation == LspOperation::Hover {
            let hover = normalize_hover(&payload)
                .map_err(|error| ProviderError::new("LSP_MALFORMED_RESPONSE", error))?;
            Ok(json!({ "kind": "hover", "hover": hover }))
        } else {
            let locations = normalize_locations(&payload)
                .map_err(|error| ProviderError::new("LSP_MALFORMED_RESPONSE", error))?;
            Ok(json!({
                "kind": "locations",
                "locations": locations,
                "resolvedWorkspaceUri": self.workspace_uri,
            }))
        }
    }

    fn dispose(&self) {
        if self.disposed.swap(true, Ordering::AcqRel) {
            return;
        }
        self.connection.dispose();
    }
}

/// Retires a spawned child no reader will drain (the failed-reader-spawn
/// path): terminate, bounded wait, dispose — in that order, so the handle
/// row is released only after the process is gone.
fn retire_unread_child(state: &ConnectionState) {
    state.subprocess.terminate(&state.handle);
    let _ = state.subprocess.wait(&state.handle, state.kill_grace_ms);
    state.subprocess.dispose(&state.handle);
}

/// The pre-I/O cancellation check: a cancelled call never starts I/O, and an
/// unreachable probe is not a cancellation (the deadline still bounds the
/// query).
fn cancelled_before_io(probe: &dyn AbortProbe, token: Option<u64>) -> bool {
    let Some(token) = token else {
        return false;
    };
    match probe.state(token) {
        Ok((aborted, _)) => aborted,
        Err(reason) => {
            crate::diagnostics::line(format!(
                "abort probe unavailable ({reason}); \
                 the query budget is the only cancellation bound for this call"
            ));
            false
        }
    }
}

/// The per-provider pool and query path (dsh `LocalLspProvider`).
pub struct Provider {
    config: ServerConfig,
    executable: String,
    fs: Arc<dyn FsFace>,
    subprocess: Arc<dyn SubprocessFace>,
    instances: Mutex<HashMap<String, Arc<Instance>>>,
    queues: Mutex<HashMap<String, Arc<Mutex<()>>>>,
    disposed: AtomicBool,
}

impl Provider {
    /// Builds one provider over resolved faces.
    #[must_use]
    pub fn new(
        config: ServerConfig,
        executable: String,
        fs: Arc<dyn FsFace>,
        subprocess: Arc<dyn SubprocessFace>,
    ) -> Self {
        Self {
            config,
            executable,
            fs,
            subprocess,
            instances: Mutex::new(HashMap::new()),
            queues: Mutex::new(HashMap::new()),
            disposed: AtomicBool::new(false),
        }
    }

    /// The configured extension to language map.
    #[must_use]
    pub const fn extension_to_language(&self) -> &BTreeMap<String, String> {
        &self.config.extension_to_language
    }

    /// Runs one query: canonicalize, read, then one serialized instance
    /// lifecycle with the single transport-failure retry.
    ///
    /// # Errors
    ///
    /// [`ProviderError`] for a workspace/source refusal, a capability
    /// refusal, a cancellation, or a transport failure that persisted
    /// through the retry.
    pub fn query(
        &self,
        request: &QueryRequest,
        abort: &dyn AbortProbe,
    ) -> Result<Value, ProviderError> {
        if self.disposed.load(Ordering::Acquire) {
            return Err(ProviderError::new(
                "LSP_DISPOSED",
                "lsp-stdio provider is disposed",
            ));
        }
        if cancelled_before_io(abort, request.abort_token) {
            return Err(ProviderError::new(
                "LSP_ABORTED",
                "query aborted before I/O",
            ));
        }
        let workspace = self
            .fs
            .canonicalize_workspace(&request.workspace_root)
            .map_err(|error| ProviderError::new("LSP_WORKSPACE_REQUIRED", error))?;
        let queue = {
            // Poison recovery: plain workspace-keyed rows (a panicked
            // holder must not abort the `extern "C"` caller).
            let mut queues = self
                .queues
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            Arc::clone(
                queues
                    .entry(workspace.target_key.clone())
                    .or_insert_with(|| Arc::new(Mutex::new(()))),
            )
        };
        let _serialized = Self::acquire_workspace_queue(&queue, request, abort)?;
        if self.disposed.load(Ordering::Acquire) {
            return Err(ProviderError::new(
                "LSP_DISPOSED",
                "lsp-stdio provider is disposed",
            ));
        }
        if cancelled_before_io(abort, request.abort_token) {
            return Err(ProviderError::new(
                "LSP_ABORTED",
                "query aborted before I/O",
            ));
        }
        let source = self
            .fs
            .read_source(
                &request.file_path,
                &workspace,
                self.config.max_document_bytes,
            )
            .map_err(|error| ProviderError::new("LSP_SOURCE", error))?;
        // One deadline for the whole lifecycle: the handshake below and the
        // request it serves draw from the same budget, so a slow initialize
        // cannot double the configured bound (session.md item 20).
        let deadline = Instant::now() + Duration::from_millis(request.timeout_ms);
        let mut can_retry = true;
        loop {
            // A transport that fails before the query (the handshake) takes
            // the same single retry as one that fails during it.
            let remaining = deadline.saturating_duration_since(Instant::now());
            if remaining.is_zero() {
                return Err(ProviderError::new(
                    "LSP_CANCEL_GRACE",
                    "the query budget was spent before the request",
                ));
            }
            let instance = match self.instance_for(&workspace, remaining) {
                Ok(instance) => instance,
                Err(error) if error.transport && can_retry => {
                    can_retry = false;
                    continue;
                }
                Err(error) => return Err(error),
            };
            let remaining = deadline.saturating_duration_since(Instant::now());
            let outcome = instance.query(
                request,
                &source,
                remaining,
                request
                    .abort_token
                    .map(|token| (abort as &dyn AbortProbe, token)),
            );
            if instance.disposed.load(Ordering::Acquire) {
                instance.dispose();
                self.evict_if_current(&workspace.target_key, &instance);
            }
            match outcome {
                Ok(result) => return Ok(result),
                Err(error) if error.transport && can_retry => {
                    can_retry = false;
                    self.evict_if_current(&workspace.target_key, &instance);
                    instance.dispose();
                }
                Err(error) => return Err(error),
            }
        }
    }

    /// Waits for the workspace queue with the abort probe re-checked
    /// between slices: a cancelled call must not block on the whole queue
    /// hold (the contract-deviation item).
    fn acquire_workspace_queue<'a>(
        queue: &'a Mutex<()>,
        request: &QueryRequest,
        abort: &dyn AbortProbe,
    ) -> Result<std::sync::MutexGuard<'a, ()>, ProviderError> {
        let deadline = Instant::now() + Duration::from_millis(request.timeout_ms);
        loop {
            match queue.try_lock() {
                Ok(guard) => return Ok(guard),
                Err(std::sync::TryLockError::Poisoned(poisoned)) => {
                    return Ok(poisoned.into_inner());
                }
                Err(std::sync::TryLockError::WouldBlock) => {
                    if cancelled_before_io(abort, request.abort_token) {
                        return Err(ProviderError::new(
                            "LSP_ABORTED",
                            "query aborted while waiting for the workspace queue",
                        ));
                    }
                    if Instant::now() >= deadline {
                        return Err(ProviderError::new(
                            "LSP_ABORTED",
                            "the workspace queue did not free within the budget",
                        ));
                    }
                    let _outcome = fr_timeout::WaitToken::new().wait_for(QUEUE_POLL_SLICE_MS);
                }
            }
        }
    }

    fn instance_for(
        &self,
        workspace: &Workspace,
        timeout: Duration,
    ) -> Result<Arc<Instance>, ProviderError> {
        let existing = {
            // Poison recovery: plain instance rows (see `queues`).
            let mut instances = self
                .instances
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            match instances.get(&workspace.target_key) {
                Some(instance) if !instance.disposed.load(Ordering::Acquire) => {
                    Some(Arc::clone(instance))
                }
                Some(_) => {
                    instances.remove(&workspace.target_key);
                    None
                }
                None => None,
            }
        };
        if let Some(instance) = existing {
            return Ok(instance);
        }
        let instance = Arc::new(Instance::start(
            &self.executable,
            &self.config,
            workspace,
            Arc::clone(&self.subprocess),
            timeout,
        )?);
        self.instances
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .insert(workspace.target_key.clone(), Arc::clone(&instance));
        Ok(instance)
    }

    fn evict_if_current(&self, target_key: &str, instance: &Arc<Instance>) {
        // Poison recovery: plain instance rows (see `queues`).
        let mut instances = self
            .instances
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if instances
            .get(target_key)
            .is_some_and(|current| Arc::ptr_eq(current, instance))
        {
            instances.remove(target_key);
        }
    }

    /// Disposes every live instance and refuses further queries.
    pub fn dispose_all(&self) {
        self.disposed.store(true, Ordering::Release);
        // Poison recovery: the drained rows are plain data and this runs
        // inside the host's `extern "C"` teardown.
        let instances: Vec<Arc<Instance>> = self
            .instances
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .drain()
            .map(|(_, instance)| instance)
            .collect();
        for instance in instances {
            instance.dispose();
        }
    }
}

impl std::fmt::Debug for Provider {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Provider")
            .field("command", &self.config.command)
            .field(
                "extensions",
                &self.config.extension_to_language.keys().collect::<Vec<_>>(),
            )
            .finish_non_exhaustive()
    }
}

/// The client capabilities advertised at `initialize` (dsh verbatim):
/// UTF-16 positions, workspace folders and configuration, markdown/plaintext
/// hover, and link support for definition/implementation.
fn client_capabilities() -> Value {
    json!({
        "general": { "positionEncodings": ["utf-16"] },
        "workspace": { "workspaceFolders": true, "configuration": true },
        "textDocument": {
            "synchronization": { "dynamicRegistration": false },
            "hover": { "contentFormat": ["markdown", "plaintext"] },
            "definition": { "linkSupport": true },
            "implementation": { "linkSupport": true },
            "references": {},
        },
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    use serde_json::json;

    /// The scripted server state behind one fake handle.
    #[derive(Debug, Default)]
    struct FakeHandle {
        written: Vec<Value>,
        outbound: Vec<u8>,
        sealed: bool,
        terminated: bool,
    }

    /// The scripted server responder behind one fake faces bundle.
    type Script = Box<dyn Fn(&Value) -> Option<Value> + Send + Sync>;

    /// The scripted faces: one server script answers each written frame.
    struct FakeFaces {
        handles: Mutex<Vec<FakeHandle>>,
        decoder: Mutex<MessageDecoder>,
        script: Script,
        pub aborted: Arc<Mutex<Vec<(u64, bool)>>>,
        pub spawns: Arc<Mutex<usize>>,
        pub fail_reads: Arc<Mutex<usize>>,
        pub fail_writes: Arc<Mutex<usize>>,
        /// Whether the scripted abort probe reports an outage.
        pub probe_unavailable: Arc<Mutex<bool>>,
        /// When set, every `read_output` parks past the reader-join
        /// budget (the wedged-server fixture for the bounded join).
        pub wedge_reads: Arc<Mutex<bool>>,
        /// When set, the first `write_stdin` after arming parks the whole
        /// graceful-shutdown leg (a full pipe the server never drains).
        pub wedge_writes: Arc<Mutex<bool>>,
        /// Writes currently in flight; a value above one means two callers
        /// reached the pipe concurrently (the interleaving hazard).
        concurrent_writes: Arc<Mutex<usize>>,
        /// The largest observed concurrency of `write_stdin`.
        pub max_concurrent_writes: Arc<Mutex<usize>>,
    }

    impl FakeFaces {
        fn new(script: impl Fn(&Value) -> Option<Value> + Send + Sync + 'static) -> Arc<Self> {
            Arc::new(Self {
                handles: Mutex::new(Vec::new()),
                decoder: Mutex::new(MessageDecoder::new(4_000_000)),
                script: Box::new(script),
                aborted: Arc::new(Mutex::new(Vec::new())),
                spawns: Arc::new(Mutex::new(0)),
                fail_reads: Arc::new(Mutex::new(0)),
                fail_writes: Arc::new(Mutex::new(0)),
                probe_unavailable: Arc::new(Mutex::new(false)),
                wedge_reads: Arc::new(Mutex::new(false)),
                wedge_writes: Arc::new(Mutex::new(false)),
                concurrent_writes: Arc::new(Mutex::new(0)),
                max_concurrent_writes: Arc::new(Mutex::new(0)),
            })
        }

        fn write_stdin_inner(&self, handle: &str, data: &[u8]) -> Result<(), String> {
            if *self.wedge_writes.lock().expect("wedge writes lock") {
                // A full pipe the server never drains: the write parks past
                // any request deadline (the dispose-shutdown fixture).
                std::thread::sleep(Duration::from_secs(30));
            }
            let failing = {
                let mut remaining = self.fail_writes.lock().expect("fail writes lock");
                if *remaining > 0 {
                    *remaining -= 1;
                    true
                } else {
                    false
                }
            };
            if failing {
                return Err("scripted write failure".to_owned());
            }
            let index = self.handle_index(handle);
            let frames = self
                .decoder
                .lock()
                .expect("decoder lock")
                .push(data)
                .map_err(|error| format!("fake decode: {error}"))?;
            let mut handles = self.handles.lock().expect("handles lock");
            {
                let entry = &mut handles[index];
                for frame in frames {
                    entry.written.push(frame.clone());
                    if let Some(response) = (self.script)(&frame) {
                        entry
                            .outbound
                            .extend_from_slice(&encode_message(&response).expect("encode"));
                    }
                }
            }
            drop(handles);
            Ok(())
        }

        fn handle_index(&self, handle: &str) -> usize {
            self.handles
                .lock()
                .expect("handles lock")
                .iter()
                .enumerate()
                .position(|(index, _)| format!("fake-{index}") == handle)
                .expect("known handle")
        }
    }

    impl SubprocessFace for FakeFaces {
        fn spawn(
            &self,
            _argv: &[String],
            cwd: &str,
            _env: &BTreeMap<String, String>,
            _max_stdout_bytes: u64,
            _max_stderr_bytes: u64,
            _grace_ms: u64,
        ) -> Result<String, String> {
            *self.spawns.lock().expect("spawns lock") += 1;
            let _ = cwd;
            let id = {
                let mut handles = self.handles.lock().expect("handles lock");
                let id = format!("fake-{}", handles.len());
                handles.push(FakeHandle::default());
                id
            };
            Ok(id)
        }

        fn write_stdin(&self, handle: &str, data: &[u8]) -> Result<(), String> {
            let current = {
                let mut count = self.concurrent_writes.lock().expect("concurrency lock");
                *count += 1;
                *count
            };
            {
                let mut peak = self.max_concurrent_writes.lock().expect("peak lock");
                if current > *peak {
                    *peak = current;
                }
            }
            let result = self.write_stdin_inner(handle, data);
            *self.concurrent_writes.lock().expect("concurrency lock") -= 1;
            result
        }

        fn read_output(
            &self,
            handle: &str,
            from: u64,
            timeout_ms: u64,
        ) -> Result<OutputSlice, String> {
            let _ = timeout_ms;
            if *self.wedge_reads.lock().expect("wedge lock") {
                // The wedged server: the reader parks far past the join
                // budget and never observes the stop flag.
                std::thread::sleep(Duration::from_secs(30));
            }
            let fail = {
                let mut remaining = self.fail_reads.lock().expect("fail lock");
                if *remaining > 0 {
                    *remaining -= 1;
                    true
                } else {
                    false
                }
            };
            if fail {
                return Err("scripted read failure".to_owned());
            }
            let index = self.handle_index(handle);
            let handles = self.handles.lock().expect("handles lock");
            let entry = &handles[index];
            let start = usize::try_from(from)
                .unwrap_or(usize::MAX)
                .min(entry.outbound.len());
            let text = String::from_utf8_lossy(&entry.outbound[start..]).into_owned();
            let slice = OutputSlice {
                text,
                next_offset: entry.outbound.len() as u64,
                sealed: entry.sealed,
            };
            drop(handles);
            Ok(slice)
        }

        fn wait(&self, _handle: &str, timeout_ms: u64) -> Result<bool, String> {
            let _ = timeout_ms;
            Ok(true)
        }

        fn terminate(&self, handle: &str) {
            let index = self.handle_index(handle);
            self.handles.lock().expect("handles lock")[index].terminated = true;
        }

        fn dispose(&self, _handle: &str) {}

        fn resolve_executable(&self, command: &str) -> Result<String, String> {
            Ok(command.to_owned())
        }
    }

    impl FsFace for FakeFaces {
        fn canonicalize_workspace(&self, root: &str) -> Result<Workspace, String> {
            Ok(Workspace {
                target_key: root.to_owned(),
                canonical_path: root.to_owned(),
                file_url: format!("file://{root}"),
            })
        }

        fn read_source(
            &self,
            path: &str,
            _workspace: &Workspace,
            _max_document_bytes: u64,
        ) -> Result<Source, String> {
            Ok(Source {
                file_url: format!("file://{}", path.trim_start_matches('/')),
                text: "source".to_owned(),
            })
        }
    }

    impl AbortProbe for FakeFaces {
        fn state(&self, token: u64) -> Result<(bool, Option<String>), String> {
            // The scripted probe also carries its own outage switch (the
            // `unavailable` flag models an absent tools service).
            if *self.probe_unavailable.lock().expect("probe lock") {
                return Err("scripted probe outage".to_owned());
            }
            let entries = self.aborted.lock().expect("abort lock");
            Ok(entries
                .iter()
                .find(|(id, _)| *id == token)
                .map_or((false, None), |(_, aborted)| (*aborted, None)))
        }
    }

    fn server_config() -> ServerConfig {
        ServerConfig {
            command: "fake-ls".to_owned(),
            extension_to_language: BTreeMap::from([(".rs".to_owned(), "rust".to_owned())]),
            args: Vec::new(),
            env: BTreeMap::new(),
            initialization_options: Value::Null,
            configuration: json!({"answer": 1}),
            max_message_bytes: 4_000_000,
            max_stderr_bytes: 1_000,
            max_document_bytes: 4_000_000,
            shutdown_timeout_ms: 200,
            kill_grace_ms: 100,
        }
    }

    fn request() -> QueryRequest {
        QueryRequest {
            operation: LspOperation::GoToDefinition,
            file_path: "src/main.rs".to_owned(),
            line: 2,
            character: 4,
            workspace_root: "/ws".to_owned(),
            language_id: "rust".to_owned(),
            timeout_ms: 2_000,
            abort_token: Some(7),
        }
    }

    /// The default script: a capable server answering initialize and the
    /// four document requests.
    fn capable(operation_result: Value) -> impl Fn(&Value) -> Option<Value> + Send + Sync {
        move |frame| {
            let method = frame.get("method").and_then(Value::as_str)?;
            let id = frame.get("id")?.clone();
            let result = match method {
                "initialize" => json!({
                    "capabilities": {
                        "definitionProvider": true,
                        "referencesProvider": true,
                        "implementationProvider": true,
                        "hoverProvider": true,
                        "textDocumentSync": 1,
                    },
                }),
                "shutdown" => Value::Null,
                "textDocument/definition"
                | "textDocument/references"
                | "textDocument/implementation" => operation_result.clone(),
                "textDocument/hover" => json!({"contents": {"kind": "markdown", "value": "doc"}}),
                _ => return None,
            };
            Some(json!({"jsonrpc": "2.0", "id": id, "result": result}))
        }
    }

    fn build_provider(faces: &Arc<FakeFaces>) -> Provider {
        Provider::new(
            server_config(),
            "fake-ls".to_owned(),
            Arc::clone(faces) as Arc<dyn FsFace>,
            Arc::clone(faces) as Arc<dyn SubprocessFace>,
        )
    }

    fn writes(faces: &Arc<FakeFaces>) -> Vec<Value> {
        faces.handles.lock().expect("handles lock")[0]
            .written
            .clone()
    }

    /// initialize advertises the client capabilities, negotiates utf-16,
    /// and sends the initialized notification.
    #[test]
    fn lsp_stdio_initialize_negotiates_utf16() {
        let faces = FakeFaces::new(capable(json!(null)));
        let source = Source {
            file_url: "file:///ws/src/main.rs".to_owned(),
            text: "source".to_owned(),
        };
        let instance = Instance::start(
            "fake-ls",
            &server_config(),
            &Workspace {
                target_key: "/ws".to_owned(),
                canonical_path: "/ws".to_owned(),
                file_url: "file:///ws".to_owned(),
            },
            Arc::clone(&faces) as Arc<dyn SubprocessFace>,
            Duration::from_millis(500),
        )
        .expect("initialize");
        let written = writes(&faces);
        let initialize = written
            .iter()
            .find(|frame| frame.get("method") == Some(&json!("initialize")))
            .expect("initialize frame");
        assert_eq!(initialize["params"]["processId"], Value::Null);
        assert_eq!(initialize["params"]["rootUri"], json!("file:///ws"));
        assert_eq!(
            initialize["params"]["capabilities"]["general"]["positionEncodings"],
            json!(["utf-16"])
        );
        assert!(
            written
                .iter()
                .any(|frame| frame.get("method") == Some(&json!("initialized")))
        );
        let _ = source;
        instance.dispose();
    }

    /// An encoding the host cannot serve is a capability refusal, not a
    /// transport fault: retrying the same server would fail identically
    /// (session.md item 22).
    #[test]
    fn lsp_stdio_unsupported_encoding_is_not_a_transport_failure() {
        let faces = FakeFaces::new(|frame| {
            let method = frame.get("method").and_then(Value::as_str)?;
            let id = frame.get("id")?.clone();
            (method == "initialize").then(|| {
                json!({
                    "jsonrpc": "2.0",
                    "id": id,
                    "result": { "capabilities": { "positionEncoding": "utf-32" } },
                })
            })
        });
        let error = match Instance::start(
            "fake-ls",
            &server_config(),
            &Workspace {
                target_key: "/ws".to_owned(),
                canonical_path: "/ws".to_owned(),
                file_url: "file:///ws".to_owned(),
            },
            Arc::clone(&faces) as Arc<dyn SubprocessFace>,
            Duration::from_millis(500),
        ) {
            Ok(_instance) => panic!("utf-32 is unsupported"),
            Err(error) => error,
        };
        assert_eq!(error.code, "LSP_UNSUPPORTED_ENCODING");
        assert!(!error.transport, "the retry gate must not re-run this");
    }

    /// Two transient cycles advance the document version, so a server that
    /// tracks open documents sees a real re-open (session.md item 24).
    #[test]
    fn lsp_stdio_transient_open_advances_the_version() {
        let faces = FakeFaces::new(capable(json!(null)));
        let provider = build_provider(&faces);
        let _ = provider.query(&request(), faces.as_ref()).expect("first");
        let _ = provider.query(&request(), faces.as_ref()).expect("second");
        let versions: Vec<Value> = writes(&faces)
            .iter()
            .filter(|frame| frame.get("method") == Some(&json!("textDocument/didOpen")))
            .map(|frame| frame["params"]["textDocument"]["version"].clone())
            .collect();
        assert_eq!(versions, vec![json!(1), json!(2)]);
    }

    /// A response whose id is a string still resolves the pending row when
    /// it spells the numeric id, instead of being dropped (session.md
    /// item 23).
    #[test]
    fn lsp_stdio_string_response_id_resolves_the_pending_row() {
        let faces = FakeFaces::new(|frame| {
            let method = frame.get("method").and_then(Value::as_str)?;
            let id = frame.get("id")?.clone();
            Some(match method {
                "initialize" => json!({
                    "jsonrpc": "2.0",
                    "id": id,
                    "result": { "capabilities": {
                        "definitionProvider": true,
                        "hoverProvider": true,
                        "textDocumentSync": 1,
                    } },
                }),
                // The operation reply echoes its id as a string (the
                // string form a permissive server may use).
                "textDocument/definition" => json!({
                    "jsonrpc": "2.0",
                    "id": id.as_i64().map_or_else(String::new, |value| value.to_string()),
                    "result": [],
                }),
                "textDocument/hover" => json!({
                    "jsonrpc": "2.0",
                    "id": id.as_i64().map_or_else(String::new, |value| value.to_string()),
                    "result": {"contents": {"kind": "markdown", "value": "doc"}},
                }),
                _ => return None,
            })
        });
        let provider = build_provider(&faces);
        let mut request = request();
        request.operation = LspOperation::GoToDefinition;
        let result = provider.query(&request, faces.as_ref()).expect("resolved");
        assert_eq!(result["kind"], json!("locations"));
    }

    /// A query waiting for the workspace queue answers cancellation within
    /// one poll slice instead of blocking on the whole queue hold (the
    /// contract-deviation item). The probe reports "live" until the query is
    /// already waiting, so the cancellation can only be observed by the
    /// queue-wait poll.
    #[test]
    fn lsp_stdio_queue_wait_honours_the_abort_probe() {
        /// Reports live for the first `live_calls` probes, then aborted.
        struct LateProbe {
            live_calls: std::sync::atomic::AtomicUsize,
        }

        impl AbortProbe for LateProbe {
            fn state(&self, _token: u64) -> Result<(bool, Option<String>), String> {
                let seen = self
                    .live_calls
                    .fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                Ok((seen >= 1, None))
            }
        }

        let faces = FakeFaces::new(capable(json!(null)));
        let provider = Arc::new(build_provider(&faces));
        let queue = {
            let mut queues = provider.queues.lock().unwrap_or_else(|_| panic!("queues"));
            Arc::clone(
                queues
                    .entry("/ws".to_owned())
                    .or_insert_with(|| Arc::new(Mutex::new(()))),
            )
        };
        let held = std::thread::spawn(move || {
            let _guard = queue.lock().expect("hold the queue");
            std::thread::sleep(Duration::from_secs(2));
        });
        std::thread::sleep(Duration::from_millis(20));
        let probe = LateProbe {
            live_calls: std::sync::atomic::AtomicUsize::new(0),
        };
        let started = Instant::now();
        let error = provider
            .query(&request(), &probe)
            .expect_err("aborted during the wait");
        assert_eq!(error.code, "LSP_ABORTED");
        assert!(
            started.elapsed() < Duration::from_millis(500),
            "answered within a slice, not after the queue hold"
        );
        held.join().expect("holder thread");
    }

    /// Concurrent writers never reach the pipe at once: the write lock
    /// serializes whole frames, so a query thread and the reader thread
    /// cannot interleave bytes (session.md item 29).
    #[test]
    fn lsp_stdio_stdin_writes_are_serialized() {
        let faces = FakeFaces::new(capable(json!(null)));
        let connection = Connection::spawn(
            "fake-ls",
            &server_config(),
            &Workspace {
                target_key: "/ws".to_owned(),
                canonical_path: "/ws".to_owned(),
                file_url: "file:///ws".to_owned(),
            },
            Arc::clone(&faces) as Arc<dyn SubprocessFace>,
        )
        .expect("spawn");
        let state = Arc::clone(&connection.state);
        let connection = Arc::new(connection);
        let mut threads = Vec::new();
        for index in 0..8 {
            let state = Arc::clone(&state);
            threads.push(std::thread::spawn(move || {
                for _ in 0..25 {
                    state
                        .write(&json!({
                            "jsonrpc": "2.0",
                            "id": index,
                            "method": "probe",
                            "params": {},
                        }))
                        .expect("write");
                }
            }));
        }
        for thread in threads {
            thread.join().expect("thread");
        }
        assert_eq!(
            *faces.max_concurrent_writes.lock().expect("peak lock"),
            1,
            "concurrent writes must be serialized"
        );
        connection.dispose();
    }

    /// A failed reader spawn retires the already-running child: terminate
    /// then a bounded wait, so no orphan process outlives the instance
    /// (session.md item 28). The spawn failure itself is not constructible
    /// in-process, so the retirement leg is exercised directly.
    #[test]
    fn lsp_stdio_failed_reader_spawn_retires_the_child() {
        let faces = FakeFaces::new(capable(json!(null)));
        let state = ConnectionState {
            handle: "fake-0".to_owned(),
            decoder: Mutex::new(MessageDecoder::new(4096)),
            pending: Mutex::new(HashMap::new()),
            next_id: AtomicI64::new(1),
            close_reason: Mutex::new(None),
            stop: Arc::new(AtomicBool::new(false)),
            subprocess: Arc::clone(&faces) as Arc<dyn SubprocessFace>,
            configuration: Value::Null,
            kill_grace_ms: 10,
            shutdown_timeout_ms: 10,
            write_lock: Mutex::new(()),
        };
        // The handle row exists before retirement (as it would after spawn).
        faces
            .handles
            .lock()
            .expect("handles")
            .push(FakeHandle::default());
        super::retire_unread_child(&state);
        assert!(
            faces.handles.lock().expect("handles")[0].terminated,
            "the child is terminated, not leaked"
        );
    }

    /// The transient cycle: didOpen, the request (references carries the
    /// declaration flag), didClose, and the normalized result.
    #[test]
    fn lsp_stdio_transient_open_and_request_shape() {
        let faces = FakeFaces::new(capable(json!([
            {"uri": "file:///ws/src/main.rs", "range": {"start": {"line": 1, "character": 2}, "end": {"line": 1, "character": 3}}}
        ])));
        let provider = build_provider(&faces);
        let mut request = request();
        request.operation = LspOperation::FindReferences;
        let result = provider.query(&request, faces.as_ref()).expect("query");
        assert_eq!(result["kind"], json!("locations"));
        assert_eq!(result["resolvedWorkspaceUri"], json!("file:///ws"));
        assert_eq!(result["locations"][0]["range"]["start"]["line"], json!(1));
        let written = writes(&faces);
        let open = written
            .iter()
            .find(|frame| frame.get("method") == Some(&json!("textDocument/didOpen")))
            .expect("didOpen");
        assert_eq!(open["params"]["textDocument"]["languageId"], json!("rust"));
        assert_eq!(open["params"]["textDocument"]["version"], json!(1));
        let references = written
            .iter()
            .find(|frame| frame.get("method") == Some(&json!("textDocument/references")))
            .expect("references request");
        assert_eq!(
            references["params"]["context"]["includeDeclaration"],
            json!(true)
        );
        assert!(
            written
                .iter()
                .any(|frame| frame.get("method") == Some(&json!("textDocument/didClose")))
        );
        provider.dispose_all();
    }

    /// A server without the operation capability refuses with
    /// `LSP_UNSUPPORTED_OPERATION` before opening a document.
    #[test]
    fn lsp_stdio_unsupported_operation_refused() {
        let faces = FakeFaces::new(|frame| {
            let method = frame.get("method").and_then(Value::as_str)?;
            let id = frame.get("id")?.clone();
            let result = match method {
                "initialize" => json!({
                    "capabilities": {"definitionProvider": true, "textDocumentSync": 1},
                }),
                "shutdown" => Value::Null,
                _ => return None,
            };
            Some(json!({"jsonrpc": "2.0", "id": id, "result": result}))
        });
        let provider = build_provider(&faces);
        let mut request = request();
        request.operation = LspOperation::Hover;
        let error = provider
            .query(&request, faces.as_ref())
            .expect_err("unsupported");
        assert_eq!(error.code, "LSP_UNSUPPORTED_OPERATION");
        assert!(
            !writes(&faces)
                .iter()
                .any(|frame| frame.get("method") == Some(&json!("textDocument/didOpen")))
        );
        provider.dispose_all();
    }

    /// A transport failure retries once with a fresh process; the second
    /// failure is reported.
    #[test]
    fn lsp_stdio_retries_transport_failure_once() {
        let faces = FakeFaces::new(capable(json!([
            {"uri": "file:///ws/a.rs", "range": {"start": {"line": 0, "character": 0}, "end": {"line": 0, "character": 1}}}
        ])));
        let provider = build_provider(&faces);
        *faces.fail_reads.lock().expect("fail lock") = 1;
        let result = provider.query(&request(), faces.as_ref()).expect("retried");
        assert_eq!(result["kind"], json!("locations"));
        assert_eq!(*faces.spawns.lock().expect("spawns"), 2, "one retry");
        // The second failure is reported: a permanent read failure now.
        let faces = FakeFaces::new(|frame| {
            if frame.get("method") == Some(&json!("initialize")) {
                return Some(
                    json!({"jsonrpc": "2.0", "id": frame.get("id")?.clone(), "result": {"capabilities": {}}}),
                );
            }
            None
        });
        let provider2 = build_provider(&faces);
        *faces.fail_reads.lock().expect("fail lock") = usize::MAX;
        let error = provider2
            .query(&request(), faces.as_ref())
            .expect_err("fails");
        assert!(error.transport);
        assert_eq!(*faces.spawns.lock().expect("spawns"), 2);
    }

    /// The abort ladder: a pre-aborted call produces no I/O; an abort while
    /// the request is in flight cancels and settles.
    #[test]
    fn lsp_stdio_abort_ladder() {
        // Pre-aborted: no spawn at all.
        let faces = FakeFaces::new(capable(json!(null)));
        *faces.aborted.lock().expect("abort lock") = vec![(7, true)];
        let provider = build_provider(&faces);
        let error = provider
            .query(&request(), faces.as_ref())
            .expect_err("pre-aborted");
        assert_eq!(error.code, "LSP_ABORTED");
        assert_eq!(*faces.spawns.lock().expect("spawns"), 0);
        provider.dispose_all();
        // Aborted while waiting: the request is cancelled and the error is
        // the abort code.
        let faces = FakeFaces::new(|frame| {
            let method = frame.get("method").and_then(Value::as_str)?;
            let id = frame.get("id")?.clone();
            match method {
                "initialize" => Some(json!({"jsonrpc": "2.0", "id": id, "result": {
                    "capabilities": {"definitionProvider": true, "textDocumentSync": 1},
                }})),
                // The definition request never answers (the server ignores
                // it); the abort probe must end the wait.
                _ => None,
            }
        });
        let provider = build_provider(&faces);
        let abort = Arc::clone(&faces);
        let worker = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(150));
            *abort.aborted.lock().expect("abort lock") = vec![(7, true)];
        });
        let mut request = request();
        request.timeout_ms = 5_000;
        let error = provider
            .query(&request, faces.as_ref())
            .expect_err("aborted");
        assert_eq!(error.code, "LSP_ABORTED");
        worker.join().expect("worker");
        provider.dispose_all();
    }

    /// An unreachable abort probe is not a cancellation and does not fail
    /// the query: the body deadline stays the sole bound, and the outage is
    /// reported once per call instead of once per wait slice.
    #[test]
    fn lsp_stdio_probe_outage_keeps_the_body_deadline() {
        let faces = FakeFaces::new(|frame| {
            let method = frame.get("method").and_then(Value::as_str)?;
            let id = frame.get("id")?.clone();
            let result = match method {
                "initialize" => json!({
                    "capabilities": {"definitionProvider": true, "textDocumentSync": 1},
                }),
                "textDocument/definition" => json!([{"uri": "file:///ws/a.rs", "range": {
                    "start": {"line": 0, "character": 0},
                    "end": {"line": 0, "character": 1},
                }}]),
                _ => return None,
            };
            Some(json!({"jsonrpc": "2.0", "id": id, "result": result}))
        });
        *faces.probe_unavailable.lock().expect("probe lock") = true;
        let provider = build_provider(&faces);
        // The query completes normally: the outage is not a cancellation.
        let result = provider
            .query(&request(), faces.as_ref())
            .expect("the query is bounded by its deadline, not by the probe");
        assert_eq!(result["kind"], json!("locations"));
        provider.dispose_all();
    }

    /// A pre-I/O probe outage also lets the query proceed (and its
    /// cancellation cannot be honoured: nobody can answer).
    #[test]
    fn lsp_stdio_probe_outage_does_not_block_the_pre_io_check() {
        let faces = FakeFaces::new(|frame| {
            let method = frame.get("method").and_then(Value::as_str)?;
            let id = frame.get("id")?.clone();
            let result = match method {
                "initialize" => json!({
                    "capabilities": {"definitionProvider": true, "textDocumentSync": 1},
                }),
                "textDocument/definition" => json!(null),
                _ => return None,
            };
            Some(json!({"jsonrpc": "2.0", "id": id, "result": result}))
        });
        *faces.probe_unavailable.lock().expect("probe lock") = true;
        let provider = build_provider(&faces);
        provider
            .query(&request(), faces.as_ref())
            .expect("an unreachable probe is not a cancellation");
        assert_eq!(*faces.spawns.lock().expect("spawns"), 1);
        provider.dispose_all();
    }

    /// The body deadline: an unanswered request is cancelled, the grace
    /// expires, and the error is the non-transport cancel code (no retry
    /// doubling a spent budget).
    #[test]
    fn lsp_query_abort_body_deadline() {
        let faces = FakeFaces::new(|frame| {
            let method = frame.get("method").and_then(Value::as_str)?;
            let id = frame.get("id")?.clone();
            match method {
                "initialize" => Some(json!({"jsonrpc": "2.0", "id": id, "result": {
                    "capabilities": {"definitionProvider": true, "textDocumentSync": 1},
                }})),
                // Every document request goes unanswered.
                _ => None,
            }
        });
        let provider = build_provider(&faces);
        let mut request = request();
        request.timeout_ms = 150;
        let error = provider
            .query(&request, faces.as_ref())
            .expect_err("deadline");
        assert_eq!(error.code, "LSP_CANCEL_GRACE");
        assert!(!error.transport, "a spent budget is not retried");
        assert_eq!(*faces.spawns.lock().expect("spawns"), 1, "no retry");
        let written = writes(&faces);
        assert!(
            written
                .iter()
                .any(|frame| frame.get("method") == Some(&json!("$/cancelRequest"))),
            "the deadline sends the cancel"
        );
        provider.dispose_all();
    }

    /// The dispose ladder honours the configured graceful share (no
    /// ceiling clamps it away — the disposed regression the ladder's own
    /// comment warns about) and always returns: bounded stages, no hang.
    #[test]
    fn lsp_stdio_dispose_honours_the_configured_share_and_always_returns() {
        // `initialize` and the query are answered; `shutdown` never is,
        // so only the budgets can end the disposal ladder.
        let faces = FakeFaces::new(|frame| {
            let method = frame.get("method").and_then(Value::as_str)?;
            let id = frame.get("id")?.clone();
            let result = match method {
                "initialize" => json!({
                    "capabilities": {"definitionProvider": true, "textDocumentSync": 1},
                }),
                "textDocument/definition" => json!([{"uri": "file:///ws/a.rs", "range": {
                    "start": {"line": 0, "character": 0},
                    "end": {"line": 0, "character": 1},
                }}]),
                _ => return None,
            };
            Some(json!({"jsonrpc": "2.0", "id": id, "result": result}))
        });
        let mut config = server_config();
        // The configured budgets are the ladder's bound, not a ceiling to
        // clamp: a server configured for a 1 s graceful share must get
        // that share (the disposed history: clamping the graceful share
        // under a shared timer made the configured budget dead).
        config.shutdown_timeout_ms = 1_000;
        config.kill_grace_ms = 100;
        let provider = Provider::new(
            config,
            "fake-ls".to_owned(),
            Arc::clone(&faces) as Arc<dyn FsFace>,
            Arc::clone(&faces) as Arc<dyn SubprocessFace>,
        );
        provider.query(&request(), faces.as_ref()).expect("query");
        let started = Instant::now();
        provider.dispose_all();
        let elapsed = started.elapsed();
        // The unanswered shutdown costs its full configured share, then
        // the kill ladder; the whole thing stays inside the derived
        // ladder bound (share + 2 graces + join) and always returns.
        let bound = Duration::from_millis(1_000 + 2 * 100 + 500 + 1_000);
        assert!(
            elapsed >= Duration::from_millis(1_000),
            "disposal returned in {} ms; the configured 1 s graceful share \
             must be honoured, not clamped away",
            elapsed.as_millis()
        );
        assert!(
            elapsed < bound,
            "disposal ran {} ms; the derived ladder bound is {} ms",
            elapsed.as_millis(),
            bound.as_millis()
        );
        assert!(faces.handles.lock().expect("handles lock")[0].terminated);
    }

    /// Resets a `FakeFaces` switch on drop, so a failing assertion cannot
    /// leak process-global wedge state into sibling tests.
    struct ResetOnDrop<'a>(&'a Mutex<bool>);

    impl Drop for ResetOnDrop<'_> {
        fn drop(&mut self) {
            *self.0.lock().expect("wedge lock") = false;
        }
    }

    /// The reader join is bounded: a wedged reader (one that ignores the
    /// stop flag and parks in its read face) is abandoned with a
    /// diagnostic instead of hanging the disposal on an unbounded join.
    #[test]
    fn lsp_stdio_dispose_abandons_a_wedged_reader_within_the_join_budget() {
        let faces = FakeFaces::new(capable(json!(null)));
        let connection = Connection::spawn(
            "fake-ls",
            &server_config(),
            &Workspace {
                target_key: "/ws".to_owned(),
                canonical_path: "/ws".to_owned(),
                file_url: "file:///ws".to_owned(),
            },
            Arc::clone(&faces) as Arc<dyn SubprocessFace>,
        )
        .expect("spawn");
        // Wedge the read face only after the initialize handshake is done
        // (the reader has processed it and is looping on read_output).
        // The reset rides the guard, so a failed assertion cannot wedge
        // sibling tests.
        let _reset = ResetOnDrop(&faces.wedge_reads);
        *faces.wedge_reads.lock().expect("wedge lock") = true;
        let started = Instant::now();
        connection.dispose();
        let elapsed = started.elapsed();
        assert!(
            elapsed < Duration::from_secs(5),
            "disposal with a wedged reader ran {} ms; the join must abandon              within its budget instead of blocking until the reader wakes",
            elapsed.as_millis()
        );
    }

    /// The graceful teardown leg writes `shutdown` first, and a write
    /// blocked on a full pipe never consults the request deadline. Running
    /// that leg inline parked the whole dispose ladder (the kill never
    /// started) while holding `write_lock`; it now runs on its own thread
    /// behind a join bound, so disposal still returns.
    #[test]
    fn lsp_stdio_dispose_does_not_park_on_a_wedged_stdin_write() {
        let faces = FakeFaces::new(capable(json!(null)));
        let connection = Connection::spawn(
            "fake-ls",
            &server_config(),
            &Workspace {
                target_key: "/ws".to_owned(),
                canonical_path: "/ws".to_owned(),
                file_url: "file:///ws".to_owned(),
            },
            Arc::clone(&faces) as Arc<dyn SubprocessFace>,
        )
        .expect("spawn");
        let _reset = ResetOnDrop(&faces.wedge_writes);
        let started = Instant::now();
        *faces.wedge_writes.lock().expect("wedge writes lock") = true;
        connection.dispose();
        let elapsed = started.elapsed();
        assert!(
            elapsed < Duration::from_secs(10),
            "disposal with a fully wedged stdin ran {} ms; the graceful leg must be bounded",
            elapsed.as_millis()
        );
    }

    /// A poisoned lock no longer aborts the FFI-reachable path: the
    /// provider locks recover with the guarded plain data (the same
    /// judgment the shell's entries lock carries), so a panicked holder
    /// poisons nothing into a process abort.
    #[test]
    fn lsp_stdio_a_poisoned_queue_lock_recovers_and_serves() {
        let faces = FakeFaces::new(capable(json!(null)));
        let provider = build_provider(&faces);
        // Poison the workspace-queue table through a panicked holder: the
        // guard is plain data, so recovery must keep serving.
        let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            let _guard = provider.queues.lock().expect("poison holder");
            panic!("deliberate poison of the queue table");
        }));
        let result = provider
            .query(&request(), faces.as_ref())
            .expect("the poisoned table must not stop the query");
        assert_eq!(result["kind"], json!("locations"));
        provider.dispose_all();
    }

    /// dispose runs the bounded shutdown/exit ladder and flags the pool.
    #[test]
    fn lsp_stdio_dispose_drains_and_escalates() {
        let faces = FakeFaces::new(capable(json!(null)));
        let provider = build_provider(&faces);
        provider.query(&request(), faces.as_ref()).expect("query");
        provider.dispose_all();
        let written = writes(&faces);
        assert!(
            written
                .iter()
                .any(|frame| frame.get("method") == Some(&json!("shutdown")))
        );
        assert!(
            written
                .iter()
                .any(|frame| frame.get("method") == Some(&json!("exit")))
        );
        assert!(faces.handles.lock().expect("handles lock")[0].terminated);
        let error = provider
            .query(&request(), faces.as_ref())
            .expect_err("disposed");
        assert_eq!(error.code, "LSP_DISPOSED");
    }

    /// A failed write retires its pending row: the entry used to stay in the
    /// table for the lifetime of the instance, leaking one Mutex+Condvar per
    /// failed call.
    #[test]
    fn lsp_stdio_a_failed_write_retires_its_pending_row() {
        let faces = FakeFaces::new(capable(json!(null)));
        let connection = Connection::spawn(
            "fake-ls",
            &server_config(),
            &Workspace {
                target_key: "/ws".to_owned(),
                canonical_path: "/ws".to_owned(),
                file_url: "file:///ws".to_owned(),
            },
            Arc::clone(&faces) as Arc<dyn SubprocessFace>,
        )
        .expect("spawn");
        *faces.fail_writes.lock().expect("fail writes lock") = usize::MAX;
        let error = connection
            .request(
                "textDocument/hover",
                &json!({}),
                Duration::from_millis(200),
                None,
            )
            .expect_err("the write fails");
        assert!(error.transport);
        assert!(
            connection.state.pending().is_empty(),
            "the failed call must not leave a pending row behind"
        );
        connection.dispose();
    }

    /// The graceful shutdown leg uses `shutdown-timeout-ms`, not the kill
    /// grace: a server that never answers `shutdown` must hold disposal for
    /// the configured graceful budget before the kill ladder.
    #[test]
    fn lsp_stdio_dispose_honours_the_shutdown_timeout() {
        let faces = FakeFaces::new(|frame| {
            let method = frame.get("method").and_then(Value::as_str)?;
            let id = frame.get("id")?.clone();
            let result = match method {
                "initialize" => json!({
                    "capabilities": {"definitionProvider": true, "textDocumentSync": 1},
                }),
                "textDocument/definition" => json!([{"uri": "file:///ws/a.rs", "range": {
                    "start": {"line": 0, "character": 0},
                    "end": {"line": 0, "character": 1},
                }}]),
                // `shutdown` is never answered: only the graceful budget can
                // end the wait.
                _ => return None,
            };
            Some(json!({"jsonrpc": "2.0", "id": id, "result": result}))
        });
        let mut config = server_config();
        config.shutdown_timeout_ms = 400;
        config.kill_grace_ms = 50;
        let provider = Provider::new(
            config,
            "fake-ls".to_owned(),
            Arc::clone(&faces) as Arc<dyn FsFace>,
            Arc::clone(&faces) as Arc<dyn SubprocessFace>,
        );
        // One query installs the workspace instance the disposal must drain.
        provider.query(&request(), faces.as_ref()).expect("query");
        let started = Instant::now();
        provider.dispose_all();
        let elapsed = started.elapsed();
        assert!(
            elapsed >= Duration::from_millis(300),
            "disposal waited {} ms; the graceful budget is 400 ms and the kill grace 50 ms",
            elapsed.as_millis()
        );
        assert!(faces.handles.lock().expect("handles lock")[0].terminated);
    }

    /// The server-request arms answer without terminating the server.
    #[test]
    fn lsp_stdio_answers_server_requests() {
        let faces = FakeFaces::new(|frame| {
            let method = frame.get("method").and_then(Value::as_str)?;
            // The script also answers the server-initiated requests by
            // observing the client's response frames.
            if frame.get("id").is_some() && frame.get("jsonrpc").is_some() && method.is_empty() {
                return None;
            }
            let id = frame.get("id")?.clone();
            match method {
                "initialize" => Some(json!({"jsonrpc": "2.0", "id": id, "result": {
                    "capabilities": {"definitionProvider": true, "textDocumentSync": 1},
                }})),
                "textDocument/definition" => {
                    // Emit the four server-request shapes and the response
                    // messages are recorded by the client's write path.
                    Some(json!({"jsonrpc": "2.0", "id": id, "result": []}))
                }
                "shutdown" => Some(json!({"jsonrpc": "2.0", "id": id, "result": null})),
                _ => None,
            }
        });
        let provider = build_provider(&faces);
        provider.query(&request(), faces.as_ref()).expect("query");
        // Drive one server request through the connection state directly:
        // the answer is written back through the fake's stdin path.
        let connection = Connection::spawn(
            "fake-ls",
            &server_config(),
            &Workspace {
                target_key: "/ws".to_owned(),
                canonical_path: "/ws".to_owned(),
                file_url: "file:///ws".to_owned(),
            },
            Arc::clone(&faces) as Arc<dyn SubprocessFace>,
        )
        .expect("connection");
        connection.state.answer_server_request(
            "workspace/configuration",
            &json!(9),
            Some(&json!({"items": [{}, {}]})),
        );
        connection
            .state
            .answer_server_request("window/workDoneProgress/create", &json!(10), None);
        connection.state.answer_server_request(
            "workspace/applyEdit",
            &json!(11),
            Some(&json!({"edit": {}})),
        );
        connection
            .state
            .answer_server_request("unknown/method", &json!(12), None);
        connection.dispose();
        let written = faces.handles.lock().expect("handles lock")[1]
            .written
            .clone();
        let response = |id: i64| {
            written
                .iter()
                .find(|frame| frame.get("id") == Some(&json!(id)))
                .cloned()
                .unwrap_or(Value::Null)
        };
        assert_eq!(response(9)["result"], json!([{"answer": 1}, {"answer": 1}]));
        assert_eq!(response(10)["result"], Value::Null);
        assert_eq!(response(11)["error"]["code"], json!(-32601));
        assert_eq!(response(12)["error"]["code"], json!(-32601));
        provider.dispose_all();
    }
}
