// Rust guideline compliant 2026-11-01
//! The six model-facing terminal tools (dsh
//! `experimental/tool-terminal/index.ts`, one module per PRD 4.5).
//!
//! Owner identity comes from the executing call's agent; every PTY face
//! rides the [`crate::tools::TerminalSeams`] band. The background send
//! lowers onto the absorbed `sendBackground` arm (the closure cannot
//! cross the wire, so the job registration lives in the fr-shell
//! registry — the `shell.start` judgment). The dsh `exec.signal` abort
//! face has no wire carrier (the tool-abort channel ends at the
//! approval seam), so the foreground loop has no upstream-cancel arm —
//! the structured-deviation note rides the module contract.

use serde_json::{Value, json};

use crate::terminal_render::{
    RenderedSessionSnapshot, RenderedSessionStatus, bound_terminal_text, render_list, render_read,
    render_send, render_spawn,
};
use crate::tools::{BodyError, Seams, TerminalSeams};

/// The baked `enableRunInBackground` (the dsh default).
pub(crate) const BAKED_ENABLE_RUN_IN_BACKGROUND: bool = true;

/// The baked `maxResultBytes` cap (the dsh default; one complete
/// terminal or task-output result).
pub(crate) const BAKED_MAX_RESULT_BYTES: usize = 256 * 1024;

/// The smallest cap that preserves registry-issued PTY and job ids in
/// creation acknowledgements (the dsh `MIN_MAX_RESULT_BYTES`).
pub(crate) const MIN_MAX_RESULT_BYTES: usize = 64;

/// Largest exactly representable integer accepted from a config number.
const MAX_SAFE_INTEGER: f64 = 9_007_199_254_740_991.0;

/// The same safe-integer bound in integer form (the dsh `Number.isSafeInteger`).
const MAX_SAFE_INTEGER_U64: u64 = 9_007_199_254_740_991;

/// The `tool-terminal` row configuration (the merged `fr-tools-builtin`
/// row carries its two keys at the top level, kebab-case).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TerminalConfig {
    /// Whether `terminal_send` exposes and accepts `run_in_background`.
    pub enable_run_in_background: bool,
    /// Maximum UTF-8 bytes in one complete terminal or task-output result.
    pub max_result_bytes: usize,
}

impl Default for TerminalConfig {
    fn default() -> Self {
        Self {
            enable_run_in_background: BAKED_ENABLE_RUN_IN_BACKGROUND,
            max_result_bytes: BAKED_MAX_RESULT_BYTES,
        }
    }
}

impl TerminalConfig {
    /// Parses the terminal keys from the merged row config; `null` and
    /// omitted keys resolve to the dsh defaults.
    ///
    /// # Errors
    ///
    /// A text naming the offending field when a value has the wrong type
    /// or `max-result-bytes` is below the minimum cap.
    pub fn parse(config: &Value) -> Result<Self, String> {
        let root = match config {
            Value::Null => None,
            Value::Object(map) => Some(map),
            _ => return Err("tools-builtin: config must be an object or null".to_owned()),
        };
        let lookup = |key: &str| {
            root.and_then(|map| map.get(key))
                .filter(|value| !value.is_null())
        };
        let enable_run_in_background = match lookup("enable-run-in-background") {
            None => BAKED_ENABLE_RUN_IN_BACKGROUND,
            Some(Value::Bool(flag)) => *flag,
            Some(_) => {
                return Err(
                    "fr-tools-builtin config: enable-run-in-background must be a boolean"
                        .to_owned(),
                );
            }
        };
        let max_result_bytes = match lookup("max-result-bytes") {
            None => BAKED_MAX_RESULT_BYTES,
            Some(Value::Number(number)) => {
                let invalid = || {
                    "fr-tools-builtin config: max-result-bytes must be a safe integer of at least 64"
                        .to_owned()
                };
                let integer = if let Some(value) = number.as_u64() {
                    if value > MAX_SAFE_INTEGER_U64 {
                        return Err(invalid());
                    }
                    value
                } else {
                    let float = number.as_f64().ok_or_else(invalid)?;
                    if !float.is_finite()
                        || float.fract() != 0.0
                        || !(0.0..=MAX_SAFE_INTEGER).contains(&float)
                    {
                        return Err(invalid());
                    }
                    float
                        .to_string()
                        .parse::<u64>()
                        .map_err(|_detail| invalid())?
                };
                if integer < MIN_MAX_RESULT_BYTES as u64 {
                    return Err(invalid());
                }
                usize::try_from(integer).map_err(|_detail| invalid())?
            }
            Some(_) => {
                return Err(
                    "fr-tools-builtin config: max-result-bytes must be a safe integer of at least 64"
                        .to_owned(),
                );
            }
        };
        Ok(Self {
            enable_run_in_background,
            max_result_bytes,
        })
    }
}

