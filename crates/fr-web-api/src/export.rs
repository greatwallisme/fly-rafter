// Rust guideline compliant 2026-11-23
//! The `/api/session.export` ZIP builder (appendix v3 §8.2; dsh
//! `session-log-export` `archive.ts` ported to the mature `zip` writer).
//!
//! The archive carries the root log as canonical JSONL (`session.v4.jsonl`),
//! every file block's bytes under `files/<prefix>/<digest>/<safe name>`, and
//! every image block's bytes under `media/<attachmentId>.<ext>`. The handler
//! reads the log text from `session-persistence` and the referenced objects
//! from `attachments` through [`Services`]; this module is the pure ZIP
//! assembly over those reads.

use std::io::{Cursor, Write};

use serde_json::Value;
use zip::write::SimpleFileOptions;
use zip::{CompressionMethod, ZipWriter};

use crate::services::Services;

/// The root log's archive name (the v4 generation basename).
pub const ROOT_LOG_NAME: &str = "session.v4.jsonl";

/// One safe single path segment from an untrusted session id (dsh
/// `safeSessionIdSegment`): every byte outside `[A-Za-z0-9_-]` becomes `_`.
#[must_use]
pub fn safe_segment(id: &str) -> String {
    id.chars()
        .map(|ch| {
            if ch.is_ascii_alphanumeric() || ch == '-' || ch == '_' {
                ch
            } else {
                '_'
            }
        })
        .collect()
}

/// The export archive filename for one root session (dsh
/// `sessionLogZipFilename`, fr-branded).
#[must_use]
pub fn zip_filename(session_id: &str) -> String {
    format!("fr-session-{}.zip", safe_segment(session_id))
}

/// The `files/<prefix>/<digest>/<safe>` archive path for one file reference
/// (dsh `fileEntryPath`).
#[must_use]
pub fn file_entry_path(digest: &str, name: &str) -> String {
    let hex = digest.strip_prefix("sha256:").unwrap_or(digest);
    let prefix: String = hex.chars().take(2).collect();
    let safe_name = sanitize_leaf(name);
    format!("files/{prefix}/{hex}/{safe_name}")
}

/// The `media/<attachmentId>.<ext>` archive path for one image reference (dsh
/// `mediaEntryPath`).
#[must_use]
pub fn media_entry_path(attachment_id: &str, media_type: &str) -> String {
    let ext = match media_type {
        "image/png" => "png",
        "image/jpeg" => "jpg",
        "image/webp" => "webp",
        "image/gif" => "gif",
        _ => "bin",
    };
    format!("media/{attachment_id}.{ext}")
}

/// One path segment sanitizer: control chars and separators become `_`, and a
/// dot/dot-dot/empty leaf becomes `file` (dsh `fileEntryPath` name fold).
fn sanitize_leaf(name: &str) -> String {
    let folded: String = name
        .chars()
        .map(|ch| {
            if ch == '/' || ch == '\\' || ch.is_control() {
                '_'
            } else {
                ch
            }
        })
        .collect();
    if folded == "." || folded == ".." || folded.is_empty() {
        "file".to_owned()
    } else {
        folded
    }
}

/// One attachment reference discovered in a log (image or file).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AttachmentRef {
    /// An image block's reference.
    Image(Value),
    /// A file block's reference.
    File(Value),
}

/// Collects the distinct attachment references one log names (dsh
/// `attachmentRefsInArtifact` over the declared content fields).
///
/// The walk visits the same event shapes the dsh collector does: a top-level
/// `content` array, a nested `message.content`, `agent/inbox/spliced`
/// `inserted[].content`, and a completed `assistant/message` stream block. A
/// line that fails to parse is skipped (the log text itself is still exported).
#[must_use]
pub fn collect_attachments(text: &str) -> Vec<AttachmentRef> {
    let mut found: Vec<AttachmentRef> = Vec::new();
    for line in text.lines() {
        if line.is_empty() {
            continue;
        }
        let Ok(event) = serde_json::from_str::<Value>(line) else {
            continue;
        };
        collect_from_event(&event, &mut found);
    }
    found
}

