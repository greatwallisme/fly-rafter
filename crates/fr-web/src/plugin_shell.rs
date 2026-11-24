// Rust guideline compliant 2026-11-23
//! The C-ABI dylib plugin shell for `fr-web`.
//!
//! The fr-web artifact surface, three provide faces on one artifact:
//!
//! - `web-startup` (the first provide, the host's entry facts relay target —
//!   the headless precedent),
//! - `webServer` (the httpd carrier control face: bind, register, serve),
//! - `webApp` (the runtime glue face; the URL line and browser open land with
//!   the runtime slice).
//!
//! The connection service is consumed lazily at activation time, so the
//! descriptor carries no static edge back to `fr-web-connection` (the W0
//! assembly probe pins the cycle-free wiring).

use dougong_abi::{
    ABI_VERSION, HostExports, PluginExports, STATUS_CAPACITY, STATUS_FAILED, STATUS_OK, write_out,
};
use serde::Deserialize;
use serde_json::{Value, json};
use std::sync::Mutex;

use crate::endpoints::Caller;
use crate::http::listener::{Listener, LoopLimits};
use crate::routes::{
    BodyMode, Endpoint, IndexTap, InjectionContributor, Route, RouteKind, RouteTables, UpgradeRoute,
};

/// The dylib artifact's plugin name.
pub const PLUGIN_NAME: &str = "fr-web";

/// Every service this artifact provides.
pub const PROVIDED_SERVICES: &[&str] = &["web-startup", "webServer", "webApp"];

/// Every service this artifact injects (descriptor static edges).
pub const INJECTED_SERVICES: &[&str] = &[];

/// Method selector: face metadata echo.
pub const METHOD_DESCRIBE: u32 = 0;

/// Method selector: adopt the boot-window facts relay (the host's one call
/// into the entry service; headless precedent).
pub const METHOD_ADOPT_FACTS: u32 = 2;

/// Method selector (`webServer`): bind the listener and start serving.
pub const METHOD_LISTEN: u32 = 10;
/// Method selector (`webServer`): the bound port, origin, and protocol.
pub const METHOD_INFO: u32 = 11;
/// Method selector (`webServer`): the read-only route-table snapshot.
pub const METHOD_ROUTE_SNAPSHOT: u32 = fr_wire::services::web_server::METHOD_ROUTE_SNAPSHOT;
/// Method selector (`webServer`): register one named route.
pub const METHOD_REGISTER_ROUTE: u32 = fr_wire::services::web_server::METHOD_REGISTER_ROUTE;
/// Method selector (`webServer`): register one exact-path upgrade route.
pub const METHOD_REGISTER_UPGRADE: u32 = fr_wire::services::web_server::METHOD_REGISTER_UPGRADE;
/// Method selector (`webServer`): claim the fallback seat.
pub const METHOD_CLAIM_FALLBACK: u32 = fr_wire::services::web_server::METHOD_CLAIM_FALLBACK;
/// Method selector (`webServer`): release the fallback seat.
pub const METHOD_RELEASE_FALLBACK: u32 = fr_wire::services::web_server::METHOD_RELEASE_FALLBACK;
/// Method selector (`webServer`): append one index contributor.
pub const METHOD_ADD_CONTRIBUTOR: u32 = fr_wire::services::web_server::METHOD_ADD_CONTRIBUTOR;
/// Method selector (`webServer`): append one raw index tap.
pub const METHOD_ADD_TAP: u32 = fr_wire::services::web_server::METHOD_ADD_TAP;
/// Method selector (`webServer`): render one index body (the structured rows
/// and taps, without the static base tag).
pub const METHOD_RENDER_INDEX: u32 = fr_wire::services::web_server::METHOD_RENDER_INDEX;
/// Method selector (`webServer`): stop the listener (idempotent).
pub const METHOD_STOP: u32 = 20;

/// The one listener the shell owns (W1-a serves one bind per activation).
#[derive(Debug, Default)]
struct ListenerSlot {
    listener: Option<Listener>,
    tables: Option<std::sync::Arc<RouteTables>>,
}

/// The static descriptor the loader consumes.
fn descriptor_json() -> String {
    json!({
        "name": PLUGIN_NAME,
        "version": env!("CARGO_PKG_VERSION"),
        "provide": PROVIDED_SERVICES,
        "inject": INJECTED_SERVICES,
        "listen": {},
    })
    .to_string()
}