/// One bounded slice of the send wait (the band discipline: the
/// consumer drives the slices; the terminal wait settles itself at the
/// session's own timeout, so the slice only bounds each wire hop).
pub(crate) const SEND_WAIT_SLICE_MS: u64 = 30_000;

/// The six tool names the finalize listener bounds (the shared
/// `finalizeContent` const in the dsh apply).
pub(crate) const TERMINAL_TOOL_NAMES: [&str; 6] = [
    "terminal_open",
    "terminal_send",
    "terminal_read",
    "terminal_signal",
    "terminal_close",
    "terminal_list",
];

/// The finalize listener's CPS pairing stash (the enter leg parks the
/// call and result; the exit leg consumes them — the jobs finalize
/// stash judgment).
///
/// The table stays separate so the two listener families cannot
/// cross-match tokens.
#[derive(Default)]
pub struct FinalizeParks {
    parks: std::sync::Mutex<std::collections::HashMap<u64, (Value, Value)>>,
}

impl std::fmt::Debug for FinalizeParks {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("FinalizeParks").finish_non_exhaustive()
    }
}

impl FinalizeParks {
    /// Parks one enter leg (the token identifies the pair).
    pub fn insert(&self, token: u64, call: Value, result: Value) {
        self.parks
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .insert(token, (call, result));
    }

    /// Takes one parked pair (the exit leg).
    pub fn remove(&self, token: u64) -> Option<(Value, Value)> {
        self.parks
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .remove(&token)
    }
}

/// The non-empty session id (dsh `sessionId`).
fn session_id(args: &Value) -> Result<String, BodyError> {
    let id = args
        .get("sessionId")
        .and_then(Value::as_str)
        .unwrap_or_default();
    if id.is_empty() {
        return Err(BodyError::plain("sessionId must be a non-empty string"));
    }
    Ok(id.to_owned())
}

/// The terminals band (fail-closed when the composition mounts none —
/// the attachment-store `None` arm; the baked composition declares the
/// injection, so production cannot reach this).
fn terminal_seams(seams: &dyn Seams) -> Result<&dyn TerminalSeams, BodyError> {
    seams
        .terminals()
        .ok_or_else(|| BodyError::plain("terminal tools require the terminals service"))
}

/// Resolves the open request's cwd against the session directory (the
/// node `path.resolve(cwd, arg)` shape: an absolute argument wins, a
/// relative one joins).
fn resolve_cwd(cwd: &str, arg: &str) -> String {
    if std::path::Path::new(arg).is_absolute() {
        arg.to_owned()
    } else {
        crate::tools::normalize_join(cwd, arg)
    }
}

/// The `terminal_open` body (dsh `execute`): type validation, the
/// working-directory ensure, and the resolved cwd join.
///
/// # Errors
///
/// The empty-type refusal, the missing-agent refusal, or the ensure /
/// spawn refusal family.
pub fn execute_open(seams: &dyn Seams, call: &Value) -> Result<Value, BodyError> {
    execute_open_with_config(seams, call, &TerminalConfig::default())
}

