// Rust guideline compliant 2026-12-30
//! The dylib shell for the `execHostPolicy` plugin (dsh
//! `exec-host-policy/src/index.ts`, switch style).

use std::collections::HashMap;
use std::ffi::c_void;

use dougong_abi::{ABI_VERSION, HostExports, STATUS_CAPACITY, STATUS_FAILED, STATUS_OK, write_out};
use fr_host_link::HostLink;
use fr_wire::services::{
    agent, exec_host, exec_host_policy, fs, session_persistence, system_prompt, tools,
    working_directory,
};
use fr_wire::session_read::SessionLog;
use serde_json::{Value, json};

/// The dylib artifact's plugin name.
pub const PLUGIN_NAME: &str = "fr-exec-host-policy";

/// The `agent/created` listener id.
pub const EV_AGENT_CREATED: u32 = 1;
/// The `session/event` listener id.
pub const EV_SESSION_EVENT: u32 = 2;
/// The `session/disposed` listener id.
pub const EV_SESSION_DISPOSED: u32 = 3;
/// The `working-directory/access` waterfall listener id.
pub const EV_WORKING_DIRECTORY_ACCESS: u32 = 4;

/// The tool source key for the per-Agent visibility sets.
pub const TOOL_SOURCE: &str = "exec-host-policy";
/// The two tool names.
pub const HOST_TOOL_NAMES: [&str; 2] = ["list_host", "change_host"];
/// The allowed-hosts plugin record type (dsh
/// `plugin:exec-host-policy/allowed-hosts`).
pub const ALLOWED_HOSTS_RECORD: &str = "plugin:exec-host-policy/allowed-hosts";
/// The runtime-context order (`WORKING_DIRECTORY` + 1).
const CONTEXT_ORDER: f64 = 101.0;
/// The runtime-context name.
const CONTEXT_NAME: &str = "exec-host-policy:current";
/// The local display name.
const LOCAL_DISPLAY_NAME: &str = "Local machine";
/// The `run_code` tool name used in the `change_host` render.
const RUN_CODE_NAME: &str = "run_code";

/// The resolved row configuration.
#[derive(Debug, Clone)]
pub struct Config {
    /// The host-selection style (`switch` only in this carrier).
    pub style: String,
    /// The local-host alias.
    pub local_alias: String,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            style: "switch".to_owned(),
            local_alias: "local".to_owned(),
        }
    }
}

/// Resolves one row config (dsh Config defaults: switch/local).
///
/// # Errors
///
/// The validation refusal for non-switch styles or empty names.
pub fn resolve_config(config: &Value) -> Result<Config, String> {
    let style = match config.get("style") {
        None | Some(Value::Null) => "switch".to_owned(),
        Some(Value::String(word)) if word == "switch" => word.clone(),
        Some(Value::String(other)) => {
            return Err(format!(
                "exec-host-policy: style {other:?} is not supported in fr (switch style only)"
            ));
        }
        Some(_) => return Err("exec-host-policy: style must be a string".to_owned()),
    };
    let local_alias = match config.get("local-alias") {
        None | Some(Value::Null) => "local".to_owned(),
        Some(Value::String(word)) if !word.is_empty() => word.clone(),
        Some(Value::String(_)) => {
            return Err("exec-host-policy: local-alias must not be empty".to_owned());
        }
        Some(_) => return Err("exec-host-policy: local-alias must be a string".to_owned()),
    };
    Ok(Config { style, local_alias })
}

/// One allowed machine (dsh `AllowedHost`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AllowedHost {
    /// The local machine.
    Local,
    /// An execution host by registry handle and directory.
    ExecHost {
        /// The execution host handle.
        id: String,
        /// The absolute directory on that host.
        cwd: String,
    },
}

impl AllowedHost {
    pub(crate) fn to_value(&self) -> Value {
        match self {
            Self::Local => json!({ "kind": "local" }),
            Self::ExecHost { id, cwd } => {
                json!({ "kind": "exec-host", "id": id, "cwd": cwd })
            }
        }
    }

    pub(crate) fn from_value(value: &Value) -> Option<Self> {
        match value.get("kind").and_then(Value::as_str) {
            Some("local") => Some(Self::Local),
            Some("exec-host") => {
                let id = value.get("id").and_then(Value::as_str)?;
                let cwd = value.get("cwd").and_then(Value::as_str)?;
                if id.is_empty() {
                    return None;
                }
                Some(Self::ExecHost {
                    id: id.to_owned(),
                    cwd: cwd.to_owned(),
                })
            }
            _ => None,
        }
    }

    pub(crate) fn same_machine(&self, other: &Self) -> bool {
        match (self, other) {
            (Self::Local, Self::Local) => true,
            (Self::ExecHost { id: left, .. }, Self::ExecHost { id: right, .. }) => left == right,
            _ => false,
        }
    }

    pub(crate) fn holds(&self, host: Option<&str>) -> bool {
        match (self, host) {
            (Self::Local, None) => true,
            (Self::ExecHost { id, .. }, Some(host)) => id == host,
            _ => false,
        }
    }
}

/// One host alias as the model names it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HostAlias {
    /// The model-facing name.
    pub alias: String,
    /// The execution host handle (`None` for the local machine).
    pub host: Option<String>,
    /// The user-facing display name.
    pub display_name: String,
}

/// A tool body failure (the fr-tools wire body error).
#[derive(Debug, Clone)]
pub struct BodyError {
    /// The error class name.
    pub name: String,
    /// The stable failure code.
    pub code: Option<String>,
    /// The model-facing message.
    pub message: String,
}

impl BodyError {
    pub(crate) fn args(message: impl Into<String>) -> Self {
        Self {
            name: "ToolArgsError".to_owned(),
            code: Some("INVALID_ARGS".to_owned()),
            message: format!("invalid arguments: {}", message.into()),
        }
    }