/// The shell state: the adopted boot facts, the host link, and the listener.
#[derive(Debug)]
pub struct ShellState {
    /// One copied host vtable (the endpoint caller rides it).
    pub host: Option<HostExports>,
    /// The boot-window facts snapshot (argv + model facts + declared row
    /// config), adopted once.
    facts: Mutex<Option<Value>>,
    /// The listener slot.
    listener: Mutex<ListenerSlot>,
    /// The declared row config captured at setup (the attach reads the
    /// listener scheme and surface from it before any facts relay).
    setup_config: Value,
    /// The connection link built at attach (installed into a later-bound
    /// listener, and consulted per request when one exists).
    connection: Mutex<Option<std::sync::Arc<crate::connection_link::ConnectionLink>>>,
}

impl ShellState {
    /// An empty shell: no facts relayed yet (the pre-relay arm).
    #[must_use]
    #[expect(
        clippy::missing_const_for_fn,
        reason = "the constructor stores a null config Value and a Mutex; keeping it                   non-const matches the other shells and the config-carrying sibling"
    )]
    pub fn new(host: Option<HostExports>) -> Self {
        Self {
            host,
            facts: Mutex::new(None),
            listener: Mutex::new(ListenerSlot {
                listener: None,
                tables: None,
            }),
            setup_config: Value::Null,
            connection: Mutex::new(None),
        }
    }

    /// An empty shell carrying the declared row config (the setup capture).
    #[must_use]
    pub fn with_config(host: Option<HostExports>, setup_config: Value) -> Self {
        let mut state = Self::new(host);
        state.setup_config = setup_config;
        state
    }

    /// Stores the facts snapshot (wholesale replace, the adopt semantics).
    ///
    /// # Errors
    ///
    /// Surfaces the lock-poison error text; the Result keeps the dispatch
    /// face total.
    pub fn adopt(&self, facts: &Value) -> Result<(), String> {
        match self.facts.lock() {
            Ok(mut slot) => {
                *slot = Some(facts.clone());
                Ok(())
            }
            Err(error) => Err(format!("{PLUGIN_NAME} facts mutex poisoned: {error}")),
        }
    }

    /// The adopted facts snapshot.
    ///
    /// # Errors
    ///
    /// Surfaces the lock-poison error text.
    pub fn facts_snapshot(&self) -> Result<Option<Value>, String> {
        match self.facts.lock() {
            Ok(slot) => Ok(slot.clone()),
            Err(error) => Err(format!("{PLUGIN_NAME} facts mutex poisoned: {error}")),
        }
    }

    /// The listener slot guard.
    fn slot(&self) -> std::sync::MutexGuard<'_, ListenerSlot> {
        self.listener
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    /// Emits one host event through the copied vtable (the attach signal).
    ///
    /// # Errors
    ///
    /// A missing vtable or a refused emit fails (the attach is mandatory: a
    /// silently un-emitted attach would leave the /api face ungranted).
    fn emit(&self, event: &str, payload: &Value) -> Result<(), String> {
        let host = self.host.ok_or("fr-web emit: no host vtable copied")?;
        let body = serde_json::to_vec(payload).map_err(|error| error.to_string())?;
        // SAFETY: the copied vtable is live until teardown; both buffers are
        // read-only for the call.
        let status = unsafe {
            (host.emit)(
                host.host_handle,
                event.as_ptr(),
                event.len(),
                body.as_ptr(),
                body.len(),
            )
        };
        if status == STATUS_OK {
            Ok(())
        } else {
            Err(format!(
                "fr-web emit {event} failed with host status {status}"
            ))
        }
    }

    /// Grants the `webServer` face to the two artifacts that register routes on
    /// this owner at activation time (the W1-d exact routes and the W2-a `/api`
    /// RPC seat).
    ///
    /// The grant is the sanctioned narrow capability (dougong D31): a consumer
    /// row carries no static `webServer` inject edge, so without this grant its
    /// `register-route` call is refused `undeclared_dependency`. The grant must
    /// precede the attach emit, because the listeners run inside `emit`.
    ///
    /// # Errors
    ///
    /// A missing vtable or a refused grant fails the activation (a silently
    /// ungranted face would leave the routes missing).
    fn grant_owner_faces(&self) -> Result<(), String> {
        let host = self.host.ok_or("fr-web grant: no host vtable copied")?;
        // The grant target is a *service name* (dougong resolves it to the
        // committed provider activation), not a plugin row id.
        for target in [
            fr_wire::services::web_api::SERVICE_NAME,
            fr_wire::services::typert_gateway::SERVICE_NAME,
        ] {
            let granted = fr_wire::services::web_server::SERVICE_NAME;
            // SAFETY: the copied vtable is live until teardown; both names are
            // read-only for the call.
            let status = unsafe {
                (host.grant)(
                    host.host_handle,
                    target.as_ptr(),
                    target.len(),
                    granted.as_ptr(),
                    granted.len(),
                )
            };
            if status != STATUS_OK {
                return Err(format!(
                    "grant {granted} to {target} failed with host status {status}"
                ));
            }
        }
        Ok(())
    }

    /// Builds the attach payload from the captured setup config: the listener
    /// scheme, the bind IP literal, the advertised surface root, and the row
    /// config the connection row reads.
    ///
    /// # Errors
    ///
    /// Surfaces a malformed setup config (the listen face reports the same
    /// refusal).
    fn attach_payload(&self) -> Value {
        let section = crate::config::row_section(&self.setup_config).unwrap_or(&Value::Null);
        let scheme = if section.get("tls").is_some_and(|tls| !tls.is_null()) {
            "https:"
        } else {
            "http:"
        };
        let bind_host = section.get("host").and_then(Value::as_str);
        let surface = crate::config::parse_runtime(&self.setup_config);
        // The advertised root only when declared; otherwise the connection row
        // mints its token URL lazily once the listener origin is known.
        let surface_root = surface.public_url;
        // The connection row reads its own declared config from ITS setup
        // document (only the entry row receives the boot facts), so the attach
        // carries only the carrier-side listener facts.
        json!({
            "scheme": scheme,
            "bindHost": bind_host,
            "surface": surface_root,
        })
    }

    /// Builds the one-directional connection link and stores it once the attach
    /// has granted the endpoints. Absent a bound listener the link is stored on
    /// the shell and installed into the next listener bind.
    ///
    /// # Errors
    ///
    /// A missing vtable fails (the link needs the endpoint caller).
    fn install_connection_link(&self) -> Result<(), String> {
        let host = self.host.ok_or("fr-web attach: no host vtable copied")?;
        let caller: std::sync::Arc<dyn Caller> = std::sync::Arc::new(VtableCaller { host });
        let link = std::sync::Arc::new(crate::connection_link::ConnectionLink::new(
            caller,
            crate::connection_link::ConnectionEndpoints::wire(
                fr_wire::services::connection::SERVICE_NAME,
            ),
        ));
        *self
            .connection
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner) =
            Some(std::sync::Arc::clone(&link));
        // A listener already bound before this attach (the adopt order binds
        // first) receives the link now; the listener's shared slot reaches the
        // already-spawned workers.
        if let Some(listener) = self.slot().listener.as_mut() {
            listener.install_connection(link);
        }
        Ok(())
    }
}

