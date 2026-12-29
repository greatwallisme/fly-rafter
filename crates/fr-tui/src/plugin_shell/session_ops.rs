use super::{
    HostLink, PROJECTION_CACHE_GET_PROJECTIONS_FROM_CACHE, PROJECTION_CACHE_SERVICE,
    current_epoch_ms, read_git_branch, resolve_default_agent_preset, writeln_stderr,
};
use crate::model::Model;
use crate::picker::Picker;
use crate::picker::PickerKind;
use crate::picker::PickerRow;
use fr_wire::event::SessionEventData;
use serde_json::Value;
use serde_json::json;

/// Creates the fresh session with an optional Agent preset (the dsh
/// `createAgent` meta arm: `meta.cwd` plus `meta.agentPreset`).
///
/// The preset rides `meta`, so the session header records it and the
/// driver mount restores the preset's faces on attach. A session naming
/// none keeps the plain-native composition the flagless path always had.
pub(super) fn create_session_with_preset(
    link: &HostLink,
    session_id: &str,
    cwd: &str,
    provider: Option<&str>,
    model: Option<&str>,
    effort: Option<&str>,
    agent_preset: Option<&str>,
) -> Result<(), String> {
    let mut meta = json!({ "cwd": cwd });
    if let Some(preset) = agent_preset {
        meta["agentPreset"] = json!(preset);
    }
    let mut payload = json!({ "sessionId": session_id, "cwd": cwd, "meta": meta });
    if let Some(provider) = provider {
        payload["provider"] = json!(provider);
    }
    if let Some(model) = model {
        payload["model"] = json!(model);
    }
    if let Some(effort) = effort {
        payload["reasoningEffort"] = json!(effort);
    }
    let bytes = serde_json::to_vec(&payload).map_err(|error| error.to_string())?;
    let reply = link.require(
        fr_wire::services::agent::SERVICE_NAME,
        fr_wire::services::agent::METHOD_CREATE,
        &bytes,
    )?;
    let value: Value = serde_json::from_slice(&reply).map_err(|error| error.to_string())?;
    if value.get("sessionId").and_then(Value::as_str) == Some(session_id) {
        Ok(())
    } else {
        Err("the agent service did not create the session".to_owned())
    }
}

/// The `/resume` picker's rows: this workspace's resumable stored sessions,
/// newest first. The operator chooses by title and age — the UUID never
/// has to be typed.
pub(super) fn resume_picker(link: &HostLink, model: &Model) -> Result<Picker, String> {
    use fr_wire::services::{agent, session_persistence};
    let reply = link.require(
        session_persistence::SERVICE_NAME,
        session_persistence::METHOD_PERSISTED_LIST,
        b"{}",
    )?;
    let value: Value = serde_json::from_slice(&reply)
        .map_err(|error| format!("session listing reply decode failed: {error}"))?;
    let rows = value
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
    let mut candidates: Vec<(Value, String, i64, bool)> = Vec::new();
    for row in rows {
        let Some(header) = row.get("header").filter(|header| !header.is_null()) else {
            continue;
        };
        let Some(id) = header.get("id").and_then(Value::as_str) else {
            continue;
        };
        if header.pointer("/origin").and_then(Value::as_str) == Some("subagent") {
            continue;
        }
        let created_at = header
            .get("createdAt")
            .and_then(Value::as_i64)
            .unwrap_or_default();
        let forked = header
            .get("parentSession")
            .is_some_and(|value| !value.is_null());
        candidates.push((header.clone(), id.to_owned(), created_at, forked));
    }
    candidates.sort_by_key(|(_, _, created_at, _)| std::cmp::Reverse(*created_at));
    let ids: Vec<&str> = candidates.iter().map(|(_, id, _, _)| id.as_str()).collect();
    let live: Value = link
        .require(
            agent::SERVICE_NAME,
            agent::METHOD_LIVE_SET,
            &json!({ "sessionIds": ids }).to_string().into_bytes(),
        )
        .ok()
        .and_then(|reply| serde_json::from_slice::<Value>(&reply).ok())
        .and_then(|value| value.get("live").cloned())
        .unwrap_or_else(|| json!({}));
    let now = current_epoch_ms();
    let mut rows = Vec::new();
    for (header, id, created_at, forked) in candidates {
        let is_live = live.get(&id).and_then(Value::as_bool).unwrap_or(false);
        // Only adoptable rows: the current session and any session live in
        // this process cannot be resumed (the preflight would refuse them).
        if is_live || id == model.session_id {
            continue;
        }
        let cwd = header
            .get("cwd")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_owned();
        let (title, title_failure) = match listed_title(link, &header, false) {
            Ok(title) => (title, None),
            Err(error) => (None, Some(error)),
        };
        let title = title
            .filter(|title| !title.trim().is_empty())
            .unwrap_or_else(|| "(untitled)".to_owned());
        let id8: String = id.chars().take(8).collect();
        let mut detail = format!("{} · {id8}", relative_age(now, created_at));
        if let Some(error) = &title_failure {
            detail.push_str(" · title lookup failed: ");
            detail.push_str(error);
        }
        if forked {
            detail.push_str(" · [fork]");
        }
        rows.push(PickerRow::new(id, title, detail).with_cwd(cwd));
    }
    let mut picker = Picker::new(PickerKind::Resume, "Resume Session", rows);
    picker.set_resume_cwd(model.cwd.clone());
    Ok(picker)
}