    pub(crate) fn context_unavailable(message: impl Into<String>) -> Self {
        Self {
            name: "ToolContextUnavailableError".to_owned(),
            code: Some("TOOL_CONTEXT_UNAVAILABLE".to_owned()),
            message: message.into(),
        }
    }

    pub(crate) fn envelope(&self) -> Value {
        let mut error = serde_json::Map::new();
        error.insert("name".to_owned(), json!(self.name));
        error.insert("message".to_owned(), json!(self.message));
        if let Some(code) = &self.code {
            error.insert("code".to_owned(), json!(code));
        }
        json!({ "error": Value::Object(error) })
    }
}

/// The per-activation shell state.
pub struct ShellState {
    link: HostLink,
    config: Config,
    tool_ids: Vec<String>,
}

impl std::fmt::Debug for ShellState {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ShellState").finish_non_exhaustive()
    }
}

impl ShellState {
    /// Builds the shell state.
    #[must_use]
    pub const fn new(link: HostLink, config: Config, tool_ids: Vec<String>) -> Self {
        Self {
            link,
            config,
            tool_ids,
        }
    }

    fn call_json(&self, service: &str, method: u32, payload: &Value) -> Result<Value, String> {
        let bytes = serde_json::to_vec(payload)
            .map_err(|error| format!("exec-host-policy payload encode failed: {error}"))?;
        let reply = self.link.require(service, method, &bytes)?;
        serde_json::from_slice(&reply)
            .map_err(|error| format!("exec-host-policy reply decode failed: {error}"))
    }

    fn read_session(&self, session_id: &str) -> Result<Option<SessionLog>, String> {
        let link = &self.link;
        let mut require = |method: u32, payload: &[u8]| -> Result<Vec<u8>, String> {
            link.require(session_persistence::SERVICE_NAME, method, payload)
        };
        let types = [ALLOWED_HOSTS_RECORD, "workspace-root/change"];
        let live = fr_wire::session_read::read_live_log_from_filtered(
            session_id,
            0,
            &types,
            &mut require,
        )?;
        if live.is_some() {
            return Ok(live);
        }
        fr_wire::session_read::read_cold_log_from_filtered(session_id, 0, &types, &mut require)
    }

    fn allowed_hosts(&self, session_id: &str) -> Result<Vec<AllowedHost>, String> {
        let Some(log) = self.read_session(session_id)? else {
            return Ok(vec![AllowedHost::Local]);
        };
        for event in log.events.iter().rev() {
            if event.get("type").and_then(Value::as_str) != Some(ALLOWED_HOSTS_RECORD) {
                continue;
            }
            let Some(hosts) = event
                .pointer("/data/hosts")
                .and_then(Value::as_array)
                .filter(|hosts| !hosts.is_empty())
            else {
                continue;
            };
            let mut parsed: Vec<AllowedHost> = Vec::with_capacity(hosts.len());
            let mut valid = true;
            for host in hosts {
                let Some(host) = AllowedHost::from_value(host) else {
                    valid = false;
                    break;
                };
                if parsed.iter().any(|other| other.same_machine(&host)) {
                    valid = false;
                    break;
                }
                parsed.push(host);
            }
            if valid && !parsed.is_empty() {
                return Ok(parsed);
            }
        }
        Ok(vec![AllowedHost::Local])
    }

    fn host_cwds(&self, session_id: &str) -> Result<HashMap<String, String>, String> {
        let mut cwds = HashMap::new();
        let Some(log) = self.read_session(session_id)? else {
            return Ok(cwds);
        };
        for event in &log.events {
            if event.get("type").and_then(Value::as_str) != Some("workspace-root/change") {
                continue;
            }
            if let Some(host) = event.pointer("/data/host")
                && let Some(id) = host.get("id").and_then(Value::as_str)
                && let Some(cwd) = host.get("cwd").and_then(Value::as_str)
            {
                cwds.insert(id.to_owned(), cwd.to_owned());
            }
        }
        Ok(cwds)
    }

    fn registered_hosts(&self) -> Result<Vec<(String, String)>, String> {
        let reply = self.call_json(exec_host::SERVICE_NAME, exec_host::METHOD_LIST, &json!({}))?;
        Ok(reply
            .get("hosts")
            .and_then(Value::as_array)
            .map(|hosts| {
                hosts
                    .iter()
                    .filter_map(|host| {
                        Some((
                            host.get("handle").and_then(Value::as_str)?.to_owned(),
                            host.get("displayName").and_then(Value::as_str)?.to_owned(),
                        ))
                    })
                    .collect()
            })
            .unwrap_or_default())
    }

    fn aliases_for(&self, allowed: &[AllowedHost]) -> Result<Vec<HostAlias>, String> {
        let mut aliases = Vec::new();
        if allowed
            .iter()
            .any(|host| matches!(host, AllowedHost::Local))
        {
            aliases.push(HostAlias {
                alias: self.config.local_alias.clone(),
                host: None,
                display_name: LOCAL_DISPLAY_NAME.to_owned(),
            });
        }
        for (handle, display_name) in self.registered_hosts()? {
            if handle == self.config.local_alias {
                continue;
            }
            if allowed.iter().any(|host| host.holds(Some(&handle))) {
                aliases.push(HostAlias {
                    alias: handle.clone(),
                    host: Some(handle),
                    display_name,
                });
            }
        }
        Ok(aliases)
    }

    fn selected_host(&self, agent: &str) -> Result<Option<Value>, String> {
        let reply = self.call_json(
            working_directory::SERVICE_NAME,
            working_directory::METHOD_HOST,
            &json!({ "agent": agent }),
        )?;
        Ok(reply.get("host").filter(|host| !host.is_null()).cloned())
    }

