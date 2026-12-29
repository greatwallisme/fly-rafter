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
use std::sync::{
    Mutex,
    atomic::{AtomicBool, Ordering},
};

use dougong_abi::{
    ABI_VERSION, HostExports, PluginExports, STATUS_CAPACITY, STATUS_FAILED, STATUS_OK, write_out,
};
use serde_json::{Value, json};

use fr_wire::services::web_api;
use fr_wire::web::{RouteReply, RouteRequest};

use crate::bodies::BodyStore;
use crate::export::{ExportFailure, export_archive, export_failure_text, parse_export_query};
use crate::routes::{
    Coordinates, FileRequest, changes_diff, changes_summary, handle_file, open_deliverable,
    present_host,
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
    "fs",
    "attachments",
    "session-persistence",
    // The exact changes summary/diff routes forward to fr-changes. The
    // provider's grant is not sufficient: this static edge enables require.
    "workspaceChanges",
    // The settings namespace adapter forwards every call to the engine (W3-a);
    // the dougong undeclared-dependency gate refuses an un-injected require.
    "settings",
    // The W3-b config batch: the credentials masked reads, the llm
    // directory/discovery face, and the preset registry (its selection
    // write chain drives session-persistence/session-projections inside
    // the registry plugin, not here).
    "credentials",
    "llm",
    "agentPresets",
    // The session.create/resume chain drives the loop through `agent`
    // (METHOD_CREATE / METHOD_RESUME); the undeclared gate refuses an
    // un-injected require the same way.
    "agent",
    // The default model selection every Agent creation reads (the dsh
    // `agentDefaultModel.currentSelection`); without it the created driver
    // carries no route and fails its first turn.
    "agent-default-model",
    // The session.projections read walks the projection registry's
    // checkpoint and view faces (the client-view delivery; W3-c) and the
    // stored-arm cache view (the projection-cache stored snapshot).
    "session-projections",
    "session-projection-cache",
    // The session namespace's title read (the display title the list rows
    // and projections pages compose).
    "session-title",
    // The `session/searchStream` adapter reads the search provider's
    // capabilities and stream frames (the undeclared gate refuses an
    // un-injected require).
    "session-search",
    // The live-first observation read (`follow`/`page` snapshots): the cold
    // read lags the live bus and would hand the follow cursor a stale seq.
    "session-query",
    // The interaction/aux namespace require faces (W2-e: the six adapters
    // forward commands/goals/user-questions/permission-presets/skills plus
    // the working-directory read for the fileReferences cwd chain).
    "commands",
    "goals",
    "user-questions",
    "permission-presets",
    "skills",
    "working-directory",
    // The W4-a roster adapter forwards workspace ten-method reads/writes
    // and the follow increment poll to the registry plugin.
    "workspace",
    // The W4-b schedule adapter forwards the five `@Remote` faces to
    // the migrated plugin (the undeclared gate refuses an un-injected
    // require — the real-boot probe caught the missing row).
    "schedule",
    // The W4-c faces: the terminal adapter forwards the browser band
    // (4000+) and the job adapter forwards the observation band
    // (1009-1013); the cwd chain reuses the `working-directory` row
    // above (the fileReferences judgment; one inject edge per service).
    "jobs",
    "terminals",
    // The W5 faces: the feedback adapter forwards the messageFeedback
    // three-method band and the sessionFeedback record (the undeclared
    // gate refuses an un-injected require — the W4-b schedule judgment).
    "messageFeedback",
    "sessionFeedback",
    // The W5 roster tails: the subagent control pair (the `subagents` service
    // band), the office converter (its render is structured-refused when the
    // backend is absent, but the service must resolve so the adapter does not
    // fail `undeclared_dependency` — the directoryPicker live-browse judgment),
    // and the plugin inventory/manager band. Without these inject rows the
    // `pluginInventory/list` read and the office/subagent endpoints answer
    // `undeclared_dependency` even though their descriptors registered (the
    // W6-g acceptance probe caught exactly this).
    "subagents",
    "officeToPdf",
    "pluginInventory",
    "pluginManager",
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
/// Method selector: one attach-wait settle read (the W2-e poll).
pub const METHOD_WAIT_SETTLED: u32 = web_api::METHOD_WAIT_SETTLED;
/// Method selector: one adapter-tail increment poll (the W4-a poll).
pub const METHOD_STREAM_POLL: u32 = web_api::METHOD_STREAM_POLL;
/// Method selector: one uplink deposit (the W4-c web terminal input).
pub const METHOD_UPLINK: u32 = web_api::METHOD_UPLINK;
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
            // Only the kernel events that mint `api-session/*` notifications.
            // The forwarded live emits (`commands/change`, the two
            // `credentials/*`, `goal/activation-changed`) are NOT listened
            // here anymore: the gateway self-listens and broadcasts them (the
            // W2-d lock-order fix), and a broadcast never rides this row.
            fr_wire::services::events::EVENT_STATUS: EVENT_AGENT_STATUS,
            fr_wire::services::events::EVENT_AGENT_ERROR: EVENT_AGENT_ERROR,
            fr_wire::services::events::EVENT_SESSION: EVENT_SESSION_EVENT,
            fr_wire::services::events::EVENT_SESSION_CREATED: EVENT_SESSION_CREATED,
            "session/disposed": EVENT_SESSION_DISPOSED,
        },
    });
    serde_json::to_vec(&value).unwrap_or_else(|_| b"{}".to_vec())
}

/// The shell state: the copied vtable, the cursor table, the attached flag,
/// and the declared row config.
#[derive(Debug)]
pub struct ShellState {
    /// One copied host vtable (the wire link rides it).
    host: Option<HostExports>,
    /// The body-cursor table behind one mutex (the carrier serializes pulls
    /// per connection, so a frame round trip is atomic).
    bodies: Mutex<BodyStore>,
    /// Whether the attach handshake has run (routes registered).
    attached: AtomicBool,
    /// The declared row config captured at setup (`export-compression-level`).
    config: Value,
    /// The staged upload receipts (the W2-f per-session table; teardown
    /// drops it fail-closed).
    receipts: crate::upload::Receipts,
    /// The side-conversation parent cache (`sessionId` → `(parentSession,
    /// createdAt)` for a side session; `None` for an ordinary one).
    pub(crate) side_origins: Mutex<std::collections::HashMap<String, Option<(String, i64)>>>,
}

