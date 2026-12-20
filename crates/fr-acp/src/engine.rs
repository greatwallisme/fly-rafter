//! The ACP v1 protocol engine: newline-delimited JSON-RPC over stdio,
//! the first-packet initialize gate, per-request handler threads, the
//! outbound request/response registry, and `$/cancel_request`.
//!
//! Frame semantics follow `@agentclientprotocol/sdk@1.4.0`
//! (`dist/jsonrpc.js`, `dist/stream.js`, `dist/protocol-router.js`):
//! parse errors answer `-32700` with a null id and the reader continues;
//! non-object frames answer `-32600`; an unregistered method answers
//! `-32601`; handler failures answer `-32603`; `$/cancel_request`
//! answers `-32800` for the exact in-flight id and is a no-op otherwise.
//! A JSON-RPC batch is refused (`-32600`) and closes the connection (v1
//! never enables batches).

use std::collections::HashMap;
use std::io::Write as _;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, mpsc};

use fr_wire::acp::{
    FrameFailure, Id, Incoming, LineBuffer, MAX_LINE_BYTES, NotificationFrame, RequestFrame,
    RpcError, classify, encode_line, error_frame, notification_frame, request_frame, result_frame,
};
use serde_json::{Number, Value, json};

use crate::server::Server;

/// One stdout line sink (the protocol's only permitted stdout traffic).
pub trait LineWriter: Send + Sync + std::fmt::Debug {
    /// Writes one complete line (the caller includes the newline).
    ///
    /// # Errors
    ///
    /// Returns the transport failure text.
    fn write_line(&self, line: &str) -> Result<(), String>;
}

/// One inbound line source (stdin in production).
pub trait Inbound: Send {
    /// Blocks for the next complete line (without its newline); `None`
    /// once the stream ends. The stop flag is checked at the transport's
    /// polling cadence so teardown can join the reader.
    ///
    /// # Errors
    ///
    /// Returns the transport failure text.
    fn next_line(&mut self, stop: &AtomicBool) -> Result<Option<Vec<u8>>, String>;
}

/// Writes one diagnostic to stderr without the print-macro lint family.
fn warn(message: &str) {
    let mut err = std::io::stderr().lock();
    let _ = writeln!(err, "fr: acp: {message}");
}

/// The production stdout sink.
#[derive(Debug, Default)]
pub struct StdioWriter;

impl LineWriter for StdioWriter {
    fn write_line(&self, line: &str) -> Result<(), String> {
        let mut out = std::io::stdout().lock();
        out.write_all(line.as_bytes())
            .and_then(|()| out.flush())
            .map_err(|error| format!("stdout write failed: {error}"))
    }
}

/// The production stdin source: an interruptible poll-then-read loop
/// (fd 0, 100 ms cadence) so teardown can always join the reader.
#[derive(Debug, Default)]
pub struct StdioInbound {
    buffer: LineBuffer,
    ready: std::collections::VecDeque<Vec<u8>>,
}

/// The blocking-read poll interval in milliseconds.
const STDIN_POLL_MS: libc::c_int = 100;

