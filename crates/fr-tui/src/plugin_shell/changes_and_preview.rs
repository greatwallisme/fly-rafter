use super::{
    HostLink, current_epoch_ms, listed_title, observe_session_via_persistence, relative_age,
};
use crate::model::InfoPanel;
use crate::model::Level;
use crate::model::Model;
use crate::picker::Picker;
use crate::picker::PickerKind;
use crate::picker::PickerRow;
use crate::picker::TreeMeta;
use fr_wire::event::SessionEventData;
use serde_json::Value;
use serde_json::json;
use std::io::Write as _;
use std::path::Path;

/// Extracts an `fs` body error (`{error:{code,message,name}}`) from a
/// successful wire reply. The fs face reports domain failures in-band, so
/// treating `{error}` as an empty result would lie to the operator.
pub(super) fn fs_reply_error(value: &Value) -> Option<String> {
    let error = value.get("error")?;
    let code = error
        .get("code")
        .and_then(Value::as_str)
        .unwrap_or("fs-error");
    let message = error.get("message").and_then(Value::as_str).unwrap_or("");
    Some(if message.is_empty() {
        code.to_owned()
    } else {
        format!("{code}: {message}")
    })
}

/// Resolves one display path through the `fs` face (the execution-world
/// target the file reads consume).
pub(super) fn resolve_fs_target(link: &HostLink, cwd: &str, path: &str) -> Result<Value, String> {
    use fr_wire::services::fs;
    let reply = link.require(
        fs::SERVICE_NAME,
        fs::METHOD_RESOLVE,
        &json!({ "path": path, "cwd": cwd }).to_string().into_bytes(),
    )?;
    let value: Value =
        serde_json::from_slice(&reply).map_err(|error| format!("fs resolve decode: {error}"))?;
    if let Some(error) = fs_reply_error(&value) {
        return Err(format!("fs resolve failed: {error}"));
    }
    value
        .get("target")
        .cloned()
        .ok_or_else(|| format!("fs resolve answered no target for \"{path}\""))
}

/// Opens the file browser at one directory for `/files` or `/attach`
/// (both start at the workspace root). Directory rows navigate; file rows
/// either open the read-only preview or attach the file's `@` mention.
#[expect(
    clippy::too_many_lines,
    reason = "one ordered pass builds the directory rows, parent row and navigation title"
)]
pub(super) fn open_files_picker(
    link: &HostLink,
    model: &mut Model,
    path: &str,
    kind: PickerKind,
) -> Result<(), String> {
    use fr_wire::services::fs;
    const PICKER_ENTRIES: usize = 500;
    let target = resolve_fs_target(link, &model.cwd, path)?;
    let display = target
        .get("display_path")
        .and_then(Value::as_str)
        .unwrap_or(path)
        .to_owned();
    let reply = link.require(
        fs::SERVICE_NAME,
        fs::METHOD_LIST_DIR,
        &json!({ "target": target }).to_string().into_bytes(),
    )?;
    let value: Value =
        serde_json::from_slice(&reply).map_err(|error| format!("fs list decode: {error}"))?;
    if let Some(error) = fs_reply_error(&value) {
        return Err(format!("fs list failed: {error}"));
    }
    let entries = value
        .get("entries")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    let mut rows = Vec::new();
    let at_workspace_root =
        display == "." || display == model.cwd || display == model.cwd.trim_end_matches('/');
    let has_parent = !at_workspace_root && display != "/";
    if has_parent {
        let parent = Path::new(&display)
            .parent()
            .map_or_else(String::new, |parent| parent.to_string_lossy().into_owned());
        let parent = if parent.is_empty() {
            "."
        } else {
            parent.as_str()
        };
        rows.push(PickerRow::new(
            format!("d:{parent}"),
            "../",
            "parent directory",
        ));
    }
    let total = entries.len();
    for entry in entries.into_iter().take(PICKER_ENTRIES) {
        let Some(name) = entry.get("name").and_then(Value::as_str) else {
            continue;
        };
        let Some(entry_path) = entry
            .pointer("/target/display_path")
            .and_then(Value::as_str)
        else {
            continue;
        };
        let is_directory = entry
            .get("kind")
            .and_then(Value::as_str)
            .is_some_and(|kind| kind.eq_ignore_ascii_case("directory"));
        if is_directory {
            rows.push(PickerRow::new(
                format!("d:{entry_path}"),
                format!("{name}/"),
                "directory",
            ));
        } else {
            rows.push(PickerRow::new(
                format!("f:{entry_path}"),
                name.to_owned(),
                "file",
            ));
        }
    }
    if rows.is_empty() {
        rows.push(
            PickerRow::new("d:__empty__", "(empty directory)", "no entries to browse").disabled(),
        );
    }
    if total > PICKER_ENTRIES {
        let narrow = if kind == PickerKind::Attach {
            "/attach <path>"
        } else {
            "/files <path>"
        };
        rows.push(
            PickerRow::new(
                "d:__truncated__",
                format!("({} more entries not shown)", total - PICKER_ENTRIES),
                format!("use {narrow} to narrow the directory"),
            )
            .disabled(),
        );
    }
    let purpose = if kind == PickerKind::Attach {
        "Attach a file"
    } else {
        "Files"
    };
    let title = if at_workspace_root {
        let leaf = model
            .cwd
            .trim_end_matches('/')
            .rsplit('/')
            .next()
            .filter(|leaf| !leaf.is_empty())
            .unwrap_or("workspace");
        format!("{purpose} · {leaf}")
    } else {
        format!("{purpose} · {display}")
    };
    let mut picker = Picker::new(kind, title, rows);
    // Entering a subdirectory keeps `../` available at the top, but the
    // cursor starts on the first child: opening a directory should not
    // put "go back" under the operator's Enter finger.
    if has_parent && picker.rows.len() > 1 {
        picker.move_down();
    }
    model.open_picker(picker);
    Ok(())
}

