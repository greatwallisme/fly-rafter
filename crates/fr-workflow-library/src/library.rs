// Rust guideline compliant 2026-12-23
//! The saved workflow script library domain and service face.

use std::collections::{HashMap, HashSet};
use std::path::Path;
use std::sync::Mutex;

use fr_host_link::HostLink;
use fr_wire::services::{
    commands, fs, workflow as workflow_wire, workflow_library as library_wire, working_directory,
};
use fr_workflow::{has_meta_statement, validate_meta};
use serde_json::{Value, json};

/// The plugin name.
pub const PLUGIN_NAME: &str = "fr-workflow-library";
/// The provided service name.
pub const SERVICE_NAME: &str = library_wire::SERVICE_NAME;
/// The workflow name rule (shared with the capabilities-command name rule).
pub const WORKFLOW_NAME_PATTERN: &str = "/^[a-z][a-z0-9_-]*$/u";
/// Command names reserved by first-party workflow surfaces.
const RESERVED_SCRIPT_NAMES: &[&str] = &["workflows"];

/// Whether one workflow name is a safe file stem and slash-command name.
#[must_use]
pub fn name_is_valid(name: &str) -> bool {
    let mut chars = name.chars();
    let Some(first) = chars.next() else {
        return false;
    };
    first.is_ascii_lowercase()
        && chars.all(|ch| ch.is_ascii_lowercase() || ch.is_ascii_digit() || ch == '_' || ch == '-')
}

fn reserved_script_name(name: &str) -> bool {
    RESERVED_SCRIPT_NAMES.contains(&name)
}

/// The outbound call seam used by the library domain.
pub trait LibraryHost {
    /// Performs one synchronous service call.
    ///
    /// # Errors
    ///
    /// The transport refusal text.
    fn require(&self, service: &str, method: u32, payload: &[u8]) -> Result<Vec<u8>, String>;
}

impl LibraryHost for HostLink {
    fn require(&self, service: &str, method: u32, payload: &[u8]) -> Result<Vec<u8>, String> {
        Self::require(self, service, method, payload)
    }
}

impl<T: LibraryHost + ?Sized> LibraryHost for &T {
    fn require(&self, service: &str, method: u32, payload: &[u8]) -> Result<Vec<u8>, String> {
        (**self).require(service, method, payload)
    }
}

/// The workflow library plugin state.
#[derive(Debug)]
pub struct WorkflowLibrary<H: LibraryHost = HostLink> {
    link: H,
    user_dir: Option<String>,
    registered: Mutex<HashMap<String, u64>>,
}

impl<H: LibraryHost> WorkflowLibrary<H> {
    /// Builds the library over one host seam.
    #[must_use]
    pub fn new(link: H) -> Self {
        let user_dir = fr_config::resolve_home(None)
            .ok()
            .map(|path| path.display().to_string());
        Self {
            link,
            user_dir,
            registered: Mutex::new(HashMap::new()),
        }
    }

    /// Builds the library over an explicit user library root (tests).
    #[cfg(test)]
    pub(crate) fn test_with_user_dir(link: H, user_dir: Option<String>) -> Self {
        Self {
            link,
            user_dir,
            registered: Mutex::new(HashMap::new()),
        }
    }

    /// Scans and registers saved script commands for the initial project
    /// directory and the user library.
    pub fn scan_initial(&self) {
        let Ok(cwd) = std::env::current_dir() else {
            return;
        };
        let cwd = cwd.display().to_string();
        self.scan_and_register(&cwd);
    }

    fn require_json(&self, service: &str, method: u32, payload: &Value) -> Result<Value, String> {
        let bytes = serde_json::to_vec(payload)
            .map_err(|error| format!("workflow library payload encode failed: {error}"))?;
        let reply = self.link.require(service, method, &bytes)?;
        serde_json::from_slice(&reply)
            .map_err(|error| format!("workflow library reply decode failed: {error}"))
    }

