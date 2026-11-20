//! ACP v1 wire shapes and JSON-RPC framing shared by the ACP server and the
//! delegation bridge (dsh `@agentclientprotocol/sdk@1.4.0` behavior).
//!
//! The stable ACP v1 surface is newline-delimited JSON-RPC over stdio: one
//! JSON document per line, blank lines skipped, batches reserved for the
//! experimental v2 negotiation (never enabled by this module). The
//! server-side state machine lives in `fr-acp`; the client-side one lives in
//! `fr-subagent-acp`; both decode and encode through the frames here so the
//! two directions cannot drift.
//!
//! Wire field names are protocol-verbatim camelCase (PRD 4.4 exempts
//! protocol shapes from the Rust naming rule).

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

/// The only ACP protocol version this repository speaks.
pub const PROTOCOL_VERSION: u16 = 1;

/// The stable ACP method names the agent side serves or calls.
pub mod methods {
    /// `initialize` (client → agent).
    pub const AGENT_INITIALIZE: &str = "initialize";
    /// `authenticate` (client → agent).
    pub const AGENT_AUTHENTICATE: &str = "authenticate";
    /// `session/new` (client → agent).
    pub const AGENT_SESSION_NEW: &str = "session/new";
    /// `session/list` (client → agent).
    pub const AGENT_SESSION_LIST: &str = "session/list";
    /// `session/resume` (client → agent).
    pub const AGENT_SESSION_RESUME: &str = "session/resume";
    /// `session/close` (client → agent).
    pub const AGENT_SESSION_CLOSE: &str = "session/close";
    /// `session/set_config_option` (client → agent).
    pub const AGENT_SESSION_SET_CONFIG_OPTION: &str = "session/set_config_option";
    /// `session/prompt` (client → agent).
    pub const AGENT_SESSION_PROMPT: &str = "session/prompt";
    /// `session/cancel` (client → agent notification).
    pub const AGENT_SESSION_CANCEL: &str = "session/cancel";
    /// `session/update` (agent → client notification).
    pub const CLIENT_SESSION_UPDATE: &str = "session/update";
    /// `session/request_permission` (agent → client request).
    pub const CLIENT_SESSION_REQUEST_PERMISSION: &str = "session/request_permission";
    /// `$/cancel_request` (protocol-level request cancellation notification).
    pub const PROTOCOL_CANCEL_REQUEST: &str = "$/cancel_request";
}

/// The JSON-RPC error codes the ACP transport uses (SDK `RequestError`).
pub mod error_codes {
    /// Invalid JSON text (-32700).
    pub const PARSE_ERROR: i64 = -32_700;
    /// A valid JSON value that is not a valid request object (-32600).
    pub const INVALID_REQUEST: i64 = -32_600;
    /// The method has no registered handler (-32601).
    pub const METHOD_NOT_FOUND: i64 = -32_601;
    /// Invalid method parameters (-32602).
    pub const INVALID_PARAMS: i64 = -32_602;
    /// Internal handler failure (-32603).
    pub const INTERNAL_ERROR: i64 = -32_603;
    /// The request was aborted by `$/cancel_request` (-32800).
    pub const REQUEST_CANCELLED: i64 = -32_800;
}

/// A JSON-RPC request id: string, finite number, or null.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(untagged)]
pub enum Id {
    /// A numeric id (finite JSON number).
    Number(serde_json::Number),
    /// A string id.
    String(String),
    /// The null id (allowed by JSON-RPC for notifications in some stacks).
    Null,
}

/// The JSON-RPC error object of one failed response.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RpcError {
    /// The numeric error code.
    pub code: i64,
    /// The human-readable message.
    pub message: String,
    /// Optional structured detail.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub data: Option<Value>,
}

impl RpcError {
    /// The parse-error object (SDK `RequestError.parseError`).
    #[must_use]
    pub fn parse_error() -> Self {
        Self {
            code: error_codes::PARSE_ERROR,
            message: "Parse error".to_owned(),
            data: None,
        }
    }

    /// The invalid-request object with the SDK message suffix.
    #[must_use]
    pub fn invalid_request(detail: &str) -> Self {
        Self {
            code: error_codes::INVALID_REQUEST,
            message: format!("Invalid request: {detail}"),
            data: None,
        }
    }

    /// The method-not-found object; the SDK keeps the method in message and
    /// data.
    #[must_use]
    pub fn method_not_found(method: &str) -> Self {
        Self {
            code: error_codes::METHOD_NOT_FOUND,
            message: format!("\"Method not found\": {method}"),
            data: Some(json!({ "method": method })),
        }
    }

    /// The invalid-params object with the SDK message suffix.
    #[must_use]
    pub fn invalid_params(detail: &str) -> Self {
        Self {
            code: error_codes::INVALID_PARAMS,
            message: format!("Invalid params: {detail}"),
            data: None,
        }
    }

    /// The internal-error object with the SDK message suffix.
    #[must_use]
    pub fn internal_error(detail: &str) -> Self {
        Self {
            code: error_codes::INTERNAL_ERROR,
            message: format!("Internal error: {detail}"),
            data: None,
        }
    }

    /// The request-cancelled object.
    #[must_use]
    pub fn request_cancelled() -> Self {
        Self {
            code: error_codes::REQUEST_CANCELLED,
            message: "Request cancelled".to_owned(),
            data: None,
        }
    }
}

/// One incoming request frame.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RequestFrame {
    /// The caller-assigned id.
    pub id: Id,
    /// The method name.
    pub method: String,
    /// The params object (`{}` when the frame omitted params).
    pub params: Value,
}

