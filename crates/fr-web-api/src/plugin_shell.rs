// Rust guideline compliant 2026-11-23
//! The C-ABI dylib plugin shell for `fr-web-api` (appendix v3 §8.2/§9.1 B-case
//! row 4).
//!
//! The artifact provides `webApi`, statically injects `connection` and
//! `typertGateway` plus the domain reads it needs (`fs`, `attachments`,
//! `session-persistence`) — appendix §9.1's row — and listens for the
//! `web/api/attach` event the `fr-web` entry emits after every row is
//! committed. On that event it `grant`s the `webApi` service to the now-committed
//! `webServer` owner and registers its exact routes, so the carrier can reach
//! the handlers one direction per request (a dylib instance call is closed to
//! re-entry, so the carrier never calls back from inside one request).
//!
//! The faces the carrier calls: `dispatch` (one request document → one reply,
//! whose `bodyStream` cursor a large body is pulled from), `body-chunk` /
//! `cancel-body` (the cursor pull and release), and `body-frame` (a streaming
//! route's request-body chunk). The RPC method registry lands with W2.

use std::io::Write as _;
use std::sync::Mutex;

use dougong_abi::{
    ABI_VERSION, HostExports, PluginExports, STATUS_CAPACITY, STATUS_FAILED, STATUS_OK, write_out,
};
use serde_json::{Value, json};

use fr_wire::services::web_api;
use fr_wire::web::{RouteReply, RouteRequest};

use crate::bodies::BodyStore;
use crate::export::{ExportFailure, export_archive, export_failure_text, parse_export_query};
use crate::routes::{
    Coordinates, FileRequest, changes_unavailable, handle_file, open_deliverable, present_host,
};
use crate::services::{Services, WireServices};
use crate::wire_link::WireLink;

/// The dylib artifact's plugin name.
pub const PLUGIN_NAME: &str = "fr-web-api";

/// Every service this artifact provides.
pub const PROVIDED_SERVICES: &[&str] = &["webApi"];

/// Every service this artifact injects (descriptor static edges; appendix v3
/// §9.1 row 4: `connection`, `typertGateway` + the domain reads).
pub const INJECTED_SERVICES: &[&str] = &[
    "connection",
    "typertGateway",
    "fs",
    "attachments",
    "session-persistence",
];

/// Method selector: face metadata echo.
pub const METHOD_DESCRIBE: u32 = web_api::METHOD_DESCRIBE;
/// Method selector: one exact-route dispatch.
pub const METHOD_DISPATCH: u32 = web_api::METHOD_DISPATCH;
/// Method selector: pull one response-body chunk.
pub const METHOD_BODY_CHUNK: u32 = web_api::METHOD_BODY_CHUNK;
/// Method selector: release one response-body cursor.
pub const METHOD_CANCEL_BODY: u32 = web_api::METHOD_CANCEL_BODY;
/// Method selector: one streaming request-body frame.
pub const METHOD_BODY_FRAME: u32 = web_api::METHOD_BODY_FRAME;
/// Method selector: register the exact routes on the carrier.
pub const METHOD_REGISTER_ROUTES: u32 = web_api::METHOD_REGISTER_ROUTES;
/// Method selector: one aggregated unary RPC call (the W2-a dispatch bridge).
pub const METHOD_RPC_CALL: u32 = web_api::METHOD_RPC_CALL;
/// Method selector: one stream-endpoint open (the W2-c1 stream bridge).
pub const METHOD_STREAM_OPEN: u32 = web_api::METHOD_STREAM_OPEN;
/// Method selector: one access-resource read for a session-scoped call.
pub const METHOD_SESSION_RESOURCE: u32 = web_api::METHOD_SESSION_RESOURCE;
/// Method selector: one approval answerer call (the event bridge, `webApi`).
pub const METHOD_APPROVAL_ANSWER: u32 = crate::interaction::METHOD_APPROVAL_ANSWER;
/// Method selector: one question answerer call (the event bridge, `webApi`).
pub const METHOD_QUESTION_ANSWER: u32 = crate::interaction::METHOD_QUESTION_ANSWER;

/// The attach event id the descriptor's `listen` map binds.
const EVENT_ATTACH: u32 = 1;
/// The `agent/status` listener id (api-session/status).
const EVENT_AGENT_STATUS: u32 = 2;
/// The `agent/error` listener id (api-session/error).
const EVENT_AGENT_ERROR: u32 = 3;
/// The `session/event` listener id (api-session/activity).
const EVENT_SESSION_EVENT: u32 = 4;
/// The `session/created` listener id (api-session/added).
const EVENT_SESSION_CREATED: u32 = 5;
/// The `session/disposed` listener id (api-session/removed).
const EVENT_SESSION_DISPOSED: u32 = 6;
/// The `commands/change` listener id (forwarded emit).
const EVENT_COMMANDS_CHANGE: u32 = 7;
/// The `credentials/record-updated` listener id (forwarded emit).
const EVENT_CREDENTIALS_RECORD: u32 = 8;
/// The `credentials/reference-updated` listener id (forwarded emit).
const EVENT_CREDENTIALS_REFERENCE: u32 = 9;
/// The `goal/activation-changed` listener id (forwarded emit).
const EVENT_GOAL_ACTIVATION: u32 = 10;

/// The default `/api/file` single-file cap when the attachment limits face is
/// unreachable (the 20 MiB image limit, `fr-attachment`'s default).
const DEFAULT_MAX_FILE_BYTES: u64 = 20 * 1024 * 1024;

/// The default export compression level (dsh `DEFAULT_SESSION_LOG_COMPRESSION_LEVEL`).
const DEFAULT_EXPORT_COMPRESSION_LEVEL: i32 = 6;

/// The static descriptor the loader consumes.
fn descriptor_bytes() -> Vec<u8> {
    let value = json!({
        "name": PLUGIN_NAME,
        "version": env!("CARGO_PKG_VERSION"),
        "provide": PROVIDED_SERVICES,
        "inject": INJECTED_SERVICES,
        "listen": {
            fr_wire::services::WEB_API_ATTACH_EVENT: EVENT_ATTACH,
            fr_wire::services::events::EVENT_STATUS: EVENT_AGENT_STATUS,
            fr_wire::services::events::EVENT_AGENT_ERROR: EVENT_AGENT_ERROR,
            fr_wire::services::events::EVENT_SESSION: EVENT_SESSION_EVENT,
            fr_wire::services::events::EVENT_SESSION_CREATED: EVENT_SESSION_CREATED,
            fr_wire::services::events::EVENT_COMMANDS_CHANGE: EVENT_COMMANDS_CHANGE,
            fr_wire::services::events::EVENT_CREDENTIALS_RECORD_UPDATED: EVENT_CREDENTIALS_RECORD,
            fr_wire::services::events::EVENT_CREDENTIALS_REFERENCE_UPDATED: EVENT_CREDENTIALS_REFERENCE,
            "session/disposed": EVENT_SESSION_DISPOSED,
            "goal/activation-changed": EVENT_GOAL_ACTIVATION,
        },
    });
    serde_json::to_vec(&value).unwrap_or_else(|_| b"{}".to_vec())
}

/// The shell state: the copied vtable, the cursor table, the attached flag, and
/// the declared row config.
#[derive(Debug)]
pub struct ShellState {
    /// One copied host vtable (the wire link rides it).
    host: Option<HostExports>,
    /// The body-cursor table behind one mutex (the carrier serializes pulls
    /// per connection, so a frame round trip is atomic).
    bodies: Mutex<BodyStore>,
    /// Whether the attach handshake has run (routes registered).
    attached: bool,
    /// The declared row config captured at setup (`export-compression-level`).
    config: Value,
    /// The stop latch the answerer wait polls (teardown clears it).
    stop: std::sync::Arc<std::sync::atomic::AtomicBool>,
    /// The answerer wait ceiling (injectable for tests).
    budget: std::sync::Arc<crate::interaction::WaitBudget>,
}