    fn current_host(&self, agent: &str) -> Result<Value, String> {
        let Some(host) = self.selected_host(agent)? else {
            return Ok(json!({ "kind": "local" }));
        };
        let id = host
            .get("id")
            .and_then(Value::as_str)
            .ok_or_else(|| "working-directory host reply carries no id".to_owned())?;
        let cwd = host
            .get("cwd")
            .and_then(Value::as_str)
            .ok_or_else(|| "working-directory host reply carries no cwd".to_owned())?;
        Ok(json!({ "kind": "exec-host", "id": id, "cwd": cwd }))
    }

    fn sync_agent(&self, session_id: &str) {
        let names: Vec<String> = match self.allowed_hosts(session_id) {
            Ok(hosts) if hosts.len() > 1 => HOST_TOOL_NAMES
                .iter()
                .map(|name| (*name).to_owned())
                .collect(),
            Ok(_) => Vec::new(),
            Err(error) => {
                eprintln!(
                    "fr: {PLUGIN_NAME}: could not read the allowed hosts of Session {}: {error}",
                    json!(session_id)
                );
                return;
            }
        };
        if let Err(error) = self.call_json(
            tools::SERVICE_NAME,
            tools::METHOD_SET_AGENT_TOOLS,
            &json!({ "agent": session_id, "source": TOOL_SOURCE, "names": names }),
        ) {
            eprintln!(
                "fr: {PLUGIN_NAME}: could not update the host-tool visibility of Session {}: {error}",
                json!(session_id)
            );
        }
    }

    fn context_text_for(&self, session_id: Option<&str>) -> String {
        let Some(session_id) = session_id else {
            return String::new();
        };
        let Ok(allowed) = self.allowed_hosts(session_id) else {
            return String::new();
        };
        if allowed.len() <= 1 {
            return String::new();
        }
        let Ok(selected) = self.selected_host(session_id) else {
            return String::new();
        };
        let Some(selected) = selected else {
            return format!(
                "Tool calls run on the local machine, host {}.",
                json!(self.config.local_alias)
            );
        };
        let Some(id) = selected.get("id").and_then(Value::as_str) else {
            return String::new();
        };
        let Some(cwd) = selected.get("cwd").and_then(Value::as_str) else {
            return String::new();
        };
        let display_name = self
            .registered_hosts()
            .ok()
            .and_then(|hosts| {
                hosts
                    .into_iter()
                    .find(|(handle, _)| handle == id)
                    .map(|(_, display_name)| display_name)
            })
            .unwrap_or_else(|| id.to_owned());
        format!(
            "Tool calls run on host {} ({display_name}) in directory {}; relative paths resolve against that directory. The working directory applies to host {}. Tools that do not support this host fail.",
            json!(id),
            json!(cwd),
            json!(self.config.local_alias)
        )
    }

    pub(crate) fn set_allowed_hosts(
        &self,
        session_id: &str,
        hosts: &[AllowedHost],
    ) -> Result<(), String> {
        if hosts.is_empty() {
            return Err("a Session needs at least one host for its tool calls".to_owned());
        }
        if hosts
            .iter()
            .any(|host| matches!(host, AllowedHost::ExecHost { id, .. } if id.is_empty()))
        {
            return Err("an execution host needs an id".to_owned());
        }
        for (index, host) in hosts.iter().enumerate() {
            if hosts
                .iter()
                .take(index)
                .any(|other| other.same_machine(host))
            {
                return Err(match host {
                    AllowedHost::Local => "the local machine is listed more than once".to_owned(),
                    AllowedHost::ExecHost { id, .. } => {
                        format!("host {} is listed more than once", json!(id))
                    }
                });
            }
        }
        let payload = json!({
            "id": session_id,
            "type": ALLOWED_HOSTS_RECORD,
            "data": { "hosts": hosts.iter().map(AllowedHost::to_value).collect::<Vec<_>>() },
        });
        self.call_json(
            session_persistence::SERVICE_NAME,
            session_persistence::METHOD_SESSION_APPEND,
            &payload,
        )?;
        self.sync_agent(session_id);
        Ok(())
    }

    fn execute_list_host(&self, frame: &Value) -> Result<Value, BodyError> {
        let call = frame
            .get("call")
            .ok_or_else(|| BodyError::args("tool execute frame requires call"))?;
        let agent = call.get("agent").and_then(Value::as_str);
        let allowed = match agent {
            Some(agent) => self
                .allowed_hosts(agent)
                .map_err(BodyError::context_unavailable)?,
            None => vec![AllowedHost::Local],
        };
        let aliases = self
            .aliases_for(&allowed)
            .map_err(BodyError::context_unavailable)?;
        Ok(json!(
            aliases
                .iter()
                .map(|alias| json!({ "host": alias.alias, "displayName": alias.display_name }))
                .collect::<Vec<_>>()
        ))
    }

    fn resolve_exec_host_cwd(
        &self,
        agent: &str,
        host_id: &str,
        cwd_arg: Option<&Value>,
        allowed: &[AllowedHost],
    ) -> Result<String, BodyError> {
        let cwds = self
            .host_cwds(agent)
            .map_err(BodyError::context_unavailable)?;
        let base = cwds.get(host_id).cloned().or_else(|| {
            allowed.iter().find_map(|host| match host {
                AllowedHost::ExecHost { id, cwd } if id == host_id => Some(cwd.clone()),
                _ => None,
            })
        });
        let cwd = match cwd_arg {
            Some(Value::String(cwd)) => cwd.clone(),
            Some(Value::Null) | None => base.clone().ok_or_else(|| {
                BodyError::args(format!(
                    "host {} has no directory; pass cwd",
                    json!(host_id)
                ))
            })?,
            Some(_) => return Err(BodyError::args("cwd must be a string")),
        };
        if std::path::Path::new(&cwd).is_absolute() {
            return Ok(cwd);
        }
        let Some(base) = base else {
            return Err(BodyError::args(
                "cwd must be an absolute path when the host has no last directory",
            ));
        };
        Ok(join_host_path(&base, &cwd))
    }

