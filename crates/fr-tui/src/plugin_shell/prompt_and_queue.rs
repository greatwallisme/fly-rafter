use super::{HostLink, observe_session_via_persistence};
use crate::env;
use crate::env::TerminalGuard;
use crate::model::Block;
use crate::model::EditAction;
use crate::model::Level;
use crate::model::Model;
use crate::model::QueueMode;
use crate::model::QueuedPrompt;
use crate::picker::Picker;
use crate::picker::PickerKind;
use crate::picker::PickerRow;
use fr_wire::event::SessionEventData;
use serde_json::Value;
use serde_json::json;

/// Merges restored queued texts in front of the current draft, separated by
/// a blank line (pi `restoreQueuedMessagesToEditor` keeps the live draft).
pub(super) fn merge_restored_text(model: &mut Model, texts: &[String]) {
    if texts.is_empty() {
        return;
    }
    let joined = texts.join("\n\n");
    if model.input.trim().is_empty() {
        model.input = joined;
    } else {
        model.input = format!("{joined}\n\n{}", model.input);
    }
    model.caret = model.input.len();
    model.preferred_visual_col = None;
    model.last_edit_action = EditAction::None;
    model.last_yank = None;
    model.invalidate_completion();
}

/// Reads the durable inbox projection state (`{next-step, next-turn}`) for
/// this session through `session-projections STATE_OF`.
pub(super) fn inbox_state(link: &HostLink, session: &str) -> Option<Value> {
    use fr_wire::services::session_projections;
    let request = json!({
        "id": session,
        "key": fr_wire::inbox::PROJECTION_KEY,
    });
    let bytes = serde_json::to_vec(&request).ok()?;
    let reply = link
        .require(
            session_projections::SERVICE_NAME,
            session_projections::METHOD_STATE_OF,
            &bytes,
        )
        .ok()?;
    let value: Value = serde_json::from_slice(&reply).ok()?;
    let state = value.get("state")?;
    (!state.is_null()).then(|| state.clone())
}

/// Best-effort reconstruction of a queued message's text from its content
/// blocks (cold/external submissions; local rows keep their exact text).
pub(super) fn inbox_message_text(message: &Value) -> String {
    let mut parts = Vec::new();
    if let Some(blocks) = message.get("content").and_then(Value::as_array) {
        for block in blocks {
            match block.get("type").and_then(Value::as_str) {
                Some("text") => {
                    if let Some(text) = block.get("text").and_then(Value::as_str) {
                        parts.push(text.to_owned());
                    }
                }
                Some("file") => {
                    let path = block
                        .get("path")
                        .or_else(|| block.get("name"))
                        .and_then(Value::as_str);
                    if let Some(path) = path {
                        parts.push(format!("@{path}"));
                    } else {
                        parts.push("[file]".to_owned());
                    }
                }
                Some("image") => {
                    let name = block
                        .get("name")
                        .or_else(|| block.get("path"))
                        .and_then(Value::as_str)
                        .unwrap_or("image");
                    parts.push(format!("[image: {name}]"));
                }
                Some(other) => parts.push(format!("[{other}]")),
                None => {}
            }
        }
    } else if let Some(text) = message.get("text").and_then(Value::as_str) {
        parts.push(text.to_owned());
    }
    parts.join("\n")
}

