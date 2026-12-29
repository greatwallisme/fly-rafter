// Rust guideline compliant 2026-11-23
//! The `sidechat` namespace (dsh `client-ui-sidechat` host half):
//! `sidechat.fork` forks a side conversation at the source's latest stored
//! event (a running turn included; requires a started turn), and
//! `sidechat.archiveUnused` archives a side conversation whose post-fork log
//! carries no usage event.

use serde_json::{Value, json};

use fr_wire::services::{
    agent, session_persistence, session_projections, session_title, workspace,
};
use fr_wire::web_rpc::RpcResult;

use crate::services::Services;
use crate::session::{
    apply_default_route, attach_forked_child, bad_request, default_selection, failure, internal,
    mint_session_id, session_not_found,
};

/// The plugin record a source session keeps for each used side conversation
/// (dsh `FORKED_RECORD`).
pub const FORKED_RECORD: &str = "plugin:client-ui-sidechat/forked";

/// The default initial-title prefix (dsh `DEFAULT_TITLE_PREFIX`).
const DEFAULT_TITLE_PREFIX: &str = "Side conversation";

/// Dispatches one `sidechat/*` RPC endpoint.
pub fn dispatch(services: &dyn Services, endpoint: &str, args: &Value) -> Option<RpcResult> {
    let (namespace, method) = fr_wire::web_rpc::parse_endpoint(endpoint)?;
    if namespace != "sidechat" {
        return None;
    }
    Some(match method {
        "fork" => fork(services, args),
        "archiveUnused" => archive_unused(services, args),
        _ => RpcResult::failure(fr_wire::web_rpc::RpcError::at_endpoint(
            fr_wire::web_rpc::CODE_INVOCATION_UNAVAILABLE,
            endpoint,
            "this build exports no such sidechat method",
        )),
    })
}

/// One source log read (live-first, cold fallback).
struct SourceLog {
    header: Value,
    events: Vec<Value>,
    inherited: u64,
}

fn read_log(services: &dyn Services, session_id: &str) -> Result<Option<SourceLog>, String> {
    let live = services.call(
        session_persistence::SERVICE_NAME,
        session_persistence::METHOD_SESSION_READ,
        &json!({ "id": session_id }),
    );
    let log = match live {
        Ok(reply) => reply,
        Err(error) if error.contains("is not live in this store") => {
            let reply = services.call(
                session_persistence::SERVICE_NAME,
                session_persistence::METHOD_PERSISTED_COLD_READ,
                &json!({ "id": session_id }),
            )?;
            match reply.get("log").filter(|log| !log.is_null()) {
                Some(log) => log.clone(),
                None => return Ok(None),
            }
        }
        Err(error) if error.contains("not found") => return Ok(None),
        Err(error) => return Err(error),
    };
    let header = log.get("header").cloned().unwrap_or(Value::Null);
    if header.is_null() {
        return Ok(None);
    }
    let events = log
        .get("events")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    let inherited = log
        .get("inheritedEventCount")
        .and_then(Value::as_u64)
        .unwrap_or(0);
    Ok(Some(SourceLog {
        header,
        events,
        inherited,
    }))
}

/// Whether one post-fork event represents user or turn activity in a side
/// conversation (dsh `isSideUsageEvent`).
pub fn is_usage_event(event: &Value) -> bool {
    match event
        .get("type")
        .and_then(Value::as_str)
        .unwrap_or_default()
    {
        "turn/start" | "user/message" | "command/run" => true,
        "agent/inbox/spliced" => event
            .pointer("/data/inserted")
            .and_then(Value::as_array)
            .is_some_and(|items| {
                items.iter().any(|item| {
                    item.pointer("/source/kind").and_then(Value::as_str) == Some("user")
                })
            }),
        other => other.starts_with("compaction/"),
    }
}

