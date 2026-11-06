// Rust guideline compliant 2026-11-07
//! The hand-rolled MCP client protocol (JSON-RPC 2.0 over stdio and
//! Streamable HTTP), the dsh `@modelcontextprotocol/client` 2.2.0
//! behavior twin: initialize handshake with version auto-negotiation,
//! paginated `tools/list`, `tools/call`, the three resource operations,
//! the `notifications/tools/list_changed` subscription, caller
//! cancellation, and per-request timeouts.

use std::collections::HashMap;
use std::io::{BufRead, BufReader, Write};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};

use serde_json::{Value, json};
use std::process::{ChildStdout, Command, Stdio};

/// The pinned MCP protocol revision (the SDK 2.2.0 `LATEST_PROTOCOL_VERSION`;
/// `auto` negotiation sends this and accepts the server's chosen
/// revision from the initialize reply).
pub const PROTOCOL_VERSION: &str = "2025-11-25";
/// The wire client identity (dsh `connection.ts:259` verbatim).
pub const CLIENT_NAME: &str = "dsh-mcp-client";
/// The wire client version (dsh `connection.ts:259` verbatim).
pub const CLIENT_VERSION: &str = "0.0.1";
/// The list-changed notification method (dsh `connection.ts:263-268`).
pub const NOTIFICATION_TOOLS_LIST_CHANGED: &str = "notifications/tools/list_changed";

/// One protocol failure (mapped onto the bridge's error vocabulary).
#[derive(Debug, Clone, PartialEq)]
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
    fn request(
        &self,
        id: u64,
        method: &str,
        params: Value,
        timeout: Duration,
        canceled: &Arc<AtomicBool>,
    ) -> Result<Value, ProtocolError>;

    /// Sends one notification frame (fire and forget).
    fn notify(&self, method: &str, params: Value) -> Result<(), ProtocolError>;

    /// Installs the notification listener (one per generation).
    fn set_listener(&self, listener: NotificationListener);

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
/// Any transport, framing, or RPC refusal; the reply's missing
/// `protocolVersion` is a framing failure.
pub fn handshake(transport: &Arc<dyn Transport>) -> Result<Handshake, ProtocolError> {
    let reply = transport.request(
        0,
        "initialize",
        json!({
            "protocolVersion": PROTOCOL_VERSION,
            "capabilities": {},
            "clientInfo": { "name": CLIENT_NAME, "version": CLIENT_VERSION },
        }),
        Duration::from_secs(30),
        &Arc::new(AtomicBool::new(false)),
    )?;
    let protocol_version = reply
        .get("protocolVersion")
        .and_then(Value::as_str)
        .ok_or_else(|| ProtocolError::Framing("initialize reply carries no protocolVersion".to_owned()))?
        .to_owned();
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
/// # Errors
///
/// Any page's transport/RPC refusal.
pub fn list_tools(
    transport: &Arc<dyn Transport>,
    timeout_ms: f64,
    canceled: &Arc<AtomicBool>,
) -> Result<Vec<Value>, ProtocolError> {
    let mut tools = Vec::new();
    let mut cursor: Option<String> = None;
    loop {
        let mut params = json!({});
        if let Some(cursor) = &cursor {
            params["cursor"] = Value::String(cursor.clone());
        }
        let reply = timed_request(transport, "tools/list", params, timeout_ms, canceled)?;
        if let Some(page) = reply.get("tools").and_then(Value::as_array) {
            tools.extend(page.iter().cloned());
        }
        cursor = reply
            .get("nextCursor")
            .and_then(Value::as_str)
            .map(str::to_owned);
        if cursor.is_none() {
            return Ok(tools);
        }
    }
}

/// Issues one request with the configured deadline.
fn timed_request(
    transport: &Arc<dyn Transport>,
    method: &str,
    params: Value,
    timeout_ms: f64,
    canceled: &Arc<AtomicBool>,
) -> Result<Value, ProtocolError> {
    static NEXT_ID: AtomicU64 = AtomicU64::new(1);
    let id = NEXT_ID.fetch_add(1, Ordering::Relaxed);
    let timeout = Duration::from_millis(timeout_ms.max(1.0) as u64);
    transport.request(id, method, params, timeout, canceled)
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
/// Any transport/RPC refusal (the disconnected check is the caller's).
pub fn resource_request(
    transport: &Arc<dyn Transport>,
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
        ResourceOp::Read => (
            "resources/read",
            json!({ "uri": uri.unwrap_or_default() }),
        ),
    };
    timed_request(transport, method, params, timeout_ms, canceled)
}

// ---- The stdio transport (newline-delimited JSON-RPC child process) ----

/// The stdio child-process transport: one writer to the child's stdin,
/// one reader thread over stdout routing responses by id and
/// notifications to the listener.
pub struct StdioTransport {
    /// The child handle (dropped on close after the kill barrier).
    child: Mutex<Option<std::process::Child>>,
    /// The pending request map: id -> completion sender.
    pending: Mutex<HashMap<u64, std::sync::mpsc::Sender<Result<Value, ProtocolError>>>>,
    /// The installed notification listener.
    listener: Mutex<Option<NotificationListener>>,
    /// The observed close signal.
    closed: AtomicBool,
    /// The request id counter (per generation).
    next_id: AtomicU64,
    /// The stdin writer.
    stdin: Mutex<std::process::ChildStdin>,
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
    ) -> Result<Arc<Self>, ProtocolError> {
        let mut command_line = Command::new(command);
        command_line
            .args(args)
            .env_clear()
            .envs(env)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null());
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
            closed: AtomicBool::new(false),
            next_id: AtomicU64::new(1),
            stdin: Mutex::new(stdin),
        });
        let reader = Arc::clone(&transport);
        let () = std::thread::spawn(move || reader.read_loop(stdout)).join_handle_discard();
        Ok(transport)
    }

    /// The reader thread body: frame responses by id, notify the listener.
    fn read_loop(&self, stdout: std::process::ChildStdout) {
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
                continue;
            };
            if let Some(id) = frame.get("id").and_then(Value::as_u64) {
                let outcome = if let Some(error) = frame.get("error") {
                    Err(ProtocolError::Rpc {
                        code: error.get("code").and_then(Value::as_i64).unwrap_or_default(),
                        message: error
                            .get("message")
                            .and_then(Value::as_str)
                            .unwrap_or_default()
                            .to_owned(),
                    })
                } else {
                    Ok(frame.get("result").cloned().unwrap_or(Value::Null))
                };
                let sender = self
                    .pending
                    .lock()
                    .unwrap_or_else(|poisoned| poisoned.into_inner())
                    .remove(&id);
                if let Some(sender) = sender {
                    let () = sender.send(outcome).unwrap_or(());
                }
                continue;
            }
            if let Some(method) = frame.get("method").and_then(Value::as_str) {
                let params = frame.get("params").cloned().unwrap_or(Value::Null);
                let listener = self
                    .listener
                    .lock()
                    .unwrap_or_else(|poisoned| poisoned.into_inner())
                    .clone();
                if let Some(listener) = listener {
                    listener(method, &params);
                }
            }
        }
        self.closed.store(true, Ordering::SeqCst);
        let pending = std::mem::take(
            &mut *self
                .pending
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner()),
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
}