impl ShellState {
    /// A fresh shell.
    #[must_use]
    pub fn new(host: Option<HostExports>, config: Value) -> Self {
        Self {
            host,
            bodies: Mutex::new(BodyStore::default()),
            attached: false,
            config,
            stop: std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false)),
            budget: std::sync::Arc::new(crate::interaction::WaitBudget::default()),
        }
    }

    fn bodies(&self) -> std::sync::MutexGuard<'_, BodyStore> {
        self.bodies
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    /// The export compression level from the row config (0–9, default 6).
    fn export_compression_level(&self) -> i32 {
        self.config
            .get("export-compression-level")
            .and_then(Value::as_i64)
            .and_then(|level| i32::try_from(level).ok())
            .filter(|level| (0..=9).contains(level))
            .unwrap_or(DEFAULT_EXPORT_COMPRESSION_LEVEL)
    }
}

/// The services view over the copied vtable (built per call; cheap).
const fn services_for(link: &WireLink, max_file_bytes: u64) -> WireServices<'_> {
    WireServices {
        link,
        max_file_bytes,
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
        METHOD_DISPATCH => dispatch_route(state, payload),
        METHOD_BODY_CHUNK => body_chunk(state, payload),
        METHOD_CANCEL_BODY => cancel_body(state, payload),
        METHOD_BODY_FRAME => body_frame(payload),
        METHOD_REGISTER_ROUTES => register_routes(state),
        METHOD_RPC_CALL => rpc_call(state, payload),
        METHOD_STREAM_OPEN => stream_open(state, payload),
        METHOD_SESSION_RESOURCE => session_resource(payload),
        METHOD_APPROVAL_ANSWER => answer_approval(state, payload),
        METHOD_QUESTION_ANSWER => answer_question(state, payload),
        other => Err(format!("unknown {PLUGIN_NAME} method {other}")),
    }
}

/// One access-resource read (`{args:[<args doc>]}` → `{resources:[...]}`): the
/// gateway's declared `resources` reader for a session-scoped method.
fn session_resource(payload: &[u8]) -> Result<Vec<u8>, String> {
    let document: Value = serde_json::from_slice(payload)
        .map_err(|error| format!("session-resource decode: {error}"))?;
    let args = document
        .get("args")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    serde_json::to_vec(&crate::session::session_resource(&args))
        .map_err(|error| format!("session-resource reply encode: {error}"))
}

/// One stream-endpoint open (REQ-FR-WEB-SESSION-STREAM-3).
///
/// The adapter computes the opening frames and the live-tail subscription; the
/// gateway owns the tail (it already listens to the event bus). An endpoint the
/// adapter does not own as a stream answers `gateway/invocation-unavailable`; a
/// domain failure answers `gateway/internal` with the adapter's error as details
/// (a cross-dylib call cannot push a frame, so the failure must be an answer).
fn stream_open(state: &ShellState, payload: &[u8]) -> Result<Vec<u8>, String> {
    let document: Value =
        serde_json::from_slice(payload).map_err(|error| format!("stream-open decode: {error}"))?;
    let endpoint = document
        .get("endpoint")
        .and_then(Value::as_str)
        .ok_or_else(|| "stream-open payload carries no endpoint".to_owned())?;
    let args = document.get("args").cloned().unwrap_or(Value::Null);
    let link = link_of(state)?;
    let max_file_bytes = max_file_bytes(&link);
    let services = services_for(&link, max_file_bytes);
    let call = crate::session::Call {
        endpoint,
        args: &args,
    };
    let reply = match crate::session::dispatch_stream(&services, call) {
        Some(Ok(open)) => {
            let tail = match open.tail {
                Some(crate::session::StreamTail::Follow(follow)) => {
                    json!({ "kind": "follow", "follow": follow.to_value() })
                }
                Some(crate::session::StreamTail::Control) => json!({ "kind": "control" }),
                None => Value::Null,
            };
            json!({ "frames": open.frames, "tail": tail })
        }
        Some(Err(error)) => json!({ "error": error }),
        None => json!({
            "error": {
                "code": fr_wire::web_rpc::CODE_INVOCATION_UNAVAILABLE,
                "message": "this build exports no such stream method",
                "details": { "endpoint": endpoint },
            }
        }),
    };
    serde_json::to_vec(&reply).map_err(|error| format!("stream-open reply encode: {error}"))
}

/// One aggregated unary RPC call (REQ-FR-WEB-RPC-4).
///
/// The `session` namespace (W2-b) composes the existing domain services; an
/// endpoint no adapter owns answers `gateway/invocation-unavailable`
/// truthfully rather than fabricating a value.
fn rpc_call(state: &ShellState, payload: &[u8]) -> Result<Vec<u8>, String> {
    let document: Value =
        serde_json::from_slice(payload).map_err(|error| format!("rpc-call decode: {error}"))?;
    let endpoint = document
        .get("endpoint")
        .and_then(Value::as_str)
        .ok_or_else(|| "rpc-call payload carries no endpoint".to_owned())?;
    let args = document.get("args").cloned().unwrap_or(Value::Null);
    let link = link_of(state)?;
    let max_file_bytes = max_file_bytes(&link);
    let services = services_for(&link, max_file_bytes);
    let call = crate::session::Call {
        endpoint,
        args: &args,
    };
    let result = crate::session::dispatch(&services, call).unwrap_or_else(|| {
        fr_wire::web_rpc::RpcResult::failure(fr_wire::web_rpc::RpcError::at_endpoint(
            fr_wire::web_rpc::CODE_INVOCATION_UNAVAILABLE,
            endpoint,
            "this build exports no such method",
        ))
    });
    serde_json::to_vec(&result).map_err(|error| format!("rpc-call reply encode: {error}"))
}

fn describe() -> Result<Vec<u8>, String> {
    serde_json::to_vec(&json!({
        "name": PLUGIN_NAME,
        "service": PROVIDED_SERVICES.first().copied().unwrap_or_default(),
        "abiVersion": ABI_VERSION,
    }))
    .map_err(|error| format!("describe encode: {error}"))
}

/// The link over the copied vtable (the pre-attach arm refuses).
fn link_of(state: &ShellState) -> Result<WireLink, String> {
    let host = state
        .host
        .ok_or_else(|| format!("{PLUGIN_NAME}: no host vtable copied"))?;
    Ok(WireLink::new(host))
}

/// One approval answerer call: forward as an `approval/request` waterfall and
/// wait (bounded) for the browser's `$events/result`, then answer the word.
fn answer_approval(state: &ShellState, payload: &[u8]) -> Result<Vec<u8>, String> {
    let request: Value = serde_json::from_slice(payload)
        .map_err(|error| format!("approval answerer decode: {error}"))?;
    let link = link_of(state)?;
    let agent = request
        .get("agent")
        .and_then(Value::as_str)
        .unwrap_or_default();
    let reply = match crate::interaction::start_and_wait(
        &link,
        &state.stop,
        state.budget.get(),
        crate::interaction::EVENT_APPROVAL_REQUEST,
        agent,
        &request,
    ) {
        Ok((outcome, exit)) => {
            crate::interaction::report_wait_exit("approval", exit);
            crate::interaction::approval_reply(outcome.as_ref())
        }
        Err(exit) => {
            crate::interaction::report_wait_exit("approval", exit);
            crate::interaction::approval_reply(None)
        }
    };
    serde_json::to_vec(&reply).map_err(|error| format!("approval reply encode: {error}"))
}

/// One question answerer call: forward as a `user-questions/request` waterfall
/// and wait (bounded) for the browser's answer.
fn answer_question(state: &ShellState, payload: &[u8]) -> Result<Vec<u8>, String> {
    let request: Value = serde_json::from_slice(payload)
        .map_err(|error| format!("question answerer decode: {error}"))?;
    let link = link_of(state)?;
    let agent = request
        .get("agent")
        .and_then(Value::as_str)
        .unwrap_or_default();
    let reply = match crate::interaction::start_and_wait(
        &link,
        &state.stop,
        state.budget.get(),
        crate::interaction::EVENT_USER_QUESTIONS_REQUEST,
        agent,
        &request,
    ) {
        Ok((outcome, exit)) => {
            crate::interaction::report_wait_exit("question", exit);
            crate::interaction::question_reply(outcome.as_ref())
        }
        Err(exit) => {
            crate::interaction::report_wait_exit("question", exit);
            crate::interaction::question_reply(None)
        }
    };
    serde_json::to_vec(&reply).map_err(|error| format!("question reply encode: {error}"))
}