impl Inbound for StdioInbound {
    fn next_line(&mut self, stop: &AtomicBool) -> Result<Option<Vec<u8>>, String> {
        loop {
            if let Some(line) = self.ready.pop_front() {
                return Ok(Some(line));
            }
            if stop.load(Ordering::Acquire) {
                return Ok(None);
            }
            let mut pollfd = libc::pollfd {
                fd: libc::STDIN_FILENO,
                events: libc::POLLIN,
                revents: 0,
            };
            // SAFETY: one initialized pollfd; poll only fills revents.
            let ready = unsafe { libc::poll(&raw mut pollfd, 1, STDIN_POLL_MS) };
            if ready < 0 {
                let error = std::io::Error::last_os_error();
                if error.kind() == std::io::ErrorKind::Interrupted {
                    continue;
                }
                return Err(format!("stdin poll failed: {error}"));
            }
            if ready == 0 {
                continue;
            }
            let mut chunk = [0_u8; 8192];
            // SAFETY: the buffer is owned for the call; the return value
            // is the byte count or -1.
            let read =
                unsafe { libc::read(libc::STDIN_FILENO, chunk.as_mut_ptr().cast(), chunk.len()) };
            if read == 0 {
                if self.ready.is_empty() {
                    return Ok(self.buffer.flush());
                }
                return Ok(self.ready.pop_front());
            }
            if read < 0 {
                let error = std::io::Error::last_os_error();
                if error.kind() == std::io::ErrorKind::Interrupted {
                    continue;
                }
                return Err(format!("stdin read failed: {error}"));
            }
            let read = usize::try_from(read).unwrap_or(0);
            match self.buffer.push(&chunk[..read]) {
                Ok(lines) => self.ready.extend(lines),
                Err(size) => {
                    return Err(format!(
                        "stdin line exceeds the {MAX_LINE_BYTES}-byte cap (got {size}); \
                         the peer is not speaking the line protocol"
                    ));
                }
            }
        }
    }
}

/// One in-flight request's cancellation state.
pub struct RequestToken {
    /// The client-assigned id.
    pub id: Id,
    cancelled: AtomicBool,
    responded: AtomicBool,
    waker: Mutex<Option<Arc<dyn Fn() + Send + Sync>>>,
}

impl std::fmt::Debug for RequestToken {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("RequestToken")
            .field("id", &self.id)
            .field("cancelled", &self.cancelled)
            .finish_non_exhaustive()
    }
}

impl RequestToken {
    /// One fresh token for a client request.
    pub(crate) fn new(id: Id) -> Self {
        Self {
            id,
            cancelled: AtomicBool::new(false),
            responded: AtomicBool::new(false),
            waker: Mutex::new(None),
        }
    }

    /// Whether `$/cancel_request` targeted this request.
    #[must_use]
    pub fn is_cancelled(&self) -> bool {
        self.cancelled.load(Ordering::Acquire)
    }

    /// Registers the wake hook the cancellation notification calls (the
    /// prompt settlement parks on a session condition that must wake).
    pub fn set_waker(&self, waker: Arc<dyn Fn() + Send + Sync>) {
        *crate::sync::lock(&self.waker) = Some(waker);
    }

    /// Marks the request cancelled and wakes its handler.
    fn cancel(&self) {
        self.cancelled.store(true, Ordering::Release);
        if let Some(waker) = crate::sync::lock(&self.waker).as_ref() {
            waker();
        }
    }
}

/// The canonical map key of one request id.
fn key_of(id: &Id) -> String {
    serde_json::to_string(id).unwrap_or_else(|_| "null".to_owned())
}

/// One connection's shared state: the writer, the outbound-request
/// registry, the in-flight request tokens, and the handler threads.
#[derive(Debug)]
pub struct Connection {
    writer: Arc<dyn LineWriter>,
    pending: Mutex<HashMap<String, mpsc::Sender<Result<Value, RpcError>>>>,
    inflight: Mutex<HashMap<String, Arc<RequestToken>>>,
    next_id: AtomicU64,
    closed: AtomicBool,
    threads: Mutex<Vec<std::thread::JoinHandle<()>>>,
}

impl Connection {
    /// Builds one connection over a writer.
    #[must_use]
    pub fn new(writer: Arc<dyn LineWriter>) -> Self {
        Self {
            writer,
            pending: Mutex::new(HashMap::new()),
            inflight: Mutex::new(HashMap::new()),
            next_id: AtomicU64::new(0),
            closed: AtomicBool::new(false),
            threads: Mutex::new(Vec::new()),
        }
    }

    /// Whether the connection is closed (EOF or teardown).
    #[must_use]
    pub fn is_closed(&self) -> bool {
        self.closed.load(Ordering::Acquire)
    }

    /// Writes one frame line, containing failures for fire-and-forget
    /// notifications (the dsh notifier's contained transport failure).
    fn write_frame(&self, frame: &Value) -> Result<(), String> {
        if self.is_closed() {
            return Err("the ACP connection is closed".to_owned());
        }
        self.writer.write_line(&encode_line(frame))
    }

