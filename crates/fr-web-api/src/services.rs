// Rust guideline compliant 2026-11-23
//! The domain-service seam the exact-route handlers read through (appendix v3
//! §8.2/§8.3; the real-setup + fake-vtable precedent, the vtable replaced by a
//! value-level [`Services`] trait for testability).
//!
//! Every method answers a two-level `Result`: an outer `Err` is a transport
//! failure (the dylib `require` refused — the carrier answers `400`), an inner
//! `Err` is a typed domain failure (an `FsError` code such as `FS_NOT_FOUND`
//! the handler maps to an HTTP status). The split is the dsh `FsError` versus
//! transport distinction.

use fr_wire::services::attachments;
use fr_wire::services::fs;
use fr_wire::services::session_persistence;
use serde_json::{Value, json};

use crate::wire_link::WireLink;

/// One `fs` target (the opaque key plus the display path).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FsTarget {
    /// The opaque target key (`fs` `resolve`/`stat`/`read` round-trip it).
    pub target_key: String,
    /// The display path (`Content-Type` is chosen from its extension).
    pub display_path: String,
}

/// One `fs` stat result (the kind, the byte size, and the freshness
/// token).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FileInfo {
    /// The kind word (`file` / `directory` / `other`).
    pub kind: String,
    /// The byte size (0 when the backend cannot report it on a non-file).
    pub size: u64,
    /// The display path.
    pub display_path: String,
    /// The opaque freshness token (`fs` `version`); empty when the
    /// caller's projection path never carries it (the /api/file family).
    pub version: String,
}

/// One stored session's header projection (the descendant walk input).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SessionHeaderRow {
    /// The session id.
    pub id: String,
    /// The `parentSession` id, when this session is a child.
    pub parent: Option<String>,
}

/// One `fs` directory child projected for the candidate routes (the
/// display path plus the lowercase kind word).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DirEntryRow {
    /// The display path (the user-facing path).
    pub display_path: String,
    /// The lowercase kind word (`file` / `directory` / `other`).
    pub kind: String,
}

/// The cross-plugin reads the exact-route handlers consume.
pub trait Services: Send + Sync {
    /// Resolves one absolute path to an `fs` target.
    ///
    /// # Errors
    ///
    /// The outer error is a transport failure; the inner one is an `FsError`
    /// code.
    fn fs_resolve(&self, path: &str) -> Result<Result<FsTarget, String>, String>;

    /// Stats one `fs` target.
    ///
    /// # Errors
    ///
    /// Same two-level shape as [`Services::fs_resolve`].
    fn fs_stat(&self, target: &FsTarget) -> Result<Result<FileInfo, String>, String>;

    /// Reads one `fs` target's bytes under a cap.
    ///
    /// # Errors
    ///
    /// Same two-level shape as [`Services::fs_resolve`].
    fn fs_read_bytes(
        &self,
        target: &FsTarget,
        max_bytes: u64,
    ) -> Result<Result<Vec<u8>, String>, String>;

    /// Creates one directory over the `fs` face (the dsh browse
    /// backend's `mkdir` primitive).
    ///
    /// # Errors
    ///
    /// The transport or typed failure text (the caller classifies the
    /// `already exists` wording onto the dsh `directory-exists` code).
    fn fs_mkdir(&self, path: &str) -> Result<(), String>;

    /// The `/api/file` single-file cap (the image limit's max image bytes).
    fn max_file_bytes(&self) -> u64;

    /// The `Content-Type` for one display path (the extension whitelist).
    fn content_type(&self, display_path: &str) -> String;

    /// Reads one session's canonical JSONL log (`{}` when absent).
    ///
    /// # Errors
    ///
    /// The transport failure.
    fn session_export_text(&self, session_id: &str) -> Result<Option<String>, String>;

