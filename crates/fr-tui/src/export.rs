//! Session-log export layout and attachment collection (dsh
//! `session-log-export` `archive.ts`).
//!
//! The export is a directory whose entry paths mirror the dsh ZIP exactly,
//! so an operator can compare one archive against the other without a
//! reader: the root log at [`SESSION_LOG_FILENAME`], each subagent
//! descendant under `subagents/<id>/`, each referenced image under
//! `media/<attachmentId>.<ext>`, and each referenced file under
//! `files/<prefix>/<digest>/<name>`.
//!
//! Everything here is pure: the log text and the durable references arrive
//! as plain strings, and the path derivations are total functions over
//! untrusted input. The wire orchestration (reading logs, images, and
//! files) lives in the shell next to the other service calls.

use std::collections::BTreeMap;

use fr_wire::{FileAttachmentRef, ImageAttachmentRef, ImageMediaType};

/// The canonical base filename of one exported session log (the v4
/// generation name; the persistence owner's `session_format_log_filename`
/// for the current format version).
pub const SESSION_LOG_FILENAME: &str = "session.v4.jsonl";

/// The archive subdirectory holding descendant logs.
pub const SUBAGENTS_DIR: &str = "subagents";

/// The archive subdirectory holding referenced images.
pub const MEDIA_DIR: &str = "media";

/// The archive subdirectory holding referenced files.
pub const FILES_DIR: &str = "files";

/// Distinct attachment references one exported log set names.
///
/// Images dedupe by attachment id and files by the `(id, name)` pair, so a
/// shared object lands once no matter how many logs reference it.
#[derive(Debug, Default)]
pub struct CollectedAttachments {
    /// Distinct images, ordered by attachment id.
    pub images: BTreeMap<String, ImageAttachmentRef>,
    /// Distinct files, ordered by `(attachment id, display name)`.
    pub files: BTreeMap<(String, String), FileAttachmentRef>,
}

/// Collects the attachment references one stored log text names.
///
/// Only declared first-party content carriers are scanned (the event types
/// whose shape names a content array or a settled stream). A line that is
/// not a JSON object is skipped: it cannot reference an attachment, and the
/// log text itself is exported verbatim regardless.
pub fn collect_attachments(text: &str, into: &mut CollectedAttachments) {
    for line in text.lines() {
        if line.is_empty() {
            continue;
        }
        let Ok(event) = serde_json::from_str::<serde_json::Value>(line) else {
            continue;
        };
        collect_event(&event, into);
    }
}

/// One archive path for a referenced image (the dsh `mediaEntryPath`).
///
/// The id is kept verbatim so the log's reference maps back to the entry
/// without a manifest; the extension comes from the verified media type.
#[must_use]
pub fn media_entry_path(reference: &ImageAttachmentRef) -> String {
    let extension = match reference.media_type {
        ImageMediaType::Png => "png",
        ImageMediaType::Jpeg => "jpg",
        ImageMediaType::Webp => "webp",
        ImageMediaType::Gif => "gif",
    };
    format!(
        "{MEDIA_DIR}/{}.{extension}",
        reference.attachment_id.as_str()
    )
}

/// One archive path for a referenced file (the dsh `fileEntryPath`).
///
/// The digest is the reference's `sha256:` suffix; the leaf name is cleaned
/// for an archive entry, so a stored name can never introduce a separator,
/// a control character, or a dot segment.
#[must_use]
pub fn file_entry_path(reference: &FileAttachmentRef) -> String {
    let digest = reference
        .attachment_id
        .as_str()
        .strip_prefix("sha256:")
        .unwrap_or_else(|| reference.attachment_id.as_str());
    // A malformed digest never reaches a write: the read selector refuses
    // the reference first. The path stays separator-free anyway so the
    // derivation itself can never walk out of the archive.
    let safe_digest: String = digest
        .chars()
        .map(|character| {
            if character.is_ascii_alphanumeric() {
                character
            } else {
                '_'
            }
        })
        .collect();
    let prefix = safe_digest.get(..2).unwrap_or(&safe_digest);
    format!(
        "{FILES_DIR}/{prefix}/{safe_digest}/{}",
        file_leaf_for_export(&reference.name)
    )
}