    /// Writes one frame, logging failures (notifications and contained
    /// responses).
    fn write_contained(&self, frame: &Value) {
        if let Err(error) = self.write_frame(frame) {
            warn(&format!("frame delivery failed: {error}"));
        }
    }

    /// Sends one `session/update` notification.
    ///
    /// # Errors
    ///
    /// Returns the transport refusal; the session worker records it as
    /// the active prompt's output error (the dsh contained notifier).
    pub fn notify_update(
        &self,
        session_id: &str,
        update: &fr_wire::acp::SessionUpdate,
    ) -> Result<(), String> {
        let params = json!({ "sessionId": session_id, "update": update });
        self.write_frame(&notification_frame(
            fr_wire::acp::methods::CLIENT_SESSION_UPDATE,
            &params,
        ))
    }

    /// Sends one outbound request and blocks for its response (the
    /// approval bridge's `session/request_permission`).
    ///
    /// # Errors
    ///
    /// Returns the client's error object, or the closed-connection
    /// failure when the transport ends before a response.
    pub fn request(&self, method: &str, params: &Value) -> Result<Value, RpcError> {
        let id = Id::Number(Number::from(
            self.next_id.fetch_add(1, Ordering::Relaxed) + 1,
        ));
        let key = key_of(&id);
        let (tx, rx) = mpsc::channel();
        crate::sync::lock(&self.pending).insert(key.clone(), tx);
        let frame = request_frame(&id, method, params);
        if let Err(error) = self.write_frame(&frame) {
            crate::sync::lock(&self.pending).remove(&key);
            return Err(RpcError::internal_error(&format!(
                "ACP request delivery failed: {error}"
            )));
        }
        match rx.recv() {
            Ok(Ok(value)) => Ok(value),
            Ok(Err(error)) => Err(error),
            Err(_) => Err(RpcError::internal_error("the ACP connection closed")),
        }
    }

    /// Routes one inbound response to its pending request (the inbound
    /// dispatch path and the approval-bridge test injection point).
    pub(crate) fn route_response(&self, id: &Id, outcome: Result<Value, RpcError>) {
        let key = key_of(id);
        let sender = crate::sync::lock(&self.pending).remove(&key);
        if let Some(sender) = sender {
            let _ = sender.send(outcome);
        }
    }

    /// Registers one in-flight request token for `$/cancel_request`.
    fn register(&self, token: Arc<RequestToken>) {
        self.inflight
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .insert(key_of(&token.id), token);
    }

    /// Answers one finished request exactly once; a request cancelled by
    /// `$/cancel_request` already answered with `-32800` and its late
    /// outcome is dropped.
    fn finish(&self, id: &Id, token: &RequestToken, outcome: Result<Value, RpcError>) {
        self.inflight
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .remove(&key_of(id));
        if token.responded.swap(true, Ordering::AcqRel) {
            return;
        }
        let frame = match outcome {
            Ok(value) => result_frame(id, &value),
            Err(error) => error_frame(id, &error),
        };
        self.write_contained(&frame);
    }

    /// Handles `$/cancel_request`: aborts the exact in-flight request
    /// with `-32800`; an unknown id is a no-op.
    fn cancel_request(&self, id: &Id) {
        let key = key_of(id);
        let token = crate::sync::lock(&self.inflight).remove(&key);
        let Some(token) = token else {
            return;
        };
        token.cancel();
        if !token.responded.swap(true, Ordering::AcqRel) {
            self.write_contained(&error_frame(id, &RpcError::request_cancelled()));
        }
    }

    /// Spawns one tracked plugin-owned thread; a closed connection drops
    /// the work (teardown is in progress).
    fn spawn(&self, name: &str, work: impl FnOnce() + Send + 'static) {
        if self.is_closed() {
            return;
        }
        let spawned = std::thread::Builder::new()
            .name(name.to_owned())
            .spawn(work);
        match spawned {
            Ok(handle) => crate::sync::lock(&self.threads).push(handle),
            Err(error) => warn(&format!("thread spawn failed: {error}")),
        }
    }

