//! W1-c mux carrier integration suite (appendix v3 §6.1 physical half).
//!
//! Every assertion drives a real accepted-upgrade socket against a running
//! `fr-web` listener whose registered `/api/remote.mux` upgrade handler is the
//! gateway mux face. The gateway side is a scripted fake over the real carrier
//! (the real-setup + fake-vtable pattern): the carrier owns the socket, the
//! scripted endpoint stands in for `fr-web-gateway`, so the frame round trip,
//! the binary close, and the gateway-instructed close are all observable on the
//! wire.

use std::collections::BTreeMap;
use std::io::{Read, Write};
use std::net::TcpStream;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use fr_web::config::{ListenerConfig, parse_listener};
use fr_web::endpoints::Caller;
use fr_web::http::listener::{Listener, LoopLimits};
use fr_web::routes::{Endpoint, Route, RouteKind, RouteTables, UpgradeRoute};
use serde_json::{Value, json};
use tungstenite::protocol::{Message, WebSocket};

type Handler = Arc<dyn Fn(&Value) -> Result<Value, String> + Send + Sync>;

/// A scripted endpoint caller: one handler per `(service, method)` plus the
/// recorded request documents.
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

    fn calls(&self) -> Vec<(String, u32, Value)> {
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
            .push((endpoint.service.clone(), endpoint.method, request.clone()));
        let handler = self
            .handlers
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .get(&(endpoint.service.clone(), endpoint.method))
            .cloned();
        handler.map_or_else(
            || Err(format!("endpoint {} unscripted", endpoint.method)),
            |handler| {
                handler(&request)
                    .and_then(|value| serde_json::to_vec(&value).map_err(|e| e.to_string()))
            },
        )
    }
}

fn config(port: u16) -> ListenerConfig {
    parse_listener(&json!({ "host": "127.0.0.1", "port": port })).expect("listener config")
}

const fn fast_limits() -> LoopLimits {
    LoopLimits {
        keep_alive: Duration::from_millis(500),
        ..LoopLimits::DEFAULT
    }
}

/// Binds a listener with the mux upgrade route registered to the gateway face.
fn bind(caller: Arc<dyn Caller>) -> Listener {
    let tables = Arc::new(RouteTables::new());
    tables
        .register_upgrade(UpgradeRoute {
            path: "/api/remote.mux".to_owned(),
            handler: Endpoint {
                service: "typertGateway".to_owned(),
                method: fr_wire::services::typert_gateway::METHOD_MUX_FRAME,
            },
        })
        .expect("mux upgrade route");
    // A liveness probe seat, so the listener is provably still serving after
    // a mux socket ends.
    tables
        .register(Route::buffered(
            RouteKind::Exact,
            "/alive".to_owned(),
            Endpoint {
                service: "test".to_owned(),
                method: 99,
            },
        ))
        .expect("alive route");
    Listener::bind(config(0), None, None, tables, caller, fast_limits()).expect("listener binds")
}

/// Connects one client WebSocket to the listener's mux route.
fn connect_mux(port: u16) -> WebSocket<TcpStream> {
    let stream = TcpStream::connect(("127.0.0.1", port)).expect("connect");
    stream
        .set_read_timeout(Some(Duration::from_secs(5)))
        .expect("read timeout");
    let uri = format!("ws://127.0.0.1:{port}/api/remote.mux");
    let request = tungstenite::client::IntoClientRequest::into_client_request(uri.as_str())
        .expect("client request");
    let (socket, _response) = tungstenite::client::client(request, stream).expect("handshake");
    socket
}

/// Reads one text message within the timeout.
fn read_text(socket: &mut WebSocket<TcpStream>) -> Option<String> {
    match socket.read() {
        Ok(Message::Text(text)) => Some(text.to_string()),
        Ok(Message::Close(_)) | Err(_) => None,
        Ok(_) => read_text(socket),
    }
}

/// A plain text liveness exchange (one complete response read).
fn probe(port: u16) -> String {
    let mut stream = TcpStream::connect(("127.0.0.1", port)).expect("connect");
    stream
        .set_read_timeout(Some(Duration::from_secs(3)))
        .expect("timeout");
    stream
        .write_all(b"GET /alive HTTP/1.1\r\nHost: x\r\nConnection: close\r\n\r\n")
        .expect("write");
    let mut buffer = Vec::new();
    let mut chunk = [0_u8; 4096];
    while let Ok(read) = stream.read(&mut chunk) {
        if read == 0 {
            break;
        }
        buffer.extend_from_slice(&chunk[..read]);
    }
    String::from_utf8_lossy(&buffer).into_owned()
}