/// Runs one `/files` command: list a directory or open a text preview.
pub(super) fn run_files_command(
    link: &HostLink,
    model: &mut Model,
    args: &[String],
) -> Result<Option<String>, String> {
    match args {
        [] => list_directory(link, model, ".").map(Some),
        [verb, rest @ ..] if verb == "read" => {
            if rest.is_empty() {
                return Err("/files read needs a path.".to_owned());
            }
            read_file_preview(link, model, &rest.join(" ")).map(|()| None)
        }
        _ => list_directory(link, model, &args.join(" ")).map(Some),
    }
}

/// Lists one directory's direct children as a notice.
pub(super) fn list_directory(link: &HostLink, model: &Model, path: &str) -> Result<String, String> {
    use fr_wire::services::fs;
    let target = resolve_fs_target(link, &model.cwd, path)?;
    let display = target
        .get("display_path")
        .and_then(Value::as_str)
        .unwrap_or(path);
    let reply = link.require(
        fs::SERVICE_NAME,
        fs::METHOD_LIST_DIR,
        &json!({ "target": target }).to_string().into_bytes(),
    )?;
    let value: Value =
        serde_json::from_slice(&reply).map_err(|error| format!("fs list decode: {error}"))?;
    if let Some(error) = fs_reply_error(&value) {
        return Err(format!("fs list failed: {error}"));
    }
    let entries = value
        .get("entries")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    let mut lines = vec![format!("{display}:")];
    if entries.is_empty() {
        lines.push("  (empty)".to_owned());
    }
    for entry in entries {
        let name = entry
            .get("name")
            .and_then(Value::as_str)
            .map(str::to_owned)
            .or_else(|| {
                entry
                    .pointer("/target/display_path")
                    .and_then(Value::as_str)
                    .map(|path| {
                        path.trim_end_matches('/')
                            .rsplit('/')
                            .next()
                            .unwrap_or(path)
                            .to_owned()
                    })
            });
        let Some(name) = name else {
            continue;
        };
        let is_directory = entry
            .get("kind")
            .and_then(Value::as_str)
            .is_some_and(|kind| kind.eq_ignore_ascii_case("directory"));
        if is_directory {
            lines.push(format!("  d/ {name}/"));
        } else {
            lines.push(format!("  f  {name}"));
        }
    }
    lines.push(
        "Use /files to browse this directory, or /files read <path> to preview directly."
            .to_owned(),
    );
    Ok(lines.join("\n"))
}