    fn resolve_cwd(&self, request: &Value) -> Result<String, String> {
        if let Some(cwd) = request
            .get("cwd")
            .and_then(Value::as_str)
            .filter(|cwd| !cwd.is_empty())
        {
            return Ok(cwd.to_owned());
        }
        let agent = request
            .get("agent")
            .and_then(Value::as_str)
            .filter(|agent| !agent.is_empty())
            .ok_or_else(|| "workflow library requires cwd or agent".to_owned())?;
        for method in [
            working_directory::METHOD_GET,
            working_directory::METHOD_ENSURE,
        ] {
            if let Ok(reply) = self.require_json(
                working_directory::SERVICE_NAME,
                method,
                &json!({ "agent": agent }),
            ) && let Some(cwd) = reply.get("cwd").and_then(Value::as_str)
            {
                return Ok(cwd.to_owned());
            }
        }
        Err(format!(
            "workflow library cannot resolve the working directory for {agent}"
        ))
    }

    /// The configured user library root (`$FR_HOME/workflows`). Requests
    /// cannot redirect it to another directory.
    fn resolved_user_dir(&self, _request: &Value) -> Option<String> {
        self.user_dir.clone()
    }

    fn fs_list_dir(&self, dir: &str, cwd: &str) -> Result<Vec<Value>, String> {
        let resolved = self.require_json(
            fs::SERVICE_NAME,
            fs::METHOD_RESOLVE,
            &json!({ "path": dir, "cwd": cwd }),
        )?;
        let target = resolved
            .get("target")
            .cloned()
            .ok_or_else(|| "fs resolve reply lacks target".to_owned())?;
        let stat = self.require_json(
            fs::SERVICE_NAME,
            fs::METHOD_STAT,
            &json!({ "target": target }),
        )?;
        if stat.get("info").is_none_or(Value::is_null) {
            return Ok(Vec::new());
        }
        let listed = self.require_json(
            fs::SERVICE_NAME,
            fs::METHOD_LIST_DIR,
            &json!({ "target": target }),
        )?;
        Ok(listed
            .get("entries")
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default())
    }

    fn fs_read_text(&self, target: &Value) -> Result<String, String> {
        let reply = self.require_json(
            fs::SERVICE_NAME,
            fs::METHOD_READ_TEXT,
            &json!({ "target": target }),
        )?;
        reply
            .get("text")
            .and_then(Value::as_str)
            .map(str::to_owned)
            .ok_or_else(|| "fs read-text reply lacks text".to_owned())
    }