/// The title source of one listed session: the live title service for a
/// live row, the projection checkpoint cache for a stored row (the web
/// `projectionsFor` split; a cold row's title service read would fold its
/// whole log).
pub(super) fn listed_title(
    link: &HostLink,
    header: &Value,
    live: bool,
) -> Result<Option<String>, String> {
    if live {
        let id = header
            .get("id")
            .and_then(Value::as_str)
            .ok_or_else(|| "session header carries no id".to_owned())?;
        let reply = link.require(
            fr_wire::services::session_title::SERVICE_NAME,
            fr_wire::services::session_title::METHOD_GET,
            &json!({ "id": id }).to_string().into_bytes(),
        )?;
        let value: Value = serde_json::from_slice(&reply)
            .map_err(|error| format!("session title reply decode failed: {error}"))?;
        return Ok(value
            .pointer("/snapshot/title")
            .and_then(Value::as_str)
            .map(str::to_owned));
    }
    let reply = link.require(
        PROJECTION_CACHE_SERVICE,
        PROJECTION_CACHE_GET_PROJECTIONS_FROM_CACHE,
        &json!({ "header": header, "keys": ["title"], "acceptLowerFormatVersion": true })
            .to_string()
            .into_bytes(),
    )?;
    let value: Value = serde_json::from_slice(&reply)
        .map_err(|error| format!("session title snapshot decode failed: {error}"))?;
    Ok(value
        .pointer("/snapshot/values/title")
        .and_then(Value::as_str)
        .map(str::to_owned))
}

/// A compact relative age (`12s`, `3m`, `2h`, `4d`).
pub(super) fn relative_age(now_ms: i64, created_ms: i64) -> String {
    let delta = now_ms.saturating_sub(created_ms).max(0);
    let seconds = delta / 1_000;
    if seconds < 60 {
        return format!("{seconds}s ago");
    }
    let minutes = seconds / 60;
    if minutes < 60 {
        return format!("{minutes}m ago");
    }
    let hours = minutes / 60;
    if hours < 24 {
        return format!("{hours}h ago");
    }
    format!("{}d ago", hours / 24)
}

/// Replaces the live session with one stored session (`/resume <id>`): the
/// target log is read and replayed into a fresh projection BEFORE the
/// current session is disposed, so a corrupt target leaves the current
/// conversation untouched. The resume payload carries the current route
/// (the same obligation the boot adoption has).
pub(super) fn switch_session(
    link: &HostLink,
    model: &mut Model,
    target: &str,
    cwd: &str,
    provider: Option<&str>,
    model_name: Option<&str>,
    effort: Option<&str>,
) -> Result<(), String> {
    if target == model.session_id {
        return Err(format!(
            "session \"{target}\" is already the current session"
        ));
    }
    if model.running {
        return Err("cannot switch sessions while a turn is running; cancel it first".to_owned());
    }
    let log = crate::backfill::read_session_log_data(link, target)?;
    let title = crate::backfill::fetch_title(link, target)?;
    let mut next = Model::new(target, cwd);
    next.show_reasoning = model.show_reasoning;
    next.provider.clone_from(&model.provider);
    next.model.clone_from(&model.model);
    next.reasoning_effort.clone_from(&model.reasoning_effort);
    crate::backfill::replay(&mut next, &log.events)?;
    next.title = title;
    next.git_branch = read_git_branch(&next.cwd);
    crate::backfill::resolve_route_info(link, &mut next);
    let previous = model.session_id.clone();
    let preset = adopt_session(link, target, cwd, provider, model_name, effort)?;
    crate::history::attach(&mut next);
    let initial_cwd = log.header_cwd.clone().unwrap_or_else(|| next.cwd.clone());
    crate::history::import_session(
        &mut next,
        target,
        &log.events,
        &initial_cwd,
        log.inherited_event_count,
    );
    if next.agent_preset.is_none() {
        next.agent_preset = preset;
    }
    dispose_abandoned_session(link, &previous);
    *model = next;
    Ok(())
}

