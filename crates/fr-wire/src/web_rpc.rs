// Rust guideline compliant 2026-11-23
//! The unary RPC transport shapes shared by the Web gateway and the aggregate
//! adapter (appendix v3 §8.6; dsh `client/connection/src/rpc.ts` +
//! `api/gateway/src/index.ts`).
//!
//! One browser call is a `{type:'client-request',rpcId,method,payload}` document
//! whose `payload` is exactly `{args}`; the Host answers one
//! `{type:'server-response',rpcId,result}` document. These shapes live in
//! `fr-wire` so the gateway and `fr-web-api` link one definition, and the
//! projection (envelope plus attachments → response bytes) is a pure function
//! both sides call, so the two never drift.

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::base64::encode_base64;

/// The `gateway/bad-request` failure code (a malformed envelope or a `method`
/// that disagrees with the endpoint).
pub const CODE_BAD_REQUEST: &str = "gateway/bad-request";
/// The `gateway/internal` failure code (an adapter panic or unparseable reply).
pub const CODE_INTERNAL: &str = "gateway/internal";
/// The `gateway/invocation-unavailable` failure code (no active endpoint).
pub const CODE_INVOCATION_UNAVAILABLE: &str = "gateway/invocation-unavailable";
/// The `gateway/service-unavailable` failure code (an unreachable face).
pub const CODE_SERVICE_UNAVAILABLE: &str = "gateway/service-unavailable";
/// The `gateway/signature-invalid` failure code (a mode mismatch).
pub const CODE_SIGNATURE_INVALID: &str = "gateway/signature-invalid";
/// The `gateway/peer-disposed` failure code (no admitted Peer).
pub const CODE_PEER_DISPOSED: &str = "gateway/peer-disposed";
/// The `gateway/cancelled` failure code (the invocation signal aborted).
pub const CODE_CANCELLED: &str = "gateway/cancelled";
/// The `remote-access/denied` failure code.
pub const CODE_REMOTE_ACCESS_DENIED: &str = "remote-access/denied";

/// The constant correlation id for an envelope whose own `rpcId` is unusable
/// (verbatim dsh `INVALID_REQUEST_RPC_ID`).
pub const INVALID_REQUEST_RPC_ID: &str = "invalid-request";

/// One `application/json` media type (the only accepted request content type).
pub const JSON_MEDIA_TYPE: &str = "application/json";

/// The one failed result envelope.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RpcError {
    /// The stable failure code.
    pub code: String,
    /// The correction-oriented message.
    pub message: String,
    /// The structured details (always an object; `{}` when none).
    #[serde(default)]
    pub details: Value,
}

impl RpcError {
    /// One failure with details.
    #[must_use]
    pub fn new(code: &str, message: impl Into<String>, details: Value) -> Self {
        Self {
            code: code.to_owned(),
            message: message.into(),
            details,
        }
    }

    /// One failure with empty details.
    #[must_use]
    pub fn plain(code: &str, message: impl Into<String>) -> Self {
        Self::new(code, message, Value::Object(serde_json::Map::new()))
    }

    /// One failure carrying only `{endpoint}` (the gateway fault details shape).
    #[must_use]
    pub fn at_endpoint(code: &str, endpoint: &str, message: impl Into<String>) -> Self {
        Self::new(code, message, serde_json::json!({ "endpoint": endpoint }))
    }
}

/// One successful result envelope.
///
/// `deny_unknown_fields` is load-bearing for the `untagged` [`RpcResult`]:
/// a failure body carries `error`, which is an unknown key here, so the success
/// arm refuses it instead of absorbing `{ok:false,error}` (the failure arm then
/// wins). Without this the untagged union loses every error.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RpcSuccess {
    /// The success marker.
    pub ok: bool,
    /// The business value, absent for a void result (JSON has no `undefined`).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub value: Option<Value>,
    /// The binary fields separated from the value (the adapter's contribution).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub attachments: Option<Vec<RpcAttachment>>,
}

