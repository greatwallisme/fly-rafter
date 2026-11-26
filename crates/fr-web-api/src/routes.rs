// Rust guideline compliant 2026-11-23
//! The exact-route byte semantics for the Web RPC adapter (appendix v3
//! §8.2/§8.3; dsh `media-references.ts` and `ui-deliverables` ported).
//!
//! Every handler here maps one admitted `RouteRequest` to one `RouteReply` over
//! a [`Services`] seam (the cross-plugin reads: `fs`, `attachments`,
//! `session-persistence`, `session-query`). The module holds no socket and no
//! thread: the carrier owns the connection and reaches these handlers through
//! the `webApi` service. A large body is answered through the `bodyStream`
//! cursor (the dougong 16 MiB single-reply ceiling); the cursor table lives in
//! [`crate::bodies`].

use base64::Engine as _;
use serde_json::{Value, json};

use crate::bodies::BodyStore;
use crate::services::Services;
use fr_wire::web::RouteReply;

/// The `cache-control` baseline on every `/api/file` response (dsh
/// `media-references.ts` `BASE_HEADERS`).
pub const CACHE_CONTROL: &str = "private, no-store";
/// The `x-content-type-options` baseline (a file read is never sniffed).
pub const CONTENT_TYPE_OPTIONS: &str = "nosniff";
/// The `content-security-policy` baseline (an HTML/SVG file opened on the
/// authenticated API origin runs sandboxed with no external loads).
pub const CONTENT_SECURITY_POLICY: &str = "sandbox; default-src 'none'";

/// One file read result (the `fs` seam contract).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FileRead {
    /// The file bytes.
    Bytes(Vec<u8>),
    /// The file's size (a HEAD read).
    Size(u64),
    /// A typed `FsError` code (mapped to a status).
    Error(String),
}

/// The `/api/file` handler input: the `path` query value and the HTTP method.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FileRequest {
    /// The raw `path` query parameter (`None` when absent).
    pub path: Option<String>,
    /// Whether the request is a HEAD.
    pub head: bool,
}

/// Validates the `/api/file` `path` query (the dsh `serveFile` front).
///
/// # Errors
///
/// A missing/empty path is `missing path`; a NUL byte or a relative path is
/// `absolute path required` — both answer `400`.
pub fn validate_file_path(request: &FileRequest) -> Result<String, (&'static str, &'static str)> {
    let Some(path) = request.path.as_deref() else {
        return Err(("missing path", "missing path"));
    };
    if path.is_empty() {
        return Err(("missing path", "missing path"));
    }
    if path.contains('\0') || !is_absolute(path) {
        return Err(("absolute path required", "absolute path required"));
    }
    Ok(path.to_owned())
}

/// Whether one path is absolute (a leading `/`; the fr execution world is POSIX
/// so the dsh `node:path.isAbsolute` POSIX branch is the whole surface).
#[must_use]
pub fn is_absolute(path: &str) -> bool {
    path.starts_with('/')
}

/// The status one `FsError` code maps to (dsh `serveFile` `statuses`).
#[must_use]
pub fn fs_code_status(code: &str) -> u16 {
    match code {
        "FS_NOT_FOUND" => 404,
        "FS_NOT_REGULAR_FILE" | "FS_PERMISSION_DENIED" | "FS_SANDBOX_DENIED" => 403,
        "FS_TOO_LARGE" => 413,
        "FS_ABORTED" => 499,
        _ => 500,
    }
}

/// The three baseline security headers on every `/api/file` response.
#[must_use]
pub fn file_base_headers() -> Vec<(String, String)> {
    vec![
        ("Cache-Control".to_owned(), CACHE_CONTROL.to_owned()),
        (
            "X-Content-Type-Options".to_owned(),
            CONTENT_TYPE_OPTIONS.to_owned(),
        ),
        (
            "Content-Security-Policy".to_owned(),
            CONTENT_SECURITY_POLICY.to_owned(),
        ),
    ]
}

/// Builds one `/api/file` failure reply (status + baseline headers + code text;
/// body empty for a HEAD).
fn file_fail(status: u16, text: &str, head: bool) -> RouteReply {
    let mut reply = RouteReply {
        status,
        headers: file_base_headers(),
        body: if head {
            String::new()
        } else {
            base64::engine::general_purpose::STANDARD.encode(text.as_bytes())
        },
        body_stream: None,
    };
    reply.headers.push((
        "Content-Type".to_owned(),
        "text/plain; charset=utf-8".to_owned(),
    ));
    reply
}