/// The endpoint caller over the copied host vtable: `require` into the
/// registered endpoint, answering the reply bytes.
#[derive(Debug, Clone, Copy)]
pub struct VtableCaller {
    host: HostExports,
}

// SAFETY: the ABI vtable contract allows `require` from any plugin thread,
// concurrently, with host-side panic containment; the copy stays valid until
// this activation's `teardown` returns, and the shell joins every worker
// (which holds a copy) before then.
unsafe impl Send for VtableCaller {}
// SAFETY: sharing one copy across threads only issues concurrent vtable calls,
// which the same contract explicitly allows.
unsafe impl Sync for VtableCaller {}

impl Caller for VtableCaller {
    fn require(&self, endpoint: &Endpoint, payload: &[u8]) -> Result<Vec<u8>, String> {
        let mut cap = fr_wire::outbound::INITIAL_REPLY_CAPACITY;
        loop {
            let mut buffer = vec![0_u8; cap];
            let mut len = 0_usize;
            // SAFETY: buffers are caller-owned per the export-table contract;
            // the copied vtable is live until this activation's teardown.
            let status = unsafe {
                (self.host.require)(
                    self.host.host_handle,
                    endpoint.service.as_ptr(),
                    endpoint.service.len(),
                    endpoint.method,
                    payload.as_ptr(),
                    payload.len(),
                    buffer.as_mut_ptr(),
                    buffer.len(),
                    &raw mut len,
                )
            };
            if status == dougong_abi::STATUS_CAPACITY {
                if cap >= fr_wire::outbound::MAX_REPLY_CAPACITY {
                    return Err(format!(
                        "endpoint {}#{} reply exceeds the {} byte ceiling",
                        endpoint.service,
                        endpoint.method,
                        fr_wire::outbound::MAX_REPLY_CAPACITY
                    ));
                }
                cap = cap.saturating_mul(2);
                continue;
            }
            buffer.truncate(len);
            if status == STATUS_OK {
                return Ok(buffer);
            }
            return Err(String::from_utf8_lossy(&buffer).into_owned());
        }
    }
}