/// One filesystem-safe path segment from an untrusted session id.
///
/// The rule is the dsh `safeSessionIdSegment`: every character outside
/// `[A-Za-z0-9_-]` becomes `_`, so `../` and separator characters cannot
/// shape the export path.
#[must_use]
pub fn export_path_segment(id: &str) -> String {
    id.chars()
        .map(|character| {
            if character.is_ascii_alphanumeric() || character == '_' || character == '-' {
                character
            } else {
                '_'
            }
        })
        .collect()
}

/// Cleans one stored file name into an archive leaf (the dsh
/// `fileEntryPath` name rule): separators and control characters become
/// `_`, and an empty, `.`, or `..` name becomes `file`.
#[must_use]
pub fn file_leaf_for_export(name: &str) -> String {
    let clean: String = name
        .chars()
        .map(|character| {
            if matches!(character, '\\' | '/' | '\u{7f}') || character.is_control() {
                '_'
            } else {
                character
            }
        })
        .collect();
    if clean.is_empty() || clean == "." || clean == ".." {
        "file".to_owned()
    } else {
        clean
    }
}

/// Walks one event object's declared content carriers.
fn collect_event(event: &serde_json::Value, into: &mut CollectedAttachments) {
    let Some(event) = event.as_object() else {
        return;
    };
    let Some(kind) = event.get("type").and_then(serde_json::Value::as_str) else {
        return;
    };
    let Some(data) = event.get("data").and_then(serde_json::Value::as_object) else {
        return;
    };
    match kind {
        // The data IS the message object (no wrapper) for these two.
        "user/message" | "tool/ptc-dispatch" => {
            collect_content(data.get("content"), into);
        }
        "system/message" | "developer/message" | "tool/result" | "team/message/queued" => {
            collect_message_content(data.get("message"), into);
        }
        "agent/inbox/spliced" => {
            if let Some(messages) = data.get("inserted").and_then(serde_json::Value::as_array) {
                for message in messages {
                    collect_message_content(Some(message), into);
                }
            }
        }
        "compaction/summary" => {
            collect_content(data.get("summary"), into);
            collect_content(data.get("rawOutput"), into);
        }
        "assistant/message" => {
            collect_message_content(data.get("message"), into);
            collect_stream_blocks(data.get("stream"), into);
        }
        "assistant/attempt" => {
            collect_stream_blocks(data.get("stream"), into);
        }
        _ => {}
    }
}

/// Collects the attachment blocks of one message object's content array.
fn collect_message_content(message: Option<&serde_json::Value>, into: &mut CollectedAttachments) {
    let content = message
        .and_then(serde_json::Value::as_object)
        .and_then(|message| message.get("content"));
    collect_content(content, into);
}

/// Collects the attachment blocks of one content array.
fn collect_content(content: Option<&serde_json::Value>, into: &mut CollectedAttachments) {
    let Some(blocks) = content.and_then(serde_json::Value::as_array) else {
        return;
    };
    for block in blocks {
        collect_block(block, into);
    }
}

/// Collects the settled blocks a compact stream records as `block-end`
/// chunks (an assistant settlement's stream is where an attachment block
/// survives when the message content was compacted).
fn collect_stream_blocks(stream: Option<&serde_json::Value>, into: &mut CollectedAttachments) {
    let Some(records) = stream.and_then(serde_json::Value::as_array) else {
        return;
    };
    for record in records {
        let Some(record) = record.as_object() else {
            continue;
        };
        if record.get("type").and_then(serde_json::Value::as_str) != Some("chunk") {
            continue;
        }
        let Some(chunk) = record.get("chunk").and_then(serde_json::Value::as_object) else {
            continue;
        };
        if chunk.get("type").and_then(serde_json::Value::as_str) != Some("block-end") {
            continue;
        }
        if let Some(block) = chunk.get("block") {
            collect_block(block, into);
        }
    }
}

