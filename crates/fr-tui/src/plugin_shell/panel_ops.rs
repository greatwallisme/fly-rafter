use super::{FollowBatch, HostLink, WorkerRequest};
use crate::model::InfoPanel;
use crate::model::JobOutputPreview;
use crate::model::JobRow;
use crate::model::Level;
use crate::model::Model;
use crate::model::SecretPrompt;
use crate::picker::Picker;
use crate::picker::PickerKind;
use crate::picker::PickerRow;
use serde_json::Value;
use serde_json::json;
use tokio::sync::mpsc::Sender;

/// Starts a live follow preview and asks the worker to open the stream.
pub(super) fn begin_job_follow(model: &mut Model, requests: &Sender<WorkerRequest>, id: &str) {
    let row = model.jobs.iter().find(|row| row.id == id).cloned();
    model.preview_search = None;
    model.job_output = Some(JobOutputPreview::begin_follow(id, row.as_ref()));
    if requests
        .try_send(WorkerRequest::StartFollow(id.to_owned()))
        .is_err()
    {
        model.job_output = None;
        model.notice(
            "Job output failed: the background worker queue is full.".to_owned(),
            Level::Error,
        );
    }
}

/// Requests a kill for one job, marking live rows stopping immediately.
pub(super) fn request_kill_job(model: &mut Model, requests: &Sender<WorkerRequest>, id: &str) {
    let previous_status = if let Some(row) = model.jobs.iter().find(|row| row.id == id).cloned() {
        if !row.is_live() {
            model.notice(
                format!("Job {} already finished ({}).", row.id, row.status),
                Level::Info,
            );
            return;
        }
        if let Some(entry) = model.jobs.iter_mut().find(|entry| entry.id == id) {
            "stopping".clone_into(&mut entry.status);
        }
        model.sort_jobs();
        row.status
    } else {
        String::new()
    };
    if requests
        .try_send(WorkerRequest::KillJob {
            id: id.to_owned(),
            previous_status: previous_status.clone(),
        })
        .is_err()
    {
        if !previous_status.is_empty()
            && let Some(entry) = model.jobs.iter_mut().find(|entry| entry.id == id)
        {
            entry.status = previous_status;
            model.sort_jobs();
        }
        model.notice(
            "Job kill failed: the background worker queue is full.".to_owned(),
            Level::Error,
        );
    }
}

/// Requests removal for one or more settled jobs, marking nothing
/// optimistically: the worker confirms each `jobs REMOVE` and refreshes
/// the visible list.
pub(super) fn request_remove_jobs(
    model: &mut Model,
    requests: &Sender<WorkerRequest>,
    ids: Vec<String>,
) {
    if ids.is_empty() {
        model.notice("No finished jobs to remove.".to_owned(), Level::Info);
        return;
    }
    if requests
        .try_send(WorkerRequest::RemoveJobs { ids })
        .is_err()
    {
        model.notice(
            "Job remove failed: the background worker queue is full.".to_owned(),
            Level::Error,
        );
    }
}

/// Fetches the caller-visible background-job rows into the `/jobs` panel.
#[cfg(test)]
pub(super) fn fetch_jobs(link: &HostLink, model: &mut Model) -> Result<(), String> {
    let rows = fetch_jobs_list(link, &model.session_id)?;
    model.set_jobs(rows);
    Ok(())
}

/// Opens one job's assembled retained output in the read-only preview.
#[cfg(test)]
pub(super) fn fetch_job_output(link: &HostLink, model: &mut Model, id: &str) -> Result<(), String> {
    use fr_wire::services::jobs;
    let payload = json!({ "id": id, "caller": model.session_id, "from": 0 });
    let bytes = serde_json::to_vec(&payload).map_err(|error| error.to_string())?;
    let reply = link.require(jobs::SERVICE_NAME, jobs::METHOD_READ_AT, &bytes)?;
    let value: Value =
        serde_json::from_slice(&reply).map_err(|error| format!("job read decode: {error}"))?;
    let mut text = String::new();
    if let Some(chunks) = value.get("chunks").and_then(Value::as_array) {
        for chunk in chunks {
            if let Some(part) = chunk.get("text").and_then(Value::as_str) {
                text.push_str(part);
            }
        }
    }
    let label = value
        .pointer("/job/label")
        .and_then(Value::as_str)
        .filter(|label| !label.is_empty())
        .unwrap_or(id);
    let mut lines: Vec<String> = text.lines().map(str::to_owned).collect();
    if lines.is_empty() {
        lines.push("(no retained output)".to_owned());
    }
    let start = lines.len().saturating_sub(2_000);
    let lines = lines.split_off(start);
    model.preview_search = None;
    let mut preview = crate::model::JobOutputPreview::snapshot(id, label, lines);
    preview.follow_closed = true;
    model.job_output = Some(preview);
    Ok(())
}