/// One route registration payload.
#[derive(Debug, Deserialize)]
struct RouteRequest {
    kind: String,
    path: String,
    handler: Endpoint,
    /// The `buffered`/`streaming` body-mode declaration (defaults to
    /// `buffered`, appendix v3 §4.4).
    #[serde(default, rename = "bodyMode")]
    body_mode: Option<String>,
}

impl RouteRequest {
    /// The declared body mode, or the `buffered` default.
    fn body_mode(&self) -> Result<BodyMode, String> {
        match self.body_mode.as_deref() {
            None | Some("buffered") => Ok(BodyMode::Buffered),
            Some("streaming") => Ok(BodyMode::Streaming),
            Some(other) => Err(format!("unknown body-mode {other:?} (buffered|streaming)")),
        }
    }
}

/// One upgrade registration payload.
#[derive(Debug, Deserialize)]
struct UpgradeRequest {
    path: String,
    handler: Endpoint,
}

fn parse_kind(kind: &str) -> Result<RouteKind, String> {
    match kind {
        "exact" => Ok(RouteKind::Exact),
        "prefix" => Ok(RouteKind::Prefix),
        other => Err(format!("unknown route kind {other:?} (exact|prefix)")),
    }
}

fn decode<T: serde::de::DeserializeOwned>(payload: &[u8]) -> Result<T, String> {
    serde_json::from_slice(payload).map_err(|error| format!("payload decode: {error}"))
}

/// Dispatches one inbound method call.
///
/// # Errors
///
/// Returns the failure the host surfaces as `STATUS_FAILED`.
pub fn dispatch(state: &ShellState, method: u32, payload: &[u8]) -> Result<Vec<u8>, String> {
    match method {
        METHOD_DESCRIBE => describe(),
        METHOD_ADOPT_FACTS => adopt(state, payload),
        METHOD_LISTEN => listen(state, payload),
        METHOD_INFO => info(state),
        METHOD_STOP => stop(state),
        METHOD_ROUTE_SNAPSHOT => route_snapshot(state),
        METHOD_REGISTER_ROUTE
        | METHOD_REGISTER_UPGRADE
        | METHOD_CLAIM_FALLBACK
        | METHOD_RELEASE_FALLBACK
        | METHOD_ADD_CONTRIBUTOR
        | METHOD_ADD_TAP
        | METHOD_RENDER_INDEX => registration(state, method, payload),
        other => Err(format!("unknown {PLUGIN_NAME} method {other}")),
    }
}

fn describe() -> Result<Vec<u8>, String> {
    serde_json::to_vec(&json!({
        "name": PLUGIN_NAME,
        "service": PROVIDED_SERVICES.first().copied().unwrap_or_default(),
        "abiVersion": ABI_VERSION,
    }))
    .map_err(|error| format!("describe encode: {error}"))
}

fn adopt(state: &ShellState, payload: &[u8]) -> Result<Vec<u8>, String> {
    let facts: Value = decode(payload)?;
    state.adopt(&facts)?;
    // The whole tree is joined and re-armed here (the host relays facts only
    // after `join_tree` + `rearm_parked`): this is the entry's one serving
    // moment, so the carrier self-binds its listener from the setup config
    // (nobody calls an explicit `listen`; the W1-a tests keep that face for
    // scripted bindings). A bind failure is fatal here — the Web entry cannot
    // serve without its listener.
    // The self-drive serves the real entry only: a host vtable and a declared
    // listener config mark that arm. A bare unit-test state (no vtable, null
    // config) records the facts and stops — the W1-a tests drive the explicit
    // `listen`/registration faces instead.
    if state.host.is_some() && crate::config::row_section(&state.setup_config).is_some() {
        // The entry's one serving moment: self-bind the listener from the setup
        // config FIRST, so the route tables exist before any consumer registers
        // a route. Binding before the attach emits lets `install_connection_link`
        // hand the link to the already-bound listener, and lets the
        // `web/api/attach` handler's `register-route` calls find the tables. A
        // bind failure is fatal — the Web entry cannot serve without its
        // listener.
        if state.slot().listener.is_none() {
            bind_listener(state, &state.setup_config)?;
        }
        // Emit the attach so the connection row grants its face to this
        // now-committed webServer owner, then build the one-directional link
        // the carrier calls per request.
        let attach = state.attach_payload();
        state.emit(fr_wire::services::WEB_ATTACH_EVENT, &attach)?;
        state.install_connection_link()?;
        // `emit` is fire-and-forget but the listener runs synchronously inside
        // it (the kernel dispatches on the emit call), so the `webServer`
        // grant must be in place BEFORE the event fires: the API row's attach
        // handler calls `webServer#register-route` and a grant that arrives
        // after the event is too late. Grant both web faces that register on
        // this owner now (the API routes and the gateway `/api` seat).
        state.grant_owner_faces()?;
        // Emit the API attach so `fr-web-api` grants its face and registers the
        // exact routes on this now-committed webServer owner (the same lazy
        // pattern; the api row carries no static webServer edge). The listener
        // is already bound, so the handler's `register-route` calls succeed.
        state.emit(fr_wire::services::WEB_API_ATTACH_EVENT, &json!({}))?;
    }
    serde_json::to_vec(&json!({ "adopted": true }))
        .map_err(|error| format!("adopt reply encode: {error}"))
}