    fn execute_change_host(&self, frame: &Value) -> Result<Value, BodyError> {
        let call = frame
            .get("call")
            .ok_or_else(|| BodyError::args("tool execute frame requires call"))?;
        let args = call.get("arguments").unwrap_or(&Value::Null);
        let Some(agent) = call.get("agent").and_then(Value::as_str) else {
            return Err(BodyError::context_unavailable(
                "change_host requires an owning agent session",
            ));
        };
        let Some(alias) = args.get("host").and_then(Value::as_str) else {
            return Err(BodyError::args("host must be a string"));
        };
        let allowed = self
            .allowed_hosts(agent)
            .map_err(BodyError::context_unavailable)?;
        let registered = self
            .registered_hosts()
            .map_err(BodyError::context_unavailable)?;
        if registered
            .iter()
            .any(|(handle, _)| handle == &self.config.local_alias)
        {
            return Err(BodyError {
                name: "ExecHostAliasConflictError".to_owned(),
                code: Some("EXEC_HOST_ALIAS_CONFLICT".to_owned()),
                message: format!(
                    "execution host {} has the name of the local host; change the exec-host-policy localAlias or the execution host's handle",
                    json!(self.config.local_alias)
                ),
            });
        }
        let aliases = self
            .aliases_for(&allowed)
            .map_err(BodyError::context_unavailable)?;
        let Some(target) = aliases.iter().find(|entry| entry.alias == alias) else {
            let names = aliases
                .iter()
                .map(|entry| json!(entry.alias).to_string())
                .collect::<Vec<_>>()
                .join(", ");
            let names = if names.is_empty() {
                "none".to_owned()
            } else {
                names
            };
            return Err(BodyError::args(format!(
                "unknown host {}; available hosts: {names}",
                json!(alias)
            )));
        };
        let deferred = call.get("parent").is_some_and(|parent| !parent.is_null());
        let cwd_arg = args.get("cwd");
        if target.host.is_none() {
            if cwd_arg.is_some() {
                return Err(BodyError::args(
                    "cwd is not accepted for the local host; it keeps the working directory",
                ));
            }
            self.call_json(
                working_directory::SERVICE_NAME,
                working_directory::METHOD_SET_HOST,
                &json!({ "agent": agent, "host": Value::Null }),
            )
            .map_err(BodyError::context_unavailable)?;
            return Ok(json!({
                "host": target.alias,
                "displayName": target.display_name,
                "cwd": Value::Null,
                "deferred": deferred,
            }));
        }
        let Some(host_id) = target.host.as_deref() else {
            return Err(BodyError::args("unknown host"));
        };
        let cwd = self.resolve_exec_host_cwd(agent, host_id, cwd_arg, &allowed)?;
        self.call_json(
            working_directory::SERVICE_NAME,
            working_directory::METHOD_SET_HOST,
            &json!({ "agent": agent, "host": { "id": host_id, "cwd": cwd } }),
        )
        .map_err(BodyError::context_unavailable)?;
        Ok(json!({
            "host": target.alias,
            "displayName": target.display_name,
            "cwd": cwd,
            "deferred": deferred,
        }))
    }

    fn access_names(&self, allowed: &[AllowedHost]) -> Result<(Vec<String>, bool), String> {
        let aliases = self.aliases_for(allowed)?;
        let names: Vec<String> = aliases
            .iter()
            .map(|alias| json!(alias.alias).to_string())
            .collect();
        Ok((names.clone(), !names.is_empty()))
    }

    fn host_not_allowed(
        &self,
        allowed: &[AllowedHost],
        host_id: Option<&str>,
    ) -> Result<String, String> {
        let where_text = host_id.map_or_else(
            || format!("the local machine, host {}", json!(self.config.local_alias)),
            |id| format!("host {}", json!(id)),
        );
        let (names, any) = self.access_names(allowed)?;
        if !any {
            return Ok(format!(
                "Tool calls of this session cannot run on {where_text}. None of its allowed hosts is available."
            ));
        }
        Ok(format!(
            "Tool calls of this session cannot run on {where_text}. Allowed hosts: {}.",
            names.join(", ")
        ))
    }

    fn moved_local_directory(&self, allowed: &[AllowedHost]) -> Result<String, String> {
        let change = "The local directory of this session cannot change: its tool calls cannot run on the local machine.";
        let (names, any) = self.access_names(allowed)?;
        if !any {
            return Ok(format!("{change} None of its allowed hosts is available."));
        }
        Ok(format!("{change} Allowed hosts: {}.", names.join(", ")))
    }

    fn moves_local(&self, agent: &str, path: &str) -> Result<bool, String> {
        if path.is_empty() {
            return Ok(false);
        }
        let current = self
            .call_json(
                working_directory::SERVICE_NAME,
                working_directory::METHOD_GET,
                &json!({ "agent": agent }),
            )?
            .get("cwd")
            .and_then(Value::as_str)
            .map(str::to_owned)
            .ok_or_else(|| "working-directory get reply carries no cwd".to_owned())?;
        let requested = self.fs_process_path(&json!({ "path": path, "cwd": current }))?;
        Ok(self
            .fs_process_path(&json!({ "path": current }))
            .map_or(true, |current| current != requested))
    }

