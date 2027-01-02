// Rust guideline compliant 2026-12-30
//! The C-ABI dylib shell for the `terminal-panel` plugin (dsh
//! `@deepseek-ai/dsh-terminal-panel`): the sidebar backend registration,
//! the `tool:pty-panel` prompt section and the read-only user-terminal
//! tools.
//!
//! `setup` registers the read-only `user_terminal_list` and
//! `user_terminal_read` tools; the bodies read the user's sidebar terminals
//! through the `terminals` service's browser band and refuse subagents.

use std::ffi::c_void;
use std::sync::Mutex;

use dougong_abi::{HostExports, STATUS_CAPACITY, STATUS_FAILED, STATUS_OK, write_out};
use fr_host_link::HostLink;
use fr_wire::services::session_persistence;
use fr_wire::services::system_prompt;
use fr_wire::services::terminals;
use fr_wire::services::terminals_browser;
use fr_wire::services::tools;
use serde_json::{Value, json};

use crate::domain::{
    DEFAULT_READ_LINES, LIST_DESCRIPTION, READ_DESCRIPTION, SUBAGENT_USER_TERMINALS,
    list_output_schema, list_parameters, read_output_schema, read_parameters, render_user_screen,
    render_user_terminals,
};

/// The dylib artifact's plugin name.
pub const PLUGIN_NAME: &str = "fr-terminal-panel";

/// The plugin's own endpoint face (the tool rows reference it).
pub const SERVICE_NAME: &str = "terminal-panel-tool";

/// The `user_terminal_list` execute endpoint.
pub const METHOD_EXECUTE_LIST: u32 = 0;
/// The `user_terminal_list` render endpoint.
pub const METHOD_RENDER_LIST: u32 = 1;
/// The `user_terminal_list` presentCall endpoint.
pub const METHOD_PRESENT_LIST: u32 = 2;
/// The `user_terminal_read` execute endpoint.
pub const METHOD_EXECUTE_READ: u32 = 3;
/// The `user_terminal_read` render endpoint.
pub const METHOD_RENDER_READ: u32 = 4;
/// The `user_terminal_read` presentCall endpoint.
pub const METHOD_PRESENT_READ: u32 = 5;

/// The services this artifact injects (descriptor static edges).
pub const INJECTED_SERVICES: &[&str] =
    &["tools", "terminals", "session-persistence", "system-prompt"];

/// The default complete read-result byte bound (dsh `maxReadBytes`).
pub const DEFAULT_MAX_READ_BYTES: u64 = 262_144;

/// The prompt section name (dsh `terminal-panel/src/index.ts`).
pub const SECTION_NAME: &str = "tool:pty-panel";

/// The stable dsh section placement name this plugin asks the
/// `system-prompt` service to resolve (`getSectionOrder('TOOL_PTY_PANEL')`).
pub const SECTION_ORDER_NAME: &str = "TOOL_PTY_PANEL";

/// The sidebar terminal guidance (dsh `GUIDANCE` source-verbatim).
pub const GUIDANCE: &str = "Terminals you open with terminal_open appear in the user's side panel. The user can watch them and type into them; once the user types into one, you can only read it until the user hands it back; terminal_list shows control=user for such a terminal and control=agent once it is yours again. After a hand-back, read the terminal before you send, because the user may have left a program running or text on the input line. terminal_close on a terminal the user controls only removes it from your terminal list: its shell and processes keep running for the user, and it can no longer be handed back. Use visible terminals for long-running processes the user should see, such as dev servers and watchers; keep using bash for short commands whose output you need now. Commands in these terminals run in the session sandbox and cannot request more access; when one is denied permission, run it with bash instead. Never type passwords or one-time codes; ask the user to enter them in the terminal.";

/// The static descriptor the loader consumes.
fn descriptor_json() -> String {
    json!({
        "name": PLUGIN_NAME,
        "version": env!("CARGO_PKG_VERSION"),
        "provide": [SERVICE_NAME],
        "inject": INJECTED_SERVICES,
        "listen": {},
    })
    .to_string()
}

