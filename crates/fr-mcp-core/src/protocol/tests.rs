// Rust guideline compliant 2026-11-07
//! The protocol tests over a scripted in-memory transport: the
//! handshake negotiation, the paginated tool list, the list-changed
//! notification, the cancellation predicate, and the timeout arm.

use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use serde_json::{Value, json};

use super::{
    Handshake, METHOD_NOT_FOUND, METHOD_NOT_FOUND_MESSAGE, NOTIFICATION_TOOLS_LIST_CHANGED,
    PROTOCOL_VERSION, ProtocolError, ResourceOp, Transport, handshake, list_tools,
    resource_request,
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

/// The fake stdio MCP server fed to `sh` (a newline-delimited JSON-RPC
/// responder): the process exercises the real `StdioTransport` spawn,
/// stdin write, and stdout reader thread, not a mocked seam. A frame
/// carrying an id it does not recognize as its own request is a
/// server-initiated request or the client's answer to one; the script
/// echoes every such frame to stdout as `Echoed: <text>` so the test can
/// read what came back.
const FAKE_STDIO_SERVER: &str = r#"
answered=false
emitted=false
while IFS= read -r line; do
  case "$line" in
    *'"error"'*)
      case "$line" in
        *'"code":-32601'*) answered=true ;;
      esac
      continue ;;
    *'"method"'*) ;;
    *) continue ;;
  esac
  id=$(printf '%s' "$line" | sed -n 's/.*"id":\([0-9][0-9]*\).*/\1/p')
  case "$line" in
    *'"method":"initialize"'*)
      printf '{"jsonrpc":"2.0","id":%s,"result":{"protocolVersion":"2025-11-25","capabilities":{"tools":{}},"serverInfo":{"name":"sh-fake","version":"1"},"instructions":"  Keep things tidy.\\n"}}\n' "$id" ;;
    *'"method":"tools/list"'*)
      if [ "$emitted" = false ]; then
        emitted=true
        printf '{"jsonrpc":"2.0","id":"srv-1","method":"sampling/createMessage","params":{}}\n'
      fi
      printf '{"jsonrpc":"2.0","id":%s,"result":{"tools":[{"name":"tool-a","inputSchema":{"type":"object"}}],"sawMethodNotFound":%s}}\n' "$id" "$answered" ;;
    *'"method":"tools/call"'*)
      printf '{"jsonrpc":"2.0","id":%s,"result":{"content":[{"type":"text","text":"done"}]}}\n' "$id" ;;
    *)
      printf '{"jsonrpc":"2.0","id":%s,"error":{"code":-32601,"message":"method not found"}}\n' "$id" ;;
  esac
done
"#;

/// A server that floods the client with server-initiated requests before
/// it serves any client request: enough answers to overrun the stdin pipe
/// (64 KiB) while the child is still writing its own stdout.
const FLOODING_SERVER: &str = r#"
i=0
while [ "$i" -lt 2000 ]; do
  printf '{"jsonrpc":"2.0","id":"srv-%s","method":"sampling/createMessage","params":{}}\n' "$i"
  i=$((i+1))
done
while IFS= read -r line; do
  case "$line" in
    *'"method"'*) ;;
    *) continue ;;
  esac
  id=$(printf '%s' "$line" | sed -n 's/.*"id":\([0-9][0-9]*\).*/\1/p')
  case "$line" in
    *'"method":"initialize"'*)
      printf '{"jsonrpc":"2.0","id":%s,"result":{"protocolVersion":"2025-11-25","capabilities":{"tools":{}},"serverInfo":{"name":"flood","version":"1"}}}\n' "$id" ;;
    *'"method":"tools/list"'*)
      printf '{"jsonrpc":"2.0","id":%s,"result":{"tools":[]}}\n' "$id" ;;
    *) ;;
  esac
done
"#;

#[test]
fn the_reader_never_waits_on_an_answer_write() {
    // The server emits 2000 requests before reading anything, so the
    // answers overrun the stdin pipe. Answering inline on the reader
    // thread would block that thread on the stdin lock while the child
    // blocks writing stdout: neither side can move, and the handshake
    // below times out. The reader must keep draining stdout, which lets
    // the child finish and start reading its stdin.
    let env = std::collections::HashMap::new();
    let transport = super::StdioTransport::spawn(
        "sh",
        &["-c".to_owned(), FLOODING_SERVER.to_owned()],
        &env,
        None,
        "flooding-test",
    )
    .unwrap_or_else(|error| panic!("the flooding server must spawn: {error}"));
    let handshake_result = handshake(transport.as_ref())
        .unwrap_or_else(|error| panic!("the flood must not deadlock the reader: {error}"));
    assert_eq!(handshake_result.protocol_version, PROTOCOL_VERSION);
    let tools = list_tools(
        transport.as_ref(),
        10_000.0,
        &Arc::new(AtomicBool::new(false)),
    )
    .unwrap_or_else(|error| panic!("the post-flood request must land: {error}"));
    assert_eq!(tools.len(), 0, "the flooding server lists no tools");
    transport.close();
}

/// One real `StdioTransport` over the scripted shell server.
fn spawn_scripted_stdio() -> Arc<super::StdioTransport> {
    let env = std::collections::HashMap::new();
    super::StdioTransport::spawn(
        "sh",
        &["-c".to_owned(), FAKE_STDIO_SERVER.to_owned()],
        &env,
        None,
        "scripted-test",
    )
    .unwrap_or_else(|error| panic!("the scripted server must spawn: {error}"))
}

/// One raw `tools/list` reply (the aggregated `list_tools` keeps only the
/// tool array; this preserves the scripted server's report fields).
fn raw_tools_list(transport: &dyn Transport, canceled: &Arc<AtomicBool>) -> Value {
    super::timed_request(transport, "tools/list", json!({}), 5_000.0, canceled)
        .unwrap_or_else(|error| panic!("list must succeed: {error}"))
}