    /// Joins every handler thread (the teardown discipline).
    fn join_threads(&self) {
        let threads = {
            let mut threads = crate::sync::lock(&self.threads);
            std::mem::take(&mut *threads)
        };
        for thread in threads {
            let _ = thread.join();
        }
    }

    /// Marks the connection closed and wakes every pending outbound
    /// request with the closed failure.
    pub fn close(&self) {
        self.closed.store(true, Ordering::Release);
        let pending = {
            let mut pending = crate::sync::lock(&self.pending);
            std::mem::take(&mut *pending)
        };
        for (_, sender) in pending {
            let _ = sender.send(Err(RpcError::internal_error("the ACP connection closed")));
        }
    }
}

/// The reading engine: one thread consuming inbound lines until EOF or
/// teardown, dispatching each frame onto a handler thread.
pub struct Engine {
    /// The shared connection.
    pub connection: Arc<Connection>,
    /// The session server.
    pub server: Arc<Server>,
    inbound: Box<dyn Inbound>,
    stop: Arc<AtomicBool>,
}

impl std::fmt::Debug for Engine {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Engine").finish_non_exhaustive()
    }
}

impl Engine {
    /// Builds one engine.
    #[must_use]
    pub fn new(
        connection: Arc<Connection>,
        server: Arc<Server>,
        inbound: Box<dyn Inbound>,
        stop: Arc<AtomicBool>,
    ) -> Self {
        Self {
            connection,
            server,
            inbound,
            stop,
        }
    }

    /// Runs the reader loop to EOF, teardown, or a connection-closing
    /// frame; returns the process exit code.
    #[must_use]
    pub fn run(mut self) -> u32 {
        let mut initialized = false;
        loop {
            if self.stop.load(Ordering::Acquire) {
                self.shutdown();
                return 0;
            }
            let line = match self.inbound.next_line(&self.stop) {
                Ok(Some(line)) => line,
                Ok(None) => {
                    self.shutdown();
                    return 0;
                }
                Err(error) => {
                    warn(&format!("stdin failed: {error}"));
                    self.shutdown();
                    return 1;
                }
            };
            match self.consume(&line, &mut initialized) {
                Flow::Continue => {}
                Flow::Close => {
                    self.shutdown();
                    return 0;
                }
            }
        }
    }

    /// Stops the reader, cancels every session, and joins the handler
    /// threads (idempotent).
    fn shutdown(&self) {
        self.connection.close();
        self.server.shutdown();
        self.connection.join_threads();
    }

    /// Consumes one raw line; `Flow::Close` asks the loop to stop.
    fn consume(&self, line: &[u8], initialized: &mut bool) -> Flow {
        let text = String::from_utf8_lossy(line);
        let trimmed = text.trim();
        if trimmed.is_empty() {
            return Flow::Continue;
        }
        let Ok(value) = serde_json::from_str::<Value>(trimmed) else {
            self.connection
                .write_contained(&error_frame(&Id::Null, &RpcError::parse_error()));
            return Flow::Continue;
        };
        if !value.is_object() && !value.is_array() {
            self.connection.write_contained(&error_frame(
                &Id::Null,
                &RpcError::invalid_request("frame must be a JSON object"),
            ));
            return Flow::Continue;
        }
        match classify(&value) {
            Err(FrameFailure::Batch) => {
                self.connection.write_contained(&error_frame(
                    &Id::Null,
                    &RpcError::invalid_request("JSON-RPC batches are not supported on ACP v1"),
                ));
                Flow::Close
            }
            Err(FrameFailure::InvalidRequest(detail)) => {
                self.connection
                    .write_contained(&error_frame(&Id::Null, &RpcError::invalid_request(&detail)));
                Flow::Continue
            }
            Ok(Incoming::Request(frame)) => self.accept_request(frame, initialized),
            Ok(Incoming::Notification(frame)) => self.accept_notification(frame, *initialized),
            Ok(Incoming::Response(frame)) => {
                if !*initialized {
                    return self.refuse_first_frame();
                }
                self.connection.route_response(&frame.id, frame.outcome);
                Flow::Continue
            }
            Ok(Incoming::ResponseShaped) => {
                if !*initialized {
                    return self.refuse_first_frame();
                }
                Flow::Continue
            }
        }
    }