    /// Lists every stored session's header (the descendant walk reads
    /// `parentSession`). Each entry is `{id, parentSession?}`.
    ///
    /// # Errors
    ///
    /// The transport failure.
    fn list_session_headers(&self) -> Result<Vec<SessionHeaderRow>, String>;

    /// Reads one stored file attachment's bytes (the export `files/` entries).
    ///
    /// # Errors
    ///
    /// The transport failure or a missing object.
    fn read_file_attachment(&self, reference: &Value) -> Result<Vec<u8>, String>;

    /// Reads one stored image attachment's bytes (the export `media/` entries).
    ///
    /// # Errors
    ///
    /// The transport failure or a missing object.
    fn read_image_attachment(&self, reference: &Value) -> Result<Vec<u8>, String>;

    /// Lists one `fs` target's direct children.
    ///
    /// # Errors
    ///
    /// The outer error is a transport failure; the inner one is an `FsError`
    /// code.
    fn fs_list_dir(&self, target: &FsTarget) -> Result<Result<Vec<DirEntryRow>, String>, String>;

    /// Calls one arbitrary domain face (`{service, method, payload}` → reply).
    ///
    /// The session namespace composes the existing domain services
    /// (`agent`, `session-persistence`, `session-query`,
    /// `session-projections`, `session-projection-cache`, `llm`,
    /// `session-title`, `attachments`, `skills`) through this one accessor,
    /// so a new composed namespace needs no new trait method per domain
    /// selector. An outer `Err` is a transport failure.
    ///
    /// # Errors
    ///
    /// The transport failure text.
    fn call(&self, service: &str, method: u32, payload: &Value) -> Result<Value, String>;
    /// Starts one background activation of a cold session (dsh
    /// `WebController.promote`): the caller returns immediately; the
    /// implementation runs the activation on its own thread and contains
    /// failures.
    fn promote(&self, _session_id: &str) {}

    /// Whether the Web client aborted the RPC call this services view
    /// belongs to (the carrier's `/api/rpc-cancel` registry read through
    /// `webServer#call-cancelled`).
    ///
    /// The default answers `false`: only the aggregate `rpc-call` path binds
    /// an `rpcId`, and fakes/route handlers have no cancellation to observe.
    fn call_cancelled(&self) -> bool {
        false
    }
}

/// The wire-backed [`Services`] implementation (the copied vtable).
#[derive(Debug)]
pub struct WireServices<'a> {
    /// The host link.
    pub link: &'a WireLink,
    /// The `/api/file` single-file cap (read once from the attachment limits).
    pub max_file_bytes: u64,
    /// The RPC correlation id of the aggregate call being served, when this
    /// view belongs to one (`rpc-call`), for the cancellation probe.
    pub rpc_id: Option<&'a str>,
}

impl WireServices<'_> {
    /// Calls one `fs` method with a request document and decodes the reply.
    fn fs_call(&self, method: u32, request: &Value) -> Result<Value, String> {
        let bytes =
            serde_json::to_vec(request).map_err(|error| format!("fs request encode: {error}"))?;
        let reply = self.link.require(fs::SERVICE_NAME, method, &bytes)?;
        serde_json::from_slice(&reply).map_err(|error| format!("fs reply is not JSON: {error}"))
    }

    /// Extracts an `FsError` code from one `fs` reply document (the
    /// `{error: {code, message, name}}` body), if present.
    fn fs_error(reply: &Value) -> Option<String> {
        reply
            .get("error")
            .and_then(|error| error.get("code"))
            .and_then(Value::as_str)
            .map(str::to_owned)
    }
}

/// Parses one `{target: {target_key, display_path}}` reply.
fn parse_target(value: &Value) -> Result<FsTarget, String> {
    let target = value
        .get("target")
        .ok_or_else(|| "fs resolve reply carries no target".to_owned())?;
    Ok(FsTarget {
        target_key: target
            .get("target_key")
            .and_then(Value::as_str)
            .ok_or_else(|| "fs target carries no target_key".to_owned())?
            .to_owned(),
        display_path: target
            .get("display_path")
            .and_then(Value::as_str)
            .ok_or_else(|| "fs target carries no display_path".to_owned())?
            .to_owned(),
    })
}

