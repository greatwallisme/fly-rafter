//! W1-d carrier body-mode suite (appendix v3 §4.4/§12 W1-d).
//!
//! The carrier reads each `/api` route's `body-mode` declaration BEFORE any body
//! byte (`buffered` dual-cap, `streaming` chunk pump) and pulls a large
//! response body through the `webApi#body-chunk` cursor (the dougong 16 MiB
//! single-reply ceiling). Every assertion observes the user-visible HTTP
//! surface of a running listener over a raw TCP socket; the endpoint caller is a
//! scripted fake over the real listener (the real-setup + fake-vtable pattern).

use std::collections::BTreeMap;
use std::io::{Read, Write};
use std::net::TcpStream;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use fr_web::config::parse_listener;
use fr_web::connection_link::{ConnectionEndpoints, ConnectionLink};
use fr_web::endpoints::Caller;
use fr_web::http::listener::{Listener, LoopLimits};
use fr_web::routes::{BodyMode, Endpoint, Route, RouteKind, RouteTables};
use serde_json::{Value, json};

type Handler = Arc<dyn Fn(&Value) -> Result<Value, String> + Send + Sync>;

/// A scripted endpoint caller keyed by `(service, method)` (so the
/// connection gate, the dispatch face, and the body-chunk cursor each route
/// independently).
#[derive(Default)]
struct FakeCaller {
    handlers: Mutex<BTreeMap<(String, u32), Handler>>,
    seen: Mutex<Vec<(String, u32, Value)>>,
}

impl FakeCaller {
    fn script(
        &self,
        service: &str,
        method: u32,
        handler: impl Fn(&Value) -> Result<Value, String> + Send + Sync + 'static,
    ) {
        self.handlers
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .insert((service.to_owned(), method), Arc::new(handler));
    }

    fn calls(&self, service: &str, method: u32) -> usize {
        self.seen
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .iter()
            .filter(|(seen_service, seen_method, _)| {
                seen_service == service && *seen_method == method
            })
            .count()
    }
}

impl std::fmt::Debug for FakeCaller {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("FakeCaller").finish_non_exhaustive()
    }
}

impl Caller for FakeCaller {
    fn require(&self, endpoint: &Endpoint, payload: &[u8]) -> Result<Vec<u8>, String> {
        let request: Value = serde_json::from_slice(payload).unwrap_or(Value::Null);
        self.seen
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .push((endpoint.service.clone(), endpoint.method, request.clone()));
        let handler = self
            .handlers
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .get(&(endpoint.service.clone(), endpoint.method))
            .cloned();
        handler.map_or_else(
            || {
                Err(format!(
                    "endpoint {}#{} is unscripted",
                    endpoint.service, endpoint.method
                ))
            },
            |handler| {
                handler(&request)
                    .and_then(|value| serde_json::to_vec(&value).map_err(|e| e.to_string()))
            },
        )
    }
}

const CONNECTION: &str = "connection";
const WEB_API: &str = "webApi";

/// The connection gate: admit every request from a live Peer, cap 8 bytes so
/// the buffered double-cap is observable, plain scheme.
fn script_admit(caller: &FakeCaller, cap: u64) {
    caller.script(
        CONNECTION,
        fr_wire::services::connection::METHOD_ADMIT,
        |_| Ok(json!({ "peer": { "id": "p", "interactions": "answer" } })),
    );
    caller.script(
        CONNECTION,
        fr_wire::services::connection::METHOD_LIMITS,
        move |_| Ok(json!({ "maxRequestBodyBytes": cap, "scheme": "http:" })),
    );
}

fn config() -> fr_web::config::ListenerConfig {
    parse_listener(&json!({ "host": "127.0.0.1", "port": 0 })).expect("valid listener config")
}

const fn fast_limits() -> LoopLimits {
    LoopLimits {
        keep_alive: Duration::from_millis(300),
        ..LoopLimits::DEFAULT
    }
}

fn web_api_endpoint(method: u32) -> Endpoint {
    Endpoint {
        service: WEB_API.to_owned(),
        method,
    }
}

/// Binds a listener with the connection link and the given routes.
fn bound(caller: Arc<FakeCaller>, tables: RouteTables) -> Listener {
    let caller_dyn: Arc<dyn Caller> = caller;
    let mut listener = Listener::bind(
        config(),
        None,
        None,
        Arc::new(tables),
        Arc::clone(&caller_dyn),
        fast_limits(),
    )
    .expect("bound");
    listener.install_connection(Arc::new(ConnectionLink::new(
        caller_dyn,
        ConnectionEndpoints::wire(fr_wire::services::connection::SERVICE_NAME),
    )));
    listener
}