/// The post-resume confirmation: name the session the way the operator
/// chose it (the title), falling back to the short id only when the log
/// carries no title.
pub(super) fn resumed_notice(model: &Model) -> String {
    model.title.as_ref().map_or_else(
        || {
            format!(
                "Resumed session {}.",
                model.session_id.chars().take(8).collect::<String>()
            )
        },
        |title| format!("Resumed session \"{title}\"."),
    )
}

/// Renames one session through the title service and updates the header
/// subtitle.
pub(super) fn rename_session(
    link: &HostLink,
    model: &mut Model,
    title: &str,
) -> Result<String, String> {
    let target = model.session_id.clone();
    rename_session_for(link, model, &target, title)
}

/// Renames one stored session by id; updates `model.title` only when the
/// target is the current session (the resume-picker rename path).
pub(super) fn rename_session_for(
    link: &HostLink,
    model: &mut Model,
    target: &str,
    title: &str,
) -> Result<String, String> {
    use fr_wire::services::session_title;
    let payload = json!({ "id": target, "title": title });
    let bytes = serde_json::to_vec(&payload).map_err(|error| error.to_string())?;
    let reply = link.require(
        session_title::SERVICE_NAME,
        session_title::METHOD_RENAME,
        &bytes,
    )?;
    let value: Value = serde_json::from_slice(&reply).map_err(|error| error.to_string())?;
    let accepted = value
        .pointer("/snapshot/title")
        .and_then(Value::as_str)
        .map(str::to_owned)
        .ok_or_else(|| "the rename reply carried no title snapshot".to_owned())?;
    if target == model.session_id {
        model.title = Some(accepted.clone());
    }
    Ok(accepted)
}

/// One session observation read for TUI display paths.
pub(super) struct ObservedSession {
    pub(super) header: Option<Value>,
    pub(super) events: Vec<Value>,
}

/// Reads one session through the persistence face (live then cold).
///
/// The TUI deliberately bypasses the `session-query` service here: that
/// service lives in `fr-tools-builtin`, whose instance lock can be held
/// while a built-in tool waits for the TUI approval/question answerer. A
/// synchronous query from this UI thread would then park the answerer
/// itself until the interaction budget expires. Persistence is a pure-log
/// face with no outbound callback, so this path can never close that loop.
pub(super) fn observe_session_via_persistence(
    link: &HostLink,
    id: &str,
) -> Result<ObservedSession, String> {
    let mut require = |method: u32, payload: &[u8]| {
        link.require(
            fr_wire::services::session_persistence::SERVICE_NAME,
            method,
            payload,
        )
    };
    let log = match fr_wire::session_read::read_live_log(id, &mut require)? {
        Some(log) => log,
        None => fr_wire::session_read::read_cold_log(id, &mut require)?.ok_or_else(|| {
            format!("SESSION_QUERY_SESSION_NOT_FOUND: session \"{id}\" not found")
        })?,
    };
    Ok(ObservedSession {
        header: log.header,
        events: log.events,
    })
}

/// The `/fork` picker: fork at the end (the old bare behavior) or at one
/// of this session's user prompts.
///
/// Rows are newest-first and carry the durable event seq; the `end` row
/// is selected first so the common action stays one Enter away.
pub(super) fn fork_picker(link: &HostLink, model: &Model) -> Result<Picker, String> {
    let observed = observe_session_via_persistence(link, &model.session_id)?;
    let events: Vec<fr_wire::event::SessionEvent> = observed
        .events
        .into_iter()
        .map(serde_json::from_value)
        .collect::<Result<Vec<_>, _>>()
        .map_err(|error| format!("fork points events decode failed: {error}"))?;
    let mut rows = vec![PickerRow::new(
        "end",
        "Fork at the end",
        "the whole current session",
    )];
    let now = current_epoch_ms();
    for event in events.iter().rev() {
        let SessionEventData::UserMessage(message) = &event.data else {
            continue;
        };
        let Some(text) = crate::model::user_prompt_text(message) else {
            continue;
        };
        let first = text.lines().next().unwrap_or("").trim();
        if first.is_empty() {
            continue;
        }
        let mut label: String = first.chars().take(80).collect();
        if first.chars().count() > 80 {
            label.push('…');
        }
        rows.push(PickerRow::new(
            event.seq.get().to_string(),
            label,
            format!(
                "seq {} · {}",
                event.seq.get(),
                relative_age(now, event.time)
            ),
        ));
    }
    Ok(Picker::new(
        PickerKind::Fork,
        "Fork at a durable point",
        rows,
    ))
}