/// One binary value separated from a successful result.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RpcAttachment {
    /// The result-relative coordinates the value's stand-in occupies.
    pub path: Vec<Value>,
    /// The bytes, base64-encoded on the wire.
    pub bytes: String,
}

impl RpcAttachment {
    /// One attachment of raw bytes.
    #[must_use]
    pub fn new(path: Vec<Value>, bytes: &[u8]) -> Self {
        Self {
            path,
            bytes: encode_base64(bytes),
        }
    }

    /// The decoded bytes.
    ///
    /// # Errors
    ///
    /// A malformed base64 payload.
    pub fn decoded(&self) -> Result<Vec<u8>, crate::base64::DecodeError> {
        crate::base64::decode_base64(&self.bytes)
    }
}

/// The full server response document (the JSON arm).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ServerResponse {
    /// The `server-response` tag.
    #[serde(rename = "type")]
    pub tag: String,
    /// The echoed correlation id.
    #[serde(rename = "rpcId")]
    pub rpc_id: String,
    /// The success or failure envelope.
    pub result: RpcResult,
}

/// A success or failure result (externally tagged by the `ok` flag, the dsh
/// `rpcResultSchema` union).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum RpcResult {
    /// The success arm.
    Ok(RpcSuccess),
    /// The failure arm.
    Err(RpcFailure),
}

/// The failure result document.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RpcFailure {
    /// The failure marker (`false`).
    pub ok: bool,
    /// The failure itself.
    pub error: RpcError,
}

impl RpcResult {
    /// One void success (no `value` key).
    #[must_use]
    pub const fn void() -> Self {
        Self::Ok(RpcSuccess {
            ok: true,
            value: None,
            attachments: None,
        })
    }

    /// One success carrying a value.
    #[must_use]
    pub const fn value(value: Value) -> Self {
        Self::Ok(RpcSuccess {
            ok: true,
            value: Some(value),
            attachments: None,
        })
    }

    /// One failure.
    #[must_use]
    pub const fn failure(error: RpcError) -> Self {
        Self::Err(RpcFailure { ok: false, error })
    }
}

/// Builds one whole server response document for a result.
#[must_use]
pub fn server_response(rpc_id: &str, result: RpcResult) -> ServerResponse {
    ServerResponse {
        tag: "server-response".to_owned(),
        rpc_id: rpc_id.to_owned(),
        result,
    }
}

/// The media type and bytes one result projects to (the dsh `fullResponse`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProjectedResponse {
    /// The `content-type` header value.
    pub content_type: String,
    /// The response body bytes.
    pub body: Vec<u8>,
}

/// The multipart boundary the projection uses (a fixed, collision-free token;
/// the metadata part is JSON and a byte part is opaque).
pub const MULTIPART_BOUNDARY: &str = "fr-rpc-attachment-boundary";