fn alive_reply() -> Value {
    json!({
        "status": 200,
        "headers": [["content-type", "text/plain"]],
        "body": fr_web::http::listener::base64_encode(b"ALIVE"),
    })
}

#[test]
fn one_text_frame_round_trips_through_the_gateway_face() {
    let caller = Arc::new(FakeCaller::default());
    caller.script("test", 99, |_| Ok(alive_reply()));
    caller.script("typertGateway", 1, |request| {
        // The carrier hands the gateway the text plus the whole frame's bytes.
        assert!(request["text"].as_str().is_some());
        assert!(request["bytes"].as_u64().unwrap_or(0) > 0);
        Ok(json!({
            "downlinks": ["{\"type\":\"end\",\"streamId\":\"s1\"}"]
        }))
    });
    let listener = bind(Arc::clone(&caller) as Arc<dyn Caller>);
    let mut socket = connect_mux(listener.port());
    socket
        .send(Message::Text(
            "{\"type\":\"open\",\"streamId\":\"s1\",\"endpoint\":\"e\",\"payload\":{}}".into(),
        ))
        .expect("send");
    let reply = read_text(&mut socket).expect("downlink");
    assert_eq!(reply, "{\"type\":\"end\",\"streamId\":\"s1\"}");
    // The carrier recorded the frame on the gateway face.
    let calls = caller.calls();
    assert!(
        calls
            .iter()
            .any(|(service, method, _)| { service == "typertGateway" && *method == 1 })
    );
}

#[test]
fn a_binary_frame_closes_1003_text_messages_required() {
    let caller = Arc::new(FakeCaller::default());
    caller.script("test", 99, |_| Ok(alive_reply()));
    let listener = bind(Arc::clone(&caller) as Arc<dyn Caller>);
    let mut socket = connect_mux(listener.port());
    socket
        .send(Message::Binary(vec![1, 2, 3].into()))
        .expect("send binary");
    // The next read observes the close frame with code 1003.
    let mut close_code = None;
    for _ in 0..4 {
        match socket.read() {
            Ok(Message::Close(Some(frame))) => {
                close_code = Some(u16::from(frame.code));
                break;
            }
            Ok(_) => {}
            Err(_) => break,
        }
    }
    assert_eq!(close_code, Some(1003));
    // The listener keeps serving a plain request after the mux socket ends.
    assert!(probe(listener.port()).contains("ALIVE"));
}

#[test]
fn a_gateway_close_instruction_closes_the_socket() {
    let caller = Arc::new(FakeCaller::default());
    caller.script("test", 99, |_| Ok(alive_reply()));
    caller.script("typertGateway", 1, |_| {
        Ok(json!({ "downlinks": [], "close": { "code": 1008, "reason": "invalid Remote stream request" } }))
    });
    let listener = bind(Arc::clone(&caller) as Arc<dyn Caller>);
    let mut socket = connect_mux(listener.port());
    socket.send(Message::Text("not json".into())).expect("send");
    let mut close = None;
    for _ in 0..4 {
        match socket.read() {
            Ok(Message::Close(Some(frame))) => {
                close = Some((u16::from(frame.code), frame.reason.to_string()));
                break;
            }
            Ok(_) => {}
            Err(_) => break,
        }
    }
    assert_eq!(
        close,
        Some((1008, "invalid Remote stream request".to_string()))
    );
    assert!(probe(listener.port()).contains("ALIVE"));
}