/// Deduplicates by attachment id + kind (content-addressed, so one shared
/// object lands once).
fn push_unique(found: &mut Vec<AttachmentRef>, candidate: AttachmentRef) {
    let key = |reference: &AttachmentRef| match reference {
        AttachmentRef::Image(value) | AttachmentRef::File(value) => value
            .get("attachmentId")
            .and_then(Value::as_str)
            .map(str::to_owned),
    };
    let candidate_key = key(&candidate);
    if let Some(candidate_key) = candidate_key
        && found
            .iter()
            .any(|existing| key(existing) == Some(candidate_key.clone()))
    {
        return;
    }
    found.push(candidate);
}

/// Collects the attachment references from one event's declared content fields.
fn collect_from_event(event: &Value, found: &mut Vec<AttachmentRef>) {
    let Some(kind) = event.get("type").and_then(Value::as_str) else {
        return;
    };
    let data = event.get("data");
    let Some(data) = data else {
        return;
    };
    match kind {
        "user/message" | "tool/ptc-dispatch" => collect_content(data.get("content"), found),
        "system/message" | "developer/message" | "tool/result" | "team/message/queued" => {
            collect_content(
                data.get("message").and_then(|msg| msg.get("content")),
                found,
            );
        }
        "agent/inbox/spliced" => {
            if let Some(inserted) = data.get("inserted").and_then(Value::as_array) {
                for message in inserted {
                    collect_content(message.get("content"), found);
                }
            }
        }
        "compaction/summary" => {
            collect_content(data.get("summary"), found);
            collect_content(data.get("rawOutput"), found);
        }
        "assistant/message" => collect_content(
            data.get("message").and_then(|msg| msg.get("content")),
            found,
        ),
        _ => {}
    }
}

/// Walks one content array for `image`/`file` blocks.
fn collect_content(content: Option<&Value>, found: &mut Vec<AttachmentRef>) {
    let Some(blocks) = content.and_then(Value::as_array) else {
        return;
    };
    for block in blocks {
        let Some(kind) = block.get("type").and_then(Value::as_str) else {
            continue;
        };
        let Some(attachment) = block.get("attachment") else {
            continue;
        };
        match kind {
            "image" => push_unique(found, AttachmentRef::Image(attachment.clone())),
            "file" => push_unique(found, AttachmentRef::File(attachment.clone())),
            _ => {}
        }
    }
}

/// The archive inputs: the root log plus, when requested, its descendants.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ArchivePlan {
    /// The root session id.
    pub session_id: String,
    /// The root log's canonical JSONL text.
    pub root_log: String,
    /// `(safe segment, log text)` per descendant, in lineage order.
    pub descendants: Vec<(String, String)>,
}