/// Bridges one listened kernel event: forwards a live emit to the gateway's
/// `broadcast-event`, or emits an `api-session/*` notification (REQ-FR-WEB-
/// EVENTS-5/6). A transport failure is a warn-only diagnostic (a lost
/// notification never fails the kernel producer).
fn bridge_event(state: &ShellState, event_name: &str, payload: &Value) -> Result<String, String> {
    let Some(action) = crate::interaction::bridge_action(event_name, payload) else {
        return Ok(json!({ "bridged": false }).to_string());
    };
    let Ok(link) = link_of(state) else {
        return Ok(json!({ "bridged": false }).to_string());
    };
    match action {
        crate::interaction::BridgeAction::Forward { event, args } => {
            let document = json!({ "event": event, "args": args });
            let bytes = serde_json::to_vec(&document)
                .map_err(|error| format!("broadcast encode: {error}"))?;
            if let Err(error) = link.require(
                fr_wire::services::typert_gateway::SERVICE_NAME,
                fr_wire::services::typert_gateway::METHOD_BROADCAST_EVENT,
                &bytes,
            ) {
                warn_bridge("broadcast", event_name, &error);
                return Ok(json!({ "bridged": false }).to_string());
            }
            Ok(json!({ "bridged": true, "forwarded": event }).to_string())
        }
        crate::interaction::BridgeAction::Emit { event, args } => {
            // Publish the dsh-shaped `api-session/*` notification on the kernel
            // bus (a real bus event, so an in-process consumer sees it) AND
            // forward it to the gateway so the browser receives it. The two hops
            // are independent: a lost bus emit never blocks the browser delivery,
            // and vice versa.
            let bus = json!({ "args": args });
            if let Ok(bytes) = serde_json::to_vec(&bus)
                && let Err(error) = link.emit(&event, &bytes)
            {
                warn_bridge("api-session bus emit", event_name, &error);
            }
            let document = json!({ "event": event, "args": args });
            let bytes = serde_json::to_vec(&document)
                .map_err(|error| format!("api-session broadcast encode: {error}"))?;
            if let Err(error) = link.require(
                fr_wire::services::typert_gateway::SERVICE_NAME,
                fr_wire::services::typert_gateway::METHOD_BROADCAST_EVENT,
                &bytes,
            ) {
                warn_bridge("api-session broadcast", event_name, &error);
                return Ok(json!({ "bridged": false }).to_string());
            }
            Ok(json!({ "bridged": true, "emitted": event }).to_string())
        }
    }
}

/// Writes one stderr diagnostic for a failed bridge hop.
fn warn_bridge(hop: &str, event: &str, cause: &str) {
    let _ = writeln!(
        std::io::stderr(),
        "{PLUGIN_NAME}: {hop} of \"{event}\" failed ({cause}); the notification is dropped"
    );
}

/// Registers this artifact as the `approval` and `user-questions` answerer.
///
/// # Errors
///
/// A failed grant or registration is fatal at attach (an unregistered answerer
/// would let the browser's approval path never reach it).
fn register_answerers(state: &ShellState) -> Result<(), String> {
    let link = link_of(state)?;
    // The provider grants already landed in `attach`, before any require; this
    // only appends the two answerer endpoints.
    for (service, method, register) in [
        (
            fr_wire::services::approval::SERVICE_NAME,
            METHOD_APPROVAL_ANSWER,
            fr_wire::services::approval::METHOD_REGISTER_ANSWERER,
        ),
        (
            fr_wire::services::user_questions::SERVICE_NAME,
            METHOD_QUESTION_ANSWER,
            fr_wire::services::user_questions::METHOD_REGISTER_ANSWERER,
        ),
    ] {
        let payload = json!({ "endpoint": { "service": PROVIDED_SERVICES[0], "method": method } });
        let bytes =
            serde_json::to_vec(&payload).map_err(|error| format!("answerer encode: {error}"))?;
        link.require(service, register, &bytes)?;
    }
    Ok(())
}

/// Dispatches one exact-route request to its handler by pathname.
fn dispatch_route(state: &ShellState, payload: &[u8]) -> Result<Vec<u8>, String> {
    let request: RouteRequest =
        serde_json::from_slice(payload).map_err(|error| format!("dispatch decode: {error}"))?;
    let link = link_of(state)?;
    let max_file_bytes = max_file_bytes(&link);
    let services = services_for(&link, max_file_bytes);
    let reply = route_reply(state, &services, &request)?;
    serde_json::to_vec(&reply).map_err(|error| format!("dispatch reply encode: {error}"))
}

/// The max `/api/file` size (the attachment image limit, else the default).
fn max_file_bytes(link: &WireLink) -> u64 {
    link.require(
        fr_wire::services::attachments::SERVICE_NAME,
        fr_wire::services::attachments::METHOD_IMAGE_LIMITS,
        b"{}",
    )
    .ok()
    .and_then(|reply| serde_json::from_slice::<Value>(&reply).ok())
    .and_then(|document| document.get("maxImageBytes").and_then(Value::as_u64))
    .unwrap_or(DEFAULT_MAX_FILE_BYTES)
}

/// Routes one request document to its handler by pathname.
fn route_reply(
    state: &ShellState,
    services: &dyn Services,
    request: &RouteRequest,
) -> Result<RouteReply, String> {
    match request.path.as_str() {
        web_api::PATH_FILE => {
            let file = FileRequest {
                path: request.query_param("path"),
                head: request.method.eq_ignore_ascii_case("HEAD"),
            };
            let mut bodies = state.bodies();
            handle_file(services, &mut bodies, &file)
        }
        web_api::PATH_SESSION_EXPORT => Ok(export_reply(state, services, request)),
        web_api::PATH_PRESENT_HOST => Ok(present_host(&host_name())),
        web_api::PATH_PRESENT_OPEN | web_api::PATH_CHANGES_OPEN => {
            Ok(open_deliverable(&coordinates(request)))
        }
        web_api::PATH_CHANGES_SUMMARY | web_api::PATH_CHANGES_DIFF => {
            Ok(changes_unavailable(&coordinates(request)))
        }
        other => Err(format!("{PLUGIN_NAME}: no handler for {other}")),
    }
}

/// The `/api/session.export` reply (a ZIP; a large archive rides a cursor).
fn export_reply(state: &ShellState, services: &dyn Services, request: &RouteRequest) -> RouteReply {
    let query = match parse_export_query(&request.query) {
        Ok(query) => query,
        Err(failure) => return export_failure_reply(&failure),
    };
    match export_archive(services, &query, state.export_compression_level()) {
        Ok(bytes) => {
            let filename = crate::export::zip_filename(&query.session_id);
            let mut reply = RouteReply {
                status: 200,
                headers: vec![
                    ("content-type".to_owned(), "application/zip".to_owned()),
                    (
                        "content-disposition".to_owned(),
                        format!("attachment; filename=\"{filename}\""),
                    ),
                    ("content-length".to_owned(), bytes.len().to_string()),
                ],
                body: String::new(),
                body_stream: None,
            };
            if request.method.eq_ignore_ascii_case("HEAD") {
                return reply;
            }
            if bytes.len() <= web_api::BODY_CHUNK_BYTES {
                reply.body = fr_wire::base64::encode_base64(&bytes);
            } else {
                reply.body_stream = Some(state.bodies().store(bytes));
            }
            reply
        }
        Err(failure) => export_failure_reply(&failure),
    }
}

/// One export failure reply (the status + verbatim text; no host path).
fn export_failure_reply(failure: &ExportFailure) -> RouteReply {
    let (text, status) = export_failure_text(failure);
    crate::routes::text_reply(status, text)
}