/// Serializes one `fs` target into the request key.
fn target_doc(target: &FsTarget) -> Value {
    json!({
        "target": {
            "target_key": target.target_key,
            "display_path": target.display_path,
        },
    })
}

/// The MIME whitelist by extension (mirrors `fr-web::static_files`; a single
/// source so an `/api/file` read and a static asset agree).
const MIME: &[(&str, &str)] = &[
    (".png", "image/png"),
    (".jpg", "image/jpeg"),
    (".jpeg", "image/jpeg"),
    (".gif", "image/gif"),
    (".webp", "image/webp"),
    (".svg", "image/svg+xml"),
    (".html", "text/html; charset=utf-8"),
    (".htm", "text/html; charset=utf-8"),
    (".css", "text/css; charset=utf-8"),
    (".js", "text/javascript; charset=utf-8"),
    (".json", "application/json"),
    (".txt", "text/plain; charset=utf-8"),
    (".md", "text/markdown; charset=utf-8"),
    (".pdf", "application/pdf"),
    (".zip", "application/zip"),
];

/// The `Content-Type` for one display path (the whitelist, else octet-stream).
#[must_use]
pub fn content_type_for_path(display_path: &str) -> String {
    let lowered = display_path.to_ascii_lowercase();
    for (suffix, mime) in MIME {
        if lowered.ends_with(suffix) {
            return (*mime).to_owned();
        }
    }
    "application/octet-stream".to_owned()
}

/// Normalizes one `FsKind` wire value to the lowercase kind word the handlers
/// compare.
///
/// The `fs` face serializes the enum in `PascalCase` (`File`/`Directory`/
/// `Other`), so a verbatim comparison would treat every real file as `other`.
#[must_use]
pub fn normalize_kind(kind: Option<&Value>) -> String {
    kind.and_then(Value::as_str)
        .map_or_else(|| "other".to_owned(), str::to_ascii_lowercase)
}