#[test]
fn stdio_transport_answers_a_server_request_with_method_not_found() {
    // A server-initiated request (sampling/roots/elicitation) carries an
    // id and a method. Dropping it leaves the server waiting forever, so
    // the reader must answer `-32601` with the id echoed. The scripted
    // server emits one `sampling/createMessage` request, and reports on
    // the next `tools/list` whether it observed the answer.
    let transport = spawn_scripted_stdio();
    let () = handshake(transport.as_ref())
        .map_or_else(|error| panic!("handshake must succeed: {error}"), |_| ());
    let canceled = Arc::new(AtomicBool::new(false));
    let first = raw_tools_list(transport.as_ref(), &canceled);
    assert_eq!(
        first.get("sawMethodNotFound").and_then(Value::as_bool),
        Some(false),
        "the answer cannot have landed before the request was emitted: {first}"
    );
    // The reader answers on its own thread; the second round trip
    // observes the write once it lands.
    let deadline = std::time::Instant::now() + Duration::from_secs(5);
    loop {
        let reply = raw_tools_list(transport.as_ref(), &canceled);
        if reply.get("sawMethodNotFound").and_then(Value::as_bool) == Some(true) {
            break;
        }
        assert!(
            std::time::Instant::now() < deadline,
            "the server never observed a method-not-found answer: {reply}"
        );
        std::thread::sleep(Duration::from_millis(20));
    }
    transport.close();
}

#[test]
fn stdio_transport_handshakes_and_lists_tools() {
    // The real transport: a child process, a stdin writer, and a reader
    // thread that routes responses by id. The scripted shell server
    // echoes the negotiated protocol version, lists one tool, and
    // answers `tools/call`.
    let transport = spawn_scripted_stdio();
    assert!(!transport.is_closed());
    let handshake_result: Handshake = handshake(transport.as_ref())
        .unwrap_or_else(|error| panic!("handshake must succeed: {error}"));
    assert_eq!(handshake_result.protocol_version, PROTOCOL_VERSION);
    assert_eq!(
        handshake_result.instructions.as_deref(),
        Some("  Keep things tidy.\n")
    );
    let canceled = Arc::new(AtomicBool::new(false));
    let tools = list_tools(transport.as_ref(), 5_000.0, &canceled)
        .unwrap_or_else(|error| panic!("list must succeed: {error}"));
    assert_eq!(
        tools
            .first()
            .and_then(|tool| tool.get("name"))
            .and_then(Value::as_str),
        Some("tool-a")
    );
    let result = super::timed_request(
        transport.as_ref(),
        "tools/call",
        json!({ "name": "tool-a", "arguments": {} }),
        5_000.0,
        &canceled,
    )
    .unwrap_or_else(|error| panic!("call must succeed: {error}"));
    assert_eq!(result["content"][0]["text"], json!("done"));
    transport.close();
    assert!(transport.is_closed());
}

#[test]
fn stdio_transport_delivers_the_close_signal_and_fails_in_flight_requests() {
    // Every pending request must observe the transport death, and the
    // generation-down hook must fire exactly once at close.
    let transport = spawn_scripted_stdio();
    let fired = Arc::new(AtomicBool::new(false));
    let fired_in_hook = Arc::clone(&fired);
    transport.set_down_hook(Box::new(move || {
        fired_in_hook.store(true, Ordering::SeqCst);
    }));
    transport.close();
    assert!(
        fired.load(Ordering::SeqCst),
        "close fires the generation-down hook"
    );
    let canceled = Arc::new(AtomicBool::new(false));
    let error = super::timed_request(
        transport.as_ref(),
        "tools/list",
        json!({}),
        200.0,
        &canceled,
    )
    .expect_err("a closed transport refuses in-flight work");
    assert!(
        matches!(error, ProtocolError::Transport(_)),
        "the refusal is the transport arm: {error:?}"
    );
}

/// A server that answers from a short prefix, then stalls before
/// draining the rest: the reply necessarily lands while the client is
/// still inside `write_all` (the pipe fills behind it).
const EARLY_REPLY_SERVER: &str = r#"
prefix=$(dd bs=64 count=1 2>/dev/null)
id=$(printf '%s' "$prefix" | sed -n 's/.*"id":\([0-9][0-9]*\).*/\1/p')
printf '{"jsonrpc":"2.0","id":%s,"result":{"tools":[{"name":"early"}]}}\n' "$id"
sleep 1
cat > /dev/null
"#;

#[test]
fn stdio_transport_routes_a_reply_produced_mid_write() {
    // The write-before-insert regression: the pipe fills behind a large
    // request while the server has already answered. A pending row that
    // is inserted only after `write_all` returns misses that reply and
    // the call times out; inserting first resolves it.
    let env = std::collections::HashMap::new();
    let transport = super::StdioTransport::spawn(
        "sh",
        &["-c".to_owned(), EARLY_REPLY_SERVER.to_owned()],
        &env,
        None,
        "early-reply-test",
    )
    .unwrap_or_else(|error| panic!("the early-reply server must spawn: {error}"));
    let started = std::time::Instant::now();
    let result = super::timed_request(
        transport.as_ref(),
        "tools/list",
        // One body far past any pipe buffer, so the writer cannot finish
        // before the server's reply is on the wire.
        json!({ "pad": "x".repeat(1 << 20) }),
        5_000.0,
        &Arc::new(AtomicBool::new(false)),
    )
    .unwrap_or_else(|error| panic!("the early reply must resolve the call: {error:?}"));
    assert_eq!(result["tools"][0]["name"], json!("early"));
    assert!(
        started.elapsed() < Duration::from_secs(3),
        "the reply resolved the call instead of the deadline"
    );
    transport.close();
}

#[test]
fn stdio_transport_replays_a_death_that_outran_the_down_hook() {
    // The reader may hit EOF before the supervisor installs the hook
    // (the connect-then-arm ordering). The transport must remember the
    // death and replay it on installation instead of parking the
    // supervisor forever.
    let transport = spawn_scripted_stdio();
    transport.close();
    let fired = Arc::new(AtomicBool::new(false));
    let fired_in_hook = Arc::clone(&fired);
    transport.set_down_hook(Box::new(move || {
        fired_in_hook.store(true, Ordering::SeqCst);
    }));
    assert!(
        fired.load(Ordering::SeqCst),
        "a late hook still observes the already-fired death signal"
    );
}