    /// Lists saved scripts from the project and user libraries (project
    /// shadows a same-named user script unless a single scope is requested).
    ///
    /// # Errors
    ///
    /// The filesystem directory scan refusal text.
    pub fn list_scripts(
        &self,
        cwd: &str,
        user_dir: Option<&str>,
        scope: Option<&str>,
    ) -> Result<Vec<Value>, String> {
        let dirs: Vec<(&str, String)> = match scope {
            None => std::iter::once(("project", format!("{cwd}/.fly-rafter/workflows")))
                .chain(user_dir.map(|dir| ("user", format!("{dir}/workflows"))))
                .collect(),
            Some("project") => vec![("project", format!("{cwd}/.fly-rafter/workflows"))],
            Some("user") => user_dir
                .map(|dir| vec![("user", format!("{dir}/workflows"))])
                .unwrap_or_default(),
            Some(other) => return Err(format!("unknown workflow library scope {other}")),
        };
        let mut scripts: Vec<Value> = Vec::new();
        let mut seen: HashSet<String> = HashSet::new();
        for (scope, dir) in dirs {
            let entries = self.fs_list_dir(&dir, cwd)?;
            for entry in entries {
                let name = entry.get("name").and_then(Value::as_str).unwrap_or("");
                if !Path::new(name)
                    .extension()
                    .is_some_and(|extension| extension.eq_ignore_ascii_case("js"))
                {
                    continue;
                }
                let kind = entry.get("kind").and_then(Value::as_str).unwrap_or("");
                if !kind.eq_ignore_ascii_case("file") {
                    continue;
                }
                let Some(target) = entry.get("target") else {
                    continue;
                };
                let display_path = target
                    .get("display_path")
                    .and_then(Value::as_str)
                    .unwrap_or(name)
                    .to_owned();
                let text = match self.fs_read_text(target) {
                    Ok(text) => text,
                    Err(error) => {
                        scripts.push(json!({
                            "name": name.trim_end_matches(".js"),
                            "scope": scope,
                            "path": display_path,
                            "error": error,
                        }));
                        continue;
                    }
                };
                match split_saved_script(&text) {
                    Ok((meta_value, body)) => match validate_meta(&meta_value) {
                        Ok(meta) => {
                            if seen.insert(meta.name.clone()) {
                                scripts.push(json!({
                                    "name": meta.name,
                                    "description": meta.description,
                                    "whenToUse": meta.when_to_use,
                                    "phases": meta.phases,
                                    "scope": scope,
                                    "path": display_path,
                                    "meta": meta_value,
                                    "script": body,
                                }));
                            }
                        }
                        Err(error) => scripts.push(json!({
                            "name": name.trim_end_matches(".js"),
                            "scope": scope,
                            "path": display_path,
                            "error": error.message,
                        })),
                    },
                    Err(error) => scripts.push(json!({
                        "name": name.trim_end_matches(".js"),
                        "scope": scope,
                        "path": display_path,
                        "error": error,
                    })),
                }
            }
        }
        scripts.sort_by(|left, right| {
            let left_name = left.get("name").and_then(Value::as_str).unwrap_or("");
            let right_name = right.get("name").and_then(Value::as_str).unwrap_or("");
            left_name.cmp(right_name)
        });
        Ok(scripts)
    }

    fn find_script(
        &self,
        cwd: &str,
        user_dir: Option<&str>,
        name: &str,
    ) -> Result<Option<Value>, String> {
        Ok(self
            .list_scripts(cwd, user_dir, None)?
            .into_iter()
            .find(|entry| {
                entry.get("error").is_none()
                    && entry.get("name").and_then(Value::as_str) == Some(name)
            }))
    }

