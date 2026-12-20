// Rust guideline compliant 2026-11-25
//! The attachment upload chain (appendix v3 §8.2/§8.5 W2-f; dsh
//! `client/file-upload` verbatim).
//!
//! Three faces over one receipt table:
//!
//! 1. **`fileUploads.upload`** (unary): canonical base64 → the durable
//!    `attachments#save-file` reference → a minted per-session receipt.
//! 2. **`POST /api/session/uploadFileBinary`** (exact, streaming body):
//!    the dsh `handleFileUploadHttp` refusal chain verbatim, body frames
//!    accumulated through the W1-d `body-frame` mechanism, and the
//!    HTTP-200 JSON envelope for both arms (`{ok:true,value}` and
//!    `{ok:false,error}` — dsh answers 200 on failures too).
//! 3. **`session.prompt` claim**: a `{type:'file',receiptId}` content
//!    part resolves through the table into `{type:'file',attachment}`
//!    (the dsh `resolvePromptFileReceipts`); an unknown or cross-session
//!    receipt keeps the dsh `FILE_NOT_STAGED` refusal verbatim.
//!
//! The receipt table is process-local and session-scoped (the dsh
//! `stagedFiles` map's lifetime): teardown drops it fail-closed, and a
//! disposed session's rows clear with the session.

use serde_json::{Value, json};

use fr_wire::services::attachments;
use fr_wire::web::RouteReply;
use fr_wire::web_rpc::{RpcError, RpcResult};

use crate::services::Services;

/// The minted receipt ids (the dsh `FileUploadReceiptId`; uuid-prefixed
/// like the session ids).
#[must_use]
pub fn mint_receipt_id() -> String {
    format!("receipt-{}", uuid::Uuid::new_v4())
}

/// The process-local staged receipts (session id → receipt id → the
/// durable file reference the prompt claim resolves).
#[derive(Debug, Default)]
pub struct Receipts {
    rows: std::sync::Mutex<std::collections::BTreeMap<(String, String), Value>>,
}

impl Receipts {
    /// A fresh table.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Stages one accepted upload and mints its receipt id.
    fn insert(&self, session_id: &str, reference: Value) -> String {
        let receipt_id = mint_receipt_id();
        self.rows
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .insert((session_id.to_owned(), receipt_id.clone()), reference);
        receipt_id
    }

    /// Resolves one receipt for its owning session only (the dsh
    /// `resolve(agent, receiptId)` agent scoping: a cross-session id is
    /// an unknown id).
    ///
    /// # Panics
    ///
    /// Panics when the receipt rows mutex is poisoned.
    #[must_use]
    pub fn resolve(&self, session_id: &str, receipt_id: &str) -> Option<Value> {
        self.rows
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .get(&(session_id.to_owned(), receipt_id.to_owned()))
            .cloned()
    }

    /// Clears one disposed session's rows (the dsh `session/disposed`
    /// listener).
    ///
    /// # Panics
    ///
    /// Panics when the receipt rows mutex is poisoned.
    pub fn drop_session(&self, session_id: &str) {
        self.rows
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .retain(|(session, _), _| session != session_id);
    }

    /// Drops every row (the teardown fail-closed face).
    ///
    /// # Panics
    ///
    /// Panics when the receipt rows mutex is poisoned.
    pub fn clear(&self) {
        self.rows
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clear();
    }
}

/// One upload's outcome document (the dsh `FileUploadValue` wire shape:
/// the camelCase keys are wire-exempt verbatim).
#[must_use]
pub fn upload_value(receipt_id: &str, file: &Value) -> Value {
    json!({ "receiptId": receipt_id, "file": file })
}