/// Records one declared attachment block (`image` or `file`).
///
/// A block whose attachment fails to decode contributes nothing: the log
/// text is still exported verbatim, and an undecodable reference names no
/// object to collect.
fn collect_block(block: &serde_json::Value, into: &mut CollectedAttachments) {
    let Some(block) = block.as_object() else {
        return;
    };
    let Some(attachment) = block.get("attachment") else {
        return;
    };
    match block.get("type").and_then(serde_json::Value::as_str) {
        Some("image") => {
            if let Ok(reference) = serde_json::from_value::<ImageAttachmentRef>(attachment.clone())
            {
                into.images
                    .insert(reference.attachment_id.as_str().to_owned(), reference);
            }
        }
        Some("file") => {
            if let Ok(reference) = serde_json::from_value::<FileAttachmentRef>(attachment.clone()) {
                into.files.insert(
                    (
                        reference.attachment_id.as_str().to_owned(),
                        reference.name.clone(),
                    ),
                    reference,
                );
            }
        }
        _ => {}
    }
}

#[cfg(test)]
mod tests {
    use super::{
        CollectedAttachments, SESSION_LOG_FILENAME, collect_attachments, export_path_segment,
        file_entry_path, file_leaf_for_export, media_entry_path,
    };
    use fr_wire::ids::AttachmentId;
    use fr_wire::{FileAttachmentRef, ImageAttachmentRef, ImageMediaType};
    use serde_json::json;

    fn image_ref() -> ImageAttachmentRef {
        ImageAttachmentRef {
            attachment_id: AttachmentId::new("sha256:aa11"),
            media_type: ImageMediaType::Png,
            bytes: 3,
            width: 1,
            height: 1,
            name: None,
            original_dimensions: None,
        }
    }

    fn file_ref(name: &str) -> FileAttachmentRef {
        FileAttachmentRef {
            attachment_id: AttachmentId::new(format!("sha256:{}", "ab".repeat(32))),
            name: name.to_owned(),
            bytes: 7,
        }
    }

    #[test]
    fn the_log_filename_matches_the_current_generation() {
        assert_eq!(SESSION_LOG_FILENAME, "session.v4.jsonl");
    }

    /// The media path keeps the content-addressed id verbatim and picks the
    /// extension from the verified media type (the dsh `mediaEntryPath`).
    #[test]
    fn media_paths_are_content_addressed_by_extension() {
        let mut reference = image_ref();
        assert_eq!(media_entry_path(&reference), "media/sha256:aa11.png");
        reference.media_type = ImageMediaType::Jpeg;
        assert_eq!(media_entry_path(&reference), "media/sha256:aa11.jpg");
        reference.media_type = ImageMediaType::Webp;
        assert_eq!(media_entry_path(&reference), "media/sha256:aa11.webp");
        reference.media_type = ImageMediaType::Gif;
        assert_eq!(media_entry_path(&reference), "media/sha256:aa11.gif");
    }

    /// The file path carries the two-character prefix, the digest, and the
    /// cleaned leaf (the dsh `fileEntryPath`).
    #[test]
    fn file_paths_carry_the_digest_prefix_and_leaf() {
        let digest = "ab".repeat(32);
        assert_eq!(
            file_entry_path(&file_ref("notes.txt")),
            format!("files/ab/{digest}/notes.txt")
        );
        // The stored name is cleaned on the way into the archive path: a
        // name that survived storage with a separator still cannot deepen
        // the entry.
        let hostile = file_ref("../../etc/passwd");
        let path = file_entry_path(&hostile);
        assert!(
            path.starts_with(&format!("files/ab/{digest}/")),
            "the entry stays under its digest: {path}"
        );
        assert!(
            path.ends_with("/.._.._etc_passwd"),
            "the separators are neutralized in the entry path: {path}"
        );
    }

    /// A stored name can never shape a deeper path: separators and control
    /// characters become `_`, and dot segments collapse to `file`.
    #[test]
    fn file_leaves_neutralize_separators_and_dot_segments() {
        assert_eq!(file_leaf_for_export("../../etc/passwd"), ".._.._etc_passwd");
        assert_eq!(file_leaf_for_export("a/b\\c"), "a_b_c");
        assert_eq!(file_leaf_for_export("tab\there"), "tab_here");
        assert_eq!(file_leaf_for_export(""), "file");
        assert_eq!(file_leaf_for_export("."), "file");
        assert_eq!(file_leaf_for_export(".."), "file");
        assert_eq!(file_leaf_for_export("report.md"), "report.md");
    }