/// The resolved row configuration (dsh `terminal-panel` Config, kebab-case).
#[derive(Debug, Clone)]
pub struct RowConfig {
    /// Whether the two user-terminal tools are registered.
    pub read_user_terminals: bool,
    /// The complete read-result byte bound (dsh `maxReadBytes`).
    pub max_read_bytes: usize,
    /// Terminal registry type served by sidebar terminals.
    pub backend_type: String,
    /// Initial terminal width.
    pub cols: u16,
    /// Initial terminal height.
    pub rows: u16,
    /// Executable names tried before the default shell.
    pub preferred_shells: Vec<String>,
    /// Variables added to Agent terminal environments.
    pub environment: std::collections::BTreeMap<String, String>,
    /// Output silence that ends shell startup.
    pub startup_silence_ms: u64,
    /// Bound on shell startup.
    pub startup_timeout_ms: u64,
    /// Silence before a send checks the foreground.
    pub prompt_silence_ms: u64,
    /// Minimum interval between foreground inspections.
    pub probe_interval_ms: u64,
    /// Silence that ends a send as `inferred_idle`.
    pub idle_silence_ms: u64,
    /// Bound on one send.
    pub timeout_ms: u64,
}

impl Default for RowConfig {
    fn default() -> Self {
        let mut environment = std::collections::BTreeMap::new();
        environment.insert("GIT_PAGER".to_owned(), "cat".to_owned());
        environment.insert("PAGER".to_owned(), "cat".to_owned());
        Self {
            read_user_terminals: true,
            max_read_bytes: usize::try_from(DEFAULT_MAX_READ_BYTES).unwrap_or(262_144),
            backend_type: "shell".to_owned(),
            cols: 160,
            rows: 40,
            preferred_shells: Vec::new(),
            environment,
            startup_silence_ms: 300,
            startup_timeout_ms: 15_000,
            prompt_silence_ms: 300,
            probe_interval_ms: 1000,
            idle_silence_ms: 3000,
            timeout_ms: 30_000,
        }
    }
}

impl RowConfig {
    /// The canonical kebab-case config document sent to the backend
    /// registration face.
    #[must_use]
    pub fn to_value(&self) -> Value {
        let environment: serde_json::Map<String, Value> = self
            .environment
            .iter()
            .map(|(key, value)| (key.clone(), Value::String(value.clone())))
            .collect();
        json!({
            "backend-type": self.backend_type,
            "cols": self.cols,
            "rows": self.rows,
            "preferred-shells": self.preferred_shells,
            "environment": environment,
            "startup-silence-ms": self.startup_silence_ms,
            "startup-timeout-ms": self.startup_timeout_ms,
            "prompt-silence-ms": self.prompt_silence_ms,
            "probe-interval-ms": self.probe_interval_ms,
            "idle-silence-ms": self.idle_silence_ms,
            "timeout-ms": self.timeout_ms,
            "max-read-bytes": self.max_read_bytes,
            "read-user-terminals": self.read_user_terminals,
        })
    }
}

/// One optional integer row field within `min..=max`.
fn row_integer(value: &Value, key: &str, min: u64, max: u64) -> Result<Option<u64>, String> {
    match value.get(key).filter(|item| !item.is_null()) {
        None => Ok(None),
        Some(Value::Number(number)) => number
            .as_u64()
            .filter(|parsed| *parsed >= min && *parsed <= max)
            .map(Some)
            .ok_or_else(|| {
                format!("terminal-panel: {key} must be an integer between {min} and {max}")
            }),
        Some(_) => Err(format!(
            "terminal-panel: {key} must be an integer between {min} and {max}"
        )),
    }
}