    fn fs_process_path(&self, payload: &Value) -> Result<String, String> {
        let target = self
            .call_json(fs::SERVICE_NAME, fs::METHOD_RESOLVE, payload)?
            .get("target")
            .cloned()
            .ok_or_else(|| "fs resolve reply carries no target".to_owned())?;
        self.call_json(
            fs::SERVICE_NAME,
            fs::METHOD_PROCESS_PATH,
            &json!({ "target": target }),
        )?
        .get("path")
        .and_then(Value::as_str)
        .map(str::to_owned)
        .ok_or_else(|| "fs process-path reply carries no path".to_owned())
    }

    fn guard_access(&self, payload: &[u8]) -> Result<(), String> {
        let request: Value = serde_json::from_slice(payload)
            .map_err(|error| format!("working-directory/access payload must be JSON: {error}"))?;
        let agent = require_str(&request, "agent")?;
        let live = self
            .call_json(
                agent::SERVICE_NAME,
                agent::METHOD_LIVE,
                &json!({ "sessionId": agent }),
            )
            .ok()
            .and_then(|reply| reply.get("live").and_then(Value::as_bool))
            .unwrap_or(false);
        if !live {
            // An Agent the Host registry does not hold is being placed by its
            // creator, which chooses its host (dsh `keepSessionsOnAllowedHosts`).
            return Ok(());
        }
        let allowed = self.allowed_hosts(&agent)?;
        let local_allowed = allowed
            .iter()
            .any(|entry| matches!(entry, AllowedHost::Local));
        let host = request.get("host");
        match host {
            Some(Value::Object(object)) => {
                let id = object
                    .get("id")
                    .and_then(Value::as_str)
                    .filter(|id| !id.is_empty())
                    .ok_or_else(|| {
                        "working-directory/access host.id must be non-empty".to_owned()
                    })?;
                if !allowed.iter().any(|entry| entry.holds(Some(id))) {
                    return Err(self.host_not_allowed(&allowed, Some(id))?);
                }
            }
            Some(Value::Null) => {
                if !local_allowed {
                    return Err(self.host_not_allowed(&allowed, None)?);
                }
            }
            Some(_) => {
                return Err("working-directory/access host must be an object or null".to_owned());
            }
            None => {
                if let Some(path) = request.get("path").and_then(Value::as_str)
                    && !local_allowed
                    && self.moves_local(&agent, path)?
                {
                    return Err(self.moved_local_directory(&allowed)?);
                }
            }
        }
        Ok(())
    }

    fn serve_set_current_host(&self, request: &Value) -> Result<Value, String> {
        let agent = require_str(request, "agent")?;
        let host = match request.get("host") {
            Some(Value::Null) | None => None,
            Some(host) => {
                let id = host
                    .get("id")
                    .and_then(Value::as_str)
                    .filter(|id| !id.is_empty())
                    .ok_or_else(|| "host.id must be a non-empty string".to_owned())?;
                let cwd = host
                    .get("cwd")
                    .and_then(Value::as_str)
                    .ok_or_else(|| "host.cwd must be a string".to_owned())?;
                if cwd.is_empty() || !std::path::Path::new(cwd).is_absolute() {
                    return Err("host.cwd must be an absolute path".to_owned());
                }
                Some((id.to_owned(), cwd.to_owned()))
            }
        };
        let allowed = self.allowed_hosts(&agent)?;
        let permitted = match &host {
            None => allowed
                .iter()
                .any(|entry| matches!(entry, AllowedHost::Local)),
            Some((id, _)) => allowed.iter().any(|entry| entry.holds(Some(id))),
        };
        if !permitted {
            let names = self
                .aliases_for(&allowed)?
                .iter()
                .map(|entry| json!(entry.alias).to_string())
                .collect::<Vec<_>>()
                .join(", ");
            let names = if names.is_empty() {
                "none".to_owned()
            } else {
                names
            };
            return Err(format!(
                "tool calls of this Session cannot run on {}; allowed hosts: {names}",
                host.as_ref().map_or_else(
                    || "the local machine".to_owned(),
                    |(id, _)| format!("host {}", json!(id))
                )
            ));
        }
        let payload = match host {
            None => json!({ "agent": agent, "host": Value::Null }),
            Some((id, cwd)) => json!({
                "agent": agent,
                "host": { "id": id, "cwd": cwd },
            }),
        };
        self.call_json(
            working_directory::SERVICE_NAME,
            working_directory::METHOD_SET_HOST,
            &payload,
        )?;
        Ok(json!({}))
    }

    fn serve_tool_method(&self, method: u32, request: &Value) -> Result<Value, String> {
        let reply = match method {
            exec_host_policy::METHOD_LIST_HOST_EXECUTE => match self.execute_list_host(request) {
                Ok(value) => json!({ "value": value }),
                Err(error) => error.envelope(),
            },
            exec_host_policy::METHOD_LIST_HOST_RENDER => {
                let value = request.get("value").and_then(Value::as_array);
                let mut lines = vec!["Available hosts:".to_owned()];
                if let Some(hosts) = value {
                    for host in hosts {
                        let alias = host.get("host").and_then(Value::as_str).unwrap_or_default();
                        let display = host
                            .get("displayName")
                            .and_then(Value::as_str)
                            .unwrap_or_default();
                        lines.push(format!("{} ({})", json!(alias), json!(display)));
                    }
                }
                json!([{ "type": "text", "text": lines.join("\n") }])
            }
            exec_host_policy::METHOD_CHANGE_HOST_EXECUTE => {
                match self.execute_change_host(request) {
                    Ok(value) => json!({ "value": value }),
                    Err(error) => error.envelope(),
                }
            }
            exec_host_policy::METHOD_CHANGE_HOST_RENDER => {
                let value = request.get("value").unwrap_or(&Value::Null);
                let host = value
                    .get("host")
                    .and_then(Value::as_str)
                    .unwrap_or_default();
                let display = value
                    .get("displayName")
                    .and_then(Value::as_str)
                    .unwrap_or_default();
                let cwd = value.get("cwd").cloned().unwrap_or(Value::Null);
                let deferred = value
                    .get("deferred")
                    .and_then(Value::as_bool)
                    .unwrap_or(false);
                let where_text = if cwd.is_null() {
                    format!("{} ({display}) in the working directory", json!(host))
                } else {
                    format!("{} ({display}) in {}", json!(host), json!(cwd))
                };
                let text = if deferred {
                    format!(
                        "Tool calls run on {where_text} from the next {RUN_CODE_NAME} call; this program keeps running on its current host."
                    )
                } else {
                    format!("Tool calls now run on {where_text}.")
                };
                json!([{ "type": "text", "text": text }])
            }
            exec_host_policy::METHOD_CHANGE_HOST_PRESENT_CALL => {
                let args = request.get("args").cloned().unwrap_or(Value::Null);
                let host = args.get("host").and_then(Value::as_str).unwrap_or_default();
                json!({
                    "card": "generic",
                    "title": format!("Change host to {host}"),
                    "kind": "other",
                    "rawInput": args,
                })
            }
            _ => return Err(format!("unknown {PLUGIN_NAME} tool method {method}")),
        };
        Ok(reply)
    }

