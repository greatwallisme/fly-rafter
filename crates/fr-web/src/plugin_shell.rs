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
use std::io::Write as _;
use std::sync::Mutex;

use crate::endpoints::Caller;
use crate::http::listener::{Listener, LoopLimits};
use crate::routes::{
    BodyMode, Endpoint, IndexTap, InjectionContributor, Route, RouteKind, RouteTables, UpgradeRoute,
};
use crate::runtime_glue::RuntimeHost as _;

/// The dylib artifact's plugin name.
pub const PLUGIN_NAME: &str = "fr-web";

/// Every service this artifact provides.
pub const PROVIDED_SERVICES: &[&str] = &["web-startup", "webServer", "webApp"];

/// Every service this artifact injects (descriptor static edges).
///
/// Empty by design (the B-case invariant): the carrier reaches `connection`
/// only indirectly. The URL line is announced BY the connection row at attach
/// (it owns the secret, the scheme, and the surface), so fr-web never requires
/// it — a startup require from inside this entry's call frame while the
/// connection row holds its own attach frame closes a `reentrancy_cycle`
/// (measured: `44 -> 21 -> 44`).
pub const INJECTED_SERVICES: &[&str] = &[];

/// The static seat's fallback endpoint service name.
///
/// The seat lives inside this crate (the listener runs `serve_static` and
/// `render_index`), so the endpoint names a fr-web-internal face rather than a
/// cross-plugin service: the index gate reads it through the same endpoint
/// caller the built-in composition's rows use. This mirrors dsh's
/// `frontend-static` fallback registration, which passes its own handler.
pub const FRONTEND_STATIC_SERVICE: &str = "fr-web/frontend-static";
/// The static fallback seat's single method (the index gate).
///
/// The seat serves assets and the rendered index itself; the endpoint exists
/// so the tables carry a fallback owner (the gate's `allow` answer).
pub const FRONTEND_STATIC_DESCRIBE: u32 = 0;