    /// A malformed digest cannot walk out of the archive: the path
    /// derivation is total and separator-free even for a hostile id (the
    /// read selector refuses such a reference before any write).
    #[test]
    fn a_hostile_digest_stays_inside_the_archive() {
        let reference = FileAttachmentRef {
            attachment_id: AttachmentId::new("sha256:../../escape"),
            name: "x.bin".to_owned(),
            bytes: 1,
        };
        let path = file_entry_path(&reference);
        assert!(path.starts_with("files/"), "{path}");
        assert!(!path.contains(".."), "{path}");
    }

    /// Session ids are neutralized to one segment (the dsh
    /// `safeSessionIdSegment`).
    #[test]
    fn export_segments_neutralize_untrusted_ids() {
        assert_eq!(export_path_segment("s-export"), "s-export");
        assert_eq!(export_path_segment("../../etc/passwd"), "______etc_passwd");
        assert_eq!(export_path_segment("a/b\\c"), "a_b_c");
        assert_eq!(export_path_segment(""), "");
    }

    /// References are collected from every declared carrier and deduped:
    /// one shared image named by two logs lands once.
    #[test]
    fn collection_walks_declared_carriers_and_dedupes() {
        let image = || {
            json!({
                "type": "image",
                "attachment": {
                    "attachmentId": "sha256:aa11",
                    "mediaType": "image/png",
                    "bytes": 3,
                    "width": 1,
                    "height": 1,
                },
            })
        };
        let file = || {
            json!({
                "type": "file",
                "attachment": {
                    "attachmentId": format!("sha256:{}", "ab".repeat(32)),
                    "name": "notes.txt",
                    "bytes": 7,
                },
            })
        };
        let user = json!({
            "type": "user/message",
            "seq": 1,
            "data": { "content": [image(), file()] },
        });
        let tool_result = json!({
            "type": "tool/result",
            "seq": 2,
            "data": { "message": { "content": [file()] } },
        });
        let spliced = json!({
            "type": "agent/inbox/spliced",
            "seq": 3,
            "data": { "inserted": [{ "content": [image()] }] },
        });
        let assistant = json!({
            "type": "assistant/message",
            "seq": 4,
            "data": {
                "message": { "content": [] },
                "stream": [{
                    "type": "chunk",
                    "time": 1,
                    "chunk": { "type": "block-end", "index": 0, "block": file() },
                }],
            },
        });
        let text = format!(
            "{}\n{}\n{}\n{}\nnot json\n",
            serde_json::to_string(&user).expect("json"),
            serde_json::to_string(&tool_result).expect("json"),
            serde_json::to_string(&spliced).expect("json"),
            serde_json::to_string(&assistant).expect("json"),
        );
        let mut collected = CollectedAttachments::default();
        collect_attachments(&text, &mut collected);
        assert_eq!(collected.images.len(), 1, "the shared image lands once");
        assert_eq!(collected.files.len(), 1, "the shared file lands once");
        assert_eq!(
            collected.images["sha256:aa11"].attachment_id.as_str(),
            "sha256:aa11"
        );

        // The file key is `(digest, name)`, not the name alone: two distinct
        // objects that share a display name are two entries, so one archive
        // can never silently drop a file.
        let other = json!({
            "type": "file",
            "attachment": {
                "attachmentId": format!("sha256:{}", "cd".repeat(32)),
                "name": "notes.txt",
                "bytes": 9,
            },
        });
        let second = json!({
            "type": "user/message",
            "seq": 5,
            "data": { "content": [other] },
        });
        collect_attachments(
            &serde_json::to_string(&second).expect("json"),
            &mut collected,
        );
        assert_eq!(
            collected.files.len(),
            2,
            "a shared name does not merge two distinct objects"
        );
    }

    /// Undeclared carriers stay opaque: a `tool/call` argument object that
    /// happens to embed an image block references nothing.
    #[test]
    fn undeclared_events_never_contribute_references() {
        let call = json!({
            "type": "tool/call",
            "seq": 1,
            "data": {
                "arguments": "{\"content\":[{\"type\":\"image\",\"attachment\":{\"attachmentId\":\"sha256:aa11\",\"mediaType\":\"image/png\",\"bytes\":1,\"width\":1,\"height\":1}}]}",
            },
        });
        let mut collected = CollectedAttachments::default();
        collect_attachments(&serde_json::to_string(&call).expect("json"), &mut collected);
        assert!(collected.images.is_empty());
        assert!(collected.files.is_empty());
    }
}