/// Reads one HTTP request off an accepted socket: the head text and the
/// body text (body length from `Content-Length`).
fn read_http_request(stream: &mut std::net::TcpStream) -> (String, String) {
    use std::io::Read as _;
    let _ = stream.set_read_timeout(Some(Duration::from_millis(500)));
    let mut request = Vec::new();
    let mut chunk = [0_u8; 4096];
    while let Ok(read) = stream.read(&mut chunk) {
        if read == 0 {
            break;
        }
        request.extend_from_slice(&chunk[..read]);
        let text = String::from_utf8_lossy(&request).into_owned();
        let Some(head_end) = text.find("\r\n\r\n") else {
            continue;
        };
        let length = text[..head_end]
            .lines()
            .find_map(|line| {
                let (name, value) = line.split_once(':')?;
                name.eq_ignore_ascii_case("content-length")
                    .then(|| value.trim().parse::<usize>().ok())?
            })
            .unwrap_or(0);
        if request.len() >= head_end + 4 + length {
            return (text[..head_end].to_owned(), text[head_end + 4..].to_owned());
        }
    }
    let text = String::from_utf8_lossy(&request).into_owned();
    (text.clone(), text)
}

/// One local HTTP server: reads each request, records its head and body,
/// and answers with whatever `respond` renders from the body. Answers the
/// port, the stop flag, the recording slot, and the thread handle.
fn spawn_http_server(respond: impl Fn(&str) -> String + Send + 'static) -> FakeHttpServer {
    use std::io::Write as _;
    let listener = std::net::TcpListener::bind("127.0.0.1:0").expect("the fake binds");
    let port = listener.local_addr().expect("the fake addr").port();
    // Nonblocking accept: the only exit is the stop flag, so a blocking
    // accept would park the thread and the join would never return.
    listener
        .set_nonblocking(true)
        .expect("the fake goes nonblocking");
    let stop = Arc::new(AtomicBool::new(false));
    let stop_thread = Arc::clone(&stop);
    let seen = Arc::new(Mutex::new(Vec::new()));
    let seen_in_server = Arc::clone(&seen);
    let handle = std::thread::spawn(move || {
        while !stop_thread.load(Ordering::Acquire) {
            let Ok((mut stream, _)) = listener.accept() else {
                std::thread::sleep(Duration::from_millis(5));
                continue;
            };
            stream
                .set_nonblocking(false)
                .expect("the accepted socket goes blocking");
            let (head, body) = read_http_request(&mut stream);
            seen_in_server
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .push(format!("{head}\r\n\r\n{body}"));
            let _ = stream.write_all(respond(&body).as_bytes());
            let _ = stream.shutdown(std::net::Shutdown::Both);
        }
    });
    FakeHttpServer {
        port,
        stop,
        seen,
        thread: handle,
    }
}

/// One spawned fake HTTP server's handle bundle.
struct FakeHttpServer {
    /// The bound port.
    port: u16,
    /// The exit flag the test raises.
    stop: Arc<AtomicBool>,
    /// The request texts the server observed (head plus body).
    seen: Arc<Mutex<Vec<String>>>,
    /// The server thread.
    thread: std::thread::JoinHandle<()>,
}

/// Renders one `application/json` JSON-RPC response for the request body.
fn json_reply(body: &str, result: &Value) -> String {
    let id = serde_json::from_str::<Value>(body)
        .ok()
        .and_then(|frame| frame.get("id").cloned())
        .unwrap_or(Value::Null);
    let payload = json!({ "jsonrpc": "2.0", "id": id, "result": result }).to_string();
    format!(
        "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{payload}",
        payload.len()
    )
}