impl Services for WireServices<'_> {
    fn fs_resolve(&self, path: &str) -> Result<Result<FsTarget, String>, String> {
        let reply = self.fs_call(fs::METHOD_RESOLVE, &json!({ "path": path }))?;
        if let Some(code) = Self::fs_error(&reply) {
            return Ok(Err(code));
        }
        parse_target(&reply).map(Ok)
    }

    fn fs_stat(&self, target: &FsTarget) -> Result<Result<FileInfo, String>, String> {
        let reply = self.fs_call(fs::METHOD_STAT, &target_doc(target))?;
        if let Some(code) = Self::fs_error(&reply) {
            return Ok(Err(code));
        }
        let Some(info) = reply.get("info").filter(|value| !value.is_null()) else {
            return Ok(Err("FS_NOT_FOUND".to_owned()));
        };
        Ok(Ok(FileInfo {
            kind: normalize_kind(info.get("kind")),
            size: info.get("size").and_then(Value::as_u64).unwrap_or(0),
            display_path: target.display_path.clone(),
            version: info
                .get("version")
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_owned(),
        }))
    }

    fn fs_read_bytes(
        &self,
        target: &FsTarget,
        max_bytes: u64,
    ) -> Result<Result<Vec<u8>, String>, String> {
        let mut request = target_doc(target);
        if let Some(map) = request.as_object_mut() {
            map.insert("max_bytes".to_owned(), json!(max_bytes));
        }
        let reply = self.fs_call(fs::METHOD_READ_BYTES, &request)?;
        if let Some(code) = Self::fs_error(&reply) {
            return Ok(Err(code));
        }
        let encoded = reply
            .get("bytes")
            .and_then(Value::as_str)
            .ok_or_else(|| "fs read reply carries no bytes".to_owned())?;
        let bytes = fr_wire::base64::decode_base64(encoded)
            .map_err(|error| format!("fs read bytes are not base64: {error:?}"))?;
        Ok(Ok(bytes))
    }

    fn fs_mkdir(&self, path: &str) -> Result<(), String> {
        let reply = self.fs_call(fs::METHOD_MKDIR, &json!({ "path": path }))?;
        if let Some(error) = reply.get("error") {
            return Err(error
                .get("message")
                .and_then(Value::as_str)
                .unwrap_or("the directory create failed")
                .to_owned());
        }
        Ok(())
    }

    fn max_file_bytes(&self) -> u64 {
        self.max_file_bytes
    }

    fn fs_list_dir(&self, target: &FsTarget) -> Result<Result<Vec<DirEntryRow>, String>, String> {
        let reply = self.fs_call(fs::METHOD_LIST_DIR, &target_doc(target))?;
        if let Some(code) = Self::fs_error(&reply) {
            return Ok(Err(code));
        }
        let rows = reply
            .get("entries")
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default()
            .into_iter()
            .map(|entry| DirEntryRow {
                display_path: entry
                    .pointer("/target/display_path")
                    .and_then(Value::as_str)
                    .unwrap_or_default()
                    .to_owned(),
                kind: normalize_kind(entry.get("kind")),
            })
            .collect();
        Ok(Ok(rows))
    }

    fn content_type(&self, display_path: &str) -> String {
        content_type_for_path(display_path)
    }

    fn session_export_text(&self, session_id: &str) -> Result<Option<String>, String> {
        let bytes = serde_json::to_vec(&json!({ "id": session_id }))
            .map_err(|error| format!("export text request encode: {error}"))?;
        // Flush the live session's in-memory tail first (the dsh
        // `flushLiveSessionLog` barrier): a cold or absent id is a no-op
        // (`participated: false`), so the flush is safe for every id.
        let _ = self.link.require(
            session_persistence::SERVICE_NAME,
            session_persistence::METHOD_SESSION_FLUSH,
            &bytes,
        );
        let reply = self.link.require(
            session_persistence::SERVICE_NAME,
            session_persistence::METHOD_PERSISTED_EXPORT_TEXT,
            &bytes,
        )?;
        let document: Value = serde_json::from_slice(&reply)
            .map_err(|error| format!("export text reply is not JSON: {error}"))?;
        Ok(document
            .get("text")
            .and_then(Value::as_str)
            .map(str::to_owned))
    }

    fn list_session_headers(&self) -> Result<Vec<SessionHeaderRow>, String> {
        let reply = self.link.require(
            session_persistence::SERVICE_NAME,
            session_persistence::METHOD_PERSISTED_LIST,
            b"{}",
        )?;
        let document: Value = serde_json::from_slice(&reply)
            .map_err(|error| format!("persisted-list reply is not JSON: {error}"))?;
        let rows = document
            .get("sessions")
            .and_then(Value::as_array)
            .map(|sessions| {
                sessions
                    .iter()
                    .filter_map(|session| {
                        let header = session.get("header")?;
                        let id = header.get("id").and_then(Value::as_str)?.to_owned();
                        let parent = header
                            .get("parentSession")
                            .and_then(Value::as_str)
                            .map(str::to_owned);
                        Some(SessionHeaderRow { id, parent })
                    })
                    .collect()
            })
            .unwrap_or_default();
        Ok(rows)
    }

    fn read_file_attachment(&self, reference: &Value) -> Result<Vec<u8>, String> {
        let bytes = serde_json::to_vec(&json!({ "ref": reference }))
            .map_err(|error| format!("read-file request encode: {error}"))?;
        let reply = self.link.require(
            attachments::SERVICE_NAME,
            attachments::METHOD_READ_FILE,
            &bytes,
        )?;
        let document: Value = serde_json::from_slice(&reply)
            .map_err(|error| format!("read-file reply is not JSON: {error}"))?;
        let data = document
            .get("data")
            .and_then(Value::as_str)
            .ok_or_else(|| "read-file reply carries no data".to_owned())?;
        fr_wire::base64::decode_base64(data)
            .map_err(|error| format!("read-file data is not base64: {error:?}"))
    }

    fn read_image_attachment(&self, reference: &Value) -> Result<Vec<u8>, String> {
        let bytes = serde_json::to_vec(&json!({ "ref": reference }))
            .map_err(|error| format!("read-image request encode: {error}"))?;
        let reply = self.link.require(
            attachments::SERVICE_NAME,
            attachments::METHOD_READ_IMAGE,
            &bytes,
        )?;
        let document: Value = serde_json::from_slice(&reply)
            .map_err(|error| format!("read-image reply is not JSON: {error}"))?;
        let data = document
            .get("data")
            .and_then(Value::as_str)
            .ok_or_else(|| "read-image reply carries no data".to_owned())?;
        fr_wire::base64::decode_base64(data)
            .map_err(|error| format!("read-image data is not base64: {error:?}"))
    }

    fn call(&self, service: &str, method: u32, payload: &Value) -> Result<Value, String> {
        let bytes = serde_json::to_vec(payload)
            .map_err(|error| format!("{service}#{method} request encode: {error}"))?;
        let reply = self.link.require(service, method, &bytes)?;
        serde_json::from_slice(&reply)
            .map_err(|error| format!("{service}#{method} reply is not JSON: {error}"))
    }

    fn promote(&self, session_id: &str) {
        crate::session::promote::spawn_promotion(
            session_id.to_owned(),
            self.max_file_bytes,
            *self.link,
        );
    }

    fn call_cancelled(&self) -> bool {
        let Some(rpc_id) = self.rpc_id else {
            return false;
        };
        let Ok(payload) = serde_json::to_vec(&json!({ "rpcId": rpc_id })) else {
            return false;
        };
        self.link
            .require(
                fr_wire::services::web_server::SERVICE_NAME,
                fr_wire::services::web_server::METHOD_CALL_CANCELLED,
                &payload,
            )
            .ok()
            .and_then(|reply| serde_json::from_slice::<Value>(&reply).ok())
            .and_then(|document| document.get("cancelled").and_then(Value::as_bool))
            .unwrap_or(false)
    }
}