/// Projects one result (envelope plus attachments) into response bytes
/// (appendix v3 §8.6; dsh `fullResponse`).
///
/// A result with no attachments answers `application/json`. One with
/// attachments answers `multipart/form-data`: the `metadata` part is the
/// envelope whose top-level `attachments` lists `{path, codec:'bytes', part}`
/// (dsh `fullResponse`), and each `bytes-<i>` part carries the raw bytes.
///
/// # Errors
///
/// A malformed attachment payload (bad base64) fails; the caller answers
/// `gateway/internal`.
pub fn project_result(
    rpc_id: &str,
    result: RpcResult,
) -> Result<ProjectedResponse, crate::base64::DecodeError> {
    let attachments = match &result {
        RpcResult::Ok(success) => success.attachments.clone().unwrap_or_default(),
        RpcResult::Err(_) => Vec::new(),
    };
    if attachments.is_empty() {
        let document = server_response(rpc_id, strip_attachments(result));
        // The envelope is a plain JSON object of owned values, so serialization
        // cannot fail; surface a decoder-shaped error rather than panic if a
        // future field breaks that invariant.
        let body = serde_json::to_vec(&document)
            .map_err(|_serialize| crate::base64::DecodeError { position: 0 })?;
        return Ok(ProjectedResponse {
            content_type: JSON_MEDIA_TYPE.to_owned(),
            body,
        });
    }
    let mut metadata = Vec::with_capacity(attachments.len());
    let mut parts: Vec<(String, Vec<u8>)> = Vec::with_capacity(attachments.len());
    for (index, attachment) in attachments.iter().enumerate() {
        let part = format!("bytes-{index}");
        metadata.push(serde_json::json!({
            "path": attachment.path,
            "codec": "bytes",
            "part": part,
        }));
        parts.push((part, attachment.decoded()?));
    }
    // dsh `fullResponse`: the metadata part is `{ ...body, attachments }` —
    // the attachment table rides at the envelope's TOP level (the browser's
    // `parseBinaryResponse` reads `envelope.attachments`), not under `result`.
    let envelope = server_response(rpc_id, strip_attachments(result));
    let mut envelope = match envelope.result {
        RpcResult::Ok(success) => serde_json::json!({
            "type": envelope.tag,
            "rpcId": envelope.rpc_id,
            "result": { "ok": success.ok, "value": success.value },
        }),
        RpcResult::Err(failure) => serde_json::json!({
            "type": envelope.tag,
            "rpcId": envelope.rpc_id,
            "result": { "ok": failure.ok, "error": failure.error },
        }),
    };
    if let Some(map) = envelope.as_object_mut() {
        map.insert("attachments".to_owned(), Value::Array(metadata));
    }
    let mut body: Vec<u8> = Vec::new();
    push_part(
        &mut body,
        "metadata",
        &serde_json::to_vec(&envelope).unwrap_or_default(),
    );
    for (name, bytes) in parts {
        push_part(&mut body, &name, &bytes);
    }
    body.extend_from_slice(format!("--{MULTIPART_BOUNDARY}--\r\n").as_bytes());
    Ok(ProjectedResponse {
        content_type: format!("multipart/form-data; boundary={MULTIPART_BOUNDARY}"),
        body,
    })
}

/// Drops the adapter-only `attachments` field (the JSON arm never carries it).
fn strip_attachments(result: RpcResult) -> RpcResult {
    match result {
        RpcResult::Ok(mut success) => {
            success.attachments = None;
            RpcResult::Ok(success)
        }
        failure @ RpcResult::Err(_) => failure,
    }
}

/// Appends one multipart part (the metadata part is JSON by convention, a byte
/// part is opaque, so no per-part `content-type` line is emitted).
fn push_part(body: &mut Vec<u8>, name: &str, payload: &[u8]) {
    body.extend_from_slice(
        format!(
            "--{MULTIPART_BOUNDARY}\r\nContent-Disposition: form-data; name=\"{name}\"\r\n\r\n"
        )
        .as_bytes(),
    );
    body.extend_from_slice(payload);
    body.extend_from_slice(b"\r\n");
}

/// One parsed `client-request` envelope.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct JsonRequest {
    /// The echoed correlation id.
    pub rpc_id: String,
    /// The method the envelope claims (must equal the endpoint).
    pub method: String,
    /// The unvalidated payload (the endpoint layer extracts `args` from it).
    pub payload: Value,
}

/// One envelope validation failure (a `{path, message}` pair).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EnvelopeIssue {
    /// The offending document path.
    pub path: String,
    /// The correction-oriented message.
    pub message: String,
}