/// Forks this session (the web `session.fork` orchestration): seed over an
/// exact prefix, create the child with the seed prefix and lineage meta,
/// then switch the view to the live child.
pub(super) fn fork_session(
    link: &HostLink,
    model: &mut Model,
    boundary: Option<u64>,
    cwd: &str,
    provider: Option<&str>,
    model_name: Option<&str>,
    effort: Option<&str>,
) -> Result<String, String> {
    use fr_wire::services::{agent, session_persistence};
    if model.running {
        return Err("cannot fork while a turn is running; cancel it first".to_owned());
    }
    let mut seed_request = json!({ "source": model.session_id });
    if let Some(boundary) = boundary {
        seed_request["boundary"] = json!(boundary);
    }
    let bytes = serde_json::to_vec(&seed_request).map_err(|error| error.to_string())?;
    let reply = link.require(
        session_persistence::SERVICE_NAME,
        session_persistence::METHOD_SESSION_FORK_SEED,
        &bytes,
    )?;
    let seed_value: Value = serde_json::from_slice(&reply)
        .map_err(|error| format!("fork seed decode failed: {error}"))?;
    let seed = seed_value.get("seed").cloned().unwrap_or_else(|| json!([]));
    let inherited = seed_value
        .get("inheritedEventCount")
        .and_then(Value::as_u64)
        .unwrap_or_default();
    let child = format!("session-{}", uuid::Uuid::new_v4());
    let child_cwd = cwd.to_owned();
    // An ordinary fork is an independent Session (dsh 0.4): no lineage.
    let mut meta = json!({
        "isSeeded": true,
        "cwd": child_cwd,
    });
    if let Some(preset) = seed_value.get("agentPreset").and_then(Value::as_str) {
        meta["agentPreset"] = json!(preset);
    }
    let mut create = json!({
        "sessionId": child,
        "cwd": child_cwd,
        "meta": meta,
        "seed": seed,
        "inheritedEventCount": inherited,
    });
    if let Some(provider) = provider {
        create["provider"] = json!(provider);
    }
    if let Some(model_name) = model_name {
        create["model"] = json!(model_name);
    }
    if let Some(effort) = effort {
        create["reasoningEffort"] = json!(effort);
    }
    let bytes = serde_json::to_vec(&create).map_err(|error| error.to_string())?;
    if let Err(error) = link.require(agent::SERVICE_NAME, agent::METHOD_CREATE_FROM_DATA, &bytes) {
        return Err(format!("fork creation failed: {error}"));
    }
    let log = match crate::backfill::read_session_log_data(link, &child) {
        Ok(log) => log,
        Err(error) => {
            dispose_abandoned_session(link, &child);
            return Err(format!("forked session cannot be loaded: {error}"));
        }
    };
    let mut next = Model::new(&child, &child_cwd);
    next.show_reasoning = model.show_reasoning;
    next.provider.clone_from(&model.provider);
    next.model.clone_from(&model.model);
    next.reasoning_effort.clone_from(&model.reasoning_effort);
    next.agent_preset = seed_value
        .get("agentPreset")
        .and_then(Value::as_str)
        .map(str::to_owned)
        .or_else(|| model.agent_preset.clone());
    if let Err(error) = crate::backfill::replay(&mut next, &log.events) {
        dispose_abandoned_session(link, &child);
        return Err(error);
    }
    crate::history::attach(&mut next);
    let initial_cwd = log.header_cwd.clone().unwrap_or_else(|| next.cwd.clone());
    crate::history::import_session(
        &mut next,
        &child,
        &log.events,
        &initial_cwd,
        log.inherited_event_count,
    );
    next.git_branch = read_git_branch(&next.cwd);
    crate::backfill::resolve_route_info(link, &mut next);
    let previous = model.session_id.clone();
    dispose_abandoned_session(link, &previous);
    *model = next;
    Ok(child)
}