    /// Refuses a non-initialize first packet: one invalid-request answer
    /// (the null id when the frame carries none) and close.
    fn refuse_first_frame(&self) -> Flow {
        self.connection.write_contained(&error_frame(
            &Id::Null,
            &RpcError::invalid_request("first ACP message must be an initialize request"),
        ));
        Flow::Close
    }

    /// Dispatches one request; before initialize only the gate passes.
    fn accept_request(&self, frame: RequestFrame, initialized: &mut bool) -> Flow {
        if !*initialized {
            if frame.method != fr_wire::acp::methods::AGENT_INITIALIZE {
                self.connection.write_contained(&error_frame(
                    &frame.id,
                    &RpcError::invalid_request("first ACP request must be initialize"),
                ));
                return Flow::Close;
            }
            if let Err(error) = validate_initialize(&frame.params) {
                self.connection
                    .write_contained(&error_frame(&frame.id, &error));
                return Flow::Close;
            }
            *initialized = true;
        }
        let token = Arc::new(RequestToken::new(frame.id.clone()));
        self.connection.register(Arc::clone(&token));
        let connection = Arc::clone(&self.connection);
        let server = Arc::clone(&self.server);
        self.connection.spawn("fr-acp:request", move || {
            let outcome = server.handle_request(&frame, &token);
            connection.finish(&frame.id, &token, outcome);
        });
        Flow::Continue
    }

    /// Dispatches one notification.
    fn accept_notification(&self, frame: NotificationFrame, initialized: bool) -> Flow {
        if !initialized {
            return self.refuse_first_frame();
        }
        if frame.method == fr_wire::acp::methods::PROTOCOL_CANCEL_REQUEST {
            if let Ok(params) =
                serde_json::from_value::<fr_wire::acp::CancelRequestParams>(frame.params)
            {
                self.connection.cancel_request(&params.request_id);
            }
            return Flow::Continue;
        }
        let server = Arc::clone(&self.server);
        self.connection.spawn("fr-acp:notify", move || {
            server.handle_notification(&frame);
        });
        Flow::Continue
    }
}

/// Whether the reader keeps going after one frame.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Flow {
    /// Keep reading.
    Continue,
    /// Answer (already written) and stop the reader.
    Close,
}

/// Validates the initialize parameters at the gate (the SDK router's
/// version rules).
///
/// # Errors
///
/// Returns `-32602` for a non-object params or an illegal version value,
/// and `-32600` for a version this endpoint does not support.
fn validate_initialize(params: &Value) -> Result<(), RpcError> {
    let version_error = || {
        RpcError::invalid_params("initialize.protocolVersion must be a valid ACP protocol version")
    };
    let Some(object) = params.as_object() else {
        return Err(version_error());
    };
    let Some(version) = object.get("protocolVersion") else {
        return Err(version_error());
    };
    let version = version.as_u64().ok_or_else(version_error)?;
    if version > u64::from(u16::MAX) {
        return Err(version_error());
    }
    if version < 1 {
        return Err(RpcError::invalid_request(&format!(
            "unsupported ACP protocol version {version}; this endpoint supports ACP protocol version 1"
        )));
    }
    Ok(())
}

/// The production inbound over an in-memory queue (unit tests drive the
/// engine through it without touching the process stdio).
#[cfg(test)]
#[derive(Debug, Default)]
pub struct ChannelInbound {
    rx: Option<mpsc::Receiver<Option<Vec<u8>>>>,
}

#[cfg(test)]
impl ChannelInbound {
    /// Builds one queue-backed inbound plus its sender half.
    #[must_use]
    pub fn pair() -> (Self, mpsc::Sender<Option<Vec<u8>>>) {
        let (tx, rx) = mpsc::channel();
        (Self { rx: Some(rx) }, tx)
    }
}

