//! Outbound JSON-RPC request correlation (the dsh `JsonRpcLineTransport`
//! pending-request table).
//!
//! The server issues a small set of server-to-client requests
//! (`approval/request`, `user-question/ask`). Each request carries a
//! `req_<32 hex>` string id; the engine reader resolves the matching
//! response frame by id and removes the waiter. A cancelled or closed
//! transport settles every waiter immediately; a late response for an
//! already-removed id is silently ignored.

use std::collections::HashMap;
use std::fmt;
use std::sync::Mutex;
use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender, TryRecvError, channel};
use std::time::Duration;

use serde_json::Value;
use uuid::Uuid;

use crate::sync;

/// Why the server cancelled one pending outbound request.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CancelCause {
    /// The server is shutting down (`shutdown` request, EOF, teardown).
    Shutdown,
    /// The owning session was disposed.
    SessionDisposed,
    /// The asking tool's abort signal fired (the per-tool cancellation).
    ToolAborted,
}

/// The failure that settles a pending outbound request.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum OutboundFailure {
    /// The peer answered with a JSON-RPC error object.
    Rpc {
        /// The wire error code when it was a number.
        code: Option<i64>,
        /// The wire error message (or the fallback).
        message: String,
        /// The optional structured error payload, verbatim.
        data: Option<Value>,
    },
    /// The connection closed or a frame write failed.
    Transport(String),
    /// The server cancelled the request.
    Cancelled(CancelCause),
}

impl fmt::Display for OutboundFailure {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Rpc { code, message, .. } => match code {
                Some(code) => write!(f, "JSON-RPC error {code}: {message}"),
                None => write!(f, "JSON-RPC error: {message}"),
            },
            Self::Transport(message) => write!(f, "JSON-RPC transport failure: {message}"),
            Self::Cancelled(cause) => match cause {
                CancelCause::Shutdown => f.write_str("JSON-RPC request cancelled: shutdown"),
                CancelCause::SessionDisposed => {
                    f.write_str("JSON-RPC request cancelled: session disposed")
                }
                CancelCause::ToolAborted => f.write_str("JSON-RPC request cancelled: tool aborted"),
            },
        }
    }
}

/// One pending outbound request: its wire id and the receiver the
/// engine resolves when the matching response frame arrives.
#[derive(Debug)]
pub struct OutboundRequest {
    id: String,
    receiver: Receiver<Result<Value, OutboundFailure>>,
}

impl OutboundRequest {
    /// The request's wire id.
    #[must_use]
    pub fn id(&self) -> &str {
        &self.id
    }

    /// Blocks until the response, cancellation, or transport failure
    /// settles this request.
    ///
    /// # Errors
    ///
    /// Returns the RPC error, transport failure, or cancellation cause
    /// that settled the request.
    pub fn wait(self) -> Result<Value, OutboundFailure> {
        self.receiver.recv().unwrap_or_else(|_| {
            Err(OutboundFailure::Transport(
                "JSON-RPC transport closed".to_owned(),
            ))
        })
    }

    /// Non-blocking outcome observation for the answerer poll loop.
    #[must_use]
    pub fn try_wait(&self) -> Option<Result<Value, OutboundFailure>> {
        match self.receiver.try_recv() {
            Ok(outcome) => Some(outcome),
            Err(TryRecvError::Empty) => None,
            Err(TryRecvError::Disconnected) => Some(Err(OutboundFailure::Transport(
                "JSON-RPC transport closed".to_owned(),
            ))),
        }
    }

    /// Blocks like [`Self::wait`] while polling `alive`; a dead
    /// activation (teardown began while this call held the instance
    /// lock) settles the wait as a shutdown cancellation instead of
    /// hanging teardown forever.
    ///
    /// # Errors
    ///
    /// Returns the RPC error, transport failure, or cancellation cause
    /// that settled the request.
    pub fn wait_alive(self, alive: &dyn Fn() -> bool) -> Result<Value, OutboundFailure> {
        let poll = Duration::from_millis(200);
        loop {
            match self.receiver.recv_timeout(poll) {
                Ok(outcome) => return outcome,
                Err(RecvTimeoutError::Timeout) => {
                    if !alive() {
                        return Err(OutboundFailure::Cancelled(CancelCause::Shutdown));
                    }
                }
                Err(RecvTimeoutError::Disconnected) => {
                    return Err(OutboundFailure::Transport(
                        "JSON-RPC transport closed".to_owned(),
                    ));
                }
            }
        }
    }
}

/// The pending-request table shared by the reader, the handler threads,
/// and the answerer waiters.
#[derive(Debug, Default)]
pub struct PendingOutbox {
    pending: Mutex<HashMap<String, Sender<Result<Value, OutboundFailure>>>>,
}

impl PendingOutbox {
    /// Generates one dsh-shaped request id (`req_` plus a compact UUID).
    #[must_use]
    pub fn fresh_id() -> String {
        format!("req_{}", Uuid::new_v4().simple())
    }

    /// Registers one pending request and returns its waiting handle.
    pub fn register(&self, id: &str) -> OutboundRequest {
        let (sender, receiver) = channel();
        sync::lock(&self.pending).insert(id.to_owned(), sender);
        OutboundRequest {
            id: id.to_owned(),
            receiver,
        }
    }

    /// Resolves one response frame for `id`; an unknown or already
    /// settled id is ignored (the dsh late-response rule).
    pub fn resolve(&self, id: &str, frame: &Value) {
        let waiter = sync::lock(&self.pending).remove(id);
        let Some(waiter) = waiter else {
            return;
        };
        let outcome = if frame.get("error").is_some_and(Value::is_object) {
            let error = frame.get("error").unwrap_or(&Value::Null);
            Err(OutboundFailure::Rpc {
                code: error.get("code").and_then(Value::as_i64),
                message: error
                    .get("message")
                    .and_then(Value::as_str)
                    .unwrap_or("JSON-RPC error")
                    .to_owned(),
                data: error.get("data").cloned(),
            })
        } else {
            Ok(frame.get("result").cloned().unwrap_or(Value::Null))
        };
        let _ = waiter.send(outcome);
    }

    /// Cancels one pending request by id; returns whether it was still
    /// pending.
    pub fn cancel(&self, id: &str, failure: &OutboundFailure) -> bool {
        let waiter = sync::lock(&self.pending).remove(id);
        waiter.is_some_and(|waiter| {
            let _ = waiter.send(Err(failure.clone()));
            true
        })
    }

    /// Cancels every pending request.
    pub fn cancel_all(&self, failure: &OutboundFailure) {
        let waiters: Vec<_> = sync::lock(&self.pending).drain().collect();
        for (_, waiter) in waiters {
            let _ = waiter.send(Err(failure.clone()));
        }
    }
}
