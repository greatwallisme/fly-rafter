// Rust guideline compliant 2026-11-23
//! The blocking listener: accept thread, per-connection worker threads,
//! keep-alive dispatch, upgrades, and teardown (appendix v3 §3).
//!
//! The listener knows no harness concepts. It binds one concrete address,
//! reads heads and bodies under explicit budgets, dispatches through the route
//! tables, and answers each request through its registered endpoint (reached
//! via [`Caller`]). A failure inside one request answers 400 and never ends
//! the process; teardown stops accepting, destroys every tracked connection
//! (plain, TLS-handshaking, and upgraded), and joins its threads before
//! returning (the ABI v3 thread discipline).

use std::io::Write;
use std::net::{SocketAddr, TcpListener, TcpStream};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use base64::Engine as _;

use super::body::{BodyLimits, read_body};
use super::head::{Head, HeadLimits, HeadRead, decode_path, read_head, split_target};
use super::response::{Response, write_response};
use crate::config::ListenerConfig;
use crate::documents::RouteRequest;
use crate::endpoints::{Caller, authorize_index, call_route, call_rows, call_tap};
use crate::gzip::GzipConfig;
use crate::index_inject::render_index_injections;
use crate::routes::RouteTables;
use crate::static_files::{DistConfig, StaticFailure, insert_base_href, serve_static};
use crate::stream::Stream;

/// The per-connection request loop budgets.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LoopLimits {
    /// The head-read budget.
    pub head: HeadLimits,
    /// The body-read budget.
    pub body: BodyLimits,
    /// The idle timeout between keep-alive requests and the body-read budget.
    pub keep_alive: Duration,
    /// The TLS handshake budget.
    pub tls_handshake: Duration,
}

impl LoopLimits {
    /// The defaults.
    pub const DEFAULT: Self = Self {
        head: HeadLimits::DEFAULT,
        body: BodyLimits::DEFAULT,
        keep_alive: Duration::from_secs(10),
        tls_handshake: Duration::from_secs(10),
    };
}

/// What one route dispatch produced.
enum Dispatch {
    /// A response to write.
    Reply(Response),
    /// The connection was upgraded (or destroyed); the worker is done.
    Detached,
}

/// The diagnostic sink one listener reports through (the fail-loud face).
///
/// The default writes one stderr line per event; a test injects a recording
/// sink so "the failure warns and never writes stdout" is a mechanical
/// assertion rather than a captured-process check.
pub trait Diagnostics: Send + Sync {
    /// Emits one diagnostic line.
    fn line(&self, text: &str);
}

/// The default sink: one line on stderr.
#[derive(Debug, Default)]
pub struct StderrDiagnostics;

impl Diagnostics for StderrDiagnostics {
    fn line(&self, text: &str) {
        let _ = writeln!(std::io::stderr(), "{text}");
    }
}

/// The shared state one listener threads into every worker.
#[derive(Clone)]
struct Shared {
    tables: Arc<RouteTables>,
    caller: Arc<dyn Caller>,
    config: ListenerConfig,
    dist: Option<DistConfig>,
    limits: LoopLimits,
    tls: Option<Arc<rustls::ServerConfig>>,
    active: Arc<AtomicUsize>,
    diagnostics: Arc<dyn Diagnostics>,
}

impl std::fmt::Debug for Shared {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Shared")
            .field("config", &self.config)
            .field("dist", &self.dist)
            .field("limits", &self.limits)
            .field("tls", &self.tls.is_some())
            .field("diagnostics", &"<sink>")
            .finish_non_exhaustive()
    }
}

/// One live listener.
#[derive(Debug)]
pub struct Listener {
    local_addr: SocketAddr,
    shared: Shared,
    stop: Arc<AtomicBool>,
    connections: Arc<Mutex<Vec<TcpStream>>>,
    workers: Arc<Mutex<Vec<std::thread::JoinHandle<()>>>>,
    accept_thread: Option<std::thread::JoinHandle<()>>,
}