/// Kills one job as the current session's caller (the human kill).
#[cfg(test)]
pub(super) fn kill_job(link: &HostLink, model: &Model, id: &str) -> Result<(), String> {
    use fr_wire::services::jobs;
    let payload = json!({
        "id": id,
        "caller": model.session_id,
        "reason": "cancelled by the user",
    });
    let bytes = serde_json::to_vec(&payload).map_err(|error| error.to_string())?;
    link.require(jobs::SERVICE_NAME, jobs::METHOD_KILL, &bytes)
        .map(|_reply| ())
}

/// Runs one `/jobs` command: list/open the panel, preview one output, or
/// kill one job (then refresh the panel).
#[cfg(test)]
pub(super) fn run_jobs_command(
    link: &HostLink,
    model: &mut Model,
    args: &[String],
) -> Result<Option<String>, String> {
    match args {
        [] => {
            fetch_jobs(link, model)?;
            model.job_panel = true;
            Ok(None)
        }
        [verb, id] if verb == "show" => {
            fetch_job_output(link, model, id)?;
            Ok(None)
        }
        [verb, id] if verb == "kill" => {
            kill_job(link, model, id)?;
            fetch_jobs(link, model)?;
            model.job_panel = true;
            Ok(Some(format!("Job {id} kill requested.")))
        }
        [verb, id] if verb == "remove" => {
            remove_job_with_session(link, &model.session_id, id)?;
            fetch_jobs(link, model)?;
            Ok(Some(format!("Job {id} removed.")))
        }
        [verb] if verb == "clear" => {
            let ids: Vec<String> = model
                .jobs
                .iter()
                .filter(|row| !row.is_live())
                .map(|row| row.id.clone())
                .collect();
            for id in &ids {
                remove_job_with_session(link, &model.session_id, id)?;
            }
            fetch_jobs(link, model)?;
            Ok(Some(format!("Removed {} finished job(s).", ids.len())))
        }
        [verb] if verb == "kill" || verb == "show" || verb == "remove" => {
            Err(format!("/jobs {verb} needs a job id."))
        }
        _ => Err("/jobs takes [kill|show|remove] <id> or clear only.".to_owned()),
    }
}

/// Opens the read-only plugin inventory (`/plugins`).
pub(super) fn show_plugins(link: &HostLink, model: &mut Model) -> Result<(), String> {
    use fr_wire::services::plugin_inventory;
    let reply = link.require(
        plugin_inventory::SERVICE_NAME,
        plugin_inventory::METHOD_LIST,
        b"{}",
    )?;
    let value: Value = serde_json::from_slice(&reply)
        .map_err(|error| format!("plugin inventory decode failed: {error}"))?;
    let entries = value
        .get("entries")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    if entries.is_empty() {
        model.notice(
            "No plugin rows are available in this profile.".to_owned(),
            Level::Info,
        );
        return Ok(());
    }
    let mut lines = Vec::with_capacity(entries.len().min(500) + 1);
    lines.push(format!("{} plugin row(s)", entries.len()));
    for entry in entries.iter().take(500) {
        let id = entry.get("entryId").and_then(Value::as_str).unwrap_or("?");
        let name = entry
            .get("moduleName")
            .and_then(Value::as_str)
            .unwrap_or("?");
        let enabled = entry
            .get("enabled")
            .and_then(Value::as_bool)
            .unwrap_or(false);
        lines.push(format!(
            "{} · {} · {}",
            id,
            name,
            if enabled { "enabled" } else { "disabled" }
        ));
    }
    model.preview_search = None;
    model.info_panel = Some(InfoPanel {
        title: "Plugins".to_owned(),
        lines,
        scroll: 0,
    });
    Ok(())
}

