// Rust guideline compliant 2026-11-07
//! The hand-rolled MCP client protocol (JSON-RPC 2.0 over stdio and
//! Streamable HTTP).
//!
//! The dsh `@modelcontextprotocol/client` 2.2.0 behavior twin:
//! initialize handshake with version auto-negotiation, paginated
//! `tools/list`, `tools/call`, the three resource operations, the
//! `notifications/tools/list_changed` subscription, caller cancellation,
//! and per-request timeouts.

use std::collections::{HashMap, HashSet, VecDeque};
use std::io::{BufRead, BufReader};
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};

use serde_json::{Value, json};
use std::process::{Command, Stdio};

/// The pinned MCP protocol revision (the SDK 2.2.0 `LATEST_PROTOCOL_VERSION`;
/// `auto` negotiation sends this and requires the server's chosen
/// revision to be one this client supports).
pub const PROTOCOL_VERSION: &str = "2025-11-25";
/// The protocol revisions the SDK 2.2.0 handshake accepts.
///
/// The list is `@modelcontextprotocol/core` 2.2.0
/// `SUPPORTED_PROTOCOL_VERSIONS`: the dsh client refuses an initialize
/// reply outside it ("Server's protocol version is not supported"), so a
/// `1999-01-01` server cannot half-talk to us under a vocabulary we do
/// not implement.
pub const SUPPORTED_PROTOCOL_VERSIONS: [&str; 5] = [
    "2025-11-25",
    "2025-06-18",
    "2025-03-26",
    "2024-11-05",
    "2024-10-07",
];
/// The wire client identity (dsh `connection.ts:259` verbatim).
pub const CLIENT_NAME: &str = "dsh-mcp-client";
/// The wire client version (dsh `connection.ts:259` verbatim).
pub const CLIENT_VERSION: &str = "0.0.1";
/// The list-changed notification method (dsh `connection.ts:263-268`).
pub const NOTIFICATION_TOOLS_LIST_CHANGED: &str = "notifications/tools/list_changed";
/// The JSON-RPC `Method not found` code (the MCP SDK's answer to every
/// server-initiated request the client does not implement).
pub const METHOD_NOT_FOUND: i64 = -32_601;
/// The verbatim `Method not found` message (the MCP SDK text).
pub const METHOD_NOT_FOUND_MESSAGE: &str = "Method not found";
/// The ceiling on concurrently queued server-request answers (a flooding
/// server must not spawn threads without bound).
pub const MAX_CONCURRENT_ANSWERS: usize = 16;
/// The hard page cap for one aggregated `tools/list` walk.
///
/// This is the `@modelcontextprotocol/client` 2.2.0 `DEFAULT_LIST_MAX_PAGES`
/// the dsh bridge inherits: `listTools` throws `LIST_PAGINATION_EXCEEDED`
/// once the walk reaches it. A server that keeps emitting a fresh
/// `nextCursor` would otherwise accumulate pages until some outer budget
/// expires, so the cap is the client-side safety bound rather than a
/// server-imposed one.
pub const MAX_LIST_PAGES: usize = 64;

/// How many undecodable stdout lines one generation reports before going
/// quiet (a non-protocol server must not flood the diagnostic sink).
const MAX_UNDECODABLE_REPORTS: usize = 3;

/// One protocol failure (mapped onto the bridge's error vocabulary).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ProtocolError {
    /// The transport died or refused (text carries the cause).
    Transport(String),
    /// The peer answered a JSON-RPC error.
    Rpc {
        /// The error code.
        code: i64,
        /// The error message.
        message: String,
    },
    /// The request outlived its deadline.
    Timeout,
    /// The caller canceled the execution.
    Canceled,
    /// A framing or decode failure.
    Framing(String),
}

impl std::fmt::Display for ProtocolError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Transport(text) => write!(f, "transport: {text}"),
            Self::Rpc { code, message } => write!(f, "rpc {code}: {message}"),
            Self::Timeout => write!(f, "timed out"),
            Self::Canceled => write!(f, "canceled"),
            Self::Framing(text) => write!(f, "framing: {text}"),
        }
    }
}

/// The notification listener (one per connection generation).
pub type NotificationListener = Arc<dyn Fn(&str, &Value) + Send + Sync>;

/// The transport every connection generation binds to (the dsh SDK
/// `Transport` contract, test-scriptable).
pub trait Transport: Send + Sync {
    /// Sends one request frame and awaits the matching response.
    ///
    /// # Errors
    ///
    /// The framing, transport, RPC-error, timeout, or cancellation arm
    /// of the protocol failure taxonomy.
    fn request(
        &self,
        method: &str,
        params: Value,
        timeout: Duration,
        canceled: &Arc<AtomicBool>,
    ) -> Result<Value, ProtocolError>;

    /// Sends one notification frame (fire and forget).
    ///
    /// # Errors
    ///
    /// The framing or transport arm of the protocol failure taxonomy.
    fn notify(&self, method: &str, params: Value) -> Result<(), ProtocolError>;

    /// Installs the notification listener (one per generation).
    fn set_listener(&self, listener: NotificationListener);

    /// Installs the generation-down hook (fired once when the transport
    /// observes its death signal: the stdio reader's EOF, a
    /// connection-level request failure on HTTP, or an explicit
    /// `close`).
    fn set_down_hook(&self, hook: Box<dyn FnOnce() + Send>);

    /// Closes the transport; in-flight requests observe
    /// [`ProtocolError::Transport`].
    fn close(&self);

    /// Whether the transport already observed its close signal.
    fn is_closed(&self) -> bool;
}

/// The initialize reply facts the supervisor consumes.
#[derive(Debug, Clone, Default)]
pub struct Handshake {
    /// The negotiated protocol version (the server's chosen revision).
    pub protocol_version: String,
    /// The server's capabilities document.
    pub capabilities: Value,
    /// The attributed server instructions (may be absent).
    pub instructions: Option<String>,
}

/// Runs the initialize handshake over one fresh transport (request,
/// then the `notifications/initialized` announcement).
///
/// # Errors
///
/// Any transport, framing, or RPC refusal; a reply without a
/// `protocolVersion` is a framing failure, and a reply whose version the
/// SDK 2.2.0 does not support is refused (the dsh twin throws "Server's
/// protocol version is not supported" — an unsupported server must fail
/// the generation instead of half-talking under a vocabulary we do not
/// implement).
pub fn handshake(transport: &dyn Transport) -> Result<Handshake, ProtocolError> {
    handshake_within(transport, Duration::from_secs(30))
}