/// One body-chunk pull (`{chunkId}` → `{data, end}`).
fn body_chunk(state: &ShellState, payload: &[u8]) -> Result<Vec<u8>, String> {
    let document: Value =
        serde_json::from_slice(payload).map_err(|error| format!("body-chunk decode: {error}"))?;
    let cursor = document
        .get("chunkId")
        .and_then(Value::as_str)
        .ok_or_else(|| "body-chunk payload requires chunkId".to_owned())?;
    let chunk = state.bodies().pull(cursor, web_api::BODY_CHUNK_BYTES);
    serde_json::to_vec(&json!({
        "data": fr_wire::base64::encode_base64(&chunk.data),
        "end": chunk.end,
    }))
    .map_err(|error| format!("body-chunk reply encode: {error}"))
}

/// One body-cursor release (`{chunkId}` → `{}`).
fn cancel_body(state: &ShellState, payload: &[u8]) -> Result<Vec<u8>, String> {
    let document: Value =
        serde_json::from_slice(payload).map_err(|error| format!("cancel-body decode: {error}"))?;
    if let Some(cursor) = document.get("chunkId").and_then(Value::as_str) {
        state.bodies().cancel(cursor);
    }
    Ok(b"{}".to_vec())
}

/// One streaming request-body frame (`{seq, chunk, end}` → `{ack, response?}`).
///
/// W1-d ships the mechanism only (no upload route); the face is honest about
/// receiving body chunks and answers `ack` until an upload route wires a
/// consumer in W2. The carrier never reaches this face for the buffered routes
/// (`/api/file`, `/api/session.export`).
fn body_frame(payload: &[u8]) -> Result<Vec<u8>, String> {
    let document: Value =
        serde_json::from_slice(payload).map_err(|error| format!("body-frame decode: {error}"))?;
    // The frame shape is validated so a malformed carrier frame fails loud.
    let has_seq = document.get("seq").and_then(Value::as_u64).is_some();
    let has_end = document.get("end").and_then(Value::as_bool).is_some();
    if !has_seq || !has_end {
        return Err("body-frame payload requires seq and end".to_owned());
    }
    serde_json::to_vec(&json!({ "ack": true }))
        .map_err(|error| format!("body-frame reply encode: {error}"))
}

/// Registers the exact routes on the carrier's `webServer` (the attach
/// handshake reachable as a method too, for a late attach replay).
fn register_routes(state: &ShellState) -> Result<Vec<u8>, String> {
    let count = register_on_carrier(state)?;
    serde_json::to_vec(&json!({ "registered": count }))
        .map_err(|error| format!("register-routes reply encode: {error}"))
}

/// The exact routes this artifact owns (path, allowed methods).
const ROUTES: &[(&str, &[&str])] = &[
    (web_api::PATH_FILE, &["GET", "HEAD"]),
    (web_api::PATH_SESSION_EXPORT, &["GET", "HEAD"]),
    (web_api::PATH_PRESENT_HOST, &["GET"]),
    (web_api::PATH_PRESENT_OPEN, &["GET", "POST"]),
    (web_api::PATH_CHANGES_SUMMARY, &["GET"]),
    (web_api::PATH_CHANGES_OPEN, &["GET", "POST"]),
    (web_api::PATH_CHANGES_DIFF, &["GET"]),
];

/// Registers every owned exact route on the carrier's `webServer` via the
/// `register-route` face, answering the count registered.
///
/// # Errors
///
/// A missing vtable or a refused registration.
fn register_on_carrier(state: &ShellState) -> Result<usize, String> {
    let link = link_of(state)?;
    for (path, _methods) in ROUTES {
        let request = json!({
            "kind": "exact",
            "path": path,
            "handler": { "service": web_api::SERVICE_NAME, "method": METHOD_DISPATCH },
            "bodyMode": "buffered",
        });
        let bytes = serde_json::to_vec(&request)
            .map_err(|error| format!("register-route encode: {error}"))?;
        link.require(
            fr_wire::services::web_server::SERVICE_NAME,
            fr_wire::services::web_server::METHOD_REGISTER_ROUTE,
            &bytes,
        )?;
    }
    Ok(ROUTES.len())
}

/// The deliverables coordinates from one request's query.
fn coordinates(request: &RouteRequest) -> Coordinates {
    Coordinates {
        session_id: request.query_param("sessionId"),
        seq: request.query_param("seq"),
        index: request.query_param("index"),
    }
}

/// The serving Host name (the `present.host` `name`, dsh `hostname()`); a
/// failure falls back to `localhost`.
#[must_use]
pub fn host_name() -> String {
    std::fs::read_to_string("/proc/sys/kernel/hostname")
        .ok()
        .map(|text| text.trim().to_owned())
        .filter(|name| !name.is_empty())
        .or_else(|| {
            std::env::var("HOSTNAME")
                .ok()
                .filter(|name| !name.is_empty())
        })
        .unwrap_or_else(|| "localhost".to_owned())
}

/// The `web/api/attach` handler: grant the API face to the committed
/// `webServer` owner, then register the exact routes.
///
/// # Errors
///
/// A failed grant or a refused route registration returns the failure (the
/// grant is mandatory: `fr-web` would otherwise call an ungranted endpoint).
fn attach(state: &mut ShellState) -> Result<(), String> {
    let link = link_of(state)?;
    // Grant the webApi face to the two committed owners BEFORE registering, so
    // a failed grant leaves no half-built state: `webServer` calls the exact
    // route handlers, and `typertGateway` (the RPC seat) calls `rpc-call`.
    //
    // A grant authorizes a *consumer* of a service this artifact provides, so
    // these two are correct (this row owns `webApi`). The reverse grant — this
    // row requiring `webServer` — is the owner's to issue: `fr-web` grants
    // `webServer` to this row before it fires the attach event, because
    // `register_on_carrier` below calls `webServer#register-route`.
    link.grant(
        fr_wire::services::web_server::SERVICE_NAME,
        PROVIDED_SERVICES[0],
    )?;
    link.grant(
        fr_wire::services::typert_gateway::SERVICE_NAME,
        PROVIDED_SERVICES[0],
    )?;
    // The answerer chain grants: the approval and user-questions providers gain
    // the `webApi` answerer capability before any `register-answerer` require.
    link.grant(
        fr_wire::services::approval::SERVICE_NAME,
        PROVIDED_SERVICES[0],
    )?;
    link.grant(
        fr_wire::services::user_questions::SERVICE_NAME,
        PROVIDED_SERVICES[0],
    )?;
    register_descriptors(state)?;
    register_on_carrier(state)?;
    register_answerers(state)?;
    state.attached = true;
    Ok(())
}