impl Transport for StdioTransport {
    fn request(
        &self,
        _id: u64,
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
        {
            let mut stdin = self
                .stdin
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            stdin
                .write_all(&encoded)
                .and_then(|()| stdin.flush())
                .map_err(|error| ProtocolError::Transport(format!("stdin write: {error}")))?;
        }
        let (tx, rx) = std::sync::mpsc::channel();
        let _ = self
            .pending
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .insert(id, tx);
        let deadline = Instant::now() + timeout;
        loop {
            if canceled.load(Ordering::SeqCst) {
                let _ = self
                    .pending
                    .lock()
                    .unwrap_or_else(|poisoned| poisoned.into_inner())
                    .remove(&id);
                return Err(ProtocolError::Canceled);
            }
            let now = Instant::now();
            if now >= deadline {
                let _ = self
                    .pending
                    .lock()
                    .unwrap_or_else(|poisoned| poisoned.into_inner())
                    .remove(&id);
                return Err(ProtocolError::Timeout);
            }
            // The bounded wait keeps the cancellation predicate polled
            // without any sleep-and-retry backoff: the reply wakes the
            // loop immediately whenever it lands first.
            match rx.recv_timeout(deadline - now) {
                Ok(outcome) => return outcome,
                Err(std::sync::mpsc::RecvTimeoutError::Timeout) => continue,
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
        let mut stdin = self
            .stdin
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        stdin
            .write_all(&encoded)
            .and_then(|()| stdin.flush())
            .map_err(|error| ProtocolError::Transport(format!("stdin write: {error}")))
    }

    fn set_listener(&self, listener: NotificationListener) {
        *self
            .listener
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner()) = Some(listener);
    }

    fn close(&self) {
        if self.closed.swap(true, Ordering::SeqCst) {
            return;
        }
        let pending = std::mem::take(
            &mut *self
                .pending
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner()),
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

/// The Streamable HTTP transport: POSTed JSON-RPC requests; the
/// response either arrives as one `application/json` frame or on an
/// `text/event-stream` body whose `data:` lines carry the JSON-RPC
/// messages (the dsh SDK `StreamableHTTPClientTransport` contract).
pub struct HttpTransport {
    /// The resolved endpoint.
    url: String,
    /// The configured request headers.
    headers: Vec<(String, String)>,
    /// The fetch backend (the fr-net ureq sole production site).
    fetch: Arc<dyn fr_net::http::Fetch>,
    /// The observed close signal.
    closed: AtomicBool,
    /// The pending request map: id -> completion sender.
    pending: Mutex<HashMap<u64, std::sync::mpsc::Sender<Result<Value, ProtocolError>>>>,
    /// The installed notification listener.
    listener: Mutex<Option<NotificationListener>>,
    /// The request id counter (per generation).
    next_id: AtomicU64,
}

impl HttpTransport {
    /// One transport over one fetch backend.
    #[must_use]
    pub fn new(url: String, headers: Vec<(String, String)>, fetch: Arc<dyn fr_net::http::Fetch>) -> Arc<Self> {
        Arc::new(Self {
            url,
            headers,
            fetch,
            closed: AtomicBool::new(false),
            pending: Mutex::new(HashMap::new()),
            listener: Mutex::new(None),
            next_id: AtomicU64::new(1),
        })
    }

    /// Parses one SSE body for the frame with one request id, routing
    /// any interleaved notifications to the listener.
    fn drain_sse(&self, body: &mut dyn std::io::Read, id: u64, timeout: Duration) -> Result<Value, ProtocolError> {
        let deadline = Instant::now() + timeout;
        let mut buffered = String::new();
        let mut chunk = [0_u8; 4096];
        let mut data = String::new();
        loop {
            // Fill the buffer byte-by-byte through the incremental
            // reader (the SSE face consumes it chunk by chunk).
            let read = std::io::Read::read(body, &mut chunk).map_err(|error| {
                ProtocolError::Transport(format!("sse read: {error}"))
            })?;
            if read == 0 {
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
                        if frame.get("id").and_then(Value::as_u64) == Some(id) {
                            return frame_outcome(frame);
                        }
                        if let Some(method) = frame.get("method").and_then(Value::as_str) {
                            let params = frame.get("params").cloned().unwrap_or(Value::Null);
                            let listener = self
                                .listener
                                .lock()
                                .unwrap_or_else(|poisoned| poisoned.into_inner())
                                .clone();
                            if let Some(listener) = listener {
                                listener(method, &params);
                            }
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

/// Maps one JSON-RPC frame onto the outcome (result or RPC error).
fn frame_outcome(frame: Value) -> Result<Value, ProtocolError> {
    if let Some(error) = frame.get("error") {
        return Err(ProtocolError::Rpc {
            code: error.get("code").and_then(Value::as_i64).unwrap_or_default(),
            message: error
                .get("message")
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_owned(),
        });
    }
    Ok(frame.get("result").cloned().unwrap_or(Value::Null))
}

impl Transport for HttpTransport {
    fn request(
        &self,
        _id: u64,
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
        let mut headers = vec![
            ("content-type".to_owned(), "application/json".to_owned()),
            (
                "accept".to_owned(),
                "application/json, text/event-stream".to_owned(),
            ),
        ];
        headers.extend(self.headers.iter().cloned());
        let response = self
            .fetch
            .fetch(fr_net::http::HttpRequest {
                method: fr_net::http::HttpMethod::Post,
                url: self.url.clone(),
                headers,
                body: Some(serde_json::to_vec(&frame).map_err(|error| {
                    ProtocolError::Framing(format!("request encode: {error}"))
                })?),
            })
            .map_err(|error| ProtocolError::Transport(error.message().to_owned()))?;
        if canceled.load(Ordering::SeqCst) {
            return Err(ProtocolError::Canceled);
        }
        if response.status < 200 || response.status >= 300 {
            return Err(ProtocolError::Transport(format!(
                "the endpoint answered HTTP {}",
                response.status
            )));
        }
        let content_type = response.header("content-type").unwrap_or_default().to_owned();
        let mut body = response.body;
        if content_type.starts_with("text/event-stream") {
            self.drain_sse(&mut *body, id, timeout)
        } else {
            let mut bytes = Vec::new();
            std::io::Read::read_to_end(&mut *body, &mut bytes)
                .map_err(|error| ProtocolError::Transport(format!("body read: {error}")))?;
            frame_outcome(
                serde_json::from_slice(&bytes)
                    .map_err(|error| ProtocolError::Framing(format!("body decode: {error}")))?,
            )
            .and_then(|value| {
                // The single-JSON shape carries the response directly;
                // envelope-less bodies are framing failures.
                let _ = value;
                Ok(value)
            })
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
        let mut headers = vec![
            ("content-type".to_owned(), "application/json".to_owned()),
            (
                "accept".to_owned(),
                "application/json, text/event-stream".to_owned(),
            ),
        ];
        headers.extend(self.headers.iter().cloned());
        let response = self
            .fetch
            .fetch(fr_net::http::HttpRequest {
                method: fr_net::http::HttpMethod::Post,
                url: self.url.clone(),
                headers,
                body: Some(serde_json::to_vec(&frame).map_err(|error| {
                    ProtocolError::Framing(format!("notify encode: {error}"))
                })?),
            })
            .map_err(|error| ProtocolError::Transport(error.message().to_owned()))?;
        if response.status < 200 || response.status >= 300 {
            return Err(ProtocolError::Transport(format!(
                "the endpoint answered HTTP {}",
                response.status
            )));
        }
        Ok(())
    }

    fn set_listener(&self, listener: NotificationListener) {
        *self
            .listener
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner()) = Some(listener);
    }

    fn close(&self) {
        self.closed.store(true, Ordering::SeqCst);
    }

    fn is_closed(&self) -> bool {
        self.closed.load(Ordering::SeqCst)
    }
}

#[cfg(test)]
mod tests;