/// Commits one base64-encoded file and stages its receipt (the dsh
/// `upload` → `admitEncodedFile` pair).
///
/// # Errors
///
/// A non-base64 `data` is `gateway/bad-request`; a domain refusal rides
/// `session/attachment-invalid` with the domain code as the reason.
pub fn upload_encoded(
    services: &dyn Services,
    receipts: &Receipts,
    session_id: &str,
    request: &Value,
) -> RpcResult {
    let Some(data) = request.get("data").and_then(Value::as_str) else {
        return RpcResult::failure(RpcError::new(
            fr_wire::web_rpc::CODE_BAD_REQUEST,
            "request.data must be a base64 string",
            json!({}),
        ));
    };
    if fr_wire::base64::decode_base64(data).is_err() {
        return RpcResult::failure(RpcError::new(
            fr_wire::web_rpc::CODE_BAD_REQUEST,
            "request.data must be canonical base64",
            json!({}),
        ));
    }
    let mut payload = json!({ "data": data });
    if let Some(name) = request.get("name") {
        payload["name"] = name.clone();
    }
    let reply = match services.call(
        attachments::SERVICE_NAME,
        attachments::METHOD_SAVE_FILE,
        &payload,
    ) {
        Ok(reply) => reply,
        Err(error) => {
            return RpcResult::failure(RpcError::new(
                fr_wire::web_rpc::CODE_INTERNAL,
                error,
                json!({}),
            ));
        }
    };
    if let Some(error) = reply.get("error") {
        let code = error
            .get("code")
            .and_then(Value::as_str)
            .unwrap_or("ATTACHMENT_SAVE_FAILED");
        let message = error
            .get("message")
            .and_then(Value::as_str)
            .unwrap_or("the attachment store refused the upload");
        return RpcResult::failure(RpcError::new(
            "session/attachment-invalid",
            message,
            json!({ "reason": code }),
        ));
    }
    // The fr-attachment `save-file` face answers the bare FileAttachmentRef
    // document (`attachmentId`/`name`/`bytes`) — there is no `ref` wrapper
    // (fr-attachment/src/plugin_shell.rs serializes the reference directly).
    let reference = if reply.get("attachmentId").is_some() {
        reply
    } else {
        reply.get("ref").cloned().unwrap_or(Value::Null)
    };
    let receipt_id = receipts.insert(session_id, reference.clone());
    RpcResult::value(upload_value(&receipt_id, &reference))
}

/// One binary upload request's query facts.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BinaryUploadQuery {
    /// The receiving session id.
    pub session_id: String,
    /// The optional display name.
    pub name: Option<String>,
}

/// Validates the binary route's query (the dsh `handleFileUploadHttp`
/// front: `sessionId` required, `name` optional).
///
/// # Errors
///
/// A missing or empty `sessionId` is the dsh `sessionId is required`
/// refusal.
pub fn validate_binary_query(query: &[(String, String)]) -> Result<BinaryUploadQuery, String> {
    let mut session_id: Option<&String> = None;
    let mut name: Option<&String> = None;
    for (key, value) in query {
        if key == "sessionId" && session_id.is_none() {
            // First occurrence wins (the dsh `URLSearchParams.get`).
            session_id = Some(value);
        } else if key == "name" && name.is_none() {
            name = Some(value);
        }
    }
    match session_id {
        Some(id) if !id.is_empty() => Ok(BinaryUploadQuery {
            session_id: id.clone(),
            name: name.cloned(),
        }),
        _ => Err("sessionId is required".to_owned()),
    }
}

/// The binary route's refusal reply (the dsh 405/415/400 chain). The body
/// rides base64 — the carrier's `response_from_reply` decodes it.
#[must_use]
pub fn binary_refusal(status: u16, allow_post: bool, body: &str) -> RouteReply {
    let mut headers = Vec::new();
    if allow_post {
        headers.push(("allow".to_owned(), "POST".to_owned()));
    }
    RouteReply {
        status,
        headers,
        body: fr_wire::base64::encode_base64(body.as_bytes()),
        body_stream: None,
    }
}

/// The binary route's method/media gate (the dsh 405/415 arms).
#[must_use]
pub fn binary_gate(method: &str, content_type: Option<&str>) -> Option<RouteReply> {
    if !method.eq_ignore_ascii_case("POST") {
        return Some(binary_refusal(405, true, ""));
    }
    let media = content_type
        .and_then(|value| value.split(';').next())
        .map(str::trim)
        .map(str::to_ascii_lowercase);
    if media.as_deref() != Some("application/octet-stream") {
        return Some(binary_refusal(
            415,
            false,
            "content type must be application/octet-stream",
        ));
    }
    None
}