/// Resolves one row config with the dsh defaults and validation.
///
/// # Errors
///
/// The schema or cross-field refusal text.
#[expect(
    clippy::too_many_lines,
    reason = "the dsh terminal-panel config table reads one key per field; splitting it would scatter the kebab-case order"
)]
pub fn resolve_config(config: &Value) -> Result<RowConfig, String> {
    let root = match config {
        Value::Null => Value::Null,
        Value::Object(_) => config.clone(),
        _ => return Err("terminal-panel: config must be an object or null".to_owned()),
    };
    let mut resolved = RowConfig::default();
    let source = &root;
    if let Some(word) = source.get("backend-type").filter(|item| !item.is_null()) {
        let Some(word) = word.as_str().filter(|word| !word.is_empty()) else {
            return Err("terminal-panel: backend-type must be non-empty".to_owned());
        };
        word.clone_into(&mut resolved.backend_type);
    }
    if let Some(cols) = row_integer(source, "cols", 2, u64::from(u16::MAX))? {
        resolved.cols = u16::try_from(cols)
            .map_err(|_error| "terminal-panel: cols exceeds the terminal width".to_owned())?;
    }
    if let Some(rows) = row_integer(source, "rows", 1, u64::from(u16::MAX))? {
        resolved.rows = u16::try_from(rows)
            .map_err(|_error| "terminal-panel: rows exceeds the terminal height".to_owned())?;
    }
    if let Some(items) = source
        .get("preferred-shells")
        .filter(|item| !item.is_null())
    {
        let Some(array) = items.as_array() else {
            return Err("terminal-panel: preferred-shells must be an array".to_owned());
        };
        let mut shells = Vec::with_capacity(array.len());
        for item in array {
            let Some(word) = item.as_str().filter(|word| !word.is_empty()) else {
                return Err(
                    "terminal-panel: preferred-shells must contain non-empty strings".to_owned(),
                );
            };
            shells.push(word.to_owned());
        }
        resolved.preferred_shells = shells;
    }
    if let Some(items) = source.get("environment").filter(|item| !item.is_null()) {
        let Some(map) = items.as_object() else {
            return Err("terminal-panel: environment must be an object".to_owned());
        };
        let mut environment = std::collections::BTreeMap::new();
        for (key, item) in map {
            let Some(text) = item.as_str() else {
                return Err(format!(
                    "terminal-panel: environment.{key} must be a string"
                ));
            };
            environment.insert(key.clone(), text.to_owned());
        }
        resolved.environment = environment;
    }
    for (key, target, min, max) in [
        (
            "startup-silence-ms",
            &mut resolved.startup_silence_ms,
            1,
            2_147_483_647,
        ),
        (
            "startup-timeout-ms",
            &mut resolved.startup_timeout_ms,
            1,
            2_147_483_647,
        ),
        (
            "prompt-silence-ms",
            &mut resolved.prompt_silence_ms,
            1,
            2_147_483_647,
        ),
        (
            "probe-interval-ms",
            &mut resolved.probe_interval_ms,
            1,
            2_147_483_647,
        ),
        (
            "idle-silence-ms",
            &mut resolved.idle_silence_ms,
            1,
            2_147_483_647,
        ),
        ("timeout-ms", &mut resolved.timeout_ms, 1, 2_147_483_647),
    ] {
        if let Some(parsed) = row_integer(source, key, min, max)? {
            *target = parsed;
        }
    }
    if let Some(parsed) = row_integer(source, "max-read-bytes", 64, 9_007_199_254_740_991)? {
        resolved.max_read_bytes = usize::try_from(parsed).map_err(|_error| {
            "terminal-panel: max-read-bytes exceeds the platform size".to_owned()
        })?;
    }
    if let Some(flag) = source
        .get("read-user-terminals")
        .filter(|item| !item.is_null())
    {
        let Some(flag) = flag.as_bool() else {
            return Err("terminal-panel: read-user-terminals must be a boolean".to_owned());
        };
        resolved.read_user_terminals = flag;
    }
    if resolved.prompt_silence_ms > resolved.idle_silence_ms {
        return Err("terminal-panel: promptSilenceMs must not exceed idleSilenceMs".to_owned());
    }
    if resolved.idle_silence_ms > resolved.timeout_ms {
        return Err("terminal-panel: idleSilenceMs must not exceed timeoutMs".to_owned());
    }
    if resolved.startup_silence_ms > resolved.startup_timeout_ms {
        return Err("terminal-panel: startupSilenceMs must not exceed startupTimeoutMs".to_owned());
    }
    Ok(resolved)
}