/// Runs the initialize handshake with an explicit request deadline.
///
/// # Errors
///
/// The [`handshake`] refusal family, with `Timeout` on deadline expiry.
pub fn handshake_within(
    transport: &dyn Transport,
    timeout: Duration,
) -> Result<Handshake, ProtocolError> {
    let reply = transport.request(
        "initialize",
        json!({
            "protocolVersion": PROTOCOL_VERSION,
            "capabilities": {},
            "clientInfo": { "name": CLIENT_NAME, "version": CLIENT_VERSION },
        }),
        timeout,
        &Arc::new(AtomicBool::new(false)),
    )?;
    let protocol_version = reply
        .get("protocolVersion")
        .and_then(Value::as_str)
        .ok_or_else(|| {
            ProtocolError::Framing("initialize reply carries no protocolVersion".to_owned())
        })?
        .to_owned();
    if !SUPPORTED_PROTOCOL_VERSIONS.contains(&protocol_version.as_str()) {
        // The version is untrusted server input: sanitize before it
        // reaches the operator-facing error face (a hostile reply must
        // not forge multi-line diagnostics that look like other
        // components' output).
        let quoted: String = protocol_version
            .chars()
            .map(|c| if c.is_control() { '?' } else { c })
            .take(64)
            .collect();
        return Err(ProtocolError::Framing(format!(
            "Server's protocol version is not supported: {quoted}"
        )));
    }
    let capabilities = reply.get("capabilities").cloned().unwrap_or(Value::Null);
    let instructions = reply
        .get("instructions")
        .and_then(Value::as_str)
        .map(str::to_owned);
    transport.notify("notifications/initialized", json!({}))?;
    Ok(Handshake {
        protocol_version,
        capabilities,
        instructions,
    })
}

/// Aggregates one paginated `tools/list` (the SDK `listTools`
/// pagination loop, dsh `tools.ts:121-123`): pages follow `nextCursor`
/// until the server stops emitting one.
///
/// The walk is bounded twice. A cursor the walk already consumed ends it
/// (the SDK's "same items and cursor as the previous page" arm: the next
/// page would repeat), and [`MAX_LIST_PAGES`] caps the page count (the SDK
/// `listMaxPages` default). Without them a server that never terminates
/// its pagination accumulates pages until some outer budget fires.
///
/// # Errors
///
/// Any page's transport/RPC refusal, or the pagination overrun.
pub fn list_tools(
    transport: &dyn Transport,
    timeout_ms: f64,
    canceled: &Arc<AtomicBool>,
) -> Result<Vec<Value>, ProtocolError> {
    let mut tools = Vec::new();
    let mut cursor: Option<String> = None;
    let mut seen: HashSet<String> = HashSet::new();
    let mut pages = 0_usize;
    loop {
        pages += 1;
        let mut params = json!({});
        if let Some(cursor) = &cursor {
            params["cursor"] = Value::String(cursor.clone());
        }
        let reply = timed_request(transport, "tools/list", params, timeout_ms, canceled)?;
        if let Some(page) = reply.get("tools").and_then(Value::as_array) {
            tools.extend(page.iter().cloned());
        }
        let Some(next) = reply
            .get("nextCursor")
            .and_then(Value::as_str)
            .map(str::to_owned)
        else {
            return Ok(tools);
        };
        // A cursor the walk already consumed repeats the same page forever.
        if !seen.insert(next.clone()) {
            return Ok(tools);
        }
        if pages >= MAX_LIST_PAGES {
            return Err(ProtocolError::Framing(format!(
                "tools/list: exceeded {MAX_LIST_PAGES} pages; server pagination did not terminate"
            )));
        }
        cursor = Some(next);
    }
}

/// Issues one request with the configured deadline.
pub(crate) fn timed_request(
    transport: &dyn Transport,
    method: &str,
    params: Value,
    timeout_ms: f64,
    canceled: &Arc<AtomicBool>,
) -> Result<Value, ProtocolError> {
    // Each transport allocates its own request ids: the stdio leg must
    // register the pending row before it writes, so the id and the row
    // are born together; an id minted here could only disagree with it.
    // The clamp lives in `request_timeout` so the NaN/negative semantics
    // are stated once and cannot drift from `saturating_millis`.
    let timeout = request_timeout(timeout_ms);
    transport.request(method, params, timeout, canceled)
}

/// The minimum request timeout: a zero, negative, or NaN configuration
/// still issues a real (if tiny) deadline instead of an already-expired
/// one, so a call never fails before it is written.
const MIN_REQUEST_TIMEOUT_MS: u64 = 1;

/// Converts one configured millisecond span into the request deadline
/// (`saturating_millis` clamps the absurd and collapses NaN/negative to
/// zero, then the floor lifts every such value to one millisecond).
fn request_timeout(timeout_ms: f64) -> Duration {
    Duration::from_millis(saturating_millis(timeout_ms).max(MIN_REQUEST_TIMEOUT_MS))
}

/// Converts one non-negative millisecond span into the `u64` Duration
/// domain (the absurd saturates at ~49 days; NaN collapses to zero).
///
/// Shared with the connection supervisor's retry ladder: two verbatim
/// copies of the same clamp were the whole of the duplication this
/// replaces (one caller cannot drift from the other).
#[expect(
    clippy::cast_possible_truncation,
    reason = "the span is clamped into the u64 domain before the cast"
)]
#[expect(
    clippy::cast_sign_loss,
    reason = "the span is clamped non-negative before the cast"
)]
pub(crate) fn saturating_millis(span: f64) -> u64 {
    span.max(0.0).min(f64::from(u32::MAX)) as u64
}

/// One resource operation (the dsh `McpResourceRequest` union).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ResourceOp {
    /// `resources/list`.
    List,
    /// `resources/templates/list`.
    Templates,
    /// `resources/read`.
    Read,
}

/// Runs one resource operation against the live generation (dsh
/// `connection.ts:366-387`).
///
/// # Errors
///
/// Any transport/RPC refusal (the disconnected check is the caller's),
/// and a `resources/read` without a URI — the request would otherwise
/// ride the wire as `{"uri": ""}` and reach the server as a malformed
/// read instead of a rejected call.
pub fn resource_request(
    transport: &dyn Transport,
    op: ResourceOp,
    cursor: Option<&str>,
    uri: Option<&str>,
    timeout_ms: f64,
    canceled: &Arc<AtomicBool>,
) -> Result<Value, ProtocolError> {
    let (method, params) = match op {
        ResourceOp::List => {
            let mut params = json!({});
            if let Some(cursor) = cursor {
                params["cursor"] = Value::String(cursor.to_owned());
            }
            ("resources/list", params)
        }
        ResourceOp::Templates => {
            let mut params = json!({});
            if let Some(cursor) = cursor {
                params["cursor"] = Value::String(cursor.to_owned());
            }
            ("resources/templates/list", params)
        }
        ResourceOp::Read => {
            let uri = uri
                .ok_or_else(|| ProtocolError::Framing("resources/read requires uri".to_owned()))?;
            ("resources/read", json!({ "uri": uri }))
        }
    };
    timed_request(transport, method, params, timeout_ms, canceled)
}