/// The `terminal_open` body with the uniform service dispatch signature.
///
/// # Errors
///
/// The empty-type refusal, the missing-agent refusal, or the ensure /
/// spawn refusal family.
pub fn execute_open_with_config(
    seams: &dyn Seams,
    call: &Value,
    _config: &TerminalConfig,
) -> Result<Value, BodyError> {
    let arguments = call.get("arguments").cloned().unwrap_or(Value::Null);
    let agent = call.get("agent").and_then(Value::as_str);
    let backend_type = arguments
        .get("type")
        .and_then(Value::as_str)
        .unwrap_or_default();
    if backend_type.is_empty() {
        return Err(BodyError::plain("type must be a non-empty string"));
    }
    let owner = agent
        .map(str::to_owned)
        .ok_or_else(|| BodyError::plain("terminal tools require an initiating agent"))?;
    let ensured = seams
        .working_directory_ensure(&owner)
        .map_err(BodyError::plain)?;
    let cwd = arguments
        .get("cwd")
        .and_then(Value::as_str)
        .map_or_else(|| ensured.clone(), |arg| resolve_cwd(&ensured, arg));
    let mut spec = json!({ "type": backend_type, "cwd": cwd });
    if let Some(name) = arguments.get("name").and_then(Value::as_str) {
        spec["name"] = json!(name);
    }
    terminal_seams(seams)?
        .spawn(&owner, &spec)
        .map_err(BodyError::plain)
}

/// The `terminal_send` body over the default configuration.
///
/// # Errors
///
/// The missing-agent or empty-session refusal, the disabled-background
/// refusal, or the terminals-band failure family.
pub fn execute_send(seams: &dyn Seams, call: &Value) -> Result<Value, BodyError> {
    execute_send_with_config(seams, call, &TerminalConfig::default())
}

/// The `terminal_send` body (dsh `execute`): the background arm lowers
/// onto the absorbed send job; the foreground arm drives the wait
/// slices to settlement.
///
/// # Errors
///
/// The missing-agent or empty-session refusal, the disabled-background
/// refusal, or the terminals-band failure family.
pub fn execute_send_with_config(
    seams: &dyn Seams,
    call: &Value,
    config: &TerminalConfig,
) -> Result<Value, BodyError> {
    let arguments = call.get("arguments").cloned().unwrap_or(Value::Null);
    let agent = call.get("agent").and_then(Value::as_str);
    let owner = agent
        .map(str::to_owned)
        .ok_or_else(|| BodyError::plain("terminal tools require an initiating agent"))?;
    let id = session_id(&arguments)?;
    let text = arguments
        .get("text")
        .and_then(Value::as_str)
        .unwrap_or_default();
    let submit = arguments
        .get("submit")
        .and_then(Value::as_bool)
        .unwrap_or(true);
    let terminals = terminal_seams(seams)?;
    if arguments.get("run_in_background").and_then(Value::as_bool) == Some(true) {
        if !config.enable_run_in_background {
            return Err(BodyError::plain(
                "background terminal sends are disabled by tool-terminal configuration",
            ));
        }
        // The dsh `ctx.get('jobs')` absence arm is structural: the
        // absorbed registration lives inside the terminals band (the
        // `shell.start` judgment), so the jobs face is always there.
        let label = format!("{id}: {}", if text.is_empty() { "(input)" } else { text });
        let reply = terminals
            .send_background(&json!({
                "owner": owner,
                "sessionId": id,
                "text": text,
                "submit": submit,
                "label": label,
                "callId": call.get("callId").cloned().unwrap_or(Value::Null),
                "rootCallId": call.get("rootCallId").cloned().unwrap_or(Value::Null),
                "outputLimitBytes": config.max_result_bytes,
            }))
            .map_err(BodyError::plain)?;
        let job_id = reply
            .get("jobId")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_owned();
        return Ok(json!({ "kind": "background", "jobId": job_id }));
    }
    terminals
        .start_send(&owner, &id, text, submit)
        .map_err(BodyError::plain)?;
    loop {
        let reply = terminals
            .send_wait(&owner, &id, SEND_WAIT_SLICE_MS)
            .map_err(BodyError::plain)?;
        if reply.get("settled").and_then(Value::as_bool) != Some(true) {
            continue;
        }
        return Ok(json!({
            "kind": "foreground",
            "viewport": reply.get("viewport").cloned().unwrap_or(Value::Null),
            "waitReason": reply.get("waitReason").cloned().unwrap_or(Value::Null),
            "sessionStatus": reply.get("sessionStatus").cloned().unwrap_or(Value::Null),
            "truncated": reply.get("truncated").cloned().unwrap_or(Value::Null),
        }));
    }
}