/// The listened event id for the connection row's ready announcement.
pub const EVENT_RUNTIME_READY: u32 = 1;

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
/// The runtime-ready attachment, routed as a method after adopt commits.
pub const METHOD_API_ATTACH: u32 = fr_wire::services::web_server::METHOD_API_ATTACH;
/// The held runtime-ready publication (after API registration completes).
pub const METHOD_PUBLISH_READY: u32 = fr_wire::services::web_server::METHOD_PUBLISH_READY;
/// Method selector (`webServer`): stop the listener (idempotent).
pub const METHOD_STOP: u32 = 20;
/// Method selector (`webServer`): remove one named route.
pub const METHOD_UNREGISTER_ROUTE: u32 = fr_wire::services::web_server::METHOD_UNREGISTER_ROUTE;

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
        // The connection row announces the authenticated URL once it owns the
        // launch secret (see `WEB_RUNTIME_READY_EVENT`): the carrier prints the
        // URL line, runs the exposure warning and `FR_WEB_URL`, and hands the
        // URL to the browser. Listening (not requiring) is what keeps the two
        // activation frames from closing a reentrancy cycle.
        "listen": { fr_wire::services::WEB_RUNTIME_READY_EVENT: EVENT_RUNTIME_READY },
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
    /// The listener config with the command-line overlay applied (the dsh
    /// `!!js ctx.webStartup.host ?? '127.0.0.1'` precedence at the fr road: a
    /// flag beats the declared row value). `None` until the facts relay
    /// resolves the app argv, and for a bare unit-test state.
    effective_config: Mutex<Option<Value>>,
    /// The resolved `open-browser`/`print-url`/`public-url`/`surface-context`
    /// runtime keys after the overlay (None for a bare unit-test state).
    effective_runtime: Mutex<Option<crate::config::RuntimeConfig>>,
    /// A runtime-ready announcement received before the API face is attached.
    /// It is published only after the host completes API registration, so the
    /// URL is never printed while `/api/session/list` would answer 400.
    pending_ready: Mutex<Option<Value>>,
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
            effective_config: Mutex::new(None),
            effective_runtime: Mutex::new(None),
            pending_ready: Mutex::new(None),
        }
    }

    /// Holds one runtime-ready announcement until the API routes exist.
    fn hold_ready(&self, document: &Value) -> Result<(), String> {
        match self.pending_ready.lock() {
            Ok(mut slot) => {
                *slot = Some(document.clone());
                Ok(())
            }
            Err(error) => Err(format!(
                "{PLUGIN_NAME} pending-ready mutex poisoned: {error}"
            )),
        }
    }

    /// Publishes the held runtime-ready announcement exactly once.
    fn publish_ready(&self) -> Result<(), String> {
        let pending = match self.pending_ready.lock() {
            Ok(mut slot) => slot.take(),
            Err(error) => {
                return Err(format!(
                    "{PLUGIN_NAME} pending-ready mutex poisoned: {error}"
                ));
            }
        };
        pending.map_or(Ok(()), |document| self.announce_from_ready(&document))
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

    /// Resolves the app argv into the command-line overlay, refuses a usage
    /// error (the dsh commander refusal), and stores the listener config the
    /// carrier binds and the runtime keys the URL line reads.
    ///
    /// A `--help` request is answered by the caller (it prints the flag family
    /// and asks the host to exit 0), so this only ever stores the values arm.
    ///
    /// # Errors
    ///
    /// The verbatim usage refusal from [`crate::web_startup::parse`].
    fn apply_startup_overlay(&self) -> Result<(), String> {
        let argv = self.app_argv();
        let values = match crate::web_startup::parse(&argv)? {
            crate::web_startup::StartupOutcome::Help => {
                // The caller branches on `is_help` before reaching here; a
                // state whose argv was already classified keeps this arm total.
                return Ok(());
            }
            crate::web_startup::StartupOutcome::Values(values) => values,
        };
        let overlaid = crate::web_startup::apply_overlay(&self.setup_config, &values);
        let runtime = crate::config::parse_runtime(&overlaid);
        *self
            .effective_config
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = Some(overlaid);
        *self
            .effective_runtime
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = Some(runtime);
        Ok(())
    }

    /// Announces the ready URL the connection row handed over (the
    /// `web/runtime/ready` payload): the exposure warning, `FR_WEB_URL`, the
    /// URL line, and the browser handoff.
    ///
    /// This runs on the listener's event frame, never inside a `connection`
    /// require — that direction is what closed a reentrancy cycle. The
    /// advertised root prefers the configured `public-url` over the payload's
    /// own root (they agree unless a flag overrode the row).
    ///
    /// # Errors
    ///
    /// A malformed payload, or a refused `FR_WEB_URL` registration (a
    /// duplicate key owner). The latter is fatal on purpose: the runtime face
    /// promised the variable.
    fn announce_from_ready(&self, document: &Value) -> Result<(), String> {
        let authenticated = document
            .get("authenticatedUrl")
            .and_then(Value::as_str)
            .ok_or_else(|| "runtime-ready payload carries no authenticatedUrl".to_owned())?;
        let advertised_root = document
            .get("advertisedRoot")
            .and_then(Value::as_str)
            .unwrap_or_default();
        let runtime = self.runtime_config();
        let (protocol, bind_host, port) = {
            let slot = self.slot();
            slot.listener.as_ref().map_or_else(
                || ("http:".to_owned(), String::new(), 0u16),
                |listener| {
                    (
                        listener.protocol().to_owned(),
                        listener.host().to_owned(),
                        listener.port(),
                    )
                },
            )
        };
        let is_loopback = crate::addr::parse_ip_literal(&bind_host)
            .is_some_and(crate::addr::BindAddress::is_loopback);
        let host = crate::runtime_glue::ProcessRuntimeHost::default();
        let plan = crate::runtime_glue::plan(&crate::runtime_glue::RuntimeFacts {
            protocol: &protocol,
            bind_host: &bind_host,
            port,
            public_url: runtime.public_url.as_deref(),
            is_loopback,
            open_browser: runtime.open_browser,
            print_url: runtime.print_url,
            surface_context: runtime.surface_context,
            launched_through_ssh: host.launched_through_ssh(),
        });
        let advertised =
            crate::runtime_glue::advertised_root(runtime.public_url.as_deref(), advertised_root);
        crate::runtime_glue::apply_pre_announce(&host, &plan, &advertised)?;
        let _ = crate::runtime_glue::announce(&host, &plan, authenticated);
        Ok(())
    }

    /// The app argv from the boot facts.
    ///
    /// The host bakes this document into the entry slot's config at setup AND
    /// relays it at adopt, so both carry `app.argv`; the setup document is read
    /// first (the pre-relay arm needs the flags to classify `--help` before the
    /// adopt reply), the adopted facts second.
    fn app_argv(&self) -> Vec<String> {
        let from = |document: &Value| -> Vec<String> {
            document
                .get("app")
                .and_then(|app| app.get("argv"))
                .and_then(Value::as_array)
                .map(|argv| {
                    argv.iter()
                        .filter_map(Value::as_str)
                        .map(str::to_owned)
                        .collect()
                })
                .unwrap_or_default()
        };
        let declared = from(&self.setup_config);
        if !declared.is_empty() {
            return declared;
        }
        self.facts_snapshot()
            .ok()
            .flatten()
            .map(|facts| from(&facts))
            .unwrap_or_default()
    }

    /// The listener config document after the command-line overlay: the
    /// overlaid document when the facts relay resolved, else the declared
    /// setup config (the bare/listen-face arm).
    fn listener_document(&self) -> Value {
        self.effective_config
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clone()
            .unwrap_or_else(|| self.setup_config.clone())
    }

    /// The runtime keys after the overlay (the declared setup config when the
    /// facts relay never resolved).
    fn runtime_config(&self) -> crate::config::RuntimeConfig {
        self.effective_runtime
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clone()
            .unwrap_or_else(|| crate::config::parse_runtime(&self.setup_config))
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
    fn attach_payload(&self) -> Result<Value, String> {
        // The overlaid document: a `--public-url`/`--host` flag must reach the
        // connection row (it computes the authenticated URL from `surface`).
        let document = self.listener_document();
        let section = crate::config::row_section(&document).unwrap_or(&Value::Null);
        let scheme = if section.get("tls").is_some_and(|tls| !tls.is_null()) {
            "https:"
        } else {
            "http:"
        };
        let bind_host = section.get("host").and_then(Value::as_str);
        let runtime = self.runtime_config();
        let surface_context = runtime.surface_context;
        // The advertised root: the configured `public-url`, else the listener
        // origin (dsh `publicUrl ?? ctx.webServer.getOrigin()`). The configured
        // value goes through the same URL validation as `--public-url` before
        // it reaches the connection row / `FR_WEB_URL` (a config-file value
        // could otherwise smuggle userinfo into every model shell). Without
        // the origin fallback the connection row would have no root to
        // authenticate and the URL line would stay bare.
        let public_url = runtime
            .public_url
            .as_deref()
            .map(|raw| {
                crate::web_startup::parse_public_url(raw, "public-url")
                    .map(|url| url.normalized().to_owned())
                    .map_err(|error| format!("webserver: {error}"))
            })
            .transpose()?;
        let surface_root =
            public_url.or_else(|| self.slot().listener.as_ref().and_then(|l| l.origin().ok()));
        // The connection row reads its own declared config from ITS setup
        // document (only the entry row receives the boot facts), so the attach
        // carries only the carrier-side listener facts plus the surface
        // context switch (the FR_WEB_URL contributor gate).
        Ok(json!({
            "scheme": scheme,
            "bindHost": bind_host,
            "surface": surface_root,
            "surfaceContext": surface_context,
        }))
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
    /// Optional per-route raw body byte ceiling (fr-own extension for
    /// buffered handlers that own a configured cap).
    #[serde(default, rename = "maxBodyBytes")]
    max_body_bytes: Option<u64>,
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

    fn max_body_bytes(&self) -> Result<Option<usize>, String> {
        match self.max_body_bytes {
            None => Ok(None),
            Some(0) => Err("route maxBodyBytes must be a positive integer".to_owned()),
            Some(value) => usize::try_from(value)
                .map(Some)
                .map_err(|_error| "route maxBodyBytes exceeds the platform limit".to_owned()),
        }
    }
}

/// One route removal payload (`unregister-route`).
#[derive(Debug, Deserialize)]
struct RouteRemoval {
    kind: String,
    path: String,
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
        METHOD_API_ATTACH => {
            state.grant_owner_faces()?;
            state.emit(fr_wire::services::WEB_API_ATTACH_EVENT, &json!({}))?;
            serde_json::to_vec(&json!({ "attached": true }))
                .map_err(|error| format!("api attach reply encode: {error}"))
        }
        METHOD_PUBLISH_READY => {
            state.publish_ready()?;
            serde_json::to_vec(&json!({ "published": true }))
                .map_err(|error| format!("publish-ready reply encode: {error}"))
        }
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
        | METHOD_RENDER_INDEX
        | METHOD_UNREGISTER_ROUTE => registration(state, method, payload),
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
    // The `--help` path: print the web flag family and ask the host to exit 0
    // without binding a port (dsh provides no `webStartup` service on the help
    // path, so no server binds). This is the entry's only other serving gate.
    if state.host.is_some()
        && matches!(
            crate::web_startup::parse(&state.app_argv()),
            Ok(crate::web_startup::StartupOutcome::Help)
        )
    {
        // The help text is the entry's stdout contract (dsh's commander
        // `--help`); an explicit write keeps a closed pipe from panicking the
        // host.
        let mut out = std::io::stdout().lock();
        let _ = writeln!(out, "{}", crate::web_startup::HELP_TEXT);
        state.emit(fr_wire::services::WEB_EXIT_EVENT, &json!({ "code": 0 }))?;
        return serde_json::to_vec(&json!({ "adopted": true, "help": true }))
            .map_err(|error| format!("adopt reply encode: {error}"));
    }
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
        // Resolve the command-line overlay FIRST: the listener binds the
        // flag-beaten config, and the attach/URL line read the same document
        // (a usage refusal is fatal here — a bad flag must not half-serve).
        state.apply_startup_overlay()?;
        // The entry's one serving moment: self-bind the listener from the setup
        // config FIRST, so the route tables exist before any consumer registers
        // a route. Binding before the attach emits lets `install_connection_link`
        // hand the link to the already-bound listener, and lets the
        // `web/api/attach` handler's `register-route` calls find the tables. A
        // bind failure is fatal — the Web entry cannot serve without its
        // listener.
        if state.slot().listener.is_none() {
            let document = state.listener_document();
            bind_listener(state, &document)?;
        }
        // Emit the attach so the connection row grants its face to this
        // now-committed webServer owner, then build the one-directional link
        // the carrier calls per request.
        let attach = state.attach_payload()?;
        state.emit(fr_wire::services::WEB_ATTACH_EVENT, &attach)?;
        state.install_connection_link()?;
        // The API face is authorized and registered on runtime-ready, where
        // this owner is committed (D31 grant target lifecycle). It cannot
        // happen during adopt: at that point this own activation is inactive.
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
    // The runtime keys come from the shell's overlaid document when the facts
    // relay resolved (a listener-face bind after adopt sees the posted flags);
    // the explicit `listen` payload otherwise carries them.
    let runtime = state.runtime_config();
    let tls = match &config.tls {
        Some(paths) => Some(crate::tls::load_server_config(paths)?),
        None => None,
    };
    // The frontend dist, in precedence order: the `--dist` flag (overlaid onto
    // the row as `dist`), then `FR_WEB_DIST`, then a discovered `web/dist`. The
    // flag and env are honored verbatim; a resolved dist with no `index.html`
    // (or none at all) prints one warning so the operator never sees a silent
    // 404 at `/`.
    let dist_flag = crate::config::row_section(document)
        .and_then(|section| section.get("dist"))
        .and_then(Value::as_str);
    let resolved = crate::static_files::resolve_dist(dist_flag, std::env::var("FR_WEB_DIST").ok());
    if let Some(warning) = crate::static_files::dist_warning(resolved.as_ref()) {
        let mut err = std::io::stderr().lock();
        let _ = writeln!(err, "{warning}");
    }
    let dist = resolved.map(|(config, _origin)| config);
    let host = state.host.ok_or("fr-web listen: no host vtable copied")?;
    let caller = std::sync::Arc::new(VtableCaller { host });
    let tables = std::sync::Arc::new(RouteTables::new());
    {
        let slot = state.slot();
        if slot.listener.is_some() {
            return Err("fr-web listen: a listener is already bound".to_owned());
        }
    }
    // The static dist seat claims the fallback seat (dsh `frontend-static`
    // apply(): a composition with a dist anchor serves the built page). The
    // fallback endpoint feeds the index gate and the render rows: with no
    // connection row the W1-a bool gate on it decides (its absence would skip
    // the gate and serve unconditionally, so a dist anchor always claims it).
    if dist.is_some() {
        let fallback = Endpoint {
            service: FRONTEND_STATIC_SERVICE.to_owned(),
            method: FRONTEND_STATIC_DESCRIBE,
        };
        tables
            .claim_fallback(fallback)
            .map_err(|error| error.message().to_owned())?;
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
            let max_body_bytes = request.max_body_bytes()?;
            state
                .tables()?
                .register(Route {
                    kind,
                    path: request.path,
                    handler: request.handler,
                    body_mode,
                    max_body_bytes,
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
        METHOD_UNREGISTER_ROUTE => {
            let request: RouteRemoval = decode(payload)?;
            let kind = parse_kind(&request.kind)?;
            state.tables()?.unregister(kind, &request.path);
            encode_ok("unregistered")
        }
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

unsafe extern "C" fn on_event(
    handle: *mut std::os::raw::c_void,
    event: u32,
    _mode: u32,
    in_data: *const u8,
    in_len: usize,
    _next_available: u32,
    _out: *mut u8,
    _cap: usize,
    _out_len: *mut usize,
) -> i32 {
    if handle.is_null() {
        return STATUS_FAILED;
    }
    // SAFETY: live handle per the export-table contract.
    let state = unsafe { &*(handle.cast::<ShellState>()) };
    let payload = if in_len == 0 || in_data.is_null() {
        &[][..]
    } else {
        // SAFETY: `in_len` is nonzero and `in_data` non-null for the declared
        // length per the host contract.
        unsafe { std::slice::from_raw_parts(in_data, in_len) }
    };
    match event {
        EVENT_RUNTIME_READY => {
            let document: Value = match serde_json::from_slice(payload) {
                Ok(document) => document,
                Err(error) => {
                    eprintln!("fr-web: runtime-ready payload decode failed: {error}");
                    return STATUS_FAILED;
                }
            };
            match state.hold_ready(&document) {
                Ok(()) => STATUS_OK,
                Err(error) => {
                    // The URL line is the supervisor's readiness signal; a
                    // refused announcement reports itself and never kills the
                    // already-serving listener.
                    eprintln!("fr-web: runtime announcement failed: {error}");
                    STATUS_FAILED
                }
            }
        }
        other => {
            eprintln!("fr-web: unexpected event id {other}");
            STATUS_FAILED
        }
    }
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
        EVENT_RUNTIME_READY, METHOD_ADOPT_FACTS, METHOD_CLAIM_FALLBACK, METHOD_LISTEN,
        METHOD_REGISTER_ROUTE, METHOD_STOP, METHOD_UNREGISTER_ROUTE, PLUGIN_NAME,
        PROVIDED_SERVICES, ShellState, descriptor_json, dispatch,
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
    fn route_registration_carries_the_body_limit_and_unregisters() {
        let state = bare_state();
        let tables = std::sync::Arc::new(crate::routes::RouteTables::new());
        state.slot().tables = Some(tables);
        let payload = serde_json::json!({
            "kind": "exact",
            "path": "/hook",
            "handler": { "service": "s", "method": 1 },
            "maxBodyBytes": 2048,
        });
        dispatch(
            &state,
            METHOD_REGISTER_ROUTE,
            payload.to_string().as_bytes(),
        )
        .expect("route registers");
        let snapshot = state.tables().expect("tables").snapshot();
        assert_eq!(snapshot.max_body_bytes("/hook"), Some(2048));
        assert!(snapshot.exact_paths().iter().any(|path| path == "/hook"));
        dispatch(
            &state,
            METHOD_UNREGISTER_ROUTE,
            br#"{"kind":"exact","path":"/hook"}"#,
        )
        .expect("route unregisters");
        let snapshot = state.tables().expect("tables").snapshot();
        assert!(snapshot.match_route("/hook").is_none());
        // A zero ceiling is a registration error, not a silent clamp.
        let error = dispatch(
            &state,
            METHOD_REGISTER_ROUTE,
            br#"{"kind":"exact","path":"/hook","handler":{"service":"s","method":1},"maxBodyBytes":0}"#,
        )
        .expect_err("zero ceiling refused");
        assert!(error.contains("positive integer"), "{error}");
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
    fn the_command_line_overlay_beats_the_declared_row_config() {
        // A declared row config (the bundle's web-entry values) plus the app
        // argv the host relays: the flags must win before the listener binds.
        let declared = serde_json::json!({
            "app": { "argv": ["--host", "127.0.0.1", "--port", "0", "--no-open"] },
            "entryConfig": {
                "host": "127.0.0.1",
                "port": 3080,
                "open-browser": true,
                "print-url": true,
            },
        });
        let state = ShellState::with_config(None, declared);
        state
            .adopt(&serde_json::json!({ "app": { "argv": ["--port", "0", "--no-open"] } }))
            .expect("facts adopt");
        state.apply_startup_overlay().expect("overlay applies");
        let document = state.listener_document();
        assert_eq!(document["entryConfig"]["port"], serde_json::json!(0));
        assert_eq!(
            document["entryConfig"]["open-browser"],
            serde_json::json!(false)
        );
        // The declared host survives an unnamed flag.
        assert_eq!(
            document["entryConfig"]["host"],
            serde_json::json!("127.0.0.1")
        );
        let runtime = state.runtime_config();
        assert!(
            !runtime.open_browser,
            "the --no-open flag reaches the runtime keys"
        );
    }

    #[test]
    fn a_usage_refusal_from_the_overlay_is_fatal() {
        let declared = serde_json::json!({
            "app": { "argv": ["--host", "0.0.0.0"] },
            "entryConfig": { "host": "127.0.0.1", "port": 3080 },
        });
        let state = ShellState::with_config(None, declared);
        let error = state
            .apply_startup_overlay()
            .expect_err("a wildcard flag refuses");
        assert!(error.contains("unspecified (wildcard) address"), "{error}");
    }

    /// One recorded emit: the event name and the payload it carried.
    static EMITS: std::sync::Mutex<Vec<(String, serde_json::Value)>> =
        std::sync::Mutex::new(Vec::new());

    /// Records every `emit` call over the inert vtable (the help-path probe).
    unsafe extern "C" fn record_emit(
        _handle: *mut std::os::raw::c_void,
        event: *const u8,
        event_len: usize,
        data: *const u8,
        data_len: usize,
    ) -> i32 {
        // SAFETY: the emit contract passes readable buffers for the declared
        // lengths.
        let name = unsafe { std::slice::from_raw_parts(event, event_len) };
        let body = if data_len == 0 || data.is_null() {
            &[][..]
        } else {
            // SAFETY: same contract as the name buffer.
            unsafe { std::slice::from_raw_parts(data, data_len) }
        };
        EMITS.lock().expect("lock").push((
            String::from_utf8_lossy(name).into_owned(),
            serde_json::from_slice(body).unwrap_or(serde_json::Value::Null),
        ));
        dougong_abi::STATUS_OK
    }

    #[test]
    fn the_help_path_requests_exit_zero_without_binding() {
        EMITS.lock().expect("lock").clear();
        let host = dougong_abi::HostExports {
            host_handle: std::ptr::null_mut(),
            emit: record_emit,
            ..fr_wire::vtable::inert_host_exports()
        };
        let state = ShellState::with_config(
            Some(host),
            serde_json::json!({
                "app": { "argv": ["--help"] },
                "entryConfig": { "host": "127.0.0.1", "port": 3080 },
            }),
        );
        dispatch(
            &state,
            METHOD_ADOPT_FACTS,
            br#"{"app":{"argv":["--help"]}}"#,
        )
        .expect("help adopt succeeds");
        let emits = EMITS.lock().expect("lock").clone();
        assert!(
            emits
                .iter()
                .any(|(name, payload)| name == fr_wire::services::WEB_EXIT_EVENT
                    && payload["code"] == serde_json::json!(0)),
            "the help path must emit web/exit code 0: {emits:?}"
        );
        assert!(
            !emits
                .iter()
                .any(|(name, _)| name == fr_wire::services::WEB_ATTACH_EVENT),
            "the help path must bind nothing (no attach emit): {emits:?}"
        );
        assert!(
            state.slot().listener.is_none(),
            "the help path never binds a listener"
        );
    }

    #[test]
    fn the_descriptor_declares_the_runtime_ready_listener_and_zero_inject() {
        let value: serde_json::Value =
            serde_json::from_str(&descriptor_json()).expect("descriptor JSON");
        assert_eq!(
            value["inject"],
            serde_json::json!([]),
            "fr-web declares zero static inject"
        );
        assert_eq!(
            value["listen"][fr_wire::services::WEB_RUNTIME_READY_EVENT],
            serde_json::json!(EVENT_RUNTIME_READY),
            "fr-web listens for the connection row's ready announcement"
        );
    }

    #[test]
    fn the_ready_announcement_reads_the_handed_url_without_a_cross_row_call() {
        // The payload the connection row emits carries the authenticated URL;
        // announcing it must not require anything (the cycle the direction
        // avoids). A state with no bound listener still announces: the
        // protocol falls back to plain http and the loopback test keeps the
        // exposure warning silent.
        let state = ShellState::with_config(
            None,
            serde_json::json!({
                "host": "127.0.0.1",
                "port": 3080,
                "print-url": false,
                "open-browser": false,
                "surface-context": false,
            }),
        );
        state
            .announce_from_ready(&serde_json::json!({
                "authenticatedUrl": "http://127.0.0.1:3080/?token=abc",
                "advertisedRoot": "http://127.0.0.1:3080",
            }))
            .expect("the announcement accepts the payload");
        // A payload without the URL refuses loudly instead of printing a bare
        // line (a supervisor would RPC an unauthenticated origin).
        let error = state
            .announce_from_ready(&serde_json::json!({ "advertisedRoot": "x" }))
            .expect_err("a missing URL refuses");
        assert!(error.contains("authenticatedUrl"), "{error}");
    }

    #[test]
    fn the_attach_payload_falls_back_to_the_listener_origin() {
        // Without `--public-url`, the attach must still carry a root the
        // connection row can authenticate (the dsh `publicUrl ?? getOrigin()`).
        let state = ShellState::with_config(
            None,
            serde_json::json!({ "host": "127.0.0.1", "port": 3080 }),
        );
        let payload = state.attach_payload().expect("attach payload");
        assert_eq!(payload["scheme"], serde_json::json!("http:"));
        assert_eq!(payload["bindHost"], serde_json::json!("127.0.0.1"));
        assert_eq!(payload["surfaceContext"], serde_json::json!(true));
        let disabled = ShellState::with_config(
            None,
            serde_json::json!({
                "host": "127.0.0.1",
                "port": 3080,
                "surface-context": false,
            }),
        );
        assert_eq!(
            disabled.attach_payload().expect("attach payload")["surfaceContext"],
            serde_json::json!(false)
        );
        // A config-file public-url carrying credentials refuses like the
        // `--public-url` flag instead of flowing into FR_WEB_URL.
        let credentialled = ShellState::with_config(
            None,
            serde_json::json!({
                "host": "127.0.0.1",
                "port": 3080,
                "public-url": "https://alice:hunter2@app.example/",
            }),
        );
        let error = credentialled
            .attach_payload()
            .expect_err("credentialled public-url refuses");
        assert!(error.contains("credentials"), "{error}");
        // No listener bound in this bare state: the origin fallback is absent,
        // so the surface is null (the real entry binds first).
        assert!(payload["surface"].is_null(), "{payload}");
    }

    #[test]
    fn the_dist_anchor_resolves_its_index_from_the_directory() {
        // `FR_WEB_DIST` names the directory; the index is `<dist>/index.html`.
        let config = crate::static_files::DistConfig::from_directory(std::path::PathBuf::from(
            "/tmp/web-dist",
        ));
        assert_eq!(
            config.index,
            std::path::PathBuf::from("/tmp/web-dist/index.html")
        );
        assert_eq!(config.root, std::path::PathBuf::from("/tmp/web-dist"));
    }

    #[test]
    fn route_kind_parsing_is_closed() {
        super::parse_kind("exact").expect("exact parses");
        super::parse_kind("prefix").expect("prefix parses");
        super::parse_kind("other").expect_err("an unknown kind refuses");
    }
}