// ---- The stdio transport (newline-delimited JSON-RPC child process) ----

/// The stdio child-process transport: one writer to the child's stdin,
/// one reader thread over stdout routing responses by id and
/// notifications to the listener.
pub struct StdioTransport {
    /// The child handle (killed and reaped on close).
    child: Mutex<Option<std::process::Child>>,
    /// The pending request map: id -> completion sender.
    pending: Mutex<HashMap<u64, std::sync::mpsc::Sender<Result<Value, ProtocolError>>>>,
    /// The installed notification listener.
    listener: Mutex<Option<NotificationListener>>,
    /// The generation-down hook (fired once at the reader's EOF).
    down_hook: Mutex<Option<Box<dyn FnOnce() + Send>>>,
    /// Whether the death signal already fired (a hook installed later
    /// still runs: an EOF can outrun `set_down_hook`).
    down_fired: AtomicBool,
    /// The observed close signal.
    closed: AtomicBool,
    /// The request id counter (per generation).
    next_id: AtomicU64,
    /// The stdin writer (owned by the dedicated writer thread; callers
    /// hand it frames over the queue).
    stdin: Mutex<Option<std::process::ChildStdin>>,
    /// The writer-thread job queue: one frame per entry plus the
    /// completion slot the submitting thread awaits (P1-20: a request
    /// write blocked on a full stdin pipe must consume the request's
    /// deadline instead of holding the stdin mutex past it — every
    /// caller would otherwise block on the lock and `timeout` would
    /// only start counting after the write finished).
    write_jobs: Mutex<VecDeque<WriteJob>>,
    /// The writer thread's wakeup signal (one frame enqueued).
    write_signal: Condvar,
    /// Test-only count of jobs that reached the write step (lets the
    /// abandoned-write test wait until the big frame occupies the writer).
    #[cfg(test)]
    writes_started: AtomicU64,
    /// The in-flight server-request answers. Each answer runs on its own
    /// thread so the reader never waits on the stdin lock: a request write
    /// blocked on a full stdin pipe would otherwise park the reader, and a
    /// server blocked on its own full stdout would then never drain its
    /// stdin — a cycle neither side can break.
    pending_answers: AtomicUsize,
    /// Whether the answer-queue overflow was already reported (a flooding
    /// server would otherwise emit one diagnostic per dropped answer).
    answer_drop_reported: AtomicBool,
    /// The `fr: mcp-client(<server>)` label the reader's diagnostics carry
    /// (the dsh `ctx.logger` scope twin; empty for a bare test transport).
    label: String,
    /// How many undecodable stdout lines were dropped (bounded diagnostics:
    /// a chatty non-protocol server would otherwise flood the sink).
    undecodable_reported: AtomicUsize,
}

impl std::fmt::Debug for StdioTransport {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        f.debug_struct("StdioTransport").finish_non_exhaustive()
    }
}