    pub(crate) fn serve(&self, method: u32, payload: &[u8]) -> Result<Vec<u8>, String> {
        let request: Value = if payload.is_empty() {
            json!({})
        } else {
            serde_json::from_slice(payload)
                .map_err(|error| format!("{PLUGIN_NAME} payload must be JSON: {error}"))?
        };
        let reply = match method {
            exec_host_policy::METHOD_DESCRIBE => json!({
                "plugin": PLUGIN_NAME,
                "service": exec_host_policy::SERVICE_NAME,
                "abiVersion": ABI_VERSION,
            }),
            exec_host_policy::METHOD_ALLOWED_HOSTS => {
                let session = require_str(&request, "session")?;
                let hosts = self.allowed_hosts(&session)?;
                json!({ "hosts": hosts.iter().map(AllowedHost::to_value).collect::<Vec<_>>() })
            }
            exec_host_policy::METHOD_SET_ALLOWED_HOSTS => {
                let session = require_str(&request, "session")?;
                let hosts = request
                    .get("hosts")
                    .and_then(Value::as_array)
                    .ok_or_else(|| "hosts must be an array".to_owned())?;
                let mut parsed = Vec::with_capacity(hosts.len());
                for host in hosts {
                    parsed.push(
                        AllowedHost::from_value(host)
                            .ok_or_else(|| "hosts entry is not a valid allowed host".to_owned())?,
                    );
                }
                self.set_allowed_hosts(&session, &parsed)?;
                json!({})
            }
            exec_host_policy::METHOD_CURRENT_HOST => {
                let agent = require_str(&request, "agent")?;
                json!({ "host": self.current_host(&agent)? })
            }
            exec_host_policy::METHOD_SET_CURRENT_HOST => self.serve_set_current_host(&request)?,
            exec_host_policy::METHOD_CAN_SWITCH_HOSTS => {
                let session = require_str(&request, "session")?;
                json!({ "canSwitch": self.allowed_hosts(&session)?.len() > 1 })
            }
            exec_host_policy::METHOD_LOCAL_ALIAS => {
                json!({ "localAlias": self.config.local_alias })
            }
            exec_host_policy::METHOD_CONTEXT_TEXT => {
                let session = fr_wire::context::context_session(&request)?;
                Value::String(self.context_text_for(session.as_deref()))
            }
            exec_host_policy::METHOD_LIST_HOST_EXECUTE
            | exec_host_policy::METHOD_LIST_HOST_RENDER
            | exec_host_policy::METHOD_CHANGE_HOST_EXECUTE
            | exec_host_policy::METHOD_CHANGE_HOST_RENDER
            | exec_host_policy::METHOD_CHANGE_HOST_PRESENT_CALL => {
                self.serve_tool_method(method, &request)?
            }
            other => return Err(format!("unknown {PLUGIN_NAME} method {other}")),
        };
        serde_json::to_vec(&reply).map_err(|error| format!("reply encode: {error}"))
    }
}

pub(crate) fn join_host_path(base: &str, path: &str) -> String {
    let mut parts: Vec<&str> = Vec::new();
    let combined = if path.starts_with('/') {
        path.to_owned()
    } else {
        format!("{base}/{path}")
    };
    for part in combined.split('/') {
        match part {
            "" | "." => {}
            ".." => {
                parts.pop();
            }
            other => parts.push(other),
        }
    }
    format!("/{}", parts.join("/"))
}

fn require_str(request: &Value, field: &str) -> Result<String, String> {
    request
        .get(field)
        .and_then(Value::as_str)
        .filter(|value| !value.is_empty())
        .map(str::to_owned)
        .ok_or_else(|| format!("{field} must be a non-empty string"))
}

pub(crate) fn descriptor_json() -> String {
    json!({
        "name": PLUGIN_NAME,
        "version": env!("CARGO_PKG_VERSION"),
        "provide": [exec_host_policy::SERVICE_NAME],
        "inject": [
            "agent",
            "execHosts",
            "fs",
            "tools",
            "working-directory",
            "session-persistence",
            "system-prompt",
        ],
        "listen": {
            "agent/created": 1,
            "session/event": 2,
            "session/disposed": 3,
            "working-directory/access": 4,
        },
    })
    .to_string()
}