/// The source's side-conversation ids: the projection state's ids, else the
/// `plugin:client-ui-sidechat/forked` records naming the source, plus the
/// resident side sessions of the source (dsh `initialSideTitle`).
fn side_conversation_ids(
    services: &dyn Services,
    source_id: &str,
    source: &SourceLog,
) -> Vec<String> {
    let mut ids: Vec<String> = Vec::new();
    if let Ok(reply) = services.call(
        session_projections::SERVICE_NAME,
        session_projections::METHOD_STATE_OF,
        &json!({ "id": source_id, "key": "sideConversations" }),
    ) && let Some(state) = reply.get("state").filter(|state| state.is_object())
        && let Some(recorded) = state.get("ids").and_then(Value::as_array)
    {
        for id in recorded {
            if let Some(id) = id.as_str()
                && !ids.iter().any(|seen| seen == id)
            {
                ids.push(id.to_owned());
            }
        }
    }
    if ids.is_empty() {
        for event in &source.events {
            if event.get("type").and_then(Value::as_str) != Some(FORKED_RECORD) {
                continue;
            }
            if event.pointer("/data/sourceId").and_then(Value::as_str) != Some(source_id) {
                continue;
            }
            if let Some(child) = event.pointer("/data/childId").and_then(Value::as_str)
                && !ids.iter().any(|seen| seen == child)
            {
                ids.push(child.to_owned());
            }
        }
    }
    let archived = archived_ids(services);
    if let Ok(listing) = services.call(
        session_persistence::SERVICE_NAME,
        session_persistence::METHOD_PERSISTED_LIST,
        &json!({}),
    ) && let Some(rows) = listing.get("sessions").and_then(Value::as_array)
    {
        for row in rows {
            let Some(header) = row.get("header") else {
                continue;
            };
            let id = header.get("id").and_then(Value::as_str).unwrap_or_default();
            if header.get("origin").and_then(Value::as_str) == Some("side")
                && header.get("parentSession").and_then(Value::as_str) == Some(source_id)
                && !archived.iter().any(|archived| archived == id)
                && !ids.iter().any(|seen| seen == id)
            {
                ids.push(id.to_owned());
            }
        }
    }
    ids
}

fn archived_ids(services: &dyn Services) -> Vec<String> {
    services
        .call(
            workspace::SERVICE_NAME,
            workspace::METHOD_BASELINE,
            &json!({}),
        )
        .ok()
        .and_then(|reply| {
            reply
                .get("archivedSessionIds")
                .and_then(Value::as_array)
                .map(|ids| {
                    ids.iter()
                        .filter_map(Value::as_str)
                        .map(str::to_owned)
                        .collect()
                })
        })
        .unwrap_or_default()
}

/// The initial title: the bare prefix for the first side conversation, then
/// `${prefix} (n)` (dsh `initialSideTitle`).
fn initial_side_title(
    services: &dyn Services,
    source_id: &str,
    source: &SourceLog,
    prefix: &str,
) -> String {
    let count = side_conversation_ids(services, source_id, source).len();
    if count == 0 {
        prefix.to_owned()
    } else {
        format!("{prefix} ({count})")
    }
}

/// Reads one projection state for the source (the `session-projections`
/// `state-of` face).
fn projection_state(services: &dyn Services, session_id: &str, key: &str) -> Option<Value> {
    let reply = services
        .call(
            session_projections::SERVICE_NAME,
            session_projections::METHOD_STATE_OF,
            &json!({ "id": session_id, "key": key }),
        )
        .ok()?;
    reply.get("state").filter(|state| !state.is_null()).cloned()
}

/// Appends one durable event to the child, warning on failure (the dsh
/// `dropInheritedState` record writes).
fn append_child(services: &dyn Services, child_id: &str, event_type: &str, data: &Value) {
    if let Err(error) = services.call(
        session_persistence::SERVICE_NAME,
        session_persistence::METHOD_SESSION_APPEND,
        &json!({ "id": child_id, "type": event_type, "data": data }),
    ) {
        let _ = std::io::Write::write_fmt(
            &mut std::io::stderr(),
            format_args!(
                "fr-web-api: sidechat inherited-state clear ({event_type}) on \"{child_id}\" failed: {error}\n"
            ),
        );
    }
}

/// The inherited plan mode from the source's events: the last `plan/mode`
/// record's `active` (the cold-source arm; the foldless projection
/// registrations cannot fold a cold log).
fn inherited_plan_active(source: &SourceLog) -> bool {
    source
        .events
        .iter()
        .rev()
        .find(|event| event.get("type").and_then(Value::as_str) == Some("plan/mode"))
        .and_then(|event| event.pointer("/data/active"))
        .and_then(Value::as_bool)
        == Some(true)
}