/// The `terminal_read` body (dsh `execute`): the bounded page.
///
/// # Errors
///
/// The empty-session refusal or the read refusal family.
pub fn execute_read(seams: &dyn Seams, call: &Value) -> Result<Value, BodyError> {
    execute_read_with_config(seams, call, &TerminalConfig::default())
}

/// The `terminal_read` body with the uniform service dispatch signature.
///
/// # Errors
///
/// The empty-session refusal or the read refusal family.
pub fn execute_read_with_config(
    seams: &dyn Seams,
    call: &Value,
    _config: &TerminalConfig,
) -> Result<Value, BodyError> {
    let arguments = call.get("arguments").cloned().unwrap_or(Value::Null);
    let agent = call.get("agent").and_then(Value::as_str);
    let owner = agent
        .map(str::to_owned)
        .ok_or_else(|| BodyError::plain("terminal tools require an initiating agent"))?;
    let id = session_id(&arguments)?;
    let offset = arguments.get("offset").and_then(Value::as_u64);
    let count = arguments.get("count").and_then(Value::as_u64);
    terminal_seams(seams)?
        .read(&owner, &id, offset, count)
        .map_err(BodyError::plain)
}

/// The `terminal_signal` body (dsh `execute`).
///
/// # Errors
///
/// The empty-session refusal or the signal refusal family.
pub fn execute_signal(seams: &dyn Seams, call: &Value) -> Result<Value, BodyError> {
    execute_signal_with_config(seams, call, &TerminalConfig::default())
}

/// The `terminal_signal` body with the uniform service dispatch signature.
///
/// # Errors
///
/// The empty-session refusal or the signal refusal family.
pub fn execute_signal_with_config(
    seams: &dyn Seams,
    call: &Value,
    _config: &TerminalConfig,
) -> Result<Value, BodyError> {
    let arguments = call.get("arguments").cloned().unwrap_or(Value::Null);
    let agent = call.get("agent").and_then(Value::as_str);
    let owner = agent
        .map(str::to_owned)
        .ok_or_else(|| BodyError::plain("terminal tools require an initiating agent"))?;
    let id = session_id(&arguments)?;
    let signal = arguments
        .get("signal")
        .and_then(Value::as_str)
        .unwrap_or_default();
    terminal_seams(seams)?
        .signal(&owner, &id, signal)
        .map_err(BodyError::plain)
}

/// The `terminal_close` body (dsh `execute`): the kill reply word
/// lowers onto the outcome vocabulary.
///
/// # Errors
///
/// The empty-session refusal or the kill refusal family.
pub fn execute_close(seams: &dyn Seams, call: &Value) -> Result<Value, BodyError> {
    execute_close_with_config(seams, call, &TerminalConfig::default())
}

/// The `terminal_close` body with the uniform service dispatch signature.
///
/// # Errors
///
/// The empty-session refusal or the kill refusal family.
pub fn execute_close_with_config(
    seams: &dyn Seams,
    call: &Value,
    _config: &TerminalConfig,
) -> Result<Value, BodyError> {
    let arguments = call.get("arguments").cloned().unwrap_or(Value::Null);
    let agent = call.get("agent").and_then(Value::as_str);
    let owner = agent
        .map(str::to_owned)
        .ok_or_else(|| BodyError::plain("terminal tools require an initiating agent"))?;
    let id = session_id(&arguments)?;
    let reply = terminal_seams(seams)?
        .kill(&owner, &id, "model request")
        .map_err(BodyError::plain)?;
    let closed = reply
        .get("closed")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    Ok(json!({
        "sessionId": id,
        "outcome": if closed { "closed" } else { "already-closing" },
    }))
}