/// Reconciles the local pending preview with the durable `inbox` projection:
/// `next-step` rows are Steering, `next-turn` rows are Follow-up (pi display
/// order). Local rows keep their full text; claimed rows stay until their
/// turn settles. Returns false when the projection cannot be read.
pub(super) fn sync_queue_from_inbox(link: &HostLink, model: &mut Model) -> bool {
    let Some(state) = inbox_state(link, &model.session_id) else {
        return false;
    };
    let mut reconciled: Vec<QueuedPrompt> = Vec::new();
    for (key, mode) in [
        ("next-step", QueueMode::Steer),
        ("next-turn", QueueMode::FollowUp),
    ] {
        let Some(list) = state.get(key).and_then(Value::as_array) else {
            continue;
        };
        for message in list {
            let Some(id) = message.get("id").and_then(Value::as_str) else {
                continue;
            };
            if reconciled.iter().any(|row| row.id == id) {
                continue;
            }
            let local = model.queue.iter().find(|row| row.id == id);
            let full_text = local
                .map(|row| row.full_text.clone())
                .filter(|text| !text.is_empty())
                .unwrap_or_else(|| inbox_message_text(message));
            let text = local
                .map(|row| row.text.clone())
                .filter(|text| !text.is_empty())
                .unwrap_or_else(|| full_text.lines().next().unwrap_or("").to_owned());
            reconciled.push(QueuedPrompt {
                id: id.to_owned(),
                text,
                full_text,
                mode,
                claimed: false,
            });
        }
    }
    for local in &model.queue {
        // Keep local rows the projection has not caught up with yet (a
        // prompt submitted moments ago can be absent from a stale snapshot);
        // durable splice/turn events are what retire local rows.
        if !reconciled.iter().any(|row| row.id == local.id) {
            reconciled.push(local.clone());
        }
    }
    model.queue = reconciled;
    true
}

/// Removes one still-pending item from the durable inbox.
pub(super) fn remove_inbox_item(
    link: &HostLink,
    session: &str,
    item_id: &str,
) -> Result<bool, String> {
    use fr_wire::services::agent;
    let request = json!({
        "sessionId": session,
        "itemId": item_id,
        "action": { "kind": "remove" },
    });
    let bytes = serde_json::to_vec(&request).map_err(|error| error.to_string())?;
    let reply = link.require(agent::SERVICE_NAME, agent::METHOD_INBOX_MUTATE, &bytes)?;
    let value: Value = serde_json::from_slice(&reply).map_err(|error| error.to_string())?;
    Ok(value.get("accepted").and_then(Value::as_bool) == Some(true))
}

/// Restores every unclaimed queued prompt (Steering first, then Follow-up)
/// into the editor in front of the current draft. Returns the notice text
/// and level; host refusals still keep the local text and report them.
pub(super) fn restore_queue(link: &HostLink, model: &mut Model) -> (String, Level, bool) {
    let synced = sync_queue_from_inbox(link, model);
    let mut ordered: Vec<QueuedPrompt> = model
        .queue
        .iter()
        .filter(|row| !row.claimed && row.mode == QueueMode::Steer)
        .cloned()
        .collect();
    ordered.extend(
        model
            .queue
            .iter()
            .filter(|row| !row.claimed && row.mode == QueueMode::FollowUp)
            .cloned(),
    );
    if ordered.is_empty() {
        return (
            "No queued messages to restore".to_owned(),
            Level::Info,
            !synced,
        );
    }
    let mut texts = Vec::with_capacity(ordered.len());
    let mut restored_ids = Vec::new();
    let mut refused = 0_usize;
    for row in &ordered {
        match remove_inbox_item(link, &model.session_id, &row.id) {
            Ok(true) => {
                let text = if row.full_text.is_empty() {
                    row.text.clone()
                } else {
                    row.full_text.clone()
                };
                texts.push(text);
                restored_ids.push(row.id.clone());
            }
            Ok(false) | Err(_) => refused += 1,
        }
    }
    if !restored_ids.is_empty() {
        model.queue.retain(|row| !restored_ids.contains(&row.id));
        merge_restored_text(model, &texts);
    }
    let _ = sync_queue_from_inbox(link, model);
    if texts.is_empty() {
        return (
            format!(
                "No queued messages were restored ({refused} could not be removed from the host)"
            ),
            Level::Warn,
            true,
        );
    }
    let count = texts.len();
    let noun = if count == 1 { "message" } else { "messages" };
    let mut message = format!("Restored {count} queued {noun} to editor");
    if refused > 0 {
        use std::fmt::Write as _;
        let _ = write!(
            message,
            " ({refused} could not be confirmed removed from the host)"
        );
    }
    let keep_inbox = !synced || refused > 0;
    (
        message,
        if refused > 0 {
            Level::Warn
        } else {
            Level::Info
        },
        keep_inbox,
    )
}

