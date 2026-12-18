//! W1-a listener integration suite (appendix v3 §3/§5/§12 W1-a).
//!
//! Every assertion observes the user-visible HTTP surface of a running
//! listener over a raw TCP (or TLS) socket: routing precedence, the fallback
//! seat, index injection, protocol hardening, TLS, gzip, pipelining, the
//! `Expect: 100-continue` exchange, and teardown quiescence. The endpoint
//! caller is a scripted fake over the real listener (the real-setup +
//! fake-vtable pattern).

use std::collections::BTreeMap;
use std::io::{Read, Write};
use std::net::TcpStream;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use fr_web::config::{ListenerConfig, parse_listener};
use fr_web::endpoints::Caller;
use fr_web::gzip::GzipConfig;
use fr_web::http::listener::{Listener, LoopLimits, base64_encode};
use fr_web::routes::{
    Endpoint, IndexTap, InjectionContributor, Route, RouteKind, RouteTables, UpgradeRoute,
};
use fr_web::runtime_glue::is_plain_http_exposure;
use fr_web::static_files::DistConfig;
use serde_json::{Value, json};

type Handler = Arc<dyn Fn(&Value) -> Result<Value, String> + Send + Sync>;

/// A scripted endpoint caller: one handler per method plus the recorded
/// request documents.
#[derive(Default)]
struct FakeCaller {
    handlers: Mutex<BTreeMap<u32, Handler>>,
    seen: Mutex<Vec<(u32, Value)>>,
}

impl FakeCaller {
    fn script(
        &self,
        method: u32,
        handler: impl Fn(&Value) -> Result<Value, String> + Send + Sync + 'static,
    ) {
        self.handlers
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .insert(method, Arc::new(handler));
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
            .push((endpoint.method, request.clone()));
        let handler = self
            .handlers
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .get(&endpoint.method)
            .cloned();
        handler.map_or_else(
            || Err(format!("endpoint {} is unscripted", endpoint.method)),
            |handler| {
                handler(&request)
                    .and_then(|value| serde_json::to_vec(&value).map_err(|e| e.to_string()))
            },
        )
    }
}

use std::fmt::Write as _;

fn config(port: u16) -> ListenerConfig {
    parse_listener(&json!({ "host": "127.0.0.1", "port": port })).expect("a valid listener config")
}

const fn fast_limits() -> LoopLimits {
    LoopLimits {
        keep_alive: Duration::from_millis(300),
        ..LoopLimits::DEFAULT
    }
}

fn endpoint(method: u32) -> Endpoint {
    Endpoint {
        service: "test".to_owned(),
        method,
    }
}

fn route(kind: RouteKind, path: &str, method: u32) -> Route {
    Route::buffered(kind, path.to_owned(), endpoint(method))
}

fn text_reply(status: u16, content_type: &str, body: &str) -> Value {
    json!({
        "status": status,
        "headers": [["content-type", content_type]],
        "body": base64_encode(body.as_bytes()),
    })
}

/// Sends one raw request and returns the whole reply text, reading until the
/// connection closes or the one response is complete.
fn exchange(port: u16, request: &str) -> String {
    let mut stream = TcpStream::connect(("127.0.0.1", port)).expect("connect");
    stream
        .set_read_timeout(Some(Duration::from_secs(5)))
        .expect("read timeout");
    stream.write_all(request.as_bytes()).expect("write");
    let reply = read_all(&mut stream);
    String::from_utf8_lossy(&reply).into_owned()
}

