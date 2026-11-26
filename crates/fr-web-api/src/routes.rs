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

/// The `changes.summary` handler (the dsh `handleChangesSummary`).
///
/// A coordinate error is `400`, a missing summary is `404`, a hit answers
/// the five-field projection (`turn`/`files`/`total`/`added`/`deleted`;
/// the host keeps the working directory and snapshot ids to itself) with
/// `cache-control: no-store`.
#[must_use]
pub fn changes_summary(services: &dyn Services, coordinates: &Coordinates) -> RouteReply {
    if coordinates.session_id.as_deref().is_none_or(str::is_empty) {
        return text_reply(400, "Invalid change summary coordinates.");
    }
    let Some(seq) = coordinates.seq.as_deref().and_then(safe_coordinate) else {
        return text_reply(400, "Invalid change summary coordinates.");
    };
    let Some(session_id) = coordinates.session_id.as_deref() else {
        return text_reply(400, "Invalid change summary coordinates.");
    };
    match changes_call(services, session_id, seq, None) {
        Ok(Some(summary)) => {
            let mut reply = json_reply(
                200,
                &json!({
                    "turn": summary.get("turn").cloned().unwrap_or(Value::Null),
                    "files": summary.get("files").cloned().unwrap_or_else(|| json!([])),
                    "total": summary.get("total").cloned().unwrap_or(Value::Null),
                    "added": summary.get("added").cloned().unwrap_or(Value::Null),
                    "deleted": summary.get("deleted").cloned().unwrap_or(Value::Null),
                }),
            );
            reply
                .headers
                .push(("Cache-Control".to_owned(), "no-store".to_owned()));
            reply
        }
        Ok(None) => text_reply(404, "Change summary unavailable."),
        Err(error) => {
            // The transport failure maps through the dsh `failureStatus`
            // shape: a named missing-session/workspace-file code is 404,
            // anything else 500.
            text_reply(change_failure_status(&error), "Change summary unavailable.")
        }
    }
}

/// The `changes.diff` handler (the dsh `handleChangesDiff`).
///
/// The coordinate error covers `seq` and `index` (`400`), a missing
/// comparison is `404` with its own text, a hit answers the comparison
/// document with `cache-control: no-store`.
#[must_use]
pub fn changes_diff(services: &dyn Services, coordinates: &Coordinates) -> RouteReply {
    let (Some(session_id), Some(seq), Some(index)) = (
        coordinates
            .session_id
            .as_deref()
            .filter(|id| !id.is_empty()),
        coordinates.seq.as_deref().and_then(safe_coordinate),
        coordinates.index.as_deref().and_then(safe_coordinate),
    ) else {
        return text_reply(400, "Invalid changed file coordinates.");
    };
    match changes_call(services, session_id, seq, Some(index)) {
        Ok(Some(diff)) => {
            let mut reply = json_reply(200, &diff);
            reply
                .headers
                .push(("Cache-Control".to_owned(), "no-store".to_owned()));
            reply
        }
        Ok(None) => text_reply(404, "Change comparison unavailable."),
        Err(error) => text_reply(
            change_failure_status(&error),
            "Change comparison unavailable.",
        ),
    }
}

/// One `workspaceChanges` read (the summary/diff arms share the wire
/// call; the absent-plugin and unknown-coordinate answers are the empty
/// document, which the handlers map onto their 404 texts).
///
/// A transport failure whose text names the kernel's capability family
/// (`undeclared_dependency` / `inactive_dependency` / a dylib detail
/// document) is the deployment-without-the-plugin shape: the route
/// answers the same 404 default the W1-d stub did, never a 500 — the
/// dsh code always has `ctx.workspaceChanges` mounted, so an absent
/// service in fr maps onto the same user-visible default.
fn changes_call(
    services: &dyn Services,
    session_id: &str,
    seq: u64,
    index: Option<u64>,
) -> Result<Option<Value>, String> {
    let (method, payload) = index.map_or_else(
        || {
            (
                fr_wire::services::workspace_changes::METHOD_SUMMARY,
                json!({ "sessionId": session_id, "seq": seq }),
            )
        },
        |index| {
            (
                fr_wire::services::workspace_changes::METHOD_DIFF,
                json!({ "sessionId": session_id, "seq": seq, "index": index }),
            )
        },
    );
    let reply = match services.call(
        fr_wire::services::workspace_changes::SERVICE_NAME,
        method,
        &payload,
    ) {
        Ok(reply) => reply,
        Err(error) if service_absent(&error) => return Ok(None),
        Err(error) => return Err(error),
    };
    if index.is_none() {
        Ok(reply.get("summary").cloned())
    } else {
        Ok(reply.get("diff").cloned())
    }
}