impl Listener {
    /// Binds one listener and starts accepting.
    ///
    /// The TLS material must already be loaded (or absent for plain HTTP);
    /// `dist` is the static seat's anchor when the composition serves files.
    ///
    /// # Errors
    ///
    /// A bind failure (the address in use, an unreachable interface) surfaces
    /// the io diagnostic; the caller fails the activation.
    pub fn bind(
        config: ListenerConfig,
        tls: Option<Arc<rustls::ServerConfig>>,
        dist: Option<DistConfig>,
        tables: Arc<RouteTables>,
        caller: Arc<dyn Caller>,
        limits: LoopLimits,
    ) -> Result<Self, String> {
        Self::bind_with_diagnostics(
            config,
            tls,
            dist,
            tables,
            caller,
            limits,
            Arc::new(StderrDiagnostics),
        )
    }

    /// Binds one listener with an injected diagnostic sink (the test face of
    /// [`Listener::bind`]).
    ///
    /// # Errors
    ///
    /// The same refusals as [`Listener::bind`].
    pub fn bind_with_diagnostics(
        config: ListenerConfig,
        tls: Option<Arc<rustls::ServerConfig>>,
        dist: Option<DistConfig>,
        tables: Arc<RouteTables>,
        caller: Arc<dyn Caller>,
        limits: LoopLimits,
        diagnostics: Arc<dyn Diagnostics>,
    ) -> Result<Self, String> {
        let address = SocketAddr::new(config.address.ip(), config.port);
        let listener = TcpListener::bind(address)
            .map_err(|error| format!("webserver: cannot bind {address}: {error}"))?;
        let local_addr = listener
            .local_addr()
            .map_err(|error| format!("webserver: cannot read the bound address: {error}"))?;
        listener
            .set_nonblocking(true)
            .map_err(|error| format!("webserver: cannot configure the listener: {error}"))?;
        let stop = Arc::new(AtomicBool::new(false));
        let connections = Arc::new(Mutex::new(Vec::new()));
        let workers: Arc<Mutex<Vec<std::thread::JoinHandle<()>>>> =
            Arc::new(Mutex::new(Vec::new()));
        let shared = Shared {
            tables,
            caller,
            config,
            dist,
            limits,
            tls,
            active: Arc::new(AtomicUsize::new(0)),
            diagnostics,
        };
        let accept_thread = spawn_accept_loop(
            listener,
            Arc::clone(&stop),
            Arc::clone(&connections),
            Arc::clone(&workers),
            shared.clone(),
        )?;
        Ok(Self {
            local_addr,
            shared,
            stop,
            connections,
            workers,
            accept_thread: Some(accept_thread),
        })
    }

    /// The listening port (the OS-assigned value when configured 0).
    #[must_use]
    pub const fn port(&self) -> u16 {
        self.local_addr.port()
    }

    /// The bind address the listener accepted.
    #[must_use]
    pub fn host(&self) -> &str {
        &self.shared.config.host
    }

    /// The protocol the listener speaks, from configuration only (never a
    /// socket or a request header).
    #[must_use]
    #[expect(
        clippy::missing_const_for_fn,
        reason = "the branch reads the runtime TLS slot; a const fn cannot"
    )]
    pub fn protocol(&self) -> &'static str {
        if self.shared.tls.is_some() {
            "https://"
        } else {
            "http://"
        }
    }

    /// The origin local clients use to reach the bound listener.
    ///
    /// # Errors
    ///
    /// A bind address with no URL form refuses with the verbatim diagnostic.
    pub fn origin(&self) -> Result<String, String> {
        let scheme = if self.shared.tls.is_some() {
            "https:"
        } else {
            "http:"
        };
        crate::addr::origin_for_scheme(scheme, self.host(), self.port())
            .map_err(|error| error.message().to_owned())
    }

    /// The active-connection count (the teardown drain reads zero).
    #[must_use]
    pub fn active_connections(&self) -> usize {
        self.shared.active.load(Ordering::Acquire)
    }

    /// The route tables (the registration face).
    #[must_use]
    pub const fn tables(&self) -> &Arc<RouteTables> {
        &self.shared.tables
    }

    /// The gzip settings, when compression is enabled.
    #[must_use]
    pub const fn gzip(&self) -> Option<&GzipConfig> {
        self.shared.config.gzip.as_ref()
    }

    /// The static dist anchor, when the composition serves files.
    #[must_use]
    pub const fn dist(&self) -> Option<&DistConfig> {
        self.shared.dist.as_ref()
    }
}