/// Opens the read-only active-MCP list (`/mcp`).
pub(super) fn show_mcp(link: &HostLink, model: &mut Model) -> Result<(), String> {
    use fr_wire::services::mcp_resources;
    let reply = link.require(
        mcp_resources::SERVICE_NAME,
        mcp_resources::METHOD_LIST_SERVERS,
        &json!({ "sessionId": model.session_id })
            .to_string()
            .into_bytes(),
    )?;
    let value: Value = serde_json::from_slice(&reply)
        .map_err(|error| format!("MCP server list decode failed: {error}"))?;
    let servers = value
        .get("servers")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    if servers.is_empty() {
        model.notice(
            "No MCP servers are active in this session.".to_owned(),
            Level::Info,
        );
        return Ok(());
    }
    let mut lines = Vec::with_capacity(servers.len() + 1);
    lines.push(format!("{} active MCP server(s)", servers.len()));
    for server in &servers {
        if let Some(name) = server.as_str() {
            lines.push(format!("mcp · {name}"));
        }
    }
    model.preview_search = None;
    model.info_panel = Some(InfoPanel {
        title: "MCP servers".to_owned(),
        lines,
        scroll: 0,
    });
    Ok(())
}

/// Opens the settings namespace picker or renders one namespace.
pub(super) fn run_config(
    link: &HostLink,
    model: &mut Model,
    args: &[String],
) -> Result<(), String> {
    match args {
        [] => {
            let picker = config_picker(link)?;
            if picker.rows.is_empty() {
                model.notice(
                    "No configurable settings namespaces.".to_owned(),
                    Level::Info,
                );
            } else {
                model.open_picker(picker);
            }
            Ok(())
        }
        [namespace] => show_config_namespace(link, model, namespace),
        _ => Err("/config takes at most one namespace.".to_owned()),
    }
}

/// Builds the namespace picker from `settings LIST_NAMESPACES`.
pub(super) fn config_picker(link: &HostLink) -> Result<Picker, String> {
    use fr_wire::services::settings;
    let reply = link.require(
        settings::SERVICE_NAME,
        settings::METHOD_LIST_NAMESPACES,
        b"{}",
    )?;
    let value: Value = serde_json::from_slice(&reply)
        .map_err(|error| format!("settings describe decode failed: {error}"))?;
    let rows = value
        .get("namespaces")
        .and_then(Value::as_array)
        .map(|namespaces| {
            namespaces
                .iter()
                .filter_map(|namespace| {
                    let ns = namespace.get("ns")?.as_str()?.to_owned();
                    let revision = namespace
                        .get("revision")
                        .and_then(Value::as_u64)
                        .unwrap_or(0);
                    Some(PickerRow::new(
                        ns.clone(),
                        ns,
                        format!("revision {revision}"),
                    ))
                })
                .collect()
        })
        .unwrap_or_default();
    Ok(Picker::new(PickerKind::Config, "Settings namespaces", rows))
}

/// Renders one settings namespace's redacted view.
pub(super) fn show_config_namespace(
    link: &HostLink,
    model: &mut Model,
    namespace: &str,
) -> Result<(), String> {
    use fr_wire::services::settings;
    let reply = link.require(
        settings::SERVICE_NAME,
        settings::METHOD_LIST_NAMESPACES,
        b"{}",
    )?;
    let value: Value = serde_json::from_slice(&reply)
        .map_err(|error| format!("settings describe decode failed: {error}"))?;
    let view = value
        .get("namespaces")
        .and_then(Value::as_array)
        .and_then(|namespaces| {
            namespaces
                .iter()
                .find(|entry| entry.get("ns").and_then(Value::as_str) == Some(namespace))
        })
        .ok_or_else(|| format!("settings namespace \"{namespace}\" is not configurable"))?;
    let mut lines = vec![
        format!("namespace: {namespace}"),
        format!(
            "revision: {}",
            view.get("revision").and_then(Value::as_u64).unwrap_or(0)
        ),
    ];
    for (label, key) in [("value", "value"), ("base", "base"), ("user", "user")] {
        lines.push(format!("{label}:"));
        lines.push(
            serde_json::to_string_pretty(view.get(key).unwrap_or(&Value::Null))
                .unwrap_or_else(|_| "null".to_owned()),
        );
    }
    model.preview_search = None;
    model.info_panel = Some(InfoPanel {
        title: format!("Config · {namespace}"),
        lines,
        scroll: 0,
    });
    Ok(())
}