/// The inherited current goal `(id, revision, updatedAt)` from the source's
/// events: the last `goal/change` snapshot is current unless a clear follows
/// (the cold-source arm).
fn inherited_goal(source: &SourceLog) -> Option<(String, i64, i64)> {
    let mut current: Option<(String, i64, i64)> = None;
    for event in &source.events {
        if event.get("type").and_then(Value::as_str) != Some("goal/change") {
            continue;
        }
        let Some(change) = event.get("data") else {
            continue;
        };
        if change.get("operation").and_then(Value::as_str) == Some("clear") {
            current = None;
            continue;
        }
        if let Some(goal) = change.get("goal")
            && let (Some(id), Some(revision)) = (
                goal.get("id").and_then(Value::as_str),
                goal.get("revision").and_then(Value::as_i64),
            )
        {
            let updated_at = change.get("updatedAt").and_then(Value::as_i64).unwrap_or(0);
            current = Some((id.to_owned(), revision, updated_at));
        }
    }
    current
}

/// Clears the inherited todo list, plan mode, and goal (dsh
/// `dropInheritedState`).
fn drop_inherited_state(services: &dyn Services, child_id: &str, source: &SourceLog) {
    let source_id = source_id_of(source);
    let has_unfinished_todo = source
        .events
        .iter()
        .rev()
        .find(|event| event.get("type").and_then(Value::as_str) == Some("todo/write"))
        .and_then(|event| event.pointer("/data/todos").and_then(Value::as_array))
        .is_some_and(|todos| {
            todos
                .iter()
                .any(|todo| todo.get("status").and_then(Value::as_str) != Some("completed"))
        });
    let todos = projection_state(services, &source_id, "todos")
        .and_then(|state| state.as_array().map(Vec::len))
        .unwrap_or(0);
    if todos > 0 || has_unfinished_todo {
        append_child(services, child_id, "todo/write", &json!({ "todos": [] }));
    }
    let plan = projection_state(services, &source_id, "plan");
    let active = plan
        .as_ref()
        .and_then(|plan| plan.get("active"))
        .and_then(Value::as_bool)
        == Some(true);
    let pending = plan
        .as_ref()
        .and_then(|plan| plan.get("wanted"))
        .and_then(Value::as_bool)
        == Some(true);
    if active || pending || inherited_plan_active(source) {
        append_child(services, child_id, "plan/mode", &json!({ "active": false }));
    }
    let goal = projection_state(services, &source_id, "goal")
        .and_then(|goal| {
            let current = goal.get("current").filter(|current| !current.is_null())?;
            let view = current.get("goal")?;
            Some((
                view.get("id")?.as_str()?.to_owned(),
                view.get("revision")?.as_i64()?,
                current
                    .get("updatedAt")
                    .and_then(Value::as_i64)
                    .unwrap_or(0),
            ))
        })
        .or_else(|| inherited_goal(source));
    if let Some((id, revision, updated_at)) = goal {
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |elapsed| {
                i64::try_from(elapsed.as_millis()).unwrap_or(i64::MAX)
            });
        append_child(
            services,
            child_id,
            "goal/change",
            &json!({
                "kind": "goal/change",
                "version": 1,
                "operation": "clear",
                "cleared": { "id": id, "revision": revision + 1 },
                "clearedAt": now.max(updated_at),
            }),
        );
    }
}

/// The source id carried by the log header.
fn source_id_of(source: &SourceLog) -> String {
    source
        .header
        .get("id")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_owned()
}

