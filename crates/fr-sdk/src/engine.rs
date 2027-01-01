//! The SDK protocol engine: newline-delimited JSON-RPC 2.0 over stdio,
//! per-request handler threads, and the outbound notification face.
//!
//! Frame semantics follow the dsh `JsonRpcLineTransport` (the wire
//! authority): a malformed line is ignored with no answer; a non-object
//! frame is ignored; a frame with a string-or-number id and a string
//! method is a request, id alone is a response (resolved against the
//! pending outbound-request table), method alone is a notification (no
//! server handler, dropped). Handler failures answer `-32603` with the
//! failure message and no `data`; `-32601` exists only for an
//! uninstalled handler, and the SDK server installs one always.

use std::io::Write as _;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use serde_json::Value;

use crate::codec::{LineBuffer, MAX_LINE_BYTES};
use crate::outbound::{OutboundFailure, OutboundRequest, PendingOutbox};
use crate::server::Server;
use crate::sync;
use crate::wire;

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
    let _ = writeln!(err, "fr: sdk: {message}");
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

/// One connection's shared state: the writer and the handler threads.
#[derive(Debug)]
pub struct Connection {
    writer: Arc<dyn LineWriter>,
    closed: AtomicBool,
    threads: Mutex<Vec<std::thread::JoinHandle<()>>>,
    outbox: PendingOutbox,
}

impl Connection {
    /// Builds one connection over a writer.
    #[must_use]
    pub fn new(writer: Arc<dyn LineWriter>) -> Self {
        Self {
            writer,
            closed: AtomicBool::new(false),
            threads: Mutex::new(Vec::new()),
            outbox: PendingOutbox::default(),
        }
    }

    /// Whether the connection is closed (EOF or teardown).
    #[must_use]
    pub fn is_closed(&self) -> bool {
        self.closed.load(Ordering::Acquire)
    }

    /// Writes one frame line, containing failures for fire-and-forget
    /// frames (the dsh notifier's contained transport failure). The
    /// newline is part of the frame (the dsh transport writes
    /// `JSON.stringify(message)` followed by a newline; the `LineWriter`
    /// contract expects the caller to include it).
    fn write_frame(&self, frame: &Value) -> Result<(), String> {
        if self.is_closed() {
            return Err("the SDK connection is closed".to_owned());
        }
        let line = serde_json::to_string(frame)
            .map_err(|error| format!("frame encode failed: {error}"))?;
        self.writer.write_line(&format!("{line}\n"))
    }

    /// Writes one frame, logging failures (notifications and contained
    /// responses).
    pub fn write_contained(&self, frame: &Value) {
        if let Err(error) = self.write_frame(frame) {
            warn(&format!("frame delivery failed: {error}"));
        }
    }

    /// Registers and writes one server-to-client request; the returned
    /// handle blocks until the matching response, cancellation, or
    /// transport failure settles it.
    ///
    /// # Errors
    ///
    /// Returns the transport failure when the connection is closed or
    /// the frame write fails.
    pub fn send_request(
        &self,
        id: &str,
        method: &str,
        params: &Value,
    ) -> Result<OutboundRequest, OutboundFailure> {
        if self.is_closed() {
            return Err(OutboundFailure::Transport(
                "the SDK connection is closed".to_owned(),
            ));
        }
        let request = self.outbox.register(id);
        let frame = serde_json::json!({
            "jsonrpc": "2.0",
            "id": id,
            "method": method,
            "params": params,
        });
        if let Err(error) = self.write_frame(&frame) {
            let failure = OutboundFailure::Transport(format!("frame delivery failed: {error}"));
            self.outbox.cancel(id, &failure);
            return Err(failure);
        }
        Ok(request)
    }

    /// Resolves one inbound response frame against the pending table.
    pub fn resolve_response(&self, id: &str, frame: &Value) {
        self.outbox.resolve(id, frame);
    }

    /// Cancels one pending outbound request; returns whether it was
    /// still waiting.
    pub fn cancel_request(&self, id: &str, failure: &OutboundFailure) -> bool {
        self.outbox.cancel(id, failure)
    }