/// Pins or unpins the current session through the workspace registry.
pub(super) fn set_session_pin(link: &HostLink, session: &str, pinned: bool) -> Result<(), String> {
    use fr_wire::services::workspace;
    let method = if pinned {
        workspace::METHOD_PIN_SESSION
    } else {
        workspace::METHOD_UNPIN_SESSION
    };
    let bytes = json!({ "sessionId": session }).to_string().into_bytes();
    link.require(workspace::SERVICE_NAME, method, &bytes)
        .map(|_reply| ())
}

/// Archives or unarchives the current session through the workspace
/// registry.
pub(super) fn set_session_archive(
    link: &HostLink,
    session: &str,
    archived: bool,
) -> Result<(), String> {
    use fr_wire::services::workspace;
    let method = if archived {
        workspace::METHOD_ARCHIVE_SESSION
    } else {
        workspace::METHOD_UNARCHIVE_SESSION
    };
    let bytes = json!({ "sessionId": session }).to_string().into_bytes();
    link.require(workspace::SERVICE_NAME, method, &bytes)
        .map(|_reply| ())
}

/// Adopts one persisted session with the TUI preflight.
///
/// The resume payload carries the configured route (provider/model/
/// reasoning-effort), the dsh resumer obligation: the driver seeds its
/// first request from `AgentOptions`, never from the persisted header, so
/// an adopted session without a route fails its first turn before any
/// request (`agent ... has no provider/model`). The headless runner's
/// resume carries the same three fields.
pub(super) fn adopt_session(
    link: &HostLink,
    session_id: &str,
    cwd: &str,
    provider: Option<&str>,
    model: Option<&str>,
    effort: Option<&str>,
) -> Result<Option<String>, String> {
    let live = json!({ "sessionId": session_id });
    let live_bytes = serde_json::to_vec(&live).map_err(|error| error.to_string())?;
    let reply = link.require(
        fr_wire::services::agent::SERVICE_NAME,
        fr_wire::services::agent::METHOD_LIVE,
        &live_bytes,
    )?;
    if serde_json::from_slice::<Value>(&reply)
        .ok()
        .and_then(|value| value.get("live").and_then(Value::as_bool))
        .unwrap_or(false)
    {
        return Err(format!(
            "session \"{session_id}\" is live in this process, so the TUI runner cannot own an exclusive run interval"
        ));
    }
    let observed = observe_session_via_persistence(link, session_id)?;
    let Some(header) = observed.header.filter(|header| !header.is_null()) else {
        return Err(format!(
            "session \"{session_id}\" does not exist; omit --session-id to start a new Session"
        ));
    };
    let header: fr_wire::event::SessionHeader =
        serde_json::from_value(header).map_err(|error| error.to_string())?;
    // A preset-carrying session is adoptable: the registry row ships in
    // every entry bundle and the driver mount re-applies the recorded
    // preset's restriction/presentation/caps faces on attach (Phase 9f;
    // the fr-agent-preset registry composes on the TUI entry too). The
    // former refusal here guarded the web-only registry era (W3-b); dsh's
    // own terminal adopts preset sessions the same way.
    if header.origin.is_some() {
        return Err(format!(
            "session \"{session_id}\" is a subagent session and cannot be driven directly"
        ));
    }
    let Some(recorded) = header.cwd.as_deref() else {
        return Err(format!(
            "session \"{session_id}\" recorded no working directory, so it cannot be adopted"
        ));
    };
    if recorded != cwd {
        return Err(format!(
            "session \"{session_id}\" was recorded in \"{recorded}\", not \"{cwd}\""
        ));
    }
    let mut resume = json!({ "sessionId": session_id });
    if let Some(provider) = provider {
        resume["provider"] = json!(provider);
    }
    if let Some(model) = model {
        resume["model"] = json!(model);
    }
    if let Some(effort) = effort {
        resume["reasoningEffort"] = json!(effort);
    }
    let resume_bytes = serde_json::to_vec(&resume).map_err(|error| error.to_string())?;
    link.require(
        fr_wire::services::agent::SERVICE_NAME,
        fr_wire::services::agent::METHOD_RESUME,
        &resume_bytes,
    )?;
    // The header-carried preset (a create-carried session has no
    // `agent-preset/selected` record): the footer must name it from the
    // first frame, through the same header-init the projection fold
    // reads. An older selection record the backfill replays overrides it
    // live (last-wins).
    Ok(header.agent_preset)
}