/// Runs one `/api/file` read through the `fs` seam.
///
/// A GET body up to the chunk ceiling rides the reply body; a larger body
/// rides a `bodyStream` cursor. A HEAD answers the size only (no body).
///
/// # Errors
///
/// An `fs` seam failure (the `resolve`/`stat`/`read` transport) surfaces the
/// diagnostic (the carrier answers `400`).
pub fn handle_file(
    services: &dyn Services,
    bodies: &mut BodyStore,
    request: &FileRequest,
) -> Result<RouteReply, String> {
    let path = match validate_file_path(request) {
        Ok(path) => path,
        Err((text, _)) => return Ok(file_fail(400, text, request.head)),
    };
    let target = match services.fs_resolve(&path)? {
        Ok(target) => target,
        Err(code) => return Ok(file_fail(fs_code_status(&code), &code, request.head)),
    };
    let max_bytes = services.max_file_bytes();
    if request.head {
        return match services.fs_stat(&target)? {
            Ok(info) if info.kind == "file" => {
                if info.size > max_bytes {
                    return Ok(file_fail(413, "FS_TOO_LARGE", true));
                }
                let mut reply = RouteReply {
                    status: 200,
                    headers: file_base_headers(),
                    body: String::new(),
                    body_stream: None,
                };
                reply.headers.push((
                    "Content-Type".to_owned(),
                    services.content_type(&info.display_path),
                ));
                reply
                    .headers
                    .push(("Content-Length".to_owned(), info.size.to_string()));
                Ok(reply)
            }
            Ok(_) => Ok(file_fail(403, "FS_NOT_REGULAR_FILE", true)),
            Err(code) => Ok(file_fail(fs_code_status(&code), &code, true)),
        };
    }
    match services.fs_read_bytes(&target, max_bytes)? {
        Ok(bytes) => {
            let mut reply = RouteReply {
                status: 200,
                headers: file_base_headers(),
                body: String::new(),
                body_stream: None,
            };
            reply.headers.push((
                "Content-Type".to_owned(),
                services.content_type(&target.display_path),
            ));
            reply
                .headers
                .push(("Content-Length".to_owned(), bytes.len().to_string()));
            if bytes.len() <= fr_wire::services::web_api::BODY_CHUNK_BYTES {
                reply.body = base64::engine::general_purpose::STANDARD.encode(&bytes);
            } else {
                reply.body_stream = Some(bodies.store(bytes));
            }
            Ok(reply)
        }
        Err(code) => Ok(file_fail(fs_code_status(&code), &code, request.head)),
    }
}

/// The `present.host` default reply (no native opener): `{name, available,
/// fileManager}` (dsh `workspaceDesktop` with a null file manager).
#[must_use]
pub fn present_host(host_name: &str) -> RouteReply {
    json_reply(
        200,
        &json!({ "name": host_name, "available": false, "fileManager": Value::Null }),
    )
}

/// One deliverable coordinate (`sessionId` + optional `seq`/`index`).
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Coordinates {
    /// The `sessionId` query value.
    pub session_id: Option<String>,
    /// The `seq` query value.
    pub seq: Option<String>,
    /// The `index` query value (only `present.open`/`changes.open`).
    pub index: Option<String>,
}

/// Whether one query coordinate is a non-negative safe integer (dsh
/// `coordinate`).
#[must_use]
pub fn safe_coordinate(value: &str) -> Option<u64> {
    if value.is_empty() || !value.bytes().all(|byte| byte.is_ascii_digit()) {
        return None;
    }
    value.parse::<u64>().ok()
}

/// The `present.open` / `changes.open` handler (a native opener is absent in
/// W1-d, so the desktop is unavailable): a coordinate error is `400`, a missing
/// desktop is `409` (dsh `readTarget`/`handlePresentOpen`).
#[must_use]
pub fn open_deliverable(coordinates: &Coordinates) -> RouteReply {
    if coordinates.session_id.as_deref().is_none_or(str::is_empty) {
        return text_reply(400, "Invalid Presented file coordinates.");
    }
    if coordinates
        .seq
        .as_deref()
        .and_then(safe_coordinate)
        .is_none()
    {
        return text_reply(400, "Invalid Presented file coordinates.");
    }
    // The native opener is absent: the Host desktop is unavailable.
    text_reply(409, "Host desktop unavailable.")
}

/// The `changes.summary` / `changes.diff` handler (the change-summary service
/// is absent in W1-d): a coordinate error is `400`, a missing summary is `404`
/// (dsh `handleChangesSummary`/`handleChangesDiff`).
#[must_use]
pub fn changes_unavailable(coordinates: &Coordinates) -> RouteReply {
    if coordinates.session_id.as_deref().is_none_or(str::is_empty) {
        return text_reply(400, "Invalid change summary coordinates.");
    }
    if coordinates
        .seq
        .as_deref()
        .and_then(safe_coordinate)
        .is_none()
    {
        return text_reply(400, "Invalid change summary coordinates.");
    }
    text_reply(404, "Change summary unavailable.")
}

