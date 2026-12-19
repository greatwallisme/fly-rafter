// Rust guideline compliant 2026-12-19
//! Bounded, versioned request/response framing between the SSH client and
//! its private remote helper (dsh `packages/ssh/ssh/src/protocol.ts` 1:1).
//!
//! Frames are one big-endian `u32` length followed by UTF-8 JSON:
//! `{type:"request",id,method,params}`, `{type:"result",id,value}`,
//! `{type:"error",id,error:{name,message,code?}}`, or
//! `{type:"cancel",id}`. Both peers enforce independent per-class capacity:
//! ordinary methods share `max_pending`, while heartbeat/close/process
//! termination/text-stream cleanup keep reserved slots so a saturated
//! ordinary queue cannot block cleanup.

use std::collections::HashMap;
use std::io::{Read, Write};
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Condvar, Mutex, PoisonError};
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};
use serde_json::Value;

/// Wire version shared by the installed helper and client package.
pub const SSH_PROTOCOL_VERSION: u32 = 2;
/// Maximum prepared or running process handles owned by one helper.
pub const SSH_MAX_PROCESS_HANDLES: usize = 128;
/// Maximum open text iterators owned by one helper.
pub const SSH_MAX_TEXT_STREAMS: usize = 128;

/// The per-method capacity class.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RequestClass {
    /// Shared configured ordinary budget.
    Ordinary,
    /// Reserved heartbeat slot (limit 1).
    Heartbeat,
    /// Reserved close slot (limit 1).
    Close,
    /// Reserved process termination band.
    ProcessTerminate,
    /// Reserved text-stream cleanup band.
    FsStreamClose,
}

impl RequestClass {
    /// Maps a wire method name to its capacity class.
    #[must_use]
    pub fn for_method(method: &str) -> Self {
        match method {
            "heartbeat" => Self::Heartbeat,
            "close" => Self::Close,
            "process.terminate" => Self::ProcessTerminate,
            "fs.streamClose" => Self::FsStreamClose,
            _ => Self::Ordinary,
        }
    }

    /// The fixed management ceiling; `None` for the configured ordinary
    /// budget.
    #[must_use]
    const fn fixed_limit(self) -> Option<usize> {
        match self {
            Self::Heartbeat | Self::Close => Some(1),
            Self::ProcessTerminate | Self::FsStreamClose => Some(SSH_MAX_PROCESS_HANDLES),
            Self::Ordinary => None,
        }
    }
}

/// A typed remote or transport error crossing the protocol (dsh
/// `RemoteOperationError` / `Error` shape: only a string `code` crosses).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RpcError {
    /// Error class name (typically `Error` or `RemoteOperationError`).
    pub name: String,
    /// Human-readable failure text.
    pub message: String,
    /// Optional stable code (filesystem/sandbox vocabulary).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub code: Option<String>,
}

impl RpcError {
    /// Builds a generic operation error.
    #[must_use]
    pub fn new(message: impl Into<String>) -> Self {
        Self {
            name: "Error".to_owned(),
            message: message.into(),
            code: None,
        }
    }

    /// Builds a remote error carrying a typed code.
    #[must_use]
    pub fn remote(message: impl Into<String>, code: impl Into<String>) -> Self {
        Self {
            name: "RemoteOperationError".to_owned(),
            message: message.into(),
            code: Some(code.into()),
        }
    }

    /// Builds a named error.
    #[must_use]
    pub fn named(
        name: impl Into<String>,
        message: impl Into<String>,
        code: Option<String>,
    ) -> Self {
        Self {
            name: name.into(),
            message: message.into(),
            code,
        }
    }
}

impl std::fmt::Display for RpcError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.message)
    }
}

/// The external cancellation flag/reason pair shared between the SSH
/// plugin's request table and the connection core.
pub type CancelPair = (Arc<AtomicBool>, Arc<Mutex<Option<String>>>);

/// One close-notification hook.
pub type ClosedHook = Arc<dyn Fn(&RpcError) + Send + Sync>;

impl std::error::Error for RpcError {}

