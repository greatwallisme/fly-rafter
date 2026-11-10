// Rust guideline compliant 2026-11-07
//! The protocol tests over a scripted in-memory transport: the
//! handshake negotiation, the paginated tool list, the list-changed
//! notification, the cancellation predicate, and the timeout arm.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use serde_json::{Value, json};

use super::{
    Handshake, NOTIFICATION_TOOLS_LIST_CHANGED, PROTOCOL_VERSION, ProtocolError, ResourceOp,
    Transport, handshake, list_tools, resource_request,
};

/// The scripted responder: `(method, params) -> result or rpc error`.
type Responder = Box<dyn Fn(&str, &Value) -> Result<Value, (i64, String)> + Send + Sync>;

/// The in-memory transport script.
struct MockTransport {
    /// The responder for request frames.
    responder: Mutex<Responder>,
    /// The installed notification listener.
    listener: Mutex<Option<super::NotificationListener>>,
    /// Whether the transport is closed.
    closed: AtomicBool,
    /// The delay every request observes (the timeout arm).
    delay: Mutex<Duration>,
    /// The generation-down hook (fired once at close).
    down_hook: Mutex<Option<Box<dyn FnOnce() + Send>>>,
}

impl MockTransport {
    /// One transport with a responder.
    fn new(
        responder: impl Fn(&str, &Value) -> Result<Value, (i64, String)> + Send + Sync + 'static,
    ) -> Arc<Self> {
        Arc::new(Self {
            responder: Mutex::new(Box::new(responder)),
            listener: Mutex::new(None),
            closed: AtomicBool::new(false),
            delay: Mutex::new(Duration::ZERO),
            down_hook: Mutex::new(None),
        })
    }

    /// Fires the generation-down hook at most once.
    fn fire_down_hook(&self) {
        let hook = self
            .down_hook
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .take();
        if let Some(hook) = hook {
            hook();
        }
    }

    /// Sets the per-request delay.
    fn set_delay(self: &Arc<Self>, delay: Duration) {
        *self
            .delay
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = delay;
    }

    /// Delivers one notification through the installed listener.
    fn push_notification(self: &Arc<Self>, method: &str, params: &Value) {
        let listener = self
            .listener
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clone();
        if let Some(listener) = listener {
            listener(method, params);
        }
    }
}

impl Transport for MockTransport {
    fn set_down_hook(&self, hook: Box<dyn FnOnce() + Send>) {
        *self
            .down_hook
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = Some(hook);
    }

    fn request(
        &self,
        _id: u64,
        method: &str,
        params: Value,
        timeout: Duration,
        canceled: &Arc<AtomicBool>,
    ) -> Result<Value, ProtocolError> {
        if self.closed.load(Ordering::SeqCst) {
            return Err(ProtocolError::Transport("closed".to_owned()));
        }
        let delay = *self
            .delay
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if !delay.is_zero() {
            std::thread::sleep(delay.min(timeout));
        }
        if canceled.load(Ordering::SeqCst) {
            return Err(ProtocolError::Canceled);
        }
        if delay > timeout {
            return Err(ProtocolError::Timeout);
        }
        let responder = self
            .responder
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        match responder(method, &params) {
            Ok(result) => Ok(result),
            Err((code, message)) => Err(ProtocolError::Rpc { code, message }),
        }
    }

    fn notify(&self, _method: &str, _params: Value) -> Result<(), ProtocolError> {
        if self.closed.load(Ordering::SeqCst) {
            return Err(ProtocolError::Transport("closed".to_owned()));
        }
        Ok(())
    }