/// Formats one backend-registration refusal; the duplicate-backend arm
/// carries the opt-in deployment hint (fr-shell's built-in `shell`
/// backend and terminal-panel's default `backend-type: shell` collide
/// unless the built-in row is switched off).
fn backend_registration_error(error: &str) -> String {
    if error.contains("is already registered") {
        format!(
            "backend registration failed: {error}; when enabling terminal-panel set the fr-shell row's terminal-backend to false so the built-in backend does not collide"
        )
    } else {
        format!("backend registration failed: {error}")
    }
}

/// Calls one service and decodes the JSON reply.
fn require_service(
    link: &HostLink,
    service: &str,
    method: u32,
    payload: &Value,
) -> Result<Value, String> {
    let bytes = serde_json::to_vec(payload)
        .map_err(|error| format!("{service} request encode failed: {error}"))?;
    let reply = link.require(service, method, &bytes)?;
    serde_json::from_slice(&reply)
        .map_err(|error| format!("{service} reply decode failed: {error}"))
}

/// Extracts the `{error: {message}}` refusal text from a value reply.
fn value_refusal(reply: &Value) -> Option<String> {
    reply
        .get("error")
        .and_then(|error| error.get("message").and_then(Value::as_str))
        .map(str::to_owned)
}

/// Resolves the initiating agent and refuses subagents (the dsh
/// `requireAgent` arm).
fn require_agent(link: &HostLink, call_frame: &Value) -> Result<String, String> {
    let agent = call_frame
        .get("agent")
        .and_then(Value::as_str)
        .filter(|agent| !agent.is_empty())
        .ok_or_else(|| "user terminal tools require an initiating agent".to_owned())?
        .to_owned();
    let listing = require_service(
        link,
        session_persistence::SERVICE_NAME,
        session_persistence::METHOD_PERSISTED_LIST,
        &json!({}),
    )?;
    let is_subagent = listing
        .get("sessions")
        .and_then(Value::as_array)
        .is_some_and(|rows| {
            rows.iter().any(|row| {
                row.pointer("/header/id").and_then(Value::as_str) == Some(agent.as_str())
                    && row.pointer("/header/origin").and_then(Value::as_str) == Some("subagent")
            })
        });
    if is_subagent {
        return Err(SUBAGENT_USER_TERMINALS.to_owned());
    }
    Ok(agent)
}

/// Lists the user's sidebar terminals for one session, probing whether a
/// command is running for each live one (dsh `registerUserTerminalTools`'s
/// `userTerminals` + `running`).
fn user_terminals(link: &HostLink, session_id: &str) -> Result<Vec<Value>, String> {
    let reply = require_service(
        link,
        terminals_browser::SERVICE_NAME,
        terminals_browser::METHOD_LIST,
        &json!({ "sessionId": session_id }),
    )?;
    if let Some(message) = value_refusal(&reply) {
        return Err(message);
    }
    let rows = reply
        .get("terminals")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    let mut out = Vec::with_capacity(rows.len());
    for row in rows {
        if row.get("control").and_then(Value::as_str) != Some("user") {
            continue;
        }
        let id = row
            .get("id")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_owned();
        let state = row.get("state").and_then(Value::as_str).unwrap_or_default();
        let running = if state == "running" {
            match require_service(
                link,
                terminals_browser::SERVICE_NAME,
                terminals_browser::METHOD_ACTIVITY,
                &json!({ "sessionId": session_id, "id": id }),
            ) {
                Ok(activity) => match activity.get("activity").and_then(Value::as_str) {
                    Some("busy") => "yes",
                    Some("idle") => "no",
                    _ => "unknown",
                },
                Err(_unavailable) => "unknown",
            }
        } else {
            "no"
        };
        out.push(json!({
            "id": id,
            "title": row.get("title").and_then(Value::as_str).unwrap_or_default(),
            "cwd": row.get("cwd").and_then(Value::as_str).unwrap_or_default(),
            "running": running,
        }));
    }
    Ok(out)
}