/// One incoming notification frame.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NotificationFrame {
    /// The method name.
    pub method: String,
    /// The params object (`{}` when the frame omitted params).
    pub params: Value,
}

/// One incoming response frame, either fulfilled or failed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ResponseFrame {
    /// The id of the request this response answers.
    pub id: Id,
    /// The result value, or the error object.
    pub outcome: Result<Value, RpcError>,
}

/// One classified incoming frame.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Incoming {
    /// A request expecting a response.
    Request(RequestFrame),
    /// A fire-and-forget notification.
    Notification(NotificationFrame),
    /// A response to an earlier request.
    Response(ResponseFrame),
    /// A response-shaped object with no valid id/result/error pair; never
    /// answered (the SDK treats it as a malformed response, not a call).
    ResponseShaped,
}

/// Why one value cannot be classified as an ACP v1 frame.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FrameFailure {
    /// The value is a JSON array: v1 does not enable batches. The connection
    /// must close after reporting this (the SDK's stable connection throws).
    Batch,
    /// The value is not a valid JSON-RPC envelope; answer `-32600`.
    InvalidRequest(String),
}

/// Classifies one parsed JSON value into an ACP v1 frame.
///
/// # Errors
///
/// Returns [`FrameFailure::Batch`] for a JSON array (v1 has no batch
/// frames) and [`FrameFailure::InvalidRequest`] for any other value that is
/// not a valid request, notification, or response object.
pub fn classify(value: &Value) -> Result<Incoming, FrameFailure> {
    if value.is_array() {
        return Err(FrameFailure::Batch);
    }
    let Some(object) = value.as_object() else {
        return Err(FrameFailure::InvalidRequest(
            "frame must be a JSON object".to_owned(),
        ));
    };
    if object.get("jsonrpc").and_then(Value::as_str) != Some("2.0") {
        return Err(FrameFailure::InvalidRequest(
            "frame must carry jsonrpc \"2.0\"".to_owned(),
        ));
    }
    let method = object.get("method");
    let id = object.get("id");
    if let Some(method) = method {
        let Some(method) = method.as_str() else {
            return Err(FrameFailure::InvalidRequest(
                "method must be a string".to_owned(),
            ));
        };
        let params = match object.get("params") {
            None | Some(Value::Null) => json!({}),
            Some(params) => params.clone(),
        };
        return match id {
            None => Ok(Incoming::Notification(NotificationFrame {
                method: method.to_owned(),
                params,
            })),
            Some(id) => {
                let id = parse_id(id).ok_or_else(|| {
                    FrameFailure::InvalidRequest(
                        "request id must be a string, a finite number, or null".to_owned(),
                    )
                })?;
                Ok(Incoming::Request(RequestFrame {
                    id,
                    method: method.to_owned(),
                    params,
                }))
            }
        };
    }
    let Some(id) = id.and_then(parse_id) else {
        return Ok(Incoming::ResponseShaped);
    };
    match (object.get("result"), object.get("error")) {
        (Some(result), None) => Ok(Incoming::Response(ResponseFrame {
            id,
            outcome: Ok(result.clone()),
        })),
        (None, Some(error)) => match serde_json::from_value::<RpcError>(error.clone()) {
            Ok(error) => Ok(Incoming::Response(ResponseFrame {
                id,
                outcome: Err(error),
            })),
            Err(_invalid_error) => Ok(Incoming::ResponseShaped),
        },
        _ => Ok(Incoming::ResponseShaped),
    }
}

/// Parses one id value; `None` when the value is not a legal JSON-RPC id.
fn parse_id(value: &Value) -> Option<Id> {
    match value {
        Value::String(text) => Some(Id::String(text.clone())),
        Value::Null => Some(Id::Null),
        Value::Number(number) if number.is_i64() || number.is_u64() || number.is_f64() => {
            Some(Id::Number(number.clone()))
        }
        Value::Number(_) | Value::Bool(_) | Value::Array(_) | Value::Object(_) => None,
    }
}

/// Serializes one request frame.
#[must_use]
pub fn request_frame(id: &Id, method: &str, params: &Value) -> Value {
    json!({ "jsonrpc": "2.0", "id": id, "method": method, "params": params })
}

/// Serializes one notification frame.
#[must_use]
pub fn notification_frame(method: &str, params: &Value) -> Value {
    json!({ "jsonrpc": "2.0", "method": method, "params": params })
}

/// Serializes one successful response frame.
#[must_use]
pub fn result_frame(id: &Id, result: &Value) -> Value {
    json!({ "jsonrpc": "2.0", "id": id, "result": result })
}

/// Serializes one failed response frame.
#[must_use]
pub fn error_frame(id: &Id, error: &RpcError) -> Value {
    json!({ "jsonrpc": "2.0", "id": id, "error": error })
}

/// Serializes one frame as a newline-terminated wire line.
#[must_use]
pub fn encode_line(frame: &Value) -> String {
    let mut line = frame.to_string();
    line.push('\n');
    line
}

/// The maximum bytes one line may occupy before the peer is treated as
/// hostile: `16 MiB`, the same bound the host reply faces already enforce.
///
/// A peer that never emits a newline must not grow the resident buffer
/// without limit (fr is a long-lived process; dsh's `LineBuffer` carries
/// the same theoretical exposure, foundation.md item 15 documents the
/// deliberate hardening deviation).
pub const MAX_LINE_BYTES: usize = 16 * 1024 * 1024;