/// Reads one text file into the read-only preview overlay.
pub(super) fn read_file_preview(
    link: &HostLink,
    model: &mut Model,
    path: &str,
) -> Result<(), String> {
    use fr_wire::services::fs;
    let target = resolve_fs_target(link, &model.cwd, path)?;
    let display = target
        .get("display_path")
        .and_then(Value::as_str)
        .unwrap_or(path)
        .to_owned();
    let reply = link.require(
        fs::SERVICE_NAME,
        fs::METHOD_READ_TEXT,
        &json!({ "target": target }).to_string().into_bytes(),
    )?;
    let value: Value =
        serde_json::from_slice(&reply).map_err(|error| format!("fs read decode: {error}"))?;
    if let Some(error) = fs_reply_error(&value) {
        return Err(format!("fs read failed: {error}"));
    }
    let text = value
        .get("text")
        .and_then(Value::as_str)
        .ok_or_else(|| format!("fs read answered no text for \"{path}\""))?;
    let mut lines: Vec<String> = text.lines().map(str::to_owned).collect();
    if lines.is_empty() {
        lines.push("(empty file)".to_owned());
    }
    let start = lines.len().saturating_sub(2_000);
    let lines = lines.split_off(start);
    model.preview_search = None;
    model.file_preview = Some(crate::model::FilePreview {
        path: display,
        lines,
        scroll: 0,
    });
    Ok(())
}

/// Opens the latest turn's changed-file summary (`/changes`).
pub(super) fn run_changes(
    link: &HostLink,
    model: &mut Model,
    args: &[String],
) -> Result<(), String> {
    match args {
        [] => show_changes_summary(link, model),
        [index] => {
            let index = index
                .parse::<usize>()
                .map_err(|_error| "/changes index must be a non-negative integer.".to_owned())?;
            show_changes_diff(link, model, &index.to_string())
        }
        _ => Err("/changes takes at most one file index.".to_owned()),
    }
}

/// Reads the current marker's summary and opens the file picker.
pub(super) fn show_changes_summary(link: &HostLink, model: &mut Model) -> Result<(), String> {
    use fr_wire::services::workspace_changes;
    let Some(marker) = model.changes else {
        model.notice(
            "No workspace changes recorded in this session.".to_owned(),
            Level::Info,
        );
        return Ok(());
    };
    let reply = link.require(
        workspace_changes::SERVICE_NAME,
        workspace_changes::METHOD_SUMMARY,
        &json!({ "sessionId": model.session_id, "seq": marker.seq })
            .to_string()
            .into_bytes(),
    )?;
    let value: Value = serde_json::from_slice(&reply)
        .map_err(|error| format!("workspace changes decode failed: {error}"))?;
    let Some(summary) = value.get("summary") else {
        model.notice(
            "No workspace changes are recorded for the latest turn.".to_owned(),
            Level::Info,
        );
        return Ok(());
    };
    let files = summary
        .get("files")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    let mut lines = vec![
        format!(
            "turn {} · {} file(s) · +{} / -{}",
            summary.get("turn").and_then(Value::as_u64).unwrap_or(0),
            summary.get("total").and_then(Value::as_u64).unwrap_or(0),
            summary.get("added").and_then(Value::as_u64).unwrap_or(0),
            summary.get("deleted").and_then(Value::as_u64).unwrap_or(0)
        ),
        "Choose a file to view its diff.".to_owned(),
    ];
    let mut rows = Vec::with_capacity(files.len());
    for (index, file) in files.iter().enumerate() {
        let display = file
            .get("display")
            .and_then(Value::as_str)
            .unwrap_or("?")
            .to_owned();
        let added = file.get("added").and_then(Value::as_u64).unwrap_or(0);
        let deleted = file.get("deleted").and_then(Value::as_u64).unwrap_or(0);
        lines.push(format!("{display} · +{added} / -{deleted}"));
        rows.push(PickerRow::new(
            index.to_string(),
            display,
            format!("+{added} / -{deleted}"),
        ));
    }
    model.preview_search = None;
    model.info_panel = Some(InfoPanel {
        title: "Workspace changes".to_owned(),
        lines,
        scroll: 0,
    });
    if !rows.is_empty() {
        model.open_picker(Picker::new(PickerKind::Changes, "Changed files", rows));
    }
    Ok(())
}

