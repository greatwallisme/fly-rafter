//! W1-b carrier wiring suite (appendix v3 §4/§12 W1-b).
//!
//! The carrier (fr-web) owns every socket; per `/api`, `/connect`, and index
//! request it calls the `connection` endpoints exactly once. These tests drive
//! the real listener against a scripted endpoint caller (the real-setup +
//! fake-vtable pattern) and observe the user-visible HTTP surface: the admit
//! gate runs before dispatch, the index authorizer owns its redirect, and the
//! `/connect` exchange answers the `302`.

use std::collections::BTreeMap;
use std::io::{Read, Write};
use std::net::TcpStream;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use fr_web::config::{ListenerConfig, parse_listener};
use fr_web::connection_link::{ConnectionEndpoints, ConnectionLink};
use fr_web::endpoints::Caller;
use fr_web::http::listener::{Listener, LoopLimits};
use fr_web::routes::{Endpoint, Route, RouteKind, RouteTables};
use fr_web::static_files::DistConfig;
use serde_json::{Value, json};

type Handler = Arc<dyn Fn(&Value) -> Result<Value, String> + Send + Sync>;

/// A scripted endpoint caller: one handler per method plus the recorded calls.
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

    fn calls(&self) -> Vec<(u32, Value)> {
        self.seen
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clone()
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
        service: "connection".to_owned(),
        method,
    }
}

/// Sends one raw request and returns the whole reply text.
fn exchange(port: u16, request: &str) -> String {
    let mut stream = TcpStream::connect(("127.0.0.1", port)).expect("connect");
    stream
        .set_read_timeout(Some(Duration::from_secs(5)))
        .expect("read timeout");
    stream.write_all(request.as_bytes()).expect("write");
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
    String::from_utf8_lossy(&buffer).into_owned()
}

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
        let dir = std::env::temp_dir().join(format!("fr-web-wiring-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).expect("temp dist");
        std::fs::write(
            dir.join("index.html"),
            "<html><head></head><body>x</body></html>",
        )
        .expect("index");
        Self(dir)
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

fn status_line(reply: &str) -> String {
    reply.lines().next().unwrap_or_default().to_owned()
}

/// Runs one listener with the scripted connection link installed.
fn bound_with_link(
    caller: Arc<FakeCaller>,
    tables: RouteTables,
    dist: Option<DistConfig>,
) -> Listener {
    let caller_dyn: Arc<dyn Caller> = caller;
    let mut listener = Listener::bind(
        config(0),
        None,
        dist,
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

#[test]
fn api_and_connect_routes_admit_before_dispatch() {
    let caller = Arc::new(FakeCaller::default());
    // The admit face: first answers 401, then admits.
    let admits = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let admit_counter = Arc::clone(&admits);
    caller.script(fr_wire::services::connection::METHOD_ADMIT, move |_| {
        let seen = admit_counter.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        Ok(if seen == 0 {
            json!({ "status": 401 })
        } else {
            json!({ "peer": { "id": "p", "interactions": "answer" } })
        })
    });
    caller.script(fr_wire::services::connection::METHOD_LIMITS, |_| {
        Ok(json!({ "maxRequestBodyBytes": 1024, "scheme": "http:" }))
    });
    // The /api exact route handler answers when admitted.
    caller.script(77, |_| {
        Ok(json!({ "status": 200, "headers": [], "body": "" }))
    });
    let tables = RouteTables::new();
    tables
        .register(Route {
            kind: RouteKind::Exact,
            path: "/api/probe".to_owned(),
            handler: endpoint(77),
        })
        .expect("api route");
    let listener = bound_with_link(Arc::clone(&caller), tables, None);
    let port = listener.port();
    // A POST carrying a body: the unauthenticated gate answers 401 BEFORE any
    // body byte is read (the request completes without the server hanging on an
    // unread body, and the handler never runs).
    let request = "POST /api/probe HTTP/1.1\r\nHost: 127.0.0.1\r\nContent-Length: 5\r\nConnection: close\r\n\r\nhello";
    let first = exchange(port, request);
    assert!(status_line(&first).contains(" 401"), "{first}");
    // The 401 short-circuits: the /api exact handler (77) never ran.
    assert!(
        !caller.calls().iter().any(|(method, _)| *method == 77),
        "the unauthenticated call must not reach the /api handler"
    );
    let second = exchange(
        port,
        "GET /api/probe HTTP/1.1\r\nHost: 127.0.0.1\r\nConnection: close\r\n\r\n",
    );
    assert!(status_line(&second).contains(" 200"), "{second}");
    assert!(
        caller.calls().iter().any(|(method, _)| *method == 77),
        "the admitted call reaches the /api handler"
    );
}

#[test]
fn index_authorizer_owns_the_redirect_response() {
    let caller = Arc::new(FakeCaller::default());
    // authorize-index answers a 303 with a Set-Cookie; the index bytes must
    // never be read (no render endpoint is scripted).
    caller.script(
        fr_wire::services::connection::METHOD_AUTHORIZE_INDEX,
        |request| {
            // The carrier must forward the ?token= launch value to the gate;
            // a fresh browser mints the cookie only when it reaches here.
            assert_eq!(
                request.get("token").and_then(Value::as_str),
                Some("launch-abc"),
                "the carrier forwards the query token: {request}"
            );
            Ok(json!({
                "status": 303,
                "headers": [["location", "./"], ["set-cookie", "fr-auth-x=v1.y.z"]],
                "body": ""
            }))
        },
    );
    let dist = TempDist::new();
    let tables = RouteTables::new();
    tables.claim_fallback(endpoint(20)).expect("fallback");
    let listener = bound_with_link(Arc::clone(&caller), tables, Some(dist.config()));
    let port = listener.port();
    let reply = exchange(
        port,
        "GET /?token=launch-abc HTTP/1.1\r\nHost: 127.0.0.1\r\nConnection: close\r\n\r\n",
    );
    assert!(status_line(&reply).contains(" 303"), "{reply}");
    assert!(
        reply.to_ascii_lowercase().contains("set-cookie: fr-auth-"),
        "{reply}"
    );
    // The index bytes were never rendered: the render gate scripted nothing.
    let authorize_calls = caller
        .calls()
        .iter()
        .filter(|(method, _)| *method == fr_wire::services::connection::METHOD_AUTHORIZE_INDEX)
        .count();
    assert_eq!(authorize_calls, 1, "the authorizer runs once");
}

#[test]
fn connect_route_answers_the_302() {
    let caller = Arc::new(FakeCaller::default());
    caller.script(
        fr_wire::services::connection::METHOD_AUTHORIZE_CONNECT,
        |_| {
            Ok(json!({
                "status": 302,
                "headers": [["location", "./api/remote.mux"], ["set-cookie", "fr-auth-x=v2.p.s"]],
                "body": ""
            }))
        },
    );
    let tables = RouteTables::new();
    let listener = bound_with_link(Arc::clone(&caller), tables, None);
    let port = listener.port();
    let reply = exchange(
        port,
        "GET /connect?token=t HTTP/1.1\r\nHost: 127.0.0.1\r\nConnection: close\r\n\r\n",
    );
    assert!(status_line(&reply).contains(" 302"), "{reply}");
    assert!(
        reply
            .to_ascii_lowercase()
            .contains("location: ./api/remote.mux"),
        "{reply}"
    );
}