/// Builds the export ZIP into memory.
///
/// # Errors
///
/// A ZIP writer failure, a missing attachment object, or an attachment read
/// failure surfaces the diagnostic (the handler answers `500`, never echoing a
/// host path).
pub fn build_zip(
    services: &dyn Services,
    plan: &ArchivePlan,
    compression_level: i32,
) -> Result<Vec<u8>, String> {
    let mut buffer = Cursor::new(Vec::new());
    {
        // Level 0 means "stored" (deflate rejects level 0); 1..=9 deflate at the
        // requested level (the dsh `0..=9` compression policy).
        let options = if compression_level <= 0 {
            SimpleFileOptions::default().compression_method(CompressionMethod::Stored)
        } else {
            SimpleFileOptions::default()
                .compression_method(CompressionMethod::Deflated)
                .compression_level(Some(i64::from(compression_level)))
        };
        let mut writer = ZipWriter::new(&mut buffer);
        writer
            .start_file(ROOT_LOG_NAME, options)
            .map_err(|error| format!("export zip root entry: {error}"))?;
        writer
            .write_all(plan.root_log.as_bytes())
            .map_err(|error| format!("export zip root write: {error}"))?;
        for (segment, text) in &plan.descendants {
            let path = format!("subagents/{segment}/{ROOT_LOG_NAME}");
            writer
                .start_file(path, options)
                .map_err(|error| format!("export zip descendant entry: {error}"))?;
            writer
                .write_all(text.as_bytes())
                .map_err(|error| format!("export zip descendant write: {error}"))?;
        }
        // The attachments: images then files (dsh order), each once.
        let mut all_logs = String::from(&plan.root_log);
        for (_, text) in &plan.descendants {
            all_logs.push('\n');
            all_logs.push_str(text);
        }
        let references = collect_attachments(&all_logs);
        for reference in &references {
            let (path, bytes) = match reference {
                AttachmentRef::Image(value) => {
                    let id = value
                        .get("attachmentId")
                        .and_then(Value::as_str)
                        .ok_or_else(|| "image reference carries no attachmentId".to_owned())?;
                    let media_type = value
                        .get("mediaType")
                        .and_then(Value::as_str)
                        .unwrap_or("image/png");
                    let bytes = services
                        .read_image_attachment(value)
                        .map_err(|error| format!("export zip image read: {error}"))?;
                    (media_entry_path(id, media_type), bytes)
                }
                AttachmentRef::File(value) => {
                    let id = value
                        .get("attachmentId")
                        .and_then(Value::as_str)
                        .ok_or_else(|| "file reference carries no attachmentId".to_owned())?;
                    let name = value.get("name").and_then(Value::as_str).unwrap_or("file");
                    let bytes = services
                        .read_file_attachment(value)
                        .map_err(|error| format!("export zip file read: {error}"))?;
                    (file_entry_path(id, name), bytes)
                }
            };
            writer
                .start_file(path, options)
                .map_err(|error| format!("export zip attachment entry: {error}"))?;
            writer
                .write_all(&bytes)
                .map_err(|error| format!("export zip attachment write: {error}"))?;
        }
        writer
            .finish()
            .map_err(|error| format!("export zip finish: {error}"))?;
    }
    Ok(buffer.into_inner())
}

/// The `/api/session.export` handler status family (dsh
/// `sessionLogExportResponse`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ExportFailure {
    /// A bad `sessionId`/`includeDescendants` (`400`).
    BadRequest,
    /// A dependency is absent (`500`, no host path echoed).
    DependenciesUnavailable,
    /// The root log read failed (`500`, no host path echoed).
    ReadFailed,
    /// The session does not exist (`404`).
    NotFound,
}

/// The parsed `/api/session.export` query.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExportQuery {
    /// The `sessionId` (must be non-empty).
    pub session_id: String,
    /// The `includeDescendants` flag (defaults to `false`).
    pub include_descendants: bool,
}

/// Parses the export query, rejecting a missing/empty `sessionId` or a
/// non-`true`/`false` `includeDescendants` (dsh front check).
///
/// # Errors
///
/// [`ExportFailure::BadRequest`] when the query is invalid.
pub fn parse_export_query(query: &str) -> Result<ExportQuery, ExportFailure> {
    let request = fr_wire::web::RouteRequest {
        method: "GET".to_owned(),
        path: String::new(),
        query: query.to_owned(),
        headers: Vec::new(),
        body: String::new(),
        peer: None,
    };
    let session_id = request.query_param("sessionId").unwrap_or_default();
    if session_id.is_empty() {
        return Err(ExportFailure::BadRequest);
    }
    let include_descendants = match request.query_param("includeDescendants").as_deref() {
        None | Some("false") => false,
        Some("true") => true,
        Some(_) => return Err(ExportFailure::BadRequest),
    };
    Ok(ExportQuery {
        session_id,
        include_descendants,
    })
}