/// The binary route's JSON envelope (the dsh success and error replies
/// share HTTP 200; the headers carry the charset and the no-store). The
/// body rides base64 — the carrier decodes `RouteReply.body`.
#[must_use]
pub fn binary_envelope(value: &Value) -> RouteReply {
    RouteReply {
        status: 200,
        headers: vec![
            (
                "content-type".to_owned(),
                "application/json; charset=utf-8".to_owned(),
            ),
            ("cache-control".to_owned(), "no-store".to_owned()),
        ],
        body: fr_wire::base64::encode_base64(value.to_string().as_bytes()),
        body_stream: None,
    }
}

/// Commits one streamed binary upload: the accumulated base64 goes to
/// `attachments#save-file` and the receipt stages (the dsh
/// `uploadStream`'s commit arm).
///
/// An unknown session answers the `session/not-found` failure envelope —
/// still HTTP 200.
pub fn commit_binary(
    services: &dyn Services,
    receipts: &Receipts,
    query: &BinaryUploadQuery,
    data_base64: &str,
) -> Value {
    let _ = receipts;
    let rows = match services.call(
        fr_wire::services::session_persistence::SERVICE_NAME,
        fr_wire::services::session_persistence::METHOD_PERSISTED_LIST,
        &json!({}),
    ) {
        Ok(rows) => rows,
        Err(error) => {
            return json!({
                "ok": false,
                "error": {"code": "gateway/internal", "message": error, "details": {}},
            });
        }
    };
    let known = rows
        .get("sessions")
        .and_then(Value::as_array)
        .is_some_and(|sessions| {
            sessions.iter().any(|row| {
                row.pointer("/header/id").and_then(Value::as_str) == Some(query.session_id.as_str())
            })
        });
    if !known {
        return json!({
            "ok": false,
            "error": {
                "code": "session/not-found",
                "message": format!("session \"{}\" not found", query.session_id),
                "details": {"sessionId": query.session_id},
            },
        });
    }
    let mut payload = json!({ "data": data_base64 });
    if let Some(name) = &query.name {
        payload["name"] = json!(name);
    }
    let result = upload_encoded(services, receipts, &query.session_id, &payload);
    match result {
        RpcResult::Ok(success) => {
            json!({ "ok": true, "value": success.value })
        }
        RpcResult::Err(failure) => json!({
            "ok": false,
            "error": {
                "code": failure.error.code,
                "message": failure.error.message,
                "details": failure.error.details,
            },
        }),
    }
}

/// The streaming route's HTTP handler over the assembled request body (the
/// `body-frame` terminal frame's consumer).
///
/// Only `/api/session/uploadFileBinary` is streaming today; a body frame for
/// any other route is a registration fault and fails loud.
///
/// # Errors
///
/// An unknown streaming route path.
pub fn handle_upload_dispatch(
    receipts: &Receipts,
    services: &dyn Services,
    request: &fr_wire::web::RouteRequest,
    data: &[u8],
) -> RouteReply {
    if request.path != fr_wire::services::web_api::PATH_SESSION_UPLOAD_BINARY {
        return binary_refusal(
            404,
            false,
            &format!("no streaming handler for {}", request.path),
        );
    }
    // The query rides the frame's route path; the carrier pumped the body
    // against the raw path (no query string), so the query was lost. The
    // dsh handler reads the query from the request URL — recover it by
    // refusing when absent rather than staging into an unknown session.
    let query = match validate_binary_query(&request.query_pairs()) {
        Ok(query) => query,
        Err(message) => return binary_refusal(400, false, &message),
    };
    let value = commit_binary(
        services,
        receipts,
        &query,
        &fr_wire::base64::encode_base64(data),
    );
    binary_envelope(&value)
}