/// Writes the session's canonical JSONL log and every referenced
/// attachment under one export directory (`/export`).
///
/// The entry layout mirrors the dsh archive exactly: the root log at
/// `session.v4.jsonl`, each subagent descendant at
/// `subagents/<id>/session.v4.jsonl`, each referenced image at
/// `media/<attachmentId>.<ext>`, and each referenced file at
/// `files/<prefix>/<digest>/<name>`. The split between this orchestration
/// and [`crate::export`] is deliberate: the path derivations and the
/// reference walk are pure and tested there, while the service calls stay
/// here beside the other wire arms.
///
/// Log text comes from the persistence owner's `PERSISTED_EXPORT_TEXT`
/// selector, which rebuilds the physical header line through the writer's
/// own `to_header_line` (the `type` discriminant, the constant format
/// version, and the `delegationDepth ?? 0` default) before appending one
/// line per committed event. This plugin cannot link `fr-session` (two
/// plugin rlibs collide on `DOUGONG_PLUGIN_EXPORTS`), so the canonical
/// rules live in their one owner and cross the wire as finished text.
///
/// The destination is the OS temp directory, named for the session. The
/// directory segment is sanitized the way the dsh archive sanitizes session
/// ids, so a host-minted id can never shape a path outside the temp
/// directory. A backend that cannot read the root log (a corrupt artifact,
/// or no persistence at all) reports the refusal instead of leaving a
/// partial tree; a descendant or attachment that cannot be read aborts the
/// export the same way, because a silent hole in an archive is worse than a
/// refusal.
pub(super) fn export_session(link: &HostLink, model: &Model) -> (String, bool) {
    let root_text = match read_exported_log(link, &model.session_id) {
        Ok(Some(text)) => text,
        Ok(None) => {
            return (
                format!(
                    "Export failed: session \"{}\" has no readable log.",
                    model.session_id
                ),
                false,
            );
        }
        Err(message) => return (format!("Export failed: {message}"), false),
    };
    let root = std::env::temp_dir().join(format!(
        "fr-session-{}",
        crate::export::export_path_segment(&model.session_id)
    ));
    if let Err(error) = std::fs::remove_dir_all(&root)
        && error.kind() != std::io::ErrorKind::NotFound
    {
        return (
            format!("Export failed: cannot clear {}: {error}", root.display()),
            false,
        );
    }
    let mut collected = crate::export::CollectedAttachments::default();
    crate::export::collect_attachments(&root_text, &mut collected);
    if let Err(message) =
        write_export_file(&root.join(crate::export::SESSION_LOG_FILENAME), &root_text)
    {
        return (format!("Export failed: {message}"), false);
    }
    let mut written = 1_usize;
    for ancestor in descendant_ids(link, &model.session_id) {
        let text = match read_exported_log(link, &ancestor) {
            Ok(Some(text)) => text,
            Ok(None) => {
                return (
                    format!("Export failed: subagent \"{ancestor}\" has no readable log."),
                    false,
                );
            }
            Err(message) => return (format!("Export failed: {message}"), false),
        };
        crate::export::collect_attachments(&text, &mut collected);
        let path = root
            .join(crate::export::SUBAGENTS_DIR)
            .join(crate::export::export_path_segment(&ancestor))
            .join(crate::export::SESSION_LOG_FILENAME);
        if let Err(message) = write_export_file(&path, &text) {
            return (format!("Export failed: {message}"), false);
        }
        written += 1;
    }
    let mut media = 0_usize;
    for reference in collected.images.values() {
        let Some(path) = read_exported_image(link, reference) else {
            return (
                format!(
                    "Export failed: image {} could not be read.",
                    reference.attachment_id
                ),
                false,
            );
        };
        let target = root.join(crate::export::media_entry_path(reference));
        if let Err(message) = write_export_bytes(&target, &path) {
            return (format!("Export failed: {message}"), false);
        }
        media += 1;
    }
    let mut files = 0_usize;
    for reference in collected.files.values() {
        let Some(bytes) = read_exported_file(link, reference) else {
            return (
                format!(
                    "Export failed: file {} could not be read.",
                    reference.attachment_id
                ),
                false,
            );
        };
        let target = root.join(crate::export::file_entry_path(reference));
        if let Err(message) = write_export_bytes(&target, &bytes) {
            return (format!("Export failed: {message}"), false);
        }
        files += 1;
    }
    (
        format!(
            "Session exported to {} ({} log(s), {media} image(s), {files} file(s)).",
            root.display(),
            written
        ),
        true,
    )
}