/// The `terminal_list` body (dsh `execute`): the owner-filtered
/// snapshots array.
///
/// # Errors
///
/// The missing-agent refusal or the transport family.
pub fn execute_list(seams: &dyn Seams, call: &Value) -> Result<Value, BodyError> {
    execute_list_with_config(seams, call, &TerminalConfig::default())
}

/// The `terminal_list` body with the uniform service dispatch signature.
///
/// # Errors
///
/// The missing-agent refusal or the transport family.
pub fn execute_list_with_config(
    seams: &dyn Seams,
    call: &Value,
    _config: &TerminalConfig,
) -> Result<Value, BodyError> {
    let agent = call.get("agent").and_then(Value::as_str);
    let owner = agent
        .map(str::to_owned)
        .ok_or_else(|| BodyError::plain("terminal tools require an initiating agent"))?;
    let reply = terminal_seams(seams)?
        .list(&owner)
        .map_err(BodyError::plain)?;
    Ok(reply.get("sessions").cloned().unwrap_or_else(|| json!([])))
}

/// The shared finalize content (dsh `finalizeContent`): one complete
/// text block bounds against the result cap; anything else passes
/// through.
#[must_use]
pub fn finalize_terminal_content(call: &Value, result: &Value) -> Option<Vec<Value>> {
    finalize_terminal_content_with(call, result, BAKED_MAX_RESULT_BYTES)
}

/// The shared finalize content over an explicit result cap.
#[must_use]
pub fn finalize_terminal_content_with(
    call: &Value,
    result: &Value,
    max_result_bytes: usize,
) -> Option<Vec<Value>> {
    let name = call.get("name").and_then(Value::as_str)?;
    if !TERMINAL_TOOL_NAMES.contains(&name) {
        return None;
    }
    let content = result.get("content")?.as_array()?;
    if content.len() != 1 {
        return None;
    }
    let block = &content[0];
    if block.get("type").and_then(Value::as_str) != Some("text") {
        return None;
    }
    let raw = block.get("text")?.as_str()?;
    Some(vec![json!({
        "type": "text",
        "text": bound_terminal_text(raw, max_result_bytes),
    })])
}

/// Builds one snapshot projection from the wire shape (the render face
/// runs after the output schema validated; the fallbacks are the
/// degraded-shape hosts).
fn snapshot_fields(value: &Value) -> RenderedSessionSnapshot {
    let fallback_status =
        RenderedSessionStatus::from_wire(value.get("status").unwrap_or(&Value::Null))
            .unwrap_or(RenderedSessionStatus::Running);
    value
        .get("sessionId")
        .and_then(Value::as_str)
        .zip(value.get("type").and_then(Value::as_str))
        .map_or_else(
            || RenderedSessionSnapshot {
                session_id: String::new(),
                name: None,
                backend_type: String::new(),
                pid: None,
                status: fallback_status.clone(),
                control: None,
            },
            |(session_id, backend_type)| RenderedSessionSnapshot {
                session_id: session_id.to_owned(),
                name: value.get("name").and_then(Value::as_str).map(str::to_owned),
                backend_type: backend_type.to_owned(),
                pid: value
                    .get("pid")
                    .and_then(Value::as_u64)
                    .and_then(|pid| u32::try_from(pid).ok()),
                status: fallback_status.clone(),
                control: value
                    .get("control")
                    .and_then(Value::as_str)
                    .map(str::to_owned),
            },
        )
}

/// The `terminal_open` render (dsh `renderSpawn`) over the default cap.
#[must_use]
pub fn render_open(args: &Value, value: &Value) -> Vec<Value> {
    render_open_with_config(args, value, &TerminalConfig::default())
}

/// The `terminal_open` render over one resolved terminal configuration.
#[must_use]
pub fn render_open_with_config(
    _args: &Value,
    value: &Value,
    config: &TerminalConfig,
) -> Vec<Value> {
    let motd = value
        .get("motd")
        .and_then(Value::as_str)
        .unwrap_or_default();
    vec![json!({
        "type": "text",
        "text": render_spawn(&snapshot_fields(value), motd, config.max_result_bytes),
    })]
}