impl StdioTransport {
    /// Spawns the configured child and starts the reader thread.
    ///
    /// # Errors
    ///
    /// The spawn refusal (missing executable, bad cwd).
    pub fn spawn(
        command: &str,
        args: &[String],
        env: &std::collections::HashMap<String, String>,
        cwd: Option<&str>,
        label: &str,
    ) -> Result<Arc<Self>, ProtocolError> {
        let mut command_line = Command::new(command);
        // stderr is inherited, not discarded: the dsh `StdioClientTransport`
        // passes no stderr option (the child writes to the host's stderr), and
        // `Stdio::null()` here meant a server crashing on half a JSON frame
        // left no现场 at all — the reader dropped the line and the child's own
        // diagnostic went to /dev/null.
        command_line
            .args(args)
            .env_clear()
            .envs(env)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::inherit());
        if let Some(cwd) = cwd.filter(|cwd| !cwd.is_empty()) {
            command_line.current_dir(cwd);
        }
        let mut child = command_line
            .spawn()
            .map_err(|error| ProtocolError::Transport(format!("spawn {command}: {error}")))?;
        let stdin = child
            .stdin
            .take()
            .ok_or_else(|| ProtocolError::Transport("child stdin unavailable".to_owned()))?;
        let stdout = child
            .stdout
            .take()
            .ok_or_else(|| ProtocolError::Transport("child stdout unavailable".to_owned()))?;
        let transport = Arc::new(Self {
            child: Mutex::new(Some(child)),
            pending: Mutex::new(HashMap::new()),
            listener: Mutex::new(None),
            down_hook: Mutex::new(None),
            down_fired: AtomicBool::new(false),
            closed: AtomicBool::new(false),
            next_id: AtomicU64::new(1),
            stdin: Mutex::new(Some(stdin)),
            write_jobs: Mutex::new(VecDeque::new()),
            write_signal: Condvar::new(),
            #[cfg(test)]
            writes_started: AtomicU64::new(0),
            pending_answers: AtomicUsize::new(0),
            answer_drop_reported: AtomicBool::new(false),
            label: label.to_owned(),
            undecodable_reported: AtomicUsize::new(0),
        });
        let reader = Arc::clone(&transport);
        let () = std::thread::spawn(move || reader.read_loop(stdout)).join_handle_discard();
        let writer = Arc::clone(&transport);
        let () = std::thread::spawn(move || writer.write_loop()).join_handle_discard();
        Ok(transport)
    }

    /// The writer thread body: pops one queued frame at a time and
    /// writes it to the child's stdin (the only thread that ever holds
    /// the stdin handle). A submitter blocks on its own completion slot
    /// under its own deadline, never on the stdin handle itself.
    fn write_loop(self: &Arc<Self>) {
        // Runs inline on the detached thread that owns the stdin handle.
        loop {
            let job = {
                let mut jobs = self
                    .write_jobs
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner);
                loop {
                    if let Some(job) = jobs.pop_front() {
                        break job;
                    }
                    // Shutting down drains the queue with the closed
                    // outcome so no submitter waits past close.
                    if self.closed.load(Ordering::SeqCst) {
                        for WriteJob { done, .. } in jobs.drain(..) {
                            let () = done
                                .send(Err(ProtocolError::Transport(
                                    "the connection closed".to_owned(),
                                )))
                                .unwrap_or(());
                        }
                        return;
                    }
                    jobs = self
                        .write_signal
                        .wait(jobs)
                        .unwrap_or_else(std::sync::PoisonError::into_inner);
                }
            };
            if job.canceled.load(std::sync::atomic::Ordering::SeqCst) {
                // The submitter's deadline expired before this job
                // reached the write: dropping it keeps the server from
                // executing a call whose caller was already told it
                // timed out.
                continue;
            }
            #[cfg(test)]
            self.writes_started.fetch_add(1, Ordering::SeqCst);
            let outcome = self
                .stdin
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .as_mut()
                .map_or(
                    WriteOutcome::Closed,
                    |stdin| match std::io::Write::write_all(stdin, &job.encoded)
                        .and_then(|()| std::io::Write::flush(stdin))
                    {
                        Ok(()) => WriteOutcome::Clean,
                        Err(error) => WriteOutcome::Failed(format!("stdin write: {error}")),
                    },
                );
            let result = match &outcome {
                WriteOutcome::Clean => Ok(()),
                WriteOutcome::Closed => {
                    Err(ProtocolError::Transport("the connection closed".to_owned()))
                }
                WriteOutcome::Failed(text) => Err(ProtocolError::Transport(text.clone())),
            };
            let () = job.done.send(result).unwrap_or(());
            if matches!(outcome, WriteOutcome::Failed(_)) {
                // A failed write may have left a partial frame in the pipe;
                // a later frame appended after the fragment would be parsed
                // as one corrupt message. Close the transport so the stream
                // is never reused; `close` fires the down hook, waking the
                // supervisor to reconnect on a fresh generation.
                self.close();
            }
        }
    }

    /// Submits one frame to the writer thread and awaits the outcome
    /// under the caller's deadline (the deadline covers the queue wait,
    /// the write itself, and the flush: a wedged child consumes the
    /// deadline instead of every writer's patience).
    fn enqueue_write(&self, encoded: Vec<u8>, timeout: Duration) -> Result<(), ProtocolError> {
        if self.closed.load(Ordering::SeqCst) {
            return Err(ProtocolError::Transport(
                "the server is disconnected".to_owned(),
            ));
        }
        let canceled = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        let (done, done_rx) = std::sync::mpsc::channel();
        {
            let mut jobs = self
                .write_jobs
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            jobs.push_back(WriteJob {
                encoded,
                done,
                canceled: std::sync::Arc::clone(&canceled),
            });
        }
        self.write_signal.notify_one();
        let deadline = Instant::now() + timeout;
        loop {
            if self.closed.load(Ordering::SeqCst) {
                return Err(ProtocolError::Transport("the connection closed".to_owned()));
            }
            let now = Instant::now();
            if now >= deadline {
                // Cancel before reporting: the writer checks the flag
                // just before the write, so an abandoned frame never
                // reaches the server after its caller saw Timeout.
                canceled.store(true, std::sync::atomic::Ordering::SeqCst);
                return Err(ProtocolError::Timeout);
            }
            match done_rx.recv_timeout(deadline - now) {
                Ok(outcome) => return outcome,
                Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {}
                Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => {
                    return Err(ProtocolError::Transport(
                        "the routing worker is gone".to_owned(),
                    ));
                }
            }
        }
    }

    /// The reader thread body: frame responses by id, notify the listener.
    fn read_loop(self: &Arc<Self>, stdout: std::process::ChildStdout) {
        // The reader's exit doubles as the generation-down signal (the
        // dsh client `onclose` twin): whichever path winds the loop
        // down, the supervisor must wake to run the reconnect policy.
        struct FireOnExit {
            /// The owning transport.
            transport: Arc<StdioTransport>,
        }
        impl Drop for FireOnExit {
            fn drop(&mut self) {
                self.transport.fire_down_hook();
            }
        }
        let _exit = FireOnExit {
            transport: Arc::clone(self),
        };
        let reader = BufReader::new(stdout);
        for line in reader.lines() {
            let Ok(line) = line else {
                break;
            };
            let line = line.trim();
            if line.is_empty() {
                continue;
            }
            let Ok(frame) = serde_json::from_str::<Value>(line) else {
                // A non-protocol line is either protocol noise or a crash
                // tail; dropping it silently is what hid a server dying on
                // half a frame. Report the first few with the line's head,
                // then stay quiet (a chatty server must not flood the sink).
                let seen = self.undecodable_reported.fetch_add(1, Ordering::SeqCst);
                if seen < MAX_UNDECODABLE_REPORTS {
                    let head: String = line.chars().take(200).collect();
                    crate::diagnostics::line(format!(
                        "fr: mcp-client({}): dropped a non-JSON stdout line: {head}",
                        self.label
                    ));
                }
                continue;
            };
            // A frame carrying a method is never a response to us: with an
            // id it is a server-initiated request (sampling, roots,
            // elicitation — answered method-not-found so the server never
            // parks on it), without one it is a notification for the
            // listener. Routing it through the pending table instead would
            // drop it silently and leave the server waiting.
            if let Some(method) = frame.get("method").and_then(Value::as_str) {
                if let Some(request_id) = frame.get("id") {
                    self.answer_server_request(request_id);
                } else {
                    let params = frame.get("params").cloned().unwrap_or(Value::Null);
                    deliver_notification(&self.listener, method, &params);
                }
                continue;
            }
            let id = frame.get("id").and_then(response_id);
            if let Some(id) = id {
                let outcome = frame_outcome(&frame);
                let sender = self
                    .pending
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner)
                    .remove(&id);
                let () = sender.map_or((), |sender| sender.send(outcome).unwrap_or(()));
            } else if frame.get("id").is_some() {
                // A response whose id is neither a number nor a
                // string (null, fractional, object) can never match
                // a pending row: dropping it silently was exactly
                // the "server ignoring me" failure this routing
                // exists to prevent, so the drop carries one
                // bounded diagnostic with the frame's head.
                let seen = self.undecodable_reported.fetch_add(1, Ordering::SeqCst);
                if seen < MAX_UNDECODABLE_REPORTS {
                    let head: String = line.chars().take(200).collect();
                    crate::diagnostics::line(format!(
                        "fr: mcp-client({}): dropped a response with an unmappable id: {head}",
                        self.label
                    ));
                }
            }
        }
        self.closed.store(true, Ordering::SeqCst);
        // Wake the writer queue: submitters parked on their completion
        // slot fail fast on the dead pipe instead of sitting out their
        // whole deadline against a server that is already gone.
        self.write_signal.notify_all();
        let pending = std::mem::take(
            &mut *self
                .pending
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner),
        );
        for (_, sender) in pending {
            let () = sender
                .send(Err(ProtocolError::Transport(
                    "the server closed the connection".to_owned(),
                )))
                .unwrap_or(());
        }
    }

    /// Allocates one request id.
    fn alloc_id(&self) -> u64 {
        self.next_id.fetch_add(1, Ordering::Relaxed)
    }

    /// Answers one server-initiated request with method-not-found: this
    /// client implements no server-to-client method, and JSON-RPC requires
    /// an error frame rather than silence.
    ///
    /// The answer rides the dedicated writer queue on its own
    /// short-lived thread (the submitter never touches the stdin
    /// handle, so a wedged child consumes that thread's patience rather
    /// than the reader's or a request writer's). A failure is
    /// best-effort (the reader's EOF reports the death anyway); more
    /// than [`MAX_CONCURRENT_ANSWERS`] queued answers are dropped with
    /// one diagnostic, which bounds the thread count against a flooding
    /// server.
    fn answer_server_request(self: &Arc<Self>, id: &Value) {
        let Ok(mut encoded) = serde_json::to_vec(&method_not_found_reply(id)) else {
            return;
        };
        encoded.push(b'\n');
        if !reserve_answer_slot(&self.pending_answers, &self.answer_drop_reported) {
            return;
        }
        let transport = Arc::clone(self);
        std::thread::spawn(move || {
            // The slot's timeout bounds the queued answer against a
            // wedged child: the thread always returns, so the answer
            // count always comes back down.
            let _ = transport.enqueue_write(encoded, Duration::from_secs(30));
            let _ = transport.pending_answers.fetch_sub(1, Ordering::SeqCst);
        });
    }
}