impl ShellState {
    /// A fresh shell.
    #[must_use]
    pub fn new(host: Option<HostExports>, config: Value) -> Self {
        Self {
            host,
            bodies: Mutex::new(BodyStore::default()),
            attached: AtomicBool::new(false),
            config,
            receipts: crate::upload::Receipts::new(),
            side_origins: Mutex::new(std::collections::HashMap::new()),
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
pub(crate) const fn services_for(link: &WireLink, max_file_bytes: u64) -> WireServices<'_> {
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
        METHOD_BODY_FRAME => body_frame(state, payload),
        METHOD_REGISTER_ROUTES => register_routes(state),
        METHOD_RPC_CALL => rpc_call(state, payload),
        METHOD_STREAM_OPEN => stream_open(state, payload),
        METHOD_SESSION_RESOURCE => session_resource(payload),
        METHOD_WAIT_SETTLED => wait_settled(state, payload),
        METHOD_STREAM_POLL => stream_poll(state, payload),
        METHOD_UPLINK => uplink_deposit(state, payload),
        other => Err(format!("unknown {PLUGIN_NAME} method {other}")),
    }
}

/// One adapter-tail increment poll (the W4-a adapter-poll tail): the
/// gateway hands `{streamId, cursor}` per mux-poll tick and the adapter
/// forwards to the workspace registry's follow queue. The reply is
/// `{frames, cursor, closed}` — the frames queued since `cursor`, the
/// new watermark, and `false` (the workspace generation has no natural
/// end; the carrier cancels it).
#[expect(
    clippy::option_if_let_else,
    reason = "the prefix ladder reads as the routing table one arm per domain; a map_or_else chain would hide the correspondence"
)]
fn stream_poll(state: &ShellState, payload: &[u8]) -> Result<Vec<u8>, String> {
    let document: Value =
        serde_json::from_slice(payload).map_err(|error| format!("stream-poll decode: {error}"))?;
    let cursor = document
        .get("cursor")
        .and_then(Value::as_u64)
        .ok_or_else(|| "stream-poll payload requires cursor".to_owned())?;
    let stream_id = document
        .get("streamId")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_owned();
    let link = link_of(state)?;
    // The W4-c multi-domain routing (the stream-id prefix carries the
    // domain; the workspace tail keeps its legacy no-prefix shape).
    // The workspace tail keeps its legacy no-prefix shape.
    let (service, method, request) = if let Some(rest) = stream_id.strip_prefix("job-list-") {
        poll_route(
            fr_wire::services::jobs::SERVICE_NAME,
            fr_wire::services::jobs::METHOD_ROWS,
            json!({ "token": rest, "cursor": cursor }),
        )
    } else if let Some(rest) = stream_id.strip_prefix("job-follow-") {
        poll_route(
            fr_wire::services::jobs::SERVICE_NAME,
            fr_wire::services::jobs::METHOD_FOLLOW_POLL,
            json!({ "token": rest }),
        )
    } else if let Some(rest) = stream_id.strip_prefix("term-retain-") {
        poll_route(
            fr_wire::services::terminals_browser::SERVICE_NAME,
            fr_wire::services::terminals_browser::METHOD_RETAIN_POLL,
            json!({ "streamId": format!("term-retain-{rest}"), "cursor": cursor }),
        )
    } else if let Some(rest) = stream_id.strip_prefix("term-attach-") {
        poll_route(
            fr_wire::services::terminals_browser::SERVICE_NAME,
            fr_wire::services::terminals_browser::METHOD_ATTACH_POLL,
            json!({ "streamId": format!("term-attach-{rest}"), "cursor": cursor }),
        )
    } else if let Some(rest) = stream_id.strip_prefix("search-stream-") {
        poll_route(
            fr_wire::services::session_search::SERVICE_NAME,
            fr_wire::services::session_search::METHOD_STREAM_POLL,
            json!({ "token": rest, "cursor": cursor }),
        )
    } else {
        poll_route(
            fr_wire::services::workspace::SERVICE_NAME,
            fr_wire::services::workspace::METHOD_FOLLOW_POLL,
            json!({ "cursor": cursor }),
        )
    };
    let reply = link
        .require(
            service,
            method,
            &serde_json::to_vec(&request)
                .map_err(|error| format!("stream-poll encode: {error}"))?,
        )
        .map_err(|error| format!("stream-poll require: {error}"))?;
    let mut parsed: Value =
        serde_json::from_slice(&reply).map_err(|error| format!("stream-poll decode: {error}"))?;
    if let Some(object) = parsed.as_object_mut()
        && !object.contains_key("closed")
    {
        object.insert("closed".to_owned(), json!(false));
    }
    serde_json::to_vec(&parsed).map_err(|error| format!("stream-poll reply encode: {error}"))
}

/// One poll route (the prefix's domain face + payload; the const keeps
/// the routing table a pure projection).
const fn poll_route(
    service: &'static str,
    method: u32,
    request: Value,
) -> (&'static str, u32, Value) {
    (service, method, request)
}