impl Drop for Listener {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Release);
        // Destroy every tracked connection so blocked reads return immediately
        // (a keep-alive idle socket, a handshaking TLS socket, an upgraded one).
        for socket in self
            .connections
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .drain(..)
        {
            let _ = socket.shutdown(std::net::Shutdown::Both);
        }
        if let Some(handle) = self.accept_thread.take() {
            let _ = handle.join();
        }
        let workers = std::mem::take(
            &mut *self
                .workers
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner),
        );
        for worker in workers {
            let _ = worker.join();
        }
    }
}

/// Spawns the accept thread, which hands each connection to its own worker.
fn spawn_accept_loop(
    listener: TcpListener,
    stop: Arc<AtomicBool>,
    connections: Arc<Mutex<Vec<TcpStream>>>,
    workers: Arc<Mutex<Vec<std::thread::JoinHandle<()>>>>,
    shared: Shared,
) -> Result<std::thread::JoinHandle<()>, String> {
    std::thread::Builder::new()
        .name("fr-web:accept".to_owned())
        .spawn(move || {
            let mut next_id = 0_u64;
            while !stop.load(Ordering::Acquire) {
                match listener.accept() {
                    Ok((socket, _peer)) => {
                        let id = next_id;
                        next_id = next_id.wrapping_add(1);
                        if let Ok(tracked) = socket.try_clone() {
                            connections
                                .lock()
                                .unwrap_or_else(std::sync::PoisonError::into_inner)
                                .push(tracked);
                        }
                        let worker_shared = shared.clone();
                        let spawned = std::thread::Builder::new()
                            .name(format!("fr-web:conn-{id}"))
                            .spawn(move || serve_connection(socket, &worker_shared));
                        match spawned {
                            Ok(handle) => workers
                                .lock()
                                .unwrap_or_else(std::sync::PoisonError::into_inner)
                                .push(handle),
                            Err(error) => shared.warn(&format!(
                                "webserver: cannot spawn a connection worker: {error}"
                            )),
                        }
                    }
                    Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {
                        std::thread::sleep(Duration::from_millis(3));
                    }
                    Err(error) => {
                        // A transient accept failure (a stack hiccup, EMFILE) is
                        // not fatal: warn and keep serving until the stop flag.
                        shared.warn(&format!("webserver: accept failed: {error}"));
                        std::thread::sleep(Duration::from_millis(20));
                    }
                }
            }
        })
        .map_err(|error| format!("webserver: cannot spawn the accept thread: {error}"))
}

impl Shared {
    /// Emits one diagnostic line through the sink.
    fn warn(&self, line: &str) {
        self.diagnostics.line(line);
    }
}

/// Serves one connection: the TLS handshake (when configured), then the
/// request loop.
fn serve_connection(socket: TcpStream, shared: &Shared) {
    shared.active.fetch_add(1, Ordering::AcqRel);
    let mut stream = match &shared.tls {
        Some(server_config) => {
            match Stream::accept_tls(
                socket,
                Arc::clone(server_config),
                shared.limits.tls_handshake,
            ) {
                Ok(stream) => stream,
                Err(error) => {
                    shared.warn(&format!("webserver: tls handshake failed: {error}"));
                    shared.active.fetch_sub(1, Ordering::AcqRel);
                    return;
                }
            }
        }
        None => Stream::Plain(socket),
    };
    let mut buffer = Vec::new();
    if let Err(error) = request_loop(&mut stream, shared, &mut buffer) {
        // The per-request containment face: log the diagnostic (never leak it
        // to the peer) and close the connection.
        shared.warn(&format!("webserver: connection closed: {error}"));
    }
    stream.shutdown();
    shared.active.fetch_sub(1, Ordering::AcqRel);
}