/// Reads one session's canonical export text through the persistence
/// owner (`None` for an absent session, an error for a refused read).
pub(super) fn read_exported_log(link: &HostLink, id: &str) -> Result<Option<String>, String> {
    let payload = json!({ "id": id });
    let bytes =
        serde_json::to_vec(&payload).map_err(|error| format!("request encode failed: {error}"))?;
    let reply = link.require(
        fr_wire::services::session_persistence::SERVICE_NAME,
        fr_wire::services::session_persistence::METHOD_PERSISTED_EXPORT_TEXT,
        &bytes,
    )?;
    let value = serde_json::from_slice::<Value>(&reply)
        .map_err(|error| format!("read reply decode failed: {error}"))?;
    Ok(value.get("text").and_then(Value::as_str).map(str::to_owned))
}

/// Enumerates every descendant session id in lineage order (the dsh
/// `traceSession` descendants walk, flattened).
///
/// The catalog's `list_descendants` answers flat rows carrying `id` and
/// `depth`; the rows are already in depth-first pre-order, so the order is
/// kept as answered. A refused catalog query yields no descendants rather
/// than failing the root export: the root log is still the operator's
/// primary artifact, and an architecture without a subagent service simply
/// has no lineage to walk.
pub(super) fn descendant_ids(link: &HostLink, root_id: &str) -> Vec<String> {
    let payload = json!({ "rootSessionId": root_id });
    let Ok(bytes) = serde_json::to_vec(&payload) else {
        return Vec::new();
    };
    let Ok(reply) = link.require(
        fr_wire::services::subagents::SERVICE_NAME,
        fr_wire::services::subagents::METHOD_LIST_DESCENDANTS,
        &bytes,
    ) else {
        return Vec::new();
    };
    let Ok(value) = serde_json::from_slice::<Value>(&reply) else {
        return Vec::new();
    };
    let Some(entries) = value.get("entries").and_then(Value::as_array) else {
        return Vec::new();
    };
    let mut seen = std::collections::BTreeSet::new();
    entries
        .iter()
        .filter(|entry| entry.get("kind").and_then(Value::as_str) == Some("child"))
        .filter_map(|entry| entry.get("id").and_then(Value::as_str))
        .filter(|id| *id != root_id)
        .filter(|id| seen.insert((*id).to_owned()))
        .map(str::to_owned)
        .collect()
}

/// Reads one stored image and answers its bytes, or `None` on any refusal.
pub(super) fn read_exported_image(
    link: &HostLink,
    reference: &fr_wire::ImageAttachmentRef,
) -> Option<Vec<u8>> {
    let payload = json!({ "ref": reference });
    let bytes = serde_json::to_vec(&payload).ok()?;
    let reply = link
        .require(
            fr_wire::services::attachments::SERVICE_NAME,
            fr_wire::services::attachments::METHOD_READ_IMAGE,
            &bytes,
        )
        .ok()?;
    let value = serde_json::from_slice::<Value>(&reply).ok()?;
    fr_wire::base64::decode_base64(value.get("data")?.as_str()?).ok()
}

/// Reads one stored file and answers its bytes, or `None` on any refusal
/// (a missing or digest-mismatched object never exports forged bytes).
pub(super) fn read_exported_file(
    link: &HostLink,
    reference: &fr_wire::FileAttachmentRef,
) -> Option<Vec<u8>> {
    let payload = json!({ "ref": reference });
    let bytes = serde_json::to_vec(&payload).ok()?;
    let reply = link
        .require(
            fr_wire::services::attachments::SERVICE_NAME,
            fr_wire::services::attachments::METHOD_READ_FILE,
            &bytes,
        )
        .ok()?;
    let value = serde_json::from_slice::<Value>(&reply).ok()?;
    fr_wire::base64::decode_base64(value.get("data")?.as_str()?).ok()
}

/// Creates the parent directories and writes one export entry.
pub(super) fn write_export_file(path: &std::path::Path, text: &str) -> Result<(), String> {
    write_export_bytes(path, text.as_bytes())
}

/// Creates the parent directories and writes one export entry's bytes.
pub(super) fn write_export_bytes(path: &std::path::Path, bytes: &[u8]) -> Result<(), String> {
    if let Some(parent) = path.parent()
        && let Err(error) = std::fs::create_dir_all(parent)
    {
        return Err(format!("cannot create {}: {error}", parent.display()));
    }
    std::fs::write(path, bytes).map_err(|error| format!("cannot write {}: {error}", path.display()))
}