/// Incremental newline splitter over a byte stream (SDK `LineBuffer`): only
/// the newly pushed chunk is scanned, so splitting costs O(total bytes).
///
/// `push` refuses when the *incomplete* line exceeds [`MAX_LINE_BYTES`] with
/// the byte count that tripped the cap: the caller answers the failure
/// fail-closed and closes instead of buffering a peer-controlled unbounded
/// allocation. A single complete line that arrives newline-terminated inside
/// delivered chunks is handed through (the JSON frame layer and the reply
/// capacity face bound that path downstream) — the cap governs the
/// never-terminating peer, which is the unbounded-growth shape.
#[derive(Debug, Default)]
pub struct LineBuffer {
    /// Bytes of the current incomplete line.
    pending: Vec<u8>,
}

impl LineBuffer {
    /// Consumes one chunk, returning every complete line without its
    /// trailing newline.
    ///
    /// # Errors
    ///
    /// Returns the oversized byte count when the incomplete line exceeds
    /// [`MAX_LINE_BYTES`]; the buffer keeps its state so the caller can
    /// drain diagnostics before closing.
    pub fn push(&mut self, chunk: &[u8]) -> Result<Vec<Vec<u8>>, usize> {
        let mut lines = Vec::new();
        let mut start = 0;
        for (index, byte) in chunk.iter().enumerate() {
            if *byte != b'\n' {
                continue;
            }
            let mut line = std::mem::take(&mut self.pending);
            line.extend_from_slice(&chunk[start..index]);
            lines.push(line);
            start = index + 1;
        }
        if start < chunk.len() {
            self.pending.extend_from_slice(&chunk[start..]);
        }
        if self.pending.len() > MAX_LINE_BYTES {
            return Err(self.pending.len());
        }
        Ok(lines)
    }

    /// Returns the trailing unterminated line and resets the buffer.
    pub fn flush(&mut self) -> Option<Vec<u8>> {
        if self.pending.is_empty() {
            None
        } else {
            Some(std::mem::take(&mut self.pending))
        }
    }
}

/// One implementation identity (`Implementation` in the ACP schema).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Implementation {
    /// Programmatic name.
    pub name: String,
    /// Optional human-readable title.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    /// Optional version string.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub version: Option<String>,
}

/// `initialize` params.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct InitializeParams {
    /// The client's latest supported protocol version.
    pub protocol_version: u16,
    /// The client's capability object (opaque; the server reads none of it,
    /// matching dsh's `clientCapabilities: {}` handling).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub client_capabilities: Option<Value>,
    /// The client's implementation identity.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub client_info: Option<Implementation>,
}

/// MCP transport capabilities the agent advertises.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct McpCapabilities {
    /// Streamable HTTP MCP support.
    #[serde(default)]
    pub http: bool,
}

/// Prompt content capabilities the agent advertises.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PromptCapabilities {
    /// Inline image prompt support (the dsh conditional advertisement).
    pub image: bool,
    /// Inline audio prompt support (always `false`).
    pub audio: bool,
    /// Embedded resource prompt support (always `false`).
    pub embedded_context: bool,
}

/// Session lifecycle capabilities the agent advertises.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct SessionCapabilities {
    /// `session/list` support (`{}` when advertised).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub list: Option<Value>,
    /// `session/resume` support (`{}` when advertised).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub resume: Option<Value>,
    /// `session/close` support (`{}` when advertised).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub close: Option<Value>,
}

/// Agent capabilities advertised at initialization.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AgentCapabilities {
    /// MCP transport capabilities.
    pub mcp_capabilities: McpCapabilities,
    /// Prompt content capabilities.
    pub prompt_capabilities: PromptCapabilities,
    /// Session lifecycle capabilities.
    pub session_capabilities: SessionCapabilities,
}

/// `initialize` result.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct InitializeResult {
    /// The selected protocol version (always [`PROTOCOL_VERSION`]).
    pub protocol_version: u16,
    /// The agent implementation identity.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub agent_info: Option<Implementation>,
    /// The advertised capabilities.
    pub agent_capabilities: AgentCapabilities,
    /// Authentication methods (always empty: authentication is a no-op).
    #[serde(default)]
    pub auth_methods: Vec<Value>,
}

/// `authenticate` params.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AuthenticateParams {
    /// The advertised authentication method id.
    pub method_id: String,
}

/// One name/value pair (`EnvVariable` / `HttpHeader` in the ACP schema).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct NameValue {
    /// The entry name.
    pub name: String,
    /// The entry value.
    pub value: String,
}

/// One standard MCP server declaration from `session/new` or
/// `session/resume`.
///
/// The ACP schema models stdio and HTTP transports as a closed tagged union;
/// this struct keeps the raw fields so the server can validate the exact
/// stdio/HTTP rules itself (`type` absent means stdio).
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct McpServerDeclaration {
    /// Human-readable server name.
    pub name: String,
    /// Transport discriminator: absent for stdio, `http` for Streamable HTTP.
    #[serde(default, rename = "type", skip_serializing_if = "Option::is_none")]
    pub transport: Option<String>,
    /// Absolute executable path (stdio only).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub command: Option<String>,
    /// Command-line arguments (stdio only).
    #[serde(default)]
    pub args: Vec<String>,
    /// Environment entries (stdio only).
    #[serde(default)]
    pub env: Vec<NameValue>,
    /// Absolute HTTP(S) URL (HTTP only).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub url: Option<String>,
    /// Request headers (HTTP only).
    #[serde(default)]
    pub headers: Vec<NameValue>,
}