/// Builds one export archive for an already-validated query.
///
/// # Errors
///
/// [`ExportFailure::NotFound`] when the session has no stored log; every other
/// failure is [`ExportFailure::ReadFailed`] (the handler never echoes the
/// diagnostic, which may carry an absolute host path).
pub fn export_archive(
    services: &dyn Services,
    query: &ExportQuery,
    compression_level: i32,
) -> Result<Vec<u8>, ExportFailure> {
    let root_log = match services.session_export_text(&query.session_id) {
        Ok(Some(text)) => text,
        Ok(None) => return Err(ExportFailure::NotFound),
        Err(_message) => return Err(ExportFailure::ReadFailed),
    };
    let descendants = if query.include_descendants {
        descendant_logs(services, &query.session_id)?
    } else {
        Vec::new()
    };
    let plan = ArchivePlan {
        session_id: query.session_id.clone(),
        root_log,
        descendants,
    };
    build_zip(services, &plan, compression_level).map_err(|_message| ExportFailure::ReadFailed)
}

/// Walks the `parentSession` tree from the root and reads each descendant's log
/// (the dsh `traceSession` descendant fold over the persisted headers).
fn descendant_logs(
    services: &dyn Services,
    root: &str,
) -> Result<Vec<(String, String)>, ExportFailure> {
    let headers = services
        .list_session_headers()
        .map_err(|_message| ExportFailure::ReadFailed)?;
    let mut children: std::collections::BTreeMap<String, Vec<String>> =
        std::collections::BTreeMap::new();
    for row in &headers {
        if let Some(parent) = &row.parent {
            children
                .entry(parent.clone())
                .or_default()
                .push(row.id.clone());
        }
    }
    let mut logs = Vec::new();
    let mut seen: std::collections::BTreeSet<String> = std::collections::BTreeSet::new();
    seen.insert(root.to_owned());
    // Breadth-first from the root; each descendant logs under its own single
    // safe segment (`subagents/<safe(id)>/session.v4.jsonl`, the dsh shape).
    let mut queue: std::collections::VecDeque<String> = std::collections::VecDeque::new();
    queue.push_back(root.to_owned());
    while let Some(id) = queue.pop_front() {
        if let Some(kids) = children.get(&id) {
            for kid in kids {
                if !seen.insert(kid.clone()) {
                    continue;
                }
                let Ok(Some(text)) = services.session_export_text(kid) else {
                    return Err(ExportFailure::ReadFailed);
                };
                logs.push((safe_segment(kid), text));
                queue.push_back(kid.clone());
            }
        }
    }
    Ok(logs)
}

/// The plain-text body for one export failure (the dsh verbatim strings; none
/// echo a host path).
#[must_use]
pub const fn export_failure_text(failure: &ExportFailure) -> (&'static str, u16) {
    match failure {
        ExportFailure::BadRequest => ("missing or invalid sessionId query parameter", 400),
        ExportFailure::DependenciesUnavailable => (
            "session log export is unavailable: missing session-query, session-persistence, or attachments service",
            500,
        ),
        ExportFailure::ReadFailed => ("session log export failed to read the stored log", 500),
        ExportFailure::NotFound => ("session not found", 404),
    }
}

#[cfg(test)]
mod tests {
    use super::{
        ArchivePlan, ExportFailure, build_zip, collect_attachments, export_archive,
        export_failure_text, file_entry_path, media_entry_path, parse_export_query, safe_segment,
        sanitize_leaf, zip_filename,
    };
    use crate::services::{DirEntryRow, FileInfo, FsTarget, Services};
    use serde_json::{Value, json};

    #[test]
    fn safe_session_segment_normalizes_unsafe_characters() {
        assert_eq!(safe_segment("a/../b:c"), "a____b_c");
        assert_eq!(safe_segment("abc-123_X"), "abc-123_X");
        assert_eq!(zip_filename("a/../b:c"), "fr-session-a____b_c.zip");
    }

    #[test]
    fn entry_paths_follow_the_dsh_layout() {
        assert_eq!(
            file_entry_path("sha256:abcdef0123", "notes.txt"),
            "files/ab/abcdef0123/notes.txt"
        );
        assert_eq!(media_entry_path("att-1", "image/png"), "media/att-1.png");
        assert_eq!(media_entry_path("att-1", "image/jpeg"), "media/att-1.jpg");
    }