    fn register_script_command(&self, entry: &Value) -> Result<(), String> {
        let Some(name) = entry.get("name").and_then(Value::as_str) else {
            return Ok(());
        };
        if reserved_script_name(name) {
            return Ok(());
        }
        if !name_is_valid(name) {
            return Err(format!(
                "workflow name \"{name}\" must match {WORKFLOW_NAME_PATTERN}"
            ));
        }
        let description = entry
            .get("description")
            .and_then(Value::as_str)
            .unwrap_or("Run a saved workflow");
        {
            let cache = self
                .registered
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            if cache.contains_key(name) {
                return Ok(());
            }
        }
        let payload = json!({
            "name": name,
            "description": description,
            "endpoint": {
                "service": SERVICE_NAME,
                "method": library_wire::METHOD_COMMAND,
            },
        });
        match self.require_json(commands::SERVICE_NAME, commands::METHOD_REGISTER, &payload) {
            Ok(reply) => {
                let token = reply
                    .get("token")
                    .and_then(Value::as_u64)
                    .ok_or_else(|| format!("commands register reply lacks token for /{name}"))?;
                self.registered
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner)
                    .insert(name.to_owned(), token);
                Ok(())
            }
            Err(error) => {
                if self
                    .registered
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner)
                    .contains_key(name)
                {
                    Ok(())
                } else {
                    Err(error)
                }
            }
        }
    }

    fn unregister_script_command(&self, name: &str) {
        let token = self
            .registered
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .remove(name);
        let Some(token) = token else {
            return;
        };
        if let Err(error) = self.require_json(
            commands::SERVICE_NAME,
            commands::METHOD_UNREGISTER,
            &json!({ "token": token }),
        ) {
            eprintln!("fr: workflow-library: command /{name} was not unregistered: {error}");
        }
    }

    fn scan_and_register(&self, cwd: &str) {
        let user_dir = self.user_dir.clone();
        let scripts = match self.list_scripts(cwd, user_dir.as_deref(), None) {
            Ok(scripts) => scripts,
            Err(error) => {
                eprintln!("fr: workflow-library: initial scan failed for {cwd}: {error}");
                return;
            }
        };
        for entry in scripts {
            if entry.get("error").is_none()
                && let Err(error) = self.register_script_command(&entry)
                && let Some(name) = entry.get("name").and_then(Value::as_str)
            {
                eprintln!("fr: workflow-library: command /{name} was not registered: {error}");
            }
        }
    }

    /// Serves one `workflowLibrary` method.
    ///
    /// # Errors
    ///
    /// The payload decode, validation, or transport failure text.
    pub fn serve(&self, method: u32, payload: &[u8]) -> Result<Vec<u8>, String> {
        let request: Value = if payload.is_empty() {
            json!({})
        } else {
            serde_json::from_slice(payload)
                .map_err(|error| format!("workflowLibrary payload must be JSON: {error}"))?
        };
        let reply = match method {
            library_wire::METHOD_DESCRIBE => json!({
                "name": PLUGIN_NAME,
                "service": SERVICE_NAME,
                "abiVersion": dougong_abi::ABI_VERSION,
            }),
            library_wire::METHOD_LIST => {
                let cwd = self.resolve_cwd(&request)?;
                let user_dir = self.resolved_user_dir(&request);
                let scope = request.get("scope").and_then(Value::as_str);
                let mut scripts = self.list_scripts(&cwd, user_dir.as_deref(), scope)?;
                for entry in &mut scripts {
                    if entry.get("error").is_some() {
                        continue;
                    }
                    let result = self.register_script_command(entry);
                    if let Err(error) = result {
                        let name = entry
                            .get("name")
                            .and_then(Value::as_str)
                            .unwrap_or("")
                            .to_owned();
                        eprintln!(
                            "fr: workflow-library: command /{name} was not registered: {error}"
                        );
                        if let Some(object) = entry.as_object_mut() {
                            object.insert("commandError".to_owned(), Value::String(error));
                        }
                    }
                }
                json!({ "scripts": scripts })
            }
            library_wire::METHOD_SAVE => self.save_script(&request)?,
            library_wire::METHOD_READ => {
                let cwd = self.resolve_cwd(&request)?;
                let user_dir = self.resolved_user_dir(&request);
                let name = request
                    .get("name")
                    .and_then(Value::as_str)
                    .filter(|name| !name.is_empty())
                    .ok_or_else(|| "workflowLibrary read requires name".to_owned())?;
                self.find_script(&cwd, user_dir.as_deref(), name)?
                    .map_or_else(|| json!({}), |script| json!({ "script": script }))
            }
            library_wire::METHOD_RUN => self.run_script(&request)?,
            library_wire::METHOD_COMMAND => self.command(&request)?,
            other => return Err(format!("workflowLibrary provides no method {other}")),
        };
        serde_json::to_vec(&reply)
            .map_err(|error| format!("workflowLibrary reply encode failed: {error}"))
    }

    #[expect(
        clippy::too_many_lines,
        reason = "save validates name/scope/meta, preflights registration and writes atomically in one ordered flow"
    )]
    fn save_script(&self, request: &Value) -> Result<Value, String> {
        let cwd = self.resolve_cwd(request)?;
        let scope = request
            .get("scope")
            .and_then(Value::as_str)
            .unwrap_or("project");
        let user_dir = self.resolved_user_dir(request);
        let meta_value = request.get("meta").cloned().unwrap_or(Value::Null);
        let meta = validate_meta(&meta_value).map_err(|error| error.message)?;
        if !name_is_valid(&meta.name) {
            return Err(format!(
                "workflowLibrary save name \"{}\" must match {WORKFLOW_NAME_PATTERN}",
                meta.name
            ));
        }
        if reserved_script_name(&meta.name) {
            return Err(format!(
                "workflowLibrary save name \"{}\" is reserved by a first-party workflow surface",
                meta.name
            ));
        }
        let script = request
            .get("script")
            .and_then(Value::as_str)
            .filter(|script| !script.is_empty())
            .ok_or_else(|| "workflowLibrary save requires script".to_owned())?;
        if has_meta_statement(script) {
            return Err(
                "workflowLibrary save script must not carry its own meta statement".to_owned(),
            );
        }
        let base = match scope {
            "project" => format!("{cwd}/.fly-rafter/workflows"),
            "user" => {
                let home = user_dir
                    .ok_or_else(|| "workflowLibrary save user scope requires FR_HOME".to_owned())?;
                format!("{home}/workflows")
            }
            other => return Err(format!("unknown workflow library scope {other}")),
        };
        let overwrite = request
            .get("overwrite")
            .and_then(Value::as_bool)
            .unwrap_or(false);
        let path = format!("{base}/{}.js", meta.name);
        let entry = json!({
            "name": meta.name,
            "description": meta.description,
            "meta": meta_value,
            "script": script,
            "path": path,
            "scope": scope,
        });
        let registered_before = self
            .registered
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .contains_key(&meta.name);
        if !registered_before && let Err(error) = self.register_script_command(&entry) {
            return Err(format!(
                "workflowLibrary save cannot register /{}: {error}",
                meta.name
            ));
        }
        let write_result = (|| -> Result<(), String> {
            if let Err(error) = self.require_json(
                fs::SERVICE_NAME,
                fs::METHOD_MKDIR,
                &json!({ "path": base, "cwd": cwd }),
            ) {
                eprintln!("fr: workflow-library: workflow library mkdir note: {error}");
            }
            let meta_json = serde_json::to_string_pretty(&meta_value)
                .map_err(|error| format!("workflow meta encode failed: {error}"))?;
            let content = format!("export const meta = {meta_json};\n{script}\n");
            let resolved = self.require_json(
                fs::SERVICE_NAME,
                fs::METHOD_RESOLVE,
                &json!({ "path": path, "cwd": cwd }),
            )?;
            let target = resolved
                .get("target")
                .cloned()
                .ok_or_else(|| "fs resolve reply lacks target".to_owned())?;
            let mut payload = json!({
                "target": target,
                "content": content,
            });
            if !overwrite {
                payload["expected"] = json!({ "kind": "create-if-absent" });
            }
            self.require_json(fs::SERVICE_NAME, fs::METHOD_WRITE_TEXT, &payload)
                .map_err(|error| format!("workflow script write failed: {error}"))?;
            Ok(())
        })();
        if let Err(error) = write_result {
            if !registered_before {
                self.unregister_script_command(&meta.name);
            }
            return Err(error);
        }
        Ok(json!({
            "path": path,
            "command": format!("/{}", meta.name),
        }))
    }

    fn start_payload(agent: &str, entry: &Value, raw_input: Option<&str>) -> Result<Value, String> {
        let name = entry
            .get("name")
            .and_then(Value::as_str)
            .unwrap_or("workflow");
        let script = entry
            .get("script")
            .and_then(Value::as_str)
            .ok_or_else(|| format!("/{name}: saved workflow script body is unavailable"))?;
        let meta = entry
            .get("meta")
            .cloned()
            .ok_or_else(|| format!("/{name}: saved workflow meta is unavailable"))?;
        let mut payload = json!({
            "parent": agent,
            "script": script,
            "meta": meta,
            "record": true,
            "background": { "maxResultChars": 50_000 },
        });
        if let Some(raw) = raw_input.map(str::trim).filter(|raw| !raw.is_empty()) {
            payload["args"] =
                serde_json::from_str(raw).unwrap_or_else(|_| Value::String(raw.to_owned()));
        }
        Ok(payload)
    }

    fn start_script(&self, agent: &str, entry: &Value, raw_input: Option<&str>) -> Value {
        let name = entry
            .get("name")
            .and_then(Value::as_str)
            .unwrap_or("workflow");
        let payload = match Self::start_payload(agent, entry, raw_input) {
            Ok(payload) => payload,
            Err(error) => {
                return json!({ "kind": "error", "text": error });
            }
        };
        match self.require_json(
            workflow_wire::SERVICE_NAME,
            workflow_wire::METHOD_START,
            &payload,
        ) {
            Ok(reply) => {
                let run_id = reply.get("runId").and_then(Value::as_str).unwrap_or("?");
                json!({
                    "kind": "success",
                    "text": format!("Started workflow {name} (run {run_id})."),
                })
            }
            Err(error) => json!({
                "kind": "error",
                "text": format!("/{name}: workflow start failed: {error}"),
            }),
        }
    }

    fn run_script(&self, request: &Value) -> Result<Value, String> {
        let agent = request
            .get("agent")
            .and_then(Value::as_str)
            .filter(|agent| !agent.is_empty())
            .ok_or_else(|| "workflowLibrary run requires agent".to_owned())?;
        let cwd = self.resolve_cwd(request)?;
        let user_dir = self.resolved_user_dir(request);
        let name = request
            .get("name")
            .and_then(Value::as_str)
            .filter(|name| !name.is_empty())
            .ok_or_else(|| "workflowLibrary run requires name".to_owned())?;
        let entry = self
            .find_script(&cwd, user_dir.as_deref(), name)?
            .ok_or_else(|| format!("/{name}: saved workflow script was not found"))?;
        let raw_input = request
            .get("args")
            .filter(|value| !value.is_null())
            .map(Value::to_string)
            .or_else(|| {
                request
                    .get("rawInput")
                    .and_then(Value::as_str)
                    .map(str::to_owned)
            });
        let payload = Self::start_payload(agent, &entry, raw_input.as_deref())?;
        self.require_json(
            workflow_wire::SERVICE_NAME,
            workflow_wire::METHOD_START,
            &payload,
        )
    }

    fn command(&self, request: &Value) -> Result<Value, String> {
        let agent = request
            .get("agent")
            .and_then(Value::as_str)
            .filter(|agent| !agent.is_empty())
            .ok_or_else(|| "workflowLibrary command requires agent".to_owned())?;
        let name = request
            .get("name")
            .and_then(Value::as_str)
            .filter(|name| !name.is_empty())
            .ok_or_else(|| "workflowLibrary command requires name".to_owned())?;
        let cwd = self.resolve_cwd(request)?;
        let user_dir = self.resolved_user_dir(request);
        let entry = match self.find_script(&cwd, user_dir.as_deref(), name) {
            Ok(Some(entry)) => entry,
            Ok(None) => {
                return Ok(json!({
                    "kind": "error",
                    "text": format!("/{name}: saved workflow script was not found"),
                }));
            }
            Err(error) => {
                return Ok(json!({
                    "kind": "error",
                    "text": format!("/{name}: {error}"),
                }));
            }
        };
        let raw_input = request.get("rawInput").and_then(Value::as_str);
        Ok(self.start_script(agent, &entry, raw_input))
    }
}

/// Splits one saved workflow file (`export const meta = <json>;` plus the
/// script body) into the meta value and body.
///
/// # Errors
///
/// The missing or malformed header text.
pub fn split_saved_script(text: &str) -> Result<(Value, String), String> {
    let trimmed = text.trim_start();
    let rest = trimmed
        .strip_prefix("export const meta =")
        .ok_or_else(|| "saved workflow script lacks an `export const meta =` header".to_owned())?;
    let mut stream = serde_json::Deserializer::from_str(rest).into_iter::<Value>();
    let value = stream
        .next()
        .ok_or_else(|| "saved workflow script meta block is empty".to_owned())?
        .map_err(|error| format!("saved workflow script meta block is not JSON: {error}"))?;
    let consumed = stream.byte_offset();
    let after = &rest[consumed..];
    let after = after.trim_start();
    let after = after
        .strip_prefix(';')
        .ok_or_else(|| "saved workflow script meta block must end with `;`".to_owned())?;
    Ok((value, after.trim_start_matches(['\r', '\n']).to_owned()))
}