/// One plain-text reply.
#[must_use]
pub fn text_reply(status: u16, text: &str) -> RouteReply {
    RouteReply {
        status,
        headers: vec![(
            "Content-Type".to_owned(),
            "text/plain; charset=utf-8".to_owned(),
        )],
        body: base64::engine::general_purpose::STANDARD.encode(text.as_bytes()),
        body_stream: None,
    }
}

/// One JSON reply.
#[must_use]
pub fn json_reply(status: u16, value: &Value) -> RouteReply {
    let encoded = serde_json::to_vec(value).unwrap_or_else(|_| b"null".to_vec());
    RouteReply {
        status,
        headers: vec![(
            "Content-Type".to_owned(),
            "application/json; charset=utf-8".to_owned(),
        )],
        body: base64::engine::general_purpose::STANDARD.encode(encoded),
        body_stream: None,
    }
}

#[cfg(test)]
mod tests {
    use super::{
        Coordinates, FileRequest, changes_unavailable, fs_code_status, handle_file, is_absolute,
        open_deliverable, present_host, safe_coordinate, validate_file_path,
    };
    use crate::bodies::BodyStore;
    use crate::services::{DirEntryRow, FileInfo, FsTarget, Services};

    /// A scripted `Services` stand-in (the real-setup + fake-vtable precedent,
    /// the vtable replaced by a value-level fake).
    #[derive(Default)]
    struct FakeServices {
        resolve: Option<Result<FsTarget, String>>,
        stat: Option<Result<FileInfo, String>>,
        read: Option<Result<Vec<u8>, String>>,
        max_bytes: u64,
    }

    impl Services for FakeServices {
        fn fs_resolve(&self, _path: &str) -> Result<Result<FsTarget, String>, String> {
            Ok(self
                .resolve
                .clone()
                .unwrap_or_else(|| Err("FS_NOT_FOUND".to_owned())))
        }

        fn fs_stat(&self, _target: &FsTarget) -> Result<Result<FileInfo, String>, String> {
            Ok(self
                .stat
                .clone()
                .unwrap_or_else(|| Err("FS_NOT_FOUND".to_owned())))
        }

        fn fs_read_bytes(
            &self,
            _target: &FsTarget,
            _max: u64,
        ) -> Result<Result<Vec<u8>, String>, String> {
            Ok(self
                .read
                .clone()
                .unwrap_or_else(|| Err("FS_NOT_FOUND".to_owned())))
        }

        fn max_file_bytes(&self) -> u64 {
            self.max_bytes
        }

        fn fs_list_dir(&self, _t: &FsTarget) -> Result<Result<Vec<DirEntryRow>, String>, String> {
            Err("unused".to_owned())
        }

        fn content_type(&self, display_path: &str) -> String {
            if display_path.to_ascii_lowercase().ends_with(".png") {
                "image/png".to_owned()
            } else {
                "application/octet-stream".to_owned()
            }
        }

        fn session_export_text(&self, _id: &str) -> Result<Option<String>, String> {
            Ok(None)
        }

        fn list_session_headers(&self) -> Result<Vec<crate::services::SessionHeaderRow>, String> {
            Ok(Vec::new())
        }

        fn read_file_attachment(&self, _reference: &serde_json::Value) -> Result<Vec<u8>, String> {
            Err("unused".to_owned())
        }

        fn read_image_attachment(&self, _reference: &serde_json::Value) -> Result<Vec<u8>, String> {
            Err("unused".to_owned())
        }

        fn call(
            &self,
            service: &str,
            method: u32,
            _payload: &serde_json::Value,
        ) -> Result<serde_json::Value, String> {
            Err(format!("{service}#{method} is unused by this fixture"))
        }
    }

    fn target(display: &str) -> FsTarget {
        FsTarget {
            target_key: "k".to_owned(),
            display_path: display.to_owned(),
        }
    }

    #[test]
    fn file_route_rejects_missing_null_and_relative_paths() {
        let missing = FileRequest {
            path: None,
            head: false,
        };
        assert_eq!(validate_file_path(&missing).unwrap_err().0, "missing path");
        let empty = FileRequest {
            path: Some(String::new()),
            head: false,
        };
        assert_eq!(validate_file_path(&empty).unwrap_err().0, "missing path");
        let nul = FileRequest {
            path: Some("/a\0b".to_owned()),
            head: false,
        };
        assert_eq!(
            validate_file_path(&nul).unwrap_err().0,
            "absolute path required"
        );
        let relative = FileRequest {
            path: Some("rel/x".to_owned()),
            head: false,
        };
        assert_eq!(
            validate_file_path(&relative).unwrap_err().0,
            "absolute path required"
        );
        assert!(is_absolute("/x"));
    }