/// One writer-thread outcome for a single frame: a clean write, a
/// definitely-closed stream (the stdin handle was already dropped), or a
/// write that failed after possibly emitting part of the frame.
enum WriteOutcome {
    /// The whole frame reached the child's stdin.
    Clean,
    /// The stdin handle is gone (close dropped it).
    Closed,
    /// The write failed (verbatim `io::Error` text); the stream may hold a
    /// partial frame and must be closed rather than reused.
    Failed(String),
}

/// One queued stdin write: the encoded frame and the completion slot
/// the submitter waits on (the write outcome rides the same slot: `Err`
/// on transport close, on a drained stdin, or on an encode-level
/// refusal).
struct WriteJob {
    /// The newline-terminated frame bytes.
    encoded: Vec<u8>,
    /// The submitter's completion slot.
    done: std::sync::mpsc::Sender<Result<(), ProtocolError>>,
    /// Whether the submitter gave up (deadline expired): an abandoned
    /// frame must never reach the server — the caller already reported
    /// Timeout and a late execution would run the call a second time
    /// with its reply dropped.
    canceled: std::sync::Arc<std::sync::atomic::AtomicBool>,
}

impl StdioTransport {
    /// Fires the generation-down hook at most once; a death observed
    /// before the hook was installed is replayed so the signal is never
    /// lost (an EOF can outrun `set_down_hook`).
    fn fire_down_hook(&self) {
        self.down_fired.store(true, Ordering::SeqCst);
        let hook = self
            .down_hook
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .take();
        if let Some(hook) = hook {
            hook();
        }
    }
}

impl Transport for StdioTransport {
    fn set_down_hook(&self, hook: Box<dyn FnOnce() + Send>) {
        // Install-then-check: when the death signal already fired (the
        // reader hit EOF before this hook existed), run it immediately
        // rather than park the supervisor forever.
        if self.down_fired.load(Ordering::SeqCst) {
            hook();
            return;
        }
        *self
            .down_hook
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = Some(hook);
    }

    fn request(
        &self,
        method: &str,
        params: Value,
        timeout: Duration,
        canceled: &Arc<AtomicBool>,
    ) -> Result<Value, ProtocolError> {
        if self.closed.load(Ordering::SeqCst) {
            return Err(ProtocolError::Transport(
                "the server is disconnected".to_owned(),
            ));
        }
        let id = self.alloc_id();
        let frame = json!({
            "jsonrpc": "2.0",
            "id": id,
            "method": method,
            "params": params,
        });
        let mut encoded = serde_json::to_vec(&frame)
            .map_err(|error| ProtocolError::Framing(format!("request encode: {error}")))?;
        encoded.push(b'\n');
        let (tx, rx) = std::sync::mpsc::channel();
        // Insert before the write: a server that answers immediately can
        // be read off stdout before the write completes, and a reply for
        // an absent id is dropped — the request would then sit out its
        // whole deadline. Every early return removes the row.
        let _ = self
            .pending
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .insert(id, tx);
        // The write rides the dedicated writer thread under the same
        // overall deadline (P1-20): queue wait, write, and reply wait
        // share one deadline, so a slow-draining child cannot stretch
        // the call past the configured budget by writing slowly.
        let deadline = Instant::now() + timeout;
        if let Err(error) =
            self.enqueue_write(encoded, deadline.saturating_duration_since(Instant::now()))
        {
            let _ = self
                .pending
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .remove(&id);
            return Err(error);
        }
        loop {
            if canceled.load(Ordering::SeqCst) {
                let _ = self
                    .pending
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner)
                    .remove(&id);
                return Err(ProtocolError::Canceled);
            }
            let now = Instant::now();
            if now >= deadline {
                let _ = self
                    .pending
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner)
                    .remove(&id);
                return Err(ProtocolError::Timeout);
            }
            // The bounded wait keeps the cancellation predicate polled
            // without any sleep-and-retry backoff: the reply wakes the
            // loop immediately whenever it lands first.
            match rx.recv_timeout(deadline - now) {
                Ok(outcome) => return outcome,
                Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {}
                Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => {
                    return Err(ProtocolError::Transport(
                        "the routing worker is gone".to_owned(),
                    ));
                }
            }
        }
    }

    fn notify(&self, method: &str, params: Value) -> Result<(), ProtocolError> {
        if self.closed.load(Ordering::SeqCst) {
            return Err(ProtocolError::Transport(
                "the server is disconnected".to_owned(),
            ));
        }
        let frame = json!({
            "jsonrpc": "2.0",
            "method": method,
            "params": params,
        });
        let mut encoded = serde_json::to_vec(&frame)
            .map_err(|error| ProtocolError::Framing(format!("notify encode: {error}")))?;
        encoded.push(b'\n');
        // A notification carries no completion slot to watch, so it
        // rides the writer queue with the handshake-scale budget as its
        // bound (a wedged child consumes that bound on this caller
        // instead of parking forever). The error keeps its own arm:
        // the Timeout identity is how the supervisor distinguishes a
        // wedged child from a dead one.
        self.enqueue_write(encoded, Duration::from_secs(30))
    }

    fn set_listener(&self, listener: NotificationListener) {
        *self
            .listener
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = Some(listener);
    }

    fn close(&self) {
        if self.closed.swap(true, Ordering::SeqCst) {
            return;
        }
        self.fire_down_hook();
        // Wake the writer thread first: it drains the queued frames
        // with the closed outcome (no submitter waits past close) and
        // exits, before the child is killed and reaped below.
        let () = self.write_signal.notify_all();
        // Kill and reap the child first (dsh `StdioClientTransport.close`
        // semantics): the reader thread observes EOF and winds down, and
        // the reaped handle leaves no zombie when the transport drops.
        let mut child_slot = self
            .child
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if let Some(child) = child_slot.as_mut() {
            let () = child.kill().unwrap_or(());
            let () = child.wait().map_or((), |_| ());
        }
        drop(child_slot);
        // The child is gone: drop the stdin handle without waiting on
        // the writer thread (a write wedged on the full pipe of a dead
        // child cannot be interrupted, so a lock here would hang close
        // exactly like the pre-writer-thread code did; the writer
        // observe the closed flag on its next loop iteration and exits,
        // dropping the handle with its Arc).
        drop(
            self.write_jobs
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner),
        );
        let pending = std::mem::take(
            &mut *self
                .pending
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner),
        );
        for (_, sender) in pending {
            let () = sender
                .send(Err(ProtocolError::Transport(
                    "the connection closed".to_owned(),
                )))
                .unwrap_or(());
        }
    }

    fn is_closed(&self) -> bool {
        self.closed.load(Ordering::SeqCst)
    }
}