fn listen(state: &ShellState, payload: &[u8]) -> Result<Vec<u8>, String> {
    let document: Value = decode(payload)?;
    bind_listener(state, &document)
}

/// Binds the listener from one activation document (the explicit `listen`
/// face and the self-bind at adopt both call it).
fn bind_listener(state: &ShellState, document: &Value) -> Result<Vec<u8>, String> {
    let config =
        crate::config::parse_listener(document).map_err(|error| error.message().to_owned())?;
    let runtime = crate::config::parse_runtime(document);
    let tls = match &config.tls {
        Some(paths) => Some(crate::tls::load_server_config(paths)?),
        None => None,
    };
    let dist = std::env::var_os("FR_WEB_DIST")
        .map(|path| crate::static_files::DistConfig::from_index(std::path::PathBuf::from(path)));
    let host = state.host.ok_or("fr-web listen: no host vtable copied")?;
    let caller = std::sync::Arc::new(VtableCaller { host });
    let tables = std::sync::Arc::new(RouteTables::new());
    {
        let slot = state.slot();
        if slot.listener.is_some() {
            return Err("fr-web listen: a listener is already bound".to_owned());
        }
    }
    let mut listener = Listener::bind(
        config,
        tls,
        dist,
        std::sync::Arc::clone(&tables),
        caller,
        LoopLimits::DEFAULT,
    )?;
    // An attach that already ran (facts relayed before listen) installed the
    // link; carry it into this listener so /api and the index gate are live.
    let attached_link = state
        .connection
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .clone();
    if let Some(link) = attached_link {
        listener.install_connection(link);
    }
    let origin = listener.origin().ok();
    let port = listener.port();
    let protocol = listener.protocol().to_owned();
    {
        let mut slot = state.slot();
        slot.listener = Some(listener);
        slot.tables = Some(tables);
    }
    serde_json::to_vec(&json!({
        "port": port,
        "protocol": protocol,
        "origin": origin,
        "open-browser": runtime.open_browser,
        "print-url": runtime.print_url,
        "public-url": runtime.public_url,
        "surface-context": runtime.surface_context,
    }))
    .map_err(|error| format!("listen reply encode: {error}"))
}

fn info(state: &ShellState) -> Result<Vec<u8>, String> {
    let slot = state.slot();
    let listener = slot
        .listener
        .as_ref()
        .ok_or("fr-web info: no listener is bound")?;
    let reply = json!({
        "port": listener.port(),
        "protocol": listener.protocol(),
        "origin": listener.origin().ok(),
    });
    drop(slot);
    serde_json::to_vec(&reply).map_err(|error| format!("info reply encode: {error}"))
}

/// The read-only route-table snapshot (`{exact, prefixes, upgrades}`): the W2-a
/// assembly probe reads it to prove the gateway's `/api` prefix seat landed on
/// the live table without shadowing any exact route.
fn route_snapshot(state: &ShellState) -> Result<Vec<u8>, String> {
    let snapshot = state.tables()?.snapshot();
    serde_json::to_vec(&json!({
        "exact": snapshot.exact_paths(),
        "prefixes": snapshot.prefix_paths(),
        "upgrades": snapshot.upgrade_paths(),
    }))
    .map_err(|error| format!("route snapshot reply encode: {error}"))
}