    /// Cancels every pending outbound request with one failure.
    pub fn cancel_all_requests(&self, failure: &OutboundFailure) {
        self.outbox.cancel_all(failure);
    }

    /// Sends one server-to-client notification.
    pub fn notify(&self, method: &str, params: &Value) {
        self.write_contained(&serde_json::json!({
            "jsonrpc": "2.0",
            "method": method,
            "params": params,
        }));
    }

    /// Answers one request exactly once: the result frame on success,
    /// the `-32603` error frame on a handler failure (the dsh writeError
    /// face carries no `data`).
    pub fn finish(&self, id: &Value, outcome: Result<&Value, &str>) {
        let frame = match outcome {
            Ok(result) => serde_json::json!({ "jsonrpc": "2.0", "id": id, "result": result }),
            Err(message) => serde_json::json!({
                "jsonrpc": "2.0",
                "id": id,
                "error": { "code": -32_603, "message": message },
            }),
        };
        self.write_contained(&frame);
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
            Ok(handle) => sync::lock(&self.threads).push(handle),
            Err(error) => warn(&format!("thread spawn failed: {error}")),
        }
    }

    /// Joins every handler thread (the teardown discipline).
    pub fn join_threads(&self) {
        let threads = {
            let mut threads = sync::lock(&self.threads);
            std::mem::take(&mut *threads)
        };
        for thread in threads {
            let _ = thread.join();
        }
    }

    /// Marks the connection closed and settles every pending outbound
    /// request as a transport failure.
    pub fn close(&self) {
        self.closed.store(true, Ordering::Release);
        self.outbox.cancel_all(&OutboundFailure::Transport(
            "the SDK connection is closed".to_owned(),
        ));
    }
}

/// The reading engine: one thread consuming inbound lines until EOF or
/// teardown, dispatching each request onto a handler thread.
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

    /// Runs the reader loop to EOF or teardown; returns the process exit
    /// code.
    #[must_use]
    pub fn run(mut self) -> u32 {
        loop {
            if self.stop.load(Ordering::Acquire) {
                self.shutdown();
                return 0;
            }
            let line = match self.inbound.next_line(&self.stop) {
                Ok(Some(line)) => line,
                Ok(None) => {
                    if !self.stop.load(Ordering::Acquire) {
                        self.server.note_process_event("stdin closed");
                    }
                    self.shutdown();
                    return 0;
                }
                Err(error) => {
                    warn(&format!("stdin failed: {error}"));
                    self.shutdown();
                    return 1;
                }
            };
            self.consume(&line);
        }
    }

    /// Stops the server (the single-flight teardown, which cancels and
    /// settles pending outbound requests), then closes the connection
    /// and joins the handler threads (idempotent).
    fn shutdown(&self) {
        let _ = self.server.shutdown();
        self.connection.close();
        self.connection.join_threads();
    }

    /// Consumes one raw line (the dsh `handleLine` classification:
    /// id+method request, id-only response, method-only notification,
    /// anything else ignored).
    fn consume(&self, line: &[u8]) {
        let text = String::from_utf8_lossy(line);
        let trimmed = text.trim();
        if trimmed.is_empty() {
            return;
        }
        let Ok(frame) = serde_json::from_str::<Value>(trimmed) else {
            // A malformed peer line is ignored with no answer.
            return;
        };
        let Some(object) = frame.as_object() else {
            return;
        };
        let id = object.get("id").filter(|value| is_wire_id(value));
        let method = object.get("method").and_then(Value::as_str);
        if let (Some(id), Some(method)) = (id, method) {
            let params = object_params(object.get("params"));
            self.accept_request(id.clone(), method.to_owned(), params);
            return;
        }
        if let (Some(id), None) = (id, method)
            && let Some(id) = id.as_str()
        {
            // A response frame for one pending server-to-client request;
            // unknown and late ids are ignored by the outbox.
            self.connection.resolve_response(id, &frame);
        }
        // Notifications (no server handler) and frames carrying neither
        // a usable id nor a method drop silently.
    }

    /// Dispatches one request onto a handler thread; the response frame
    /// (and, for a successful shutdown, the exit request) follows the
    /// dsh `setImmediate(disposeAndExit)` order: the reply is written
    /// first, the exit ask leaves only after a successful shutdown
    /// response.
    fn accept_request(&self, id: Value, method: String, params: Value) {
        let connection = Arc::clone(&self.connection);
        let server = Arc::clone(&self.server);
        self.connection.spawn("fr-sdk:request", move || {
            let outcome = server.handle_request(&method, &params);
            let exit = method == wire::methods::SHUTDOWN && outcome.is_ok();
            let result = outcome.as_ref().map_err(String::as_str);
            connection.finish(&id, result);
            if exit {
                server
                    .link()
                    .emit(wire::EVENT_EXIT, &serde_json::json!({ "code": 0 }));
            }
        });
    }
}