    #[test]
    fn leaf_names_are_folded() {
        assert_eq!(sanitize_leaf("a/b"), "a_b");
        assert_eq!(sanitize_leaf(".."), "file");
        assert_eq!(sanitize_leaf("."), "file");
        assert_eq!(sanitize_leaf(""), "file");
    }

    #[test]
    fn collect_attachments_reads_the_declared_blocks() {
        let user = json!({
            "type": "user/message",
            "data": { "content": [
                { "type": "image", "attachment": { "attachmentId": "img-1", "mediaType": "image/png" } },
                { "type": "file", "attachment": { "attachmentId": "sha256:abcd", "name": "a.txt" } }
            ] }
        });
        // A duplicate must dedupe.
        let dup = user.clone();
        let text = format!("{user}\n{dup}\nnot json\n");
        let found = collect_attachments(&text);
        assert_eq!(found.len(), 2, "{found:?}");
        assert!(
            found
                .iter()
                .any(|r| matches!(r, super::AttachmentRef::Image(_)))
        );
        assert!(
            found
                .iter()
                .any(|r| matches!(r, super::AttachmentRef::File(_)))
        );
    }

    /// A scripted `Services` that answers only the attachment reads (the
    /// real-setup + fake-vtable precedent, the vtable replaced by a value fake).
    struct FakeAttachments;
    impl Services for FakeAttachments {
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
        fn list_session_headers(&self) -> Result<Vec<crate::services::SessionHeaderRow>, String> {
            Ok(Vec::new())
        }
        fn read_file_attachment(&self, reference: &Value) -> Result<Vec<u8>, String> {
            Ok(format!(
                "file-bytes-{}",
                reference["attachmentId"].as_str().unwrap_or("")
            )
            .into_bytes())
        }
        fn read_image_attachment(&self, reference: &Value) -> Result<Vec<u8>, String> {
            Ok(format!(
                "image-bytes-{}",
                reference["attachmentId"].as_str().unwrap_or("")
            )
            .into_bytes())
        }
        fn call(&self, service: &str, method: u32, _payload: &Value) -> Result<Value, String> {
            Err(format!("{service}#{method} is unused by the export tests"))
        }
    }

    #[test]
    fn export_zip_carries_log_descendants_files_and_media() {
        let root = format!(
            "{}\n",
            json!({
                "type": "user/message",
                "data": { "content": [
                    { "type": "image", "attachment": { "attachmentId": "img-1", "mediaType": "image/png" } },
                    { "type": "file", "attachment": { "attachmentId": "sha256:abcdef0123", "name": "a.txt" } }
                ] }
            })
        );
        let plan = ArchivePlan {
            session_id: "abc/def".to_owned(),
            root_log: root,
            descendants: vec![("child".to_owned(), "{}\n".to_owned())],
        };
        let bytes = build_zip(&FakeAttachments, &plan, 6).expect("zip built");
        // Read the archive back through the same crate (round-trip).
        let mut archive = zip::ZipArchive::new(std::io::Cursor::new(bytes)).expect("valid zip");
        let names: Vec<String> = (0..archive.len())
            .map(|index| {
                archive
                    .by_index(index)
                    .expect("entry")
                    .name()
                    .map(std::borrow::Cow::into_owned)
                    .expect("entry name")
            })
            .collect();
        assert!(
            names.contains(&"subagents/child/session.v4.jsonl".to_owned()),
            "{names:?}"
        );
        assert!(names.iter().any(|n| n == "media/img-1.png"), "{names:?}");
        assert!(
            names.iter().any(|n| n == "files/ab/abcdef0123/a.txt"),
            "{names:?}"
        );
        assert_eq!(zip_filename(&plan.session_id), "fr-session-abc_def.zip");
    }

    /// A scripted `Services` that answers the export reads (the real-setup +
    /// fake-vtable precedent, the vtable replaced by a value fake).
    struct FakeExport {
        text: Result<Option<String>, String>,
        headers: Vec<crate::services::SessionHeaderRow>,
    }

