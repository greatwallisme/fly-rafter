// Rust guideline compliant 2026-11-23
//! The C-ABI dylib plugin shell for `fr-web-connection` (appendix v3 §4/§9.1
//! B-case row 2).
//!
//! The artifact provides `connection`, statically injects `credentials` (its
//! one static edge), and listens for the `web/connection/attach` event the
//! `fr-web` entry emits after every row is committed. On that event it
//! `grant`s the `connection` service to the now-committed `webServer` owner, so
//! the carrier may then call these endpoints one direction per request (the
//! dylib instance call is closed to re-entry, so the carrier never calls back
//! from inside one connection call).
//!
//! The signing secret loads from the `credentials` record
//! `web-connection/browser-session` at attach (fail-closed: a malformed record
//! refuses; there is no temporary-key fallback).

use std::io::Write as _;

use dougong_abi::{ABI_VERSION, STATUS_CAPACITY, STATUS_FAILED, STATUS_OK, write_out};
use serde_json::{Value, json};

use crate::authority::{RequestFacts, Scheme};
use crate::service::{Connection, SecretStore, decode_stored_secret};

/// The dylib artifact's plugin name.
pub const PLUGIN_NAME: &str = "fr-web-connection";

/// Every service this artifact provides.
pub const PROVIDED_SERVICES: &[&str] = &["connection"];

/// Every service this artifact injects (descriptor static edges).
pub const INJECTED_SERVICES: &[&str] = &["credentials", "builtin-tools"];

/// Method selector: face metadata echo.
pub const METHOD_DESCRIBE: u32 = 0;
/// Method selector (`connection`): the admit verdict.
pub const METHOD_ADMIT: u32 = fr_wire::services::connection::METHOD_ADMIT;
/// Method selector (`connection`): the index authorization.
pub const METHOD_AUTHORIZE_INDEX: u32 = fr_wire::services::connection::METHOD_AUTHORIZE_INDEX;
/// Method selector (`connection`): the `/connect` exchange.
pub const METHOD_AUTHORIZE_CONNECT: u32 = fr_wire::services::connection::METHOD_AUTHORIZE_CONNECT;
/// Method selector (`connection`): the mux socket admission.
pub const METHOD_ADMIT_SOCKET: u32 = fr_wire::services::connection::METHOD_ADMIT_SOCKET;
/// Method selector (`connection`): the mux socket release.
pub const METHOD_RELEASE_SOCKET: u32 = fr_wire::services::connection::METHOD_RELEASE_SOCKET;
/// Method selector (`connection`): the per-request limits.
pub const METHOD_LIMITS: u32 = fr_wire::services::connection::METHOD_LIMITS;

/// The attach event id the descriptor's `listen` map binds.
pub const EVENT_ATTACH: u32 = 1;

/// The credential record scope (the brand map's `client-connection` →
/// `web-connection`).
pub const CREDENTIAL_SCOPE: &str = "web-connection";
/// The credential record id (`browser-session`, unchanged from the reference).
pub const CREDENTIAL_ID: &str = "browser-session";

/// The static descriptor the loader consumes.
const fn descriptor_bytes() -> &'static [u8] {
    concat!(
        r#"{"name":"fr-web-connection","version":""#,
        env!("CARGO_PKG_VERSION"),
        r#"","provide":["connection"],"inject":["credentials","builtin-tools"],"listen":{"web/connection/attach":1}}"#
    )
    .as_bytes()
}

/// The host link the shell keeps (the copied vtable).
#[derive(Debug)]
pub struct HostLink {
    exports: dougong_abi::HostExports,
}

impl HostLink {
    /// Wraps a copied vtable.
    const fn new(exports: dougong_abi::HostExports) -> Self {
        Self { exports }
    }

    /// Reads one credentials record through the vtable.
    fn read_record(&self, key: &str) -> Result<Option<Value>, String> {
        let payload = json!({ "key": key }).to_string();
        match self.require(
            fr_wire::services::credentials::SERVICE_NAME,
            fr_wire::services::credentials::METHOD_READ_RECORD,
            payload.as_bytes(),
        ) {
            Ok(bytes) if bytes.is_empty() => Ok(None),
            Ok(bytes) => match serde_json::from_slice::<Value>(&bytes) {
                // The `credentials#read-record` face answers `null` for an absent
                // record (the absence sentinel), not a malformed record.
                Ok(Value::Null) => Ok(None),
                Ok(record) => Ok(Some(record)),
                Err(error) => Err(format!("credentials record reply is not JSON: {error}")),
            },
            Err(error) => Err(error),
        }
    }