#[cfg(test)]
mod tests {
    use super::{FsTarget, content_type_for_path, normalize_kind};
    use serde_json::Value;

    #[test]
    fn content_type_follows_the_whitelist() {
        assert_eq!(content_type_for_path("/a.png"), "image/png");
        assert_eq!(content_type_for_path("/A.PNG"), "image/png");
        assert_eq!(
            content_type_for_path("/index.html"),
            "text/html; charset=utf-8"
        );
        assert_eq!(
            content_type_for_path("/x.unknownext"),
            "application/octet-stream"
        );
        assert_eq!(content_type_for_path("/noext"), "application/octet-stream");
    }

    #[test]
    fn kind_normalizes_the_pascal_case_wire_word() {
        // The `fs` face serializes `FsKind` PascalCase; `handle_file` compares
        // lowercase, so a verbatim "File" must become "file".
        assert_eq!(
            normalize_kind(Some(&Value::String("File".to_owned()))),
            "file"
        );
        assert_eq!(
            normalize_kind(Some(&Value::String("Directory".to_owned()))),
            "directory"
        );
        assert_eq!(normalize_kind(None), "other");
    }

    #[test]
    fn a_target_round_trips_through_the_request_doc() {
        let target = FsTarget {
            target_key: "k".to_owned(),
            display_path: "/x".to_owned(),
        };
        let doc = super::target_doc(&target);
        assert_eq!(doc["target"]["target_key"], "k");
        assert_eq!(doc["target"]["display_path"], "/x");
    }
}