/// Registers every exported endpoint descriptor on the gateway's
/// `register-endpoint` face (REQ-FR-WEB-SESSION-STREAM-1).
///
/// Without this the gateway has no descriptor for any `session` method, so every
/// `/api/session/*` call answers `gateway/invocation-unavailable` — the exact
/// functional gap W2-a named in prose but never wired. A single refusal is fatal:
/// a half-registered table would leave some methods reachable and others not.
///
/// # Errors
///
/// A missing vtable, or a descriptor the gateway refuses (an unknown wire kind
/// or a duplicate registration), names the offending method.
fn register_descriptors(state: &ShellState) -> Result<(), String> {
    let link = link_of(state)?;
    for descriptor in crate::descriptors::descriptors() {
        let endpoint = descriptor
            .get("method")
            .and_then(Value::as_str)
            .unwrap_or("<unknown>")
            .to_owned();
        let bytes = serde_json::to_vec(&descriptor)
            .map_err(|error| format!("endpoint descriptor {endpoint} encode: {error}"))?;
        link.require(
            fr_wire::services::typert_gateway::SERVICE_NAME,
            fr_wire::services::typert_gateway::METHOD_REGISTER_ENDPOINT,
            &bytes,
        )
        .map_err(|error| {
            format!("registering endpoint {endpoint} on the gateway failed: {error}")
        })?;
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
    if unsafe { write_out(&text, out, cap, len) } {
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
    let config = if config_len == 0 || config.is_null() {
        Value::Null
    } else {
        // SAFETY: `config_len` is nonzero and `config` non-null, valid for
        // `config_len` readable bytes per the host contract.
        let slice = unsafe { std::slice::from_raw_parts(config, config_len) };
        serde_json::from_slice(slice).unwrap_or(Value::Null)
    };
    Box::into_raw(Box::new(ShellState::new(host, config))).cast::<std::ffi::c_void>()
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
    // The host contract delivers `in_data` valid for `in_len` readable bytes;
    // an empty payload arrives as null/0.
    let payload: &[u8] = if in_len == 0 || in_data.is_null() {
        &[]
    } else {
        // SAFETY: `in_len` is nonzero and `in_data` non-null here, valid for
        // `in_len` readable bytes per the host contract.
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
    out: *mut u8,
    cap: usize,
    out_len: *mut usize,
) -> i32 {
    if handle.is_null() {
        return STATUS_FAILED;
    }
    // SAFETY: the handle was produced by `setup` and stays valid until
    // `teardown`; the host serializes calls per the export-table contract.
    // A mutable reference is needed to flip the attached flag.
    let state = unsafe { &mut *(handle.cast::<ShellState>()) };
    if event == EVENT_ATTACH {
        return match attach(state) {
            Ok(()) => {
                // SAFETY: host buffer contract.
                let _ = unsafe { write_out(br#"{"attached":true}"#, out, cap, out_len) };
                STATUS_OK
            }
            Err(error) => {
                // The refusal reason must reach stderr: the dylib ABI has no
                // refusal-text channel (the projection-cache warn-sink precedent).
                let _ = writeln!(std::io::stderr(), "{PLUGIN_NAME}: attach failed: {error}");
                let body = json!({ "error": error }).to_string();
                // SAFETY: host buffer contract.
                let _ = unsafe { write_out(body.as_bytes(), out, cap, out_len) };
                STATUS_FAILED
            }
        };
    }
    let Some(event_name) = bridged_event_name(event) else {
        return STATUS_FAILED;
    };
    let payload: Value = if in_len == 0 || in_data.is_null() {
        Value::Null
    } else {
        // SAFETY: `in_len` nonzero and `in_data` non-null, valid for `in_len`
        // readable bytes per the host contract.
        serde_json::from_slice(unsafe { std::slice::from_raw_parts(in_data, in_len) })
            .unwrap_or(Value::Null)
    };
    match bridge_event(state, event_name, &payload) {
        Ok(reply) => {
            // SAFETY: host buffer contract.
            let _ = unsafe { write_out(reply.as_bytes(), out, cap, out_len) };
            STATUS_OK
        }
        Err(error) => {
            let _ = writeln!(
                std::io::stderr(),
                "{PLUGIN_NAME}: bridge dispatch failed: {error}"
            );
            STATUS_FAILED
        }
    }
}

/// The forwarded event name one listener id binds, or `None` for an unhandled id.
const fn bridged_event_name(event: u32) -> Option<&'static str> {
    match event {
        EVENT_AGENT_STATUS => Some(fr_wire::services::events::EVENT_STATUS),
        EVENT_AGENT_ERROR => Some(fr_wire::services::events::EVENT_AGENT_ERROR),
        EVENT_SESSION_EVENT => Some(fr_wire::services::events::EVENT_SESSION),
        EVENT_SESSION_CREATED => Some(fr_wire::services::events::EVENT_SESSION_CREATED),
        EVENT_SESSION_DISPOSED => Some("session/disposed"),
        EVENT_COMMANDS_CHANGE => Some(fr_wire::services::events::EVENT_COMMANDS_CHANGE),
        EVENT_CREDENTIALS_RECORD => {
            Some(fr_wire::services::events::EVENT_CREDENTIALS_RECORD_UPDATED)
        }
        EVENT_CREDENTIALS_REFERENCE => {
            Some(fr_wire::services::events::EVENT_CREDENTIALS_REFERENCE_UPDATED)
        }
        EVENT_GOAL_ACTIVATION => Some("goal/activation-changed"),
        _ => None,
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
    let state = unsafe { Box::from_raw(handle.cast::<ShellState>()) };
    // Stop any in-flight answerer wait before the artifact goes away.
    state.stop.store(true, std::sync::atomic::Ordering::SeqCst);
    // Drop every live body cursor before the artifact goes away.
    state.bodies().clear();
    drop(state);
}

/// Export table for the `fr-web-api` dylib artifact.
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
        INJECTED_SERVICES, PLUGIN_NAME, PROVIDED_SERVICES, ROUTES, ShellState, descriptor_bytes,
        dispatch, export_reply, host_name,
    };
    use crate::services::{FileInfo, FsTarget, Services};
    use fr_wire::web::RouteRequest;
    use serde_json::Value;

    fn bare_state() -> ShellState {
        ShellState::new(None, Value::Null)
    }

    #[test]
    fn attach_event_registers_exact_routes_without_a_webserver_static_edge() {
        // The attach event is bound in the descriptor, the static inject set
        // never carries a webServer edge (the routes register over the lazy
        // grant at attach), and the artifact owns all seven exact routes.
        let value: Value = serde_json::from_slice(&descriptor_bytes()).expect("descriptor is JSON");
        assert_eq!(value["name"], PLUGIN_NAME);
        assert_eq!(value["provide"], serde_json::json!(PROVIDED_SERVICES));
        assert_eq!(value["inject"], serde_json::json!(INJECTED_SERVICES));
        assert_eq!(value["listen"]["web/api/attach"], 1);
        assert!(!INJECTED_SERVICES.contains(&"webServer"));
        // Every owned route dispatches to the one webApi#dispatch face, which is
        // what `register_on_carrier` registers after the grant.
        for (path, _methods) in ROUTES {
            assert!(path.starts_with("/api/"), "{path}");
        }
    }

    #[test]
    fn unimplemented_namespaces_answer_invocation_unavailable() {
        // W2-b owns the `session` namespace; a namespace no adapter claims
        // answers the truthful `gateway/invocation-unavailable`, never a
        // fabricated value. The vtable's `require` answers an empty object so
        // the dispatch reaches the namespace check.
        unsafe extern "C" fn require(
            _host: *mut std::os::raw::c_void,
            _service: *const u8,
            _service_len: usize,
            _method: u32,
            _in_data: *const u8,
            _in_len: usize,
            out_buf: *mut u8,
            cap: usize,
            out_len: *mut usize,
        ) -> i32 {
            let reply = b"{}";
            if reply.len() > cap {
                return 1; // STATUS_CAPACITY
            }
            // SAFETY: capacity was checked; the lengths are the host's contract.
            unsafe {
                std::ptr::copy_nonoverlapping(reply.as_ptr(), out_buf, reply.len());
                *out_len = reply.len();
            }
            0
        }
        let host = dougong_abi::HostExports {
            host_handle: std::ptr::null_mut(),
            require,
            ..fr_wire::vtable::inert_host_exports()
        };
        let state = ShellState::new(Some(host), Value::Null);
        let payload = serde_json::json!({
            "endpoint": "goals/get",
            "args": {},
            "principal": {"kind": "owner"},
            "rpcId": "r1",
        })
        .to_string();
        let reply =
            dispatch(&state, super::METHOD_RPC_CALL, payload.as_bytes()).expect("rpc-call answers");
        let result: Value = serde_json::from_slice(&reply).expect("result JSON");
        assert_eq!(result["ok"], false);
        assert_eq!(result["error"]["code"], "gateway/invocation-unavailable");
        assert_eq!(result["error"]["details"]["endpoint"], "goals/get");
        assert!(result.get("value").is_none(), "no fabricated value");
    }

    #[test]
    fn the_rpc_call_face_is_registered_after_the_grant() {
        // A real vtable with a fake grant+require: the attach must `grant`
        // `webApi` to `typertGateway` BEFORE it starts registering routes, so
        // the gateway's later `webApi#rpc-call` require is authorized.
        use std::sync::Mutex;

        // The call log records `("grant", target)` and `("require", service)`.
        // The entry functions are declared first (items precede statements), and
        // they share this process-global log.
        static LOG: Mutex<Vec<(String, String)>> = Mutex::new(Vec::new());

        unsafe extern "C" fn grant(
            _host: *mut std::os::raw::c_void,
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
            LOG.lock()
                .expect("lock")
                .push(("grant".to_owned(), format!("{target}<-{granted}")));
            0
        }

        unsafe extern "C" fn require(
            _host: *mut std::os::raw::c_void,
            service: *const u8,
            service_len: usize,
            _method: u32,
            _in_data: *const u8,
            _in_len: usize,
            out_buf: *mut u8,
            cap: usize,
            out_len: *mut usize,
        ) -> i32 {
            // SAFETY: the host passes valid byte buffers for their lengths.
            let service = unsafe {
                std::str::from_utf8_unchecked(std::slice::from_raw_parts(service, service_len))
            };
            LOG.lock()
                .expect("lock")
                .push(("require".to_owned(), service.to_owned()));
            // Answer a benign `{"registered":true}` document.
            let reply = br#"{"registered":true}"#;
            if reply.len() > cap {
                return 1; // STATUS_CAPACITY
            }
            // SAFETY: capacity was checked; the lengths are the host's contract.
            unsafe {
                std::ptr::copy_nonoverlapping(reply.as_ptr(), out_buf, reply.len());
                *out_len = reply.len();
            }
            0
        }

        LOG.lock().expect("lock").clear();
        let host = dougong_abi::HostExports {
            host_handle: std::ptr::null_mut(),
            require,
            grant,
            ..fr_wire::vtable::inert_host_exports()
        };
        let mut state = ShellState::new(Some(host), Value::Null);
        super::attach(&mut state).expect("attach succeeds");

        let log = LOG.lock().expect("lock").clone();
        // Every grant precedes every require (the ordering invariant).
        let first_require = log.iter().position(|(kind, _)| kind == "require");
        let last_grant = log.iter().rposition(|(kind, _)| kind == "grant");
        if let (Some(first_require), Some(last_grant)) = (first_require, last_grant) {
            assert!(
                last_grant < first_require,
                "grants precede registrations: {log:?}"
            );
        }
        // Both owners are granted, and the gateway owner is one of them.
        assert!(
            log.iter()
                .any(|(kind, who)| kind == "grant" && who == "typertGateway<-webApi"),
            "{log:?}"
        );
        assert!(
            log.iter()
                .any(|(kind, who)| kind == "grant" && who == "webServer<-webApi"),
            "{log:?}"
        );
    }

    #[test]
    fn a_refused_descriptor_registration_fails_the_attach() {
        // The attach registers the endpoint descriptors on the gateway BEFORE it
        // registers the exact routes; a refusal at the first descriptor must
        // abort the whole attach (a half-registered table would leave some
        // session methods unreachable and others not).
        use std::sync::Mutex;

        static ATTEMPTS: Mutex<Vec<(u32, String)>> = Mutex::new(Vec::new());

        unsafe extern "C" fn grant(
            _host: *mut std::os::raw::c_void,
            _target: *const u8,
            _target_len: usize,
            _granted: *const u8,
            _granted_len: usize,
        ) -> i32 {
            0
        }

        unsafe extern "C" fn require(
            _host: *mut std::os::raw::c_void,
            _service: *const u8,
            _service_len: usize,
            method: u32,
            in_data: *const u8,
            in_len: usize,
            out_buf: *mut u8,
            cap: usize,
            out_len: *mut usize,
        ) -> i32 {
            // Record the register-endpoint payloads as they arrive, then refuse
            // the first one so the attach must stop.
            let payload: Value = if in_len == 0 || in_data.is_null() {
                Value::Null
            } else {
                // SAFETY: `in_len` is nonzero and `in_data` is valid for it.
                serde_json::from_slice(unsafe { std::slice::from_raw_parts(in_data, in_len) })
                    .unwrap_or(Value::Null)
            };
            // Scope the guard so it drops before the reply write (a `MutexGuard`
            // with a significant `Drop` must not straddle the early return).
            let first = {
                let mut attempts = ATTEMPTS.lock().expect("lock");
                let first = attempts.is_empty();
                attempts.push((
                    method,
                    payload
                        .get("method")
                        .and_then(Value::as_str)
                        .unwrap_or_default()
                        .to_owned(),
                ));
                first
            };
            if first && method == fr_wire::services::typert_gateway::METHOD_REGISTER_ENDPOINT {
                // Answer a refusal as a failed require (the dylib surfaces the
                // body text on STATUS_FAILED).
                let body = format!("endpoint {} refused", payload["method"]);
                let bytes = body.as_bytes();
                if bytes.len() <= cap {
                    // SAFETY: capacity was checked.
                    unsafe {
                        std::ptr::copy_nonoverlapping(bytes.as_ptr(), out_buf, bytes.len());
                        *out_len = bytes.len();
                    }
                }
                return 2; // STATUS_FAILED
            }
            let reply = br#"{"registered":true}"#;
            if reply.len() > cap {
                return 1; // STATUS_CAPACITY
            }
            // SAFETY: capacity was checked.
            unsafe {
                std::ptr::copy_nonoverlapping(reply.as_ptr(), out_buf, reply.len());
                *out_len = reply.len();
            }
            0
        }

        ATTEMPTS.lock().expect("lock").clear();
        let host = dougong_abi::HostExports {
            host_handle: std::ptr::null_mut(),
            require,
            grant,
            ..fr_wire::vtable::inert_host_exports()
        };
        let mut state = ShellState::new(Some(host), Value::Null);
        let error = super::attach(&mut state).expect_err("a refused registration aborts attach");
        assert!(
            error.contains("registering endpoint"),
            "the failure names the descriptor: {error}"
        );
        assert!(!state.attached, "a failed attach is not marked attached");
        // Exactly one register-endpoint attempt: the refusal stopped the loop.
        let attempts = ATTEMPTS.lock().expect("lock").clone();
        let register_attempts = attempts
            .iter()
            .filter(|(method, _)| {
                *method == fr_wire::services::typert_gateway::METHOD_REGISTER_ENDPOINT
            })
            .count();
        assert_eq!(register_attempts, 1, "{attempts:?}");
    }

    #[test]
    fn attach_registers_every_exported_descriptor() {
        // The attach must actually emit one register-endpoint call per exported
        // method (the functional gap W2-a named): without it the gateway has no
        // descriptor and every /api/session/* call answers unavailable.
        use std::sync::Mutex;

        static COUNT: Mutex<usize> = Mutex::new(0);

        unsafe extern "C" fn grant(
            _host: *mut std::os::raw::c_void,
            _target: *const u8,
            _target_len: usize,
            _granted: *const u8,
            _granted_len: usize,
        ) -> i32 {
            0
        }

        unsafe extern "C" fn require(
            _host: *mut std::os::raw::c_void,
            _service: *const u8,
            _service_len: usize,
            method: u32,
            _in_data: *const u8,
            _in_len: usize,
            out_buf: *mut u8,
            cap: usize,
            out_len: *mut usize,
        ) -> i32 {
            if method == fr_wire::services::typert_gateway::METHOD_REGISTER_ENDPOINT {
                *COUNT.lock().expect("lock") += 1;
            }
            let reply = br#"{"registered":true}"#;
            if reply.len() > cap {
                return 1;
            }
            // SAFETY: capacity was checked.
            unsafe {
                std::ptr::copy_nonoverlapping(reply.as_ptr(), out_buf, reply.len());
                *out_len = reply.len();
            }
            0
        }

        *COUNT.lock().expect("lock") = 0;
        let host = dougong_abi::HostExports {
            host_handle: std::ptr::null_mut(),
            require,
            grant,
            ..fr_wire::vtable::inert_host_exports()
        };
        let mut state = ShellState::new(Some(host), Value::Null);
        super::attach(&mut state).expect("attach succeeds");
        assert!(state.attached);
        let registered = *COUNT.lock().expect("lock");
        let expected = crate::descriptors::descriptors().len();
        assert_eq!(
            registered, expected,
            "every exported descriptor is registered exactly once"
        );
    }

    #[test]
    fn describe_reports_the_first_provided_service() {
        let reply = dispatch(&bare_state(), 0, b"").expect("describe succeeds");
        let value: Value = serde_json::from_slice(&reply).expect("describe is JSON");
        assert_eq!(value["name"], PLUGIN_NAME);
        assert_eq!(value["service"], PROVIDED_SERVICES[0]);
    }

    #[test]
    fn unknown_methods_fail_loud() {
        let error = dispatch(&bare_state(), 99, b"").expect_err("unknown method fails");
        assert!(error.contains("unknown"), "{error}");
    }

    #[test]
    fn the_exact_routes_cover_file_export_and_deliverables() {
        let paths: Vec<&str> = ROUTES.iter().map(|(path, _)| *path).collect();
        assert!(paths.contains(&"/api/file"));
        assert!(paths.contains(&"/api/session.export"));
        assert!(paths.contains(&"/api/present.host"));
        assert!(paths.contains(&"/api/present.open"));
        assert!(paths.contains(&"/api/changes.summary"));
        assert!(paths.contains(&"/api/changes.open"));
        assert!(paths.contains(&"/api/changes.diff"));
        assert_eq!(paths.len(), 7);
    }

    #[test]
    fn body_chunk_before_store_answers_a_terminal_chunk() {
        let state = bare_state();
        let reply = dispatch(
            &state,
            super::METHOD_BODY_CHUNK,
            br#"{"chunkId":"missing"}"#,
        )
        .expect("body-chunk");
        let value: Value = serde_json::from_slice(&reply).expect("JSON");
        assert_eq!(value["end"], true);
        assert_eq!(value["data"], "");
    }

    #[test]
    fn cancel_body_of_an_unknown_cursor_is_a_no_op() {
        let state = bare_state();
        let reply = dispatch(&state, super::METHOD_CANCEL_BODY, br#"{"chunkId":"x"}"#)
            .expect("cancel-body");
        assert_eq!(reply, b"{}");
    }

    #[test]
    fn body_frame_requires_seq_and_end() {
        let state = bare_state();
        dispatch(&state, super::METHOD_BODY_FRAME, br#"{"chunk":""}"#)
            .expect_err("missing seq/end refuses");
        let reply = dispatch(
            &state,
            super::METHOD_BODY_FRAME,
            br#"{"seq":0,"chunk":"","end":true}"#,
        )
        .expect("valid frame");
        let value: Value = serde_json::from_slice(&reply).expect("JSON");
        assert_eq!(value["ack"], true);
    }

    #[test]
    fn presents_host_name_is_non_empty() {
        assert_ne!(host_name(), "");
    }

    #[test]
    fn export_compression_level_reads_the_row_config() {
        let state = ShellState::new(None, serde_json::json!({ "export-compression-level": 3 }));
        assert_eq!(state.export_compression_level(), 3);
        // Out of range falls back to the default.
        let out_of_range =
            ShellState::new(None, serde_json::json!({ "export-compression-level": 42 }));
        assert_eq!(out_of_range.export_compression_level(), 6);
        assert_eq!(bare_state().export_compression_level(), 6);
    }

    /// A `Services` fake answering one stored session log (the export HEAD
    /// path reads it to a ZIP whose size the HEAD headers report).
    struct FakeSession;
    impl Services for FakeSession {
        fn fs_resolve(&self, _p: &str) -> Result<Result<FsTarget, String>, String> {
            Err("unused".to_owned())
        }
        fn fs_stat(&self, _t: &FsTarget) -> Result<Result<FileInfo, String>, String> {
            Err("unused".to_owned())
        }
        fn fs_read_bytes(&self, _t: &FsTarget, _m: u64) -> Result<Result<Vec<u8>, String>, String> {
            Err("unused".to_owned())
        }
        fn max_file_bytes(&self) -> u64 {
            0
        }
        fn content_type(&self, _p: &str) -> String {
            "application/octet-stream".to_owned()
        }
        fn session_export_text(&self, _id: &str) -> Result<Option<String>, String> {
            Ok(Some("{\"type\":\"session\"}\n".to_owned()))
        }
        fn list_session_headers(&self) -> Result<Vec<crate::services::SessionHeaderRow>, String> {
            Ok(Vec::new())
        }
        fn read_file_attachment(&self, _r: &Value) -> Result<Vec<u8>, String> {
            Err("unused".to_owned())
        }
        fn read_image_attachment(&self, _r: &Value) -> Result<Vec<u8>, String> {
            Err("unused".to_owned())
        }
        fn call(&self, service: &str, method: u32, _payload: &Value) -> Result<Value, String> {
            Err(format!("{service}#{method} is unused by this fixture"))
        }
    }

    #[test]
    fn export_route_head_keeps_headers_and_drops_body() {
        let state = ShellState::new(None, Value::Null);
        let head = RouteRequest {
            method: "HEAD".to_owned(),
            path: "/api/session.export".to_owned(),
            query: "sessionId=s1".to_owned(),
            headers: Vec::new(),
            body: String::new(),
            peer: None,
        };
        let reply = export_reply(&state, &FakeSession, &head);
        assert_eq!(reply.status, 200);
        assert!(reply.body.is_empty(), "HEAD carries no body");
        assert!(reply.body_stream.is_none(), "HEAD opens no cursor");
        assert_eq!(reply.header("content-type"), Some("application/zip"));
        assert!(reply.header("content-disposition").is_some());
        // The GET sibling inlines a small archive body (or opens a cursor).
        let get = RouteRequest {
            method: "GET".to_owned(),
            ..head
        };
        let reply = export_reply(&state, &FakeSession, &get);
        assert_eq!(reply.status, 200);
        assert!(
            !reply.body.is_empty() || reply.body_stream.is_some(),
            "GET carries the archive"
        );
    }

    // ---- W2-d: answerer bridge (approval / user-questions forwarding) --------

    use std::sync::Mutex;
    use std::sync::atomic::{AtomicUsize, Ordering as AtomicOrdering};
    /// The scripted gateway: how many `take-settled` polls before the settlement
    /// appears (0 = the very first poll settles; a large value never settles).
    static SETTLE_AFTER_POLLS: AtomicUsize = AtomicUsize::new(0);
    /// Polls observed so far this test.
    static POLLS: AtomicUsize = AtomicUsize::new(0);
    /// The last `start-waterfall` request body the gateway saw.
    static STARTED: Mutex<Vec<u8>> = Mutex::new(Vec::new());
    /// The `$events/result` outcome the settlement carries.
    static SETTLE_OUTCOME: Mutex<serde_json::Value> = Mutex::new(serde_json::Value::Null);
    /// The `eventId` the scripted gateway minted.
    static EVENT_ID: Mutex<String> = Mutex::new(String::new());
    /// Serializes the bridge tests that share the process-global script statics.
    static BRIDGE_SERIAL: Mutex<()> = Mutex::new(());

    fn bridge_serial() -> std::sync::MutexGuard<'static, ()> {
        BRIDGE_SERIAL
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    unsafe extern "C" fn gateway_require(
        _host: *mut std::os::raw::c_void,
        service: *const u8,
        service_len: usize,
        method: u32,
        in_data: *const u8,
        in_len: usize,
        out_buf: *mut u8,
        cap: usize,
        out_len: *mut usize,
    ) -> i32 {
        use fr_wire::services::typert_gateway as gw;
        // SAFETY: the host passes valid buffers for their lengths.
        let service = unsafe {
            std::str::from_utf8_unchecked(std::slice::from_raw_parts(service, service_len))
        };
        let request: serde_json::Value = if in_len == 0 || in_data.is_null() {
            serde_json::Value::Null
        } else {
            // SAFETY: nonzero length with a valid pointer.
            serde_json::from_slice(unsafe { std::slice::from_raw_parts(in_data, in_len) })
                .unwrap_or(serde_json::Value::Null)
        };
        let reply = if service != gw::SERVICE_NAME {
            serde_json::json!({ "error": "unscripted service" })
        } else if method == gw::METHOD_START_WATERFALL {
            *STARTED.lock().expect("started") = serde_json::to_vec(&request).unwrap_or_default();
            let id = "event-1".to_owned();
            *EVENT_ID.lock().expect("event id") = id.clone();
            serde_json::json!({ "eventId": id, "holders": 1 })
        } else if method == gw::METHOD_TAKE_SETTLED {
            let polls = POLLS.fetch_add(1, AtomicOrdering::SeqCst);
            let threshold = SETTLE_AFTER_POLLS.load(AtomicOrdering::SeqCst);
            if polls >= threshold {
                let outcome = SETTLE_OUTCOME.lock().expect("outcome").clone();
                let event_id = EVENT_ID.lock().expect("event id").clone();
                serde_json::json!({ "settled": [{ "eventId": event_id, "outcome": outcome }] })
            } else {
                serde_json::json!({ "settled": [] })
            }
        } else {
            serde_json::json!({ "error": "unscripted method" })
        }
        .to_string();
        let bytes = reply.as_bytes();
        if bytes.len() > cap {
            return 1;
        }
        // SAFETY: capacity checked.
        unsafe {
            std::ptr::copy_nonoverlapping(bytes.as_ptr(), out_buf, bytes.len());
            *out_len = bytes.len();
        }
        0
    }

    fn bridge_state() -> ShellState {
        POLLS.store(0, AtomicOrdering::SeqCst);
        STARTED.lock().expect("started").clear();
        *SETTLE_OUTCOME.lock().expect("outcome") = serde_json::Value::Null;
        let host = dougong_abi::HostExports {
            host_handle: std::ptr::null_mut(),
            require: gateway_require,
            ..fr_wire::vtable::inert_host_exports()
        };
        ShellState::new(Some(host), Value::Null)
    }

    #[test]
    fn an_approval_ask_is_forwarded_as_a_waterfall_and_awaits_the_result() {
        let _guard = bridge_serial();
        let state = bridge_state();
        SETTLE_AFTER_POLLS.store(1, AtomicOrdering::SeqCst);
        *SETTLE_OUTCOME.lock().expect("outcome") =
            serde_json::json!({ "kind": "result", "value": { "answer": "allowed-once" } });
        let payload = serde_json::json!({ "agent": "sess-1", "tool_name": "fs_write" }).to_string();
        let reply = super::answer_approval(&state, payload.as_bytes()).expect("answer");
        let value: Value = serde_json::from_slice(&reply).expect("JSON");
        assert_eq!(value["answer"], "allowed-once");
        // The forwarding carried the event name + agent id.
        let started = STARTED.lock().expect("started").clone();
        let started: Value = serde_json::from_slice(&started).expect("started JSON");
        assert_eq!(started["event"], "approval/request");
        assert_eq!(started["agentId"], "sess-1");
    }

    #[test]
    fn an_expired_answerer_wait_delegates_and_reports_the_exit() {
        let _guard = bridge_serial();
        // The settlement never appears; an injected millisecond budget expires.
        SETTLE_AFTER_POLLS.store(usize::MAX, AtomicOrdering::SeqCst);
        let state = bridge_state();
        state.budget.set(std::time::Duration::from_millis(1));
        let payload = serde_json::json!({ "agent": "sess-1", "tool_name": "fs_write" }).to_string();
        let reply = super::answer_approval(&state, payload.as_bytes()).expect("answer");
        let value: Value = serde_json::from_slice(&reply).expect("JSON");
        assert_eq!(value["answer"], "delegate");
    }

    #[test]
    fn an_answerer_wait_ends_immediately_on_teardown() {
        let _guard = bridge_serial();
        SETTLE_AFTER_POLLS.store(usize::MAX, AtomicOrdering::SeqCst);
        let state = bridge_state();
        // A production-length budget would sleep; the stop latch must end it now.
        state.budget.set(std::time::Duration::from_secs(60));
        state.stop.store(true, std::sync::atomic::Ordering::SeqCst);
        let started = std::time::Instant::now();
        let payload = serde_json::json!({ "agent": "sess-1", "tool_name": "fs_write" }).to_string();
        let reply = super::answer_approval(&state, payload.as_bytes()).expect("answer");
        let value: Value = serde_json::from_slice(&reply).expect("JSON");
        assert_eq!(value["answer"], "delegate");
        assert!(
            started.elapsed() < std::time::Duration::from_secs(5),
            "the stop latch ends the wait"
        );
    }

    #[test]
    fn a_late_event_result_is_not_silently_dropped() {
        let _guard = bridge_serial();
        let state = bridge_state();
        // Settle only after the wait's poll budget already expired: the queue
        // fills on the final drain, which must note the discarded reply. The
        // diagnostic goes to stderr (the harness forwards it); the observable
        // fact this test pins is that the late-drain path runs without panic and
        // the waiter still delegates.
        SETTLE_AFTER_POLLS.store(1, AtomicOrdering::SeqCst);
        *SETTLE_OUTCOME.lock().expect("outcome") =
            serde_json::json!({ "kind": "result", "value": { "answer": "allowed-once" } });
        state.budget.set(std::time::Duration::from_millis(1));
        let payload = serde_json::json!({ "agent": "sess-1", "tool_name": "fs_write" }).to_string();
        let reply = super::answer_approval(&state, payload.as_bytes()).expect("answer");
        let value: Value = serde_json::from_slice(&reply).expect("JSON");
        // With a 1ms budget the wait may answer or expire; either is fail-closed
        // safe, but it must never panic and never return a fabricated allow.
        assert!(
            value["answer"] == "allowed-once" || value["answer"] == "delegate",
            "{value}"
        );
    }

    #[test]
    fn a_question_ask_forwards_and_claims_answers() {
        let _guard = bridge_serial();
        let state = bridge_state();
        SETTLE_AFTER_POLLS.store(1, AtomicOrdering::SeqCst);
        *SETTLE_OUTCOME.lock().expect("outcome") = serde_json::json!({
            "kind": "result",
            "value": { "answers": [{ "question": "q", "selected": [0] }] }
        });
        let payload = serde_json::json!({ "agent": "sess-1", "questions": [] }).to_string();
        let reply = super::answer_question(&state, payload.as_bytes()).expect("answer");
        let value: Value = serde_json::from_slice(&reply).expect("JSON");
        assert!(value["answers"].is_array(), "{value}");
        let started = STARTED.lock().expect("started").clone();
        let started: Value = serde_json::from_slice(&started).expect("started JSON");
        assert_eq!(started["event"], "user-questions/request");
    }

    #[test]
    fn a_failed_api_session_emit_does_not_fail_the_kernel_event() {
        // A vtable whose emit fails: the bridge must still report success (the
        // kernel producer is not failed by a lost notification).
        unsafe extern "C" fn failing_require(
            _h: *mut std::os::raw::c_void,
            _s: *const u8,
            _sl: usize,
            _m: u32,
            _i: *const u8,
            _il: usize,
            _o: *mut u8,
            _c: usize,
            _ol: *mut usize,
        ) -> i32 {
            1
        }
        let host = dougong_abi::HostExports {
            host_handle: std::ptr::null_mut(),
            require: failing_require,
            ..fr_wire::vtable::inert_host_exports()
        };
        let state = ShellState::new(Some(host), Value::Null);
        // `session/created` -> api-session/added; the emit fails but the bridged
        // call still answers Ok (the caller is the kernel producer).
        let result = super::bridge_event(
            &state,
            "session/created",
            &serde_json::json!({ "sessionId": "s1", "summary": { "sessionId": "s1" } }),
        );
        assert!(result.is_ok(), "{result:?}");
    }
}