/// Opens the credential prompt or reports the built-in refs.
pub(super) fn run_key(link: &HostLink, model: &mut Model, args: &[String]) -> Result<(), String> {
    use fr_wire::services::credentials;
    match args {
        [] => {
            let refs = ["DEEPSEEK_API_KEY", "OPENAI_API_KEY", "ANTHROPIC_API_KEY"];
            let mut lines = vec!["Provider credentials".to_owned()];
            for reference in refs {
                let reply = link.require(
                    credentials::SERVICE_NAME,
                    credentials::METHOD_DESCRIBE,
                    &json!({ "ref": reference }).to_string().into_bytes(),
                )?;
                let value: Value = serde_json::from_slice(&reply)
                    .map_err(|error| format!("credential describe decode failed: {error}"))?;
                let configured = value
                    .get("configured")
                    .and_then(Value::as_bool)
                    .unwrap_or(false);
                let source = value
                    .get("source")
                    .and_then(Value::as_str)
                    .unwrap_or("none");
                lines.push(format!(
                    "{} · {} · source {source}",
                    reference,
                    if configured { "set" } else { "unset" }
                ));
            }
            lines.push("Use /key <ref> to store a value; /key unset <ref> removes it.".to_owned());
            model.preview_search = None;
            model.info_panel = Some(InfoPanel {
                title: "Credentials".to_owned(),
                lines,
                scroll: 0,
            });
            Ok(())
        }
        [verb, reference] if verb == "unset" => {
            link.require(
                credentials::SERVICE_NAME,
                credentials::METHOD_UNSET,
                &json!({ "ref": reference }).to_string().into_bytes(),
            )?;
            model.notice(format!("Credential removed for {reference}."), Level::Info);
            Ok(())
        }
        [reference] => {
            model.secret_prompt = Some(SecretPrompt {
                reference: reference.clone(),
                value: String::new(),
            });
            model.secret_caret = None;
            model.secret_reveal = false;
            Ok(())
        }
        _ => Err("/key takes [<ref>|unset <ref>].".to_owned()),
    }
}

/// Stores one masked prompt value and clears the model slot.
pub(super) fn store_credential(link: &HostLink, reference: &str, value: &str) -> (String, bool) {
    use fr_wire::services::credentials;
    match link.require(
        credentials::SERVICE_NAME,
        credentials::METHOD_SET,
        &json!({ "ref": reference, "value": value })
            .to_string()
            .into_bytes(),
    ) {
        Ok(_) => (format!("Credential stored for {reference}."), true),
        Err(error) => (format!("Credential store failed: {error}"), false),
    }
}

/// The `/schedule delete|history` picker: this session's active reminders.
///
/// The id is an opaque service key; the operator chooses by title and
/// scheduled time instead of copying it out of a notice.
pub(super) fn schedule_picker(
    link: &HostLink,
    model: &Model,
    kind: PickerKind,
) -> Result<Picker, String> {
    use fr_wire::services::schedule;
    let request = json!({ "sessionId": model.session_id });
    let value = schedule_call(link, schedule::METHOD_LIST, &request)?;
    let records = value
        .get("records")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    let rows = records
        .iter()
        .filter_map(|record| {
            let id = record.get("id").and_then(Value::as_str)?;
            let title = record
                .get("title")
                .and_then(Value::as_str)
                .filter(|title| !title.trim().is_empty())
                .unwrap_or("(untitled reminder)");
            let kind_label = record.get("kind").and_then(Value::as_str).unwrap_or("?");
            let at = record
                .get("scheduledAt")
                .and_then(Value::as_str)
                .unwrap_or("");
            Some(PickerRow::new(
                id,
                title,
                format!("{kind_label} · {at} · {id}"),
            ))
        })
        .collect();
    let title = if kind == PickerKind::ScheduleDelete {
        "Delete a reminder"
    } else {
        "Reminder delivery history"
    };
    Ok(Picker::new(kind, title, rows))
}