pub(crate) fn tool_rows() -> Vec<Value> {
    use exec_host_policy as wire;
    vec![
        json!({
            "name": "list_host",
            "description": "List the hosts your tool calls can run on and their display names.",
            "parameters": {
                "type": "object",
                "properties": {},
                "additionalProperties": false,
            },
            "output": {
                "schema": {
                    "type": "array",
                    "items": {
                        "type": "object",
                        "additionalProperties": false,
                        "properties": {
                            "host": { "type": "string" },
                            "displayName": { "type": "string" },
                        },
                        "required": ["host", "displayName"],
                    },
                },
                "render": { "service": wire::SERVICE_NAME, "method": wire::METHOD_LIST_HOST_RENDER },
            },
            "execute": { "service": wire::SERVICE_NAME, "method": wire::METHOD_LIST_HOST_EXECUTE },
            "isConcurrencySafe": true,
            "conditional": true,
        }),
        json!({
            "name": "change_host",
            "description": "Select the host that your following tool calls run on; tool names and parameters stay the same. Tools that do not support the selected host fail; select a host that supports them. Called from a run_code program, the selection applies from the next run_code call, and the program's tool calls stay on its current host.",
            "parameters": {
                "type": "object",
                "properties": {
                    "host": {
                        "type": "string",
                        "description": "Host to run the following tool calls on. Use list_host to find host names.",
                    },
                    "cwd": {
                        "type": "string",
                        "description": "Directory on the host that relative paths resolve against; relative to the host's last directory. Defaults to the last directory used on that host, at first the one this session was given there. Not accepted for the local host.",
                    },
                },
                "required": ["host"],
                "additionalProperties": false,
            },
            "output": {
                "schema": {
                    "type": "object",
                    "additionalProperties": false,
                    "properties": {
                        "host": { "type": "string" },
                        "displayName": { "type": "string" },
                        "cwd": { "oneOf": [{ "type": "string" }, { "type": "null" }] },
                        "deferred": { "type": "boolean" },
                    },
                    "required": ["host", "displayName", "cwd", "deferred"],
                },
                "render": { "service": wire::SERVICE_NAME, "method": wire::METHOD_CHANGE_HOST_RENDER },
            },
            "execute": { "service": wire::SERVICE_NAME, "method": wire::METHOD_CHANGE_HOST_EXECUTE },
            "presentCall": { "service": wire::SERVICE_NAME, "method": wire::METHOD_CHANGE_HOST_PRESENT_CALL },
            "conditional": true,
        }),
    ]
}

fn register_tools(link: &HostLink) -> Result<Vec<String>, String> {
    let mut ids = Vec::with_capacity(2);
    for row in tool_rows() {
        let registered = (|| -> Result<String, String> {
            let bytes = serde_json::to_vec(&row)
                .map_err(|error| format!("tool registration encode failed: {error}"))?;
            let reply = link.require(tools::SERVICE_NAME, tools::METHOD_REGISTER, &bytes)?;
            let document: Value = serde_json::from_slice(&reply)
                .map_err(|error| format!("tool registration decode failed: {error}"))?;
            document
                .get("id")
                .and_then(Value::as_str)
                .map(str::to_owned)
                .ok_or_else(|| "tool registration reply lacks id".to_owned())
        })();
        match registered {
            Ok(id) => ids.push(id),
            Err(error) => {
                unregister_tools(link, &ids);
                return Err(error);
            }
        }
    }
    Ok(ids)
}

fn unregister_tools(link: &HostLink, ids: &[String]) {
    for id in ids {
        let payload = serde_json::to_vec(&json!({ "id": id })).unwrap_or_default();
        let _ = link.require(tools::SERVICE_NAME, tools::METHOD_UNREGISTER, &payload);
    }
}

fn context_registration() -> Value {
    json!({
        "name": CONTEXT_NAME,
        "order": CONTEXT_ORDER,
        "text": {
            "textProvider": {
                "service": exec_host_policy::SERVICE_NAME,
                "method": exec_host_policy::METHOD_CONTEXT_TEXT,
            },
        },
        "interpolate": false,
        "required": true,
    })
}