/// The `terminal_send` render over the default cap.
#[must_use]
pub fn render_send_value(args: &Value, value: &Value) -> Vec<Value> {
    render_send_value_with_config(args, value, &TerminalConfig::default())
}

/// The `terminal_send` render: the background acknowledgement or the
/// settled foreground template (dsh `output.render`).
#[must_use]
pub fn render_send_value_with_config(
    _args: &Value,
    value: &Value,
    config: &TerminalConfig,
) -> Vec<Value> {
    let text = if value.get("kind").and_then(Value::as_str) == Some("background") {
        format!(
            "started background job {}",
            value
                .get("jobId")
                .and_then(Value::as_str)
                .unwrap_or_default()
        )
    } else {
        let status =
            RenderedSessionStatus::from_wire(value.get("sessionStatus").unwrap_or(&Value::Null))
                .unwrap_or(RenderedSessionStatus::Running);
        render_send(
            value
                .get("viewport")
                .and_then(Value::as_str)
                .unwrap_or_default(),
            value
                .get("waitReason")
                .and_then(Value::as_str)
                .unwrap_or_default(),
            &status,
            value
                .get("truncated")
                .and_then(Value::as_bool)
                .unwrap_or_default(),
            config.max_result_bytes,
        )
    };
    vec![json!({ "type": "text", "text": text })]
}

/// The `terminal_read` render over the default cap.
#[must_use]
pub fn render_read_value(args: &Value, value: &Value) -> Vec<Value> {
    render_read_value_with_config(args, value, &TerminalConfig::default())
}

/// The `terminal_read` render (dsh `renderRead`).
#[must_use]
pub fn render_read_value_with_config(
    _args: &Value,
    value: &Value,
    config: &TerminalConfig,
) -> Vec<Value> {
    vec![json!({
        "type": "text",
        "text": render_read(
            value.get("text").and_then(Value::as_str).unwrap_or_default(),
            value.get("totalLines").and_then(Value::as_u64).unwrap_or_default(),
            value.get("lineBegin").and_then(Value::as_u64).unwrap_or_default(),
            value.get("lineEnd").and_then(Value::as_u64).unwrap_or_default(),
            value
                .get("truncated")
                .and_then(Value::as_bool)
                .unwrap_or_default(),
            config.max_result_bytes,
        ),
    })]
}

/// The `terminal_signal` render (the delivered fact line).
#[must_use]
pub fn render_signal(args: &Value, value: &Value) -> Vec<Value> {
    vec![json!({
        "type": "text",
        "text": format!(
            "delivered {} to foreground process group {}",
            args.get("signal").and_then(Value::as_str).unwrap_or_default(),
            value
                .get("targetPgid")
                .and_then(Value::as_u64)
                .unwrap_or_default(),
        ),
    })]
}

/// The `terminal_close` render (the outcome words).
#[must_use]
pub fn render_close(_args: &Value, value: &Value) -> Vec<Value> {
    let session_id = value
        .get("sessionId")
        .and_then(Value::as_str)
        .unwrap_or_default();
    let text = if value.get("outcome").and_then(Value::as_str) == Some("closed") {
        format!("closed terminal session {session_id}")
    } else {
        format!("terminal session {session_id} was already closing")
    };
    vec![json!({ "type": "text", "text": text })]
}

/// The `terminal_list` render over the default cap.
#[must_use]
pub fn render_list_value(args: &Value, value: &Value) -> Vec<Value> {
    render_list_value_with_config(args, value, &TerminalConfig::default())
}

/// The `terminal_list` render (dsh `renderList`).
#[must_use]
pub fn render_list_value_with_config(
    _args: &Value,
    value: &Value,
    config: &TerminalConfig,
) -> Vec<Value> {
    let sessions: Vec<RenderedSessionSnapshot> = value
        .as_array()
        .map(|rows| rows.iter().map(&|row| snapshot_fields(row)).collect())
        .unwrap_or_default();
    vec![json!({
        "type": "text",
        "text": render_list(&sessions, config.max_result_bytes),
    })]
}