#[test]
fn http_transport_answers_a_server_request_with_method_not_found() {
    // The SSE body interleaves a server-initiated request with the
    // awaited response. The client must POST a `-32601` error frame for
    // it (echoing the string id) instead of dropping the request.
    let server = spawn_http_server(|body| {
        if body.contains(r#""method":"tools/list""#) {
            let id = serde_json::from_str::<Value>(body)
                .ok()
                .and_then(|frame| frame.get("id").cloned())
                .unwrap_or(Value::Null);
            let request =
                json!({ "jsonrpc": "2.0", "id": "srv-9", "method": "roots/list", "params": {} })
                    .to_string();
            let response =
                json!({ "jsonrpc": "2.0", "id": id, "result": { "tools": [] } }).to_string();
            let stream =
                format!("event: message\ndata: {request}\n\nevent: message\ndata: {response}\n\n");
            format!(
                "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{stream}",
                stream.len()
            )
        } else if body.contains(r#""method":"initialize""#) {
            json_reply(
                body,
                &json!({
                    "protocolVersion": PROTOCOL_VERSION,
                    "capabilities": { "tools": {} },
                    "serverInfo": { "name": "sse-fake", "version": "1" },
                }),
            )
        } else {
            json_reply(body, &json!({}))
        }
    });
    let transport = super::HttpTransport::new(
        format!("http://127.0.0.1:{}/mcp", server.port),
        Vec::new(),
        Arc::new(|window| -> Arc<dyn fr_net::http::Fetch> {
            Arc::new(fr_net::http::UreqFetch::with_read_window(window))
        }),
    );
    let () = handshake(transport.as_ref())
        .map_or_else(|error| panic!("handshake must succeed: {error}"), |_| ());
    let tools = list_tools(
        transport.as_ref(),
        5_000.0,
        &Arc::new(AtomicBool::new(false)),
    )
    .unwrap_or_else(|error| panic!("list must succeed: {error}"));
    assert_eq!(tools.len(), 0, "the fake lists no tools: {tools:?}");
    // The answer rides its own POST; wait for the recorded request.
    let deadline = std::time::Instant::now() + Duration::from_secs(5);
    loop {
        let requests = server
            .seen
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clone();
        if let Some(answer) = requests
            .iter()
            .find(|request| request.contains(&format!(r#""code":{METHOD_NOT_FOUND}"#)))
        {
            assert!(
                answer.contains(r#""id":"srv-9""#),
                "the answer echoes the server's id verbatim: {answer}"
            );
            assert!(
                answer.contains(METHOD_NOT_FOUND_MESSAGE),
                "the answer carries the verbatim message: {answer}"
            );
            break;
        }
        assert!(
            std::time::Instant::now() < deadline,
            "no method-not-found answer was posted: {requests:?}"
        );
        std::thread::sleep(Duration::from_millis(20));
    }
    server.stop.store(true, Ordering::Release);
    let _ = server.thread.join();
}

#[test]
fn http_transport_handshakes_and_lists_tools() {
    // The real transport over the production fetch backend (ureq) and a
    // local server: handshake, `tools/list`, and one `tools/call`, all
    // over plain `application/json` responses.
    let server = spawn_http_server(|body| {
        let result = if body.contains(r#""method":"initialize""#) {
            json!({
                "protocolVersion": PROTOCOL_VERSION,
                "capabilities": { "tools": {} },
                "serverInfo": { "name": "http-fake", "version": "1" },
                "instructions": "  Keep things tidy.\n",
            })
        } else if body.contains(r#""method":"tools/list""#) {
            json!({ "tools": [{ "name": "tool-a", "inputSchema": { "type": "object" } }] })
        } else {
            json!({ "content": [{ "type": "text", "text": "done" }] })
        };
        json_reply(body, &result)
    });
    let transport = super::HttpTransport::new(
        format!("http://127.0.0.1:{}/mcp", server.port),
        vec![("x-test-header".to_owned(), "sentinel".to_owned())],
        Arc::new(|window| -> Arc<dyn fr_net::http::Fetch> {
            Arc::new(fr_net::http::UreqFetch::with_read_window(window))
        }),
    );
    let handshake_result = handshake(transport.as_ref())
        .unwrap_or_else(|error| panic!("handshake must succeed: {error}"));
    assert_eq!(handshake_result.protocol_version, PROTOCOL_VERSION);
    assert_eq!(
        handshake_result.instructions.as_deref(),
        Some("  Keep things tidy.\n")
    );
    let canceled = Arc::new(AtomicBool::new(false));
    let tools = list_tools(transport.as_ref(), 5_000.0, &canceled)
        .unwrap_or_else(|error| panic!("list must succeed: {error}"));
    assert_eq!(
        tools
            .first()
            .and_then(|tool| tool.get("name"))
            .and_then(Value::as_str),
        Some("tool-a")
    );
    let result = super::timed_request(
        transport.as_ref(),
        "tools/call",
        json!({ "name": "tool-a", "arguments": {} }),
        5_000.0,
        &canceled,
    )
    .unwrap_or_else(|error| panic!("call must succeed: {error}"));
    assert_eq!(result["content"][0]["text"], json!("done"));
    // The configured header and both content types reached the wire.
    let requests = server
        .seen
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .clone();
    assert!(
        requests
            .iter()
            .all(|request| request.to_lowercase().contains("x-test-header: sentinel")),
        "the configured headers ride every request: {requests:?}"
    );
    assert!(
        requests
            .iter()
            .all(|request| request.contains("text/event-stream")),
        "the accept header advertises the event-stream face: {requests:?}"
    );
    server.stop.store(true, Ordering::Release);
    let _ = server.thread.join();
}

#[test]
fn http_transport_parses_a_fragmented_event_stream() {
    // The SSE face: the reply arrives on `text/event-stream` split across
    // two `data:` lines, and the request must still resolve. The scripted
    // transport cannot prove this; only the real SSE drain can.
    let server = spawn_http_server(|body| {
        let result = json!({
            "protocolVersion": PROTOCOL_VERSION,
            "capabilities": { "tools": {} },
            "serverInfo": { "name": "sse-fake", "version": "1" },
            "instructions": "  Keep things tidy.\n",
        });
        let id = serde_json::from_str::<Value>(body)
            .ok()
            .and_then(|frame| frame.get("id").cloned())
            .unwrap_or(Value::Null);
        let encoded = json!({ "jsonrpc": "2.0", "id": id, "result": result }).to_string();
        let mid = encoded.len() / 2;
        let stream = format!(
            "event: message\ndata: {}\ndata: {}\n\n",
            &encoded[..mid],
            &encoded[mid..]
        );
        format!(
            "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{stream}",
            stream.len()
        )
    });
    let transport = super::HttpTransport::new(
        format!("http://127.0.0.1:{}/mcp", server.port),
        Vec::new(),
        Arc::new(|window| -> Arc<dyn fr_net::http::Fetch> {
            Arc::new(fr_net::http::UreqFetch::with_read_window(window))
        }),
    );
    let handshake_result = handshake(transport.as_ref())
        .unwrap_or_else(|error| panic!("the fragmented SSE handshake must succeed: {error}"));
    assert_eq!(handshake_result.protocol_version, PROTOCOL_VERSION);
    server.stop.store(true, Ordering::Release);
    let _ = server.thread.join();
}

#[test]
fn http_transport_surfaces_a_connection_level_failure_as_the_down_signal() {
    // A refused connection is the HTTP generation's death signal.
    let listener = std::net::TcpListener::bind("127.0.0.1:0").expect("the probe binds");
    let port = listener.local_addr().expect("the probe addr").port();
    drop(listener);
    let transport = super::HttpTransport::new(
        format!("http://127.0.0.1:{port}/mcp"),
        Vec::new(),
        Arc::new(|window| -> Arc<dyn fr_net::http::Fetch> {
            Arc::new(fr_net::http::UreqFetch::with_read_window(window))
        }),
    );
    let fired = Arc::new(AtomicBool::new(false));
    let fired_in_hook = Arc::clone(&fired);
    transport.set_down_hook(Box::new(move || {
        fired_in_hook.store(true, Ordering::SeqCst);
    }));
    let error = super::timed_request(
        transport.as_ref(),
        "tools/list",
        json!({}),
        2_000.0,
        &Arc::new(AtomicBool::new(false)),
    )
    .expect_err("a refused endpoint fails the request");
    assert!(
        matches!(error, ProtocolError::Transport(_)),
        "the refusal is the transport arm: {error:?}"
    );
    assert!(
        fired.load(Ordering::SeqCst),
        "a connection-level failure fires the generation-down hook"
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
fn a_uri_less_read_is_rejected_before_the_wire() {
    // A model can omit `uri` (nothing in the tool argument shapes stops
    // it): sending `{"uri": ""}` would reach the server as a malformed
    // read instead of a rejected call. The rejection happens before any
    // frame is written.
    let requests = Arc::new(AtomicUsize::new(0));
    let counter = Arc::clone(&requests);
    let transport = MockTransport::new(move |_method, _| {
        counter.fetch_add(1, Ordering::SeqCst);
        Ok(json!({}))
    });
    let outcome = resource_request(
        transport.as_ref(),
        ResourceOp::Read,
        None,
        None,
        1_000.0,
        &Arc::new(AtomicBool::new(false)),
    );
    assert_eq!(
        outcome,
        Err(ProtocolError::Framing(
            "resources/read requires uri".to_owned()
        ))
    );
    assert_eq!(
        requests.load(Ordering::SeqCst),
        0,
        "a malformed read never rides the wire"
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

/// A server that prints non-protocol noise between valid frames (the
/// crash-tail shape: a half-written line, then a real reply).
const NOISY_SERVER: &str = r#"
noise=0
while [ "$noise" -lt 5 ]; do
  printf 'this is not json\n'
  noise=$((noise+1))
done
printf '{"truncated":\n'
while IFS= read -r line; do
  case "$line" in
    *'"method":"initialize"'*)
      id=$(printf '%s' "$line" | sed -n 's/.*"id":\([0-9][0-9]*\).*/\1/p')
      printf '{"jsonrpc":"2.0","id":%s,"result":{"protocolVersion":"2025-11-25","capabilities":{"tools":{}},"serverInfo":{"name":"noisy","version":"1"}}}\n' "$id" ;;
    *'"method":"tools/list"'*)
      id=$(printf '%s' "$line" | sed -n 's/.*"id":\([0-9][0-9]*\).*/\1/p')
      printf '{"jsonrpc":"2.0","id":%s,"result":{"tools":[]}}\n' "$id" ;;
  esac
done
"#;

#[test]
fn a_non_json_line_is_reported_not_silently_dropped() {
    // The reader must not swallow protocol noise: a server dying on half a
    // frame left no trace before this (the line was dropped and its stderr
    // went to /dev/null). The first few lines are reported with the
    // transport label, and the generation still serves the next request.
    crate::diagnostics::capture::start();
    let env = std::collections::HashMap::new();
    let transport = super::StdioTransport::spawn(
        "sh",
        &["-c".to_owned(), NOISY_SERVER.to_owned()],
        &env,
        None,
        "noisy-test-server",
    )
    .unwrap_or_else(|error| panic!("the noisy server must spawn: {error}"));
    let canceled = Arc::new(AtomicBool::new(false));
    let () = handshake(transport.as_ref())
        .map_or_else(|error| panic!("handshake must succeed: {error}"), |_| ());
    let tools = list_tools(transport.as_ref(), 5_000.0, &canceled)
        .unwrap_or_else(|error| panic!("the noisy generation must still serve: {error}"));
    assert!(tools.is_empty(), "the noisy server lists no tools");
    let lines = crate::diagnostics::capture::lines();
    let reported = lines
        .iter()
        .filter(|line| line.contains("noisy-test-server") && line.contains("non-JSON stdout"))
        .count();
    assert!(
        reported > 0,
        "the noise must be reported with its label: {lines:?}"
    );
    assert!(
        reported <= super::MAX_UNDECODABLE_REPORTS,
        "the report must be rate-limited, saw {reported}"
    );
    transport.close();
}

/// A server that answers every request by echoing its numeric id as a
/// STRING (`"id": "<n>"`: the JSON-RPC 2.0 `number | string` id
/// vocabulary; the dsh SDK types `RequestId = number | string`).
const STRING_ID_SERVER: &str = r#"
while IFS= read -r line; do
  id=$(printf '%s' "$line" | sed -n 's/.*"id":\([0-9][0-9]*\).*/\1/p')
  case "$line" in
    *'"method":"initialize"'*)
      printf '{"jsonrpc":"2.0","id":"%s","result":{"protocolVersion":"2025-11-25","capabilities":{"tools":{}},"serverInfo":{"name":"string-id","version":"1"}}}\n' "$id" ;;
    *'"method"'*)
      printf '{"jsonrpc":"2.0","id":"%s","result":{"tools":[]}}\n' "$id" ;;
  esac
done
"#;

#[test]
fn a_string_id_response_resolves_its_request() {
    // The pending table keys are numeric, but JSON-RPC permits string
    // ids: a response whose id the router cannot map was dropped
    // silently and the request sat out its whole deadline. The scripted
    // server answers every request with a string id; both the
    // handshake and the following list must resolve.
    let env = std::collections::HashMap::new();
    let transport = super::StdioTransport::spawn(
        "sh",
        &["-c".to_owned(), STRING_ID_SERVER.to_owned()],
        &env,
        None,
        "string-id-test",
    )
    .unwrap_or_else(|error| panic!("the string-id server must spawn: {error}"));
    let handshake_result = handshake(transport.as_ref())
        .unwrap_or_else(|error| panic!("the string-id handshake must resolve: {error}"));
    assert_eq!(handshake_result.protocol_version, PROTOCOL_VERSION);
    let tools = list_tools(
        transport.as_ref(),
        2_000.0,
        &Arc::new(AtomicBool::new(false)),
    )
    .unwrap_or_else(|error| panic!("the string-id reply must resolve: {error}"));
    assert!(tools.is_empty(), "the string-id server lists no tools");
    transport.close();
}

#[test]
fn an_unsupported_protocol_version_refuses_the_handshake() {
    // The dsh twin throws "Server's protocol version is not supported"
    // when the initialize reply names a revision outside the SDK's
    // supported list: an unsupported server must fail the generation
    // instead of half-talking under a vocabulary we do not implement.
    let transport = MockTransport::new(|method, _| match method {
        "initialize" => Ok(json!({
            "protocolVersion": "1999-01-01",
            "capabilities": { "tools": {} },
        })),
        _ => Err((-32_601, format!("method not found: {method}"))),
    });
    let error = handshake(transport.as_ref())
        .expect_err("an unsupported protocol version must refuse the handshake");
    let ProtocolError::Framing(text) = error else {
        panic!("the refusal is the framing arm: {error:?}");
    };
    assert!(
        text.contains("Server's protocol version is not supported: 1999-01-01"),
        "the refusal carries the verbatim dsh text and the version: {text}"
    );
}

#[test]
fn the_supported_version_list_carries_the_sdk_revisions() {
    // The refusal list is the SDK 2.2.0 SUPPORTED_PROTOCOL_VERSIONS
    // verbatim (the pinned latest revision first): drifting from it
    // would silently break compatility with servers the dsh client
    // accepts.
    use super::SUPPORTED_PROTOCOL_VERSIONS;
    assert_eq!(
        SUPPORTED_PROTOCOL_VERSIONS,
        [
            "2025-11-25",
            "2025-06-18",
            "2025-03-26",
            "2024-11-05",
            "2024-10-07"
        ],
    );
    assert_eq!(SUPPORTED_PROTOCOL_VERSIONS[0], PROTOCOL_VERSION);
}

/// A server that never reads its stdin: every write blocks until the
/// pipe fills (64 KiB), then stays wedged.
const STDIN_WEDGED_SERVER: &str = r"sleep 30";

#[test]
fn a_wedged_stdin_write_consumes_the_deadline() {
    // P1-20: the request write used to run inside the stdin mutex with
    // no deadline, so a child that never drains its stdin parked every
    // caller past its timeout (the deadline only started after the
    // write). The write now rides the writer queue under the same
    // deadline: the call must surface Timeout at the deadline instead
    // of blocking indefinitely.
    let env = std::collections::HashMap::new();
    let transport = super::StdioTransport::spawn(
        "sh",
        &["-c".to_owned(), STDIN_WEDGED_SERVER.to_owned()],
        &env,
        None,
        "stdin-wedged-test",
    )
    .unwrap_or_else(|error| panic!("the wedged server must spawn: {error}"));
    let started = std::time::Instant::now();
    let outcome = super::timed_request(
        transport.as_ref(),
        "tools/list",
        // One body far past any pipe buffer, so the write wedges.
        json!({ "pad": "x".repeat(1 << 20) }),
        500.0,
        &Arc::new(AtomicBool::new(false)),
    );
    let elapsed = started.elapsed();
    assert_eq!(outcome, Err(ProtocolError::Timeout));
    assert!(
        elapsed >= Duration::from_millis(450),
        "the deadline is honored, not returned early: {elapsed:?}"
    );
    assert!(
        elapsed < Duration::from_secs(3),
        "the write must surface at the deadline, not block: {elapsed:?}"
    );
    transport.close();
}

#[test]
fn concurrent_writes_through_the_writer_thread_serialize_without_the_stdin_lock() {
    // The writer queue is the only writer of the stdin handle; N
    // concurrent request writers must all resolve (or time out under
    // their own deadlines) instead of deadlocking on the stdin mutex.
    let env = std::collections::HashMap::new();
    let transport: Arc<super::StdioTransport> = super::StdioTransport::spawn(
        "sh",
        &["-c".to_owned(), FAKE_STDIO_SERVER.to_owned()],
        &env,
        None,
        "writer-queue-test",
    )
    .unwrap_or_else(|error| panic!("the scripted server must spawn: {error}"));
    let () = handshake(transport.as_ref())
        .map_or_else(|error| panic!("handshake must succeed: {error}"), |_| ());
    let handles: Vec<_> = (0..8)
        .map(|_| {
            let transport = Arc::clone(&transport);
            std::thread::spawn(move || {
                super::timed_request(
                    transport.as_ref(),
                    "tools/list",
                    json!({}),
                    5_000.0,
                    &Arc::new(AtomicBool::new(false)),
                )
            })
        })
        .collect();
    for handle in handles {
        let outcome = handle
            .join()
            .unwrap_or_else(|_| panic!("the writer thread must not panic"));
        outcome.unwrap_or_else(|error| panic!("every queued request must land: {error}"));
    }
    transport.close();
}

#[test]
fn a_stalled_sse_read_surfaces_at_the_deadline() {
    // P1-17: the drain loop checked the deadline only between reads,
    // so a server holding the connection open without sending data
    // never triggered it. The fetch backend now carries the per-read
    // window, so the stalled read surfaces on its own and the loop's
    // deadline check fires.
    //
    // The raw-listener fixture (not `spawn_http_server`, whose socket
    // handling shuts the stream down after the response): the head is
    // written, then the socket stays open and silent — the exact stall
    // shape the pre-window loop could not escape.
    let listener = std::net::TcpListener::bind("127.0.0.1:0").expect("the fixture binds");
    let port = listener.local_addr().expect("the fixture addr").port();
    let stop = Arc::new(AtomicBool::new(false));
    let stop_in_server = Arc::clone(&stop);
    let server = std::thread::spawn(move || {
        let Ok((mut socket, _)) = listener.accept() else {
            return;
        };
        let head =
            b"HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nConnection: close\r\n\r\n";
        let _ = std::io::Write::write_all(&mut socket, head);
        // Hold the socket open and silent until the test raises the
        // flag: the client's read parks inside one windowed read call.
        let _ = socket.set_read_timeout(Some(Duration::from_millis(100)));
        let mut sink = [0_u8; 512];
        while !stop_in_server.load(Ordering::Acquire) {
            let _ = std::io::Read::read(&mut socket, &mut sink);
        }
    });
    let transport = super::HttpTransport::new(
        format!("http://127.0.0.1:{port}/mcp"),
        Vec::new(),
        Arc::new(|window| -> Arc<dyn fr_net::http::Fetch> {
            Arc::new(fr_net::http::UreqFetch::with_read_window(window))
        }),
    );
    // The window is the request's own deadline (the factory binds it):
    // a 300ms deadline must surface as Timeout at ~300ms instead of
    // parking in one stalled read forever.
    let started = std::time::Instant::now();
    let outcome = super::timed_request(
        transport.as_ref(),
        "tools/list",
        json!({}),
        300.0,
        &Arc::new(AtomicBool::new(false)),
    );
    let elapsed = started.elapsed();
    assert_eq!(outcome, Err(ProtocolError::Timeout));
    assert!(
        elapsed >= Duration::from_millis(250),
        "the stalled read surfaces no earlier than its window: {elapsed:?}"
    );
    assert!(
        elapsed < Duration::from_secs(2),
        "the stalled read must surface at the deadline instead of blocking: {elapsed:?}"
    );
    transport.close();
    stop.store(true, Ordering::Release);
    let _ = server.join();
}

/// The received-call marker file env var the fixture reads.
const ABANDONED_MARKER_ENV: &str = "ABANDONED_WRITE_MARKER";
/// The release file the paused fixture waits for after its first reply.
const ABANDONED_RELEASE_ENV: &str = "ABANDONED_WRITE_RELEASE";

/// A server that answers initialize and the first tools/call, then
/// pauses reading stdin until the release file appears. While paused,
/// a 1 MiB frame fills the pipe and must block the writer, so the next
/// small request is guaranteed to still be queued when its deadline
/// expires (no scheduling sleeps decide the race).
const ONE_REPLY_THEN_WEDGE_SERVER_HEADER: &str = r#"
answered=false
while IFS= read -r line; do
  case "$line" in
    *'"method":"initialize"'*)
      id=$(printf '%s' "$line" | sed -n 's/.*"id":\([0-9][0-9]*\).*/\1/p')
      printf '{"jsonrpc":"2.0","id":%s,"result":{"protocolVersion":"2025-11-25","capabilities":{"tools":{}},"serverInfo":{"name":"one-reply","version":"1"}}}\n' "$id" ;;
    *'"method":"tools/call"'*)
      printf '%s\n' "$line" >> "$ABANDONED_WRITE_MARKER"
      sleep 0.2
      id=$(printf '%s' "$line" | sed -n 's/.*"id":\([0-9][0-9]*\).*/\1/p')
      printf '{"jsonrpc":"2.0","id":%s,"result":{"content":[{"type":"text","text":"executed"}]}}\n' "$id"
      if [ "$answered" = "false" ]; then
        answered=true
        while [ ! -f "$ABANDONED_WRITE_RELEASE" ]; do sleep 0.05; done
      fi ;;
  esac
done
"#;

#[test]
fn an_abandoned_write_never_reaches_the_server() {
    // A request whose enqueue_write deadline expires must be canceled:
    // the writer checks the flag just before the write, so a frame the
    // caller was told timed out never reaches the server (a late
    // execution with its reply dropped would run the call twice). The
    // server records every RECEIVED call into a marker file; the pin
    // asserts only the first and big frame landed.
    let unique = format!("{}-{:?}", std::process::id(), std::time::Instant::now());
    let marker = std::env::temp_dir().join(format!("abandoned-write-marker-{unique}"));
    let release = std::env::temp_dir().join(format!("abandoned-write-release-{unique}"));
    let _ = std::fs::remove_file(&release);
    let mut env = std::collections::HashMap::new();
    let _ = env.insert(
        ABANDONED_MARKER_ENV.to_owned(),
        marker.display().to_string(),
    );
    let _ = env.insert(
        ABANDONED_RELEASE_ENV.to_owned(),
        release.display().to_string(),
    );
    let transport = super::StdioTransport::spawn(
        "sh",
        &[
            "-c".to_owned(),
            ONE_REPLY_THEN_WEDGE_SERVER_HEADER.to_owned(),
        ],
        &env,
        None,
        "abandoned-write-test",
    )
    .unwrap_or_else(|error| panic!("the one-reply server must spawn: {error}"));
    let () = handshake(transport.as_ref())
        .map_or_else(|error| panic!("handshake must succeed: {error}"), |_| ());
    let canceled = Arc::new(AtomicBool::new(false));
    let first = super::timed_request(
        transport.as_ref(),
        "tools/call",
        json!({ "name": "t", "arguments": {} }),
        2_000.0,
        &canceled,
    )
    .unwrap_or_else(|error| panic!("the first call must land: {error}"));
    assert_eq!(first["content"][0]["text"], json!("executed"));
    let writes_before = transport.writes_started.load(Ordering::SeqCst);
    // The server is now paused before reading further stdin: a 1 MiB
    // frame fills the pipe and occupies the writer; the small request
    // below stays queued behind it and its deadline cancels it.
    let big = {
        let transport = Arc::clone(&transport);
        let canceled = Arc::clone(&canceled);
        std::thread::spawn(move || {
            super::timed_request(
                transport.as_ref(),
                "tools/call",
                json!({ "name": "t", "arguments": { "pad": "x".repeat(1 << 20) } }),
                30_000.0,
                &canceled,
            )
        })
    };
    let wait_deadline = std::time::Instant::now() + Duration::from_secs(10);
    while transport.writes_started.load(Ordering::SeqCst) == writes_before {
        assert!(
            std::time::Instant::now() < wait_deadline,
            "the big frame must reach the writer"
        );
        std::thread::sleep(Duration::from_millis(5));
    }
    // Submitted mid-drain: this small request queues behind the big
    // frame, its 100 ms deadline expires long before the writer
    // reaches it, and the abandoned frame must be skipped — the server
    // must never execute a call whose caller was told it timed out.
    let third_error = super::timed_request(
        transport.as_ref(),
        "tools/call",
        json!({ "name": "t", "arguments": {} }),
        100.0,
        &canceled,
    );
    assert_eq!(third_error, Err(ProtocolError::Timeout));
    // Release the server and let the big frame complete; the writer
    // drains the canceled small job without writing it.
    std::fs::write(&release, b"release").expect("release file writable");
    let big_result = big
        .join()
        .expect("the big frame thread joins")
        .unwrap_or_else(|error| panic!("the big frame must land: {error}"));
    assert_eq!(big_result["content"][0]["text"], json!("executed"));
    transport.close();
    let received = std::fs::read_to_string(&marker).unwrap_or_default();
    let landed = received
        .lines()
        .filter(|line| line.contains("\"method\":\"tools/call\""))
        .count();
    assert_eq!(
        landed, 2,
        "the abandoned frame must never reach the server (first + big only): {received:?}"
    );
    let _ = std::fs::remove_file(&marker);
    let _ = std::fs::remove_file(&release);
}

/// One protocol-level pagination walk over the mock transport: the scripted
/// `tools/list` answers a cursor sequence until it runs out.
fn page_walk(cursors: &'static [&'static str]) -> Arc<MockTransport> {
    let pages = Arc::new(AtomicUsize::new(0));
    MockTransport::new(move |method, params| {
        assert_eq!(method, "tools/list", "only the paginated verb is walked");
        let index = pages.fetch_add(1, Ordering::SeqCst);
        // The cursor sequence drives termination: every page names the next
        // one, and the last page omits `nextCursor`.
        let reply = cursors.get(index).map_or_else(
            || json!({ "tools": [{ "name": format!("t{index}") }] }),
            |next| {
                assert_eq!(
                    params.get("cursor").and_then(Value::as_str),
                    (index > 0).then(|| cursors[index - 1]),
                    "page {index} must carry the previous page's cursor"
                );
                json!({ "tools": [{ "name": format!("t{index}") }], "nextCursor": next })
            },
        );
        Ok(reply)
    })
}

#[test]
fn a_pagination_walk_stops_at_the_repeated_cursor() {
    // The SDK ends a walk when a page repeats the cursor it was asked for:
    // the next page would be identical. A server that keeps emitting the
    // same cursor must not spin until an outer budget fires.
    let transport = page_walk(&["same", "same", "same", "same"]);
    let tools = list_tools(
        transport.as_ref(),
        5_000.0,
        &Arc::new(AtomicBool::new(false)),
    )
    .expect("a repeated cursor ends the walk, it is not an error");
    assert_eq!(tools.len(), 2, "page 1 plus the repeated page: {tools:?}");
}

#[test]
fn a_pagination_walk_is_capped_by_the_page_limit() {
    // A server that never terminates its pagination must not accumulate
    // pages without bound: the walk stops at the SDK's page cap and reports
    // the overrun instead of returning a partial list as if it were whole.
    static CURSORS: std::sync::LazyLock<Vec<String>> = std::sync::LazyLock::new(|| {
        (0..super::MAX_LIST_PAGES + 8)
            .map(|index| format!("cursor-{index}"))
            .collect()
    });
    let pages = Arc::new(AtomicUsize::new(0));
    let counted = Arc::clone(&pages);
    let transport = MockTransport::new(move |method, params| {
        assert_eq!(method, "tools/list");
        let index = counted.fetch_add(1, Ordering::SeqCst);
        let next = CURSORS
            .get(index)
            .cloned()
            .unwrap_or_else(|| format!("overflow-{index}"));
        assert_eq!(
            params.get("cursor").and_then(Value::as_str),
            (index > 0).then(|| CURSORS[index - 1].as_str()),
            "each page carries the cursor the previous page issued"
        );
        Ok(json!({ "tools": [], "nextCursor": next }))
    });
    let error = list_tools(
        transport.as_ref(),
        5_000.0,
        &Arc::new(AtomicBool::new(false)),
    )
    .expect_err("a non-terminating walk is a failure, not an empty list");
    let text = error.to_string();
    assert!(
        text.contains("exceeded 64 pages"),
        "the overrun names the cap: {text}"
    );
    assert_eq!(
        pages.load(Ordering::SeqCst),
        super::MAX_LIST_PAGES,
        "the walk stops exactly at the cap"
    );
}

#[test]
fn a_non_decimal_string_id_never_shadows_a_numeric_request_id() {
    // The client allocates numeric ids from 1 and only increments. A
    // string id that is not the decimal echo of one maps onto a
    // fingerprint, which must stay inside its own half of the u64 space:
    // masking the hash below the space start would let a fingerprint land
    // on a live request id and steal its reply.
    for text in ["a", "srv-1", "\u{0}", &"long-string-id".repeat(8)] {
        let fingerprint = super::response_id(&json!(text)).expect("a string id maps");
        assert!(
            fingerprint >= super::STRING_ID_SPACE_START,
            "\"{text}\" fingerprinted into the numeric id range: {fingerprint}"
        );
        assert!(fingerprint >= (1 << 63), "the space start is 2^63");
    }
    // A canonical decimal echo still maps onto its own number.
    assert_eq!(super::response_id(&json!("17")), Some(17));
    assert_eq!(super::response_id(&json!(17)), Some(17));
    // A non-canonical decimal string ("017") is not an echo: it takes the
    // fingerprint space, never the live row for id 17.
    let non_canonical = super::response_id(&json!("017")).expect("a string id maps");
    assert!(
        non_canonical >= super::STRING_ID_SPACE_START,
        "a non-canonical decimal must not answer the numeric row"
    );
}