/// `sidechat.fork`: forks one side conversation (dsh `forkSideConversation`).
#[expect(
    clippy::too_many_lines,
    reason = "the fork mirrors dsh forkSideConversation's validation, seed, create, title, state-clear, and attach sequence; splitting it would hide the order"
)]
fn fork(services: &dyn Services, args: &Value) -> RpcResult {
    let Some(session_id) = args
        .get("sessionId")
        .and_then(Value::as_str)
        .filter(|id| !id.is_empty())
    else {
        return bad_request("sidechat.fork requires sessionId");
    };
    let title_prefix = args
        .get("titlePrefix")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|prefix| !prefix.is_empty())
        .unwrap_or(DEFAULT_TITLE_PREFIX)
        .to_owned();
    let source = match read_log(services, session_id) {
        Ok(Some(source)) => source,
        Ok(None) => return session_not_found(session_id),
        Err(error) => {
            return internal(format!(
                "failed to read sidechat source \"{session_id}\": {error}"
            ));
        }
    };
    match source.header.get("origin").and_then(Value::as_str) {
        Some("subagent") => {
            return bad_request("a subagent Session cannot be the source of a side conversation");
        }
        Some("side") => {
            return bad_request(
                "a side conversation cannot be the source of another side conversation",
            );
        }
        _ => {}
    }
    // dsh `cut: {kind: 'latest-started'}`: a started turn is required; the cut
    // is the source's latest stored event (a running turn included).
    let started = source
        .events
        .iter()
        .any(|event| event.get("type").and_then(Value::as_str) == Some("turn/start"));
    let Some(last) = source.events.last() else {
        return failure(
            "session/fork-unavailable",
            format!("session \"{session_id}\" has no started turn to fork from"),
            json!({ "sessionId": session_id }),
        );
    };
    if !started {
        return failure(
            "session/fork-unavailable",
            format!("session \"{session_id}\" has no started turn to fork from"),
            json!({ "sessionId": session_id }),
        );
    }
    let boundary = last
        .get("seq")
        .and_then(Value::as_u64)
        .unwrap_or_else(|| u64::try_from(source.events.len().saturating_sub(1)).unwrap_or(0));
    let title = initial_side_title(services, session_id, &source, &title_prefix);
    let seed_reply = match services.call(
        session_persistence::SERVICE_NAME,
        session_persistence::METHOD_SESSION_FORK_SEED,
        &json!({ "source": session_id, "boundary": boundary }),
    ) {
        Ok(reply) => reply,
        Err(error) if error.contains("not found") => return session_not_found(session_id),
        Err(error) if error.contains("does not exist") || error.contains("no completed turn") => {
            return failure(
                "session/fork-unavailable",
                error,
                json!({ "sessionId": session_id }),
            );
        }
        Err(error) => return internal(format!("failed to fork side conversation: {error}")),
    };
    let child_id = mint_session_id();
    let seed = seed_reply.get("seed").cloned().unwrap_or_else(|| json!([]));
    let inherited = seed_reply
        .get("inheritedEventCount")
        .and_then(Value::as_u64)
        .unwrap_or_default();
    let cwd = seed_reply
        .get("cwd")
        .and_then(Value::as_str)
        .filter(|cwd| !cwd.is_empty())
        .map(str::to_owned);
    let mut meta = json!({
        "isSeeded": true,
        "origin": "side",
        "parentSession": session_id,
    });
    if let Some(cwd) = &cwd {
        meta["cwd"] = json!(cwd);
    }
    if let Some(preset) = seed_reply.get("agentPreset").and_then(Value::as_str) {
        meta["agentPreset"] = json!(preset);
    }
    let mut create_request = json!({
        "sessionId": child_id,
        "seed": seed,
        "inheritedEventCount": inherited,
    });
    if let Some(cwd) = &cwd {
        create_request["cwd"] = json!(cwd);
    }
    create_request["meta"] = meta;
    let selection = default_selection(services);
    apply_default_route(&mut create_request, selection.as_ref());
    let created = match services.call(
        agent::SERVICE_NAME,
        agent::METHOD_CREATE_FROM_DATA,
        &create_request,
    ) {
        Ok(reply) => reply
            .get("sessionId")
            .and_then(Value::as_str)
            .unwrap_or(&child_id)
            .to_owned(),
        Err(error) => {
            return internal(format!(
                "failed to fork side conversation \"{session_id}\": {error}"
            ));
        }
    };
    // dsh `prepareChild`: the initial title via `sessionTitle.rename`, or a
    // direct `session/title` append when the title service is absent.
    if services
        .call(
            session_title::SERVICE_NAME,
            session_title::METHOD_RENAME,
            &json!({ "id": created, "title": title }),
        )
        .is_err()
    {
        append_child(
            services,
            &created,
            "session/title",
            &json!({ "title": title, "messageSeqs": [], "source": { "kind": "user" } }),
        );
    }
    drop_inherited_state(services, &created, &source);
    if let Err(reply) = attach_forked_child(services, session_id, &created, false) {
        return reply;
    }
    RpcResult::value(json!({ "sessionId": created }))
}