/// The `terminal_open` pending-call presentation (dsh `presentCall`).
#[must_use]
pub fn present_call_open(args: &Value) -> Value {
    let name = args.get("name").and_then(Value::as_str);
    let backend_type = args.get("type").and_then(Value::as_str).unwrap_or_default();
    json!({
        "card": "generic",
        "title": format!("Open terminal {}", name.unwrap_or(backend_type)),
        "kind": "execute",
    })
}

/// The `terminal_send` pending-call presentation: the background
/// generic card or the terminal card (dsh `presentCall`).
#[must_use]
pub fn present_call_send(args: &Value) -> Value {
    let session_id = args
        .get("sessionId")
        .and_then(Value::as_str)
        .unwrap_or_default();
    let text = args.get("text").and_then(Value::as_str).unwrap_or_default();
    if args.get("run_in_background").and_then(Value::as_bool) == Some(true) {
        return json!({
            "card": "generic",
            "title": format!("Send to terminal {session_id} in background"),
            "kind": "execute",
            "rawInput": text,
        });
    }
    json!({
        "card": "terminal",
        "title": if text.is_empty() { "(send input)" } else { text },
        "description": format!("Terminal {session_id}"),
    })
}

/// The `terminal_read` pending-call presentation.
#[must_use]
pub fn present_call_read(args: &Value) -> Value {
    json!({
        "card": "generic",
        "title": format!(
            "Read terminal {}",
            args.get("sessionId").and_then(Value::as_str).unwrap_or_default()
        ),
        "kind": "read",
        "rawInput": args,
    })
}

/// The `terminal_signal` pending-call presentation.
#[must_use]
pub fn present_call_signal(args: &Value) -> Value {
    json!({
        "card": "generic",
        "title": format!(
            "Signal terminal {}",
            args.get("sessionId").and_then(Value::as_str).unwrap_or_default()
        ),
        "kind": "execute",
        "rawInput": args,
    })
}

/// The `terminal_close` pending-call presentation.
#[must_use]
pub fn present_call_close(args: &Value) -> Value {
    json!({
        "card": "generic",
        "title": format!(
            "Close terminal {}",
            args.get("sessionId").and_then(Value::as_str).unwrap_or_default()
        ),
        "kind": "delete",
    })
}

/// The `terminal_list` pending-call presentation.
#[must_use]
pub fn present_call_list() -> Value {
    json!({
        "card": "generic",
        "title": "List terminal sessions",
        "kind": "read",
    })
}

/// The `terminal_send` result presentation (dsh `presentResult`): the
/// background arm and errors stay unpresented; the complete text rides
/// the terminal card.
#[must_use]
pub fn present_result_send(args: &Value, result: &Value) -> Option<Value> {
    if args.get("run_in_background").and_then(Value::as_bool) == Some(true)
        || result.get("isError").and_then(Value::as_bool) == Some(true)
    {
        return None;
    }
    let content = result.get("content")?.as_array()?;
    if content.len() != 1 {
        return None;
    }
    let block = &content[0];
    if block.get("type").and_then(Value::as_str) != Some("text") {
        return None;
    }
    Some(json!({
        "card": "terminal",
        "output": block.get("text")?,
    }))
}

/// The `terminal_send` presentation metadata (dsh
/// `presentationMeta`): the foreground facts, `null` in the background
/// arm.
#[must_use]
pub fn presentation_meta_send(_args: &Value, value: &Value) -> Value {
    if value.get("kind").and_then(Value::as_str) != Some("foreground") {
        return Value::Null;
    }
    json!({
        "viewport": value.get("viewport").cloned().unwrap_or(Value::Null),
        "waitReason": value.get("waitReason").cloned().unwrap_or(Value::Null),
        "sessionStatus": value.get("sessionStatus").cloned().unwrap_or(Value::Null),
        "truncated": value.get("truncated").cloned().unwrap_or(Value::Null),
    })
}

#[cfg(test)]
mod exec_tests;
#[cfg(test)]
mod tests;