#[cfg(test)]
impl Inbound for ChannelInbound {
    fn next_line(&mut self, stop: &AtomicBool) -> Result<Option<Vec<u8>>, String> {
        let Some(rx) = self.rx.as_ref() else {
            return Ok(None);
        };
        if stop.load(Ordering::Acquire) {
            return Ok(None);
        }
        match rx.recv() {
            Ok(Some(line)) => Ok(Some(line)),
            Ok(None) | Err(_) => Ok(None),
        }
    }
}

/// The recording writer the engine tests read from.
#[cfg(test)]
#[derive(Debug)]
pub struct RecordingWriter {
    lines: Mutex<Vec<String>>,
    signal: mpsc::Sender<()>,
    receiver: Mutex<Option<mpsc::Receiver<()>>>,
}

#[cfg(test)]
impl RecordingWriter {
    /// Builds one recording writer.
    #[must_use]
    pub fn new() -> Arc<Self> {
        let (tx, rx) = mpsc::channel();
        Arc::new(Self {
            lines: Mutex::new(Vec::new()),
            signal: tx,
            receiver: Mutex::new(Some(rx)),
        })
    }

    /// Takes the notification receiver (once).
    ///
    /// # Panics
    ///
    /// Panics when a test calls this twice (the receiver is single-use).
    pub fn receiver(&self) -> mpsc::Receiver<()> {
        let slot = crate::sync::lock(&self.receiver).take();
        slot.expect("the receiver is taken once")
    }

    /// The lines written so far.
    pub fn lines(&self) -> Vec<String> {
        crate::sync::lock(&self.lines).clone()
    }
}