/// `sidechat.archiveUnused`: archives a side conversation whose post-fork log
/// has no usage event (dsh `archiveUnusedSideConversation`).
fn archive_unused(services: &dyn Services, args: &Value) -> RpcResult {
    let Some(session_id) = args
        .get("sessionId")
        .and_then(Value::as_str)
        .filter(|id| !id.is_empty())
    else {
        return bad_request("sidechat.archiveUnused requires sessionId");
    };
    if archived_ids(services).iter().any(|id| id == session_id) {
        return RpcResult::value(json!({ "archived": false }));
    }
    let child = match read_log(services, session_id) {
        Ok(Some(child)) => child,
        Ok(None) => return session_not_found(session_id),
        Err(error) => {
            return internal(format!(
                "unused check unavailable for session \"{session_id}\": {error}"
            ));
        }
    };
    if child.header.get("origin").and_then(Value::as_str) != Some("side") {
        return bad_request("only a side conversation can be auto-archived as unused");
    }
    let own_events: &[Value] = if child.inherited > u64::try_from(child.events.len()).unwrap_or(0) {
        &[]
    } else {
        let inherited = usize::try_from(child.inherited).unwrap_or(usize::MAX);
        child.events.get(inherited..).unwrap_or(&[])
    };
    let has_own_usage = if own_events
        .first()
        .and_then(|event| event.get("type"))
        .and_then(Value::as_str)
        == Some("session/end-seed")
        && own_events
            .first()
            .and_then(|event| event.pointer("/data/inherited"))
            .and_then(Value::as_bool)
            == Some(true)
    {
        own_events.iter().skip(1).any(is_usage_event)
    } else {
        true
    };
    if has_own_usage {
        return RpcResult::value(json!({ "archived": false }));
    }
    match services.call(
        workspace::SERVICE_NAME,
        workspace::METHOD_ARCHIVE_SESSION,
        &json!({ "sessionId": session_id }),
    ) {
        Ok(_) => RpcResult::value(json!({ "archived": true })),
        Err(error) if error.to_ascii_lowercase().contains("active") => {
            RpcResult::value(json!({ "archived": false }))
        }
        Err(error) if error.contains("not found") || error.contains("no such session") => {
            session_not_found(session_id)
        }
        Err(error) => internal(format!(
            "failed to archive unused session \"{session_id}\": {error}"
        )),
    }
}

/// Records one used side conversation on its source (dsh
/// `recordSideConversation`): appends the `plugin:client-ui-sidechat/forked`
/// record to the source session (resuming a cold source first).
pub fn record_side_conversation(
    services: &dyn Services,
    child_id: &str,
    source_id: &str,
    child_created_at: i64,
) {
    if side_recorded(services, source_id, child_id) {
        return;
    }
    let record = json!({
        "id": source_id,
        "type": FORKED_RECORD,
        "data": {
            "sourceId": source_id,
            "childId": child_id,
            "childCreatedAt": child_created_at,
        },
    });
    if services
        .call(
            session_persistence::SERVICE_NAME,
            session_persistence::METHOD_SESSION_APPEND,
            &record,
        )
        .is_ok()
    {
        return;
    }
    // A cold source is resumed first (dsh `resolveAgent(source)`).
    if let Err(error) = crate::session::ensure_live(services, source_id) {
        let detail = match error {
            RpcResult::Err(failure) => failure.error.message,
            RpcResult::Ok(_) => "unknown failure".to_owned(),
        };
        let _ = std::io::Write::write_fmt(
            &mut std::io::stderr(),
            format_args!(
                "fr-web-api: sidechat recording side conversation \"{child_id}\" on \"{source_id}\" failed: {detail}\n"
            ),
        );
        return;
    }
    if let Err(error) = services.call(
        session_persistence::SERVICE_NAME,
        session_persistence::METHOD_SESSION_APPEND,
        &record,
    ) {
        let _ = std::io::Write::write_fmt(
            &mut std::io::stderr(),
            format_args!(
                "fr-web-api: sidechat recording side conversation \"{child_id}\" on \"{source_id}\" failed: {error}\n"
            ),
        );
    }
}