/// One uplink deposit (the W4-c web terminal input face): the gateway
/// folds a browser `item` frame addressed to one adapter stream and
/// hands `{streamId, item}` here outside its lock. The deposit rides
/// the terminal attach poll face's queue (the `deposit` field); the
/// stream's own poll drains it against the domain's input validation.
fn uplink_deposit(state: &ShellState, payload: &[u8]) -> Result<Vec<u8>, String> {
    let document: Value =
        serde_json::from_slice(payload).map_err(|error| format!("uplink decode: {error}"))?;
    let stream_id = document
        .get("streamId")
        .and_then(Value::as_str)
        .ok_or_else(|| "uplink payload requires streamId".to_owned())?;
    let Some(item) = document.get("item") else {
        return Err("uplink payload requires item".to_owned());
    };
    // The terminal attach streams are the one uplink face in this
    // build; the workspace follow and jobs feeds carry no client input.
    if !stream_id.starts_with("term-attach-") {
        return Err(format!("stream {stream_id} accepts no client uplink"));
    }
    let link = link_of(state)?;
    link.require(
        fr_wire::services::terminals_browser::SERVICE_NAME,
        fr_wire::services::terminals_browser::METHOD_ATTACH_POLL,
        &serde_json::to_vec(&json!({ "streamId": stream_id, "deposit": item }))
            .map_err(|error| format!("uplink encode: {error}"))?,
    )
    .map_err(|error| format!("uplink deposit: {error}"))?;
    serde_json::to_vec(&json!({})).map_err(|error| format!("uplink reply encode: {error}"))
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

/// One attach-wait settle read (the gateway's attach-wait poll).
///
/// The payload is `{agentId, callId}`; the reply is `{settled: bool}` —
/// whether the foreground wait has closed. An unreachable
/// `user-questions` face settles `true` (the claim releases rather than
/// hangs; fail-closed).
fn wait_settled(state: &ShellState, payload: &[u8]) -> Result<Vec<u8>, String> {
    let document: Value =
        serde_json::from_slice(payload).map_err(|error| format!("wait-settled decode: {error}"))?;
    let agent = document
        .get("agentId")
        .and_then(Value::as_str)
        .unwrap_or_default();
    let call = document
        .get("callId")
        .and_then(Value::as_str)
        .unwrap_or_default();
    let link = link_of(state)?;
    let request = json!({ "agent": agent, "callId": call });
    let settled = link
        .require(
            fr_wire::services::user_questions::SERVICE_NAME,
            fr_wire::services::user_questions::METHOD_WAIT_STATUS,
            &serde_json::to_vec(&request)
                .map_err(|error| format!("wait-status encode: {error}"))?,
        )
        .ok()
        .and_then(|reply| serde_json::from_slice::<Value>(&reply).ok())
        .and_then(|reply| {
            reply
                .pointer("/wait/settled")
                .and_then(Value::as_bool)
                // A wait that vanished between polls has settled (the
                // registry entry is gone at close).
                .or(Some(true))
        })
        .unwrap_or(true);
    serde_json::to_vec(&json!({ "settled": settled }))
        .map_err(|error| format!("wait-settled reply encode: {error}"))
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
    // The W4-c streams open through the terminal/job adapter: the two
    // terminal generations (retain hold, attach screen+input) and the
    // two jobs observation streams (roster rows, per-job follow).
    if matches!(
        endpoint,
        "terminal/retain" | "terminal/attach" | "job/list" | "job/follow"
    ) {
        let reply = match crate::roster::terminal_jobs::terminal_job_stream_dispatch(
            &services, endpoint, &args,
        ) {
            Some(Ok(open)) => json!({ "frames": open.frames, "tail": open.tail }),
            Some(Err(error)) => json!({ "error": {
                "code": error.code,
                "message": error.message,
                "details": error.details,
            } }),
            None => json!({
                "error": {
                    "code": fr_wire::web_rpc::CODE_INVOCATION_UNAVAILABLE,
                    "message": "this build exports no such stream method",
                    "details": { "endpoint": endpoint },
                }
            }),
        };
        return serde_json::to_vec(&reply)
            .map_err(|error| format!("stream-open reply encode: {error}"));
    }
    // The W4-a roster streams open through the roster adapter: the
    // `workspace.follow` tail is the adapter-poll subscription (the
    // registry's increment queue), and `workspaceFiles.changes`
    // answers the real `watch` refusal (the watch-unsupported arm).
    if endpoint == "workspace/follow" || endpoint == "workspaceFiles/changes" {
        let reply = match crate::roster::workspace_stream_dispatch(&services, endpoint, &args) {
            Some(Ok(open)) => json!({ "frames": open.frames, "tail": open.tail }),
            Some(Err(error)) => json!({ "error": error }),
            None => json!({
                "error": {
                    "code": fr_wire::web_rpc::CODE_INVOCATION_UNAVAILABLE,
                    "message": "this build exports no such stream method",
                    "details": { "endpoint": endpoint },
                }
            }),
        };
        return serde_json::to_vec(&reply)
            .map_err(|error| format!("stream-open reply encode: {error}"));
    }
    // The `userQuestions.attachWait` stream opens through the aux adapter:
    // one status read mints the opening frames (a wait-less call ends
    // immediately), the live tail is the adapter's own poll slice — no
    // gateway subscription (the wait is process-local, the dsh
    // `wait.attach` twin).
    let reply = if endpoint == "userQuestions/attachWait" {
        match crate::aux_rpc::attach_wait_open(&services, &args) {
            Ok(open) => {
                // The tail names the wait the gateway's poll keeps the claim on.
                let agent = args
                    .get("agentId")
                    .and_then(Value::as_str)
                    .unwrap_or_default();
                let call = args
                    .get("callId")
                    .and_then(Value::as_str)
                    .unwrap_or_default();
                json!({
                    "frames": open.frames,
                    "tail": { "kind": "attach-wait", "agentId": agent, "callId": call },
                })
            }
            Err(error) => json!({ "error": error }),
        }
    } else {
        match crate::session::dispatch_stream(&services, call) {
            Some(Ok(open)) => {
                let tail = match open.tail {
                    Some(crate::session::StreamTail::Follow(follow)) => {
                        json!({ "kind": "follow", "follow": follow.to_value() })
                    }
                    Some(crate::session::StreamTail::Control) => json!({ "kind": "control" }),
                    Some(crate::session::StreamTail::Adapter { stream_id, cursor }) => {
                        json!({ "kind": "adapter", "streamId": stream_id, "cursor": cursor })
                    }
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
        }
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
    let result = crate::session::dispatch(&services, Some(&state.receipts), call)
        .or_else(|| {
            crate::aux_rpc::dispatch(
                &services,
                crate::aux_rpc::Call {
                    endpoint,
                    args: &args,
                },
            )
        })
        .or_else(|| crate::settings::dispatch(&services, endpoint, &args))
        .or_else(|| crate::config_batch::dispatch(&services, endpoint, &args))
        .or_else(|| roster_dispatch(&services, endpoint, &args))
        .or_else(|| crate::sidechat::dispatch(&services, endpoint, &args))
        .or_else(|| upload_dispatch(state, &services, endpoint, &args))
        .unwrap_or_else(|| {
            fr_wire::web_rpc::RpcResult::failure(fr_wire::web_rpc::RpcError::at_endpoint(
                fr_wire::web_rpc::CODE_INVOCATION_UNAVAILABLE,
                endpoint,
                "this build exports no such method",
            ))
        });
    serde_json::to_vec(&result).map_err(|error| format!("rpc-call reply encode: {error}"))
}

/// The W4-a roster namespace dispatcher: `workspace` (ten unary
/// methods + baseline) and `workspaceFiles` (four read methods). An
/// owned namespace with an unknown method answers
/// `gateway/invocation-unavailable` truthfully (the `aux_rpc` judgment).
fn roster_dispatch(
    services: &dyn Services,
    endpoint: &str,
    args: &Value,
) -> Option<fr_wire::web_rpc::RpcResult> {
    let (namespace, method) = fr_wire::web_rpc::parse_endpoint(endpoint)?;
    let owned = matches!(
        namespace,
        "workspace"
            | "workspaceFiles"
            | "schedule"
            | "terminal"
            | "job"
            | "messageFeedback"
            | "sessionFeedback"
            | "subagents"
            | "directoryPicker"
            | "sessionReferenceResolver"
            | "officeToPdf"
            | "pluginInventory"
            | "pluginManager"
            | "pluginRegistryProbe"
    );
    let outcome = match namespace {
        "workspace" => crate::roster::workspace_dispatch(services, method, args),
        "workspaceFiles" => crate::roster::workspace_files_dispatch(services, method, args),
        "schedule" => crate::roster::schedule_dispatch(services, method, args),
        // The W4-c faces: the terminal six-unary set and the human kill
        // (the four streams dispatch through the stream-open face).
        "terminal" => crate::roster::terminal_jobs::terminal_dispatch(services, method, args),
        "job" => crate::roster::terminal_jobs::job_dispatch(services, method, args),
        // The W5 faces: the message feedback three-method band and the
        // session record (the fr-feedback domain faces).
        "messageFeedback" => {
            crate::roster::feedback::message_feedback_dispatch(services, method, args)
        }
        "sessionFeedback" => {
            crate::roster::feedback::session_feedback_dispatch(services, method, args)
        }
        "subagents" => crate::roster::subagents::subagents_dispatch(services, method, args),
        "directoryPicker" => {
            crate::roster::directory_picker::directory_picker_dispatch(services, method, args)
        }
        "sessionReferenceResolver" => {
            crate::roster::session_references::session_references_dispatch(services, method, args)
        }
        "officeToPdf" => crate::roster::office::office_dispatch(services, method, args),
        "pluginInventory" => crate::roster::plugins::inventory_dispatch(services, method, args),
        "pluginManager" => crate::roster::plugins::manager_dispatch(services, method, args),
        "pluginRegistryProbe" => crate::roster::plugins::registry_probe_dispatch(),
        _ => None,
    };
    if owned && outcome.is_none() {
        return Some(fr_wire::web_rpc::RpcResult::failure(
            fr_wire::web_rpc::RpcError::at_endpoint(
                fr_wire::web_rpc::CODE_INVOCATION_UNAVAILABLE,
                endpoint,
                format!("this build exports no such {namespace} method"),
            ),
        ));
    }
    outcome
}

/// The `fileUploads` namespace dispatcher (the W2-f unary face): one
/// method, session-scoped, over the shell's receipt table.
fn upload_dispatch(
    state: &ShellState,
    services: &dyn Services,
    endpoint: &str,
    args: &Value,
) -> Option<fr_wire::web_rpc::RpcResult> {
    let (namespace, method) = fr_wire::web_rpc::parse_endpoint(endpoint)?;
    if namespace != "fileUploads" {
        return None;
    }
    match method {
        "upload" => {
            let agent_id = args
                .get("agentId")
                .and_then(Value::as_str)
                .filter(|id| !id.is_empty())
                .map(str::to_owned);
            let Some(agent_id) = agent_id else {
                return Some(fr_wire::web_rpc::RpcResult::failure(
                    fr_wire::web_rpc::RpcError::new(
                        fr_wire::web_rpc::CODE_BAD_REQUEST,
                        "agentId must be a non-empty string",
                        json!({}),
                    ),
                ));
            };
            let Some(request) = args.get("request") else {
                return Some(fr_wire::web_rpc::RpcResult::failure(
                    fr_wire::web_rpc::RpcError::new(
                        fr_wire::web_rpc::CODE_BAD_REQUEST,
                        "request must be an object",
                        json!({}),
                    ),
                ));
            };
            Some(crate::upload::upload_encoded(
                services,
                &state.receipts,
                &agent_id,
                request,
            ))
        }
        // The deployment's admission ceilings (the dsh `imageLimits`
        // projection's data, served as a plain read).
        //
        // dsh models this as a session projection whose wire view calls
        // `attachments.imageLimits`. fr cannot: the projection relay invokes
        // a unit's view endpoint while holding its own instance lock, so a
        // `webApi`-owned view would close `webApi -> relay -> webApi` into
        // dougong's reentrancy_cycle (observed). Serving the same document as
        // a unary read keeps the chain one-way and the observable value
        // identical — PRD 19.2 records the shape difference.
        "limits" => Some(limits_read(state)),
        _ => Some(fr_wire::web_rpc::RpcResult::failure(
            fr_wire::web_rpc::RpcError::at_endpoint(
                fr_wire::web_rpc::CODE_INVOCATION_UNAVAILABLE,
                endpoint,
                "this build exports no such fileUploads method",
            ),
        )),
    }
}

/// `fileUploads.limits` — the attachment admission snapshot, verbatim.
///
/// The wire document is `fr-attachment`'s `image-limits` reply
/// (`{maxImageBytes, maxImagesPerMessage, maxMessageImageBytes,
/// maxImagePixels, maxImageDimension, mediaTypes}`). An unreachable
/// `attachments` face is `gateway/internal`: a fabricated ceiling would
/// silently refuse files the host would accept.
fn limits_read(state: &ShellState) -> fr_wire::web_rpc::RpcResult {
    let Ok(link) = link_of(state) else {
        return fr_wire::web_rpc::RpcResult::failure(fr_wire::web_rpc::RpcError::new(
            fr_wire::web_rpc::CODE_INVOCATION_UNAVAILABLE,
            "the attachment limits face is unreachable before attach",
            json!({}),
        ));
    };
    match link.require(
        fr_wire::services::attachments::SERVICE_NAME,
        fr_wire::services::attachments::METHOD_IMAGE_LIMITS,
        b"{}",
    ) {
        Ok(reply) => match serde_json::from_slice::<Value>(&reply) {
            Ok(value) => fr_wire::web_rpc::RpcResult::value(value),
            Err(error) => fr_wire::web_rpc::RpcResult::failure(fr_wire::web_rpc::RpcError::new(
                "gateway/internal",
                format!("the attachment limits reply is not JSON: {error}"),
                json!({}),
            )),
        },
        Err(error) => fr_wire::web_rpc::RpcResult::failure(fr_wire::web_rpc::RpcError::new(
            "gateway/internal",
            format!("the attachment limits face is unavailable: {error}"),
            json!({}),
        )),
    }
}

fn describe() -> Result<Vec<u8>, String> {
    serde_json::to_vec(&json!({
        "name": PLUGIN_NAME,
        "service": PROVIDED_SERVICES.first().copied().unwrap_or_default(),
        "abiVersion": ABI_VERSION,
        "descriptors": crate::descriptors::descriptors(),
    }))
    .map_err(|error| format!("describe encode: {error}"))
}

/// The link over the copied vtable (the pre-attach arm refuses).
pub(crate) fn link_of(state: &ShellState) -> Result<WireLink, String> {
    let host = state
        .host
        .ok_or_else(|| format!("{PLUGIN_NAME}: no host vtable copied"))?;
    Ok(WireLink::new(host))
}

/// Bridges one listened kernel event (REQ-FR-WEB-EVENTS-5/6).
///
/// Since the W2-d lock-order fix the broadcast itself lives in the gateway
/// (it self-listens the whitelist and the `api-session/*` notifications); a
/// broadcast must never ride a cross-instance `require` into the gateway,
/// because the gateway's `rpc-dispatch` holds its instance lock while calling
/// `webApi#rpc-call` — the pair formed `L_fw → L_gw → L_fw` and tripped
/// `reentrancy_cycle`. This side only mints and bus-emits the notification
/// (`emit` is enqueue-and-return, no lock wait). A transport failure is a
/// warn-only diagnostic (a lost notification never fails the kernel producer).
fn bridge_event(state: &ShellState, event_name: &str, payload: &Value) -> String {
    let Some(action) = crate::interaction::bridge_action(event_name, payload) else {
        return json!({ "bridged": false }).to_string();
    };
    let Ok(link) = link_of(state) else {
        return json!({ "bridged": false }).to_string();
    };
    match action {
        crate::interaction::BridgeAction::Forward { .. } => {
            // The whitelisted emit is delivered by the gateway's own listener;
            // this row has nothing to do for it (the listen entry here exists
            // only to mint the `api-session/*` siblings).
            json!({ "bridged": false }).to_string()
        }
        crate::interaction::BridgeAction::Emit { event, args } => {
            // Publish the dsh-shaped `api-session/*` notification on the kernel
            // bus: a real bus event, consumed by the gateway's broadcast
            // listener (and any other in-process consumer).
            let bus = json!({ "args": args });
            if let Ok(bytes) = serde_json::to_vec(&bus)
                && let Err(error) = link.emit(&event, &bytes)
            {
                warn_bridge("api-session bus emit", event_name, &error);
            }
            json!({ "bridged": true, "emitted": event }).to_string()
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
pub(crate) fn max_file_bytes(link: &WireLink) -> u64 {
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
        web_api::PATH_CHANGES_SUMMARY => Ok(changes_summary(services, &coordinates(request))),
        web_api::PATH_CHANGES_DIFF => Ok(changes_diff(services, &coordinates(request))),
        // `/api/session/uploadFileBinary` never reaches dispatch_route: the
        // carrier pumps a streaming route's body through `webApi#body-frame`
        // and the terminal frame's early response IS the HTTP answer (the
        // handler is `handle_upload_dispatch`). A buffered-mode dispatch here
        // would mean the registration body-mode was lost — a wiring fault
        // that fails loud instead of silently accepting nothing.
        web_api::PATH_SESSION_UPLOAD_BINARY => Err(format!(
            "{PLUGIN_NAME}: {} is a streaming route; the carrier must pump it through \
             body-frame, not dispatch",
            web_api::PATH_SESSION_UPLOAD_BINARY
        )),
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

/// One streaming request-body frame (`{route, seq, chunk, end}` →
/// `{ack, response?}`) — the W2-f upload chain's carrier face.
///
/// `seq` is the carrier's per-frame ordinal (0, 1, 2, …; one frame per ≤16 KiB
/// read slice plus a terminal empty frame, crates/fr-web/src/http/body.rs
/// `seq += 1`). The frames accumulate under the route path; the terminal frame
/// hands the assembled body to the route's handler and the handler's HTTP
/// reply rides `response` — the early response the carrier's streaming pump
/// consumes (crates/fr-web/src/http/listener.rs `PumpedBody::Early`). A
/// non-terminal frame answers `{ack:true}` with no response; the carrier never
/// reaches this face for the buffered routes (`/api/file`,
/// `/api/session.export`).
fn body_frame(state: &ShellState, payload: &[u8]) -> Result<Vec<u8>, String> {
    let document: Value =
        serde_json::from_slice(payload).map_err(|error| format!("body-frame decode: {error}"))?;
    // The frame shape is validated so a malformed carrier frame fails loud.
    let seq = document
        .get("seq")
        .and_then(Value::as_u64)
        .ok_or_else(|| "body-frame payload requires seq and end".to_owned())?;
    let end = document
        .get("end")
        .and_then(Value::as_bool)
        .ok_or_else(|| "body-frame payload requires seq and end".to_owned())?;
    let route = document
        .get("route")
        .and_then(Value::as_str)
        .ok_or_else(|| "body-frame payload requires route".to_owned())?;
    let query = document
        .get("query")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_owned();
    let conn = document
        .get("conn")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_owned();
    let chunk = document
        .get("chunk")
        .and_then(Value::as_str)
        .map(fr_wire::base64::decode_base64)
        .transpose()
        .map_err(|error| format!("body-frame chunk is not base64: {error:?}"))?
        .unwrap_or_default();
    // The frame ordinal must continue the accumulator's frame count: the
    // carrier numbers frames 0,1,2,…, so a gap or replay is a carrier
    // ordering fault (fails loud rather than silently dropping).
    let frame_count = state.bodies().upload_frame_count(&conn, route);
    if usize::try_from(seq) != Ok(frame_count) {
        return Err(format!(
            "body-frame seq {seq} does not continue the frame count {frame_count}"
        ));
    }
    state.bodies().push_upload_frame(&conn, route, &chunk);
    if !end {
        // An intermediate frame: accepted, no HTTP answer yet.
        return serde_json::to_vec(&json!({ "ack": true }))
            .map_err(|error| format!("body-frame reply encode: {error}"));
    }
    // The terminal frame: hand the assembled body to the route's handler and
    // answer the HTTP envelope as the early response. The buffer clears here,
    // so a replayed dispatch reads nothing.
    let Some(data) = state.bodies().take_upload_body(&conn, route) else {
        return Err("body-frame terminal frame lost the accumulator".to_owned());
    };
    let link = link_of(state)?;
    let max_file_bytes = max_file_bytes(&link);
    let services = services_for(&link, max_file_bytes);
    let request = RouteRequest {
        method: "POST".to_owned(),
        path: route.to_owned(),
        query,
        headers: Vec::new(),
        body: String::new(),
        peer: None,
    };
    let reply = crate::upload::handle_upload_dispatch(&state.receipts, &services, &request, &data);
    serde_json::to_vec(&json!({
        "ack": true,
        "response": reply,
    }))
    .map_err(|error| format!("body-frame reply encode: {error}"))
}

/// Registers the exact routes on the carrier's `webServer` (the attach
/// handshake reachable as a method too, for a late attach replay).
fn register_routes(state: &ShellState) -> Result<Vec<u8>, String> {
    attach(state)?;
    serde_json::to_vec(&json!({ "registered": ROUTES.len() }))
        .map_err(|error| format!("register-routes reply encode: {error}"))
}

/// The exact routes this artifact owns (path, allowed methods).
const ROUTES: &[(&str, &[&str], &str)] = &[
    (web_api::PATH_FILE, &["GET", "HEAD"], "buffered"),
    (web_api::PATH_SESSION_EXPORT, &["GET", "HEAD"], "buffered"),
    (web_api::PATH_PRESENT_HOST, &["GET"], "buffered"),
    (web_api::PATH_PRESENT_OPEN, &["GET", "POST"], "buffered"),
    (web_api::PATH_CHANGES_SUMMARY, &["GET"], "buffered"),
    (web_api::PATH_CHANGES_OPEN, &["GET", "POST"], "buffered"),
    (web_api::PATH_CHANGES_DIFF, &["GET"], "buffered"),
    (web_api::PATH_SESSION_UPLOAD_BINARY, &["POST"], "streaming"),
];

/// Registers every owned exact route on the carrier's `webServer` via the
/// `register-route` face, answering the count registered.
///
/// # Errors
///
/// A missing vtable or a refused registration.
fn register_on_carrier(state: &ShellState) -> Result<usize, String> {
    let link = link_of(state)?;
    for (path, _methods, body_mode) in ROUTES {
        let request = json!({
            "kind": "exact",
            "path": path,
            "handler": { "service": web_api::SERVICE_NAME, "method": METHOD_DISPATCH },
            "bodyMode": body_mode,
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
    fr_fs_util::read_to_string_bounded(
        "/proc/sys/kernel/hostname",
        fr_fs_util::CONFIG_LIMIT,
        "hostname read",
    )
    .ok()
    .map(|text| text.trim().to_owned())
    .filter(|name| !name.is_empty())
    .or_else(|| {
        fr_config::process::var("HOSTNAME")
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
fn attach(state: &ShellState) -> Result<(), String> {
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
    // The answerer endpoints live in their own artifact (`fr-web-answerer`,
    // the W2-d lock-order fix): this row no longer registers any answerer, so
    // a pending approval never pins this instance's lock while the gateway's
    // rpc-dispatch path may need it.
    register_on_carrier(state)?;
    state.attached.store(true, Ordering::Release);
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
        let slice = unsafe { fr_host_link::read_host_slice(config, config_len) };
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
        unsafe { fr_host_link::read_host_slice(in_data, in_len) }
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
        serde_json::from_slice(unsafe { fr_host_link::read_host_slice(in_data, in_len) })
            .unwrap_or(Value::Null)
    };
    // A disposed session's staged receipts clear with it (the dsh
    // `session/disposed` stagedFiles listener).
    if event_name == "session/disposed"
        && let Some(session_id) = payload.get("sessionId").and_then(Value::as_str)
    {
        state.receipts.drop_session(session_id);
        state
            .side_origins
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .remove(session_id);
    }
    // A side conversation's first usage records it on its source (dsh
    // `onSessionEvent` → `recordSideConversation`).
    if event_name == fr_wire::services::events::EVENT_SESSION {
        crate::sidechat::record_usage(state, &payload);
    }
    let reply = bridge_event(state, event_name, &payload);
    // SAFETY: host buffer contract.
    let _ = unsafe { write_out(reply.as_bytes(), out, cap, out_len) };
    STATUS_OK
}

/// The forwarded event name one listener id binds, or `None` for an unhandled id.
const fn bridged_event_name(event: u32) -> Option<&'static str> {
    match event {
        EVENT_AGENT_STATUS => Some(fr_wire::services::events::EVENT_STATUS),
        EVENT_AGENT_ERROR => Some(fr_wire::services::events::EVENT_AGENT_ERROR),
        EVENT_SESSION_EVENT => Some(fr_wire::services::events::EVENT_SESSION),
        EVENT_SESSION_CREATED => Some(fr_wire::services::events::EVENT_SESSION_CREATED),
        EVENT_SESSION_DISPOSED => Some("session/disposed"),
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
    // Join in-flight background promotions before the copied vtable goes away.
    crate::session::promote::join_promotions();
    // Drop every live body cursor and staged receipt before the artifact
    // goes away (fail-closed: a restart cannot reuse stale receipts).
    state.bodies().clear();
    state.receipts.clear();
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
    use crate::services::{DirEntryRow, FileInfo, FsTarget, Services};
    use fr_wire::web::RouteRequest;
    use serde_json::Value;
    use std::sync::atomic::Ordering;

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
        for (path, _methods, _body_mode) in ROUTES {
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
            "endpoint": "bogus/fly",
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
        assert_eq!(result["error"]["details"]["endpoint"], "bogus/fly");
        assert!(result.get("value").is_none(), "no fabricated value");
    }

    #[test]
    fn the_workspace_follow_stream_endpoint_opens_through_the_adapter() {
        // The stream-open bridge passes the full wire endpoint to the roster
        // dispatcher; `workspace/follow` must answer the baseline + adapter
        // tail instead of `gateway/invocation-unavailable` (the 2026-12-28
        // endpoint-contract pin).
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
            "endpoint": "workspace/follow",
            "args": {},
            "principal": {"kind": "owner"},
            "rpcId": "r1",
        })
        .to_string();
        let reply = dispatch(&state, super::METHOD_STREAM_OPEN, payload.as_bytes())
            .expect("stream-open answers");
        let result: Value = serde_json::from_slice(&reply).expect("result JSON");
        assert!(result.get("error").is_none(), "no error: {result}");
        assert_eq!(result["frames"][0]["type"], "baseline");
        assert_eq!(result["tail"]["kind"], "adapter");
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
                std::str::from_utf8_unchecked(fr_host_link::read_host_slice(target, target_len))
            };
            // SAFETY: same contract as the target slice.
            let granted = unsafe {
                std::str::from_utf8_unchecked(fr_host_link::read_host_slice(granted, granted_len))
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
                std::str::from_utf8_unchecked(fr_host_link::read_host_slice(service, service_len))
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
        let state = ShellState::new(Some(host), Value::Null);
        super::attach(&state).expect("attach succeeds");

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
        // Both owners are granted, and the gateway owner is one of them (the
        // gateway later calls `webApi#rpc-call`, so its grant must precede it).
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
        // The exact routes are registered on the now-granted `webServer` owner
        // in the same attach. The event-source and endpoint-descriptor legs
        // moved to the host's `attach_web_api` (the D31 sequencing that avoids
        // the webApi↔typertGateway active-granter loop), so this artifact's
        // only `require` here targets `webServer#register-route`.
        let route_requires = log
            .iter()
            .filter(|(kind, who)| kind == "require" && who == "webServer")
            .count();
        assert_eq!(
            route_requires,
            ROUTES.len(),
            "every owned route is registered on the granted webServer owner: {log:?}"
        );
    }

    #[test]
    fn a_refused_route_registration_fails_the_attach() {
        // The attach registers every owned exact route on the committed
        // `webServer` owner; a refusal at the first route must abort the whole
        // attach (a half-registered table would leave some /api paths reachable
        // and others not).
        use std::sync::Mutex;

        static ATTEMPTS: Mutex<Vec<String>> = Mutex::new(Vec::new());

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
            service: *const u8,
            service_len: usize,
            method: u32,
            in_data: *const u8,
            in_len: usize,
            out_buf: *mut u8,
            cap: usize,
            out_len: *mut usize,
        ) -> i32 {
            // SAFETY: the host passes valid byte buffers for their lengths.
            let service = unsafe {
                std::str::from_utf8_unchecked(fr_host_link::read_host_slice(service, service_len))
            };
            if service != fr_wire::services::web_server::SERVICE_NAME
                || method != fr_wire::services::web_server::METHOD_REGISTER_ROUTE
            {
                let reply = br#"{"registered":true}"#;
                if reply.len() > cap {
                    return 1;
                }
                // SAFETY: capacity was checked.
                unsafe {
                    std::ptr::copy_nonoverlapping(reply.as_ptr(), out_buf, reply.len());
                    *out_len = reply.len();
                }
                return 0;
            }
            let payload: Value = if in_len == 0 || in_data.is_null() {
                Value::Null
            } else {
                // SAFETY: `in_len` is nonzero and `in_data` is valid for it.
                serde_json::from_slice(unsafe { fr_host_link::read_host_slice(in_data, in_len) })
                    .unwrap_or(Value::Null)
            };
            let path = payload
                .get("path")
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_owned();
            // Scope the guard so it drops before the reply write (a `MutexGuard`
            // with a significant `Drop` must not straddle the early return).
            let first = {
                let mut attempts = ATTEMPTS.lock().expect("lock");
                let first = attempts.is_empty();
                attempts.push(path.clone());
                first
            };
            if first {
                // Answer a refusal as a failed require (the dylib surfaces the
                // body text on STATUS_FAILED).
                let body = format!("route {path} refused");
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
        let state = ShellState::new(Some(host), Value::Null);
        let error = super::attach(&state).expect_err("a refused route registration aborts attach");
        assert!(
            error.contains("refused"),
            "the failure carries the carrier refusal text: {error}"
        );
        assert!(
            !state.attached.load(Ordering::Acquire),
            "a failed attach is not marked attached"
        );
        // Exactly one register-route attempt: the refusal stopped the loop.
        let attempts = ATTEMPTS.lock().expect("lock").clone();
        assert_eq!(attempts.len(), 1, "{attempts:?}");
    }

    #[test]
    fn attach_registers_every_exact_route_on_the_carrier() {
        // The attach registers every owned exact route on the committed
        // `webServer` owner (`register-route`), so each `/api/*` path
        // dispatches to the one `webApi#dispatch` face. Endpoint-descriptor
        // forwarding moved to the host's `attach_web_api` (the D31 sequencing
        // that resolves the webApi↔typertGateway inject loop), so this artifact
        // no longer emits `register-endpoint` itself.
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
            service: *const u8,
            service_len: usize,
            method: u32,
            _in_data: *const u8,
            _in_len: usize,
            out_buf: *mut u8,
            cap: usize,
            out_len: *mut usize,
        ) -> i32 {
            // SAFETY: the host passes valid byte buffers for their lengths.
            let service = unsafe {
                std::str::from_utf8_unchecked(fr_host_link::read_host_slice(service, service_len))
            };
            if service == fr_wire::services::web_server::SERVICE_NAME
                && method == fr_wire::services::web_server::METHOD_REGISTER_ROUTE
            {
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
        let state = ShellState::new(Some(host), Value::Null);
        super::attach(&state).expect("attach succeeds");
        assert!(state.attached.load(Ordering::Acquire));
        let registered = *COUNT.lock().expect("lock");
        assert_eq!(
            registered,
            ROUTES.len(),
            "every owned exact route is registered on the carrier exactly once"
        );
    }

    #[test]
    fn exact_route_changes_service_is_injected() {
        assert!(INJECTED_SERVICES.contains(&fr_wire::services::workspace_changes::SERVICE_NAME));
        assert!(ROUTES.iter().any(|route| route.0 == "/api/changes.summary"));
        assert!(ROUTES.iter().any(|route| route.0 == "/api/changes.diff"));
    }

    #[test]
    fn every_roster_domain_service_is_injected() {
        // The W6-g acceptance probe caught real undeclared-dependency refusals:
        // the `pluginInventory`/`pluginManager`/`officeToPdf`/`subagents`
        // descriptors registered, but `web-api` did not inject their services,
        // so every call answered `undeclared_dependency` (rendered to the
        // browser as a dead roster face). This pins the inject set against the
        // domain services the roster adapters actually require so the gap
        // cannot silently return.
        for service in [
            // The W5 roster tails (the undeclared gate refuses an un-injected
            // require — the same judgment the settings/schedule rows carry).
            "subagents",
            "officeToPdf",
            "pluginInventory",
            "pluginManager",
            // The domain reads the earlier roster rows already depend on; kept
            // here so a future edit that drops one is caught at this seam.
            "workspace",
            "schedule",
            "jobs",
            "terminals",
            "messageFeedback",
            "sessionFeedback",
            "fs",
            "session-persistence",
            "agent",
        ] {
            assert!(
                INJECTED_SERVICES.contains(&service),
                "the web-api descriptor must inject the roster domain service {service:?}; \
                 an un-injected require fails `undeclared_dependency` and the browser face is dead"
            );
        }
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
    fn limits_read_refuses_before_attach() {
        // A hostless activation cannot read `attachments`: the ceiling read
        // refuses the truthful invocation code rather than inventing limits.
        let result = super::limits_read(&bare_state());
        let failure = match result {
            fr_wire::web_rpc::RpcResult::Err(failure) => failure,
            fr_wire::web_rpc::RpcResult::Ok(_) => panic!("a hostless limits read must refuse"),
        };
        assert_eq!(
            failure.error.code,
            fr_wire::web_rpc::CODE_INVOCATION_UNAVAILABLE
        );
    }

    #[test]
    fn limits_read_reports_an_unreachable_store_as_internal() {
        // A live vtable whose `attachments` require fails must answer the
        // truthful `gateway/internal`, never a fabricated ceiling set.
        unsafe extern "C" fn require(
            _host: *mut std::os::raw::c_void,
            _service: *const u8,
            _service_len: usize,
            _method: u32,
            _in_data: *const u8,
            _in_len: usize,
            _out_buf: *mut u8,
            _cap: usize,
            _out_len: *mut usize,
        ) -> i32 {
            -1
        }
        let host = dougong_abi::HostExports {
            host_handle: std::ptr::null_mut(),
            require,
            ..fr_wire::vtable::inert_host_exports()
        };
        let state = ShellState::new(Some(host), Value::Null);
        let failure = match super::limits_read(&state) {
            fr_wire::web_rpc::RpcResult::Err(failure) => failure,
            fr_wire::web_rpc::RpcResult::Ok(_) => panic!("an unreachable store must refuse"),
        };
        assert_eq!(failure.error.code, "gateway/internal");
    }

    #[test]
    fn the_exact_routes_cover_file_export_and_deliverables() {
        let paths: Vec<&str> = ROUTES.iter().map(|(path, _, _)| *path).collect();
        assert!(paths.contains(&"/api/file"));
        assert!(paths.contains(&"/api/session.export"));
        assert!(paths.contains(&"/api/present.host"));
        assert!(paths.contains(&"/api/present.open"));
        assert!(paths.contains(&"/api/changes.summary"));
        assert!(paths.contains(&"/api/changes.open"));
        assert!(paths.contains(&"/api/changes.diff"));
        assert!(paths.contains(&"/api/session/uploadFileBinary"));
        assert_eq!(paths.len(), 8);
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
        // An intermediate frame only accumulates: no host vtable is needed,
        // and the reply is a bare ack (the HTTP envelope rides the terminal
        // frame's early response).
        let reply = dispatch(
            &state,
            super::METHOD_BODY_FRAME,
            br#"{"seq":0,"chunk":"aGk=","end":false,"route":"/api/session/uploadFileBinary","query":"sessionId=s1","conn":"c1"}"#,
        )
        .expect("valid frame");
        let value: Value = serde_json::from_slice(&reply).expect("JSON");
        assert_eq!(value["ack"], true);
        assert!(value.get("response").is_none(), "no early answer mid-body");
        // A gap in the frame ordinals is a carrier ordering fault.
        dispatch(
            &state,
            super::METHOD_BODY_FRAME,
            br#"{"seq":2,"chunk":"","end":false,"route":"/api/session/uploadFileBinary","query":"","conn":"c1"}"#,
        )
        .expect_err("a skipped seq refuses");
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
        fn fs_mkdir(&self, _path: &str) -> Result<(), String> {
            Err("unused".to_owned())
        }

        fn fs_list_dir(&self, _t: &FsTarget) -> Result<Result<Vec<DirEntryRow>, String>, String> {
            Err("unused".to_owned())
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
        // The reply always reports the bridge outcome; the emit failure only
        // warns (the kernel producer is not failed by a lost notification).
        assert!(result.contains("\"bridged\":true"), "{result:?}");
    }
}

#[cfg(test)]
mod w4c_stream_poll_tests {
    use super::*;

    /// The poll log records the (service, method, token/streamId) each
    /// scripted require observed.
    static POLLS: Mutex<Vec<(String, u32, String)>> = Mutex::new(Vec::new());

    /// The shell state over a scripted vtable that records each poll and
    /// answers per band (the W4-c routing judgment: one stream-id
    /// prefix, one domain face).
    fn routed_state() -> ShellState {
        extern "C" fn require(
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
            // SAFETY: the host passes valid buffers for their lengths.
            let service = unsafe {
                std::str::from_utf8_unchecked(fr_host_link::read_host_slice(service, service_len))
            };
            let request: Value = if in_len == 0 || in_data.is_null() {
                Value::Null
            } else {
                // SAFETY: nonzero length with a valid pointer.
                serde_json::from_slice(unsafe { fr_host_link::read_host_slice(in_data, in_len) })
                    .unwrap_or(Value::Null)
            };
            let key = request
                .get("token")
                .or_else(|| request.get("streamId"))
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_owned();
            POLLS
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .push((service.to_owned(), method, key));
            let reply = match (service, method) {
                ("jobs", m) if m == fr_wire::services::jobs::METHOD_ROWS => {
                    serde_json::json!({ "changed": true, "cursor": 3, "rows": [] })
                }
                ("jobs", m) if m == fr_wire::services::jobs::METHOD_FOLLOW_POLL => {
                    serde_json::json!({ "frames": [], "cursor": 7, "closed": true })
                }
                ("terminals", m)
                    if m == fr_wire::services::terminals_browser::METHOD_ATTACH_POLL =>
                {
                    serde_json::json!({ "frames": [], "cursor": 5, "closed": false })
                }
                ("workspace", m) if m == fr_wire::services::workspace::METHOD_FOLLOW_POLL => {
                    serde_json::json!({ "frames": [], "cursor": 2 })
                }
                ("session-search", m)
                    if m == fr_wire::services::session_search::METHOD_STREAM_POLL =>
                {
                    serde_json::json!({ "frames": [], "cursor": 4, "closed": true })
                }
                _ => serde_json::json!({ "error": "unscripted" }),
            };
            let bytes = reply.to_string();
            if bytes.len() > cap {
                return 1; // STATUS_CAPACITY
            }
            // SAFETY: capacity was checked; the lengths are the host's contract.
            unsafe {
                std::ptr::copy_nonoverlapping(bytes.as_ptr(), out_buf, bytes.len());
                *out_len = bytes.len();
            }
            0
        }
        let host = dougong_abi::HostExports {
            host_handle: std::ptr::null_mut(),
            require,
            ..fr_wire::vtable::inert_host_exports()
        };
        ShellState::new(Some(host), Value::Null)
    }

    #[test]
    fn stream_poll_routes_by_prefix() {
        // Four streams ride one poll face: the stream-id prefix names
        // the domain (the W4-c multi-domain routing judgment); the
        // cursor stays independent per stream and a domain `closed`
        // rides through.
        POLLS
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clear();
        let state = routed_state();
        let poll = |stream_id: &str, cursor: u64| -> Value {
            let payload =
                serde_json::json!({ "streamId": stream_id, "cursor": cursor }).to_string();
            let reply = dispatch(&state, super::METHOD_STREAM_POLL, payload.as_bytes())
                .expect("poll answers");
            serde_json::from_slice(&reply).expect("poll JSON")
        };
        let rows = poll("job-list-9", 0);
        assert_eq!(rows["changed"], true, "{rows}");
        assert_eq!(rows["cursor"], 3);
        let follow = poll("job-follow-4", 0);
        assert_eq!(follow["closed"], true, "{follow}");
        let attach = poll("term-attach-2", 1);
        assert_eq!(attach["closed"], false, "{attach}");
        assert_eq!(attach["cursor"], 5);
        let workspace = poll("ws-legacy", 0);
        assert_eq!(workspace["cursor"], 2, "{workspace}");
        let search = poll("search-stream-t1", 1);
        assert_eq!(search["closed"], true, "{search}");
        assert_eq!(search["cursor"], 4);
        let recorded = POLLS
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clone();
        assert!(
            recorded.iter().any(|(service, method, key)| {
                service == fr_wire::services::session_search::SERVICE_NAME
                    && *method == fr_wire::services::session_search::METHOD_STREAM_POLL
                    && key == "t1"
            }),
            "{recorded:?}"
        );
        assert!(
            workspace.get("closed").is_some(),
            "the workspace tail answers closed"
        );
        // The recorded requires: exactly the four domain faces in order.
        let faces: Vec<(String, u32, String)> = POLLS
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clone();
        assert_eq!(
            faces,
            vec![
                (
                    "jobs".to_owned(),
                    fr_wire::services::jobs::METHOD_ROWS,
                    "9".to_owned()
                ),
                (
                    "jobs".to_owned(),
                    fr_wire::services::jobs::METHOD_FOLLOW_POLL,
                    "4".to_owned()
                ),
                (
                    "terminals".to_owned(),
                    fr_wire::services::terminals_browser::METHOD_ATTACH_POLL,
                    "term-attach-2".to_owned()
                ),
                (
                    "workspace".to_owned(),
                    fr_wire::services::workspace::METHOD_FOLLOW_POLL,
                    String::new()
                ),
                (
                    "session-search".to_owned(),
                    fr_wire::services::session_search::METHOD_STREAM_POLL,
                    "t1".to_owned()
                ),
            ],
            "each prefix routes to its own domain face: {faces:?}"
        );
    }
}

#[cfg(test)]
mod w4c_inject_tests {
    use super::*;

    /// The W4-c inject rows: the terminal adapter forwards the browser
    /// band and the observation band; the environment/create cwd chain
    /// reads the working-directory face (the undeclared gate refuses an
    /// un-injected require — the real-boot probe caught the missing
    /// schedule row in W4-b).
    #[test]
    fn the_descriptor_pins_the_static_inject_set() {
        let value: Value = serde_json::from_slice(&descriptor_bytes()).expect("descriptor is JSON");
        let inject = value["inject"].as_array().expect("inject rows");
        for row in ["jobs", "terminals", "working-directory"] {
            assert!(
                inject.contains(&serde_json::json!(row)),
                "the static inject set carries {row}: {inject:?}"
            );
        }
        // The domain constants stay the injected service names (an
        // equality pin: the adapter requires exactly these faces).
        assert_eq!(fr_wire::services::jobs::SERVICE_NAME, "jobs");
        assert_eq!(
            fr_wire::services::terminals_browser::SERVICE_NAME,
            "terminals"
        );
        assert_eq!(
            fr_wire::services::working_directory::SERVICE_NAME,
            "working-directory"
        );
    }
}