    #[test]
    fn file_route_maps_fs_error_codes_to_statuses() {
        assert_eq!(fs_code_status("FS_NOT_FOUND"), 404);
        assert_eq!(fs_code_status("FS_NOT_REGULAR_FILE"), 403);
        assert_eq!(fs_code_status("FS_PERMISSION_DENIED"), 403);
        assert_eq!(fs_code_status("FS_SANDBOX_DENIED"), 403);
        assert_eq!(fs_code_status("FS_TOO_LARGE"), 413);
        assert_eq!(fs_code_status("FS_ABORTED"), 499);
        assert_eq!(fs_code_status("FS_IO_ERROR"), 500);
    }

    #[test]
    fn file_route_success_carries_security_headers_and_head_drops_body() {
        let mut bodies = BodyStore::default();
        let services = FakeServices {
            resolve: Some(Ok(target("/a.png"))),
            stat: Some(Ok(FileInfo {
                kind: "file".to_owned(),
                size: 1024,
                display_path: "/a.png".to_owned(),
                version: "v1".to_owned(),
            })),
            read: Some(Ok(vec![0_u8; 1024])),
            max_bytes: 20 * 1024 * 1024,
        };
        let head = FileRequest {
            path: Some("/a.png".to_owned()),
            head: true,
        };
        let reply = handle_file(&services, &mut bodies, &head).expect("head");
        assert_eq!(reply.status, 200);
        assert!(reply.body.is_empty(), "HEAD carries no body");
        assert!(reply.header("content-security-policy").is_some());
        assert_eq!(reply.header("content-length"), Some("1024"));
        assert_eq!(reply.header("content-type"), Some("image/png"));

        let get = FileRequest {
            path: Some("/a.png".to_owned()),
            head: false,
        };
        let reply = handle_file(&services, &mut bodies, &get).expect("get");
        assert_eq!(reply.status, 200);
        assert_ne!(reply.body, "");
        assert!(reply.body_stream.is_none(), "small body rides the reply");
    }

    #[test]
    fn file_over_the_chunk_ceiling_rides_a_cursor() {
        let mut bodies = BodyStore::default();
        let big = fr_wire::services::web_api::BODY_CHUNK_BYTES + 1;
        let services = FakeServices {
            resolve: Some(Ok(target("/big.bin"))),
            stat: None,
            read: Some(Ok(vec![7_u8; big])),
            max_bytes: 20 * 1024 * 1024,
        };
        let get = FileRequest {
            path: Some("/big.bin".to_owned()),
            head: false,
        };
        let reply = handle_file(&services, &mut bodies, &get).expect("get");
        assert_eq!(reply.status, 200);
        assert!(reply.body.is_empty(), "large body is not inlined");
        assert!(reply.body_stream.is_some(), "large body rides a cursor");
    }

    #[test]
    fn file_route_reports_too_large_with_the_cap() {
        let mut bodies = BodyStore::default();
        // The fs face enforces the cap and answers FS_TOO_LARGE.
        let services = FakeServices {
            resolve: Some(Ok(target("/huge.bin"))),
            read: Some(Err("FS_TOO_LARGE".to_owned())),
            max_bytes: 20 * 1024 * 1024,
            ..FakeServices::default()
        };
        let get = FileRequest {
            path: Some("/huge.bin".to_owned()),
            head: false,
        };
        let reply = handle_file(&services, &mut bodies, &get).expect("reply");
        assert_eq!(reply.status, 413);
        // The reply body names the code, never the path.
        let encoded =
            base64::Engine::decode(&base64::engine::general_purpose::STANDARD, &reply.body)
                .expect("body is base64");
        let text = String::from_utf8(encoded).expect("utf8");
        assert_eq!(text, "FS_TOO_LARGE");
        assert!(!text.contains("huge.bin"));
    }

    #[test]
    fn deliverables_reject_invalid_coordinates() {
        let missing_session = Coordinates::default();
        assert_eq!(open_deliverable(&missing_session).status, 400);
        assert_eq!(changes_unavailable(&missing_session).status, 400);
        let bad_seq = Coordinates {
            session_id: Some("s1".to_owned()),
            seq: Some("notnum".to_owned()),
            index: None,
        };
        assert_eq!(open_deliverable(&bad_seq).status, 400);
        assert_eq!(changes_unavailable(&bad_seq).status, 400);
    }