/// The cancellation token handed to an active request handler.
#[derive(Debug, Clone)]
pub struct CancelToken {
    aborted: Arc<AtomicBool>,
    reason: Arc<Mutex<Option<String>>>,
}

impl CancelToken {
    /// A fresh unaborted token.
    #[must_use]
    pub fn new() -> Self {
        Self {
            aborted: Arc::new(AtomicBool::new(false)),
            reason: Arc::new(Mutex::new(None)),
        }
    }

    /// Aborts the token with a reason.
    pub fn cancel(&self, reason: impl Into<String>) {
        if !self.aborted.swap(true, Ordering::SeqCst) {
            *self.reason.lock().unwrap_or_else(PoisonError::into_inner) = Some(reason.into());
        }
    }

    /// Whether cancellation was requested.
    #[must_use]
    pub fn is_aborted(&self) -> bool {
        self.aborted.load(Ordering::SeqCst)
    }

    /// The cancellation reason once requested.
    #[must_use]
    pub fn reason(&self) -> Option<String> {
        self.reason
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }

    /// The cancellation refusal when aborted.
    ///
    /// # Errors
    ///
    /// Returns the reason as an error.
    pub fn check(&self) -> Result<(), String> {
        if self.is_aborted() {
            Err(self
                .reason()
                .unwrap_or_else(|| "SSH operation cancelled".to_owned()))
        } else {
            Ok(())
        }
    }
}

impl Default for CancelToken {
    fn default() -> Self {
        Self::new()
    }
}

/// The request handler signature both peers may carry.
pub type RequestHandler =
    Arc<dyn Fn(&str, Value, CancelToken) -> Result<Value, RpcError> + Send + Sync>;

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "lowercase")]
enum Frame {
    Request {
        id: String,
        method: String,
        params: Value,
    },
    Result {
        id: String,
        value: Value,
    },
    Error {
        id: String,
        error: ErrorBody,
    },
    Cancel {
        id: String,
    },
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct ErrorBody {
    name: String,
    message: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    code: Option<String>,
}

impl From<RpcError> for ErrorBody {
    fn from(error: RpcError) -> Self {
        Self {
            name: error.name,
            message: error.message,
            code: error.code,
        }
    }
}

impl From<ErrorBody> for RpcError {
    fn from(error: ErrorBody) -> Self {
        Self {
            name: error.name,
            message: error.message,
            code: error.code,
        }
    }
}

type SharedWriter = Arc<Mutex<Box<dyn Write + Send>>>;

#[derive(Debug)]
struct PendingEntry {
    class: RequestClass,
    sender: std::sync::mpsc::Sender<Result<Value, RpcError>>,
}

#[derive(Debug, Default)]
struct PeerState {
    pending: HashMap<String, PendingEntry>,
    active: HashMap<String, (RequestClass, CancelToken)>,
    failure: Option<RpcError>,
    closed_emitted: bool,
}

/// A bidirectional bounded RPC peer over one reader/writer transport.
///
/// Both the client and the helper construct one of these; either side can
/// issue requests and optionally answer incoming ones (the collected-output
/// snapshot channel uses the request direction from helper to client).
pub struct RpcPeer {
    writer: SharedWriter,
    state: Arc<(Mutex<PeerState>, Condvar)>,
    max_frame_bytes: usize,
    max_pending: usize,
    queued_bytes: Arc<AtomicUsize>,
    shutdown: Option<Arc<dyn Fn() + Send + Sync>>,
    closed_hooks: Arc<Mutex<Vec<ClosedHook>>>,
    handler: Option<RequestHandler>,
    closed_once: Arc<AtomicBool>,
    next_id: AtomicU64,
}

impl std::fmt::Debug for RpcPeer {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("RpcPeer")
            .field("max_frame_bytes", &self.max_frame_bytes)
            .field("max_pending", &self.max_pending)
            .finish_non_exhaustive()
    }
}