/// `session/new` params.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct NewSessionParams {
    /// Absolute workspace directory.
    pub cwd: String,
    /// Additional workspace roots (rejected when non-empty).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub additional_directories: Option<Vec<String>>,
    /// MCP server declarations to mount in the new session.
    #[serde(default)]
    pub mcp_servers: Vec<McpServerDeclaration>,
}

/// One selectable value of a session configuration option.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SessionConfigChoice {
    /// Opaque value id.
    pub value: String,
    /// Human-readable label.
    pub name: String,
    /// Optional description.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
}

/// One provider group of selectable values.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SessionConfigGroup {
    /// The group identity (the provider route key).
    pub group: String,
    /// Human-readable group label.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    /// The group's selectable values.
    pub options: Vec<SessionConfigChoice>,
}

/// The selectable values of one select option: a flat choice list (the
/// reasoning effort) or provider groups (the model).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum SessionConfigSelectOptions {
    /// A flat list of selectable values.
    Flat(Vec<SessionConfigChoice>),
    /// Provider-grouped values.
    Grouped(Vec<SessionConfigGroup>),
}

/// One complete session configuration option and its current value.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SessionConfigOption {
    /// Stable option id (`model` or `reasoning_effort`).
    pub id: String,
    /// Human-readable label.
    pub name: String,
    /// Optional description.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    /// Optional UX category (`model` or `thought_level`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub category: Option<String>,
    /// The option type (always `select` for this server).
    #[serde(rename = "type")]
    pub option_type: String,
    /// The currently selected opaque value.
    pub current_value: String,
    /// The selectable values (flat or provider-grouped).
    pub options: SessionConfigSelectOptions,
}

/// `session/new` result.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct NewSessionResult {
    /// The created session id.
    pub session_id: String,
    /// The complete configuration-option state.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub config_options: Option<Vec<SessionConfigOption>>,
}

/// `session/list` params.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ListSessionsParams {
    /// Optional absolute workspace filter.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cwd: Option<String>,
    /// Opaque continuation token from a previous page.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cursor: Option<String>,
}

/// One persisted session summary returned by `session/list`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SessionInfo {
    /// The persisted session id.
    pub session_id: String,
    /// The session's absolute workspace.
    pub cwd: String,
}

/// `session/list` result.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ListSessionsResult {
    /// The page entries in newest-first order.
    pub sessions: Vec<SessionInfo>,
    /// The continuation token for the next page.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub next_cursor: Option<String>,
}

/// `session/resume` params.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ResumeSessionParams {
    /// The persisted inactive session id.
    pub session_id: String,
    /// The caller's absolute workspace (must match the persisted one).
    pub cwd: String,
    /// Additional workspace roots (rejected when non-empty).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub additional_directories: Option<Vec<String>>,
    /// MCP server declarations to mount in the resumed session.
    #[serde(default)]
    pub mcp_servers: Vec<McpServerDeclaration>,
}

/// `session/resume` result.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ResumeSessionResult {
    /// The complete configuration-option state.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub config_options: Option<Vec<SessionConfigOption>>,
}

/// `session/close` params.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CloseSessionParams {
    /// The session to close.
    pub session_id: String,
}

/// `session/set_config_option` params.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SetSessionConfigParams {
    /// The target session.
    pub session_id: String,
    /// The advertised option id.
    pub config_id: String,
    /// The requested value (the handler requires a string).
    pub value: Value,
}

/// `session/set_config_option` result.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SetSessionConfigResult {
    /// The complete resulting option state.
    pub config_options: Vec<SessionConfigOption>,
}

/// `session/cancel` params.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CancelParams {
    /// The session whose work is cancelled.
    pub session_id: String,
}

/// `$/cancel_request` params.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CancelRequestParams {
    /// The in-flight request id to abort.
    pub request_id: Id,
}

/// One ACP wire content block (`ContentBlock` in the ACP schema).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum AcpContentBlock {
    /// Plain or Markdown text.
    Text {
        /// The text payload.
        text: String,
    },
    /// Inline base64 image (prompt input or assistant output).
    Image {
        /// Canonical RFC 4648 base64 of the encoded image.
        data: String,
        /// The MIME type (`image/png`, `image/jpeg`, `image/webp`,
        /// `image/gif`).
        #[serde(rename = "mimeType")]
        mime_type: String,
    },
    /// A resource reference by URI (baseline prompt content).
    ResourceLink {
        /// Human-readable resource name.
        name: String,
        /// The resource URI.
        uri: String,
        /// Optional display title.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        title: Option<String>,
        /// Optional description.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        description: Option<String>,
        /// Optional MIME type.
        #[serde(default, rename = "mimeType", skip_serializing_if = "Option::is_none")]
        mime_type: Option<String>,
        /// Optional byte size.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        size: Option<u64>,
    },
    /// Inline audio (never supported).
    Audio {
        /// Canonical base64 audio payload.
        data: String,
        /// The audio MIME type.
        #[serde(rename = "mimeType")]
        mime_type: String,
    },
    /// An embedded resource (never supported).
    Resource {
        /// The opaque embedded-resource object.
        resource: Value,
    },
}

/// `session/prompt` params.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PromptParams {
    /// The target session.
    pub session_id: String,
    /// The ordered prompt content blocks.
    pub prompt: Vec<AcpContentBlock>,
}

/// The ACP terminal-reason vocabulary (`StopReason`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum StopReason {
    /// The turn ended successfully.
    EndTurn,
    /// The turn hit the model output cap.
    MaxTokens,
    /// The turn hit the request budget between user turns.
    MaxTurnRequests,
    /// The model refused to continue.
    Refusal,
    /// The client cancelled the turn.
    Cancelled,
}