/// Restores one queued item into the editor (the `/queue edit <n>` and
/// `QueueEdit` picker path) without overwriting the current draft.
pub(super) fn restore_queue_item(
    link: &HostLink,
    model: &mut Model,
    item_id: &str,
) -> Result<String, String> {
    let _ = sync_queue_from_inbox(link, model);
    let Some(row) = model.queue.iter().find(|row| row.id == item_id).cloned() else {
        return Err("That queued prompt is no longer pending.".to_owned());
    };
    if row.claimed {
        return Err(
            "That queued prompt is already being processed; wait for the turn to consume it."
                .to_owned(),
        );
    }
    let accepted = remove_inbox_item(link, &model.session_id, &row.id)
        .map_err(|error| format!("Queue restore failed: {error}"))?;
    if !accepted {
        model.queue.retain(|queued| queued.id != row.id);
        let _ = sync_queue_from_inbox(link, model);
        return Err("That queued prompt is no longer pending on the host.".to_owned());
    }
    model.queue.retain(|queued| queued.id != row.id);
    let text = if row.full_text.is_empty() {
        row.text
    } else {
        row.full_text
    };
    merge_restored_text(model, &[text]);
    let _ = sync_queue_from_inbox(link, model);
    Ok("Restored 1 queued message to editor".to_owned())
}

/// The `/queue drop|steer|edit` picker: the current preview rows.
///
/// The position is a moving index over a live queue; the picker carries
/// the durable message id and the host re-resolves the position at
/// confirmation time.
pub(super) fn queue_picker(model: &Model, kind: PickerKind) -> Picker {
    let rows = model
        .queue
        .iter()
        .enumerate()
        .map(|(index, queued)| {
            let label = if queued.text.trim().is_empty() {
                "(empty prompt)"
            } else {
                queued.text.as_str()
            };
            let mut detail = format!("#{} · {} · {}", index + 1, queued.mode.label(), queued.id);
            if queued.claimed {
                detail.push_str(" · claimed · no longer pending");
            }
            let row = PickerRow::new(queued.id.clone(), label, detail);
            if queued.claimed { row.disabled() } else { row }
        })
        .collect();
    let title = match kind {
        PickerKind::QueueDrop => "Drop a queued prompt",
        PickerKind::QueueSteer => "Steer a queued prompt",
        PickerKind::QueueEdit => "Edit a queued prompt",
        _ => "Queued prompts",
    };
    Picker::new(kind, title, rows)
}