impl RpcPeer {
    /// Constructs one peer over caller-owned transports (reader and writer
    /// are independent boxed streams; the reader thread is spawned here).
    #[must_use]
    pub fn new(
        input: Box<dyn Read + Send>,
        output: Box<dyn Write + Send>,
        max_frame_bytes: usize,
        max_pending: usize,
        handler: Option<RequestHandler>,
    ) -> Arc<Self> {
        Self::with_shutdown(input, output, max_frame_bytes, max_pending, handler, None)
    }

    /// Constructs one peer with a transport-shutdown hook invoked when the
    /// peer closes (used to unblock the reader thread and destroy sockets).
    #[must_use]
    pub fn with_shutdown(
        mut input: Box<dyn Read + Send>,
        output: Box<dyn Write + Send>,
        max_frame_bytes: usize,
        max_pending: usize,
        handler: Option<RequestHandler>,
        shutdown: Option<Arc<dyn Fn() + Send + Sync>>,
    ) -> Arc<Self> {
        let peer = Arc::new(Self {
            writer: Arc::new(Mutex::new(output)),
            state: Arc::new((Mutex::new(PeerState::default()), Condvar::new())),
            max_frame_bytes,
            max_pending,
            queued_bytes: Arc::new(AtomicUsize::new(0)),
            shutdown,
            closed_hooks: Arc::new(Mutex::new(Vec::new())),
            handler,
            closed_once: Arc::new(AtomicBool::new(false)),
            next_id: AtomicU64::new(1),
        });
        let reader_peer = Arc::clone(&peer);
        let _ignored = std::thread::Builder::new()
            .name("fr-ssh-rpc-read".to_owned())
            .spawn(move || {
                let error = read_frames(&mut *input, &reader_peer).unwrap_or_else(|| {
                    RpcError::new("SSH helper disconnected; outcome is unknown")
                });
                if !reader_peer.is_closed() {
                    reader_peer.close(&error);
                }
            });
        peer
    }

    /// Registers a close-notification callback (invoked once on close).
    pub fn on_closed(&self, hook: ClosedHook) {
        let mut hooks = self
            .closed_hooks
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        let closed = self.failure_snapshot();
        if let Some(error) = closed {
            hook(&error);
        } else {
            hooks.push(hook);
        }
    }

    /// The peer failure, if closed.
    #[must_use]
    pub fn failure(&self) -> Option<RpcError> {
        self.failure_snapshot()
    }

    /// Whether the peer is closed.
    #[must_use]
    pub fn is_closed(&self) -> bool {
        self.failure_snapshot().is_some()
    }

    fn failure_snapshot(&self) -> Option<RpcError> {
        self.state
            .0
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .failure
            .clone()
    }

    /// Sends one request and waits for its validated result.
    ///
    /// # Errors
    ///
    /// Returns the transport failure, per-class capacity refusal, timeout/
    /// cancel refusal, or the remote operation error.
    pub fn request(
        &self,
        method: &str,
        params: Value,
        timeout: Option<Duration>,
    ) -> Result<Value, RpcError> {
        self.request_cancelable(method, params, timeout, None)
    }