    #[test]
    fn file_maps_fs_errors() {
        let mut bodies = BodyStore::default();
        for (code, status) in [
            ("FS_NOT_FOUND", 404),
            ("FS_NOT_REGULAR_FILE", 403),
            ("FS_TOO_LARGE", 413),
            ("FS_ABORTED", 499),
            ("FS_IO_ERROR", 500),
        ] {
            let services = FakeServices {
                resolve: Some(Err(code.to_owned())),
                ..FakeServices::default()
            };
            let get = FileRequest {
                path: Some("/x".to_owned()),
                head: false,
            };
            let reply = handle_file(&services, &mut bodies, &get).expect("reply");
            assert_eq!(reply.status, status, "{code}");
        }
    }

    #[test]
    fn present_host_reports_unavailable_without_native_opener() {
        let reply = present_host("myhost");
        assert_eq!(reply.status, 200);
        let encoded =
            base64::Engine::decode(&base64::engine::general_purpose::STANDARD, &reply.body)
                .expect("body is base64");
        let view: serde_json::Value = serde_json::from_slice(&encoded).expect("body is JSON");
        assert_eq!(view["available"], false);
        assert_eq!(view["fileManager"], serde_json::Value::Null);
        assert_eq!(view["name"], "myhost");
    }

    #[test]
    fn desktop_and_summary_routes_answer_structured_unavailability() {
        let good = Coordinates {
            session_id: Some("s1".to_owned()),
            seq: Some("3".to_owned()),
            index: Some("0".to_owned()),
        };
        assert_eq!(open_deliverable(&good).status, 409);
        assert_eq!(changes_unavailable(&good).status, 404);
        let bad = Coordinates {
            session_id: Some("s1".to_owned()),
            seq: Some("notnum".to_owned()),
            index: None,
        };
        assert_eq!(open_deliverable(&bad).status, 400);
        assert_eq!(changes_unavailable(&bad).status, 400);
        let missing = Coordinates::default();
        assert_eq!(open_deliverable(&missing).status, 400);
    }

    #[test]
    fn safe_coordinates_reject_non_numeric() {
        assert_eq!(safe_coordinate("0"), Some(0));
        assert_eq!(safe_coordinate("42"), Some(42));
        assert_eq!(safe_coordinate(""), None);
        assert_eq!(safe_coordinate("1.5"), None);
        assert_eq!(safe_coordinate("-1"), None);
        assert_eq!(safe_coordinate("x"), None);
    }

    #[test]
    fn a_service_transport_error_surfaces() {
        struct Failing;
        impl Services for Failing {
            fn fs_resolve(&self, _path: &str) -> Result<Result<FsTarget, String>, String> {
                Err("transport down".to_owned())
            }
            fn fs_stat(&self, _t: &FsTarget) -> Result<Result<FileInfo, String>, String> {
                Err("transport down".to_owned())
            }
            fn fs_read_bytes(
                &self,
                _t: &FsTarget,
                _m: u64,
            ) -> Result<Result<Vec<u8>, String>, String> {
                Err("transport down".to_owned())
            }
            fn max_file_bytes(&self) -> u64 {
                0
            }
            fn fs_list_dir(
                &self,
                _t: &FsTarget,
            ) -> Result<Result<Vec<crate::services::DirEntryRow>, String>, String> {
                Err("transport down".to_owned())
            }
            fn content_type(&self, _path: &str) -> String {
                "application/octet-stream".to_owned()
            }
            fn session_export_text(&self, _id: &str) -> Result<Option<String>, String> {
                Ok(None)
            }
            fn list_session_headers(
                &self,
            ) -> Result<Vec<crate::services::SessionHeaderRow>, String> {
                Ok(Vec::new())
            }
            fn read_file_attachment(
                &self,
                _reference: &serde_json::Value,
            ) -> Result<Vec<u8>, String> {
                Err("unused".to_owned())
            }
            fn read_image_attachment(
                &self,
                _reference: &serde_json::Value,
            ) -> Result<Vec<u8>, String> {
                Err("unused".to_owned())
            }
            fn call(
                &self,
                service: &str,
                method: u32,
                _payload: &serde_json::Value,
            ) -> Result<serde_json::Value, String> {
                Err(format!("{service}#{method} is unused by this fixture"))
            }
        }
        let mut bodies = BodyStore::default();
        let get = FileRequest {
            path: Some("/x".to_owned()),
            head: false,
        };
        handle_file(&Failing, &mut bodies, &get).expect_err("transport fails");
    }
}