fn stop(state: &ShellState) -> Result<Vec<u8>, String> {
    {
        // Dropping the listener stops the accept loop and joins its threads
        // (the ABI v3 thread discipline) before the next bind.
        let mut slot = state.slot();
        slot.listener = None;
        slot.tables = None;
    }
    serde_json::to_vec(&json!({ "stopped": true }))
        .map_err(|error| format!("stop reply encode: {error}"))
}

/// The registration faces (routes, upgrade, fallback, contributors, taps,
/// render).
fn registration(state: &ShellState, method: u32, payload: &[u8]) -> Result<Vec<u8>, String> {
    match method {
        METHOD_REGISTER_ROUTE => {
            let request: RouteRequest = decode(payload)?;
            let kind = parse_kind(&request.kind)?;
            let body_mode = request.body_mode()?;
            state
                .tables()?
                .register(Route {
                    kind,
                    path: request.path,
                    handler: request.handler,
                    body_mode,
                })
                .map_err(|error| error.message().to_owned())?;
            encode_ok("registered")
        }
        METHOD_REGISTER_UPGRADE => {
            let request: UpgradeRequest = decode(payload)?;
            state
                .tables()?
                .register_upgrade(UpgradeRoute {
                    path: request.path,
                    handler: request.handler,
                })
                .map_err(|error| error.message().to_owned())?;
            encode_ok("registered")
        }
        METHOD_CLAIM_FALLBACK => {
            let handler: Endpoint = decode(payload)?;
            state
                .tables()?
                .claim_fallback(handler)
                .map_err(|error| error.message().to_owned())?;
            encode_ok("claimed")
        }
        METHOD_RELEASE_FALLBACK => {
            state.tables()?.release_fallback();
            encode_ok("released")
        }
        METHOD_ADD_CONTRIBUTOR => {
            let rows: Endpoint = decode(payload)?;
            state
                .tables()?
                .add_contributor(InjectionContributor { rows });
            encode_ok("added")
        }
        METHOD_ADD_TAP => {
            let transform: Endpoint = decode(payload)?;
            state.tables()?.add_tap(IndexTap { transform });
            encode_ok("added")
        }
        METHOD_RENDER_INDEX => render(state, payload),
        other => Err(format!("unknown {PLUGIN_NAME} registration method {other}")),
    }
}

fn encode_ok(field: &str) -> Result<Vec<u8>, String> {
    serde_json::to_vec(&json!({ field: true }))
        .map_err(|error| format!("registration reply encode: {error}"))
}

fn render(state: &ShellState, payload: &[u8]) -> Result<Vec<u8>, String> {
    let mut rendered: String = decode(payload)?;
    let host = state.host.ok_or("fr-web render: no host vtable copied")?;
    let caller = VtableCaller { host };
    let snapshot = state.tables()?.snapshot();
    for contributor in snapshot.contributors() {
        let rows = crate::endpoints::call_rows(&caller, &contributor.rows)?;
        rendered = crate::index_inject::render_index_injections(&rendered, &rows);
    }
    for tap in snapshot.taps() {
        rendered = crate::endpoints::call_tap(&caller, &tap.transform, &rendered)?;
    }
    serde_json::to_vec(&json!({ "html": rendered }))
        .map_err(|error| format!("render reply encode: {error}"))
}

impl ShellState {
    /// The route tables of the bound listener (the registration face).
    fn tables(&self) -> Result<std::sync::Arc<RouteTables>, String> {
        self.slot()
            .tables
            .clone()
            .ok_or_else(|| "fr-web: no listener is bound".to_owned())
    }
}

unsafe extern "C" fn plugin_name(out: *mut u8, cap: usize, len: *mut usize) -> i32 {
    // SAFETY: the host guarantees a `cap`-sized out-buffer and a writable
    // `len` slot (export-table contract).
    if unsafe { write_out(PLUGIN_NAME.as_bytes(), out, cap, len) } {
        STATUS_OK
    } else {
        STATUS_CAPACITY
    }
}

unsafe extern "C" fn descriptor(out: *mut u8, cap: usize, len: *mut usize) -> i32 {
    let text = descriptor_json();
    // SAFETY: same host buffer contract as `plugin_name`.
    if unsafe { write_out(text.as_bytes(), out, cap, len) } {
        STATUS_OK
    } else {
        STATUS_CAPACITY
    }
}