/// Reads one changed file's diff and renders it in the info overlay.
pub(super) fn show_changes_diff(
    link: &HostLink,
    model: &mut Model,
    index: &str,
) -> Result<(), String> {
    use fr_wire::services::workspace_changes;
    let Some(marker) = model.changes else {
        model.notice(
            "No workspace changes recorded in this session.".to_owned(),
            Level::Info,
        );
        return Ok(());
    };
    let index = index
        .parse::<usize>()
        .map_err(|_error| "workspace change index must be a non-negative integer".to_owned())?;
    let reply = link.require(
        workspace_changes::SERVICE_NAME,
        workspace_changes::METHOD_DIFF,
        &json!({ "sessionId": model.session_id, "seq": marker.seq, "index": index })
            .to_string()
            .into_bytes(),
    )?;
    let value: Value = serde_json::from_slice(&reply)
        .map_err(|error| format!("workspace diff decode failed: {error}"))?;
    let Some(diff) = value.get("diff") else {
        model.notice(
            "That changed file has no comparison.".to_owned(),
            Level::Info,
        );
        return Ok(());
    };
    let title = diff
        .get("display")
        .and_then(Value::as_str)
        .unwrap_or("diff")
        .to_owned();
    let mut lines = Vec::new();
    match diff.get("kind").and_then(Value::as_str).unwrap_or("") {
        "text" => {
            if diff.get("coarse").and_then(Value::as_bool) == Some(true) {
                lines.push("(whole-file replacement)".to_owned());
            }
            for hunk in diff
                .get("hunks")
                .and_then(Value::as_array)
                .into_iter()
                .flatten()
            {
                lines.push(format!(
                    "@@ -{},{} +{},{} @@",
                    hunk.get("oldStart").and_then(Value::as_u64).unwrap_or(0),
                    hunk.get("oldLines").and_then(Value::as_u64).unwrap_or(0),
                    hunk.get("newStart").and_then(Value::as_u64).unwrap_or(0),
                    hunk.get("newLines").and_then(Value::as_u64).unwrap_or(0)
                ));
                for line in hunk
                    .get("lines")
                    .and_then(Value::as_array)
                    .into_iter()
                    .flatten()
                {
                    if let Some(line) = line.as_str() {
                        lines.push(line.to_owned());
                    }
                }
            }
        }
        "binary" => lines.push("Binary file; no line diff.".to_owned()),
        "oversized" => lines.push("File exceeds the diff size cap.".to_owned()),
        _ => lines.push("No comparison is available.".to_owned()),
    }
    model.preview_search = None;
    model.info_panel = Some(InfoPanel {
        title: format!("Diff · {title}"),
        lines,
        scroll: 0,
    });
    Ok(())
}

/// Encodes bytes as standard base64 (used for the OSC 52 clipboard fallback).
pub(super) fn base64_encode(bytes: &[u8]) -> String {
    const TABLE: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(bytes.len().div_ceil(3) * 4);
    for chunk in bytes.chunks(3) {
        let first = chunk[0];
        let second = chunk.get(1).copied().unwrap_or(0);
        let third = chunk.get(2).copied().unwrap_or(0);
        out.push(char::from(TABLE[usize::from(first >> 2)]));
        out.push(char::from(
            TABLE[usize::from((first & 0x03) << 4 | second >> 4)],
        ));
        if chunk.len() > 1 {
            out.push(char::from(
                TABLE[usize::from((second & 0x0f) << 2 | third >> 6)],
            ));
        } else {
            out.push('=');
        }
        if chunk.len() > 2 {
            out.push(char::from(TABLE[usize::from(third & 0x3f)]));
        } else {
            out.push('=');
        }
    }
    out
}

/// Copies text through the first available system clipboard command, falling
/// back to the OSC 52 terminal sequence.
pub(super) fn copy_text<W: std::io::Write>(out: &mut W, text: &str) -> Result<(), String> {
    use std::process::{Command, Stdio};
    for (program, args) in [
        ("wl-copy", &[][..]),
        ("xclip", &["-selection", "clipboard"][..]),
        ("pbcopy", &[][..]),
    ] {
        let Ok(mut child) = Command::new(program)
            .args(args)
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
        else {
            continue;
        };
        if let Some(mut stdin) = child.stdin.take() {
            let _ = stdin.write_all(text.as_bytes());
        }
        if child.wait().is_ok_and(|status| status.success()) {
            return Ok(());
        }
    }
    write!(out, "\x1b]52;c;{}\x07", base64_encode(text.as_bytes()))
        .map_err(|error| format!("clipboard write failed: {error}"))?;
    out.flush()
        .map_err(|error| format!("clipboard flush failed: {error}"))
}