/// Executes `user_terminal_list`.
fn execute_list(link: &HostLink, call_frame: &Value) -> Result<Value, String> {
    let agent = require_agent(link, call_frame)?;
    Ok(Value::Array(user_terminals(link, &agent)?))
}

/// Executes `user_terminal_read`.
fn execute_read(
    link: &HostLink,
    arguments: &Value,
    call_frame: &Value,
    config: &RowConfig,
) -> Result<Value, String> {
    let agent = require_agent(link, call_frame)?;
    let id = arguments
        .get("id")
        .and_then(Value::as_str)
        .filter(|id| !id.is_empty())
        .ok_or_else(|| "user_terminal_read requires id".to_owned())?
        .to_owned();
    let lines = match arguments.get("lines") {
        None | Some(Value::Null) => DEFAULT_READ_LINES,
        Some(value) => value
            .as_u64()
            .filter(|value| *value > 0)
            .ok_or_else(|| "lines must be a positive integer".to_owned())?,
    };
    let listed = user_terminals(link, &agent)?;
    if !listed
        .iter()
        .any(|terminal| terminal.get("id").and_then(Value::as_str) == Some(id.as_str()))
    {
        return Err(format!(
            "No user terminal has id {id}; call user_terminal_list for current ids."
        ));
    }
    let reply = require_service(
        link,
        terminals_browser::SERVICE_NAME,
        terminals_browser::METHOD_SCREEN_READ,
        &json!({
            "sessionId": agent,
            "id": id,
            "offset": 0,
            "count": lines,
            "maxBytes": config.max_read_bytes,
        }),
    )?;
    if let Some(message) = value_refusal(&reply) {
        return Err(message);
    }
    Ok(reply)
}

/// One text content block.
fn text_block(text: &str) -> Value {
    json!([{ "type": "text", "text": text }])
}

/// Serves one endpoint method of this plugin's face.
fn dispatch(
    link: &HostLink,
    config: &RowConfig,
    method: u32,
    payload: &[u8],
) -> Result<Vec<u8>, String> {
    let frame: Value = if payload.is_empty() {
        json!({})
    } else {
        serde_json::from_slice(payload)
            .map_err(|error| format!("{PLUGIN_NAME} payload must be JSON: {error}"))?
    };
    match method {
        METHOD_EXECUTE_LIST | METHOD_EXECUTE_READ => {
            let call_frame = frame.get("call").cloned().unwrap_or(Value::Null);
            let arguments = call_frame.get("arguments").cloned().unwrap_or(Value::Null);
            let result = if method == METHOD_EXECUTE_LIST {
                execute_list(link, &call_frame)
            } else {
                execute_read(link, &arguments, &call_frame, config)
            };
            let document = match result {
                Ok(value) => json!({ "value": value }),
                Err(message) => json!({ "error": { "name": "Error", "message": message } }),
            };
            Ok(document.to_string().into_bytes())
        }
        METHOD_RENDER_LIST => {
            let value = frame.get("value").cloned().unwrap_or(Value::Null);
            let terminals = value.as_array().cloned().unwrap_or_default();
            Ok(text_block(&render_user_terminals(&terminals))
                .to_string()
                .into_bytes())
        }
        METHOD_RENDER_READ => {
            let value = frame.get("value").cloned().unwrap_or(Value::Null);
            Ok(
                text_block(&render_user_screen(&value, config.max_read_bytes))
                    .to_string()
                    .into_bytes(),
            )
        }
        METHOD_PRESENT_LIST => Ok(json!({
            "card": "generic",
            "title": "List user terminals",
            "kind": "read",
        })
        .to_string()
        .into_bytes()),
        METHOD_PRESENT_READ => {
            let args = frame.get("args").cloned().unwrap_or(Value::Null);
            let id = args.get("id").and_then(Value::as_str).unwrap_or_default();
            Ok(json!({
                "card": "generic",
                "title": format!("Read user terminal {id}"),
                "kind": "read",
            })
            .to_string()
            .into_bytes())
        }
        other => Err(format!("unknown {PLUGIN_NAME} method {other}")),
    }
}