/// `session/prompt` result.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PromptResult {
    /// Why the turn stopped.
    pub stop_reason: StopReason,
}

/// `session/update` notification params.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SessionNotification {
    /// The session the update belongs to.
    pub session_id: String,
    /// The update payload.
    pub update: SessionUpdate,
}

/// One content item produced by a tool call.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum ToolCallContent {
    /// A standard content block.
    Content {
        /// The content block.
        content: AcpContentBlock,
    },
    /// A file modification shown as a diff.
    Diff {
        /// The modified file path.
        path: String,
        /// The previous text.
        #[serde(default, rename = "oldText", skip_serializing_if = "Option::is_none")]
        old_text: Option<String>,
        /// The new text.
        #[serde(default, rename = "newText", skip_serializing_if = "Option::is_none")]
        new_text: Option<String>,
    },
    /// An embedded terminal reference.
    Terminal {
        /// The terminal id.
        #[serde(rename = "terminalId")]
        terminal_id: String,
    },
    /// A future tool-content variant (retained as an ignored unit).
    #[serde(other)]
    Other,
}

/// One session update (`SessionUpdate` in the ACP schema). The server only
/// produces the committed variants below; unknown variants decode to
/// [`SessionUpdate::Other`] for tolerant clients.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "sessionUpdate", rename_all = "snake_case")]
pub enum SessionUpdate {
    /// A committed chunk of the agent's message.
    AgentMessageChunk {
        /// The committed message id, when the agent emits chunks.
        #[serde(default, rename = "messageId", skip_serializing_if = "Option::is_none")]
        message_id: Option<String>,
        /// The content chunk.
        content: AcpContentBlock,
    },
    /// A committed chunk of the agent's reasoning.
    AgentThoughtChunk {
        /// The committed message id.
        #[serde(default, rename = "messageId", skip_serializing_if = "Option::is_none")]
        message_id: Option<String>,
        /// The content chunk.
        content: AcpContentBlock,
    },
    /// A new tool call.
    ToolCall {
        /// The tool call id.
        #[serde(rename = "toolCallId")]
        tool_call_id: String,
        /// Human-readable title.
        title: String,
        /// Optional tool kind.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        kind: Option<String>,
        /// Optional execution status.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        status: Option<String>,
        /// The model's raw arguments, when parseable as JSON.
        #[serde(default, rename = "rawInput", skip_serializing_if = "Option::is_none")]
        raw_input: Option<Value>,
    },
    /// A progress or completion update for an existing tool call.
    ToolCallUpdate {
        /// The tool call id.
        #[serde(rename = "toolCallId")]
        tool_call_id: String,
        /// Updated execution status.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        status: Option<String>,
        /// Produced content.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        content: Option<Vec<ToolCallContent>>,
    },
    /// The complete configuration-option state changed.
    ConfigOptionUpdate {
        /// The complete option state.
        #[serde(rename = "configOptions")]
        config_options: Vec<SessionConfigOption>,
    },
    /// The context-window occupancy changed.
    UsageUpdate {
        /// Tokens currently in context.
        used: u64,
        /// Total context-window size.
        size: u64,
    },
    /// A future update variant (ignored by tolerant clients).
    #[serde(other)]
    Other,
}

/// One advertised permission choice.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PermissionOption {
    /// The opaque option id.
    pub option_id: String,
    /// Human-readable label.
    pub name: String,
    /// The ACP option kind (`allow_once`, `reject_once`, ...).
    pub kind: String,
}

/// The tool call identity carried by a permission request.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PermissionToolCall {
    /// The tool call under decision.
    pub tool_call_id: String,
}

/// `session/request_permission` params.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RequestPermissionParams {
    /// The session owning the tool call.
    pub session_id: String,
    /// The tool call identity.
    pub tool_call: PermissionToolCall,
    /// The advertised one-shot choices.
    pub options: Vec<PermissionOption>,
}

/// The client's permission decision.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "outcome", rename_all = "snake_case")]
pub enum PermissionOutcome {
    /// The prompt turn was cancelled before a decision.
    Cancelled,
    /// One advertised option was selected.
    Selected {
        /// The selected option id.
        #[serde(rename = "optionId")]
        option_id: String,
    },
}

/// `session/request_permission` result: the decision object itself (the SDK
/// shape is `{outcome: "selected", optionId}` or `{outcome: "cancelled"}`).
pub type RequestPermissionResult = PermissionOutcome;

#[cfg(test)]
mod tests {
    use super::{
        AcpContentBlock, AgentCapabilities, CancelRequestParams, FrameFailure, Id, Incoming,
        InitializeResult, LineBuffer, MAX_LINE_BYTES, McpCapabilities, McpServerDeclaration,
        NewSessionParams, PermissionOption, PermissionOutcome, PromptCapabilities,
        RequestPermissionParams, RequestPermissionResult, RpcError, SessionCapabilities,
        SessionConfigChoice, SessionConfigGroup, SessionConfigOption, SessionConfigSelectOptions,
        SessionInfo, SessionNotification, SessionUpdate, StopReason, ToolCallContent, classify,
        encode_line, error_frame, notification_frame, request_frame, result_frame,
    };
    use serde_json::{Value, json};

    fn parse(text: &str) -> Value {
        serde_json::from_str(text).expect("test JSON parses")
    }