unsafe extern "C" fn setup(
    host: *const HostExports,
    config: *const u8,
    config_len: usize,
) -> *mut std::os::raw::c_void {
    let host = if host.is_null() {
        None
    } else {
        // SAFETY: the vtable contract guarantees validity for this call;
        // copying by value is the sanctioned pattern (dylib-plugin.md).
        Some(unsafe { *host })
    };
    // The declared row config rides the setup document (the entry facts doc
    // carries it under `entryConfig`); capture it so the self-bind at adopt
    // reads the listener keys without any host-driven `listen` call.
    let setup_config = if config.is_null() || config_len == 0 {
        Value::Null
    } else {
        // SAFETY: the loader-owned config buffer is valid for `setup`.
        let bytes = unsafe { std::slice::from_raw_parts(config, config_len) };
        serde_json::from_slice(bytes).unwrap_or(Value::Null)
    };
    Box::into_raw(Box::new(ShellState::with_config(host, setup_config))).cast::<std::ffi::c_void>()
}

unsafe extern "C" fn call(
    handle: *mut std::os::raw::c_void,
    method: u32,
    in_data: *const u8,
    in_len: usize,
    out: *mut u8,
    cap: usize,
    out_len: *mut usize,
) -> i32 {
    if handle.is_null() {
        return STATUS_FAILED;
    }
    // The host contract delivers `in_data` valid for `in_len` readable
    // bytes; an empty payload arrives as null/0.
    let payload: &[u8] = if in_len == 0 || in_data.is_null() {
        &[]
    } else {
        // SAFETY: `in_len` is nonzero and `in_data` non-null here, valid
        // for `in_len` readable bytes per the host contract.
        unsafe { std::slice::from_raw_parts(in_data, in_len) }
    };
    // SAFETY: the handle was produced by `setup` and is valid until the
    // matching `teardown`; the host serializes calls per the export-table
    // contract.
    let state = unsafe { &*(handle.cast::<ShellState>()) };
    let reply = match dispatch(state, method, payload) {
        Ok(reply) => reply,
        Err(text) => {
            let body = json!({ "error": text }).to_string();
            // SAFETY: host buffer contract.
            let _ = unsafe { write_out(body.as_bytes(), out, cap, out_len) };
            return STATUS_FAILED;
        }
    };
    // SAFETY: host buffer contract.
    if unsafe { write_out(&reply, out, cap, out_len) } {
        STATUS_OK
    } else {
        STATUS_CAPACITY
    }
}

const unsafe extern "C" fn on_event(
    _handle: *mut std::os::raw::c_void,
    _event: u32,
    _mode: u32,
    _in_data: *const u8,
    _in_len: usize,
    _next_available: u32,
    _out: *mut u8,
    _cap: usize,
    _out_len: *mut usize,
) -> i32 {
    // No listeners are declared (the registration face replaces the emit).
    STATUS_FAILED
}

const unsafe extern "C" fn on_next(
    _handle: *mut std::os::raw::c_void,
    _event: u32,
    _chain_status: i32,
    _data: *const u8,
    _len: usize,
    _out: *mut u8,
    _cap: usize,
    _out_len: *mut usize,
) -> i32 {
    STATUS_FAILED
}

unsafe extern "C" fn teardown(handle: *mut std::os::raw::c_void) {
    if handle.is_null() {
        return;
    }
    // SAFETY: the handle was produced by `setup` and torn down exactly once.
    // Dropping the state drops any listener, which stops the accept loop and
    // joins its threads (the ABI v3 thread discipline) before the state (and
    // the copied vtable) is released.
    drop(unsafe { Box::from_raw(handle.cast::<ShellState>()) });
}

/// Export table for the `fr-web` dylib artifact.
#[unsafe(no_mangle)]
pub static DOUGONG_PLUGIN_EXPORTS: PluginExports = PluginExports {
    abi_version: ABI_VERSION,
    name: plugin_name,
    descriptor,
    setup,
    call,
    on_event,
    on_next,
    teardown,
};

#[cfg(test)]
mod tests {
    use super::{
        METHOD_ADOPT_FACTS, METHOD_CLAIM_FALLBACK, METHOD_LISTEN, METHOD_REGISTER_ROUTE,
        METHOD_STOP, PLUGIN_NAME, PROVIDED_SERVICES, ShellState, descriptor_json, dispatch,
    };

    fn bare_state() -> ShellState {
        ShellState::new(None)
    }

    #[test]
    fn descriptor_declares_the_w0_row_shape() {
        let value: serde_json::Value =
            serde_json::from_str(&descriptor_json()).expect("descriptor is JSON");
        assert_eq!(value["name"], PLUGIN_NAME);
        assert_eq!(value["provide"], serde_json::json!(PROVIDED_SERVICES));
    }