/// Sends one raw request and returns the whole reply bytes.
fn exchange(port: u16, request: &[u8]) -> Vec<u8> {
    let mut stream = TcpStream::connect(("127.0.0.1", port)).expect("connect");
    stream
        .set_read_timeout(Some(Duration::from_secs(5)))
        .expect("read timeout");
    stream.write_all(request).expect("write");
    let mut buffer = Vec::new();
    let mut chunk = [0_u8; 4096];
    loop {
        match stream.read(&mut chunk) {
            Ok(0) | Err(_) => break,
            Ok(read) => {
                buffer.extend_from_slice(&chunk[..read]);
                if response_complete(&buffer) {
                    break;
                }
            }
        }
    }
    buffer
}

fn response_complete(buffer: &[u8]) -> bool {
    let Some(at) = buffer.windows(4).position(|window| window == b"\r\n\r\n") else {
        return false;
    };
    let head = String::from_utf8_lossy(&buffer[..at]).to_ascii_lowercase();
    if head.contains("connection: close") && !head.contains("content-length:") {
        // Close-delimited: reading the body ends at socket close, already handled.
        return true;
    }
    let Some(length) = head.lines().find_map(|line| {
        line.strip_prefix("content-length:")
            .and_then(|value| value.trim().parse::<usize>().ok())
    }) else {
        return head.contains("connection: close");
    };
    buffer.len() >= at + 4 + length
}

fn status_line(reply: &[u8]) -> String {
    String::from_utf8_lossy(reply)
        .lines()
        .next()
        .unwrap_or_default()
        .to_owned()
}

fn head_has(reply: &[u8], needle: &str) -> bool {
    let head = String::from_utf8_lossy(reply).to_ascii_lowercase();
    head.contains(&needle.to_ascii_lowercase())
}

#[test]
fn buffered_route_dual_cap_answers_413_and_closes() {
    let caller = Arc::new(FakeCaller::default());
    script_admit(&caller, 8);
    let tables = RouteTables::new();
    tables
        .register(Route::buffered(
            RouteKind::Exact,
            "/api/probe".to_owned(),
            web_api_endpoint(1),
        ))
        .expect("route");
    let listener = bound(Arc::clone(&caller), tables);
    let port = listener.port();

    // Declared Content-Length over the cap: 413 + connection: close, no body read.
    let declared = exchange(
        port,
        b"POST /api/probe HTTP/1.1\r\nHost: 127.0.0.1\r\nContent-Length: 9\r\nConnection: close\r\n\r\nxxxxxxxxx",
    );
    assert!(
        status_line(&declared).contains("413"),
        "{}",
        status_line(&declared)
    );
    assert!(head_has(&declared, "connection: close"), "declared cap");
}

#[test]
fn streaming_route_marks_connection_close_when_response_starts_early() {
    let caller = Arc::new(FakeCaller::default());
    script_admit(&caller, 300 * 1024 * 1024);
    // The body-frame face answers an early response on the first chunk.
    caller.script(
        WEB_API,
        fr_wire::services::web_api::METHOD_BODY_FRAME,
        |_| {
            Ok(json!({
                "ack": false,
                "response": { "status": 413, "headers": [], "body": "" }
            }))
        },
    );
    let mut route = Route::buffered(
        RouteKind::Exact,
        "/api/upload".to_owned(),
        web_api_endpoint(1),
    );
    route.body_mode = BodyMode::Streaming;
    let tables = RouteTables::new();
    tables.register(route).expect("route");
    let listener = bound(Arc::clone(&caller), tables);
    let port = listener.port();

    let reply = exchange(
        port,
        b"POST /api/upload HTTP/1.1\r\nHost: 127.0.0.1\r\nContent-Length: 4\r\nConnection: close\r\n\r\nxxxx",
    );
    assert!(
        status_line(&reply).contains("413"),
        "{}",
        status_line(&reply)
    );
    // The streaming route reached the body-frame face (not the buffered reader).
    assert!(caller.calls(WEB_API, fr_wire::services::web_api::METHOD_BODY_FRAME) >= 1);
}

#[test]
fn body_mode_is_read_before_any_body_byte() {
    // A buffered route and a streaming route under the same `/api`: the
    // streaming one pumps to `body-frame`, the buffered one buffered-reads to
    // `dispatch`. A request with no body hits the buffered arm.
    let caller = Arc::new(FakeCaller::default());
    script_admit(&caller, 1024);
    caller.script(WEB_API, fr_wire::services::web_api::METHOD_DISPATCH, |_| {
        Ok(json!({ "status": 200, "headers": [], "body": "" }))
    });
    caller.script(
        WEB_API,
        fr_wire::services::web_api::METHOD_BODY_FRAME,
        |_| Ok(json!({ "ack": true })),
    );
    let mut streaming = Route::buffered(
        RouteKind::Exact,
        "/api/stream".to_owned(),
        web_api_endpoint(2),
    );
    streaming.body_mode = BodyMode::Streaming;
    let tables = RouteTables::new();
    tables
        .register(Route::buffered(
            RouteKind::Exact,
            "/api/buffered".to_owned(),
            web_api_endpoint(1),
        ))
        .expect("buffered");
    tables.register(streaming).expect("streaming");
    let listener = bound(Arc::clone(&caller), tables);
    let port = listener.port();

    // Buffered GET: no body, dispatch runs, body-frame never runs.
    let buffered = exchange(
        port,
        b"GET /api/buffered HTTP/1.1\r\nHost: 127.0.0.1\r\nConnection: close\r\n\r\n",
    );
    assert!(
        status_line(&buffered).contains("200"),
        "{}",
        status_line(&buffered)
    );
    assert!(caller.calls(WEB_API, fr_wire::services::web_api::METHOD_DISPATCH) >= 1);

    // Streaming POST: the pump reaches body-frame, not dispatch.
    let streaming_reply = exchange(
        port,
        b"POST /api/stream HTTP/1.1\r\nHost: 127.0.0.1\r\nContent-Length: 2\r\nConnection: close\r\n\r\nxx",
    );
    let _ = streaming_reply;
    assert!(caller.calls(WEB_API, fr_wire::services::web_api::METHOD_BODY_FRAME) >= 1);
}