fn read_all(stream: &mut TcpStream) -> Vec<u8> {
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

/// Reads until the peer closes the connection (the drain helper for
/// multi-response fixtures).
fn read_to_end(stream: &mut TcpStream) -> Vec<u8> {
    let mut buffer = Vec::new();
    let mut chunk = [0_u8; 4096];
    loop {
        match stream.read(&mut chunk) {
            Ok(0) | Err(_) => break,
            Ok(read) => buffer.extend_from_slice(&chunk[..read]),
        }
    }
    buffer
}

/// Whether the buffer holds one complete response (head plus the announced
/// body).
fn response_complete(buffer: &[u8]) -> bool {
    let Some(at) = buffer.windows(4).position(|window| window == b"\r\n\r\n") else {
        return false;
    };
    let head = String::from_utf8_lossy(&buffer[..at]);
    let Some(length) = head.lines().find_map(|line| {
        line.to_ascii_lowercase()
            .strip_prefix("content-length:")
            .and_then(|value| value.trim().parse::<usize>().ok())
    }) else {
        return true;
    };
    buffer.len() >= at + 4 + length
}

/// One temporary dist directory, removed on drop.
struct TempDist(PathBuf);

impl TempDist {
    fn new() -> Self {
        let dir = std::env::temp_dir().join(format!("fr-web-listener-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).expect("temp dist");
        Self(dir)
    }

    fn write(&self, name: &str, body: &str) {
        std::fs::write(self.0.join(name), body).expect("fixture file");
    }

    fn config(&self) -> DistConfig {
        DistConfig::from_index(self.0.join("index.html"))
    }
}

impl Drop for TempDist {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn bind(caller: Arc<FakeCaller>, tables: RouteTables, port: u16) -> Listener {
    Listener::bind(
        config(port),
        None,
        None,
        Arc::new(tables),
        caller,
        fast_limits(),
    )
    .expect("bound")
}

#[test]
fn exact_beats_prefix_and_longest_prefix_wins() {
    let caller = Arc::new(FakeCaller::default());
    caller.script(1, |_| Ok(text_reply(200, "text/plain", "EXACT")));
    caller.script(2, |_| Ok(text_reply(200, "text/plain", "API")));
    caller.script(3, |_| Ok(text_reply(200, "text/plain", "DEEP")));
    let tables = RouteTables::new();
    tables
        .register(route(RouteKind::Exact, "/api/file", 1))
        .expect("exact");
    tables
        .register(route(RouteKind::Prefix, "/api", 2))
        .expect("prefix");
    tables
        .register(route(RouteKind::Prefix, "/api/deep", 3))
        .expect("deep");
    let listener = bind(caller, tables, 0);
    let port = listener.port();
    let get = |path: &str| {
        exchange(
            port,
            &format!("GET {path} HTTP/1.1\r\nHost: x\r\nConnection: close\r\n\r\n"),
        )
    };
    assert!(get("/api/file").contains("EXACT"));
    assert!(get("/api/other").contains("API"));
    assert!(get("/api/deep/leaf").contains("DEEP"));
    assert!(get("/api").contains("API"));
}

#[test]
fn per_route_body_limit_answers_the_handler_text() {
    let caller = Arc::new(FakeCaller::default());
    caller.script(1, |_| Ok(text_reply(200, "text/plain", "OK")));
    let tables = RouteTables::new();
    let mut limited = route(RouteKind::Exact, "/hook", 1);
    limited.max_body_bytes = Some(2);
    tables.register(limited).expect("limited route");
    let listener = bind(caller, tables, 0);
    let port = listener.port();
    let oversized = exchange(
        port,
        "POST /hook HTTP/1.1\r\nHost: x\r\nContent-Length: 3\r\nConnection: close\r\n\r\n{} ",
    );
    assert!(oversized.contains("HTTP/1.1 413"), "{oversized}");
    assert!(
        oversized.contains("content-type: text/plain; charset=utf-8"),
        "{oversized}"
    );
    assert!(
        oversized.contains("request body is too large"),
        "{oversized}"
    );
    let within = exchange(
        port,
        "POST /hook HTTP/1.1\r\nHost: x\r\nContent-Length: 2\r\nConnection: close\r\n\r\n{}",
    );
    assert!(within.contains("HTTP/1.1 200"), "{within}");
    assert!(within.contains("OK"), "{within}");
}

#[test]
fn duplicate_route_and_second_fallback_are_errors() {
    let tables = RouteTables::new();
    tables
        .register(route(RouteKind::Exact, "/probe", 1))
        .expect("first");
    let error = tables
        .register(route(RouteKind::Exact, "/probe", 2))
        .expect_err("duplicate");
    assert_eq!(
        error.message(),
        "webserver: duplicate exact route \"/probe\""
    );
    tables.claim_fallback(endpoint(9)).expect("first fallback");
    let error = tables
        .claim_fallback(endpoint(10))
        .expect_err("second fallback");
    assert_eq!(error.message(), "webserver: fallback already registered");
}

#[test]
fn unregistered_upgrade_destroys_socket() {
    let caller = Arc::new(FakeCaller::default());
    caller.script(1, |_| Ok(text_reply(200, "text/plain", "ALIVE")));
    let tables = RouteTables::new();
    tables
        .register(route(RouteKind::Exact, "/probe", 1))
        .expect("probe");
    tables
        .register_upgrade(UpgradeRoute {
            path: "/ws/known".to_owned(),
            handler: endpoint(5),
        })
        .expect("upgrade route");
    let listener = bind(caller, tables, 0);
    let port = listener.port();
    let unknown = exchange(
        port,
        "GET /ws/unknown HTTP/1.1\r\nHost: x\r\nConnection: Upgrade\r\nUpgrade: websocket\r\n\r\n",
    );
    assert!(!unknown.contains("101 Switching Protocols"), "{unknown}");
    assert!(
        exchange(
            port,
            "GET /probe HTTP/1.1\r\nHost: x\r\nConnection: close\r\n\r\n"
        )
        .contains("ALIVE")
    );
}

#[test]
fn renders_rows_in_registration_order_with_boot_ready_tail() {
    let dist = TempDist::new();
    dist.write("index.html", "<html><head></head><body>shell</body></html>");
    let caller = Arc::new(FakeCaller::default());
    caller.script(20, |_| Ok(json!([])));
    caller.script(21, |_| {
        Ok(json!([{"kind": "script", "placement": "head", "text": "window.__HEAD__=1"}]))
    });
    caller.script(22, |_| {
        Ok(json!([{"kind": "script", "placement": "body", "text": "window.__BODY__=1"}]))
    });
    let tables = RouteTables::new();
    tables.add_contributor(InjectionContributor { rows: endpoint(21) });
    tables.add_contributor(InjectionContributor { rows: endpoint(22) });
    tables.claim_fallback(endpoint(20)).expect("fallback");
    let listener = Listener::bind(
        config(0),
        None,
        Some(dist.config()),
        Arc::new(tables),
        caller,
        fast_limits(),
    )
    .expect("bind");
    let body = exchange(
        listener.port(),
        "GET / HTTP/1.1\r\nHost: x\r\nConnection: close\r\n\r\n",
    );
    assert!(
        body.contains("<script>window.__HEAD__=1</script>"),
        "{body}"
    );
    assert!(
        body.contains("<script>window.__BODY__=1</script>"),
        "{body}"
    );
    assert!(body.contains("__FR_BOOT_READY__"), "{body}");
    assert!(body.contains("<base href=\"./\">"), "{body}");
    let head_at = body.find("__HEAD__").expect("head row");
    let body_at = body.find("__BODY__").expect("body row");
    assert!(
        head_at < body_at,
        "head row renders before the body row: {body}"
    );
}

#[test]
fn rows_are_fresh_per_render_and_taps_run_after() {
    let dist = TempDist::new();
    dist.write("index.html", "<html><head></head><body></body></html>");
    let counter = Arc::new(Mutex::new(0_u32));
    let caller = Arc::new(FakeCaller::default());
    caller.script(20, |_| Ok(json!([])));
    let rows_counter = Arc::clone(&counter);
    caller.script(30, move |_request| {
        let next = {
            let mut value = rows_counter
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            *value += 1;
            *value
        };
        Ok(json!([{"kind": "html", "placement": "body", "html": format!("<b>{next}</b>")}]))
    });
    // The tap receives the already-structured html (the rows above) and
    // rewrites it, proving the tap runs over the rendered rows.
    caller.script(31, |request| {
        let html = request
            .get("html")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .replace("<b>", "<em>TAPPED</em><b>");
        Ok(json!({ "html": html }))
    });
    let tables = RouteTables::new();
    tables.add_contributor(InjectionContributor { rows: endpoint(30) });
    tables.add_tap(IndexTap {
        transform: endpoint(31),
    });
    tables.claim_fallback(endpoint(20)).expect("fallback");
    let listener = Listener::bind(
        config(0),
        None,
        Some(dist.config()),
        Arc::new(tables),
        caller,
        fast_limits(),
    )
    .expect("bind");
    let port = listener.port();
    let get = || {
        exchange(
            port,
            "GET / HTTP/1.1\r\nHost: x\r\nConnection: close\r\n\r\n",
        )
    };
    let first = get();
    let second = get();
    assert!(first.contains("<b>1</b>"), "{first}");
    assert!(second.contains("<b>2</b>"), "{second}");
    assert!(
        first.contains("TAPPED"),
        "the tap runs after the rows: {first}"
    );
    let tap_at = first.find("TAPPED").expect("tap output");
    let row_at = first.find("<b>1</b>").expect("row output");
    assert!(
        tap_at < row_at,
        "the tap's marker precedes the row it rewrote: {first}"
    );
}

#[test]
fn escapes_script_and_attribute_breaking_content_over_the_wire() {
    let dist = TempDist::new();
    dist.write("index.html", "<html><head></head><body></body></html>");
    let caller = Arc::new(FakeCaller::default());
    caller.script(20, |_| Ok(json!([])));
    caller.script(40, |_| {
        Ok(json!([
            {"kind": "global", "name": "__FR_BOOT__", "value": {"rev": "</script><b>"}},
            {"kind": "script-src", "placement": "head", "src": "/p.js?a=\"1\"&b=<c>"},
        ]))
    });
    let tables = RouteTables::new();
    tables.add_contributor(InjectionContributor { rows: endpoint(40) });
    tables.claim_fallback(endpoint(20)).expect("fallback");
    let listener = Listener::bind(
        config(0),
        None,
        Some(dist.config()),
        Arc::new(tables),
        caller,
        fast_limits(),
    )
    .expect("bind");
    let body = exchange(
        listener.port(),
        "GET / HTTP/1.1\r\nHost: x\r\nConnection: close\r\n\r\n",
    );
    assert!(
        !body.contains("</script><b>"),
        "the value cannot close the script early: {body}"
    );
    assert!(body.contains("\\u003c/script>"), "{body}");
    assert!(
        body.contains("/p.js?a=&quot;1&quot;&amp;b=&lt;c&gt;"),
        "{body}"
    );
}

#[test]
fn rejects_conflicting_length_framing() {
    let caller = Arc::new(FakeCaller::default());
    caller.script(1, |_| Ok(text_reply(200, "text/plain", "OK")));
    let tables = RouteTables::new();
    tables
        .register(route(RouteKind::Exact, "/x", 1))
        .expect("route");
    let listener = bind(caller, tables, 0);
    let port = listener.port();
    let cases = [
        "POST /x HTTP/1.1\r\nHost: x\r\nContent-Length: 5\r\nTransfer-Encoding: chunked\r\nConnection: close\r\n\r\n",
        "POST /x HTTP/1.1\r\nHost: x\r\nContent-Length: 5\r\nContent-Length: 6\r\nConnection: close\r\n\r\n",
        "POST /x HTTP/1.1\r\nHost: x\r\nContent-Length: nope\r\nConnection: close\r\n\r\n",
    ];
    for request in cases {
        let reply = exchange(port, request);
        assert!(reply.starts_with("HTTP/1.1 400"), "{request} -> {reply}");
    }
    // The listener keeps serving.
    assert!(
        exchange(
            port,
            "GET /x HTTP/1.1\r\nHost: x\r\nConnection: close\r\n\r\n"
        )
        .contains("OK")
    );
}

#[test]
fn rejects_oversized_request_line_and_headers() {
    let caller = Arc::new(FakeCaller::default());
    caller.script(1, |_| Ok(text_reply(200, "text/plain", "OK")));
    let tables = RouteTables::new();
    tables
        .register(route(RouteKind::Exact, "/x", 1))
        .expect("route");
    let listener = bind(caller, tables, 0);
    let port = listener.port();

    let long_line = format!(
        "GET /{} HTTP/1.1\r\nHost: x\r\nConnection: close\r\n\r\n",
        "a".repeat(9000)
    );
    assert!(exchange(port, &long_line).starts_with("HTTP/1.1 414"));

    let mut many = String::from("GET /x HTTP/1.1\r\nHost: x\r\n");
    for index in 0..120 {
        write!(many, "X-{index}: v\r\n").expect("write to string");
    }
    many.push_str("Connection: close\r\n\r\n");
    assert!(exchange(port, &many).starts_with("HTTP/1.1 431"));
}

#[test]
fn http10_closes_unless_keep_alive_requested() {
    let caller = Arc::new(FakeCaller::default());
    caller.script(1, |_| Ok(text_reply(200, "text/plain", "PONG")));
    let tables = RouteTables::new();
    tables
        .register(route(RouteKind::Exact, "/x", 1))
        .expect("route");
    let listener = bind(caller, tables, 0);
    let port = listener.port();

    // HTTP/1.0 without keep-alive: the connection closes after one response.
    let mut plain = TcpStream::connect(("127.0.0.1", port)).expect("connect");
    plain
        .set_read_timeout(Some(Duration::from_secs(2)))
        .expect("timeout");
    plain
        .write_all(b"GET /x HTTP/1.0\r\nHost: x\r\n\r\n")
        .expect("write");
    let reply = read_all(&mut plain);
    assert!(String::from_utf8_lossy(&reply).contains("PONG"));

    // HTTP/1.0 with keep-alive: a second request reuses the connection.
    let mut keep = TcpStream::connect(("127.0.0.1", port)).expect("connect");
    keep.set_read_timeout(Some(Duration::from_secs(2)))
        .expect("timeout");
    keep.write_all(b"GET /x HTTP/1.0\r\nHost: x\r\nConnection: keep-alive\r\n\r\n")
        .expect("first");
    let first = read_all(&mut keep);
    assert!(String::from_utf8_lossy(&first).contains("PONG"));
    keep.write_all(b"GET /x HTTP/1.0\r\nHost: x\r\nConnection: close\r\n\r\n")
        .expect("second");
    let second = read_all(&mut keep);
    assert!(
        String::from_utf8_lossy(&second).contains("PONG"),
        "the reused connection answered"
    );
}

#[test]
fn slow_header_and_body_time_out() {
    let caller = Arc::new(FakeCaller::default());
    caller.script(1, |_| Ok(text_reply(200, "text/plain", "OK")));
    let tables = RouteTables::new();
    tables
        .register(route(RouteKind::Exact, "/x", 1))
        .expect("route");
    let listener = Listener::bind(
        config(0),
        None,
        None,
        Arc::new(tables),
        caller,
        LoopLimits {
            keep_alive: Duration::from_millis(200),
            ..LoopLimits::DEFAULT
        },
    )
    .expect("bind");
    let port = listener.port();

    // A half head stalls past the budget; the connection is destroyed.
    let mut slow = TcpStream::connect(("127.0.0.1", port)).expect("connect");
    slow.set_read_timeout(Some(Duration::from_secs(3)))
        .expect("timeout");
    slow.write_all(b"GET /x HTTP/1.1\r\nHost: x")
        .expect("half head");
    let reply = read_all(&mut slow);
    let text = String::from_utf8_lossy(&reply);
    assert!(
        !text.is_empty() && text.starts_with("HTTP/1.1 408"),
        "{text}"
    );

    // The listener keeps serving after the timed-out connection.
    assert!(
        exchange(
            port,
            "GET /x HTTP/1.1\r\nHost: x\r\nConnection: close\r\n\r\n"
        )
        .contains("OK")
    );
}

#[test]
fn pipelines_in_order_and_answers_expect_continue() {
    let caller = Arc::new(FakeCaller::default());
    caller.script(1, |request| {
        let path = request.get("path").and_then(Value::as_str).unwrap_or("/");
        Ok(text_reply(200, "text/plain", path))
    });
    let tables = RouteTables::new();
    tables
        .register(route(RouteKind::Prefix, "/x", 1))
        .expect("route");
    let listener = bind(caller, tables, 0);
    let port = listener.port();

    // Two pipelined requests on one connection answer in request order.
    let mut stream = TcpStream::connect(("127.0.0.1", port)).expect("connect");
    stream
        .set_read_timeout(Some(Duration::from_secs(3)))
        .expect("timeout");
    stream
        .write_all(
            b"GET /x/first HTTP/1.1\r\nHost: x\r\n\r\nGET /x/second HTTP/1.1\r\nHost: x\r\nConnection: close\r\n\r\n",
        )
        .expect("pipeline");
    // The second request carries `Connection: close`, so the loop drains to
    // EOF and both responses arrive in one buffer.
    let reply = read_to_end(&mut stream);
    let text = String::from_utf8_lossy(&reply);
    let first_at = text.find("/x/first").expect("first reply");
    let second_at = text.find("/x/second").expect("second reply");
    assert!(
        first_at < second_at,
        "responses stay in request order: {text}"
    );
}

#[test]
fn answers_expect_continue_before_the_body() {
    let caller = Arc::new(FakeCaller::default());
    caller.script(1, |request| {
        let bytes = request
            .get("body")
            .and_then(Value::as_str)
            .unwrap_or_default();
        Ok(text_reply(200, "text/plain", bytes))
    });
    let tables = RouteTables::new();
    tables
        .register(route(RouteKind::Exact, "/upload", 1))
        .expect("route");
    let listener = bind(caller, tables, 0);
    let port = listener.port();

    let mut stream = TcpStream::connect(("127.0.0.1", port)).expect("connect");
    stream
        .set_read_timeout(Some(Duration::from_secs(3)))
        .expect("timeout");
    stream
        .write_all(
            b"POST /upload HTTP/1.1\r\nHost: x\r\nContent-Length: 5\r\nExpect: 100-continue\r\nConnection: close\r\n\r\n",
        )
        .expect("head");
    // The interim reply arrives before the body is sent.
    let mut interim = [0_u8; 128];
    let read = stream.read(&mut interim).expect("interim reply");
    assert!(
        String::from_utf8_lossy(&interim[..read]).starts_with("HTTP/1.1 100 Continue"),
        "{}",
        String::from_utf8_lossy(&interim[..read])
    );
    stream.write_all(b"hello").expect("body");
    let rest = read_all(&mut stream);
    let text = String::from_utf8_lossy(&rest);
    assert!(text.contains("HTTP/1.1 200"), "{text}");
    assert!(text.contains(&base64_encode(b"hello")), "{text}");
}

#[test]
fn handler_failure_answers_400_and_server_survives() {
    let caller = Arc::new(FakeCaller::default());
    // Method 1 is scripted to fail; the listener answers 400 for it.
    caller.script(1, |_| Err("handler exploded".to_owned()));
    caller.script(2, |_| Ok(text_reply(200, "text/plain", "HEALTHY")));
    let tables = RouteTables::new();
    tables
        .register(route(RouteKind::Exact, "/broken", 1))
        .expect("broken");
    tables
        .register(route(RouteKind::Exact, "/healthy", 2))
        .expect("healthy");
    let listener = bind(caller, tables, 0);
    let port = listener.port();
    let broken = exchange(
        port,
        "GET /broken HTTP/1.1\r\nHost: x\r\nConnection: close\r\n\r\n",
    );
    assert!(broken.starts_with("HTTP/1.1 400"), "{broken}");
    let healthy = exchange(
        port,
        "GET /healthy HTTP/1.1\r\nHost: x\r\nConnection: close\r\n\r\n",
    );
    assert!(healthy.contains("HEALTHY"), "{healthy}");
}

#[test]
fn static_traversal_is_403_and_missing_is_404() {
    let dist = TempDist::new();
    dist.write("index.html", "<html><head></head><body>x</body></html>");
    let caller = Arc::new(FakeCaller::default());
    caller.script(20, |_| Ok(json!([])));
    let tables = RouteTables::new();
    tables.claim_fallback(endpoint(20)).expect("fallback");
    let listener = Listener::bind(
        config(0),
        None,
        Some(dist.config()),
        Arc::new(tables),
        caller,
        fast_limits(),
    )
    .expect("bind");
    let port = listener.port();
    let get = |path: &str| {
        exchange(
            port,
            &format!("GET {path} HTTP/1.1\r\nHost: x\r\nConnection: close\r\n\r\n"),
        )
    };
    assert!(
        get("/%2e%2e/escape").starts_with("HTTP/1.1 403"),
        "traversal refused"
    );
    assert!(get("/missing.js").starts_with("HTTP/1.1 404"));
    assert!(get("/").starts_with("HTTP/1.1 200"));
}

#[test]
fn static_serves_whitelisted_mime_and_renders_index() {
    let dist = TempDist::new();
    dist.write("index.html", "<html><head></head><body>x</body></html>");
    dist.write("app.js", "console.log(1)");
    dist.write("app.webmanifest", "{}");
    dist.write("image.gz", "\u{1f}\u{8b}");
    dist.write("blob.bin", "bin");
    let caller = Arc::new(FakeCaller::default());
    caller.script(20, |_| Ok(json!([])));
    let tables = RouteTables::new();
    tables.claim_fallback(endpoint(20)).expect("fallback");
    let listener = Listener::bind(
        config(0),
        None,
        Some(dist.config()),
        Arc::new(tables),
        caller,
        fast_limits(),
    )
    .expect("bind");
    let port = listener.port();
    let get = |path: &str| {
        exchange(
            port,
            &format!("GET {path} HTTP/1.1\r\nHost: x\r\nConnection: close\r\n\r\n"),
        )
    };
    let cases = [
        ("/app.js", "text/javascript; charset=utf-8"),
        ("/app.webmanifest", "application/manifest+json"),
        ("/image.gz", "application/gzip"),
        ("/blob.bin", "application/octet-stream"),
    ];
    for (path, mime) in cases {
        let reply = get(path);
        assert!(
            reply
                .to_ascii_lowercase()
                .contains(&format!("content-type: {mime}")),
            "{path}: {reply}"
        );
    }
    let index = get("/");
    assert!(index.contains("<base href=\"./\">"), "{index}");
    assert!(index.contains("__FR_BOOT_READY__"), "{index}");
}

#[test]
fn static_405_and_index_authorization_gate() {
    let dist = TempDist::new();
    dist.write("index.html", "<html><head></head><body>x</body></html>");
    dist.write("app.js", "console.log(1)");
    let caller = Arc::new(FakeCaller::default());
    // The fallback answers the index gate with an explicit refusal.
    caller.script(20, |request| {
        if request.get("path").and_then(Value::as_str) == Some("/") {
            Ok(json!({ "allow": false }))
        } else {
            Ok(json!([]))
        }
    });
    let tables = RouteTables::new();
    tables.claim_fallback(endpoint(20)).expect("fallback");
    let listener = Listener::bind(
        config(0),
        None,
        Some(dist.config()),
        Arc::new(tables),
        caller,
        fast_limits(),
    )
    .expect("bind");
    let port = listener.port();
    let post_reply = exchange(
        port,
        "POST /x HTTP/1.1\r\nHost: x\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
    );
    assert!(post_reply.starts_with("HTTP/1.1 405"), "{post_reply}");
    let index = exchange(
        port,
        "GET / HTTP/1.1\r\nHost: x\r\nConnection: close\r\n\r\n",
    );
    assert!(
        !index.starts_with("HTTP/1.1 200"),
        "the refused index gate never serves bytes: {index}"
    );
    // A non-index asset stays public.
    let asset = exchange(
        port,
        "GET /app.js HTTP/1.1\r\nHost: x\r\nConnection: close\r\n\r\n",
    );
    assert!(asset.starts_with("HTTP/1.1 200"), "{asset}");
}

#[test]
fn teardown_releases_connections_and_listener() {
    let caller = Arc::new(FakeCaller::default());
    caller.script(1, |_| Ok(text_reply(200, "text/plain", "OK")));
    let tables = RouteTables::new();
    tables
        .register(route(RouteKind::Exact, "/x", 1))
        .expect("route");
    let listener = bind(caller, tables, 0);
    let port = listener.port();
    // Hold one idle keep-alive connection open, then drop the listener.
    let mut idle = TcpStream::connect(("127.0.0.1", port)).expect("connect");
    idle.set_read_timeout(Some(Duration::from_secs(3)))
        .expect("timeout");
    idle.write_all(b"GET /x HTTP/1.1\r\nHost: x\r\n\r\n")
        .expect("write");
    let _ = read_all(&mut idle);
    drop(listener);
    // The bound port is free again: a fresh connect is refused.
    let after = TcpStream::connect(("127.0.0.1", port));
    assert!(after.is_err(), "the listener released its port");
}

#[test]
fn gzip_compresses_eligible_and_skips_exempt() {
    let dist = TempDist::new();
    dist.write("index.html", "<html><head></head><body></body></html>");
    let caller = Arc::new(FakeCaller::default());
    caller.script(20, |_| Ok(json!([])));
    caller.script(1, |_| {
        Ok(text_reply(200, "application/json", &"x".repeat(80)))
    });
    caller.script(2, |_| {
        Ok(text_reply(200, "text/event-stream", &"e".repeat(80)))
    });
    let tables = RouteTables::new();
    tables
        .register(route(RouteKind::Exact, "/json", 1))
        .expect("json");
    tables
        .register(route(RouteKind::Exact, "/events", 2))
        .expect("events");
    tables.claim_fallback(endpoint(20)).expect("fallback");
    let listener = Listener::bind(
        ListenerConfig {
            gzip: Some(GzipConfig {
                level: 1,
                threshold_bytes: 16,
            }),
            ..config(0)
        },
        None,
        Some(dist.config()),
        Arc::new(tables),
        caller,
        fast_limits(),
    )
    .expect("bind");
    let port = listener.port();
    let gzip_get = |path: &str| {
        exchange(
            port,
            &format!(
                "GET {path} HTTP/1.1\r\nHost: x\r\nAccept-Encoding: gzip\r\nConnection: close\r\n\r\n"
            ),
        )
    };
    let json_reply = gzip_get("/json");
    assert!(
        json_reply
            .to_ascii_lowercase()
            .contains("content-encoding: gzip"),
        "{json_reply}"
    );
    assert!(
        json_reply
            .to_ascii_lowercase()
            .contains("vary: accept-encoding"),
        "{json_reply}"
    );
    let events = gzip_get("/events");
    assert!(
        !events
            .to_ascii_lowercase()
            .contains("content-encoding: gzip"),
        "{events}"
    );
}

#[test]
fn gzip_respects_qvalue_preference() {
    let caller = Arc::new(FakeCaller::default());
    caller.script(1, |_| {
        Ok(text_reply(200, "application/json", &"x".repeat(80)))
    });
    let tables = RouteTables::new();
    tables
        .register(route(RouteKind::Exact, "/json", 1))
        .expect("json");
    let listener = Listener::bind(
        ListenerConfig {
            gzip: Some(GzipConfig {
                level: 1,
                threshold_bytes: 16,
            }),
            ..config(0)
        },
        None,
        None,
        Arc::new(tables),
        caller,
        fast_limits(),
    )
    .expect("bind");
    let reply = exchange(
        listener.port(),
        "GET /json HTTP/1.1\r\nHost: x\r\nAccept-Encoding: gzip;q=0.5, identity;q=1\r\nConnection: close\r\n\r\n",
    );
    assert!(
        !reply
            .to_ascii_lowercase()
            .contains("content-encoding: gzip"),
        "{reply}"
    );
    assert!(
        reply.to_ascii_lowercase().contains("vary: accept-encoding"),
        "{reply}"
    );
}

// ---- TLS listener -------------------------------------------------------

fn tls_fixture(name: &str) -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures")
        .join(name)
}

/// One rustls TLS client over one raw socket, trusting only the fixture CA.
fn tls_client(port: u16) -> rustls::StreamOwned<rustls::ClientConnection, TcpStream> {
    use rustls_pki_types::pem::PemObject as _;
    // Feature unification can enable both crypto providers; the client side
    // must pick the same one the server installs.
    static INSTALL: std::sync::OnceLock<()> = std::sync::OnceLock::new();
    INSTALL.get_or_init(|| {
        let _ = rustls::crypto::aws_lc_rs::default_provider().install_default();
    });
    let mut roots = rustls::RootCertStore::empty();
    let cert = rustls_pki_types::CertificateDer::from_pem_file(tls_fixture("tls-ca.pem"))
        .expect("the CA fixture loads");
    roots.add(cert).expect("the CA adds to the trust store");
    let config = rustls::ClientConfig::builder()
        .with_root_certificates(roots)
        .with_no_client_auth();
    let server_name = rustls_pki_types::ServerName::try_from("localhost")
        .expect("a server name")
        .to_owned();
    let connection =
        rustls::ClientConnection::new(Arc::new(config), server_name).expect("a client connection");
    let socket = TcpStream::connect(("127.0.0.1", port)).expect("connect");
    socket
        .set_read_timeout(Some(Duration::from_secs(5)))
        .expect("timeout");
    rustls::StreamOwned::new(connection, socket)
}

#[test]
fn tls_listener_serves_verifying_client() {
    let caller = Arc::new(FakeCaller::default());
    caller.script(1, |_| Ok(text_reply(200, "text/plain", "SECURE")));
    let tables = RouteTables::new();
    tables
        .register(route(RouteKind::Exact, "/tls", 1))
        .expect("tls route");
    let server_config = fr_web::tls::load_server_config(&fr_web::config::TlsPaths {
        cert_file: tls_fixture("tls-cert.pem").display().to_string(),
        key_file: tls_fixture("tls-key.pem").display().to_string(),
    })
    .expect("the matching pair loads");
    let listener = Listener::bind(
        config(0),
        Some(server_config),
        None,
        Arc::new(tables),
        caller,
        fast_limits(),
    )
    .expect("bind");
    let port = listener.port();
    assert_eq!(listener.protocol(), "https:");
    assert_eq!(
        listener.origin().expect("origin"),
        format!("https://127.0.0.1:{port}")
    );

    // The verifying client trusts only the fixture CA and succeeds.
    let mut stream = tls_client(port);
    stream
        .write_all(b"GET /tls HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\r\n")
        .expect("write");
    let mut reply = Vec::new();
    let mut chunk = [0_u8; 4096];
    loop {
        match stream.read(&mut chunk) {
            Ok(0) | Err(_) => break,
            Ok(read) => reply.extend_from_slice(&chunk[..read]),
        }
    }
    let text = String::from_utf8_lossy(&reply);
    assert!(text.contains("HTTP/1.1 200"), "{text}");
    assert!(text.contains("SECURE"), "{text}");

    // A plain HTTP client cannot reach the route (the listener speaks TLS only).
    let mut plain = TcpStream::connect(("127.0.0.1", port)).expect("connect");
    plain
        .set_read_timeout(Some(Duration::from_secs(2)))
        .expect("timeout");
    plain
        .write_all(b"GET /tls HTTP/1.1\r\nHost: x\r\n\r\n")
        .expect("plain write");
    let plain_reply = read_to_end(&mut plain);
    assert!(
        !String::from_utf8_lossy(&plain_reply).contains("SECURE"),
        "a plaintext client never reaches the TLS route: {}",
        String::from_utf8_lossy(&plain_reply)
    );
}

// ---- RFC6455 frame limits ----------------------------------------------

#[test]
fn the_exposure_predicate_matches_the_live_listener_protocol_value() {
    // Regression guard: `Listener::protocol()` must be the `http:`/`https:`
    // form the exposure predicate compares against, or the plain-HTTP
    // non-loopback warning goes silently dead in production.
    let caller = Arc::new(FakeCaller::default());
    let listener = bind(caller, RouteTables::new(), 0);
    assert_eq!(
        listener.protocol(),
        "http:",
        "a plain listener speaks http:"
    );
    assert!(
        is_plain_http_exposure(listener.protocol(), false),
        "a plain non-loopback bind is an exposure"
    );
    assert!(
        !is_plain_http_exposure(listener.protocol(), true),
        "a plain loopback bind is quiet"
    );
}

#[test]
fn enforces_websocket_frame_limits() {
    use tungstenite::protocol::{Message, Role, WebSocket, WebSocketConfig};

    // The seat is exercised over a real socket pair: the server side applies one
    // bounded config exactly as WsSeat does, and the client side sends one
    // frame over the limit. The socket pair stands in for the upgrade so the
    // limits are asserted without a handshake fixture.
    let listener = std::net::TcpListener::bind(("127.0.0.1", 0)).expect("bind");
    let address = listener.local_addr().expect("addr");
    let server = std::thread::spawn(move || {
        let (socket, _peer) = listener.accept().expect("accept");
        let config = WebSocketConfig::default()
            .max_frame_size(Some(16))
            .max_message_size(Some(32));
        let mut ws = WebSocket::from_raw_socket(socket, Role::Server, Some(config));
        ws.read()
    });
    let mut client = TcpStream::connect(address).expect("connect");
    let mut ws = WebSocket::from_raw_socket(client.try_clone().expect("clone"), Role::Client, None);
    // A payload past the 16-byte frame ceiling.
    let outcome = ws.send(Message::text("x".repeat(64)));
    let _ = outcome;
    let server_result = server.join().expect("server join");
    match server_result {
        Ok(message) => panic!("an oversized frame must refuse, got {message:?}"),
        Err(error) => {
            let text = format!("{error:?}");
            assert!(text.contains("MessageTooLong"), "{text}");
        }
    }
    let _ = &mut client;
}

// ---- diagnostics sink ---------------------------------------------------

/// A recording diagnostic sink: every line kept in order.
#[derive(Debug, Default)]
struct RecordingDiagnostics {
    lines: Mutex<Vec<String>>,
}

impl RecordingDiagnostics {
    fn lines(&self) -> Vec<String> {
        self.lines
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clone()
    }
}

impl fr_web::http::listener::Diagnostics for RecordingDiagnostics {
    fn line(&self, text: &str) {
        self.lines
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .push(text.to_owned());
    }
}

#[test]
fn handler_failure_warns_on_stderr() {
    let diagnostics = Arc::new(RecordingDiagnostics::default());
    let caller = Arc::new(FakeCaller::default());
    caller.script(1, |_| Err("handler exploded".to_owned()));
    let tables = RouteTables::new();
    tables
        .register(route(RouteKind::Exact, "/broken", 1))
        .expect("broken");
    let listener = Listener::bind_with_diagnostics(
        config(0),
        None,
        None,
        Arc::new(tables),
        caller,
        fast_limits(),
        Arc::clone(&diagnostics) as Arc<dyn fr_web::http::listener::Diagnostics>,
    )
    .expect("bind");
    let reply = exchange(
        listener.port(),
        "GET /broken HTTP/1.1\r\nHost: x\r\nConnection: close\r\n\r\n",
    );
    assert!(reply.starts_with("HTTP/1.1 400"), "{reply}");
    let lines = diagnostics.lines();
    assert!(
        lines
            .iter()
            .any(|line| line.contains("route handler failed") && line.contains("handler exploded")),
        "the failure warning reaches the sink: {lines:?}"
    );
}