/// The two tool registration rows (dsh `defineTool` projections).
fn tool_registrations() -> Vec<Value> {
    vec![
        json!({
            "name": "user_terminal_list",
            "description": LIST_DESCRIPTION,
            "parameters": list_parameters(),
            "output": {
                "schema": list_output_schema(),
                "render": { "service": SERVICE_NAME, "method": METHOD_RENDER_LIST },
            },
            "execute": { "service": SERVICE_NAME, "method": METHOD_EXECUTE_LIST },
            "presentCall": { "service": SERVICE_NAME, "method": METHOD_PRESENT_LIST },
        }),
        json!({
            "name": "user_terminal_read",
            "description": READ_DESCRIPTION,
            "parameters": read_parameters(),
            "output": {
                "schema": read_output_schema(),
                "render": { "service": SERVICE_NAME, "method": METHOD_RENDER_READ },
            },
            "execute": { "service": SERVICE_NAME, "method": METHOD_EXECUTE_READ },
            "presentCall": { "service": SERVICE_NAME, "method": METHOD_PRESENT_READ },
        }),
    ]
}

/// Parses the `system-prompt` section-order reply (`{order}` number).
fn parse_section_order(reply: &[u8]) -> Result<f64, String> {
    serde_json::from_slice::<Value>(reply)
        .ok()
        .and_then(|document| document.get("order").and_then(Value::as_f64))
        .filter(|order| order.is_finite())
        .ok_or_else(|| "section order reply carries no finite order".to_owned())
}

/// The per-activation shell state.
struct ShellState {
    link: HostLink,
    config: RowConfig,
    tool_ids: Mutex<Vec<String>>,
    backend_token: String,
}

impl ShellState {
    fn unregister_tools(link: &HostLink, ids: &[String]) {
        for id in ids {
            let payload = json!({ "id": id }).to_string();
            let _ = link.require(
                tools::SERVICE_NAME,
                tools::METHOD_UNREGISTER,
                payload.as_bytes(),
            );
        }
    }

    fn unregister_section(link: &HostLink) {
        let payload = json!({ "kind": "section", "name": SECTION_NAME }).to_string();
        let _ = link.require_status(
            system_prompt::SERVICE_NAME,
            system_prompt::METHOD_UNREGISTER,
            payload.as_bytes(),
        );
    }

    fn unregister_backend(link: &HostLink, token: &str) {
        let payload = json!({ "token": token }).to_string();
        let _ = link.require(
            terminals::SERVICE_NAME,
            terminals::METHOD_UNREGISTER_PANEL_BACKEND,
            payload.as_bytes(),
        );
    }

    fn section_order(link: &HostLink) -> Result<f64, String> {
        let request = json!({ "name": SECTION_ORDER_NAME });
        let reply = link
            .require(
                system_prompt::SERVICE_NAME,
                system_prompt::METHOD_GET_SECTION_ORDER,
                request.to_string().as_bytes(),
            )
            .map_err(|error| format!("section order lookup failed: {error}"))?;
        parse_section_order(&reply)
    }

