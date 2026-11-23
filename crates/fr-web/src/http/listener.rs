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
use crate::connection_link::{Admit, ConnectionLink, IndexAuth, now_millis, request_document};
use crate::documents::{RouteReply, RouteRequest};
use crate::endpoints::{Caller, call_route, call_rows, call_tap};
use crate::gzip::GzipConfig;
use crate::index_inject::render_index_injections;
use crate::routes::RouteTables;
use crate::static_files::{
    DistConfig, IndexVerdict, StaticFailure, insert_base_href, serve_static,
};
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
    /// The carrier's one-directional link to the `connection` service, once
    /// the attach grants it. Absent, the listener serves public assets only
    /// and the index has no auth gate. Behind a mutex so a post-bind attach
    /// reaches the already-spawned workers (the accept loop clones `Shared`).
    connection: Arc<Mutex<Option<Arc<ConnectionLink>>>>,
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
            connection: Arc::new(Mutex::new(None)),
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

    /// Installs the `connection` link (the attach face). Idempotent wholesale
    /// replace.
    pub fn install_connection(&mut self, link: Arc<ConnectionLink>) {
        *self
            .shared
            .connection
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = Some(link);
    }

    /// The installed `connection` link, if any (a live snapshot).
    #[must_use]
    pub fn connection(&self) -> Option<Arc<ConnectionLink>> {
        self.shared
            .connection
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clone()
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

    /// The current connection link snapshot (a live read: a post-bind attach
    /// reaches the already-spawned workers).
    fn connection_snapshot(&self) -> Option<Arc<ConnectionLink>> {
        self.connection
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clone()
    }
}