    /// Registers the advertised `FR_WEB_URL` value with the model-shell
    /// environment registry (the dsh `surface-context` contributor).
    ///
    /// # Errors
    ///
    /// A missing declaration edge, a registry refusal (duplicate/invalid),
    /// or a malformed reply.
    fn register_web_url(&self, root: &str) -> Result<(), String> {
        let description = "Advertised URL of the Fly Rafter Web GUI serving this session.";
        let payload = json!({
            "name": "web-runtime",
            "variables": {
                "FR_WEB_URL": { "description": description },
            },
            "values": {
                "FR_WEB_URL": root,
            },
        });
        let bytes = serde_json::to_vec(&payload).map_err(|error| {
            format!("web-runtime environment contributor encode failed: {error}")
        })?;
        let reply = self.require(
            fr_wire::services::builtin::SERVICE_NAME,
            fr_wire::services::builtin::METHOD_REGISTER_ENV_CONTRIBUTOR,
            &bytes,
        )?;
        let value: Value = serde_json::from_slice(&reply)
            .map_err(|error| format!("environment contributor reply decode failed: {error}"))?;
        if value.get("registered").and_then(Value::as_bool) == Some(true) {
            Ok(())
        } else {
            Err("environment contributor reply did not confirm registration".to_owned())
        }
    }

    /// Compare-and-swap one credentials record (create when absent).
    fn modify_record(&self, key: &str, next: &Value) -> Result<Value, String> {
        let payload = json!({ "key": key, "expected": Value::Null, "next": next }).to_string();
        let bytes = self.require(
            fr_wire::services::credentials::SERVICE_NAME,
            fr_wire::services::credentials::METHOD_MODIFY_RECORD,
            payload.as_bytes(),
        )?;
        serde_json::from_slice(&bytes)
            .map_err(|error| format!("credentials modify reply is not JSON: {error}"))
    }