/// The `/schedule` command: list this session's active reminders, the full
/// catalog, one task's delivery history, or delete one task.
#[expect(
    clippy::too_many_lines,
    reason = "the /schedule subcommands share one wire dispatch and render table"
)]
pub(super) fn schedule_notice(link: &HostLink, model: &Model, args: &[String]) -> (String, bool) {
    use fr_wire::services::schedule;
    let verb = args.first().map_or("list", String::as_str);
    let rest = args.get(1..).unwrap_or(&[]);
    match verb {
        "list" | "" => {
            if !rest.is_empty() {
                return ("/schedule list takes no arguments.".to_owned(), false);
            }
            let request = json!({ "sessionId": model.session_id });
            match schedule_call(link, schedule::METHOD_LIST, &request) {
                Ok(value) => {
                    let records = value
                        .get("records")
                        .and_then(Value::as_array)
                        .cloned()
                        .unwrap_or_default();
                    if records.is_empty() {
                        return ("No active reminders for this session.".to_owned(), true);
                    }
                    let mut lines = vec!["Active reminders for this session:".to_owned()];
                    for record in &records {
                        lines.push(format!("  {}", schedule_row(record)));
                    }
                    lines.push(
                        "Use /schedule history (picker), /schedule delete (picker), or /schedule catalog."
                            .to_owned(),
                    );
                    (lines.join("\n"), true)
                }
                Err(error) => (format!("Schedule list failed: {error}"), false),
            }
        }
        "catalog" => {
            if !rest.is_empty() {
                return ("/schedule catalog takes no arguments.".to_owned(), false);
            }
            match schedule_call(link, schedule::METHOD_CATALOG, &json!({})) {
                Ok(value) => {
                    let entries = value
                        .get("entries")
                        .and_then(Value::as_array)
                        .cloned()
                        .unwrap_or_default();
                    if entries.is_empty() {
                        return ("No reminders are stored.".to_owned(), true);
                    }
                    let mut lines = vec!["All stored reminders:".to_owned()];
                    for entry in &entries {
                        let status = entry
                            .get("status")
                            .and_then(Value::as_str)
                            .unwrap_or("unknown");
                        let session = entry
                            .get("sessionId")
                            .and_then(Value::as_str)
                            .unwrap_or("?");
                        lines.push(format!(
                            "  {} [{}] ({session})",
                            schedule_row(entry),
                            status
                        ));
                    }
                    (lines.join("\n"), true)
                }
                Err(error) => (format!("Schedule catalog failed: {error}"), false),
            }
        }
        "history" => {
            let Some(id) = rest.first() else {
                return ("/schedule history needs a reminder id.".to_owned(), false);
            };
            let limit = rest
                .get(1)
                .map_or(Ok(10), |limit| limit.parse::<u64>())
                .unwrap_or(10)
                .clamp(1, 100);
            let request = json!({
                "sessionId": model.session_id,
                "id": id,
                "limit": limit,
            });
            match schedule_call(link, schedule::METHOD_HISTORY, &request) {
                Ok(value) => {
                    if let Some(code) = value.get("code").and_then(Value::as_str) {
                        return (format!("Schedule history failed: {code}"), false);
                    }
                    let records = value
                        .get("records")
                        .and_then(Value::as_array)
                        .cloned()
                        .unwrap_or_default();
                    if records.is_empty() {
                        return (format!("Reminder {id} has no deliveries yet."), true);
                    }
                    let mut lines = vec![format!("Delivery history for {id}:")];
                    for record in &records {
                        lines.push(format!("  {}", delivery_row(record)));
                    }
                    (lines.join("\n"), true)
                }
                Err(error) => (format!("Schedule history failed: {error}"), false),
            }
        }
        "delete" => {
            let Some(id) = rest.first() else {
                return ("/schedule delete needs a reminder id.".to_owned(), false);
            };
            let request = json!({ "sessionId": model.session_id, "id": id });
            match schedule_call(link, schedule::METHOD_DELETE, &request) {
                Ok(value) => {
                    if value.get("deleted").and_then(Value::as_bool) == Some(true) {
                        (format!("Reminder deleted: {id}"), true)
                    } else {
                        let code = value
                            .get("code")
                            .and_then(Value::as_str)
                            .unwrap_or("schedule_not_found");
                        (format!("Schedule delete failed: {code}"), false)
                    }
                }
                Err(error) => (format!("Schedule delete failed: {error}"), false),
            }
        }
        other => (
            format!(
                "Unknown /schedule subcommand \"{other}\". Usage: /schedule [list|catalog|history <id> [limit]|delete <id>]"
            ),
            false,
        ),
    }
}

/// One schedule service call over the wire.
pub(super) fn schedule_call(
    link: &HostLink,
    method: u32,
    request: &Value,
) -> Result<Value, String> {
    let bytes = serde_json::to_vec(request).map_err(|error| error.to_string())?;
    let reply = link.require(fr_wire::services::schedule::SERVICE_NAME, method, &bytes)?;
    serde_json::from_slice(&reply).map_err(|error| error.to_string())
}