/// The `/queue` command: list the pending preview rows, or drop/edit/steer
/// one by its 1-based position through the agent inbox mutation face.
#[expect(
    clippy::too_many_lines,
    reason = "the /queue subcommands share one mutation and preview-update path"
)]
pub(super) fn queue_notice(link: &HostLink, model: &mut Model, args: &[String]) -> (String, bool) {
    use fr_wire::services::agent;
    let verb = args.first().map_or("list", String::as_str);
    if matches!(verb, "list" | "") {
        if model.queue.is_empty() {
            return ("The queue is empty.".to_owned(), true);
        }
        let mut lines = vec!["Queued prompts:".to_owned()];
        for (index, queued) in model.queue.iter().enumerate() {
            lines.push(format!(
                "  {}. [{}] {}{}  ({})",
                index + 1,
                queued.mode.label(),
                queued.text,
                if queued.claimed { " [claimed]" } else { "" },
                queued.id
            ));
        }
        lines.push(
            "Use /queue drop|steer (picker) or /queue edit <n> to restore a prompt to the editor."
                .to_owned(),
        );
        return (lines.join("\n"), true);
    }
    let Some(raw_index) = args.get(1) else {
        return (format!("/queue {verb} needs a 1-based position."), false);
    };
    let Ok(index) = raw_index.parse::<usize>() else {
        return (
            format!("Queue position \"{raw_index}\" is not a number."),
            false,
        );
    };
    let Some(queued) = index
        .checked_sub(1)
        .and_then(|index| model.queue.get(index))
    else {
        return (format!("Queue position {index} is out of range."), false);
    };
    let item_id = queued.id.clone();
    if verb == "edit" {
        if args.get(2..).is_some_and(|rest| !rest.is_empty()) {
            return (
                "Use /queue edit <n> to restore the full prompt to the editor; edit it there."
                    .to_owned(),
                false,
            );
        }
        return match restore_queue_item(link, model, &item_id) {
            Ok(message) => (message, true),
            Err(message) => (message, false),
        };
    }
    let action = match verb {
        "drop" => json!({ "kind": "remove" }),
        "steer" => json!({ "kind": "steer" }),
        other => {
            return (
                format!(
                    "Unknown /queue subcommand \"{other}\". Usage: /queue [list|drop|edit|steer <n>]"
                ),
                false,
            );
        }
    };
    let request = json!({
        "sessionId": model.session_id,
        "itemId": item_id,
        "action": action,
    });
    let bytes = match serde_json::to_vec(&request) {
        Ok(bytes) => bytes,
        Err(error) => return (format!("Queue request encode failed: {error}"), false),
    };
    let reply = match link.require(agent::SERVICE_NAME, agent::METHOD_INBOX_MUTATE, &bytes) {
        Ok(reply) => reply,
        Err(error) => return (format!("Queue mutation failed: {error}"), false),
    };
    let value: Value = match serde_json::from_slice(&reply) {
        Ok(value) => value,
        Err(error) => return (format!("Queue reply decode failed: {error}"), false),
    };
    if value.get("accepted").and_then(Value::as_bool) != Some(true) {
        return (
            "The queue item is no longer pending; the durable inbox changed first.".to_owned(),
            false,
        );
    }
    match verb {
        "drop" => {
            if let Some(position) = index.checked_sub(1) {
                model.queue.remove(position);
            }
        }
        "steer" => {
            if let Some(position) = index.checked_sub(1)
                && let Some(row) = model.queue.get_mut(position)
            {
                row.claimed = true;
            }
        }
        _ => {}
    }
    (format!("Queue item {index} {verb} accepted."), true)
}

/// `/attach <path>`: resolve the file and add its `@` mention to the draft.
pub(super) fn attach_path(model: &mut Model, path: &str) -> (String, bool) {
    let Some(resolved) = resolve_mention_path(&model.cwd, path) else {
        return (
            format!("Cannot attach \"{path}\": not a readable regular file."),
            false,
        );
    };
    let display = resolved.strip_prefix(&model.cwd).map_or_else(
        |_| resolved.to_string_lossy().into_owned(),
        |path| path.to_string_lossy().into_owned(),
    );
    let mention = format!("@{}", crate::complete::mention_escape(&display));
    if !model.input.is_empty() && !model.input.ends_with(char::is_whitespace) {
        model.input.push(' ');
    }
    model.input.push_str(&mention);
    model.caret = model.input.len();
    model.invalidate_completion();
    (
        format!("Added {mention} to the prompt; send it to attach the file."),
        true,
    )
}