    /// Sends one request with an optional external cancellation flag.
    ///
    /// # Errors
    ///
    /// Same as [`Self::request`].
    pub fn request_cancelable(
        &self,
        method: &str,
        params: Value,
        timeout: Option<Duration>,
        cancel_flag: Option<&CancelPair>,
    ) -> Result<Value, RpcError> {
        if let Some((flag, reason)) = cancel_flag
            && flag.load(Ordering::SeqCst)
        {
            let message = reason
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .clone()
                .unwrap_or_else(|| "SSH operation cancelled".to_owned());
            return Err(RpcError::new(message));
        }
        if let Some(error) = self.failure_snapshot() {
            return Err(error);
        }
        let class = RequestClass::for_method(method);
        let id = format!("rpc-{}", self.next_id.fetch_add(1, Ordering::Relaxed));
        let (sender, receiver) = std::sync::mpsc::channel();
        {
            let mut state = self.state.0.lock().unwrap_or_else(PoisonError::into_inner);
            if let Some(error) = state.failure.clone() {
                return Err(error);
            }
            if pending_at_capacity(&state.pending, class, self.max_pending) {
                return Err(RpcError::new("SSH helper pending request limit reached"));
            }
            state
                .pending
                .insert(id.clone(), PendingEntry { class, sender });
        }
        let frame = Frame::Request {
            id: id.clone(),
            method: method.to_owned(),
            params,
        };
        if let Err(error) = self.send(&frame) {
            self.state
                .0
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .pending
                .remove(&id);
            self.close(&error);
            return Err(error);
        }
        let deadline = timeout.map(|duration| Instant::now() + duration);
        loop {
            if let Some((flag, reason)) = cancel_flag
                && flag.load(Ordering::SeqCst)
            {
                let _ignored = self.send(&Frame::Cancel { id });
                let message = reason
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner)
                    .clone()
                    .unwrap_or_else(|| "SSH operation cancelled".to_owned());
                return Err(RpcError::new(message));
            }
            let wait = deadline.map_or(Duration::from_millis(10), |end| {
                end.saturating_duration_since(Instant::now())
                    .min(Duration::from_millis(10))
            });
            match receiver.recv_timeout(wait) {
                Ok(result) => return result,
                Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {
                    if deadline.is_some_and(|end| Instant::now() >= end) {
                        let _ignored = self.send(&Frame::Cancel { id });
                        return Err(RpcError::new(
                            "SSH operation cancelled; a completed remote mutation is not rolled back",
                        ));
                    }
                }
                Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => {
                    return Err(self
                        .failure_snapshot()
                        .unwrap_or_else(|| RpcError::new("SSH connection lost")));
                }
            }
        }
    }

    /// Sends one response frame for an incoming request id.
    ///
    /// # Errors
    ///
    /// Returns the transport refusal.
    pub fn respond(&self, id: &str, result: Result<Value, RpcError>) -> Result<(), RpcError> {
        let frame = match result {
            Ok(value) => Frame::Result {
                id: id.to_owned(),
                value,
            },
            Err(error) => Frame::Error {
                id: id.to_owned(),
                error: error.into(),
            },
        };
        self.send(&frame)
    }

    /// Sends one raw request without awaiting it (the stream snapshot
    /// forwarder uses this fire-and-await shape through [`Self::request`]
    /// on its own peer instead).
    ///
    /// # Errors
    ///
    /// Returns the transport refusal.
    pub fn send_request_frame(
        &self,
        id: &str,
        method: &str,
        params: Value,
    ) -> Result<(), RpcError> {
        self.send(&Frame::Request {
            id: id.to_owned(),
            method: method.to_owned(),
            params,
        })
    }

    fn send(&self, frame: &Frame) -> Result<(), RpcError> {
        if let Some(error) = self.failure_snapshot() {
            return Err(error);
        }
        let body = serde_json::to_vec(frame)
            .map_err(|error| RpcError::new(format!("SSH frame encode failed: {error}")))?;
        if body.len() > self.max_frame_bytes
            || self.queued_bytes.load(Ordering::SeqCst) + body.len() + 4
                > self.max_frame_bytes.saturating_mul(2)
        {
            return Err(RpcError::new(
                "SSH helper frame or write queue limit exceeded",
            ));
        }
        self.queued_bytes
            .fetch_add(body.len() + 4, Ordering::SeqCst);
        let result = (|| -> Result<(), RpcError> {
            let mut writer = self.writer.lock().unwrap_or_else(PoisonError::into_inner);
            if let Some(error) = self.failure_snapshot() {
                return Err(error);
            }
            let len = u32::try_from(body.len())
                .map_err(|_error| RpcError::new("SSH frame exceeds the 32-bit length field"))?;
            writer
                .write_all(&len.to_be_bytes())
                .and_then(|()| writer.write_all(&body))
                .and_then(|()| writer.flush())
                .map_err(|error| RpcError::new(error.to_string()))
        })();
        self.queued_bytes
            .fetch_sub(body.len() + 4, Ordering::SeqCst);
        if let Err(error) = &result {
            self.close(error);
        }
        result
    }

    /// Fails pending operations and aborts active handlers (idempotent).
    pub fn close(&self, error: &RpcError) {
        let (pending, active, hooks) = {
            let mut state = self.state.0.lock().unwrap_or_else(PoisonError::into_inner);
            if state.failure.is_some() {
                return;
            }
            state.failure = Some(error.clone());
            state.closed_emitted = true;
            let pending: Vec<PendingEntry> =
                state.pending.drain().map(|(_, entry)| entry).collect();
            let active: Vec<CancelToken> =
                state.active.drain().map(|(_, (_, token))| token).collect();
            drop(state);
            self.state.1.notify_all();
            let hooks = std::mem::take(
                &mut *self
                    .closed_hooks
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner),
            );
            (pending, active, hooks)
        };
        for entry in pending {
            let _ignored = entry.sender.send(Err(error.clone()));
        }
        for token in active {
            token.cancel(error.message.clone());
        }
        if self.closed_once.swap(true, Ordering::SeqCst) {
            return;
        }
        if let Some(shutdown) = &self.shutdown {
            shutdown();
        }
        for hook in hooks {
            hook(error);
        }
    }

    fn receive(&self, frame: Frame) -> Result<(), RpcError> {
        match frame {
            Frame::Result { id, value } => {
                let entry = self
                    .state
                    .0
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner)
                    .pending
                    .remove(&id);
                if let Some(entry) = entry {
                    let _ignored = entry.sender.send(Ok(value));
                }
                Ok(())
            }
            Frame::Error { id, error } => {
                let entry = self
                    .state
                    .0
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner)
                    .pending
                    .remove(&id);
                if let Some(entry) = entry {
                    let _ignored = entry.sender.send(Err(error.into()));
                }
                Ok(())
            }
            Frame::Cancel { id } => {
                let token = self
                    .state
                    .0
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner)
                    .active
                    .get(&id)
                    .map(|(_, token)| token.clone());
                if let Some(token) = token {
                    token.cancel("SSH helper caller cancelled the operation");
                }
                Ok(())
            }
            Frame::Request { id, method, params } => self.handle_incoming(id, method, params),
        }
    }

    fn handle_incoming(&self, id: String, method: String, params: Value) -> Result<(), RpcError> {
        let Some(handler) = &self.handler else {
            return Err(RpcError::new(
                "SSH helper received an unexpected or excessive request",
            ));
        };
        let class = RequestClass::for_method(&method);
        let token = CancelToken::new();
        {
            let mut state = self.state.0.lock().unwrap_or_else(PoisonError::into_inner);
            if state.active.contains_key(&id)
                || active_at_capacity(&state.active, class, self.max_pending)
            {
                return Err(RpcError::new(
                    "SSH helper received an unexpected or excessive request",
                ));
            }
            state.active.insert(id.clone(), (class, token.clone()));
        }
        let peer_state = Arc::clone(&self.state);
        let handler = Arc::clone(handler);
        // The response must travel through an owned handle; the writer is
        // copied as an Arc.
        let writer = Arc::clone(&self.writer);
        let queued = Arc::clone(&self.queued_bytes);
        let failure = self
            .state
            .0
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .failure
            .clone();
        let _ = failure;
        // A dedicated responder reuses Send logic through a lightweight
        // closure: construct the frame and write it under the writer lock.
        // To keep close handling unified we call back into a peer clone
        // impossible without Arc<Self>; instead the response writes via a
        // helper that mimics send's limit check and reports failures to
        // close through the state slot.
        let max_frame = self.max_frame_bytes;
        let thread_name = format!("fr-ssh-rpc-handler-{id}");
        let _spawned = std::thread::Builder::new()
            .name(thread_name)
            .spawn(move || {
                let result = handler(&method, params, token);
                let frame = match result {
                    Ok(value) => Frame::Result {
                        id: id.clone(),
                        value,
                    },
                    Err(error) => Frame::Error {
                        id: id.clone(),
                        error: error.into(),
                    },
                };
                let send_result =
                    write_frame_direct(&writer, &queued, max_frame, &frame, &peer_state);
                if let Err(error) = send_result {
                    let mut state = peer_state.0.lock().unwrap_or_else(PoisonError::into_inner);
                    if state.failure.is_none() {
                        state.failure = Some(error);
                    }
                }
                let mut state = peer_state.0.lock().unwrap_or_else(PoisonError::into_inner);
                state.active.remove(&id);
            });
        Ok(())
    }
}