/// The keep-alive request loop for one connection.
fn request_loop(stream: &mut Stream, shared: &Shared, buffer: &mut Vec<u8>) -> Result<(), String> {
    loop {
        stream.set_read_timeout(Some(shared.limits.keep_alive));
        let head = match read_head(stream, buffer, &shared.limits.head) {
            Ok(HeadRead::Head(head)) => head,
            Ok(HeadRead::Closed) => return Ok(()),
            Err(error) => {
                write_error(stream, error.status, shared)?;
                return Ok(());
            }
        };
        let keep_alive = head.keep_alive();
        let (pathname, query) = split_target(&head.target);
        let decoded = match decode_path(pathname) {
            Ok(path) => path,
            Err(error) => {
                write_error(stream, error.status, shared)?;
                return Ok(());
            }
        };
        let framing = match head.body_framing() {
            Ok(framing) => framing,
            Err(error) => {
                write_error(stream, error.status, shared)?;
                return Ok(());
            }
        };
        if head.expects_continue() && framing != super::head::Framing::Empty {
            stream
                .write_all(b"HTTP/1.1 100 Continue\r\n\r\n")
                .map_err(|error| format!("continue write: {error}"))?;
        }
        stream.set_read_timeout(Some(shared.limits.keep_alive));
        let body = match read_body(stream, buffer, framing, &shared.limits.body) {
            Ok(body) => body,
            Err(error) => {
                write_error(stream, error.status, shared)?;
                return Ok(());
            }
        };
        let request = RouteRequest {
            method: head.method.clone(),
            path: decoded,
            query: query.to_owned(),
            headers: head.headers.clone(),
            body: base64_encode(&body),
        };
        match dispatch(shared, &head, &request, stream) {
            Dispatch::Detached => return Ok(()),
            Dispatch::Reply(response) => {
                write_response(stream, &head, shared.config.gzip.as_ref(), response)
                    .map_err(|error| format!("response write: {error}"))?;
            }
        }
        if !keep_alive {
            return Ok(());
        }
    }
}

/// Dispatches one request: an upgrade route, a named route, or the fallback
/// seat.
fn dispatch(shared: &Shared, head: &Head, request: &RouteRequest, stream: &mut Stream) -> Dispatch {
    let snapshot = shared.tables.snapshot();
    let (pathname, _query) = split_target(&head.target);
    if head.wants_upgrade() {
        if snapshot.upgrade(pathname).is_none() {
            // An unregistered upgrade path destroys the socket (no protocol
            // owner for this path); the connection is done either way.
            let _ = write_error(stream, 404, shared);
            return Dispatch::Detached;
        }
        // W1-a owns negotiation and the frame limits; the W1-c mux protocol
        // owns the message loop after the 101. Until that slice lands the
        // socket is negotiated and closed, so a bad client never hangs.
        let _ = write_error(stream, 501, shared);
        return Dispatch::Detached;
    }
    if let Some(route) = snapshot.match_route(pathname) {
        // The per-request containment face: a handler failure (or a reply
        // document the listener cannot use) answers 400 for this request and
        // never ends the process or the keep-alive loop by itself.
        return match call_route(shared.caller.as_ref(), &route.handler, request)
            .and_then(response_from_reply)
        {
            Ok(response) => Dispatch::Reply(response),
            Err(message) => {
                shared.warn(&format!("webserver: route handler failed: {message}"));
                Dispatch::Reply(Response::status_only(400))
            }
        };
    }
    let Some(fallback) = snapshot.fallback().cloned() else {
        return Dispatch::Reply(Response::status_only(404));
    };
    if !head.method.eq_ignore_ascii_case("GET") && !head.method.eq_ignore_ascii_case("HEAD") {
        return Dispatch::Reply(Response::status_only(405));
    }
    let Some(dist) = shared.dist.as_ref() else {
        return Dispatch::Reply(Response::status_only(404));
    };
    let authorize = || authorize_index(shared.caller.as_ref(), &fallback, request);
    let render = || render_index(shared, dist, &fallback);
    match serve_static(dist, &request.path, &authorize, &render) {
        Ok(static_response) => Dispatch::Reply(Response {
            status: static_response.status,
            headers: vec![(
                "content-type".to_owned(),
                static_response.content_type.to_owned(),
            )],
            body: static_response.body,
        }),
        // A filesystem failure other than a missing target reaches the
        // per-request containment face: warn and answer 400.
        Err(StaticFailure { message }) => {
            shared.warn(&format!("webserver: static seat failed: {message}"));
            Dispatch::Reply(Response::status_only(400))
        }
    }
}