/// Whether the source already records one side conversation: the projection
/// state first, then the source's own log (the projection state is pushed
/// asynchronously, so the log is the authoritative duplicate check — a
/// just-appended record is readable synchronously from a live source).
fn side_recorded(services: &dyn Services, source_id: &str, child_id: &str) -> bool {
    let projected = services
        .call(
            session_projections::SERVICE_NAME,
            session_projections::METHOD_STATE_OF,
            &json!({ "id": source_id, "key": "sideConversations" }),
        )
        .ok()
        .and_then(|reply| {
            reply
                .get("state")
                .and_then(|state| state.get("ids"))
                .and_then(Value::as_array)
                .map(|ids| ids.iter().any(|id| id.as_str() == Some(child_id)))
        })
        .unwrap_or(false);
    if projected {
        return true;
    }
    let request = json!({ "id": source_id, "types": [FORKED_RECORD] });
    let reply = services
        .call(
            session_persistence::SERVICE_NAME,
            session_persistence::METHOD_SESSION_READ,
            &request,
        )
        .or_else(|_| {
            services.call(
                session_persistence::SERVICE_NAME,
                session_persistence::METHOD_PERSISTED_COLD_READ,
                &request,
            )
        });
    let Ok(reply) = reply else {
        return false;
    };
    let log = reply.get("log").unwrap_or(&reply);
    log.get("events")
        .and_then(Value::as_array)
        .is_some_and(|events| {
            events.iter().any(|event| {
                event.get("type").and_then(Value::as_str) == Some(FORKED_RECORD)
                    && event.pointer("/data/childId").and_then(Value::as_str) == Some(child_id)
            })
        })
}

/// Whether one session is a side conversation's parent (the child's header
/// origin and parent session).
pub fn side_parent_of(services: &dyn Services, session_id: &str) -> Option<(String, i64)> {
    let reply = services
        .call(
            session_persistence::SERVICE_NAME,
            session_persistence::METHOD_SESSION_READ,
            &json!({ "id": session_id, "includeEvents": false, "includeSurface": false }),
        )
        .ok()?;
    let header = reply.get("header")?;
    if header.get("origin").and_then(Value::as_str) != Some("side") {
        return None;
    }
    let parent = header
        .get("parentSession")
        .and_then(Value::as_str)
        .map(str::to_owned)?;
    let created_at = header
        .get("createdAt")
        .and_then(Value::as_i64)
        .unwrap_or_default();
    Some((parent, created_at))
}

#[cfg(test)]
mod tests;

/// Records one used side conversation on its source (dsh `onSessionEvent` →
/// `recordSideConversation`): the child's origin is read once and cached.
pub fn record_usage(state: &crate::plugin_shell::ShellState, payload: &Value) {
    let Some(session_id) = payload.get("sessionId").and_then(Value::as_str) else {
        return;
    };
    let Some(event) = payload.get("event") else {
        return;
    };
    if !crate::sidechat::is_usage_event(event) {
        return;
    }
    let known = state
        .side_origins
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .get(session_id)
        .cloned();
    let side = if let Some(side) = known {
        side
    } else {
        let Ok(link) = crate::plugin_shell::link_of(state) else {
            return;
        };
        let max_file_bytes = crate::plugin_shell::max_file_bytes(&link);
        let services = crate::plugin_shell::services_for(&link, max_file_bytes);
        let side = crate::sidechat::side_parent_of(&services, session_id);
        state
            .side_origins
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .insert(session_id.to_owned(), side.clone());
        side
    };
    let Some((parent, created_at)) = side else {
        return;
    };
    let Ok(link) = crate::plugin_shell::link_of(state) else {
        return;
    };
    let max_file_bytes = crate::plugin_shell::max_file_bytes(&link);
    let services = crate::plugin_shell::services_for(&link, max_file_bytes);
    crate::sidechat::record_side_conversation(&services, session_id, &parent, created_at);
}