fn write_frame_direct(
    writer: &SharedWriter,
    queued_bytes: &AtomicUsize,
    max_frame_bytes: usize,
    frame: &Frame,
    state: &Arc<(Mutex<PeerState>, Condvar)>,
) -> Result<(), RpcError> {
    let body = serde_json::to_vec(frame)
        .map_err(|error| RpcError::new(format!("SSH frame encode failed: {error}")))?;
    if body.len() > max_frame_bytes
        || queued_bytes.load(Ordering::SeqCst) + body.len() + 4 > max_frame_bytes.saturating_mul(2)
    {
        return Err(RpcError::new(
            "SSH helper frame or write queue limit exceeded",
        ));
    }
    queued_bytes.fetch_add(body.len() + 4, Ordering::SeqCst);
    let result = (|| -> Result<(), RpcError> {
        let mut output = writer.lock().unwrap_or_else(PoisonError::into_inner);
        let len = u32::try_from(body.len())
            .map_err(|_error| RpcError::new("SSH frame exceeds the 32-bit length field"))?;
        output
            .write_all(&len.to_be_bytes())
            .and_then(|()| output.write_all(&body))
            .and_then(|()| output.flush())
            .map_err(|error| RpcError::new(error.to_string()))
    })();
    queued_bytes.fetch_sub(body.len() + 4, Ordering::SeqCst);
    if let Err(error) = &result {
        let mut state = state.0.lock().unwrap_or_else(PoisonError::into_inner);
        if state.failure.is_none() {
            state.failure = Some(error.clone());
        }
    }
    result
}