/// Serves one connection: the TLS handshake (when configured), then the
/// request loop.
fn serve_connection(socket: TcpStream, shared: &Shared) {
    shared.active.fetch_add(1, Ordering::AcqRel);
    let stream = match &shared.tls {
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
    let mut slot = Some(stream);
    if let Err(error) = request_loop(&mut slot, shared, &mut buffer) {
        // The per-request containment face: log the diagnostic (never leak it
        // to the peer) and close the connection.
        shared.warn(&format!("webserver: connection closed: {error}"));
    }
    // An upgrade takes the stream into its own loop; a plain close leaves it
    // here.
    if let Some(stream) = slot {
        stream.shutdown();
    }
    shared.active.fetch_sub(1, Ordering::AcqRel);
}

/// The keep-alive request loop for one connection. The stream sits in `slot`
/// so an upgrade can take it (the mux loop then owns the socket).
fn request_loop(
    slot: &mut Option<Stream>,
    shared: &Shared,
    buffer: &mut Vec<u8>,
) -> Result<(), String> {
    loop {
        let Some(stream) = slot.as_mut() else {
            return Ok(());
        };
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
        // The /api fence/auth runs BEFORE any body byte is read (appendix v3
        // §4): an unauthenticated or untrusted caller never gets its payload
        // buffered, and the buffered cap precheck answers 413 before the read.
        // The gate is expressed on the head alone (the handler body is read
        // after the admit passes). Only the /api prefix is gated here: the
        // `/connect` exchange and the index gate carry their own auth.
        if is_api_path(&decoded)
            && let Some(early) = early_api_gate(shared, &head, &decoded, query)
        {
            match early {
                Dispatch::Detached => return Ok(()),
                Dispatch::Reply(response) => {
                    write_response(stream, &head, shared.config.gzip.as_ref(), response)
                        .map_err(|error| format!("response write: {error}"))?;
                }
            }
            if !keep_alive {
                return Ok(());
            }
            continue;
        }
        stream.set_read_timeout(Some(shared.limits.keep_alive));
        // The /api bridge buffers under the connection row's cap (300 MiB by
        // default), not the W1-a route ceiling; every other seat keeps the
        // small buffered ceiling.
        let mut body_limits = shared.limits.body;
        if is_api_path(&decoded)
            && let Some(link) = shared.connection_snapshot()
            && let Ok(limits) = link.limits()
        {
            body_limits.max_bytes = limits.max_request_body_bytes;
        }
        let body = match read_body(stream, buffer, framing, &body_limits) {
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
        // `stream` is borrowed for the request read above; re-borrow it after
        // the dispatch (which may have taken it into an upgrade loop).
        let reply = dispatch(shared, &head, &request, slot);
        let Dispatch::Reply(response) = reply else {
            return Ok(());
        };
        let Some(stream) = slot.as_mut() else {
            return Ok(());
        };
        write_response(stream, &head, shared.config.gzip.as_ref(), response)
            .map_err(|error| format!("response write: {error}"))?;
        if !keep_alive {
            return Ok(());
        }
    }
}

/// Dispatches one request: an upgrade route, a named route, or the fallback
/// seat. The stream sits in `slot` so an upgrade can take it into its own loop.
fn dispatch(
    shared: &Shared,
    head: &Head,
    request: &RouteRequest,
    slot: &mut Option<Stream>,
) -> Dispatch {
    let snapshot = shared.tables.snapshot();
    let (pathname, query) = split_target(&head.target);
    if head.wants_upgrade() {
        let Some(upgrade) = snapshot.upgrade(pathname).cloned() else {
            // An unregistered upgrade path destroys the socket (no protocol
            // owner for this path); the connection is done either way.
            if let Some(stream) = slot.as_mut() {
                let _ = write_error(stream, 404, shared);
            }
            return Dispatch::Detached;
        };
        run_upgrade(shared, head, &upgrade.handler, slot);
        return Dispatch::Detached;
    }
    if slot.as_mut().is_none() {
        return Dispatch::Detached;
    }
    // The /api prefix and the /connect route admit through the connection link
    // before any dispatch (fence then auth, 403 vs 401 separated). A carrier
    // with no link serves neither.
    if shared.connection_snapshot().is_some() {
        if pathname == crate::connection_link::mux_connect_path() {
            return Dispatch::Reply(connect_route(shared, request, pathname, query));
        }
        if is_api_path(pathname) {
            return Dispatch::Reply(api_route(shared, head, request, pathname, query));
        }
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
    let authorize = || index_verdict(shared, request);
    let render = || render_index(shared, dist, &fallback);
    match serve_static(dist, &request.path, &authorize, &render) {
        Ok(static_response) => Dispatch::Reply(Response {
            status: static_response.status,
            headers: static_response.headers,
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

/// Runs one registered upgrade: the RFC6455 handshake, then the mux loop the
/// registered endpoint owns (W1-c: the remote.mux frame protocol).
///
/// The socket is handed to the upgrade owner for the rest of its life; the
/// worker returns `Detached` and never writes an HTTP response on it. Only the
/// gateway mux endpoint is wired here; any other registered handler is refused
/// `501` (an unowned protocol never hangs a client).
fn run_upgrade(
    shared: &Shared,
    head: &Head,
    handler: &crate::routes::Endpoint,
    slot: &mut Option<Stream>,
) {
    let Some(stream) = slot.as_mut() else {
        return;
    };
    let is_mux = handler.service == fr_wire::services::typert_gateway::SERVICE_NAME
        && handler.method == fr_wire::services::typert_gateway::METHOD_MUX_FRAME;
    if !is_mux {
        let _ = write_error(stream, 501, shared);
        return;
    }
    // The socket moves into the mux loop (a TLS session is single-owner, so the
    // loop takes the stream by value). The listener's tracked `TcpStream` clone
    // still observes the shutdown.
    let Some(owned) = slot.take() else {
        return;
    };
    // The heartbeat interval is the gateway row's config (read once from the
    // gateway face); an unreachable gateway falls back to the default.
    let heartbeat = crate::mux::read_heartbeat(shared.caller.as_ref());
    let end = crate::mux::run_mux(
        owned,
        head.wire.clone(),
        crate::ws::WsLimits::DEFAULT,
        shared.caller.as_ref(),
        &heartbeat,
    );
    if let crate::mux::MuxEnd::Failed(error) = end {
        shared.warn(&format!("webserver: mux connection ended: {error}"));
    }
}

/// Whether a pathname falls under the `/api` prefix (the bridge seat).
fn is_api_path(pathname: &str) -> bool {
    pathname == "/api" || pathname.starts_with("/api/")
}

/// Serves the `/connect` exchange through the connection link (`302` + cookie,
/// `400`, `401`, `403`). A carrier with no link answers `404`.
fn connect_route(shared: &Shared, request: &RouteRequest, pathname: &str, query: &str) -> Response {
    let Some(link) = shared.connection_snapshot() else {
        return Response::status_only(404);
    };
    let document = connection_document(request, pathname, query);
    match link.connect(&document) {
        Ok(reply) => response_of(reply),
        Err(message) => {
            shared.warn(&format!("webserver: connect face failed: {message}"));
            Response::status_only(401)
        }
    }
}

/// The pre-body `/api` gate: fence/auth (403/401) and the buffered-cap
/// precheck (413) run on the request head BEFORE any body byte is read. Returns
/// `Some(dispatch)` when the request is refused (the caller writes it and
/// skips the body); `None` when admitted (the caller then reads the body and
/// dispatches to `api_route`). A carrier with no connection link is not an
/// `/api` seat (the caller already checks `connection_snapshot`).
fn early_api_gate(shared: &Shared, head: &Head, pathname: &str, query: &str) -> Option<Dispatch> {
    let link = shared.connection_snapshot()?;
    let document = request_document(
        &head.method,
        pathname,
        query,
        &head.headers,
        crate::connection_link::query_token(query).as_deref(),
        now_millis(),
    );
    match link.admit(&document) {
        Ok(Admit::Forbidden) => Some(Dispatch::Reply(Response::status_only(403))),
        Ok(Admit::Unauthenticated) => Some(Dispatch::Reply(Response::status_only(401))),
        Ok(Admit::Peer(_)) => {
            if let Ok(limits) = link.limits() {
                let declared = head
                    .header("content-length")
                    .and_then(|value| value.trim().parse::<usize>().ok());
                if crate::connection_link::precheck(declared, limits.max_request_body_bytes) {
                    let mut response = Response::status_only(413);
                    response
                        .headers
                        .push(("connection".to_owned(), "close".to_owned()));
                    return Some(Dispatch::Reply(response));
                }
            }
            None
        }
        Err(message) => {
            shared.warn(&format!("webserver: admit face failed: {message}"));
            Some(Dispatch::Reply(Response::status_only(401)))
        }
    }
}

/// Admits then dispatches one `/api` request through the connection link: the
/// fence/auth run before any body read; a settled request is answered by the
/// registered `/api` route handler (the bridge). A carrier with no link
/// answers `404`.
fn api_route(
    shared: &Shared,
    _head: &Head,
    request: &RouteRequest,
    pathname: &str,
    _query: &str,
) -> Response {
    // The admit/limit gate already ran in `early_api_gate` before the body was
    // read; here the request is admitted, so the /api exact route handler
    // (W1-d) answers. An unregistered path is a 404 (never a silent pass).
    let snapshot = shared.tables.snapshot();
    let Some(route) = snapshot.match_route(pathname) else {
        return Response::status_only(404);
    };
    match call_route(shared.caller.as_ref(), &route.handler, request).and_then(response_from_reply)
    {
        Ok(response) => response,
        Err(message) => {
            shared.warn(&format!("webserver: api handler failed: {message}"));
            Response::status_only(400)
        }
    }
}

/// The connection request document for a route request (query split off the
/// pathname the listener already decoded).
fn connection_document(request: &RouteRequest, pathname: &str, query: &str) -> serde_json::Value {
    request_document(
        &request.method,
        pathname,
        query,
        &request.headers,
        crate::connection_link::query_token(query).as_deref(),
        now_millis(),
    )
}

/// The index gate: the connection link authorizes (a `303`/`401` owns the
/// response), or, with no link, the W1-a bool gate (the static seat's default).
fn index_verdict(shared: &Shared, request: &RouteRequest) -> IndexVerdict {
    let Some(link) = shared.connection_snapshot() else {
        // No connection row: the W1-a bool gate on the fallback endpoint owns
        // the index (a refused gate answers a bodiless 401).
        if let Some(fallback) = shared.tables.snapshot().fallback().cloned()
            && !crate::endpoints::authorize_index(shared.caller.as_ref(), &fallback, request)
        {
            return IndexVerdict::Respond(crate::static_files::StaticResponse::plain(401));
        }
        return IndexVerdict::Serve;
    };
    let document = connection_document(request, &request.path, &request.query);
    match link.authorize_index(&document) {
        Ok(IndexAuth::Serve) => IndexVerdict::Serve,
        Ok(IndexAuth::Respond(reply)) => match response_from_reply(reply) {
            Ok(response) => IndexVerdict::Respond(crate::static_files::StaticResponse {
                status: response.status,
                headers: response.headers,
                body: response.body,
            }),
            Err(message) => {
                shared.warn(&format!("webserver: index auth reply failed: {message}"));
                IndexVerdict::Respond(crate::static_files::StaticResponse {
                    status: 401,
                    headers: Vec::new(),
                    body: Vec::new(),
                })
            }
        },
        Err(message) => {
            shared.warn(&format!("webserver: index auth face failed: {message}"));
            IndexVerdict::Respond(crate::static_files::StaticResponse {
                status: 401,
                headers: Vec::new(),
                body: Vec::new(),
            })
        }
    }
}

/// Builds one [`Response`] from a route reply document.
fn response_of(reply: RouteReply) -> Response {
    response_from_reply(reply).unwrap_or_else(|_error| Response::status_only(400))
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
        wire: Vec::new(),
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