/// Builds the user-message content blocks for one submission: the raw text,
/// then one `file` block per resolvable `@path` mention.
///
/// The mention grammar lives in [`crate::complete`] so the completion menu and
/// the submit face read one spelling. A mention whose file does not exist (or
/// resolves outside the workspace root, or cannot be read) contributes no
/// block: the operator sees the literal text they typed, exactly as before the
/// mention existed, rather than an error for prose that merely started with
/// `@`.
pub(super) fn user_content_blocks(
    link: &HostLink,
    cwd: &str,
    text: &str,
) -> Vec<serde_json::Value> {
    let mut blocks = vec![json!({ "type": "text", "text": text })];
    for mention in crate::complete::mentions_in(text) {
        let Some(path) = resolve_mention_path(cwd, &mention.path) else {
            continue;
        };
        let Ok(data) =
            fr_fs_util::read_bounded(&path, fr_fs_util::TOOL_READ_LIMIT, "tui file read")
        else {
            continue;
        };
        let name = path
            .file_name()
            .map(|name| name.to_string_lossy().into_owned());
        // A raster mention goes through the image admission pipeline (the
        // dsh `saveImage`), so the model receives an `image` block with the
        // normalized dimensions. A refused image falls back to the verbatim
        // file block (the model can still read the path through a tool).
        if let Some(media_type) = image_media_type(&path) {
            let payload = json!({
                "data": fr_wire::base64::encode_base64(&data),
                "mediaType": media_type,
                "name": name,
            });
            if let Ok(bytes) = serde_json::to_vec(&payload)
                && let Ok(reply) = link.require(
                    fr_wire::services::attachments::SERVICE_NAME,
                    fr_wire::services::attachments::METHOD_SAVE_IMAGE,
                    &bytes,
                )
                && let Ok(reference) = serde_json::from_slice::<serde_json::Value>(&reply)
                && reference.get("attachmentId").is_some()
            {
                blocks.push(json!({ "type": "image", "attachment": reference }));
                continue;
            }
        }
        let payload = json!({
            "data": fr_wire::base64::encode_base64(&data),
            "name": name,
        });
        let Ok(bytes) = serde_json::to_vec(&payload) else {
            continue;
        };
        let Ok(reply) = link.require(
            fr_wire::services::attachments::SERVICE_NAME,
            fr_wire::services::attachments::METHOD_SAVE_FILE,
            &bytes,
        ) else {
            continue;
        };
        // The service answers either the reference or its error document; a
        // refusal keeps the turn without that block (the same quiet arm).
        if let Ok(reference) = serde_json::from_slice::<serde_json::Value>(&reply)
            && reference.get("attachmentId").is_some()
        {
            blocks.push(json!({ "type": "file", "attachment": reference }));
        }
    }
    // `@session:<id>` references ride one additive text block each: the
    // referenced conversation's tail, bounded, so the request stays small.
    for id in session_references(text) {
        if let Some(reference) = session_reference_text(link, &id) {
            blocks.push(json!({ "type": "text", "text": reference }));
        }
    }
    blocks
}

/// The media type of one raster file by extension (the admission pipeline
/// verifies the actual bytes; this only picks the service arm).
pub(super) fn image_media_type(path: &std::path::Path) -> Option<&'static str> {
    let extension = path.extension()?.to_str()?.to_ascii_lowercase();
    match extension.as_str() {
        "png" => Some("image/png"),
        "jpg" | "jpeg" => Some("image/jpeg"),
        "webp" => Some("image/webp"),
        "gif" => Some("image/gif"),
        _ => None,
    }
}

/// The `@session:<id>` ids named in one prompt (deduplicated, in first
/// appearance order).
pub(super) fn session_references(text: &str) -> Vec<String> {
    let mut ids: Vec<String> = Vec::new();
    for token in text.split_whitespace() {
        let Some(id) = token.strip_prefix("@session:") else {
            continue;
        };
        let id: String = id
            .chars()
            .take_while(|ch| ch.is_ascii_alphanumeric() || matches!(ch, '-' | '_' | '.'))
            .collect();
        if !id.is_empty() && !ids.iter().any(|seen| seen == &id) {
            ids.push(id);
        }
    }
    ids
}