/// Reads a raster image from the system clipboard (best effort across
/// wl-paste/xclip/pngpaste), stores it as a temp PNG and inserts an `@path`
/// mention at the composer caret so the normal submission pipeline saves it
/// through the attachments service.
pub(super) fn paste_clipboard_image(
    _link: &HostLink,
    model: &mut Model,
) -> Result<std::path::PathBuf, String> {
    use std::process::{Command, Stdio};
    let mut bytes = Vec::new();
    for (program, args) in [
        ("wl-paste", &["--type", "image/png"][..]),
        (
            "xclip",
            &["-selection", "clipboard", "-t", "image/png", "-o"][..],
        ),
        ("pngpaste", &["-"][..]),
    ] {
        let Ok(output) = Command::new(program)
            .args(args)
            .stdin(Stdio::null())
            .stderr(Stdio::null())
            .output()
        else {
            continue;
        };
        if output.status.success() && !output.stdout.is_empty() {
            bytes = output.stdout;
            break;
        }
    }
    if bytes.is_empty() {
        return Err("No image in the system clipboard.".to_owned());
    }
    let path = std::env::temp_dir().join(format!("fr-clipboard-{}.png", uuid::Uuid::new_v4()));
    std::fs::write(&path, &bytes)
        .map_err(|error| format!("clipboard image write failed: {error}"))?;
    let mention = format!("@{}", path.display());
    let mut caret = model.caret.min(model.input.len());
    while caret > 0 && !model.input.is_char_boundary(caret) {
        caret -= 1;
    }
    let needs_space = caret > 0
        && !model.input[..caret]
            .chars()
            .next_back()
            .is_some_and(char::is_whitespace);
    let insert = if needs_space {
        format!(" {mention} ")
    } else {
        format!("{mention} ")
    };
    model.input.insert_str(caret, &insert);
    model.caret = caret + insert.len();
    model.preferred_visual_col = None;
    model.invalidate_completion();
    Ok(path)
}

/// Opens one child session in the read-only Ctrl+R preview. The
/// observation face reads live and stored sessions alike; the preview
/// carries a bounded message tail, never the whole child transcript.
/// Builds the bounded message tail both preview kinds share.
pub(super) fn message_preview_lines(events: &[fr_wire::event::SessionEvent]) -> Vec<String> {
    let mut lines: Vec<String> = Vec::new();
    let push = |lines: &mut Vec<String>, prefix: &str, text: &str, cap: usize| {
        for line in text
            .lines()
            .filter(|line| !line.trim().is_empty())
            .take(cap)
        {
            lines.push(format!("{prefix}{line}"));
        }
    };
    for event in events {
        match &event.data {
            SessionEventData::UserMessage(message) => {
                let text = crate::model::message_text(message);
                push(&mut lines, "user: ", &text, 40);
            }
            SessionEventData::AssistantMessage(data) => {
                let text = crate::model::message_text(&data.message);
                push(&mut lines, "assistant: ", &text, 40);
                if let Ok(value) = serde_json::to_value(&data.message)
                    && let Some(blocks) = value.get("content").and_then(Value::as_array)
                {
                    for block in blocks {
                        if block.get("type").and_then(Value::as_str) == Some("reasoning")
                            && let Some(reasoning) = block.get("text").and_then(Value::as_str)
                        {
                            push(&mut lines, "thinking: ", reasoning, 20);
                        }
                    }
                }
            }
            SessionEventData::ToolCall(call) => {
                let args = call.arguments.lines().next().unwrap_or("");
                lines.push(format!(
                    "tool: {} {}",
                    call.name,
                    crate::ui::truncate_to_width(args, 160)
                ));
            }
            SessionEventData::ToolResult(result) => {
                let text = crate::model::message_text(&result.message);
                push(&mut lines, "result: ", &text, 20);
            }
            SessionEventData::Unknown(unknown) if unknown.type_name == "compaction/summary" => {
                if let Some(summary) = unknown.data.get("summary").and_then(Value::as_str) {
                    push(&mut lines, "compacted: ", summary, 10);
                }
            }
            _ => {}
        }
    }
    if lines.is_empty() {
        return vec!["(no messages yet)".to_owned()];
    }
    let start = lines.len().saturating_sub(120);
    lines.split_off(start)
}