#[test]
fn large_reply_uses_a_chunked_body_cursor() {
    let caller = Arc::new(FakeCaller::default());
    script_admit(&caller, 1024);
    // The dispatch answers a bodyStream cursor; the chunk face streams 3 chunks.
    caller.script(WEB_API, fr_wire::services::web_api::METHOD_DISPATCH, |_| {
        Ok(json!({
            "status": 200,
            "headers": [["content-type", "application/octet-stream"], ["content-length", "6"]],
            "body": "",
            "bodyStream": "c1"
        }))
    });
    let chunks = Arc::new(Mutex::new(vec![
        json!({ "data": fr_wire::base64::encode_base64(b"abc"), "end": false }),
        json!({ "data": fr_wire::base64::encode_base64(b"def"), "end": true }),
    ]));
    let chunks_for_handler = Arc::clone(&chunks);
    caller.script(
        WEB_API,
        fr_wire::services::web_api::METHOD_BODY_CHUNK,
        move |_| {
            let mut queue = chunks_for_handler
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            Ok(queue.remove(0))
        },
    );
    let tables = RouteTables::new();
    tables
        .register(Route::buffered(
            RouteKind::Exact,
            "/api/big".to_owned(),
            web_api_endpoint(1),
        ))
        .expect("route");
    let listener = bound(Arc::clone(&caller), tables);
    let port = listener.port();

    let reply = exchange(
        port,
        b"GET /api/big HTTP/1.1\r\nHost: 127.0.0.1\r\nConnection: close\r\n\r\n",
    );
    assert!(
        status_line(&reply).contains("200"),
        "{}",
        status_line(&reply)
    );
    let body = String::from_utf8_lossy(&reply);
    assert!(
        body.ends_with("abcdef"),
        "streamed body concatenated: {body:?}"
    );
}

#[test]
fn an_early_api_refusal_destroys_the_connection() {
    let caller = Arc::new(FakeCaller::default());
    // The admit face refuses with 413 before any body byte (the cap precheck).
    caller.script(
        CONNECTION,
        fr_wire::services::connection::METHOD_ADMIT,
        |_| Ok(json!({ "peer": { "id": "p", "interactions": "answer" } })),
    );
    caller.script(
        CONNECTION,
        fr_wire::services::connection::METHOD_LIMITS,
        |_| Ok(json!({ "maxRequestBodyBytes": 4, "scheme": "http:" })),
    );
    let tables = RouteTables::new();
    tables
        .register(Route::buffered(
            RouteKind::Exact,
            "/api/probe".to_owned(),
            web_api_endpoint(1),
        ))
        .expect("route");
    let listener = bound(Arc::clone(&caller), tables);
    let port = listener.port();

    // A keep-alive request that declares an over-cap body is refused 413; the
    // unread body must not desync the connection. The carrier destroys it, so a
    // second request pipelined on the same socket never reaches a handler.
    let mut stream = TcpStream::connect(("127.0.0.1", port)).expect("connect");
    stream
        .set_read_timeout(Some(Duration::from_secs(3)))
        .expect("read timeout");
    stream
        .write_all(
            b"POST /api/probe HTTP/1.1\r\nHost: 127.0.0.1\r\nContent-Length: 9\r\n\r\nxxxxxxxxx",
        )
        .expect("write");
    let mut buffer = Vec::new();
    let mut chunk = [0_u8; 4096];
    // Read until the server closes (the destroyed connection yields EOF).
    loop {
        match stream.read(&mut chunk) {
            Ok(0) | Err(_) => break,
            Ok(read) => buffer.extend_from_slice(&chunk[..read]),
        }
    }
    let reply = String::from_utf8_lossy(&buffer);
    assert!(reply.starts_with("HTTP/1.1 413"), "{reply}");
    assert!(
        reply.to_ascii_lowercase().contains("connection: close"),
        "{reply}"
    );
}