/// Renders one referenced session's bounded tail as an additive text block
/// body (the dsh `SessionReferenceResolver` context projection; fr carries
/// the last message texts, never the whole log).
pub(super) fn session_reference_text(link: &HostLink, id: &str) -> Option<String> {
    use fr_wire::event::SessionEvent;
    let observed = observe_session_via_persistence(link, id).ok()?;
    let header = observed.header.filter(|header| !header.is_null())?;
    let cwd = header
        .get("cwd")
        .and_then(Value::as_str)
        .unwrap_or("(unknown)");
    let mut lines: Vec<String> = Vec::new();
    for event in observed.events {
        let Ok(event) = serde_json::from_value::<SessionEvent>(event) else {
            continue;
        };
        let (role, message) = match &event.data {
            SessionEventData::UserMessage(message) => ("user", message),
            SessionEventData::AssistantMessage(data) => ("assistant", &data.message),
            _ => continue,
        };
        let text = crate::model::message_text(message);
        if text.is_empty() {
            continue;
        }
        let mut entry = format!("{role}: {}", text.replace('\n', " "));
        if entry.chars().count() > 400 {
            entry = entry.chars().take(400).collect::<String>() + "…";
        }
        lines.push(entry);
    }
    if lines.is_empty() {
        return None;
    }
    let start = lines.len().saturating_sub(12);
    let mut lines = lines.split_off(start);
    // The byte cap keeps one reference from crowding out the prompt.
    while lines.iter().map(String::len).sum::<usize>() > 4_000 {
        lines.remove(0);
    }
    let cwd = cwd.replace('"', "'");
    Some(format!(
        "<session_reference id=\"{id}\" cwd=\"{cwd}\">\n{}\n</session_reference>",
        lines.join("\n")
    ))
}

/// Resolves one `@` mention path against the session directory.
///
/// Absolute mention paths are taken as written; relative ones join the cwd.
/// The result must name an existing regular file, so a directory mention
/// (which the menu offers with a trailing `/`) contributes nothing until the
/// operator drills into a file.
pub(super) fn resolve_mention_path(cwd: &str, mention: &str) -> Option<std::path::PathBuf> {
    if mention.is_empty() {
        return None;
    }
    let path = std::path::Path::new(mention);
    let joined = if path.is_absolute() {
        path.to_path_buf()
    } else {
        std::path::Path::new(cwd).join(path)
    };
    joined.is_file().then_some(joined)
}

/// Submits one prompt: idle follows up, running steers (the dsh semantics).
pub(super) fn submit_prompt(
    link: &HostLink,
    model: &mut Model,
    text: &str,
    clear: bool,
) -> Result<(), String> {
    let mode = if model.running {
        QueueMode::Steer
    } else {
        QueueMode::FollowUp
    };
    submit_prompt_mode(link, model, text, clear, mode)
}

/// Refreshes the display-only IDE pill from the `ide` service.
pub(super) fn refresh_ide_state(link: &HostLink, model: &mut Model) {
    let Ok(bytes) = serde_json::to_vec(&json!({ "sessionId": model.session_id })) else {
        return;
    };
    let Ok(reply) = link.require(
        fr_wire::services::ide::SERVICE_NAME,
        fr_wire::services::ide::METHOD_STATE,
        &bytes,
    ) else {
        return;
    };
    let Ok(value) = serde_json::from_slice::<Value>(&reply) else {
        return;
    };
    model.ide_pill = value
        .get("pill")
        .and_then(Value::as_str)
        .filter(|pill| !pill.is_empty())
        .map(str::to_owned);
}

/// Discards the current IDE selection pill through the `ide` service.
pub(super) fn dismiss_ide_pill(link: &HostLink, model: &mut Model) -> Result<(), String> {
    if model.ide_pill.is_none() {
        return Ok(());
    }
    let bytes = serde_json::to_vec(&json!({ "sessionId": model.session_id }))
        .map_err(|error| error.to_string())?;
    link.require(
        fr_wire::services::ide::SERVICE_NAME,
        fr_wire::services::ide::METHOD_DISMISS,
        &bytes,
    )?;
    model.ide_pill = None;
    Ok(())
}

/// Reads the rendered `<ide-context>` block for one submission.
fn ide_context_block(link: &HostLink, session: &str) -> Option<String> {
    let bytes = serde_json::to_vec(&json!({ "sessionId": session })).ok()?;
    let reply = link
        .require(
            fr_wire::services::ide::SERVICE_NAME,
            fr_wire::services::ide::METHOD_CONTEXT,
            &bytes,
        )
        .ok()?;
    let value: Value = serde_json::from_slice(&reply).ok()?;
    value
        .get("text")
        .and_then(Value::as_str)
        .filter(|text| !text.is_empty())
        .map(str::to_owned)
}