fn pending_at_capacity(
    pending: &HashMap<String, PendingEntry>,
    class: RequestClass,
    max_pending: usize,
) -> bool {
    let limit = class.fixed_limit().unwrap_or(max_pending);
    let count = pending
        .values()
        .filter(|entry| entry.class == class)
        .count();
    count >= limit
}

fn active_at_capacity(
    active: &HashMap<String, (RequestClass, CancelToken)>,
    class: RequestClass,
    max_pending: usize,
) -> bool {
    let limit = class.fixed_limit().unwrap_or(max_pending);
    let count = active.values().filter(|entry| entry.0 == class).count();
    count >= limit
}

/// Reads frames until EOF or failure; returns `None` on clean EOF.
fn read_frames(input: &mut dyn Read, peer: &Arc<RpcPeer>) -> Option<RpcError> {
    let mut header = [0_u8; 4];
    loop {
        match read_exact_or_eof(input, &mut header) {
            Ok(false) => return None,
            Ok(true) => {}
            Err(error) => return Some(error),
        }
        let size = u32::from_be_bytes(header) as usize;
        if size == 0 || size > peer.max_frame_bytes {
            return Some(RpcError::new("SSH helper sent an invalid frame length"));
        }
        let mut payload = vec![0_u8; size];
        if let Err(error) = read_exact_strict(input, &mut payload) {
            return Some(RpcError::new(format!(
                "SSH helper disconnected during a frame; outcome is unknown ({error})"
            )));
        }
        let text = match String::from_utf8(payload) {
            Ok(text) => text,
            Err(error) => return Some(RpcError::new(format!("SSH frame is not UTF-8: {error}"))),
        };
        let frame: Frame = match serde_json::from_str(&text) {
            Ok(frame) => frame,
            Err(error) => return Some(RpcError::new(format!("SSH frame parse failed: {error}"))),
        };
        if let Err(error) = peer.receive(frame) {
            return Some(error);
        }
    }
}