/// Discards the join handle (the reader thread dies with the process;
/// teardown ordering belongs to the supervisor's dispose barrier).
trait JoinHandleDiscard {
    /// Detaches the thread.
    fn join_handle_discard(self);
}

impl JoinHandleDiscard for std::thread::JoinHandle<()> {
    fn join_handle_discard(self) {
        drop(self);
    }
}

// ---- The Streamable HTTP transport ----

/// The Streamable HTTP transport: JSON-RPC requests over POST.
///
/// The response either arrives as one `application/json` frame or on a
/// `text/event-stream` body whose `data:` lines carry the JSON-RPC
/// messages (the dsh SDK `StreamableHTTPClientTransport` contract).
pub struct HttpTransport {
    /// The resolved endpoint.
    url: String,
    /// The configured request headers.
    headers: Vec<(String, String)>,
    /// The fetch backend factory (the fr-net ureq sole production
    /// site): each request builds its own backend with the read window
    /// its remaining deadline justifies, so a window can never outlive
    /// (or outlast) the deadline it serves — a transport-fixed window
    /// would either gate the 30s handshake with the tool-call timeout
    /// or let one in-flight read stretch a call past its deadline.
    fetch: Arc<dyn Fn(Option<Duration>) -> Arc<dyn fr_net::http::Fetch> + Send + Sync>,
    /// The observed close signal.
    closed: AtomicBool,
    /// The installed notification listener.
    listener: Mutex<Option<NotificationListener>>,
    /// The request id counter (per generation).
    next_id: AtomicU64,
    /// The generation-down hook (fired once at a connection-level
    /// failure or an explicit close).
    down_hook: Mutex<Option<Box<dyn FnOnce() + Send>>>,
    /// Whether the death signal already fired (a hook installed later
    /// still runs: a connection-level failure can outrun
    /// `set_down_hook`).
    down_fired: AtomicBool,
    /// The in-flight server-request answers (bounded like the stdio leg).
    pending_answers: Arc<AtomicUsize>,
    /// Whether the answer-queue overflow was already reported.
    answer_drop_reported: AtomicBool,
}

impl std::fmt::Debug for HttpTransport {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        f.debug_struct("HttpTransport").finish_non_exhaustive()
    }
}

impl HttpTransport {
    /// One transport over one fetch backend factory.
    #[must_use]
    pub fn new(
        url: String,
        headers: Vec<(String, String)>,
        fetch: Arc<dyn Fn(Option<Duration>) -> Arc<dyn fr_net::http::Fetch> + Send + Sync>,
    ) -> Arc<Self> {
        Arc::new(Self {
            url,
            headers,
            fetch,
            closed: AtomicBool::new(false),
            listener: Mutex::new(None),
            next_id: AtomicU64::new(1),
            down_hook: Mutex::new(None),
            down_fired: AtomicBool::new(false),
            pending_answers: Arc::new(AtomicUsize::new(0)),
            answer_drop_reported: AtomicBool::new(false),
        })
    }

    /// Fires the generation-down hook at most once; a death observed
    /// before the hook was installed is replayed.
    fn fire_down_hook(&self) {
        self.down_fired.store(true, Ordering::SeqCst);
        let hook = self
            .down_hook
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .take();
        if let Some(hook) = hook {
            hook();
        }
    }

    /// Posts one JSON-RPC frame to the endpoint (the shared leg of
    /// requests, notifications, and server-request answers): the
    /// request's deadline is the read window the backend gets.
    fn post_frame(
        &self,
        frame: &Value,
        timeout: Duration,
    ) -> Result<fr_net::http::HttpResponse, ProtocolError> {
        let fetch = (self.fetch)(Some(timeout));
        post_frame_with(&self.url, &self.headers, fetch.as_ref(), frame)
    }

    /// Posts one frame whose reply is only a status check (the notify
    /// and server-request-answer arms).
    fn post_frame_checked(&self, frame: &Value, timeout: Duration) -> Result<(), ProtocolError> {
        let fetch = (self.fetch)(Some(timeout));
        post_frame_checked_with(&self.url, &self.headers, fetch.as_ref(), frame)
    }

    /// Answers one server-initiated request with method-not-found: this
    /// client implements no server-to-client method, and the error frame
    /// rides a fresh POST (the Streamable HTTP client-to-server leg).
    ///
    /// The POST runs on its own thread so a slow or hung endpoint can
    /// never delay the response this stream is awaiting; a failed post
    /// leaves the server waiting, which is worth one diagnostic. Queued
    /// answers are bounded exactly like the stdio leg.
    fn answer_server_request(&self, id: &Value) {
        if !reserve_answer_slot(&self.pending_answers, &self.answer_drop_reported) {
            return;
        }
        let reply = method_not_found_reply(id);
        let url = self.url.clone();
        let headers = self.headers.clone();
        let fetch = Arc::clone(&self.fetch);
        let pending = Arc::clone(&self.pending_answers);
        std::thread::spawn(move || {
            // The answer's own 30s budget is its read window: a hung
            // endpoint consumes the budget on this detached thread and
            // never delays the request awaiting its stream.
            let fetch = fetch(Some(Duration::from_secs(30)));
            if let Err(error) = post_frame_checked_with(&url, &headers, fetch.as_ref(), &reply) {
                crate::diagnostics::line(format!(
                    "fr: mcp-client: the server-request answer did not reach the endpoint: {error}"
                ));
            }
            let _ = pending.fetch_sub(1, Ordering::SeqCst);
        });
    }