fn report_setup_failure(message: &str) {
    use std::io::Write as _;
    let _ = writeln!(std::io::stderr(), "fr: {PLUGIN_NAME}: {message}");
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

pub(crate) unsafe extern "C" fn setup(
    host: *const HostExports,
    config: *const u8,
    config_len: usize,
) -> *mut c_void {
    if host.is_null() {
        report_setup_failure("setup requires a host vtable");
        return std::ptr::null_mut();
    }
    let config_bytes: &[u8] = if config.is_null() || config_len == 0 {
        b"null"
    } else {
        // SAFETY: the activation contract keeps `config` readable for this call.
        unsafe { fr_host_link::read_host_slice(config, config_len) }
    };
    let value: Value = match serde_json::from_slice(config_bytes) {
        Ok(value) => value,
        Err(error) => {
            report_setup_failure(&format!("config decode failed: {error}"));
            return std::ptr::null_mut();
        }
    };
    let normalized = if value.is_null() { json!({}) } else { value };
    let config = match resolve_config(&normalized) {
        Ok(config) => config,
        Err(error) => {
            report_setup_failure(&error);
            return std::ptr::null_mut();
        }
    };
    // SAFETY: the vtable pointer is valid for this call; the copy stays
    // callable until teardown returns.
    let link = HostLink::new(unsafe { *host });
    for target in [system_prompt::SERVICE_NAME, tools::SERVICE_NAME] {
        if let Err(error) = link.grant(target, exec_host_policy::SERVICE_NAME) {
            report_setup_failure(&format!("grant failed: {error}"));
            return std::ptr::null_mut();
        }
    }
    if let Err(error) = link.watch(
        system_prompt::SERVICE_NAME,
        system_prompt::METHOD_RELEASE_BY_OWNER,
    ) {
        report_setup_failure(&format!("context release watch failed: {error}"));
        return std::ptr::null_mut();
    }
    let registration = match serde_json::to_vec(&context_registration()) {
        Ok(bytes) => bytes,
        Err(error) => {
            report_setup_failure(&format!("context encode failed: {error}"));
            return std::ptr::null_mut();
        }
    };
    if let Err(error) = link.require(
        system_prompt::SERVICE_NAME,
        system_prompt::METHOD_REGISTER_CONTEXT,
        &registration,
    ) {
        report_setup_failure(&format!("context register failed: {error}"));
        return std::ptr::null_mut();
    }
    let tool_ids = match register_tools(&link) {
        Ok(ids) => ids,
        Err(error) => {
            report_setup_failure(&format!("tool registration failed: {error}"));
            return std::ptr::null_mut();
        }
    };
    let state = ShellState::new(link, config, tool_ids);
    // Existing live Agents receive their masks now; failures are contained.
    if let Ok(reply) = state.call_json(agent::SERVICE_NAME, agent::METHOD_LIST, &json!({}))
        && let Some(sessions) = reply.get("sessionIds").and_then(Value::as_array)
    {
        for session in sessions.iter().filter_map(Value::as_str) {
            state.sync_agent(session);
        }
    }
    Box::into_raw(Box::new(state)).cast::<c_void>()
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
    if handle.is_null() {
        return STATUS_FAILED;
    }
    let payload: &[u8] = if payload.is_null() || payload_len == 0 {
        &[]
    } else {
        // SAFETY: the host delivers `payload_len` readable bytes.
        unsafe { fr_host_link::read_host_slice(payload, payload_len) }
    };
    // SAFETY: the handle was produced by `setup` and is valid until teardown.
    let state = unsafe { &*handle.cast::<ShellState>() };
    match state.serve(method, payload) {
        Ok(reply) => {
            // SAFETY: host buffer contract.
            if unsafe { write_out(&reply, out, out_cap, out_len) } {
                STATUS_OK
            } else {
                STATUS_CAPACITY
            }
        }
        Err(error) => {
            let body = json!({ "error": error }).to_string();
            // SAFETY: host buffer contract.
            let _ = unsafe { write_out(body.as_bytes(), out, out_cap, out_len) };
            STATUS_FAILED
        }
    }
}

pub(crate) unsafe extern "C" fn on_event(
    handle: *mut c_void,
    event: u32,
    _mode: u32,
    in_data: *const u8,
    in_len: usize,
    _next_available: u32,
    out: *mut u8,
    cap: usize,
    out_len: *mut usize,
) -> i32 {
    if handle.is_null() {
        return STATUS_FAILED;
    }
    let payload: &[u8] = if in_len == 0 || in_data.is_null() {
        &[]
    } else {
        // SAFETY: the host delivers `in_len` readable bytes.
        unsafe { fr_host_link::read_host_slice(in_data, in_len) }
    };
    // SAFETY: the handle was produced by `setup` and is valid until teardown.
    let state = unsafe { &*handle.cast::<ShellState>() };
    let parsed: Value = serde_json::from_slice(payload).unwrap_or(Value::Null);
    let session_id = parsed
        .get("sessionId")
        .and_then(Value::as_str)
        .map(str::to_owned);
    match event {
        EV_AGENT_CREATED => {
            if let Some(session) = session_id.as_deref() {
                state.sync_agent(session);
            }
        }
        EV_SESSION_EVENT => {
            if let Some(session) = session_id.as_deref()
                && parsed.pointer("/event/type").and_then(Value::as_str)
                    == Some(ALLOWED_HOSTS_RECORD)
            {
                state.sync_agent(session);
            }
        }
        EV_SESSION_DISPOSED => {
            if let Some(session) = session_id.as_deref() {
                let _ = state.call_json(
                    tools::SERVICE_NAME,
                    tools::METHOD_SET_AGENT_TOOLS,
                    &json!({ "agent": session, "source": TOOL_SOURCE, "names": [] }),
                );
            }
        }
        EV_WORKING_DIRECTORY_ACCESS => match state.guard_access(payload) {
            Ok(()) => return dougong_abi::STATUS_DEFERRED,
            Err(message) => {
                let body = json!({ "error": message }).to_string();
                // SAFETY: host buffer contract.
                let _ = unsafe { write_out(body.as_bytes(), out, cap, out_len) };
                return STATUS_FAILED;
            }
        },
        other => {
            let body =
                json!({ "error": format!("unknown {PLUGIN_NAME} event {other}") }).to_string();
            // SAFETY: host buffer contract.
            let _ = unsafe { write_out(body.as_bytes(), out, cap, out_len) };
            return STATUS_FAILED;
        }
    }
    // SAFETY: host buffer contract.
    if unsafe { write_out(payload, out, cap, out_len) } {
        STATUS_OK
    } else {
        STATUS_CAPACITY
    }
}

pub(crate) unsafe extern "C" fn on_next(
    _handle: *mut c_void,
    event: u32,
    _chain_status: i32,
    data: *const u8,
    len: usize,
    out: *mut u8,
    cap: usize,
    out_len: *mut usize,
) -> i32 {
    if event != EV_WORKING_DIRECTORY_ACCESS {
        return STATUS_FAILED;
    }
    let payload: &[u8] = if len == 0 || data.is_null() {
        &[]
    } else {
        // SAFETY: the host delivers `len` readable bytes.
        unsafe { fr_host_link::read_host_slice(data, len) }
    };
    // SAFETY: host buffer contract.
    if unsafe { write_out(payload, out, cap, out_len) } {
        STATUS_OK
    } else {
        STATUS_CAPACITY
    }
}

pub(crate) unsafe extern "C" fn teardown(handle: *mut c_void) {
    if handle.is_null() {
        return;
    }
    // SAFETY: the handle was produced by `setup` and torn down exactly once.
    let state = unsafe { Box::from_raw(handle.cast::<ShellState>()) };
    unregister_tools(&state.link, &state.tool_ids);
}