/// One reminder row (`id · title · kind · scheduledAt`).
pub(super) fn schedule_row(record: &Value) -> String {
    let id = record.get("id").and_then(Value::as_str).unwrap_or("?");
    let title = record.get("title").and_then(Value::as_str).unwrap_or("");
    let kind = record.get("kind").and_then(Value::as_str).unwrap_or("?");
    let at = record
        .get("scheduledAt")
        .and_then(Value::as_str)
        .unwrap_or("");
    format!("{id} · {title} · {kind} · {at}")
}

/// One delivery history row (the receipt's time and message id).
pub(super) fn delivery_row(record: &Value) -> String {
    let at = record
        .pointer("/receipt/deliveredAt")
        .or_else(|| record.pointer("/receipt/scheduledAt"))
        .and_then(Value::as_str)
        .unwrap_or("");
    let message = record
        .pointer("/receipt/messageId")
        .and_then(Value::as_str)
        .unwrap_or("");
    let prompt = record.get("prompt").and_then(Value::as_str).unwrap_or("");
    format!("{at} · message {message} · {prompt}")
}

/// Converts a JS-safe integer-valued f64 timestamp into epoch milliseconds.
#[expect(
    clippy::cast_possible_truncation,
    reason = "wire epoch milliseconds are JS safe integers; the rounded value fits i64"
)]
pub(super) const fn wire_epoch_ms(value: f64) -> i64 {
    value.round() as i64
}

/// Converts a JS-safe non-negative f64 count into u64.
#[expect(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    reason = "wire byte totals are non-negative JS safe integers"
)]
pub(super) const fn wire_u64(value: f64) -> u64 {
    value.max(0.0).round() as u64
}

/// Parses one job projection accepting both `snake_case` (`JobView`) and
/// camelCase (`web_projection`) wire spellings.
pub(super) fn parse_job_row(value: &Value) -> Option<JobRow> {
    let id = value.get("id")?.as_str()?.to_owned();
    let output_total = value
        .pointer("/output/total")
        .and_then(Value::as_f64)
        .map_or(0, wire_u64);
    let started_at = value
        .get("startedAt")
        .or_else(|| value.get("started_at"))
        .and_then(Value::as_f64)
        .map(wire_epoch_ms);
    let finished_at = value
        .get("finishedAt")
        .or_else(|| value.get("finished_at"))
        .and_then(Value::as_f64)
        .map(wire_epoch_ms);
    Some(JobRow {
        id,
        kind: value
            .get("kind")
            .and_then(Value::as_str)
            .unwrap_or("job")
            .to_owned(),
        label: value
            .get("label")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_owned(),
        status: value
            .get("status")
            .and_then(Value::as_str)
            .unwrap_or("unknown")
            .to_owned(),
        progress: value
            .get("progress")
            .and_then(Value::as_str)
            .map(str::to_owned),
        detail: value
            .get("detail")
            .and_then(Value::as_str)
            .map(str::to_owned),
        started_at,
        finished_at,
        output_total,
    })
}

/// Fetches the caller-visible job baseline through `jobs LIST`.
pub(super) fn fetch_jobs_list(link: &HostLink, session: &str) -> Result<Vec<JobRow>, String> {
    use fr_wire::services::jobs;
    let payload = json!({ "caller": session });
    let bytes = serde_json::to_vec(&payload).map_err(|error| error.to_string())?;
    let reply = link.require(jobs::SERVICE_NAME, jobs::METHOD_LIST, &bytes)?;
    let value: Value =
        serde_json::from_slice(&reply).map_err(|error| format!("jobs reply decode: {error}"))?;
    Ok(value
        .get("jobs")
        .and_then(Value::as_array)
        .map(|rows| rows.iter().filter_map(parse_job_row).collect())
        .unwrap_or_default())
}

/// Subscribes the jobs lifecycle feed for one session.
pub(super) fn lifecycle_subscribe(link: &HostLink, session: &str) -> Result<(u64, u64), String> {
    use fr_wire::services::jobs;
    let bytes =
        serde_json::to_vec(&json!({ "sessionId": session })).map_err(|error| error.to_string())?;
    let reply = link.require(jobs::SERVICE_NAME, jobs::METHOD_LIFECYCLE_SUBSCRIBE, &bytes)?;
    let value: Value = serde_json::from_slice(&reply)
        .map_err(|error| format!("jobs lifecycle subscribe decode: {error}"))?;
    let token = value
        .get("token")
        .and_then(Value::as_u64)
        .ok_or_else(|| "jobs lifecycle subscribe reply lacks token".to_owned())?;
    let cursor = value.get("cursor").and_then(Value::as_u64).unwrap_or(0);
    Ok((token, cursor))
}