    /// Parses one SSE body for the frame with one request id, routing
    /// any interleaved notifications to the listener.
    fn drain_sse(
        &self,
        body: &mut dyn std::io::Read,
        id: u64,
        timeout: Duration,
    ) -> Result<Value, ProtocolError> {
        let deadline = Instant::now() + timeout;
        let mut buffered = String::new();
        let mut chunk = [0_u8; 4096];
        let mut data = String::new();
        loop {
            // Fill the buffer through the incremental reader (the SSE
            // face consumes it chunk by chunk). A per-read window
            // timeout surfaces here as the read leg's deadline: ureq
            // maps the socket's `TimedOut` onto `Error::Timeout(PerRead)`
            // and wraps that into the io error the body reader sees, so
            // the wrapper is unwrapped before classifying. The timeout
            // is the request deadline's read leg, so it maps onto the
            // Timeout arm — the same outcome the between-reads check
            // produces, just reachable while the read itself is parked
            // (P1-17).
            let read = std::io::Read::read(body, &mut chunk).map_err(|error: std::io::Error| {
                if fr_net::http::is_read_window_timeout(&error) {
                    // The window is this request's deadline leg: the
                    // generation survives it.
                    ProtocolError::Timeout
                } else {
                    // A mid-stream connection failure is the HTTP
                    // generation's death signal — the same convention
                    // the clean-EOF arm below follows.
                    self.fire_down_hook();
                    ProtocolError::Transport(format!("sse read: {error}"))
                }
            })?;
            if read == 0 {
                self.fire_down_hook();
                return Err(ProtocolError::Transport(
                    "the event stream closed without the response".to_owned(),
                ));
            }
            buffered.push_str(&String::from_utf8_lossy(&chunk[..read]));
            while let Some(line_end) = buffered.find('\n') {
                let line = buffered[..line_end].trim_end_matches('\r').to_owned();
                buffered.drain(..=line_end);
                if let Some(payload) = line.strip_prefix("data:") {
                    data.push_str(payload.trim_start());
                    if let Ok(frame) = serde_json::from_str::<Value>(&data) {
                        data.clear();
                        // A method-bearing frame is a server request or a
                        // notification, never the response we await: an id
                        // makes it a request (answered method-not-found
                        // over a fresh POST, the Streamable HTTP
                        // client-to-server leg), no id leaves it a
                        // notification for the listener.
                        if let Some(method) = frame.get("method").and_then(Value::as_str) {
                            if let Some(request_id) = frame.get("id") {
                                self.answer_server_request(request_id);
                            } else {
                                let params = frame.get("params").cloned().unwrap_or(Value::Null);
                                deliver_notification(&self.listener, method, &params);
                            }
                            continue;
                        }
                        if response_matches(&frame, id) {
                            return frame_outcome(&frame);
                        }
                    }
                }
                if line.is_empty() {
                    data.clear();
                }
            }
            if Instant::now() >= deadline {
                return Err(ProtocolError::Timeout);
            }
        }
    }
}

/// Posts one JSON-RPC frame with the Streamable HTTP headers, answering
/// the raw response (the shared body of requests and notifications).
fn post_frame_with(
    url: &str,
    headers: &[(String, String)],
    fetch: &dyn fr_net::http::Fetch,
    frame: &Value,
) -> Result<fr_net::http::HttpResponse, ProtocolError> {
    let mut request_headers = vec![
        ("content-type".to_owned(), "application/json".to_owned()),
        (
            "accept".to_owned(),
            "application/json, text/event-stream".to_owned(),
        ),
    ];
    request_headers.extend(headers.iter().cloned());
    let body = serde_json::to_vec(frame)
        .map_err(|error| ProtocolError::Framing(format!("frame encode: {error}")))?;
    fetch
        .fetch(fr_net::http::HttpRequest {
            method: fr_net::http::HttpMethod::Post,
            url: url.to_owned(),
            headers: request_headers,
            body: Some(body),
        })
        .map_err(|error| {
            // The request deadline's send/read leg is a Timeout the
            // generation survives; a genuine connection failure keeps
            // its Transport arm (the request side fires the
            // generation-down hook only on that arm).
            if error.is_timeout() {
                ProtocolError::Timeout
            } else {
                ProtocolError::Transport(error.message().to_owned())
            }
        })
}

/// Posts one frame whose reply only needs a status check (the notify and
/// server-request-answer arms).
fn post_frame_checked_with(
    url: &str,
    headers: &[(String, String)],
    fetch: &dyn fr_net::http::Fetch,
    frame: &Value,
) -> Result<(), ProtocolError> {
    let response = post_frame_with(url, headers, fetch, frame)?;
    if response.status < 200 || response.status >= 300 {
        return Err(ProtocolError::Transport(format!(
            "the endpoint answered HTTP {}",
            response.status
        )));
    }
    Ok(())
}

/// Reserves one answer thread slot; answers the false arm when the queue
/// is full (reported at most once per transport).
fn reserve_answer_slot(pending: &AtomicUsize, reported: &AtomicBool) -> bool {
    if pending.fetch_add(1, Ordering::SeqCst) < MAX_CONCURRENT_ANSWERS {
        return true;
    }
    let _ = pending.fetch_sub(1, Ordering::SeqCst);
    if !reported.swap(true, Ordering::SeqCst) {
        crate::diagnostics::line(format!(
            "fr: mcp-client: dropped server-request answers (more than \
             {MAX_CONCURRENT_ANSWERS} queued; further drops are silent)"
        ));
    }
    false
}

/// Delivers one notification frame to the installed listener (the
/// notification face both transports share).
fn deliver_notification(
    listener: &Mutex<Option<NotificationListener>>,
    method: &str,
    params: &Value,
) {
    let listener = listener
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .clone();
    if let Some(listener) = listener {
        listener(method, params);
    }
}