    fn setup(link: HostLink, config: RowConfig) -> Result<Self, String> {
        let section_order = Self::section_order(&link)?;
        let mut tool_ids = Vec::new();
        if config.read_user_terminals {
            for registration in tool_registrations() {
                let bytes = match serde_json::to_vec(&registration) {
                    Ok(bytes) => bytes,
                    Err(error) => {
                        Self::unregister_tools(&link, &tool_ids);
                        return Err(format!("registration encode failed: {error}"));
                    }
                };
                let reply = match link.require(tools::SERVICE_NAME, tools::METHOD_REGISTER, &bytes)
                {
                    Ok(reply) => reply,
                    Err(error) => {
                        Self::unregister_tools(&link, &tool_ids);
                        return Err(format!("tool registration failed: {error}"));
                    }
                };
                let Some(id) = serde_json::from_slice::<Value>(&reply)
                    .ok()
                    .and_then(|doc| doc.get("id").and_then(Value::as_str).map(str::to_owned))
                else {
                    Self::unregister_tools(&link, &tool_ids);
                    return Err("tool registration reply carries no id".to_owned());
                };
                tool_ids.push(id);
            }
            if !tool_ids.is_empty()
                && let Err(error) = link.grant(tools::SERVICE_NAME, SERVICE_NAME)
            {
                Self::unregister_tools(&link, &tool_ids);
                return Err(format!("grant {SERVICE_NAME} to tools failed: {error}"));
            }
        }
        let section = json!({
            "name": SECTION_NAME,
            "order": section_order,
            "text": GUIDANCE,
        });
        let section_bytes = serde_json::to_vec(&section)
            .map_err(|error| format!("section encode failed: {error}"))?;
        if let Err(error) = link.require_status(
            system_prompt::SERVICE_NAME,
            system_prompt::METHOD_REGISTER_SECTION,
            &section_bytes,
        ) {
            Self::unregister_tools(&link, &tool_ids);
            return Err(format!(
                "section registration failed: {}",
                String::from_utf8_lossy(&error.1)
            ));
        }
        let backend_config = serde_json::to_vec(&config.to_value())
            .map_err(|error| format!("backend config encode failed: {error}"))?;
        let reply = match link.require(
            terminals::SERVICE_NAME,
            terminals::METHOD_REGISTER_PANEL_BACKEND,
            &backend_config,
        ) {
            Ok(reply) => reply,
            Err(error) => {
                Self::unregister_section(&link);
                Self::unregister_tools(&link, &tool_ids);
                return Err(backend_registration_error(&error));
            }
        };
        let Some(token) = serde_json::from_slice::<Value>(&reply)
            .ok()
            .and_then(|doc| doc.get("token").and_then(Value::as_str).map(str::to_owned))
        else {
            Self::unregister_section(&link);
            Self::unregister_tools(&link, &tool_ids);
            return Err("backend registration reply carries no token".to_owned());
        };
        Ok(Self {
            link,
            config,
            tool_ids: Mutex::new(tool_ids),
            backend_token: token,
        })
    }
}

pub(crate) unsafe extern "C" fn plugin_name(out: *mut u8, cap: usize, len: *mut usize) -> i32 {
    // SAFETY: host buffer contract.
    if unsafe { write_out(PLUGIN_NAME.as_bytes(), out, cap, len) } {
        STATUS_OK
    } else {
        STATUS_CAPACITY
    }
}

pub(crate) unsafe extern "C" fn descriptor(out: *mut u8, cap: usize, len: *mut usize) -> i32 {
    let text = descriptor_json();
    // SAFETY: host buffer contract.
    if unsafe { write_out(text.as_bytes(), out, cap, len) } {
        STATUS_OK
    } else {
        STATUS_CAPACITY
    }
}

/// Writes one activation refusal where an operator can read it.
fn report_setup_failure(message: &str) {
    use std::io::Write as _;
    let _ = writeln!(std::io::stderr(), "fr: {PLUGIN_NAME}: {message}");
}