/// Refreshes the subagent tree from the catalog's `listDescendants` face.
pub(super) fn refresh_subagent_tree(link: &HostLink, model: &mut Model) -> Result<bool, String> {
    use fr_wire::services::subagents;
    let payload = json!({ "rootSessionId": model.session_id });
    let reply = link.require(
        subagents::SERVICE_NAME,
        subagents::METHOD_LIST_DESCENDANTS,
        &payload.to_string().into_bytes(),
    )?;
    let value: Value = serde_json::from_slice(&reply)
        .map_err(|error| format!("subagent descendants decode failed: {error}"))?;
    if let Some(error) = value.get("error") {
        let message = error
            .get("message")
            .and_then(Value::as_str)
            .unwrap_or("subagent descendants refused");
        return Err(message.to_owned());
    }
    let entries = value
        .get("entries")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    Ok(model.apply_descendant_rows(&entries))
}

pub(super) fn open_subagent_preview(
    link: &HostLink,
    model: &mut Model,
    target: &str,
) -> Result<(), String> {
    let observed = observe_session_via_persistence(link, target)?;
    let events: Vec<fr_wire::event::SessionEvent> = observed
        .events
        .into_iter()
        .map(serde_json::from_value)
        .collect::<Result<Vec<_>, _>>()
        .map_err(|error| format!("preview events decode failed: {error}"))?;
    let lines = message_preview_lines(&events);
    let title = model
        .subagents
        .iter()
        .find(|row| row.id == target)
        .and_then(|row| row.label.clone())
        .unwrap_or_else(|| target.to_owned());
    let same_preview = model
        .subagent_preview
        .as_ref()
        .is_some_and(|preview| preview.heading == "Subagent" && preview.id == target);
    let previous = model
        .subagent_preview
        .as_ref()
        .filter(|preview| preview.heading == "Subagent" && preview.id == target)
        .map(|preview| (preview.scroll, preview.follow_tail));
    let previous_scroll = previous.map_or(0, |(scroll, _)| scroll);
    let follow_tail = previous.is_none_or(|(_, follow_tail)| follow_tail);
    if !same_preview {
        model.preview_search = None;
    }
    model.subagent_preview = Some(crate::model::SubagentPreview {
        heading: "Subagent".to_owned(),
        id: target.to_owned(),
        title,
        lines,
        scroll: previous_scroll,
        follow_tail,
    });
    Ok(())
}

/// Recursively walks the session-parent map into depth/last flags.
pub(super) fn walk_tree(
    id: &str,
    depth: usize,
    last: bool,
    children: &std::collections::HashMap<String, Vec<String>>,
    visited: &mut std::collections::HashSet<String>,
    ordered: &mut Vec<(String, usize, bool)>,
) {
    if !visited.insert(id.to_owned()) {
        return;
    }
    ordered.push((id.to_owned(), depth, last));
    let Some(kids) = children.get(id) else {
        return;
    };
    let total = kids.len();
    for (index, kid) in kids.iter().enumerate() {
        walk_tree(
            kid,
            depth + 1,
            index + 1 == total,
            children,
            visited,
            ordered,
        );
    }
}