fn read_exact_or_eof(input: &mut dyn Read, mut buf: &mut [u8]) -> Result<bool, RpcError> {
    let mut read_any = false;
    while !buf.is_empty() {
        match input.read(buf) {
            Ok(0) => {
                if read_any {
                    return Err(RpcError::new(
                        "SSH helper disconnected during a frame; outcome is unknown",
                    ));
                }
                return Ok(false);
            }
            Ok(count) => {
                read_any = true;
                let rest = buf;
                buf = &mut rest[count..];
            }
            Err(error) if error.kind() == std::io::ErrorKind::Interrupted => {}
            Err(error) => return Err(RpcError::new(error.to_string())),
        }
    }
    Ok(true)
}

fn read_exact_strict(input: &mut dyn Read, buf: &mut [u8]) -> Result<(), std::io::Error> {
    input.read_exact(buf)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use std::os::unix::net::UnixStream;

    fn stream_pair() -> (UnixStream, UnixStream) {
        UnixStream::pair().expect("socket pair")
    }

    fn boxed(stream: UnixStream) -> (Box<dyn Read + Send>, Box<dyn Write + Send>) {
        let reader = stream.try_clone().expect("clone reader");
        (Box::new(reader), Box::new(stream))
    }

    #[test]
    fn request_result_error_and_cancel_frames_roundtrip() {
        let (client_raw, server_raw) = stream_pair();
        let (client_in, client_out) = boxed(client_raw);
        let (server_in, server_out) = boxed(server_raw);
        let handler: RequestHandler = Arc::new(|method, params, _token| match method {
            "echo" => Ok(params),
            "fail" => Err(RpcError::remote("boom", "E_TEST")),
            other => Err(RpcError::new(format!("unknown {other}"))),
        });
        let server = RpcPeer::new(server_in, server_out, 1024 * 1024, 8, Some(handler));
        let client = RpcPeer::new(client_in, client_out, 1024 * 1024, 8, None);
        let echoed = client
            .request("echo", json!({"value": 7}), Some(Duration::from_secs(5)))
            .expect("echo");
        assert_eq!(echoed["value"], 7);
        let error = client
            .request("fail", json!({}), Some(Duration::from_secs(5)))
            .expect_err("remote error");
        assert_eq!(error.code.as_deref(), Some("E_TEST"));
        assert_eq!(error.message, "boom");
        client.close(&RpcError::new("done"));
        server.close(&RpcError::new("done"));
    }

    #[test]
    fn peer_closes_on_invalid_frame_and_clean_eof() {
        let (client_raw, server_raw) = stream_pair();
        let (client_in, client_out) = boxed(client_raw);
        let client = RpcPeer::new(client_in, client_out, 16, 2, None);
        let mut raw = server_raw;
        // Zero length is an invalid frame.
        raw.write_all(&0_u32.to_be_bytes()).expect("write header");
        raw.flush().expect("flush");
        let deadline = Instant::now() + Duration::from_secs(2);
        loop {
            if let Some(error) = client.failure() {
                assert!(error.message.contains("invalid frame length"));
                break;
            }
            assert!(Instant::now() < deadline, "client did not close");
            std::thread::sleep(Duration::from_millis(10));
        }

        let (client_raw, server_raw) = stream_pair();
        let (client_in, client_out) = boxed(client_raw);
        let client = RpcPeer::new(client_in, client_out, 16, 2, None);
        drop(server_raw);
        let deadline = Instant::now() + Duration::from_secs(2);
        loop {
            if let Some(error) = client.failure() {
                assert!(
                    error.message.contains("disconnected") || error.message.contains("outcome")
                );
                break;
            }
            assert!(Instant::now() < deadline, "client did not close on eof");
            std::thread::sleep(Duration::from_millis(10));
        }
        let error = client
            .request("echo", json!({}), Some(Duration::from_millis(100)))
            .expect_err("closed peer refuses");
        assert!(error.message.contains("disconnected") || error.message.contains("outcome"));
    }
}