#[test]
fn a_closed_socket_closes_its_events_generation() {
    // A client opens `$events`, then closes the socket; the carrier must tell
    // the gateway (mux-close) which `$events` stream this socket opened, so the
    // generation never leaks.
    let caller = Arc::new(FakeCaller::default());
    caller.script("test", 99, |_| Ok(alive_reply()));
    caller.script("typertGateway", 1, |_| {
        Ok(json!({ "downlinks": ["{\"type\":\"ready\",\"clientId\":\"g1\",\"host\":{\"home\":\"/h\"}}"] }))
    });
    caller.script("typertGateway", 7, |request| {
        // mux-close carries the $events stream id the socket opened.
        assert_eq!(request["streamIds"], json!(["$e"]));
        Ok(json!({ "closed": 1 }))
    });
    let listener = bind(Arc::clone(&caller) as Arc<dyn Caller>);
    let mut socket = connect_mux(listener.port());
    socket
        .send(Message::Text(
            "{\"type\":\"open\",\"streamId\":\"$e\",\"endpoint\":\"$events\",\"payload\":{\"args\":{}}}"
                .into(),
        ))
        .expect("send $events open");
    let _ready = read_text(&mut socket).expect("ready downlink");
    socket.close(None).expect("close");
    drop(socket);
    // Give the worker a beat to observe the close and call mux-close.
    std::thread::sleep(Duration::from_millis(200));
    let calls = caller.calls();
    assert!(
        calls
            .iter()
            .any(|(service, method, payload)| service == "typertGateway"
                && *method == 7
                && payload["streamIds"] == json!(["$e"])),
        "mux-close must carry the $events stream id, got {calls:?}"
    );
}

#[test]
fn the_carrier_does_not_hold_a_defunct_client_after_handshake() {
    // A client that completes the handshake and then closes cleanly leaves the
    // listener serving (the mux loop ends on the peer close, not a hang).
    let caller = Arc::new(FakeCaller::default());
    caller.script("test", 99, |_| Ok(alive_reply()));
    let listener = bind(Arc::clone(&caller) as Arc<dyn Caller>);
    let uri = format!("ws://127.0.0.1:{}/api/remote.mux", listener.port());
    let request = tungstenite::client::IntoClientRequest::into_client_request(uri.as_str())
        .expect("client request");
    let mut socket = tungstenite::client::client(
        request,
        TcpStream::connect(("127.0.0.1", listener.port())).expect("connect"),
    )
    .expect("handshake")
    .0;
    socket.close(None).expect("close");
    drop(socket);
    // Give the worker a beat to observe the close, then probe.
    std::thread::sleep(Duration::from_millis(150));
    assert!(probe(listener.port()).contains("ALIVE"));
}

#[test]
fn the_carrier_polls_and_writes_without_an_uplink_frame() {
    // A stream endpoint's later frames reach the client with no uplink frame:
    // the carrier polls (`mux-poll`, selector 10) on its short tick and writes
    // whatever the gateway queued. Here the gateway returns one item on the first
    // poll, then a terminal batch, so the socket receives both without the client
    // sending anything after the open.
    let caller = Arc::new(FakeCaller::default());
    caller.script("test", 99, |_| Ok(alive_reply()));
    caller.script("typertGateway", 1, |_| {
        // The stream open's downstream frames are queued, not written on the frame
        // reply (the carrier's poll delivers them).
        Ok(json!({ "downlinks": [] }))
    });
    let polls = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let polls_for_script = Arc::clone(&polls);
    caller.script("typertGateway", 10, move |request| {
        // The poll names the live stream id the socket opened.
        assert_eq!(request["streamIds"], json!(["s1"]));
        let n = polls_for_script.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        if n == 0 {
            Ok(json!({
                "downlinks": ["{\"type\":\"item\",\"streamId\":\"s1\",\"value\":{\"type\":\"snapshot\"}}"],
                "closed": []
            }))
        } else {
            Ok(json!({
                "downlinks": ["{\"type\":\"end\",\"streamId\":\"s1\"}"],
                "closed": ["s1"]
            }))
        }
    });
    let listener = bind(Arc::clone(&caller) as Arc<dyn Caller>);
    let mut socket = connect_mux(listener.port());
    socket
        .send(Message::Text(
            "{\"type\":\"open\",\"streamId\":\"s1\",\"endpoint\":\"session/follow\",\"payload\":{\"args\":{}}}"
                .into(),
        ))
        .expect("open");
    // The client sends nothing more; both frames arrive from polls alone.
    let first = read_text(&mut socket).expect("first poll frame");
    assert!(first.contains("\"type\":\"item\""), "{first}");
    assert!(first.contains("snapshot"), "{first}");
    let second = read_text(&mut socket).expect("second poll frame");
    assert!(second.contains("\"type\":\"end\""), "{second}");
    assert!(
        polls.load(std::sync::atomic::Ordering::SeqCst) >= 2,
        "the carrier polled at least twice"
    );
}