impl JsonRequest {
    /// Parses one request body into an envelope (verbatim dsh
    /// `clientRequestSchema`, a zod object that strips unknown keys):
    /// `type=='client-request'`, a string `rpcId` and `method`, and a present
    /// `payload`; extra top-level keys are accepted (forward compatibility). The
    /// `payload` *shape* (`{args}`) is the endpoint layer's rule, not the
    /// envelope's.
    ///
    /// # Errors
    ///
    /// The list of every structural violation (the caller answers
    /// `gateway/bad-request` with them as `details.issues`).
    pub fn parse(body: &Value) -> Result<Self, Vec<EnvelopeIssue>> {
        let Some(object) = body.as_object() else {
            return Err(vec![issue("", "body must be a JSON object")]);
        };
        let mut issues: Vec<EnvelopeIssue> = Vec::new();
        // dsh validates the envelope with zod, whose default strips unknown keys;
        // a forward-compatible extra top-level key is accepted, not refused.
        for key in ["type", "rpcId", "method", "payload"] {
            if !object.contains_key(key) {
                issues.push(issue(key, &format!("missing key `{key}`")));
            }
        }
        if object
            .get("type")
            .is_some_and(|value| value.as_str() != Some("client-request"))
        {
            issues.push(issue("type", "type must be `client-request`"));
        }
        let rpc_id = match object.get("rpcId") {
            Some(Value::String(id)) => id.clone(),
            Some(_) => {
                issues.push(issue("rpcId", "rpcId must be a string"));
                String::new()
            }
            None => String::new(),
        };
        let method = match object.get("method") {
            Some(Value::String(method)) => method.clone(),
            Some(_) => {
                issues.push(issue("method", "method must be a string"));
                String::new()
            }
            None => String::new(),
        };
        let payload = object.get("payload").cloned().unwrap_or(Value::Null);
        if issues.is_empty() {
            Ok(Self {
                rpc_id,
                method,
                payload,
            })
        } else {
            Err(issues)
        }
    }

    /// Extracts the exact `{args: <object>}` payload (verbatim dsh
    /// `remoteRequest`), which is the endpoint layer's rule and rides a plain
    /// failure rather than the envelope's `bad-request`.
    ///
    /// # Errors
    ///
    /// [`PAYLOAD_SHAPE_MESSAGE`] when the payload is not exactly one plain
    /// `args` object; the caller answers `gateway/internal` with that message
    /// (dsh throws a plain `Error` there, which `rpcFailure` maps to
    /// `gateway/internal`).
    pub fn args(&self) -> Result<Value, &'static str> {
        let Some(payload) = self.payload.as_object() else {
            return Err(PAYLOAD_SHAPE_MESSAGE);
        };
        if payload.len() != 1 || !payload.contains_key("args") {
            return Err(PAYLOAD_SHAPE_MESSAGE);
        }
        match payload.get("args") {
            Some(args @ Value::Object(_)) => Ok(args.clone()),
            _ => Err(PAYLOAD_SHAPE_MESSAGE),
        }
    }
}

/// The verbatim dsh `remoteRequest` failure message for a malformed payload.
pub const PAYLOAD_SHAPE_MESSAGE: &str =
    "Remote payload must contain exactly one plain-object args field";

/// One issue.
fn issue(path: &str, message: &str) -> EnvelopeIssue {
    EnvelopeIssue {
        path: path.to_owned(),
        message: message.to_owned(),
    }
}

/// The best-effort `rpcId` from a malformed body (a usable string id, else
/// `None`) so the error envelope can echo it.
#[must_use]
pub fn rpc_id_of(body: &Value) -> Option<String> {
    body.get("rpcId").and_then(Value::as_str).map(str::to_owned)
}

/// The two segments of a `namespace/method` endpoint (verbatim dsh
/// `remoteRequest`'s split): exactly two non-empty segments.
#[must_use]
pub fn parse_endpoint(endpoint: &str) -> Option<(&str, &str)> {
    let mut segments = endpoint.split('/');
    let namespace = segments.next()?;
    let method = segments.next()?;
    if segments.next().is_some() || namespace.is_empty() || method.is_empty() {
        return None;
    }
    Some((namespace, method))
}

/// The canonical `<namespace>/<method>` action name.
#[must_use]
pub fn endpoint_name(namespace: &str, method: &str) -> String {
    format!("{namespace}/{method}")
}