#[cfg(test)]
impl LineWriter for RecordingWriter {
    fn write_line(&self, line: &str) -> Result<(), String> {
        self.lines
            .lock()
            .expect("lines lock")
            .push(line.trim_end().to_owned());
        let _ = self.signal.send(());
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::AtomicBool;
    use std::sync::{Arc, mpsc};
    use std::time::Duration;

    use fr_wire::acp::{Id, RequestFrame};
    use serde_json::{Value, json};

    use super::{ChannelInbound, Connection, Engine, LineWriter, RecordingWriter, RequestToken};
    use crate::config::Config;
    use crate::link::ScriptedLink;
    use crate::server::Server;

    /// The engine harness: the frame sender, the recorded writer, and
    /// the engine thread.
    struct Harness {
        frames: mpsc::Sender<Option<Vec<u8>>>,
        writer: Arc<RecordingWriter>,
        signals: mpsc::Receiver<()>,
        engine: std::thread::JoinHandle<u32>,
        seen: usize,
    }

    impl Harness {
        fn start() -> Self {
            let (inbound, frames) = ChannelInbound::pair();
            let writer = RecordingWriter::new();
            let signals = writer.receiver();
            let link = ScriptedLink::new(|service, _method, _payload| {
                Err(format!("service {service} is not scripted"))
            });
            let line_writer: Arc<dyn LineWriter> = Arc::clone(&writer) as Arc<dyn LineWriter>;
            let connection = Arc::new(Connection::new(line_writer));
            let server = Server::new(link, Arc::clone(&connection), &Config::default());
            let engine = Engine::new(
                connection,
                server,
                Box::new(inbound),
                Arc::new(AtomicBool::new(false)),
            );
            let engine = std::thread::spawn(move || engine.run());
            Self {
                frames,
                writer,
                signals,
                engine,
                seen: 0,
            }
        }

        fn send(&self, frame: &Value) {
            let text = serde_json::to_vec(frame).expect("frame encode");
            self.frames.send(Some(text)).expect("frame send");
        }

        fn send_raw(&self, line: &str) {
            self.frames
                .send(Some(line.as_bytes().to_vec()))
                .expect("raw send");
        }

        fn next_line(&mut self) -> Option<String> {
            loop {
                if let Some(line) = self.writer.lines().get(self.seen) {
                    self.seen += 1;
                    return Some(line.clone());
                }
                if self.signals.recv_timeout(Duration::from_secs(2)).is_err() {
                    return None;
                }
            }
        }

        fn next_frame(&mut self) -> Value {
            let line = self.next_line().expect("a response line");
            serde_json::from_str(&line).expect("response JSON")
        }

        fn initialize(&mut self) {
            self.send(&json!({
                "jsonrpc": "2.0", "id": 1, "method": "initialize",
                "params": { "protocolVersion": 1, "clientCapabilities": {} }
            }));
            let response = self.next_frame();
            assert_eq!(response["id"], 1);
            assert_eq!(response["result"]["protocolVersion"], 1);
        }

        fn finish(self) -> Vec<String> {
            drop(self.frames);
            let _ = self.engine.join();
            self.writer.lines()
        }
    }

    #[test]
    fn a_parse_error_answers_minus_32700_with_a_null_id_and_reading_continues() {
        let mut harness = Harness::start();
        harness.send_raw("not json");
        let response = harness.next_frame();
        assert_eq!(response["id"], Value::Null);
        assert_eq!(response["error"]["code"], -32_700);
        assert_eq!(response["error"]["message"], "Parse error");
        harness.initialize();
        let lines = harness.finish();
        assert_eq!(lines.len(), 2);
    }

    #[test]
    fn a_non_object_frame_answers_minus_32600() {
        let mut harness = Harness::start();
        harness.send_raw("42");
        let response = harness.next_frame();
        assert_eq!(response["error"]["code"], -32_600);
    }

    #[test]
    fn a_non_initialize_first_request_is_refused_and_closes() {
        let mut harness = Harness::start();
        harness.send(&json!({
            "jsonrpc": "2.0", "id": "n1", "method": "session/new", "params": {}
        }));
        let response = harness.next_frame();
        assert_eq!(response["id"], "n1");
        assert_eq!(response["error"]["code"], -32_600);
        assert_eq!(
            response["error"]["message"],
            "Invalid request: first ACP request must be initialize"
        );
        let lines = harness.finish();
        assert_eq!(lines.len(), 1, "the connection closed without handlers");
    }

    #[test]
    fn a_notification_first_packet_is_refused_and_closes() {
        let mut harness = Harness::start();
        harness.send(&json!({
            "jsonrpc": "2.0", "method": "session/cancel", "params": {"sessionId": "s"}
        }));
        let response = harness.next_frame();
        assert_eq!(response["id"], Value::Null);
        assert_eq!(response["error"]["code"], -32_600);
        let lines = harness.finish();
        assert_eq!(lines.len(), 1);
    }

    #[test]
    fn an_illegal_version_value_answers_minus_32602_and_an_old_version_minus_32600() {
        let mut harness = Harness::start();
        harness.send(&json!({
            "jsonrpc": "2.0", "id": 1, "method": "initialize",
            "params": { "protocolVersion": "one" }
        }));
        let response = harness.next_frame();
        assert_eq!(response["error"]["code"], -32_602);
        assert_eq!(
            response["error"]["message"],
            "Invalid params: initialize.protocolVersion must be a valid ACP protocol version"
        );
        let mut harness = Harness::start();
        harness.send(&json!({
            "jsonrpc": "2.0", "id": 2, "method": "initialize",
            "params": { "protocolVersion": 0 }
        }));
        let response = harness.next_frame();
        assert_eq!(response["error"]["code"], -32_600);
        assert_eq!(
            response["error"]["message"],
            "Invalid request: unsupported ACP protocol version 0; this endpoint supports ACP protocol version 1"
        );
    }

    #[test]
    fn a_batch_is_refused_with_minus_32600_and_closes() {
        let mut harness = Harness::start();
        harness.send(&json!([
            {"jsonrpc": "2.0", "id": 1, "method": "initialize", "params": {"protocolVersion": 1}}
        ]));
        let response = harness.next_frame();
        assert_eq!(response["error"]["code"], -32_600);
        assert!(
            response["error"]["message"]
                .as_str()
                .unwrap_or_default()
                .contains("batches are not supported")
        );
        let lines = harness.finish();
        assert_eq!(lines.len(), 1);
    }

    #[test]
    fn an_unknown_method_answers_minus_32601_with_the_method_data() {
        let mut harness = Harness::start();
        harness.initialize();
        harness.send(&json!({
            "jsonrpc": "2.0", "id": 9, "method": "session/load", "params": {}
        }));
        let response = harness.next_frame();
        assert_eq!(response["error"]["code"], -32_601);
        assert_eq!(response["error"]["data"]["method"], "session/load");
    }

    #[test]
    fn authenticate_succeeds_and_cancel_of_an_unknown_id_is_a_no_op() {
        let mut harness = Harness::start();
        harness.initialize();
        harness.send(&json!({
            "jsonrpc": "2.0", "method": "$/cancel_request", "params": {"requestId": 999}
        }));
        harness.send(&json!({
            "jsonrpc": "2.0", "id": 4, "method": "authenticate", "params": {"methodId": "x"}
        }));
        let response = harness.next_frame();
        assert_eq!(response["id"], 4);
        assert_eq!(response["result"], json!({}));
        let lines = harness.finish();
        assert_eq!(lines.len(), 2, "the unknown cancel wrote nothing");
    }

    #[test]
    fn cancel_request_answers_minus_32800_once_and_drops_the_late_result() {
        let writer = RecordingWriter::new();
        let line_writer: Arc<dyn LineWriter> = Arc::clone(&writer) as Arc<dyn LineWriter>;
        let connection = Connection::new(line_writer);
        let frame = RequestFrame {
            id: Id::String("r1".to_owned()),
            method: "session/prompt".to_owned(),
            params: json!({}),
        };
        let token = Arc::new(RequestToken::new(frame.id.clone()));
        connection.register(Arc::clone(&token));
        connection.cancel_request(&frame.id);
        assert!(token.is_cancelled());
        connection.finish(&frame.id, &token, Ok(json!({"late": true})));
        connection.cancel_request(&frame.id);
        let lines = writer.lines();
        assert_eq!(lines.len(), 1, "exactly one cancellation response");
        assert_eq!(
            lines[0],
            r#"{"jsonrpc":"2.0","id":"r1","error":{"code":-32800,"message":"Request cancelled"}}"#
        );
    }

    #[test]
    fn an_outbound_request_waits_for_its_response_and_fails_on_close() {
        let writer = RecordingWriter::new();
        let signals = writer.receiver();
        let connection = Arc::new(Connection::new(Arc::clone(&writer) as Arc<dyn LineWriter>));
        let worker = Arc::clone(&connection);
        let request = std::thread::spawn(move || {
            worker.request("session/request_permission", &json!({"sessionId": "s"}))
        });
        // The request frame reaches the writer first.
        signals
            .recv_timeout(Duration::from_secs(2))
            .expect("request line");
        let sent: Value = serde_json::from_str(&writer.lines()[0]).expect("request frame JSON");
        assert_eq!(sent["method"], "session/request_permission");
        let response_id = sent["id"].clone();
        connection.route_response(
            &serde_json::from_value::<Id>(response_id).expect("id"),
            Ok(json!({"outcome": "cancelled"})),
        );
        assert_eq!(
            request.join().expect("request thread").expect("reply"),
            json!({"outcome": "cancelled"})
        );
        let worker = Arc::clone(&connection);
        let pending = std::thread::spawn(move || worker.request("x", &json!({})));
        signals
            .recv_timeout(Duration::from_secs(2))
            .expect("second request line");
        connection.close();
        let error = pending.join().expect("pending thread").expect_err("closed");
        assert_eq!(error.code, -32_603);
    }

    #[test]
    fn recording_writer_collects_the_protocol_lines() {
        let writer = RecordingWriter::new();
        writer.write_line("a\n").expect("write");
        assert_eq!(writer.lines(), vec!["a".to_owned()]);
    }
}