/// Retires the selection that rode one submitted prompt.
fn consume_ide_selection(link: &HostLink, session: &str) {
    let Ok(bytes) = serde_json::to_vec(&json!({ "sessionId": session })) else {
        return;
    };
    let _ = link.require(
        fr_wire::services::ide::SERVICE_NAME,
        fr_wire::services::ide::METHOD_CONSUME,
        &bytes,
    );
}

/// Submits one prompt with an explicit queue mode (Alt+Enter while running
/// sends a `FollowUp` even though the default Enter path uses `Steer`).
pub(super) fn submit_prompt_mode(
    link: &HostLink,
    model: &mut Model,
    text: &str,
    clear: bool,
    mode: QueueMode,
) -> Result<(), String> {
    if text.trim().is_empty() {
        return Ok(());
    }
    let method = match mode {
        QueueMode::Steer => fr_wire::services::agent::METHOD_STEER,
        QueueMode::FollowUp => fr_wire::services::agent::METHOD_FOLLOWUP,
    };
    // The inbox splice validation requires a stable message id; the
    // preview row carries the same id so the durable splices and the
    // admission event can retire it.
    let id = uuid::Uuid::new_v4().to_string();
    let carried_ide = model.ide_pill.is_some();
    let mut content = user_content_blocks(link, &model.cwd, text);
    if carried_ide && let Some(context) = ide_context_block(link, &model.session_id) {
        content.insert(0, json!({ "type": "text", "text": context }));
    }
    let payload = json!({
        "sessionId": model.session_id,
        "message": {
            "role": "user",
            "id": &id,
            "content": content,
            "source": { "kind": "user" },
        },
    });
    let bytes = serde_json::to_vec(&payload).map_err(|error| error.to_string())?;
    link.require(fr_wire::services::agent::SERVICE_NAME, method, &bytes)?;
    if carried_ide {
        consume_ide_selection(link, &model.session_id);
        model.ide_pill = None;
    }
    model.enqueue_with_mode(&id, text, mode);
    model.push_history(text.to_owned());
    model.history_cursor = None;
    if clear {
        model.clear_input();
    }
    Ok(())
}

/// Executes one command through the command service.
pub(super) fn execute_command(
    link: &HostLink,
    session: &str,
    raw_input: &str,
) -> Result<Value, String> {
    let payload = json!({ "agent": session, "rawInput": raw_input });
    let bytes = serde_json::to_vec(&payload).map_err(|error| error.to_string())?;
    let reply = link.require(
        fr_wire::services::commands::SERVICE_NAME,
        fr_wire::services::commands::METHOD_EXECUTE,
        &bytes,
    )?;
    serde_json::from_slice(&reply).map_err(|error| error.to_string())
}

/// Restores queued text to the editor and then cancels the running turn.
/// The restore completes (or records its warning) before `CANCEL` is sent, so
/// the queued text survives `Operation aborted` and is never auto-resent.
pub(super) fn interrupt_turn(
    link: &HostLink,
    model: &mut Model,
    session: &str,
) -> Option<(String, Level)> {
    let (message, level, keep_inbox) = restore_queue(link, model);
    let cancel = cancel_turn(link, session, keep_inbox);
    match (message.starts_with("No queued"), cancel) {
        (true, Ok(())) => None,
        (true, Err(error)) => Some((format!("Cancel failed: {error}"), Level::Error)),
        (false, Ok(())) => Some((message, level)),
        (false, Err(error)) => Some((format!("{message}; cancel failed: {error}"), Level::Error)),
    }
}