/// Whether one transport failure is the absent-capability family (the
/// kernel's undeclared/inactive detail documents): the deployment has no
/// workspaceChanges plugin.
fn service_absent(error: &str) -> bool {
    error.contains("undeclared_dependency")
        || error.contains("inactive_dependency")
        || error.contains("cannot get property")
        || error.contains("cannot get required service")
}

/// The dsh `failureStatus` shape: a named missing code answers `404`,
/// every other failure `500`.
fn change_failure_status(error: &str) -> u16 {
    for code in [
        "session/not-found",
        "workspace-file/not-found",
        "workspace-file/not-regular-file",
        "SESSION_QUERY_SESSION_NOT_FOUND",
        "SESSION_QUERY_EVENT_NOT_FOUND",
        "ENOENT",
        "ENOTDIR",
    ] {
        if error.contains(code) {
            return 404;
        }
    }
    500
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
        Coordinates, FileRequest, changes_diff, changes_summary, fs_code_status, handle_file,
        is_absolute, open_deliverable, present_host, safe_coordinate, validate_file_path,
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
        /// Scripted `require` replies keyed by boxed JSON (`None` is the
        /// fixture's unused-service refusal).
        replies: Option<serde_json::Value>,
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

        fn fs_mkdir(&self, _path: &str) -> Result<(), String> {
            Err("mkdir is unused by this fixture".to_owned())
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
            self.replies.as_ref().map_or_else(
                || Err(format!("{service}#{method} is unused by this fixture")),
                |replies| {
                    Ok(replies
                        .get(format!("{service}#{method}"))
                        .cloned()
                        .unwrap_or(serde_json::Value::Null))
                },
            )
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
            ..FakeServices::default()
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
            ..FakeServices::default()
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
        let services = FakeServices::default();
        let missing_session = Coordinates::default();
        assert_eq!(open_deliverable(&missing_session).status, 400);
        assert_eq!(changes_summary(&services, &missing_session).status, 400);
        let bad_seq = Coordinates {
            session_id: Some("s1".to_owned()),
            seq: Some("notnum".to_owned()),
            index: None,
        };
        assert_eq!(open_deliverable(&bad_seq).status, 400);
        assert_eq!(changes_summary(&services, &bad_seq).status, 400);
        // The diff coordinate gate additionally requires `index`.
        let no_index = Coordinates {
            session_id: Some("s1".to_owned()),
            seq: Some("3".to_owned()),
            index: None,
        };
        assert_eq!(changes_diff(&services, &no_index).status, 400);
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
        // The deployment-without-the-plugin shape: the kernel refuses the
        // require with its undeclared-dependency detail document, which
        // the routes map onto the 404 default (the W1-d stub shape).
        struct AbsentService;
        impl Services for AbsentService {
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
            fn fs_mkdir(&self, _path: &str) -> Result<(), String> {
                Err("transport down".to_owned())
            }
            fn fs_list_dir(
                &self,
                _t: &FsTarget,
            ) -> Result<Result<Vec<crate::services::DirEntryRow>, String>, String> {
                Err("transport down".to_owned())
            }
            fn content_type(&self, _p: &str) -> String {
                "application/octet-stream".to_owned()
            }
            fn session_export_text(&self, _id: &str) -> Result<Option<String>, String> {
                Err("transport down".to_owned())
            }
            fn list_session_headers(
                &self,
            ) -> Result<Vec<crate::services::SessionHeaderRow>, String> {
                Err("transport down".to_owned())
            }
            fn read_file_attachment(&self, _r: &serde_json::Value) -> Result<Vec<u8>, String> {
                Err("transport down".to_owned())
            }
            fn read_image_attachment(&self, _r: &serde_json::Value) -> Result<Vec<u8>, String> {
                Err("transport down".to_owned())
            }
            fn call(
                &self,
                service: &str,
                method: u32,
                _payload: &serde_json::Value,
            ) -> Result<serde_json::Value, String> {
                // The kernel's capability refusal (the dougong detail
                // document text the route classifies).
                Err(format!(
                    "{{\"code\":\"undeclared_dependency\",\"message\":\"cannot get property \\\"{service}\\\" without inject\",\"method\":{method}}}"
                ))
            }
        }
        let services = AbsentService;
        let good = Coordinates {
            session_id: Some("s1".to_owned()),
            seq: Some("3".to_owned()),
            index: Some("0".to_owned()),
        };
        assert_eq!(open_deliverable(&good).status, 409);
        assert_eq!(changes_summary(&services, &good).status, 404);
        assert_eq!(changes_diff(&services, &good).status, 404);
        let bad = Coordinates {
            session_id: Some("s1".to_owned()),
            seq: Some("notnum".to_owned()),
            index: None,
        };
        assert_eq!(open_deliverable(&bad).status, 400);
        assert_eq!(changes_summary(&services, &bad).status, 400);
        let missing = Coordinates::default();
        assert_eq!(open_deliverable(&missing).status, 400);
    }

    #[test]
    fn change_routes_serve_the_real_summary_and_comparison() {
        // The dsh route projections: the summary answers the five fields
        // (no cwd/snapshot), the diff answers the comparison document,
        // both with cache-control: no-store; an unknown coordinate maps
        // onto each route's own 404 text.
        let summary_service = format!(
            "{}#{}",
            fr_wire::services::workspace_changes::SERVICE_NAME,
            fr_wire::services::workspace_changes::METHOD_SUMMARY
        );
        let diff_service = format!(
            "{}#{}",
            fr_wire::services::workspace_changes::SERVICE_NAME,
            fr_wire::services::workspace_changes::METHOD_DIFF
        );
        let services = FakeServices {
            replies: Some(serde_json::json!({
                summary_service: {
                    "summary": {
                        "turn": 3,
                        "cwd": "/repo",
                        "files": [{ "path": "a.txt", "display": "a.txt", "added": 1, "deleted": 0 }],
                        "total": 1,
                        "added": 1,
                        "deleted": 0,
                        "snapshot": { "before": "b", "after": "a" }
                    }
                },
                diff_service: {
                    "diff": {
                        "kind": "text",
                        "path": "a.txt",
                        "display": "a.txt",
                        "before": true,
                        "after": true,
                        "hunks": [],
                        "coarse": false
                    }
                }
            })),
            ..FakeServices::default()
        };
        let good = Coordinates {
            session_id: Some("s1".to_owned()),
            seq: Some("3".to_owned()),
            index: Some("0".to_owned()),
        };
        let summary = changes_summary(&services, &good);
        assert_eq!(summary.status, 200);
        assert!(
            summary
                .headers
                .iter()
                .any(|(k, v)| k == "Cache-Control" && v == "no-store")
        );
        let body =
            base64::Engine::decode(&base64::engine::general_purpose::STANDARD, &summary.body)
                .expect("base64");
        let view: serde_json::Value = serde_json::from_slice(&body).expect("json");
        assert_eq!(view["turn"], 3);
        assert_eq!(view["total"], 1);
        assert_eq!(view["files"][0]["path"], "a.txt");
        assert!(view.get("cwd").is_none(), "the route strips cwd");
        assert!(
            view.get("snapshot").is_none(),
            "the route strips snapshot ids"
        );
        let diff = changes_diff(&services, &good);
        assert_eq!(diff.status, 200);
        let body = base64::Engine::decode(&base64::engine::general_purpose::STANDARD, &diff.body)
            .expect("base64");
        let view: serde_json::Value = serde_json::from_slice(&body).expect("json");
        assert_eq!(view["kind"], "text");
        assert_eq!(view["path"], "a.txt");
        // An unknown seq answers each route's own 404 text on a live
        // service (the empty document).
        let empty = FakeServices {
            replies: Some(serde_json::json!({})),
            ..FakeServices::default()
        };
        let miss = Coordinates {
            session_id: Some("s1".to_owned()),
            seq: Some("9".to_owned()),
            index: Some("0".to_owned()),
        };
        let summary = changes_summary(&empty, &miss);
        assert_eq!(summary.status, 404);
        let text =
            base64::Engine::decode(&base64::engine::general_purpose::STANDARD, &summary.body)
                .expect("base64");
        assert_eq!(
            String::from_utf8(text).expect("utf8"),
            "Change summary unavailable."
        );
        let diff = changes_diff(&empty, &miss);
        assert_eq!(diff.status, 404);
        let text = base64::Engine::decode(&base64::engine::general_purpose::STANDARD, &diff.body)
            .expect("base64");
        assert_eq!(
            String::from_utf8(text).expect("utf8"),
            "Change comparison unavailable."
        );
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
            fn fs_mkdir(&self, _path: &str) -> Result<(), String> {
                Err("mkdir is unused by this fixture".to_owned())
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