/// The `/tree` picker: this folder's stored sessions arranged by their
/// `parentSession` lineage, with the current/live rows visible but disabled.
#[expect(
    clippy::too_many_lines,
    reason = "the tree builder fetches headers/live state, sorts the lineage and builds indented picker rows"
)]
pub(super) fn tree_picker(link: &HostLink, model: &Model) -> Result<Picker, String> {
    use fr_wire::services::{agent, session_persistence};
    let reply = link.require(
        session_persistence::SERVICE_NAME,
        session_persistence::METHOD_PERSISTED_LIST,
        b"{}",
    )?;
    let value: Value = serde_json::from_slice(&reply)
        .map_err(|error| format!("session listing reply decode failed: {error}"))?;
    let listed = value
        .get("sessions")
        .and_then(Value::as_array)
        .cloned()
        .ok_or_else(|| {
            let detail = value
                .get("error")
                .and_then(Value::as_str)
                .unwrap_or("session listing reply carried no sessions array");
            format!("session listing failed: {detail}")
        })?;
    let mut headers: std::collections::HashMap<String, (Value, i64, String)> =
        std::collections::HashMap::new();
    let mut matching_sessions = 0_usize;
    for row in listed {
        let Some(header) = row.get("header").filter(|header| !header.is_null()) else {
            continue;
        };
        let Some(id) = header.get("id").and_then(Value::as_str) else {
            continue;
        };
        let cwd = header
            .get("cwd")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_owned();
        if cwd != model.cwd && id != model.session_id {
            continue;
        }
        let created_at = header
            .get("createdAt")
            .and_then(Value::as_i64)
            .unwrap_or_default();
        matching_sessions += 1;
        if headers.len() >= 100 {
            continue;
        }
        headers.insert(id.to_owned(), (header.clone(), created_at, cwd));
    }
    let ids: Vec<&str> = headers.keys().map(String::as_str).collect();
    let reply = link
        .require(
            agent::SERVICE_NAME,
            agent::METHOD_LIVE_SET,
            &json!({ "sessionIds": ids }).to_string().into_bytes(),
        )
        .map_err(|error| format!("session live lookup failed: {error}"))?;
    let live: Value = serde_json::from_slice(&reply)
        .map_err(|error| format!("session live lookup decode failed: {error}"))?;
    let live = live.get("live").cloned().unwrap_or_else(|| json!({}));
    let mut children: std::collections::HashMap<String, Vec<String>> =
        std::collections::HashMap::new();
    let mut roots: Vec<String> = Vec::new();
    for (id, (header, created_at, _)) in &headers {
        let parent = header
            .get("parentSession")
            .and_then(Value::as_str)
            .filter(|parent| headers.contains_key(*parent) && *parent != id);
        if let Some(parent) = parent {
            children
                .entry(parent.to_owned())
                .or_default()
                .push(id.clone());
        } else {
            roots.push(id.clone());
        }
        let _ = created_at;
    }
    let sort_ids =
        |ids: &mut Vec<String>,
         headers: &std::collections::HashMap<String, (Value, i64, String)>| {
            ids.sort_by(|left, right| {
                let lc = headers.get(left).map_or(0, |(_, created, _)| *created);
                let rc = headers.get(right).map_or(0, |(_, created, _)| *created);
                lc.cmp(&rc).then_with(|| left.cmp(right))
            });
        };
    sort_ids(&mut roots, &headers);
    for kids in children.values_mut() {
        sort_ids(kids, &headers);
    }
    let mut ordered: Vec<(String, usize, bool)> = Vec::new();
    let mut visited = std::collections::HashSet::new();
    for (index, root) in roots.iter().enumerate() {
        walk_tree(
            root,
            0,
            index + 1 == roots.len(),
            &children,
            &mut visited,
            &mut ordered,
        );
    }
    let now = current_epoch_ms();
    let mut rows = Vec::new();
    for (id, depth, last) in ordered {
        let Some((header, created_at, _)) = headers.get(&id) else {
            continue;
        };
        let prefix = if depth == 0 {
            String::new()
        } else {
            format!(
                "{}{} ",
                "  ".repeat(depth.saturating_sub(1)),
                if last { "└─" } else { "├─" }
            )
        };
        let (raw_title, title_failure) = if id == model.session_id {
            (model.title.clone(), None)
        } else {
            match listed_title(link, header, false) {
                Ok(title) => (title, None),
                Err(error) => (None, Some(error)),
            }
        };
        let named = raw_title
            .as_deref()
            .is_some_and(|title| !title.trim().is_empty());
        let title = raw_title
            .filter(|title| !title.trim().is_empty())
            .unwrap_or_else(|| "(untitled)".to_owned());
        let id8: String = id.chars().take(8).collect();
        let mut detail = format!("{} · {id8}", relative_age(now, *created_at));
        if let Some(error) = &title_failure {
            detail.push_str(" · title lookup failed: ");
            detail.push_str(error);
        }
        let has_parent = header
            .get("parentSession")
            .is_some_and(|value| !value.is_null());
        let subagent = header.get("origin").and_then(Value::as_str) == Some("subagent");
        let fork = has_parent && !subagent;
        if fork {
            detail.push_str(" · [fork]");
        }
        if subagent {
            detail.push_str(" · [subagent]");
        }
        let is_live = live.get(&id).and_then(Value::as_bool).unwrap_or(false);
        let disabled = is_live || id == model.session_id;
        let parent = header
            .get("parentSession")
            .and_then(Value::as_str)
            .filter(|parent| headers.contains_key(*parent) && *parent != id.as_str())
            .map(str::to_owned);
        let mut row = PickerRow::new(id.clone(), title.clone(), detail).with_tree(TreeMeta {
            parent,
            prefix,
            title,
            named,
            fork,
            subagent,
        });
        if id == model.session_id {
            row = row.current();
        }
        if disabled {
            row = row.disabled();
        }
        rows.push(row);
    }
    let truncated = matching_sessions.saturating_sub(headers.len());
    if truncated > 0 {
        rows.push(
            PickerRow::new(
                "tree:__truncated__",
                format!("({truncated} more sessions not shown)"),
                "this folder has more stored sessions than the 100-row tree cap",
            )
            .disabled(),
        );
    }
    Ok(Picker::new(PickerKind::Tree, "Session tree", rows))
}