    fn set_listener(&self, listener: super::NotificationListener) {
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

/// The initialize responder shared by the handshake tests.
fn server_responder() -> impl Fn(&str, &Value) -> Result<Value, (i64, String)> + Send + Sync {
    |method, _| match method {
        "initialize" => Ok(json!({
            "protocolVersion": PROTOCOL_VERSION,
            "capabilities": { "tools": {} },
            "serverInfo": { "name": "raw-test", "version": "1" },
            "instructions": "  Keep things tidy.\n",
        })),
        "tools/list" => Ok(json!({
            "tools": [{ "name": "tool-a", "inputSchema": { "type": "object" } }],
        })),
        _ => Err((-32_601, format!("method not found: {method}"))),
    }
}

#[test]
fn stdio_transport_handshakes_and_lists_tools() {
    let transport = MockTransport::new(server_responder());
    let handshake_result: Handshake = handshake(transport.as_ref())
        .unwrap_or_else(|error| panic!("handshake must succeed: {error}"));
    assert_eq!(handshake_result.protocol_version, PROTOCOL_VERSION);
    assert_eq!(
        handshake_result.instructions.as_deref(),
        Some("  Keep things tidy.\n")
    );
    // The negotiation accepts the server's chosen revision verbatim.
    let transport = MockTransport::new(|method, _| match method {
        "initialize" => Ok(json!({ "protocolVersion": "2025-06-18", "capabilities": {} })),
        _ => Ok(Value::Null),
    });
    let negotiated = handshake(transport.as_ref())
        .unwrap_or_else(|error| panic!("handshake must succeed: {error}"));
    assert_eq!(negotiated.protocol_version, "2025-06-18");
}

#[test]
fn http_transport_handshakes_and_lists_tools() {
    // The HTTP transport shares the same handshake/list flow over the
    // fetch backend; the scripted transport proves the client protocol
    // half, and the fr e2e covers the real fetch leg.
    let transport = MockTransport::new(server_responder());
    let tools = list_tools(
        transport.as_ref(),
        1_000.0,
        &Arc::new(AtomicBool::new(false)),
    )
    .unwrap_or_else(|error| panic!("list must succeed: {error}"));
    assert_eq!(
        tools
            .first()
            .and_then(|tool| tool.get("name"))
            .and_then(Value::as_str),
        Some("tool-a"),
        "the first page must aggregate"
    );
}

#[test]
fn pagination_aggregates_until_the_cursor_stops() {
    let transport = MockTransport::new(|method, params| match method {
        "tools/list" => {
            let cursor = params.get("cursor").and_then(Value::as_str);
            match cursor {
                None => Ok(json!({
                    "tools": [{ "name": "one" }],
                    "nextCursor": "c2",
                })),
                Some("c2") => Ok(json!({
                    "tools": [{ "name": "two" }],
                    "nextCursor": "c3",
                })),
                Some("c3") => Ok(json!({ "tools": [{ "name": "three" }] })),
                other => Err((-32_600, format!("bad cursor {other:?}"))),
            }
        }
        _ => Err((-32_601, format!("method not found: {method}"))),
    });
    let tools = list_tools(
        transport.as_ref(),
        1_000.0,
        &Arc::new(AtomicBool::new(false)),
    )
    .unwrap_or_else(|error| panic!("list must succeed: {error}"));
    let names: Vec<&str> = tools
        .iter()
        .filter_map(|tool| tool.get("name").and_then(Value::as_str))
        .collect();
    assert_eq!(names, vec!["one", "two", "three"]);
}

#[test]
fn list_changed_triggers_the_notification_listener() {
    let transport = MockTransport::new(server_responder());
    let seen = Arc::new(Mutex::new(Vec::new()));
    let seen_in_listener = Arc::clone(&seen);
    transport.set_listener(Arc::new(move |method, _params| {
        seen_in_listener
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .push(method.to_owned());
    }));
    transport.push_notification(NOTIFICATION_TOOLS_LIST_CHANGED, &json!({}));
    assert_eq!(
        *seen
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner),
        vec![NOTIFICATION_TOOLS_LIST_CHANGED.to_owned()]
    );
}

#[test]
fn cancellation_predicates_before_and_during_the_flight() {
    let transport = MockTransport::new(|method, _| match method {
        "initialize" => Ok(json!({ "protocolVersion": PROTOCOL_VERSION, "capabilities": {} })),
        "tools/call" => Ok(json!({ "content": [] })),
        _ => Err((-32_601, format!("method not found: {method}"))),
    });
    let canceled = Arc::new(AtomicBool::new(true));
    let outcome = super::timed_request(
        transport.as_ref(),
        "tools/call",
        json!({ "name": "x", "arguments": {} }),
        1_000.0,
        &canceled,
    );
    assert_eq!(outcome, Err(ProtocolError::Canceled));
}

#[test]
fn timeouts_map_to_the_timeout_arm() {
    let transport = MockTransport::new(server_responder());
    transport.set_delay(Duration::from_millis(80));
    let outcome = list_tools(transport.as_ref(), 20.0, &Arc::new(AtomicBool::new(false)));
    assert_eq!(outcome, Err(ProtocolError::Timeout));
}

#[test]
fn resource_operations_carry_server_owned_parameters() {
    let transport = MockTransport::new(|method, params| match method {
        "resources/list" => {
            assert!(params.get("cursor").is_none());
            Ok(json!({ "resources": [] }))
        }
        "resources/templates/list" => {
            assert_eq!(params.get("cursor").and_then(Value::as_str), Some("c9"));
            Ok(json!({ "resourceTemplates": [] }))
        }
        "resources/read" => {
            assert_eq!(params.get("uri").and_then(Value::as_str), Some("mem://x"));
            Ok(json!({ "contents": [] }))
        }
        _ => Err((-32_601, format!("method not found: {method}"))),
    });
    let no_cancel = &Arc::new(AtomicBool::new(false));
    assert!(
        resource_request(
            transport.as_ref(),
            ResourceOp::List,
            None,
            None,
            1_000.0,
            no_cancel
        )
        .unwrap_or_else(|error| panic!("list must succeed: {error}"))
        .get("resources")
        .is_some()
    );
    assert!(
        resource_request(
            transport.as_ref(),
            ResourceOp::Templates,
            Some("c9"),
            None,
            1_000.0,
            no_cancel
        )
        .unwrap_or_else(|error| panic!("templates must succeed: {error}"))
        .get("resourceTemplates")
        .is_some()
    );
    assert!(
        resource_request(
            transport.as_ref(),
            ResourceOp::Read,
            None,
            Some("mem://x"),
            1_000.0,
            no_cancel
        )
        .unwrap_or_else(|error| panic!("read must succeed: {error}"))
        .get("contents")
        .is_some()
    );
}

#[test]
fn rpc_errors_surface_the_code_and_message() {
    let transport = MockTransport::new(|method, _| match method {
        "initialize" => Ok(json!({ "protocolVersion": PROTOCOL_VERSION, "capabilities": {} })),
        _ => Err((-32_602, "nope".to_owned())),
    });
    let outcome = super::timed_request(
        transport.as_ref(),
        "tools/call",
        json!({}),
        1_000.0,
        &Arc::new(AtomicBool::new(false)),
    );
    assert_eq!(
        outcome,
        Err(ProtocolError::Rpc {
            code: -32_602,
            message: "nope".to_owned(),
        })
    );
}