/// Whether one JSON value can carry a JSON-RPC id (the dsh typeof gate:
/// string or number only; `null`, booleans, arrays, and objects are not
/// ids).
fn is_wire_id(value: &Value) -> bool {
    value.is_string() || value.is_number()
}

/// Normalizes JSON-RPC `params` to a plain object (arrays, scalars, and
/// nulls collapse to `{}`; the dsh `objectParams` twin).
fn object_params(params: Option<&Value>) -> Value {
    match params {
        Some(value) if value.is_object() => value.clone(),
        _ => serde_json::json!({}),
    }
}

/// The production inbound over an in-memory queue (unit tests drive the
/// engine through it without touching the process stdio).
#[cfg(test)]
#[derive(Debug, Default)]
pub struct ChannelInbound {
    rx: Option<std::sync::mpsc::Receiver<Option<Vec<u8>>>>,
}

#[cfg(test)]
impl ChannelInbound {
    /// Builds one queue-backed inbound plus its sender half.
    #[must_use]
    pub fn pair() -> (Self, std::sync::mpsc::Sender<Option<Vec<u8>>>) {
        let (tx, rx) = std::sync::mpsc::channel();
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
    signal: std::sync::mpsc::Sender<()>,
    receiver: Mutex<Option<std::sync::mpsc::Receiver<()>>>,
}

#[cfg(test)]
impl RecordingWriter {
    /// Builds one recording writer.
    #[must_use]
    pub fn new() -> Arc<Self> {
        let (tx, rx) = std::sync::mpsc::channel();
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
    pub fn receiver(&self) -> std::sync::mpsc::Receiver<()> {
        let slot = sync::lock(&self.receiver).take();
        slot.expect("the receiver is taken once")
    }

    /// The lines written so far.
    pub fn lines(&self) -> Vec<String> {
        sync::lock(&self.lines).clone()
    }
}

#[cfg(test)]
impl LineWriter for RecordingWriter {
    fn write_line(&self, line: &str) -> Result<(), String> {
        sync::lock(&self.lines).push(line.trim_end().to_owned());
        let _ = self.signal.send(());
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::AtomicBool;
    use std::sync::{Arc, mpsc};
    use std::time::Duration;

    use serde_json::{Value, json};

    use super::{ChannelInbound, Connection, Engine, LineWriter, RecordingWriter};
    use crate::config::Config;
    use crate::link::ScriptedLink;
    use crate::outbound::{CancelCause, OutboundFailure, PendingOutbox};
    use crate::server::Server;

    /// The engine harness: the frame sender, the recorded writer, and
    /// the engine thread.
    struct Harness {
        frames: mpsc::Sender<Option<Vec<u8>>>,
        writer: Arc<RecordingWriter>,
        signals: mpsc::Receiver<()>,
        engine: std::thread::JoinHandle<u32>,
        connection: Arc<Connection>,
        seen: usize,
    }

    impl Harness {
        fn start() -> Self {
            let (inbound, frames) = ChannelInbound::pair();
            let writer = RecordingWriter::new();
            let signals = writer.receiver();
            let link = ScriptedLink::new(|service, method, _payload| {
                // The zero-session shutdown always drains (the dsh
                // drainDescendants([]) face); every other service is
                // unscripted.
                if service == fr_wire::services::subagents::SERVICE_NAME
                    && method == fr_wire::services::subagents::METHOD_DRAIN_DESCENDANTS
                {
                    return Ok(json!({}));
                }
                Err(format!("service {service} is not scripted"))
            });
            let line_writer: Arc<dyn LineWriter> = Arc::clone(&writer) as Arc<dyn LineWriter>;
            let connection = Arc::new(Connection::new(line_writer));
            let server = Arc::new(Server::new(
                link,
                Arc::clone(&connection),
                &Config::default(),
            ));
            let engine_connection = Arc::clone(&connection);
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
                connection: engine_connection,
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

        fn finish(self) -> Vec<String> {
            drop(self.frames);
            let _ = self.engine.join();
            self.writer.lines()
        }

        fn start_outbound(
            &self,
            method: &str,
            params: &Value,
        ) -> (String, crate::outbound::OutboundRequest) {
            let id = PendingOutbox::fresh_id();
            let request = self
                .connection
                .send_request(&id, method, params)
                .expect("the outbound request writes");
            (id, request)
        }
    }

    #[test]
    fn a_malformed_line_is_ignored_with_no_answer_and_reading_continues() {
        let mut harness = Harness::start();
        harness.send_raw("not json");
        harness.send_raw("[1, 2, 3]");
        harness.send(&json!({
            "jsonrpc": "2.0", "id": 1, "method": "shutdown", "params": {}
        }));
        let response = harness.next_frame();
        assert_eq!(response["id"], 1);
        assert_eq!(response["result"], json!({}));
        let lines = harness.finish();
        assert_eq!(lines.len(), 1, "the malformed lines wrote nothing");
    }

    #[test]
    fn an_unknown_method_answers_minus_32603_never_minus_32601() {
        let mut harness = Harness::start();
        harness.send(&json!({
            "jsonrpc": "2.0", "id": "r1", "method": "session/load", "params": {}
        }));
        let response = harness.next_frame();
        assert_eq!(response["id"], "r1");
        assert_eq!(response["error"]["code"], -32_603);
        assert!(
            response["error"]["message"]
                .as_str()
                .is_some_and(|message| message.contains("unknown")),
            "the default handler's failure text: {response}"
        );
        assert!(
            response["error"].get("data").is_none(),
            "the dsh writeError face carries no data: {response}"
        );
        let lines = harness.finish();
        assert_eq!(lines.len(), 1);
    }

    #[test]
    fn a_handler_failure_answers_minus_32603_with_the_message() {
        let mut harness = Harness::start();
        harness.send(&json!({
            "jsonrpc": "2.0", "id": 2, "method": "session/prompt",
            "params": { "sessionId": "s" }
        }));
        let response = harness.next_frame();
        assert_eq!(response["error"]["code"], -32_603);
        assert!(
            response["error"]["message"]
                .as_str()
                .is_some_and(|message| message.contains("not initialized")),
            "{response}"
        );
        let _ = harness.finish();
    }

    #[test]
    fn a_response_frame_is_a_no_op_and_a_notification_is_dropped() {
        let mut harness = Harness::start();
        harness.send(&json!({ "jsonrpc": "2.0", "id": 99, "result": {} }));
        harness.send(&json!({
            "jsonrpc": "2.0", "method": "session/cancel", "params": {}
        }));
        harness.send(&json!({
            "jsonrpc": "2.0", "id": 3, "method": "shutdown", "params": {}
        }));
        let response = harness.next_frame();
        assert_eq!(response["id"], 3);
        let lines = harness.finish();
        assert_eq!(
            lines.len(),
            1,
            "the response and notification wrote nothing"
        );
    }

    #[test]
    fn params_collapse_to_an_empty_object_for_arrays_and_scalars() {
        let mut harness = Harness::start();
        // session/wait with array params refuses on the missing string
        // sessionId (the collapse reached the handler as {}).
        harness.send_raw(r#"{"jsonrpc":"2.0","id":4,"method":"session/wait","params":[1]}"#);
        let response = harness.next_frame();
        assert!(
            response["error"]["message"]
                .as_str()
                .is_some_and(|message| message.contains("requires a sessionId string")),
            "{response}"
        );
        let _ = harness.finish();
    }

    #[test]
    fn the_result_frame_echoes_the_verbatim_client_id() {
        let mut harness = Harness::start();
        harness.send(&json!({
            "jsonrpc": "2.0", "id": "req_abc123", "method": "shutdown", "params": {}
        }));
        let response = harness.next_frame();
        assert_eq!(response["id"], "req_abc123");
        assert_eq!(response["jsonrpc"], "2.0");
        assert_eq!(response["result"], json!({}));
        let _ = harness.finish();
    }

    #[test]
    fn a_successful_shutdown_response_writes_before_the_exit_event() {
        let (inbound, frames) = ChannelInbound::pair();
        let writer = RecordingWriter::new();
        let signals = writer.receiver();
        let emitted: Arc<std::sync::Mutex<Vec<(String, Value)>>> =
            Arc::new(std::sync::Mutex::new(Vec::new()));
        let emitted_sink = Arc::clone(&emitted);
        let line_writer: Arc<dyn LineWriter> = Arc::clone(&writer) as Arc<dyn LineWriter>;
        let connection = Arc::new(Connection::new(line_writer));
        let server = Arc::new(Server::new(
            Arc::new(ScriptedExitLink {
                handler: Box::new(|_service, _method, _payload| Ok(json!({}))),
                emitted: Arc::clone(&emitted_sink),
            }) as Arc<dyn crate::link::Link>,
            Arc::clone(&connection),
            &Config::default(),
        ));
        let engine = Engine::new(
            connection,
            server,
            Box::new(inbound),
            Arc::new(AtomicBool::new(false)),
        );
        let engine = std::thread::spawn(move || engine.run());
        frames
            .send(Some(
                serde_json::to_vec(&json!({
                    "jsonrpc": "2.0", "id": 7, "method": "shutdown", "params": {}
                }))
                .expect("frame encode"),
            ))
            .expect("frame send");
        let _ = signals.recv_timeout(Duration::from_secs(2));
        drop(frames);
        let _ = engine.join();
        let lines = writer.lines();
        assert_eq!(lines.len(), 1, "the shutdown response: {lines:?}");
        let recorded = emitted.lock().expect("emitted lock").clone();
        assert_eq!(recorded.len(), 1, "one exit event: {recorded:?}");
        assert_eq!(recorded[0].0, "sdk/exit");
        assert_eq!(recorded[0].1["code"], 0);
    }

    /// The scripted service handler face.
    type ScriptedHandler = Box<dyn Fn(&str, u32, &Value) -> Result<Value, String> + Send + Sync>;

    /// A scripted link that records emissions (the exit-order pin).
    struct ScriptedExitLink {
        handler: ScriptedHandler,
        emitted: Arc<std::sync::Mutex<Vec<(String, Value)>>>,
    }

    impl std::fmt::Debug for ScriptedExitLink {
        fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
            f.debug_struct("ScriptedExitLink").finish_non_exhaustive()
        }
    }

    impl crate::link::Link for ScriptedExitLink {
        fn require(&self, service: &str, method: u32, payload: &Value) -> Result<Value, String> {
            (self.handler)(service, method, payload)
        }

        fn emit(&self, event: &str, payload: &Value) {
            self.emitted
                .lock()
                .expect("emitted lock")
                .push((event.to_owned(), payload.clone()));
        }

        fn grant(&self, _target: &str, _granted: &str) -> Result<(), String> {
            Ok(())
        }
    }

    #[test]
    fn outbound_requests_correlate_responses_and_ignore_late_frames() {
        let mut harness = Harness::start();
        let (first_id, first) = harness.start_outbound("approval/request", &json!({"a": 1}));
        let (second_id, second) = harness.start_outbound("user-question/ask", &json!({"b": 2}));
        assert!(first_id.starts_with("req_"), "{first_id}");
        assert_eq!(first_id.len(), 36, "req_ plus 32 hex chars: {first_id}");
        assert_ne!(first_id, second_id);
        assert_eq!(first.id(), first_id);
        let frame1 = harness.next_frame();
        let frame2 = harness.next_frame();
        assert_eq!(frame1["id"], json!(first_id));
        assert_eq!(frame1["method"], json!("approval/request"));
        assert_eq!(frame1["params"], json!({"a": 1}));
        assert_eq!(frame2["id"], json!(second_id));
        assert_eq!(frame2["method"], json!("user-question/ask"));

        // Answer out of order: the second request resolves first with an
        // error object, the first later with a result.
        harness.send(&json!({
            "jsonrpc": "2.0",
            "id": second_id,
            "error": { "code": -32_603, "message": "no decision", "data": { "why": "test" } }
        }));
        let second_error = second
            .wait()
            .expect_err("the error frame settles the request");
        assert_eq!(
            second_error,
            OutboundFailure::Rpc {
                code: Some(-32_603),
                message: "no decision".to_owned(),
                data: Some(json!({ "why": "test" })),
            }
        );
        harness.send(&json!({
            "jsonrpc": "2.0",
            "id": first_id,
            "result": { "outcome": "allowed-once" }
        }));
        assert_eq!(
            first.wait().expect("the result"),
            json!({ "outcome": "allowed-once" })
        );

        // A late duplicate and an unknown id never wake anything nor
        // corrupt the next request; a frame without result resolves null.
        harness.send(&json!({ "jsonrpc": "2.0", "id": first_id, "result": { "late": true } }));
        harness.send(&json!({ "jsonrpc": "2.0", "id": "req_unknown", "result": {} }));
        let (third_id, third) = harness.start_outbound("approval/request", &json!({}));
        let _ = harness.next_frame();
        harness.send(&json!({ "jsonrpc": "2.0", "id": third_id }));
        assert_eq!(third.wait().expect("missing result is null"), Value::Null);
        let _ = harness.finish();
    }

    #[test]
    fn a_dead_activation_settles_an_outbound_wait_as_shutdown_cancelled() {
        let mut harness = Harness::start();
        let (id, request) = harness.start_outbound("user-question/ask", &json!({}));
        let _ = harness.next_frame();
        let error = request
            .wait_alive(&|| false)
            .expect_err("the dead activation cancels the wait");
        assert_eq!(error, OutboundFailure::Cancelled(CancelCause::Shutdown));
        assert!(
            harness
                .connection
                .cancel_request(&id, &OutboundFailure::Cancelled(CancelCause::Shutdown),)
        );
        let _ = harness.finish();
    }

    #[test]
    fn outbound_requests_settle_on_cancel_close_and_close_connection() {
        let mut harness = Harness::start();
        let (cancelled_id, cancelled) = harness.start_outbound("approval/request", &json!({}));
        let _ = harness.next_frame();
        assert!(harness.connection.cancel_request(
            &cancelled_id,
            &OutboundFailure::Cancelled(CancelCause::SessionDisposed),
        ));
        assert_eq!(
            cancelled.wait().expect_err("cancelled"),
            OutboundFailure::Cancelled(CancelCause::SessionDisposed)
        );
        harness.send(&json!({ "jsonrpc": "2.0", "id": cancelled_id, "result": {} }));
        let _ = harness.finish();

        let mut harness = Harness::start();
        let (_closed_id, closed) = harness.start_outbound("approval/request", &json!({}));
        let _ = harness.next_frame();
        harness.connection.close();
        assert!(matches!(
            closed.wait().expect_err("closed"),
            OutboundFailure::Transport(_)
        ));
        let _ = harness.finish();

        let mut harness = Harness::start();
        let (_shutdown_id, shutdown) = harness.start_outbound("approval/request", &json!({}));
        let _ = harness.next_frame();
        harness.send(&json!({
            "jsonrpc": "2.0", "id": "s1", "method": "shutdown", "params": {}
        }));
        assert_eq!(
            shutdown.wait().expect_err("shutdown cancels"),
            OutboundFailure::Cancelled(CancelCause::Shutdown)
        );
        let response = harness.next_frame();
        assert_eq!(response["id"], json!("s1"));
        let _ = harness.finish();
    }
}