/// Opens the read-only preview for one `/resume` candidate (Ctrl+V).
///
/// The picker stays open underneath; Esc closes the preview and returns
/// to the same filtered row list.
pub(super) fn open_session_preview(
    link: &HostLink,
    model: &mut Model,
    target: &str,
) -> Result<(), String> {
    let observed = observe_session_via_persistence(link, target)?;
    let events: Vec<fr_wire::event::SessionEvent> = observed
        .events
        .into_iter()
        .map(serde_json::from_value)
        .collect::<Result<Vec<_>, _>>()
        .map_err(|error| format!("preview events decode failed: {error}"))?;
    let lines = message_preview_lines(&events);
    let title = crate::backfill::fetch_title(link, target)
        .ok()
        .flatten()
        .filter(|title| !title.trim().is_empty())
        .unwrap_or_else(|| target.chars().take(8).collect());
    model.preview_search = None;
    model.subagent_preview = Some(crate::model::SubagentPreview {
        heading: "Session".to_owned(),
        id: target.to_owned(),
        title,
        lines,
        scroll: 0,
        follow_tail: false,
    });
    Ok(())
}

/// Interrupts one child as the parent operator (the dsh `user` authority
/// arm: the parent session owns the child).
pub(super) fn interrupt_subagent(
    link: &HostLink,
    model: &Model,
    target: &str,
) -> Result<(), String> {
    use fr_wire::services::subagents;
    let payload = json!({
        "targetSessionId": target,
        "authority": { "kind": "user", "parentSessionId": model.session_id },
    });
    let bytes = serde_json::to_vec(&payload).map_err(|error| error.to_string())?;
    link.require(subagents::SERVICE_NAME, subagents::METHOD_INTERRUPT, &bytes)
        .map(|_reply| ())
}

/// Sends one parent-to-child message (the dsh `sendMessage` adjacency
/// face; the manager owns the parent/child policy refusal).
pub(super) fn send_subagent_message(
    link: &HostLink,
    model: &Model,
    target: &str,
    text: &str,
    mode: crate::model::QueueMode,
) -> Result<String, String> {
    use fr_wire::services::subagents;
    let delivery = match mode {
        crate::model::QueueMode::Steer => "steer",
        crate::model::QueueMode::FollowUp => "followUp",
    };
    let payload = json!({
        "sender": model.session_id,
        "targetId": target,
        "content": [{ "type": "text", "text": text }],
        "delivery": delivery,
    });
    let bytes = serde_json::to_vec(&payload).map_err(|error| error.to_string())?;
    let reply = link.require(subagents::SERVICE_NAME, subagents::METHOD_SEND, &bytes)?;
    let value: Value = serde_json::from_slice(&reply)
        .map_err(|error| format!("subagent send reply decode failed: {error}"))?;
    value
        .get("messageId")
        .and_then(Value::as_str)
        .filter(|id| !id.is_empty())
        .map(str::to_owned)
        .ok_or_else(|| "subagent send reply carries no messageId".to_owned())
}