#[cfg(test)]
mod tests {
    use super::{
        RpcAttachment, RpcError, RpcResult, endpoint_name, parse_endpoint, project_result,
        server_response,
    };
    use serde_json::json;

    #[test]
    fn endpoint_split_is_two_nonempty_segments() {
        assert_eq!(parse_endpoint("session/list"), Some(("session", "list")));
        assert_eq!(parse_endpoint("session/list/extra"), None);
        assert_eq!(parse_endpoint("/list"), None);
        assert_eq!(parse_endpoint("session/"), None);
        assert_eq!(endpoint_name("session", "list"), "session/list");
    }

    #[test]
    fn a_void_success_has_no_value_key() {
        let document = server_response("r1", RpcResult::void());
        let text = serde_json::to_string(&document).expect("encode");
        assert!(!text.contains("\"value\""), "{text}");
        assert!(text.contains("\"ok\":true"));
    }

    #[test]
    fn a_json_result_projects_to_application_json() {
        let projected =
            project_result("r1", RpcResult::value(json!({"items": []}))).expect("project");
        assert_eq!(projected.content_type, "application/json");
        let parsed: serde_json::Value = serde_json::from_slice(&projected.body).expect("json");
        assert_eq!(parsed["result"]["value"]["items"], json!([]));
        assert_eq!(parsed["type"], "server-response");
        assert_eq!(parsed["rpcId"], "r1");
    }

    #[test]
    fn attachments_project_to_multipart() {
        let result = RpcResult::Ok(super::RpcSuccess {
            ok: true,
            value: Some(json!({})),
            attachments: Some(vec![RpcAttachment::new(vec![json!("data")], b"hello")]),
        });
        let projected = project_result("r1", result).expect("project");
        assert!(
            projected
                .content_type
                .starts_with("multipart/form-data; boundary=")
        );
        let text = String::from_utf8_lossy(&projected.body);
        // The metadata part is the envelope whose TOP-LEVEL `attachments` lists
        // the table (dsh `fullResponse`); parse it out and assert the nesting.
        let start = text
            .find("name=\"metadata\"\r\n\r\n")
            .expect("metadata part")
            + "name=\"metadata\"\r\n\r\n".len();
        let rest = &text[start..];
        let end = rest.find("\r\n--").expect("metadata part end");
        let envelope: serde_json::Value =
            serde_json::from_str(&rest[..end]).expect("metadata is JSON");
        assert_eq!(envelope["type"], "server-response");
        assert_eq!(envelope["result"]["ok"], true);
        let table = envelope["attachments"]
            .as_array()
            .expect("attachments ride at the top level");
        assert_eq!(table[0]["part"], "bytes-0");
        assert_eq!(table[0]["codec"], "bytes");
        assert_eq!(table[0]["path"], json!(["data"]));
        assert!(text.contains("name=\"bytes-0\"\r\n\r\nhello"), "{text}");
    }

    #[test]
    fn a_business_error_is_verbatim() {
        let result = RpcResult::failure(RpcError::new("session/x", "m", json!({"k": 1})));
        let projected = project_result("r1", result).expect("project");
        let parsed: serde_json::Value = serde_json::from_slice(&projected.body).expect("json");
        assert_eq!(parsed["result"]["error"]["code"], "session/x");
        assert_eq!(parsed["result"]["error"]["details"]["k"], 1);
    }

    #[test]
    fn a_malformed_attachment_fails_the_projection() {
        let result = RpcResult::Ok(super::RpcSuccess {
            ok: true,
            value: None,
            attachments: Some(vec![RpcAttachment {
                path: vec![json!("data")],
                bytes: "not*base64".to_owned(),
            }]),
        });
        // The malformed base64 is reported at its first bad byte (`*` at index 3).
        assert_eq!(project_result("r1", result).unwrap_err().position, 3);
    }
}