/// The response-id vocabulary (JSON-RPC 2.0: number | string, dsh
/// `RequestId = number | string`). The client only ever issues numeric
/// ids, so a compliant server echoes one back — but real servers are
/// seen to stringify the echo, and a dropped reply parks the request
/// for its whole deadline. The mapping: a numeric id keeps its u64
/// identity; a string whose text is a canonical decimal integer maps
/// onto that number (the stringified echo of our own id); any other
/// string maps onto a fingerprint in a disjoint high space (the id
/// namespace server-initiated replies live in — they carry no pending
/// row, so the fingerprint can never shadow a request id). Ids that
/// are neither shape answer `None` and are dropped by the router.
fn response_id(id: &Value) -> Option<u64> {
    id.as_u64().or_else(|| match id {
        Value::String(text) => text
            .parse::<u64>()
            .ok()
            .filter(|parsed| parsed.to_string() == text.as_str())
            .or_else(|| Some(STRING_ID_SPACE_START | (hash_string_id(text) & STRING_ID_HASH_MASK))),
        _ => None,
    })
}

/// Whether one frame's id answers the awaited numeric request id (the
/// SSE router compares without building the pending row).
fn response_matches(frame: &Value, id: u64) -> bool {
    frame.get("id").and_then(response_id) == Some(id)
}

/// The disjoint string-id space start (dsh listen ids use the same
/// prefixing trick: `'listen:' + N`); numeric ids live below it.
const STRING_ID_SPACE_START: u64 = 1 << 63;
/// The fingerprint's own bit width inside that space: masking the hash to
/// 63 bits before the OR keeps every fingerprint at or above
/// [`STRING_ID_SPACE_START`], so a fingerprint can never wrap down into
/// the numeric id range the client allocates from (ids start at 1 and only
/// increment, so reaching the space start would take 2^63 allocations).
const STRING_ID_HASH_MASK: u64 = (1 << 63) - 1;

/// One stable u64 fingerprint of a string id (FNV-1a: order-sensitive,
/// allocation-free, and adequate to keep distinct server ids apart).
fn hash_string_id(text: &str) -> u64 {
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for byte in text.as_bytes() {
        hash ^= u64::from(*byte);
        hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
    }
    hash
}

/// Maps one JSON-RPC frame onto the outcome (result or RPC error).
fn frame_outcome(frame: &Value) -> Result<Value, ProtocolError> {
    if let Some(error) = frame.get("error") {
        return Err(ProtocolError::Rpc {
            code: error
                .get("code")
                .and_then(Value::as_i64)
                .unwrap_or_default(),
            message: error
                .get("message")
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_owned(),
        });
    }
    Ok(frame.get("result").cloned().unwrap_or(Value::Null))
}

/// Renders the method-not-found reply for one server-initiated request,
/// echoing its id verbatim (the id may be a string or a number).
fn method_not_found_reply(id: &Value) -> Value {
    json!({
        "jsonrpc": "2.0",
        "id": id,
        "error": { "code": METHOD_NOT_FOUND, "message": METHOD_NOT_FOUND_MESSAGE },
    })
}

impl Transport for HttpTransport {
    fn set_down_hook(&self, hook: Box<dyn FnOnce() + Send>) {
        // Install-then-check, exactly as the stdio leg: an HTTP
        // connection-level failure that outran the installation must
        // still wake the supervisor instead of parking it.
        if self.down_fired.load(Ordering::SeqCst) {
            hook();
            return;
        }
        *self
            .down_hook
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = Some(hook);
    }

    fn request(
        &self,
        method: &str,
        params: Value,
        timeout: Duration,
        canceled: &Arc<AtomicBool>,
    ) -> Result<Value, ProtocolError> {
        if self.closed.load(Ordering::SeqCst) {
            return Err(ProtocolError::Transport(
                "the server is disconnected".to_owned(),
            ));
        }
        if canceled.load(Ordering::SeqCst) {
            return Err(ProtocolError::Canceled);
        }
        let id = self.next_id.fetch_add(1, Ordering::Relaxed);
        let frame = json!({
            "jsonrpc": "2.0",
            "id": id,
            "method": method,
            "params": params,
        });
        let response = match self.post_frame(&frame, timeout) {
            Ok(response) => response,
            // A connection-level refusal (refused, unreachable, reset)
            // is the HTTP generation's death signal (no standing SSE
            // stream exists to watch); the deadline leg arrives as the
            // Timeout arm and survives, and an HTTP status answer keeps
            // the generation alive by contrast.
            Err(error @ ProtocolError::Transport(_)) => {
                self.fire_down_hook();
                return Err(error);
            }
            Err(error) => return Err(error),
        };
        if canceled.load(Ordering::SeqCst) {
            return Err(ProtocolError::Canceled);
        }
        if response.status < 200 || response.status >= 300 {
            return Err(ProtocolError::Transport(format!(
                "the endpoint answered HTTP {}",
                response.status
            )));
        }
        let content_type = response
            .header("content-type")
            .unwrap_or_default()
            .to_owned();
        let mut body = response.body;
        if content_type.starts_with("text/event-stream") {
            self.drain_sse(&mut *body, id, timeout)
        } else {
            let mut bytes = Vec::new();
            std::io::Read::read_to_end(&mut *body, &mut bytes).map_err(|error| {
                // The read window is the request deadline's read leg
                // (the factory bound it to this request's timeout): a
                // window timeout is the Timeout arm — the same outcome
                // the SSE arm and the drain-loop check produce — and a
                // genuine connection failure keeps its Transport arm.
                if fr_net::http::is_read_window_timeout(&error) {
                    ProtocolError::Timeout
                } else {
                    ProtocolError::Transport(format!("body read: {error}"))
                }
            })?;
            frame_outcome(
                &serde_json::from_slice(&bytes)
                    .map_err(|error| ProtocolError::Framing(format!("body decode: {error}")))?,
            )
        }
    }

    fn notify(&self, method: &str, params: Value) -> Result<(), ProtocolError> {
        if self.closed.load(Ordering::SeqCst) {
            return Err(ProtocolError::Transport(
                "the server is disconnected".to_owned(),
            ));
        }
        // A notification carries no completion slot to watch: its write
        // budget is the default request timeout (a wedged endpoint
        // consumes that bound on this caller instead of parking past
        // it), and the deadline arm keeps its Timeout identity — the
        // connection supervisor classifies timeouts differently from
        // transport deaths.
        self.post_frame_checked(
            &json!({
                "jsonrpc": "2.0",
                "method": method,
                "params": params,
            }),
            Duration::from_secs(30),
        )
    }

    fn set_listener(&self, listener: NotificationListener) {
        *self
            .listener
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = Some(listener);
    }

    fn close(&self) {
        if !self.closed.swap(true, Ordering::SeqCst) {
            self.fire_down_hook();
        }
    }

    fn is_closed(&self) -> bool {
        self.closed.load(Ordering::SeqCst)
    }
}

#[cfg(test)]
mod tests;