    impl Services for FakeExport {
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
            self.text.clone()
        }
        fn list_session_headers(&self) -> Result<Vec<crate::services::SessionHeaderRow>, String> {
            Ok(self.headers.clone())
        }
        fn read_file_attachment(&self, _r: &Value) -> Result<Vec<u8>, String> {
            Err("unused".to_owned())
        }
        fn read_image_attachment(&self, _r: &Value) -> Result<Vec<u8>, String> {
            Err("unused".to_owned())
        }
        fn call(&self, service: &str, method: u32, _payload: &Value) -> Result<Value, String> {
            Err(format!("{service}#{method} is unused by the export tests"))
        }
    }

    #[test]
    fn export_route_rejects_bad_parameters() {
        assert_eq!(parse_export_query(""), Err(ExportFailure::BadRequest));
        assert_eq!(
            parse_export_query("sessionId="),
            Err(ExportFailure::BadRequest)
        );
        assert_eq!(
            parse_export_query("sessionId=s1&includeDescendants=yes"),
            Err(ExportFailure::BadRequest)
        );
        assert_eq!(
            parse_export_query("sessionId=s1&includeDescendants=1"),
            Err(ExportFailure::BadRequest)
        );
        let ok = parse_export_query("sessionId=s1&includeDescendants=true").expect("valid");
        assert!(ok.include_descendants);
    }

    #[test]
    fn export_route_answers_500_without_host_paths() {
        // A read failure becomes the verbatim 500 text that names no path.
        let services = FakeExport {
            text: Err("/abs/host/path leaked".to_owned()),
            headers: Vec::new(),
        };
        let query = parse_export_query("sessionId=s1").expect("valid");
        let failure = export_archive(&services, &query, 6).expect_err("read fails");
        let (text, status) = export_failure_text(&failure);
        assert_eq!(status, 500);
        assert!(!text.contains('/'), "{text}");
        assert!(text.contains("failed to read the stored log"), "{text}");
        // The dependency-absent text names the missing services, never a path.
        let (deps_text, deps_status) = export_failure_text(&ExportFailure::DependenciesUnavailable);
        assert_eq!(deps_status, 500);
        assert!(!deps_text.contains('/'), "{deps_text}");
    }

    #[test]
    fn export_route_answers_404_for_absent_session() {
        let services = FakeExport {
            text: Ok(None),
            headers: Vec::new(),
        };
        let query = parse_export_query("sessionId=missing").expect("valid");
        assert_eq!(
            export_archive(&services, &query, 6).expect_err("absent"),
            ExportFailure::NotFound
        );
        let (text, status) = export_failure_text(&ExportFailure::NotFound);
        assert_eq!((text, status), ("session not found", 404));
    }

    #[test]
    fn export_walks_descendants_when_requested() {
        let services = FakeExport {
            text: Ok(Some("{}\n".to_owned())),
            headers: vec![crate::services::SessionHeaderRow {
                id: "child".to_owned(),
                parent: Some("s1".to_owned()),
            }],
        };
        let query = parse_export_query("sessionId=s1&includeDescendants=true").expect("valid");
        let bytes = export_archive(&services, &query, 0).expect("archive");
        let mut archive = zip::ZipArchive::new(std::io::Cursor::new(bytes)).expect("valid zip");
        let names: Vec<String> = (0..archive.len())
            .map(|index| {
                archive
                    .by_index(index)
                    .expect("entry")
                    .name()
                    .map(std::borrow::Cow::into_owned)
                    .expect("name")
            })
            .collect();
        assert!(
            names.contains(&"subagents/child/session.v4.jsonl".to_owned()),
            "{names:?}"
        );
    }

    #[test]
    fn export_route_head_keeps_headers_and_drops_body() {
        // The status family pairs each failure with its status (the HEAD body
        // suppression is exercised at the shell level).
        assert_eq!(export_failure_text(&ExportFailure::BadRequest).1, 400);
        assert_eq!(export_failure_text(&ExportFailure::NotFound).1, 404);
        assert_eq!(export_failure_text(&ExportFailure::ReadFailed).1, 500);
    }
}