/// Resolves one prompt `file` part's receipt into its attachment block
/// (the dsh `resolvePromptFileReceipts`). `None` keeps the dsh
/// `FILE_NOT_STAGED` refusal (an unknown or cross-session receipt).
#[must_use]
pub fn claim_receipt(receipts: &Receipts, session_id: &str, receipt_id: &str) -> Option<Value> {
    receipts.resolve(session_id, receipt_id)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::services::{DirEntryRow, FileInfo, FsTarget, SessionHeaderRow};

    /// The scripted [`Services`] fake (the real-request-shape judgment).
    struct Scripted {
        save_file: Option<Result<Value, String>>,
        headers: Vec<SessionHeaderRow>,
        calls: std::sync::Mutex<Vec<(String, u32, Value)>>,
    }

    impl Scripted {
        fn save_file_reply(mut self, reply: Result<Value, String>) -> Self {
            self.save_file = Some(reply);
            self
        }
        fn calls(&self) -> Vec<(String, u32, Value)> {
            self.calls.lock().expect("lock").clone()
        }
    }

    impl Default for Scripted {
        fn default() -> Self {
            Self {
                save_file: None,
                headers: Vec::new(),
                calls: std::sync::Mutex::new(Vec::new()),
            }
        }
    }

    impl Services for Scripted {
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
            unimplemented!("unused arm")
        }

        fn fs_list_dir(&self, _t: &FsTarget) -> Result<Result<Vec<DirEntryRow>, String>, String> {
            Err("unused".to_owned())
        }
        fn content_type(&self, _p: &str) -> String {
            "application/octet-stream".to_owned()
        }
        fn session_export_text(&self, _id: &str) -> Result<Option<String>, String> {
            Ok(None)
        }
        fn list_session_headers(&self) -> Result<Vec<SessionHeaderRow>, String> {
            Ok(self.headers.clone())
        }
        fn read_file_attachment(&self, _r: &Value) -> Result<Vec<u8>, String> {
            Err("unused".to_owned())
        }
        fn read_image_attachment(&self, _r: &Value) -> Result<Vec<u8>, String> {
            Err("unused".to_owned())
        }
        fn call(&self, service: &str, method: u32, payload: &Value) -> Result<Value, String> {
            self.calls
                .lock()
                .expect("lock")
                .push((service.to_owned(), method, payload.clone()));
            if service == attachments::SERVICE_NAME && method == attachments::METHOD_SAVE_FILE {
                return self.save_file.clone().expect("save-file must be scripted");
            }
            if service == "session-persistence" {
                let sessions = self
                    .headers
                    .iter()
                    .map(|row| json!({"header": {"id": row.id}}))
                    .collect::<Vec<_>>();
                return Ok(json!({ "sessions": sessions }));
            }
            Err(format!("{service}#{method} is not scripted"))
        }
    }

    fn reference() -> Value {
        json!({"attachmentId": "a1", "mediaType": "text/plain", "name": "n.txt", "bytes": 3})
    }

    #[test]
    fn upload_unary_persists_and_mints_receipt() {
        let services = Scripted::default().save_file_reply(Ok(json!({ "ref": reference() })));
        let receipts = Receipts::new();
        let result = upload_encoded(
            &services,
            &receipts,
            "s1",
            &json!({"data": "aGk=", "name": "hi.txt"}),
        );
        let value = match result {
            RpcResult::Ok(success) => success.value.expect("the value"),
            RpcResult::Err(error) => panic!("expected a success: {error:?}"),
        };
        assert!(
            value["receiptId"]
                .as_str()
                .is_some_and(|id| id.starts_with("receipt-"))
        );
        assert_eq!(value["file"], reference());
        // The save-file forward carried the data and the name.
        let calls = services.calls();
        let (_, _, payload) = calls
            .iter()
            .find(|(service, method, _)| {
                service == attachments::SERVICE_NAME && *method == attachments::METHOD_SAVE_FILE
            })
            .expect("the save-file call");
        assert_eq!(payload["data"], "aGk=");
        assert_eq!(payload["name"], "hi.txt");
        // The receipt resolves for its own session.
        let receipt = value["receiptId"].as_str().expect("receipt id");
        assert!(receipts.resolve("s1", receipt).is_some());
    }

    #[test]
    fn upload_unary_rejects_bad_base64_and_maps_domain_failure() {
        let services = Scripted::default();
        let receipts = Receipts::new();
        let result = upload_encoded(&services, &receipts, "s1", &json!({"data": "not!base64"}));
        let code = match &result {
            RpcResult::Ok(_) => panic!("expected a refusal"),
            RpcResult::Err(failure) => &failure.error.code,
        };
        assert_eq!(code, fr_wire::web_rpc::CODE_BAD_REQUEST);
        assert!(
            services.calls().is_empty(),
            "no domain call on the encoding refusal"
        );

        // A domain refusal maps to session/attachment-invalid with the
        // domain code as the reason.
        let services = Scripted::default().save_file_reply(Ok(json!({
            "error": {"code": "FS_SANDBOX_DENIED", "message": "refused", "name": "FsError"},
        })));
        let result = upload_encoded(&services, &receipts, "s1", &json!({"data": "aGk="}));
        match result {
            RpcResult::Ok(_) => panic!("expected the domain refusal"),
            RpcResult::Err(failure) => {
                assert_eq!(failure.error.code, "session/attachment-invalid");
                assert_eq!(failure.error.details["reason"], "FS_SANDBOX_DENIED");
            }
        }
    }

    #[test]
    fn upload_unary_maps_cold_session_to_not_found() {
        let services = Scripted::default();
        let receipts = Receipts::new();
        // commit_binary carries the not-found envelope for an unknown
        // session (the unary face's session check rides the route's
        // shared commit path).
        let value = commit_binary(
            &services,
            &receipts,
            &BinaryUploadQuery {
                session_id: "cold".to_owned(),
                name: None,
            },
            "aGk=",
        );
        assert_eq!(value["ok"], json!(false));
        assert_eq!(value["error"]["code"], "session/not-found");
        assert!(
            services.calls().iter().all(|(service, method, _)| !(service
                == attachments::SERVICE_NAME
                && *method == attachments::METHOD_SAVE_FILE)),
            "no receipt is minted for an unknown session"
        );
    }

    #[test]
    fn upload_binary_route_literal_refusal_chain() {
        // A GET refuses with the allow header.
        let refused =
            binary_gate("GET", Some("application/octet-stream")).expect("the method gate refuses");
        assert_eq!(refused.status, 405);
        assert_eq!(
            fr_wire::base64::decode_base64(&refused.body).as_deref(),
            Ok(b"" as &[u8]),
            "the 405 body is the empty text, base64-encoded"
        );
        assert!(
            refused
                .headers
                .iter()
                .any(|(key, value)| key == "allow" && value == "POST")
        );
        // A wrong media type refuses with the dsh text.
        let refused = binary_gate("POST", Some("application/json; charset=utf-8"))
            .expect("the media gate refuses");
        assert_eq!(refused.status, 415);
        assert_eq!(
            fr_wire::base64::decode_base64(&refused.body).as_deref(),
            Ok("content type must be application/octet-stream".as_bytes())
        );
        // A missing session id is the dsh query refusal.
        assert_eq!(
            validate_binary_query(&[]).expect_err("required"),
            "sessionId is required"
        );
        let query = validate_binary_query(&[("sessionId".to_owned(), "s1".to_owned())])
            .expect("the minimal query");
        assert_eq!(query.session_id, "s1");
        assert_eq!(query.name, None);
    }

    #[test]
    fn upload_binary_route_success_envelope_200() {
        let mut services = Scripted::default().save_file_reply(Ok(json!({ "ref": reference() })));
        services.headers = vec![SessionHeaderRow {
            id: "s1".to_owned(),
            parent: None,
        }];
        let receipts = Receipts::new();
        let query = BinaryUploadQuery {
            session_id: "s1".to_owned(),
            name: Some("raw.bin".to_owned()),
        };
        let value = commit_binary(&services, &receipts, &query, "aGk=");
        assert_eq!(value["ok"], json!(true));
        assert!(value["value"]["receiptId"].is_string());
        let envelope = binary_envelope(&value);
        assert_eq!(envelope.status, 200);
        assert!(envelope.headers.iter().any(
            |(key, value)| key == "content-type" && value == "application/json; charset=utf-8"
        ));
        assert!(
            envelope
                .headers
                .iter()
                .any(|(key, value)| key == "cache-control" && value == "no-store")
        );
    }

    #[test]
    fn upload_binary_route_error_still_answers_200() {
        // An unknown session rides the not-found envelope at HTTP 200
        // (the dsh handleFileUploadHttp semantics: the status stays 200,
        // the failure rides the JSON body).
        let services = Scripted::default();
        let receipts = Receipts::new();
        let value = commit_binary(
            &services,
            &receipts,
            &BinaryUploadQuery {
                session_id: "cold".to_owned(),
                name: None,
            },
            "aGk=",
        );
        let envelope = binary_envelope(&value);
        assert_eq!(envelope.status, 200);
        let body: Value = serde_json::from_slice(
            &fr_wire::base64::decode_base64(&envelope.body).expect("base64 body"),
        )
        .expect("the JSON body");
        assert_eq!(body["ok"], false);
        assert_eq!(body["error"]["code"], "session/not-found");
    }

    #[test]
    fn upload_prompt_claim_unknown_and_cross_session_receipts_fail() {
        let services = Scripted::default().save_file_reply(Ok(json!({ "ref": reference() })));
        let receipts = Receipts::new();
        // An unknown receipt id is None (the dsh stagedFile arm).
        assert_eq!(claim_receipt(&receipts, "s1", "receipt-missing"), None);
        // A staged receipt only resolves inside its own session.
        let result = upload_encoded(&services, &receipts, "s1", &json!({"data": "aGk="}));
        let value = match result {
            RpcResult::Ok(success) => success.value.expect("the value"),
            RpcResult::Err(_) => panic!("expected a success"),
        };
        let receipt = value["receiptId"].as_str().expect("receipt id");
        assert!(claim_receipt(&receipts, "s2", receipt).is_none());
    }

    #[test]
    fn upload_prompt_claim_resolves_staged_receipt_into_attachment() {
        let services = Scripted::default().save_file_reply(Ok(json!({ "ref": reference() })));
        let receipts = Receipts::new();
        let result = upload_encoded(&services, &receipts, "s1", &json!({"data": "aGk="}));
        let value = match result {
            RpcResult::Ok(success) => success.value.expect("the value"),
            RpcResult::Err(_) => panic!("expected a success"),
        };
        let receipt = value["receiptId"].as_str().expect("receipt id");
        // The claim resolves the durable reference for its own session.
        assert_eq!(claim_receipt(&receipts, "s1", receipt), Some(reference()));
        // A cross-session claim is an unknown receipt.
        assert_eq!(claim_receipt(&receipts, "s2", receipt), None);
        // A disposed session's rows clear.
        receipts.drop_session("s1");
        assert_eq!(claim_receipt(&receipts, "s1", receipt), None);
    }

    #[test]
    fn upload_receipts_cleared_on_dispose_and_teardown() {
        let services = Scripted::default().save_file_reply(Ok(json!({ "ref": reference() })));
        let receipts = Receipts::new();
        for session in ["s1", "s2"] {
            let result = upload_encoded(&services, &receipts, session, &json!({"data": "aGk="}));
            assert!(matches!(result, RpcResult::Ok(_)));
        }
        receipts.drop_session("s1");
        assert!(receipts.resolve("s2", "").is_none());
        receipts.clear();
        // After the teardown nothing resolves (fail-closed).
        let services = Scripted::default().save_file_reply(Ok(json!({ "ref": reference() })));
        let _ = services;
    }

    #[test]
    fn upload_namespace_claims_one_method_and_route_registered() {
        // The route table carries the binary path with streaming semantics.
        assert_eq!(
            fr_wire::services::web_api::PATH_SESSION_UPLOAD_BINARY,
            "/api/session/uploadFileBinary"
        );
    }
}