/// Polls one jobs lifecycle feed generation for changed rows.
pub(super) fn lifecycle_rows(
    link: &HostLink,
    session: &str,
    token: u64,
    cursor: u64,
) -> Result<(bool, u64, Vec<JobRow>), String> {
    use fr_wire::services::jobs;
    let bytes = serde_json::to_vec(&json!({
        "token": token,
        "cursor": cursor,
        "sessionId": session,
    }))
    .map_err(|error| error.to_string())?;
    let reply = link.require(jobs::SERVICE_NAME, jobs::METHOD_ROWS, &bytes)?;
    let value: Value =
        serde_json::from_slice(&reply).map_err(|error| format!("jobs rows decode: {error}"))?;
    let changed = value
        .get("changed")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    let next = value
        .get("cursor")
        .and_then(Value::as_u64)
        .unwrap_or(cursor);
    let rows = value
        .get("rows")
        .and_then(Value::as_array)
        .map(|rows| rows.iter().filter_map(parse_job_row).collect())
        .unwrap_or_default();
    Ok((changed, next, rows))
}

/// Opens one live follow generation and returns `(token, opened job)`.
pub(super) fn open_job_follow(
    link: &HostLink,
    session: &str,
    id: &str,
) -> Result<(u64, JobRow), String> {
    use fr_wire::services::jobs;
    let bytes = serde_json::to_vec(&json!({ "sessionId": session, "jobId": id }))
        .map_err(|error| error.to_string())?;
    let reply = link.require(jobs::SERVICE_NAME, jobs::METHOD_FOLLOW_OPEN, &bytes)?;
    let value: Value = serde_json::from_slice(&reply)
        .map_err(|error| format!("job follow open decode: {error}"))?;
    if let Some(error) = value.get("error") {
        let message = error
            .get("message")
            .and_then(Value::as_str)
            .unwrap_or("job follow refused");
        return Err(message.to_owned());
    }
    let token = value
        .get("token")
        .and_then(Value::as_u64)
        .ok_or_else(|| "job follow open reply lacks token".to_owned())?;
    let opened = value.get("opened").cloned().unwrap_or(Value::Null);
    let job = parse_job_row(&opened).unwrap_or_else(|| JobRow {
        id: id.to_owned(),
        kind: "job".to_owned(),
        label: String::new(),
        status: "running".to_owned(),
        progress: None,
        detail: None,
        started_at: None,
        finished_at: None,
        output_total: 0,
    });
    Ok((token, job))
}

/// Polls one follow generation once and coalesces output chunks/status.
pub(super) fn poll_job_follow(link: &HostLink, token: u64) -> Result<FollowBatch, String> {
    use fr_wire::services::jobs;
    let bytes =
        serde_json::to_vec(&json!({ "token": token })).map_err(|error| error.to_string())?;
    let reply = link.require(jobs::SERVICE_NAME, jobs::METHOD_FOLLOW_POLL, &bytes)?;
    let value: Value = serde_json::from_slice(&reply)
        .map_err(|error| format!("job follow poll decode: {error}"))?;
    let mut text = String::new();
    let mut lossy = false;
    let mut job = None;
    if let Some(frames) = value.get("frames").and_then(Value::as_array) {
        for frame in frames {
            match frame.get("type").and_then(Value::as_str) {
                Some("output") => {
                    if frame.get("lossy").and_then(Value::as_bool) == Some(true) {
                        lossy = true;
                    }
                    for chunk in frame
                        .get("chunks")
                        .and_then(Value::as_array)
                        .into_iter()
                        .flatten()
                    {
                        if let Some(part) = chunk.get("text").and_then(Value::as_str) {
                            text.push_str(part);
                        }
                    }
                }
                Some("status") => {
                    if let Some(view) = frame.get("job").filter(|value| value.is_object()) {
                        job = parse_job_row(view);
                    }
                }
                _ => {}
            }
        }
    }
    Ok(FollowBatch {
        text,
        lossy,
        closed: value
            .get("closed")
            .and_then(Value::as_bool)
            .unwrap_or(false),
        cursor: value.get("cursor").and_then(Value::as_u64).unwrap_or(0),
        job,
    })
}