    #[test]
    fn classify_distinguishes_requests_notifications_and_responses() {
        let request = parse(r#"{"jsonrpc":"2.0","id":"r1","method":"initialize","params":{}}"#);
        match classify(&request).expect("request") {
            Incoming::Request(frame) => {
                assert_eq!(frame.id, Id::String("r1".to_owned()));
                assert_eq!(frame.method, "initialize");
            }
            other => panic!("expected request, got {other:?}"),
        }
        let notification =
            parse(r#"{"jsonrpc":"2.0","method":"session/cancel","params":{"sessionId":"s"}}"#);
        assert!(matches!(
            classify(&notification).expect("notification"),
            Incoming::Notification(_)
        ));
        let response = parse(r#"{"jsonrpc":"2.0","id":7,"result":{}}"#);
        match classify(&response).expect("response") {
            Incoming::Response(frame) => {
                assert_eq!(frame.id, Id::Number(serde_json::Number::from(7)));
                assert_eq!(frame.outcome, Ok(json!({})));
            }
            other => panic!("expected response, got {other:?}"),
        }
        let error_response =
            parse(r#"{"jsonrpc":"2.0","id":7,"error":{"code":-32602,"message":"Invalid params"}}"#);
        match classify(&error_response).expect("error response") {
            Incoming::Response(frame) => {
                assert_eq!(
                    frame.outcome.expect_err("error"),
                    RpcError {
                        code: -32_602,
                        message: "Invalid params".to_owned(),
                        data: None
                    }
                );
            }
            other => panic!("expected response, got {other:?}"),
        }
    }

    #[test]
    fn classify_rejects_malformed_envelopes_and_batches() {
        assert_eq!(
            classify(&json!([{"jsonrpc":"2.0","method":"initialize"}])),
            Err(FrameFailure::Batch)
        );
        assert!(matches!(
            classify(&json!({"jsonrpc":"1.0","method":"x"})),
            Err(FrameFailure::InvalidRequest(_))
        ));
        assert!(matches!(
            classify(&json!({"jsonrpc":"2.0","id":{},"method":"x"})),
            Err(FrameFailure::InvalidRequest(_))
        ));
        assert_eq!(
            classify(&json!({"jsonrpc":"2.0","id":1})),
            Ok(Incoming::ResponseShaped)
        );
        assert_eq!(
            classify(&json!({"jsonrpc":"2.0","id":1,"result":{},"error":{}})),
            Ok(Incoming::ResponseShaped)
        );
    }

    #[test]
    fn notification_params_default_to_an_empty_object() {
        let frame = parse(r#"{"jsonrpc":"2.0","method":"notify"}"#);
        match classify(&frame).expect("notification") {
            Incoming::Notification(notification) => assert_eq!(notification.params, json!({})),
            other => panic!("expected notification, got {other:?}"),
        }
    }

    #[test]
    fn line_buffer_splits_across_chunks_and_flushes_the_tail() {
        let mut buffer = LineBuffer::default();
        assert_eq!(buffer.push(b"{\"a\":"), Ok(Vec::<Vec<u8>>::new()));
        assert_eq!(
            buffer.push(b"1}\n\n{\"b\""),
            Ok(vec![b"{\"a\":1}".to_vec(), Vec::new()])
        );
        assert_eq!(buffer.flush(), Some(b"{\"b\"".to_vec()));
        assert_eq!(buffer.flush(), None);
    }

    /// The line cap (foundation.md item 15): a peer that never emits a
    /// newline cannot grow the buffer without bound — the push past
    /// `MAX_LINE_BYTES` refuses with the offending size.
    #[test]
    fn line_buffer_refuses_an_oversized_unterminated_line() {
        let mut buffer = LineBuffer::default();
        // Exactly at the cap is fine; one byte past refuses.
        let at_cap = vec![b'x'; MAX_LINE_BYTES];
        assert_eq!(buffer.push(&at_cap), Ok(Vec::<Vec<u8>>::new()));
        let error = buffer
            .push(b"!")
            .expect_err("one byte past the cap refuses");
        assert_eq!(error, MAX_LINE_BYTES + 1);
        // Complete lines still close before the cap trips.
        let mut fresh = LineBuffer::default();
        let head = vec![b'y'; MAX_LINE_BYTES];
        let oversized_line = [head, b"\n".to_vec()].concat();
        assert_eq!(
            fresh.push(&oversized_line),
            Ok(vec![vec![b'y'; MAX_LINE_BYTES]])
        );
    }

    #[test]
    fn error_objects_match_the_sdk_vocabulary() {
        assert_eq!(
            RpcError::parse_error(),
            RpcError {
                code: -32_700,
                message: "Parse error".to_owned(),
                data: None
            }
        );
        assert_eq!(
            RpcError::invalid_request("detail").message,
            "Invalid request: detail"
        );
        assert_eq!(
            RpcError::method_not_found("session/load"),
            RpcError {
                code: -32_601,
                message: "\"Method not found\": session/load".to_owned(),
                data: Some(json!({"method": "session/load"}))
            }
        );
        assert_eq!(
            RpcError::invalid_params("detail").message,
            "Invalid params: detail"
        );
        assert_eq!(
            RpcError::internal_error("detail").message,
            "Internal error: detail"
        );
        assert_eq!(RpcError::request_cancelled().code, -32_800);
    }

    #[test]
    fn frame_constructors_emit_the_exact_envelope() {
        let id = Id::String("r1".to_owned());
        assert_eq!(
            request_frame(&id, "initialize", &json!({"protocolVersion": 1})),
            json!({"jsonrpc":"2.0","id":"r1","method":"initialize","params":{"protocolVersion":1}})
        );
        assert_eq!(
            notification_frame("session/update", &json!({})),
            json!({"jsonrpc":"2.0","method":"session/update","params":{}})
        );
        assert_eq!(
            result_frame(&id, &json!({})),
            json!({"jsonrpc":"2.0","id":"r1","result":{}})
        );
        let error = RpcError::invalid_params("bad");
        assert_eq!(
            error_frame(&id, &error),
            json!({"jsonrpc":"2.0","id":"r1","error":{"code":-32602,"message":"Invalid params: bad"}})
        );
        assert!(encode_line(&result_frame(&id, &json!({}))).ends_with('\n'));
    }

    #[test]
    fn initialize_result_matches_the_dsh_capability_shape() {
        let result = InitializeResult {
            protocol_version: 1,
            agent_info: Some(super::Implementation {
                name: "fly-rafter-acp".to_owned(),
                title: None,
                version: Some("0.0.1".to_owned()),
            }),
            agent_capabilities: AgentCapabilities {
                mcp_capabilities: McpCapabilities { http: true },
                prompt_capabilities: PromptCapabilities {
                    image: false,
                    audio: false,
                    embedded_context: false,
                },
                session_capabilities: SessionCapabilities {
                    list: Some(json!({})),
                    resume: Some(json!({})),
                    close: Some(json!({})),
                },
            },
            auth_methods: Vec::new(),
        };
        let value = serde_json::to_value(&result).expect("serialize");
        assert_eq!(value["protocolVersion"], 1);
        assert_eq!(
            value["agentInfo"],
            json!({"name":"fly-rafter-acp","version":"0.0.1"})
        );
        assert_eq!(
            value["agentCapabilities"],
            json!({
                "mcpCapabilities": {"http": true},
                "promptCapabilities": {"image": false, "audio": false, "embeddedContext": false},
                "sessionCapabilities": {"list": {}, "resume": {}, "close": {}}
            })
        );
        assert_eq!(value["authMethods"], json!([]));
    }

    #[test]
    fn config_option_serializes_provider_groups_and_current_value() {
        let option = SessionConfigOption {
            id: "model".to_owned(),
            name: "Model".to_owned(),
            description: None,
            category: Some("model".to_owned()),
            option_type: "select".to_owned(),
            current_value: "[\"deepseek-official\",\"deepseek-flash\"]".to_owned(),
            options: SessionConfigSelectOptions::Grouped(vec![SessionConfigGroup {
                group: "deepseek-official".to_owned(),
                name: Some("DeepSeek".to_owned()),
                options: vec![SessionConfigChoice {
                    value: "[\"deepseek-official\",\"deepseek-flash\"]".to_owned(),
                    name: "DeepSeek Flash".to_owned(),
                    description: None,
                }],
            }]),
        };
        let value = serde_json::to_value(&option).expect("serialize");
        assert_eq!(value["type"], "select");
        assert_eq!(
            value["currentValue"],
            "[\"deepseek-official\",\"deepseek-flash\"]"
        );
        assert_eq!(value["options"][0]["group"], "deepseek-official");
        assert_eq!(value["options"][0]["options"][0]["name"], "DeepSeek Flash");
        assert!(value.get("description").is_none());

        // The reasoning option carries the flat choice list (the dsh
        // shape) and round-trips through the same untagged union.
        let flat = SessionConfigOption {
            id: "reasoning_effort".to_owned(),
            name: "Reasoning effort".to_owned(),
            description: None,
            category: Some("thought_level".to_owned()),
            option_type: "select".to_owned(),
            current_value: String::new(),
            options: SessionConfigSelectOptions::Flat(vec![SessionConfigChoice {
                value: String::new(),
                name: "Provider default".to_owned(),
                description: None,
            }]),
        };
        let value = serde_json::to_value(&flat).expect("serialize");
        assert_eq!(value["options"][0]["value"], "");
        let back: SessionConfigOption = serde_json::from_value(value).expect("deserialize flat");
        assert_eq!(back, flat);
    }

    #[test]
    fn session_updates_serialize_with_committed_wire_keys() {
        let notification = SessionNotification {
            session_id: "s1".to_owned(),
            update: SessionUpdate::AgentMessageChunk {
                message_id: Some("m1".to_owned()),
                content: AcpContentBlock::Text {
                    text: "hello".to_owned(),
                },
            },
        };
        let value = serde_json::to_value(&notification).expect("serialize");
        assert_eq!(value["sessionId"], "s1");
        assert_eq!(value["update"]["sessionUpdate"], "agent_message_chunk");
        assert_eq!(value["update"]["messageId"], "m1");
        assert_eq!(
            value["update"]["content"],
            json!({"type":"text","text":"hello"})
        );

        let tool_call = SessionUpdate::ToolCall {
            tool_call_id: "c1".to_owned(),
            title: "bash".to_owned(),
            kind: Some("other".to_owned()),
            status: Some("in_progress".to_owned()),
            raw_input: Some(json!({"command":"ls"})),
        };
        let value = serde_json::to_value(&tool_call).expect("serialize");
        assert_eq!(value["sessionUpdate"], "tool_call");
        assert_eq!(value["toolCallId"], "c1");
        assert_eq!(value["rawInput"], json!({"command":"ls"}));

        let tool_result = SessionUpdate::ToolCallUpdate {
            tool_call_id: "c1".to_owned(),
            status: Some("failed".to_owned()),
            content: Some(vec![ToolCallContent::Content {
                content: AcpContentBlock::Text {
                    text: "boom".to_owned(),
                },
            }]),
        };
        let value = serde_json::to_value(&tool_result).expect("serialize");
        assert_eq!(value["sessionUpdate"], "tool_call_update");
        assert_eq!(value["content"][0]["type"], "content");
        assert_eq!(value["content"][0]["content"]["text"], "boom");

        let usage = SessionUpdate::UsageUpdate { used: 3, size: 100 };
        assert_eq!(
            serde_json::to_value(&usage).expect("serialize"),
            json!({"sessionUpdate":"usage_update","used":3,"size":100})
        );
        let config = SessionUpdate::ConfigOptionUpdate {
            config_options: Vec::new(),
        };
        assert_eq!(
            serde_json::to_value(&config).expect("serialize"),
            json!({"sessionUpdate":"config_option_update","configOptions":[]})
        );
        let unknown: SessionUpdate =
            serde_json::from_value(json!({"sessionUpdate":"plan"})).expect("other");
        assert_eq!(unknown, SessionUpdate::Other);
    }

    #[test]
    fn prompt_params_accept_every_content_shape_and_reject_unknown_on_deserialize() {
        let params = serde_json::from_value::<super::PromptParams>(json!({
            "sessionId": "s1",
            "prompt": [
                {"type": "text", "text": "hi"},
                {"type": "resource_link", "name": "n", "uri": "file:///x"},
                {"type": "image", "data": "iVBORw0KGgo=", "mimeType": "image/png"},
                {"type": "audio", "data": "AAAA", "mimeType": "audio/wav"},
                {"type": "resource", "resource": {"uri": "file:///y", "text": "t"}}
            ]
        }))
        .expect("prompt params");
        assert_eq!(params.prompt.len(), 5);
        assert!(matches!(
            params.prompt[1],
            AcpContentBlock::ResourceLink { .. }
        ));
        assert!(matches!(params.prompt[2], AcpContentBlock::Image { .. }));
        assert!(matches!(params.prompt[3], AcpContentBlock::Audio { .. }));
        assert!(matches!(params.prompt[4], AcpContentBlock::Resource { .. }));
        serde_json::from_value::<super::PromptParams>(json!({
            "sessionId": "s1",
            "prompt": [{"type": "video", "data": "x"}]
        }))
        .expect_err("unknown content variants must fail deserialization");
    }

    #[test]
    fn mcp_declarations_parse_stdio_and_http_shapes() {
        let params = serde_json::from_value::<NewSessionParams>(json!({
            "cwd": "/work",
            "mcpServers": [
                {"name": "local", "command": "/bin/server", "args": ["--x"], "env": [{"name":"A","value":"B"}]},
                {"type": "http", "name": "remote", "url": "https://example.test/mcp", "headers": [{"name":"H","value":"V"}]}
            ]
        }))
        .expect("session params");
        let stdio = &params.mcp_servers[0];
        assert_eq!(stdio.transport, None);
        assert_eq!(stdio.command.as_deref(), Some("/bin/server"));
        let http = &params.mcp_servers[1];
        assert_eq!(http.transport.as_deref(), Some("http"));
        assert_eq!(http.url.as_deref(), Some("https://example.test/mcp"));
        assert_eq!(McpServerDeclaration::default().args, Vec::<String>::new());
    }

    #[test]
    fn permission_frames_round_trip_the_one_shot_contract() {
        let params = RequestPermissionParams {
            session_id: "s1".to_owned(),
            tool_call: super::PermissionToolCall {
                tool_call_id: "c1".to_owned(),
            },
            options: vec![
                PermissionOption {
                    option_id: "allow-once".to_owned(),
                    name: "Allow once".to_owned(),
                    kind: "allow_once".to_owned(),
                },
                PermissionOption {
                    option_id: "reject-once".to_owned(),
                    name: "Reject".to_owned(),
                    kind: "reject_once".to_owned(),
                },
            ],
        };
        let value = serde_json::to_value(&params).expect("serialize");
        assert_eq!(value["toolCall"], json!({"toolCallId":"c1"}));
        assert_eq!(value["options"][0]["kind"], "allow_once");
        let selected = RequestPermissionResult::Selected {
            option_id: "allow-once".to_owned(),
        };
        assert_eq!(
            serde_json::to_value(&selected).expect("serialize"),
            json!({"outcome":"selected","optionId":"allow-once"})
        );
        assert_eq!(
            serde_json::to_value(PermissionOutcome::Cancelled).expect("serialize"),
            json!({"outcome":"cancelled"})
        );
    }

    #[test]
    fn stop_reasons_and_cancel_params_use_the_wire_words() {
        for (reason, word) in [
            (StopReason::EndTurn, "end_turn"),
            (StopReason::MaxTokens, "max_tokens"),
            (StopReason::MaxTurnRequests, "max_turn_requests"),
            (StopReason::Refusal, "refusal"),
            (StopReason::Cancelled, "cancelled"),
        ] {
            assert_eq!(
                serde_json::to_value(reason).expect("serialize"),
                json!(word)
            );
        }
        let cancel = serde_json::from_value::<CancelRequestParams>(json!({"requestId": 3}))
            .expect("cancel request params");
        assert_eq!(cancel.request_id, Id::Number(serde_json::Number::from(3)));
    }

    #[test]
    fn session_info_and_list_result_use_camel_case_ids() {
        let result = super::ListSessionsResult {
            sessions: vec![SessionInfo {
                session_id: "s1".to_owned(),
                cwd: "/work".to_owned(),
            }],
            next_cursor: Some("abc".to_owned()),
        };
        let value = serde_json::to_value(&result).expect("serialize");
        assert_eq!(value["sessions"][0]["sessionId"], "s1");
        assert_eq!(value["nextCursor"], "abc");
    }
}