    /// Emits one host event through the copied vtable.
    ///
    /// # Errors
    ///
    /// A refused emit returns the host status text.
    fn emit(&self, event: &str, payload: &Value) -> Result<(), String> {
        let body = serde_json::to_vec(payload).map_err(|error| error.to_string())?;
        // SAFETY: the copied vtable is live until teardown; both buffers are
        // read-only for the call.
        let status = unsafe {
            (self.exports.emit)(
                self.exports.host_handle,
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
                "fr-web-connection emit {event} failed with host status {status}"
            ))
        }
    }

    /// Grants one provided service to a committed target activation.
    fn grant(&self, target: &str, granted: &str) -> Result<(), String> {
        // SAFETY: the copied vtable is live until `teardown`; both names are
        // read-only for the call.
        let status = unsafe {
            (self.exports.grant)(
                self.exports.host_handle,
                target.as_ptr(),
                target.len(),
                granted.as_ptr(),
                granted.len(),
            )
        };
        if status == STATUS_OK {
            Ok(())
        } else {
            Err(format!(
                "grant {granted} to {target} failed with host status {status}"
            ))
        }
    }

    /// One `require` into the growable reply loop.
    fn require(&self, service: &str, method: u32, payload: &[u8]) -> Result<Vec<u8>, String> {
        let mut cap = fr_wire::outbound::INITIAL_REPLY_CAPACITY;
        loop {
            let mut buffer = vec![0_u8; cap];
            let mut len = 0_usize;
            // SAFETY: caller-owned buffers per the export-table contract.
            let status = unsafe {
                (self.exports.require)(
                    self.exports.host_handle,
                    service.as_ptr(),
                    service.len(),
                    method,
                    payload.as_ptr(),
                    payload.len(),
                    buffer.as_mut_ptr(),
                    buffer.len(),
                    &raw mut len,
                )
            };
            if status == dougong_abi::STATUS_CAPACITY {
                if cap >= fr_wire::outbound::MAX_REPLY_CAPACITY {
                    return Err(format!("{service}#{method} reply exceeds the ceiling"));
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

/// The credentials-backed signing-secret store (the [`SecretStore`] face).
#[derive(Debug)]
pub struct CredentialSecretStore<'a> {
    link: &'a HostLink,
}

impl SecretStore for CredentialSecretStore<'_> {
    fn load_or_create(&self) -> Result<[u8; crate::auth::SECRET_BYTES], String> {
        let key = format!("{CREDENTIAL_SCOPE}/{CREDENTIAL_ID}");
        if let Some(record) = self.link.read_record(&key)? {
            return stored_from_record(&record);
        }
        // Absent: mint and create through the CAS modify (a racing activation
        // converges on whichever record the compare applies).
        let secret = crate::auth::random_token().map_err(|error| error.message().to_owned())?;
        let next = json!({
            "kind": "grant",
            "payload": { "version": crate::auth::STORED_SECRET_VERSION, "secret": secret },
        });
        let reply = self.link.modify_record(&key, &next)?;
        if let Some(record) = reply.get("record").filter(|value| !value.is_null()) {
            return stored_from_record(record);
        }
        if let Some(current) = reply.get("current").filter(|value| !value.is_null()) {
            return stored_from_record(current);
        }
        Err("client-connection: browser-session credential record was not created".to_owned())
    }
}

/// Extracts the 32-byte secret from one stored grant record.
fn stored_from_record(record: &Value) -> Result<[u8; crate::auth::SECRET_BYTES], String> {
    if record.get("kind").and_then(Value::as_str) != Some("grant") {
        return Err(
            "client-connection: browser-session credential record has an unsupported format"
                .to_owned(),
        );
    }
    let payload = record.get("payload").ok_or_else(|| {
        "client-connection: browser-session credential record has no payload".to_owned()
    })?;
    decode_stored_secret(payload)
}

/// The shell state.
#[derive(Debug)]
pub struct ShellState {
    /// The copied host vtable.
    link: HostLink,
    /// The connection service, built on attach (the listener scheme + bind IP
    /// arrive with the attach payload).
    connection: std::sync::Mutex<Option<Connection>>,
    /// The advertised application root (for the authenticated URL).
    surface: std::sync::Mutex<Option<String>>,
    /// The connection row's declared config captured at setup (the attach reads
    /// `trusted-hosts`/`cookie-max-age-days`/`max-request-body-bytes` from here,
    /// because only the entry row receives the boot facts document).
    setup_config: Value,
}

impl ShellState {
    const fn new(link: HostLink, setup_config: Value) -> Self {
        Self {
            link,
            connection: std::sync::Mutex::new(None),
            surface: std::sync::Mutex::new(None),
            setup_config,
        }
    }

    fn lock_connection(&self) -> std::sync::MutexGuard<'_, Option<Connection>> {
        self.connection
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }
}

/// One attach payload (`{scheme, bindHost, surface, surfaceContext}`).
#[derive(serde::Deserialize)]
struct AttachPayload {
    /// The listener scheme (`http:` / `https:`).
    #[serde(default = "default_scheme")]
    scheme: String,
    /// The listener bind IP literal.
    #[serde(default, rename = "bindHost")]
    bind_host: Option<String>,
    /// The advertised application root.
    #[serde(default)]
    surface: Option<String>,
    /// Whether the model-shell surface context contributes `FR_WEB_URL`.
    #[serde(default, rename = "surfaceContext")]
    surface_context: bool,
}

fn default_scheme() -> String {
    "http:".to_owned()
}

/// One request document the carrier sends each face.
#[derive(serde::Deserialize)]
struct RequestDocument {
    #[serde(default)]
    method: String,
    #[serde(default)]
    path: String,
    #[serde(default)]
    query: String,
    #[serde(default)]
    headers: Vec<(String, String)>,
    #[serde(default)]
    token: Option<String>,
    #[serde(default, rename = "nowMillis")]
    now_millis: u64,
}

impl RequestDocument {
    /// Parses one request document.
    fn parse(payload: &[u8]) -> Result<Self, String> {
        serde_json::from_slice(payload).map_err(|error| format!("request document decode: {error}"))
    }

    /// The fence facts (the header pairs).
    fn facts(&self) -> RequestFacts {
        RequestFacts::new(self.headers.clone())
    }
}

/// Dispatches one inbound method call.
///
/// # Errors
///
/// Returns the failure the host surfaces as `STATUS_FAILED`.
pub fn dispatch(state: &ShellState, method: u32, payload: &[u8]) -> Result<Vec<u8>, String> {
    match method {
        METHOD_DESCRIBE => describe(),
        METHOD_ADMIT => admit(state, payload),
        METHOD_AUTHORIZE_INDEX => authorize_index(state, payload),
        METHOD_AUTHORIZE_CONNECT => authorize_connect(state, payload),
        METHOD_ADMIT_SOCKET => admit_socket(state, payload),
        METHOD_RELEASE_SOCKET => release_socket(state, payload),
        METHOD_LIMITS => limits(state, payload),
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

/// Runs `f` with the built connection (the attach precondition).
fn with_connection<T>(
    state: &ShellState,
    f: impl FnOnce(&Connection) -> Result<T, String>,
) -> Result<T, String> {
    let guard = state.lock_connection();
    guard
        .as_ref()
        .map_or_else(|| Err("connection: no attach has arrived".to_owned()), f)
}

fn admit(state: &ShellState, payload: &[u8]) -> Result<Vec<u8>, String> {
    let document = RequestDocument::parse(payload)?;
    with_connection(state, |connection| {
        let reply = match connection.admit(&document.facts(), document.now_millis) {
            crate::service::AdmissionDecision::Peer(peer) => json!({
                "peer": {
                    "id": peer.id,
                    "principal": peer.principal,
                    "interactions": peer.interactions.label(),
                }
            }),
            crate::service::AdmissionDecision::Forbidden => json!({ "status": 403 }),
            crate::service::AdmissionDecision::Unauthenticated => json!({ "status": 401 }),
        };
        serde_json::to_vec(&reply).map_err(|error| format!("admit reply encode: {error}"))
    })
}

fn authorize_index(state: &ShellState, payload: &[u8]) -> Result<Vec<u8>, String> {
    let document = RequestDocument::parse(payload)?;
    with_connection(state, |connection| {
        let outcome = connection.authorize_index(
            &document.facts(),
            &document.method,
            &document.path,
            document.token.as_deref(),
            document.now_millis,
        );
        let reply = match outcome {
            crate::service::IndexOutcome::Serve => json!({ "serve": true }),
            crate::service::IndexOutcome::Respond(response) => decision_json(&response),
        };
        serde_json::to_vec(&reply).map_err(|error| format!("index reply encode: {error}"))
    })
}

fn authorize_connect(state: &ShellState, payload: &[u8]) -> Result<Vec<u8>, String> {
    let document = RequestDocument::parse(payload)?;
    with_connection(state, |connection| {
        let response = connection.authorize_connect(
            &document.facts(),
            &document.method,
            &document.path,
            &document.query,
            document.now_millis,
        );
        serde_json::to_vec(&decision_json(&response))
            .map_err(|error| format!("connect reply encode: {error}"))
    })
}

fn admit_socket(state: &ShellState, payload: &[u8]) -> Result<Vec<u8>, String> {
    let document = RequestDocument::parse(payload)?;
    with_connection(state, |connection| {
        let reply = match connection.admit_socket(&document.facts(), document.now_millis) {
            crate::service::SocketAdmission::Browser(peer) => json!({
                "browser": { "id": peer.id, "interactions": peer.interactions.label() }
            }),
            crate::service::SocketAdmission::Admitted { peer, release_id } => json!({
                "peer": { "id": peer.id, "interactions": peer.interactions.label() },
                "releaseId": release_id,
            }),
            crate::service::SocketAdmission::Rejected(status) => json!({ "status": status }),
        };
        serde_json::to_vec(&reply).map_err(|error| format!("socket reply encode: {error}"))
    })
}

fn release_socket(state: &ShellState, payload: &[u8]) -> Result<Vec<u8>, String> {
    #[derive(serde::Deserialize)]
    struct Release {
        #[serde(default, rename = "peerId")]
        peer_id: String,
    }
    let release: Release =
        serde_json::from_slice(payload).map_err(|error| format!("release decode: {error}"))?;
    with_connection(state, |connection| {
        connection.release_socket(&release.peer_id);
        serde_json::to_vec(&json!({ "released": true }))
            .map_err(|error| format!("release reply encode: {error}"))
    })
}

fn limits(state: &ShellState, payload: &[u8]) -> Result<Vec<u8>, String> {
    /// The optional advertised root the caller wants authenticated (the URL
    /// line passes `publicUrl ?? listener origin`, so an unset `public-url`
    /// still yields a token URL).
    #[derive(serde::Deserialize, Default)]
    struct LimitsRequest {
        #[serde(default)]
        base: Option<String>,
    }
    let request: LimitsRequest = if payload.is_empty() {
        LimitsRequest::default()
    } else {
        serde_json::from_slice(payload).map_err(|error| format!("limits decode: {error}"))?
    };
    with_connection(state, |connection| {
        let scheme = match connection.scheme() {
            Scheme::Http => "http:",
            Scheme::Https => "https:",
        };
        let mut reply = json!({
            "maxRequestBodyBytes": connection.max_request_body_bytes(),
            "scheme": scheme,
        });
        // The caller-supplied base wins; the attach surface is the fallback (a
        // direct `limits` read with no base still answers the configured root).
        let surface = request.base.clone().or_else(|| {
            state
                .surface
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .clone()
        });
        if let Some(surface) = surface
            && let Ok(url) = connection.authenticated_url(&surface)
        {
            reply["authenticatedUrl"] = json!(url);
        }
        serde_json::to_vec(&reply).map_err(|error| format!("limits reply encode: {error}"))
    })
}

/// Serializes one decision as `{status, headers, body}` (body verbatim text).
fn decision_json(decision: &crate::service::Decision) -> Value {
    json!({
        "status": decision.status,
        "headers": decision.headers,
        "body": String::from_utf8_lossy(&decision.body),
    })
}

/// Handles the `web/connection/attach` event: build the connection service,
/// then grant it to the now-committed `webServer` owner.
///
/// # Errors
///
/// A malformed payload, an unsupported scheme, a missing/bad secret record, or
/// a failed grant returns the failure (the grant failure is fatal: the carrier
/// would otherwise call an ungranted endpoint).
fn attach(state: &ShellState, payload: &[u8]) -> Result<(), String> {
    let payload: AttachPayload =
        serde_json::from_slice(payload).map_err(|error| format!("attach decode: {error}"))?;
    let scheme = match payload.scheme.as_str() {
        "https:" | "https" => Scheme::Https,
        "http:" | "http" => Scheme::Http,
        other => return Err(format!("attach: unsupported scheme {other:?}")),
    };
    let config = crate::config_section(&state.setup_config);
    let trusted = config
        .get("trusted-hosts")
        .and_then(Value::as_array)
        .map(|entries| {
            entries
                .iter()
                .filter_map(Value::as_str)
                .map(str::to_owned)
                .collect::<Vec<_>>()
        })
        .unwrap_or_default();
    let cookie_max_age_days = config
        .get("cookie-max-age-days")
        .and_then(Value::as_u64)
        .and_then(|days| u32::try_from(days).ok())
        .unwrap_or(30);
    let max_request_body_bytes = config
        .get("max-request-body-bytes")
        .and_then(Value::as_u64)
        .and_then(|bytes| usize::try_from(bytes).ok())
        .unwrap_or(crate::bridge::DEFAULT_MAX_REQUEST_BODY_BYTES);
    let store = CredentialSecretStore { link: &state.link };
    let secret = store.load_or_create()?;
    let connection = Connection::new(
        &trusted,
        payload.bind_host.as_deref(),
        scheme,
        secret,
        cookie_max_age_days,
        max_request_body_bytes,
    )?;
    // Grant the connection face to the now-committed webServer owner BEFORE
    // publishing the service, so a failed grant leaves no half-built state (the
    // carrier would otherwise call an ungranted endpoint). The owner is the
    // fr-web entry row (the attach fires after it commits).
    state.link.grant("webServer", PROVIDED_SERVICES[0])?;
    *state.lock_connection() = Some(connection);
    *state
        .surface
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner) = payload.surface;
    // Announce the ready URL: this row owns the launch secret, the scheme, and
    // the advertised surface, so it computes the authenticated URL here and
    // hands it to the entry (the fr-web carrier listens and prints it). The
    // carrier never requires this row (its descriptor declares zero static
    // inject), which is what keeps the two activation frames from closing a
    // reentrancy cycle (measured: `44 -> 21 -> 44`).
    let advertised = state
        .surface
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .clone();
    // The web-runtime shell-env contributor (dsh `surface-context`):
    // register the advertised URL when the launch surface context is on.
    // The registry owns the FR_WEB_URL key; a refused registration fails
    // the attach loudly (the runtime face promised the variable).
    if payload.surface_context
        && let Some(root) = advertised.as_deref().filter(|root| !root.is_empty())
    {
        state.link.register_web_url(root)?;
    }
    // Read the authenticated URL under the lock, then RELEASE it before the
    // emit: the emit dispatches on the kernel bus and may block, and holding a
    // connection guard across it would serialize every concurrent request.
    let authenticated = {
        let connection = state.lock_connection();
        let root = advertised.unwrap_or_default();
        match connection.as_ref() {
            Some(connection) if !root.is_empty() => connection
                .authenticated_url(&root)
                .ok()
                .map(|url| (url, root)),
            _ => None,
        }
    };
    if let Some((url, root)) = authenticated {
        state
            .link
            .emit(
                fr_wire::services::WEB_RUNTIME_READY_EVENT,
                &json!({ "authenticatedUrl": url, "advertisedRoot": root }),
            )
            .map_err(|error| format!("attach: runtime-ready emit failed: {error}"))?;
    }
    Ok(())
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
    let text = descriptor_bytes();
    // SAFETY: same host buffer contract as `plugin_name`.
    if unsafe { write_out(text, out, cap, len) } {
        STATUS_OK
    } else {
        STATUS_CAPACITY
    }
}

unsafe extern "C" fn setup(
    host: *const dougong_abi::HostExports,
    config: *const u8,
    config_len: usize,
) -> *mut std::os::raw::c_void {
    if host.is_null() {
        return std::ptr::null_mut();
    }
    // SAFETY: the vtable contract guarantees validity for this call; copying by
    // value is the sanctioned pattern (dylib-plugin.md).
    let link = HostLink::new(unsafe { *host });
    // The connection row's declared config arrives in the setup document (the
    // same ABI v7 rail fr-tui reads its keys from); capture it so `attach`
    // reads the fence/cap keys without depending on the entry row's facts.
    let setup_config = if config.is_null() || config_len == 0 {
        Value::Null
    } else {
        // SAFETY: the loader-owned config buffer is valid for `setup`.
        let bytes = unsafe { std::slice::from_raw_parts(config, config_len) };
        serde_json::from_slice(bytes).unwrap_or(Value::Null)
    };
    Box::into_raw(Box::new(ShellState::new(link, setup_config))).cast::<std::ffi::c_void>()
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
    let payload: &[u8] = if in_len == 0 || in_data.is_null() {
        &[]
    } else {
        // SAFETY: `in_len` is nonzero and `in_data` non-null, valid for
        // `in_len` readable bytes per the host contract.
        unsafe { std::slice::from_raw_parts(in_data, in_len) }
    };
    // SAFETY: the handle was produced by `setup` and stays valid until
    // `teardown`; the host serializes calls per the export-table contract.
    let state = unsafe { &*(handle.cast::<ShellState>()) };
    let reply = match dispatch(state, method, payload) {
        Ok(reply) => reply,
        Err(text) => {
            let body = json!({ "error": text }).to_string();
            // SAFETY: host buffer contract (caller-owned out buffer).
            let _ = unsafe { write_out(body.as_bytes(), out, cap, out_len) };
            return STATUS_FAILED;
        }
    };
    // SAFETY: host buffer contract (caller-owned out buffer).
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
    out: *mut u8,
    cap: usize,
    out_len: *mut usize,
) -> i32 {
    if handle.is_null() || event != EVENT_ATTACH {
        return STATUS_FAILED;
    }
    let payload: &[u8] = if in_len == 0 || in_data.is_null() {
        &[]
    } else {
        // SAFETY: valid for `in_len` readable bytes per the host contract.
        unsafe { std::slice::from_raw_parts(in_data, in_len) }
    };
    // SAFETY: the handle was produced by `setup` and stays valid until
    // `teardown`; the host serializes calls per the export-table contract.
    let state = unsafe { &*(handle.cast::<ShellState>()) };
    match attach(state, payload) {
        Ok(()) => {
            // SAFETY: host buffer contract (caller-owned out buffer).
            let _ = unsafe { write_out(br#"{"attached":true}"#, out, cap, out_len) };
            STATUS_OK
        }
        Err(error) => {
            // The refusal reason must reach stderr: the dylib ABI has no
            // refusal-text channel (a setup/event failure only reports a
            // status). This is the deliberate operator diagnostic, not debug
            // output (the projection-cache warn-sink precedent).
            let _ = writeln!(
                std::io::stderr(),
                "fr-web-connection: attach failed: {error}"
            );
            let body = json!({ "error": error }).to_string();
            // SAFETY: host buffer contract (caller-owned out buffer).
            let _ = unsafe { write_out(body.as_bytes(), out, cap, out_len) };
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
    drop(unsafe { Box::from_raw(handle.cast::<ShellState>()) });
}

/// Export table for the `fr-web-connection` dylib artifact.
#[unsafe(no_mangle)]
pub static DOUGONG_PLUGIN_EXPORTS: dougong_abi::PluginExports = dougong_abi::PluginExports {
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
        CREDENTIAL_ID, CREDENTIAL_SCOPE, INJECTED_SERVICES, PLUGIN_NAME, PROVIDED_SERVICES,
        descriptor_bytes,
    };
    use serde_json::Value;
    use std::sync::Mutex;

    #[test]
    fn descriptor_declares_the_w1b_row_shape() {
        let value: Value = serde_json::from_slice(descriptor_bytes()).expect("descriptor JSON");
        assert_eq!(value["name"], PLUGIN_NAME);
        assert_eq!(value["provide"], serde_json::json!(PROVIDED_SERVICES));
        assert_eq!(value["inject"], serde_json::json!(INJECTED_SERVICES));
        assert_eq!(value["listen"]["web/connection/attach"], 1);
    }

    #[test]
    fn the_credential_record_key_is_the_brand_mapped_scope() {
        assert_eq!(CREDENTIAL_SCOPE, "web-connection");
        assert_eq!(CREDENTIAL_ID, "browser-session");
    }

    #[test]
    fn faces_before_attach_fail_closed() {
        // A fake vtable whose require never runs (the pre-attach arm never
        // reaches it): the endpoints refuse with "no attach has arrived".
        let host = fr_wire::vtable::inert_host_exports();
        let state = super::ShellState::new(super::HostLink::new(host), serde_json::Value::Null);
        for method in [
            super::METHOD_ADMIT,
            super::METHOD_AUTHORIZE_INDEX,
            super::METHOD_AUTHORIZE_CONNECT,
            super::METHOD_ADMIT_SOCKET,
            super::METHOD_LIMITS,
        ] {
            let error = super::dispatch(&state, method, b"{}").expect_err("pre-attach refuses");
            assert!(error.contains("no attach has arrived"), "{method}: {error}");
        }
    }

    #[test]
    fn an_absent_credential_record_reads_as_none_not_malformed() {
        // The `credentials#read-record` face answers `null` for an absent record
        // (the absence sentinel). A `null` reply must read as `None`, not as an
        // "unsupported format" record — the W1-b startup crash this fixes.
        use std::os::raw::c_void;

        static REPLY: Mutex<Option<&'static [u8]>> = Mutex::new(None);
        unsafe extern "C" fn require(
            _host: *mut c_void,
            _service: *const u8,
            _service_len: usize,
            _method: u32,
            _in_data: *const u8,
            _in_len: usize,
            out_buf: *mut u8,
            cap: usize,
            out_len: *mut usize,
        ) -> i32 {
            let reply = REPLY.lock().expect("lock").unwrap_or(b"null");
            if reply.len() > cap {
                return dougong_abi::STATUS_CAPACITY;
            }
            // SAFETY: capacity checked; the host supplies the buffer.
            unsafe {
                std::ptr::copy_nonoverlapping(reply.as_ptr(), out_buf, reply.len());
                *out_len = reply.len();
            }
            dougong_abi::STATUS_OK
        }

        let host = dougong_abi::HostExports {
            host_handle: std::ptr::null_mut(),
            require,
            ..fr_wire::vtable::inert_host_exports()
        };
        let link = super::HostLink::new(host);

        // A `null` reply is absence: the read face answers `None`, never an
        // "unsupported format" refusal (the W1-b startup crash this fixes).
        *REPLY.lock().expect("lock") = Some(b"null");
        let record = link
            .read_record("web-connection/browser-session")
            .expect("a null reply is a successful empty read");
        assert!(
            record.is_none(),
            "an absent record reads as None: {record:?}"
        );
        // A real record still reads through.
        *REPLY.lock().expect("lock") = Some(br#"{"kind":"grant","payload":{}}"#);
        let record = link
            .read_record("web-connection/browser-session")
            .expect("record");
        assert!(record.is_some(), "a real record reads through: {record:?}");
        *REPLY.lock().expect("lock") = None;
    }

    #[test]
    fn register_web_url_sends_the_contributor_envelope_to_builtin_tools() {
        use std::os::raw::c_void;

        static SEEN: Mutex<Option<(String, u32, Value)>> = Mutex::new(None);
        static REPLY: Mutex<&'static [u8]> = Mutex::new(br#"{"registered":true}"#);
        unsafe extern "C" fn require(
            _host: *mut c_void,
            service: *const u8,
            service_len: usize,
            method: u32,
            in_data: *const u8,
            in_len: usize,
            out_buf: *mut u8,
            cap: usize,
            out_len: *mut usize,
        ) -> i32 {
            let name = if in_len == 0 || in_data.is_null() {
                Value::Null
            } else {
                // SAFETY: in_len is nonzero and in_data is valid for it.
                serde_json::from_slice(unsafe { std::slice::from_raw_parts(in_data, in_len) })
                    .unwrap_or(Value::Null)
            };
            // SAFETY: service_len is the byte length of the host-provided name.
            let service = String::from_utf8_lossy(unsafe {
                std::slice::from_raw_parts(service, service_len)
            })
            .into_owned();
            *SEEN.lock().expect("lock") = Some((service, method, name));
            let reply = *REPLY.lock().expect("lock");
            if reply.len() > cap {
                return dougong_abi::STATUS_CAPACITY;
            }
            // SAFETY: capacity checked; the host supplies the buffer.
            unsafe {
                std::ptr::copy_nonoverlapping(reply.as_ptr(), out_buf, reply.len());
                *out_len = reply.len();
            }
            dougong_abi::STATUS_OK
        }
        let host = dougong_abi::HostExports {
            host_handle: std::ptr::null_mut(),
            require,
            ..fr_wire::vtable::inert_host_exports()
        };
        let link = super::HostLink::new(host);
        link.register_web_url("http://127.0.0.1:3080")
            .expect("registration succeeds");
        let seen = SEEN.lock().expect("lock").clone().expect("call seen");
        assert_eq!(seen.0, fr_wire::services::builtin::SERVICE_NAME);
        assert_eq!(
            seen.1,
            fr_wire::services::builtin::METHOD_REGISTER_ENV_CONTRIBUTOR
        );
        assert_eq!(seen.2["name"], serde_json::json!("web-runtime"));
        assert_eq!(
            seen.2["values"]["FR_WEB_URL"],
            serde_json::json!("http://127.0.0.1:3080")
        );
        assert!(
            seen.2["variables"]["FR_WEB_URL"]["description"]
                .as_str()
                .is_some_and(|text| !text.is_empty()),
            "{seen:?}"
        );
        // A non-confirming reply fails closed.
        *REPLY.lock().expect("lock") = br#"{"registered":false}"#;
        let error = link
            .register_web_url("http://127.0.0.1:3080")
            .expect_err("non-confirming reply refuses");
        assert!(error.contains("did not confirm"), "{error}");
    }

    #[test]
    fn malformed_attach_payloads_fail_closed() {
        let host = fr_wire::vtable::inert_host_exports();
        let state = super::ShellState::new(super::HostLink::new(host), serde_json::Value::Null);
        // Non-JSON and an unsupported scheme both refuse before any endpoint
        // call; nothing is left half-built.
        super::attach(&state, b"not json").expect_err("non-JSON refuses");
        super::attach(&state, br#"{"scheme":"ftp:"}"#).expect_err("foreign scheme refuses");
        assert!(state.lock_connection().is_none(), "no connection was built");
    }
}