pub(crate) unsafe extern "C" fn setup(
    host: *const HostExports,
    config: *const u8,
    config_len: usize,
) -> *mut c_void {
    if host.is_null() {
        return std::ptr::null_mut();
    }
    let config_bytes: &[u8] = if config.is_null() || config_len == 0 {
        b"null"
    } else {
        // SAFETY: the activation contract keeps `config` readable for this
        // call; absent config arrives as null.
        unsafe { fr_host_link::read_host_slice(config, config_len) }
    };
    let value: Value = match serde_json::from_slice(config_bytes) {
        Ok(value) => value,
        Err(error) => {
            report_setup_failure(&format!("config decode failed: {error}"));
            return std::ptr::null_mut();
        }
    };
    if let Err(error) = fr_schema::validate_plugin_config(PLUGIN_NAME, &value) {
        report_setup_failure(&error);
        return std::ptr::null_mut();
    }
    let config = match resolve_config(&value) {
        Ok(config) => config,
        Err(error) => {
            report_setup_failure(&error);
            return std::ptr::null_mut();
        }
    };
    // SAFETY: the vtable pointer is valid for this call; the copy stays
    // callable until teardown returns.
    let vtable = unsafe { *host };
    match ShellState::setup(HostLink::new(vtable), config) {
        Ok(state) => Box::into_raw(Box::new(state)).cast::<c_void>(),
        Err(reason) => {
            report_setup_failure(&reason);
            std::ptr::null_mut()
        }
    }
}

pub(crate) unsafe extern "C" fn call(
    handle: *mut c_void,
    method: u32,
    payload: *const u8,
    payload_len: usize,
    out: *mut u8,
    out_cap: usize,
    out_len: *mut usize,
) -> i32 {
    if handle.is_null() || out_len.is_null() {
        return STATUS_FAILED;
    }
    // SAFETY: the handle was produced by `setup`; the payload is readable
    // for this call; the out buffer is caller-owned.
    let state = unsafe { &*handle.cast::<ShellState>() };
    let bytes: &[u8] = if payload.is_null() {
        &[]
    } else {
        // SAFETY: the payload is readable for this call (host contract).
        unsafe { fr_host_link::read_host_slice(payload, payload_len) }
    };
    match dispatch(&state.link, &state.config, method, bytes) {
        Ok(encoded) => {
            // SAFETY: the out buffer and length slot are caller-owned.
            if unsafe { write_out(&encoded, out, out_cap, out_len) } {
                STATUS_OK
            } else {
                STATUS_CAPACITY
            }
        }
        Err(message) => {
            let body = json!({ "error": { "name": "Error", "message": message } }).to_string();
            // SAFETY: same host buffer contract.
            let _ = unsafe { write_out(body.as_bytes(), out, out_cap, out_len) };
            STATUS_FAILED
        }
    }
}

pub(crate) unsafe extern "C" fn teardown(handle: *mut c_void) {
    if handle.is_null() {
        return;
    }
    // SAFETY: the handle was produced by `setup` and torn down exactly
    // once.
    let state = unsafe { Box::from_raw(handle.cast::<ShellState>()) };
    ShellState::unregister_backend(&state.link, &state.backend_token);
    ShellState::unregister_section(&state.link);
    let ids = state
        .tool_ids
        .lock()
        .map(|mut guard| std::mem::take(&mut *guard))
        .unwrap_or_default();
    ShellState::unregister_tools(&state.link, &ids);
}

pub(crate) const unsafe extern "C" fn on_event(
    _handle: *mut c_void,
    _event: u32,
    _mode: u32,
    _in_data: *const u8,
    _in_len: usize,
    _next_available: u32,
    _out: *mut u8,
    _cap: usize,
    _out_len: *mut usize,
) -> i32 {
    STATUS_FAILED
}

pub(crate) const unsafe extern "C" fn on_next(
    _handle: *mut c_void,
    _event: u32,
    _chain_status: i32,
    _data: *const u8,
    _len: usize,
    _out: *mut u8,
    _cap: usize,
    _out_len: *mut usize,
) -> i32 {
    STATUS_FAILED
}

#[cfg(test)]
mod tests;