    #[test]
    fn the_web_owner_grants_the_server_face_to_its_route_owners() {
        // The W2-a assembly fix: the owner must grant `webServer` to the two
        // rows that register routes on it. A consumer row carries no static
        // `webServer` inject edge, so without this grant its `register-route`
        // is refused `undeclared_dependency` on the real host (the bug the
        // e2e probe caught).
        use std::os::raw::c_void;
        use std::sync::Mutex;

        static GRANTS: Mutex<Vec<(String, String)>> = Mutex::new(Vec::new());
        unsafe extern "C" fn grant(
            _host: *mut c_void,
            target: *const u8,
            target_len: usize,
            granted: *const u8,
            granted_len: usize,
        ) -> i32 {
            // SAFETY: the host passes valid byte buffers for their lengths.
            let target = unsafe {
                std::str::from_utf8_unchecked(std::slice::from_raw_parts(target, target_len))
            };
            // SAFETY: same contract as the target slice.
            let granted = unsafe {
                std::str::from_utf8_unchecked(std::slice::from_raw_parts(granted, granted_len))
            };
            GRANTS
                .lock()
                .expect("lock")
                .push((target.to_owned(), granted.to_owned()));
            dougong_abi::STATUS_OK
        }
        GRANTS.lock().expect("lock").clear();
        let host = dougong_abi::HostExports {
            host_handle: std::ptr::null_mut(),
            grant,
            ..fr_wire::vtable::inert_host_exports()
        };
        let state = ShellState::new(Some(host));
        state.grant_owner_faces().expect("grants succeed");
        let grants = GRANTS.lock().expect("lock").clone();
        for target in ["webApi", "typertGateway"] {
            assert!(
                grants.iter().any(|(t, g)| t == target && g == "webServer"),
                "webServer must be granted to {target}: {grants:?}"
            );
        }
    }

    #[test]
    fn describe_reports_the_first_provided_service() {
        let reply = dispatch(&bare_state(), 0, b"").expect("describe succeeds");
        let value: serde_json::Value = serde_json::from_slice(&reply).expect("describe is JSON");
        assert_eq!(value["name"], PLUGIN_NAME);
        assert_eq!(value["service"], PROVIDED_SERVICES[0]);
    }

    #[test]
    fn unknown_methods_fail_loud() {
        let error = dispatch(&bare_state(), 99, b"").expect_err("unknown method fails");
        assert!(error.contains("unknown"), "{error}");
    }

    #[test]
    fn adopting_facts_then_reading_them_round_trips() {
        let state = bare_state();
        let payload = br#"{"app":{"argv":["--help"]}}"#;
        dispatch(&state, METHOD_ADOPT_FACTS, payload).expect("adopt");
        let facts = state.facts_snapshot().expect("facts").expect("adopted");
        assert_eq!(facts["app"]["argv"][0], "--help");
    }

    #[test]
    fn listen_without_a_host_vtable_or_a_wildcard_refuses() {
        // No vtable copied: listen cannot reach endpoints.
        let state = bare_state();
        let payload = br#"{"host":"127.0.0.1","port":0}"#;
        let error = dispatch(&state, METHOD_LISTEN, payload).expect_err("no vtable");
        assert!(error.contains("no host vtable"), "{error}");

        // A wildcard host refuses before any bind.
        let error = dispatch(&state, METHOD_LISTEN, br#"{"host":"0.0.0.0","port":0}"#)
            .expect_err("wildcard");
        assert!(error.contains("unspecified"), "{error}");
    }

    #[test]
    fn registration_requires_a_bound_listener() {
        let state = bare_state();
        let payload = br#"{"kind":"exact","path":"/x","handler":{"service":"s","method":1}}"#;
        let error = dispatch(&state, METHOD_REGISTER_ROUTE, payload).expect_err("no listener");
        assert!(error.contains("no listener is bound"), "{error}");
        let error = dispatch(
            &state,
            METHOD_CLAIM_FALLBACK,
            br#"{"service":"s","method":1}"#,
        )
        .expect_err("no listener");
        assert!(error.contains("no listener is bound"), "{error}");
        let reply = dispatch(&state, METHOD_STOP, b"").expect("stop is idempotent");
        let value: serde_json::Value = serde_json::from_slice(&reply).expect("stop reply");
        assert_eq!(value["stopped"], true);
    }

    #[test]
    fn route_kind_parsing_is_closed() {
        super::parse_kind("exact").expect("exact parses");
        super::parse_kind("prefix").expect("prefix parses");
        super::parse_kind("other").expect_err("an unknown kind refuses");
    }
}