/// Replaces the live session with a fresh one (`/clear`).
///
/// The old session stays on disk and keeps its projection; only this view
/// moves to a new conversation. The model is rebuilt from scratch so the
/// timeline, completion state, and in-flight flags cannot leak across the
/// boundary, and `session_id` is updated in place for the loop's later
/// submissions and cancels.
pub(super) fn clear_session(
    link: &HostLink,
    model: &mut Model,
    cwd: &str,
    provider: Option<&str>,
    model_name: Option<&str>,
    effort: Option<&str>,
    session_id: &mut String,
) -> Result<(), String> {
    let fresh = format!("session-{}", uuid::Uuid::new_v4());
    // The default Agent preset, exactly as the initial create resolves it:
    // `/clear` starts the same kind of session the boot session is, so it
    // must not silently drop to plain native. A resolve refusal leaves it
    // plain native with the same stderr diagnostic.
    let agent_preset = resolve_default_agent_preset(link);
    if agent_preset.is_none() {
        let _ =
            writeln_stderr("fr: tui: no agent preset resolved; creating the session plain native");
    }
    create_session_with_preset(
        link,
        &fresh,
        cwd,
        provider,
        model_name,
        effort,
        agent_preset.as_deref(),
    )?;
    let previous = std::mem::take(session_id);
    let show_reasoning = model.show_reasoning;
    let keybindings = model.keybindings.clone();
    let git_branch = model.git_branch.clone();
    *model = Model::new(&fresh, cwd);
    model.show_reasoning = show_reasoning;
    model.keybindings = keybindings;
    model.git_branch = git_branch;
    model.provider = provider.map(str::to_owned);
    model.model = model_name.map(str::to_owned);
    model.reasoning_effort = effort.map(str::to_owned);
    crate::history::attach(model);
    crate::backfill::resolve_route_info(link, model);
    model.agent_preset = agent_preset;
    *session_id = fresh;
    dispose_abandoned_session(link, &previous);
    Ok(())
}

/// Deletes one stored session through the persistence service and
/// removes its row from the open resume picker.
pub(super) fn delete_session(
    link: &HostLink,
    model: &mut Model,
    target: &str,
) -> Result<(String, bool), String> {
    use fr_wire::services::session_persistence;
    let payload = json!({ "id": target });
    let bytes = serde_json::to_vec(&payload).map_err(|error| error.to_string())?;
    let reply = link.require(
        session_persistence::SERVICE_NAME,
        session_persistence::METHOD_PERSISTED_DELETE,
        &bytes,
    )?;
    let value: Value = serde_json::from_slice(&reply)
        .map_err(|error| format!("session delete reply decode failed: {error}"))?;
    let deleted = value
        .get("deleted")
        .and_then(Value::as_bool)
        .ok_or_else(|| "session delete reply carries no boolean deleted field".to_owned())?;
    // Clear cached projection cells for the deleted id (and any stale row
    // removed with `deleted:false`) before dropping the picker row.
    link.require(
        fr_wire::services::session_projections::SERVICE_NAME,
        fr_wire::services::session_projections::METHOD_INVALIDATE,
        &bytes,
    )
    .map_err(|error| format!("projection cache invalidation failed: {error}"))?;
    let title = model
        .picker
        .as_ref()
        .and_then(|picker| {
            picker
                .rows
                .iter()
                .find(|row| row.value == target)
                .map(|row| row.label.clone())
        })
        .unwrap_or_else(|| target.chars().take(8).collect());
    if let Some(picker) = model.picker.as_mut() {
        picker.remove_row(target);
    }
    Ok((title, deleted))
}

/// Releases an abandoned session's in-memory scope (the dsh
/// `detachSession` tail): the agent realm's driver first, then the
/// session-store handle. The log file stays on disk; a later resume
/// re-reads it. Best-effort by contract — a refused dispose must not
/// block the fresh session the operator just created.
pub(super) fn dispose_abandoned_session(link: &HostLink, id: &str) {
    let payload = serde_json::json!({ "sessionId": id });
    if let Ok(bytes) = serde_json::to_vec(&payload) {
        let _ = link.require(
            fr_wire::services::agent::SERVICE_NAME,
            fr_wire::services::agent::METHOD_DISPOSE,
            &bytes,
        );
    }
    let payload = serde_json::json!({ "id": id });
    if let Ok(bytes) = serde_json::to_vec(&payload) {
        let _ = link.require(
            fr_wire::services::session_persistence::SERVICE_NAME,
            fr_wire::services::session_persistence::METHOD_SESSION_DISPOSE,
            &bytes,
        );
    }
}