/// Renders the dist index: the raw body through the boot-ready tail, then the
/// structured contributor rows, then the raw taps, then the base tag.
fn render_index(
    shared: &Shared,
    dist: &DistConfig,
    fallback: &crate::routes::Endpoint,
) -> Result<String, StaticFailure> {
    let raw = std::fs::read_to_string(&dist.index).map_err(|error| StaticFailure {
        message: format!("index read: {error}"),
    })?;
    let snapshot = shared.tables.snapshot();
    let mut rendered = raw;
    for contributor in snapshot.contributors() {
        let rows = call_rows(shared.caller.as_ref(), &contributor.rows)
            .map_err(|message| StaticFailure { message })?;
        rendered = render_index_injections(&rendered, &rows);
    }
    for tap in snapshot.taps() {
        rendered = call_tap(shared.caller.as_ref(), &tap.transform, &rendered)
            .map_err(|message| StaticFailure { message })?;
    }
    // The fallback owner may render its own rows (the static seat's remote
    // access baseline in the dsh composition): they land after the
    // contributors. A refused fallback rows call is not fatal to the index.
    if let Ok(rows) = call_rows(shared.caller.as_ref(), fallback) {
        rendered = render_index_injections(&rendered, &rows);
    }
    Ok(insert_base_href(&rendered))
}

/// Builds one [`Response`] from a handler reply document.
fn response_from_reply(reply: crate::documents::RouteReply) -> Result<Response, String> {
    let body = base64_decode(&reply.body)?;
    Ok(Response {
        status: reply.status,
        headers: reply.headers,
        body,
    })
}

/// Writes one listener-owned error response (the per-request containment
/// answer). A refused write is the caller's close-out signal, not a second
/// failure to report.
fn write_error(stream: &mut Stream, status: u16, shared: &Shared) -> Result<(), String> {
    let synthetic = Head {
        method: "GET".to_owned(),
        target: "/".to_owned(),
        minor_version: 1,
        headers: Vec::new(),
    };
    write_response(
        stream,
        &synthetic,
        shared.config.gzip.as_ref(),
        Response::status_only(status),
    )
    .map_err(|error| format!("error response write: {error}"))
}

/// Encodes bytes as standard base64.
#[must_use]
pub fn base64_encode(bytes: &[u8]) -> String {
    base64::engine::general_purpose::STANDARD.encode(bytes)
}

/// Decodes standard base64.
///
/// # Errors
///
/// Malformed base64 refuses (a handler reply is untrusted input).
pub fn base64_decode(text: &str) -> Result<Vec<u8>, String> {
    base64::engine::general_purpose::STANDARD
        .decode(text)
        .map_err(|error| format!("base64 decode: {error}"))
}