/// Executes one human kill for a job.
pub(super) fn kill_job_with_session(
    link: &HostLink,
    session: &str,
    id: &str,
) -> Result<(), String> {
    use fr_wire::services::jobs;
    let bytes = serde_json::to_vec(&json!({
        "id": id,
        "caller": session,
        "reason": "cancelled by the user",
    }))
    .map_err(|error| error.to_string())?;
    link.require(jobs::SERVICE_NAME, jobs::METHOD_KILL, &bytes)
        .map(|_reply| ())
}

/// Drops one settled job record through `jobs REMOVE`.
pub(super) fn remove_job_with_session(
    link: &HostLink,
    session: &str,
    id: &str,
) -> Result<(), String> {
    use fr_wire::services::jobs;
    let bytes = serde_json::to_vec(&json!({
        "id": id,
        "caller": session,
    }))
    .map_err(|error| error.to_string())?;
    link.require(jobs::SERVICE_NAME, jobs::METHOD_REMOVE, &bytes)
        .map(|_reply| ())
}

/// Fetches the active reminder count and nearest scheduled instant.
pub(super) fn fetch_schedule_snapshot(
    link: &HostLink,
    session: &str,
) -> Result<(usize, Option<i64>), String> {
    use fr_wire::services::schedule;
    let bytes =
        serde_json::to_vec(&json!({ "sessionId": session })).map_err(|error| error.to_string())?;
    let reply = link.require(schedule::SERVICE_NAME, schedule::METHOD_LIST, &bytes)?;
    let value: Value =
        serde_json::from_slice(&reply).map_err(|error| format!("schedule list decode: {error}"))?;
    if let Some(error) = value.get("message").and_then(Value::as_str) {
        return Err(error.to_owned());
    }
    let records = value
        .get("records")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    let next = records
        .iter()
        .filter_map(|record| record.get("scheduledAt").and_then(Value::as_str))
        .filter_map(parse_utc_instant_ms)
        .min();
    Ok((records.len(), next))
}

/// Fetches the latest workspace-changes total for one durable marker.
pub(super) fn fetch_changes_total(
    link: &HostLink,
    session: &str,
    seq: u64,
) -> Result<Option<usize>, String> {
    use fr_wire::services::workspace_changes;
    let bytes = serde_json::to_vec(&json!({ "sessionId": session, "seq": seq }))
        .map_err(|error| error.to_string())?;
    let reply = link.require(
        workspace_changes::SERVICE_NAME,
        workspace_changes::METHOD_SUMMARY,
        &bytes,
    )?;
    let value: Value = serde_json::from_slice(&reply)
        .map_err(|error| format!("workspace changes decode: {error}"))?;
    let total = value
        .pointer("/summary/total")
        .and_then(Value::as_u64)
        .and_then(|total| usize::try_from(total).ok())
        .filter(|total| *total > 0);
    Ok(total)
}

/// Parses a canonical UTC instant (`YYYY-MM-DDTHH:MM:SS.mmmZ`) into epoch ms.
pub(super) fn parse_utc_instant_ms(text: &str) -> Option<i64> {
    if !text.is_ascii() || text.len() != 24 || !text.ends_with('Z') {
        return None;
    }
    let year: i64 = text.get(0..4)?.parse().ok()?;
    let month: i64 = text.get(5..7)?.parse().ok()?;
    let day: i64 = text.get(8..10)?.parse().ok()?;
    let hour: i64 = text.get(11..13)?.parse().ok()?;
    let minute: i64 = text.get(14..16)?.parse().ok()?;
    let second: i64 = text.get(17..19)?.parse().ok()?;
    let millis: i64 = text.get(20..23)?.parse().ok()?;
    if !(1..=12).contains(&month)
        || !(1..=31).contains(&day)
        || hour > 23
        || minute > 59
        || second > 59
    {
        return None;
    }
    let adjusted_year = year - i64::from(month <= 2);
    let era = if adjusted_year >= 0 {
        adjusted_year
    } else {
        adjusted_year - 399
    } / 400;
    let year_of_era = adjusted_year - era * 400;
    let adjusted_month = month + if month > 2 { -3 } else { 9 };
    let day_of_year = (153 * adjusted_month + 2) / 5 + day - 1;
    let day_of_era = year_of_era * 365 + year_of_era / 4 - year_of_era / 100 + day_of_year;
    let days = era * 146_097 + day_of_era - 719_468;
    Some(days * 86_400_000 + hour * 3_600_000 + minute * 60_000 + second * 1_000 + millis)
}