/// Applies and persists one TUI presentation mode, switching the terminal's
/// alternate screen and mouse capture when the mode changes.
pub(super) fn apply_tui_mode<W: std::io::Write>(
    link: &HostLink,
    model: &mut Model,
    mode: &str,
    alternate_screen: &mut bool,
    writer: &mut W,
    guard: Option<&mut TerminalGuard<env::CrosstermControl>>,
) -> Result<(), String> {
    let want_fullscreen = match mode {
        "fullscreen" => true,
        "regular" => false,
        other => {
            return Err(format!(
                "unknown TUI mode \"{other}\"; expected fullscreen|regular"
            ));
        }
    };
    if want_fullscreen != *alternate_screen {
        if let Some(guard) = guard {
            guard
                .set_alternate_screen(want_fullscreen)
                .and_then(|()| guard.set_mouse_capture(want_fullscreen))
                .map_err(|error| error.to_string())?;
        } else if want_fullscreen {
            crossterm::execute!(
                writer,
                crossterm::terminal::EnterAlternateScreen,
                crossterm::event::EnableMouseCapture
            )
            .map_err(|error| error.to_string())?;
        } else {
            crossterm::execute!(
                writer,
                crossterm::terminal::LeaveAlternateScreen,
                crossterm::event::DisableMouseCapture
            )
            .map_err(|error| error.to_string())?;
        }
        writer
            .write_all(b"\x1b[2J\x1b[H")
            .and_then(|()| writer.flush())
            .map_err(|error| error.to_string())?;
        *alternate_screen = want_fullscreen;
    }
    let applied = model
        .apply_setting("tui-mode", &json!(mode))
        .ok_or_else(|| format!("unknown TUI mode \"{mode}\""))?;
    if let Err(message) = persist_tui_setting(link, "tui-mode", &applied) {
        model.notice(
            format!("TUI mode applied for this session, but saving failed: {message}"),
            Level::Warn,
        );
    }
    model.notice(format!("TUI mode: {}", model.tui_mode), Level::Info);
    model.force_program_status_repaint = true;
    Ok(())
}

/// Persists one TUI setting into the `tui-entry` settings namespace.
pub(super) fn persist_tui_setting(link: &HostLink, key: &str, value: &Value) -> Result<(), String> {
    use fr_wire::services::settings;
    let request = json!({
        "ns": "tui-entry",
        "ops": [{ "op": "set", "path": [key], "value": value }],
    });
    let bytes = serde_json::to_vec(&request).map_err(|error| error.to_string())?;
    link.require(settings::SERVICE_NAME, settings::METHOD_MUTATE, &bytes)
        .map(|_| ())
}

/// Requests one turn cancellation. `keepInbox: false` is explicit: the abort
/// path restores queued text to the editor first and then lets the host clear
/// anything left in the durable inbox so nothing is auto-delivered twice.
pub(super) fn cancel_turn(link: &HostLink, session: &str, keep_inbox: bool) -> Result<(), String> {
    let payload = json!({
        "sessionId": session,
        "cause": { "kind": "user" },
        "keepInbox": keep_inbox,
    });
    let bytes = serde_json::to_vec(&payload).map_err(|error| error.to_string())?;
    link.require(
        fr_wire::services::agent::SERVICE_NAME,
        fr_wire::services::agent::METHOD_CANCEL,
        &bytes,
    )
    .map(|_| ())
}

/// Resolves the approval's command/operation text from the folded tool
/// card; `None` means the card has not arrived yet.
pub(super) fn resolve_command_card(model: &Model, call_id: Option<&str>) -> Option<String> {
    let call_id = call_id?;
    for block in model.blocks.iter().rev() {
        if let Block::Tool(card) = block
            && card.call_id == call_id
        {
            let parsed: Value = serde_json::from_str(&card.arguments).unwrap_or(Value::Null);
            for key in ["command", "file_path", "path"] {
                if let Some(text) = parsed.get(key).and_then(Value::as_str) {
                    return Some(text.trim().to_owned());
                }
            }
            return Some(card.name.clone());
        }
    }
    None
}

/// Whether the session allowlist covers one command text.
pub(super) fn allowlist_hit(model: &Model, command: &str) -> bool {
    model.allow_session.iter().any(|entry| {
        command == entry
            || (command.starts_with(entry.as_str())
                && command.as_bytes().get(entry.len()) == Some(&b' '))
    })
}
