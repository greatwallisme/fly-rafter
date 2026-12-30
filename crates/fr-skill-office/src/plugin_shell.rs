// Rust guideline compliant 2026-12-30
//! The C-ABI dylib shell for the bundled `office` skill provider (dsh
//! `skill-office` 1:1).
//!
//! `setup` registers the provider's callback endpoints with the `skills`
//! service (`dsh-office`); the provider answers `list`/`get` from the
//! packaged `office/SKILL.md` asset (or an absolute `asset-root` override)
//! and appends the configured Python environment section to the loaded
//! body. `teardown` unregisters the provider.

use std::ffi::c_void;
use std::path::Path;
use std::sync::Mutex;

use dougong_abi::{HostExports, STATUS_CAPACITY, STATUS_FAILED, STATUS_OK, write_out};
use fr_host_link::HostLink;
use fr_wire::services::skill_office;
use fr_wire::services::skills;
use serde_json::{Value, json};

/// The dylib artifact's plugin name.
pub const PLUGIN_NAME: &str = "fr-skill-office";

/// The provider name the registry records (dsh `name: 'dsh-office'`).
pub const PROVIDER_NAME: &str = "dsh-office";

/// The skill name this provider registers.
pub const SKILL_NAME: &str = "office";

/// The packaged skill body (the dsh `assets/office/SKILL.md` verbatim).
pub const PACKAGED_SKILL: &str = include_str!("../assets/office/SKILL.md");

/// The skill precedence rank (dsh `BUNDLED_SKILL_RANK`).
pub const BUNDLED_SKILL_RANK: i64 = 600;

/// The Python environment sections (dsh `PYTHON_ENVIRONMENT_SECTIONS`
/// verbatim).
pub const PYTHON_WORKSPACE_DEPENDENCIES: &str = "Follow an explicit user or applicable AGENTS.md requirement for a Python environment. Otherwise call `load_workspace_dependencies` and run scripts with its Python executable and bundled libraries. Do not install packages or search for a system Python for the default workflow. If the tool is unavailable, use an already configured environment and report a missing dependency only when it prevents the requested operation.";
/// The `'user'` Python environment section (dsh verbatim).
pub const PYTHON_USER: &str = "Follow an explicit user or applicable AGENTS.md requirement for a Python environment. Otherwise use the project's or user's existing Python, such as `python3` or `python` on PATH. Before the first script, check that this Python can import the libraries the workflow needs. If Python or a library is missing, tell the user which packages to install; do not install packages into a global environment without the user's agreement.";

/// The resolved row configuration.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RowConfig {
    /// Absolute assets directory containing the `office` skill folder;
    /// `None` uses the packaged asset.
    pub asset_root: Option<String>,
    /// Python environment named at the end of the loaded skill.
    pub python_environment: PythonEnvironment,
}

/// The Python environment choice.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PythonEnvironment {
    /// Direct the model to the bundled workspace dependencies.
    WorkspaceDependencies,
    /// Direct the model to the project's or user's existing Python.
    User,
}

impl PythonEnvironment {
    /// The appended section text (dsh verbatim).
    #[must_use]
    pub const fn section(self) -> &'static str {
        match self {
            Self::WorkspaceDependencies => PYTHON_WORKSPACE_DEPENDENCIES,
            Self::User => PYTHON_USER,
        }
    }
}

/// Parses one row config (dsh `Config`: `assetRoot` absolute string and
/// `pythonEnvironment` union, default `workspace-dependencies`).
///
/// # Errors
///
/// The dsh refusal texts.
pub fn resolve_config(config: &Value) -> Result<RowConfig, String> {
    let asset_root = match config.get("asset-root") {
        None | Some(Value::Null) => None,
        Some(Value::String(path)) if !path.is_empty() => {
            if !Path::new(path).is_absolute() {
                return Err("skill-office: assetRoot must be an absolute directory".to_owned());
            }
            Some(path.clone())
        }
        Some(Value::String(_)) => {
            return Err("skill-office: assetRoot must be a non-empty string".to_owned());
        }
        Some(_) => return Err("skill-office: asset-root must be a string".to_owned()),
    };
    let python_environment = match config.get("python-environment") {
        None | Some(Value::Null) => PythonEnvironment::WorkspaceDependencies,
        Some(Value::String(word)) if word == "workspace-dependencies" => {
            PythonEnvironment::WorkspaceDependencies
        }
        Some(Value::String(word)) if word == "user" => PythonEnvironment::User,
        Some(Value::String(other)) => {
            return Err(format!(
                "skill-office: python-environment must be \"workspace-dependencies\" or \"user\", got {other:?}"
            ));
        }
        Some(_) => return Err("skill-office: python-environment must be a string".to_owned()),
    };
    Ok(RowConfig {
        asset_root,
        python_environment,
    })
}

/// The parsed skill file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ParsedSkill {
    /// The frontmatter description.
    pub description: String,
    /// The body after the frontmatter.
    pub content: String,
}

/// Parses one skill file's YAML frontmatter and body (dsh `parseSkill`).
///
/// # Errors
///
/// The dsh missing-frontmatter, missing-description, or YAML errors.
pub fn parse_skill(raw: &str, path: &str) -> Result<ParsedSkill, String> {
    let trimmed = raw.strip_prefix('\u{feff}').unwrap_or(raw);
    let mut lines = trimmed.split_inclusive('\n');
    let Some(first) = lines.next() else {
        return Err(format!("skill-office: {path} has no YAML frontmatter"));
    };
    if first.trim_end_matches(['\r', '\n']) != "---" {
        return Err(format!("skill-office: {path} has no YAML frontmatter"));
    }
    let mut frontmatter = String::new();
    let mut consumed = first.len();
    let mut closed = false;
    for line in lines {
        consumed += line.len();
        if line.trim_end_matches(['\r', '\n']) == "---" {
            closed = true;
            break;
        }
        frontmatter.push_str(line);
    }
    if !closed {
        return Err(format!("skill-office: {path} has no YAML frontmatter"));
    }
    let metadata: Value = serde_yaml_ng::from_str(&frontmatter)
        .map_err(|error| format!("skill-office: {path} has no YAML frontmatter: {error}"))?;
    let description = metadata
        .get("description")
        .and_then(Value::as_str)
        .filter(|description| !description.is_empty())
        .ok_or_else(|| format!("skill-office: {path} has no description"))?;
    Ok(ParsedSkill {
        description: description.to_owned(),
        content: trimmed[consumed..].trim().to_owned(),
    })
}

/// One read outcome of the skill file.
enum SkillRead {
    Loaded(ParsedSkill),
    /// Missing or invalid metadata: persistent until the file changes.
    PersistentFailure(String),
    /// Any other read error: discovery stays incomplete so the registry
    /// retries on a later read.
    TransientFailure(String),
}

/// The provider logic over one resolved config (independent of the host
/// link so the tests drive it directly).
#[derive(Debug)]
pub struct Provider {
    /// The resolved row configuration.
    pub config: RowConfig,
    /// Distinct failure messages already reported.
    reported: Mutex<std::collections::HashSet<String>>,
}

impl Provider {
    /// Builds the provider over one config.
    #[must_use]
    pub fn new(config: RowConfig) -> Self {
        Self {
            config,
            reported: Mutex::new(std::collections::HashSet::new()),
        }
    }

    /// Reports one distinct persistent failure once (the dsh warning-once
    /// behavior).
    fn report_persistent(&self, message: &str) {
        let mut reported = self
            .reported
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if reported.insert(message.to_owned()) {
            eprintln!("fr-skill-office: {message}");
        }
    }

    /// Reads and parses the skill file (packaged asset or asset root).
    fn read_skill(&self) -> SkillRead {
        let Some(root) = &self.config.asset_root else {
            let path = "packaged:office/SKILL.md";
            return match parse_skill(PACKAGED_SKILL, path) {
                Ok(skill) => SkillRead::Loaded(skill),
                Err(error) => SkillRead::PersistentFailure(error),
            };
        };
        let path = Path::new(root).join(SKILL_NAME).join("SKILL.md");
        let display = path.display().to_string();
        match fr_fs_util::read_to_string_bounded(&path, fr_fs_util::CONFIG_LIMIT, "skill-office") {
            Ok(raw) => match parse_skill(&raw, &display) {
                Ok(skill) => SkillRead::Loaded(skill),
                Err(error) => SkillRead::PersistentFailure(error),
            },
            Err(error) if error.is_not_found() => {
                SkillRead::PersistentFailure(format!("skill-office: {display} is missing: {error}"))
            }
            Err(error) => SkillRead::TransientFailure(format!("skill-office: {display}: {error}")),
        }
    }

    /// The loaded skill definition with the Python environment section
    /// appended (dsh `get`).
    ///
    /// # Errors
    ///
    /// The transient asset read failure.
    pub fn load_skill(&self) -> Result<Option<Value>, String> {
        match self.read_skill() {
            SkillRead::Loaded(skill) => {
                let content = format!(
                    "{}\n\n## Python environment\n\n{}",
                    skill.content,
                    self.config.python_environment.section()
                );
                let mut value = json!({
                    "name": SKILL_NAME,
                    "description": skill.description,
                    "invocation": { "modelInvocable": true, "userInvocable": true },
                    "source": "bundled",
                    "provider": PROVIDER_NAME,
                    "content": content,
                });
                if let Some(root) = &self.config.asset_root
                    && let Some(object) = value.as_object_mut()
                {
                    object.insert(
                        "resourceBase".to_owned(),
                        json!({
                            "kind": "directory",
                            "path": Path::new(root).join(SKILL_NAME).display().to_string(),
                        }),
                    );
                }
                Ok(Some(value))
            }
            SkillRead::PersistentFailure(message) => {
                self.report_persistent(&message);
                Ok(None)
            }
            SkillRead::TransientFailure(error) => Err(error),
        }
    }

    /// The provider list reply (dsh provider `list`): one candidate, or an
    /// empty complete catalog for a persistent failure.
    ///
    /// # Errors
    ///
    /// The transient asset read failure.
    pub fn list_skills(&self) -> Result<Value, String> {
        match self.read_skill() {
            SkillRead::Loaded(skill) => {
                let mut candidate = json!({
                    "name": SKILL_NAME,
                    "description": skill.description,
                    "invocation": { "modelInvocable": true, "userInvocable": true },
                    "source": "bundled",
                    "provider": PROVIDER_NAME,
                    "rank": BUNDLED_SKILL_RANK,
                });
                if let Some(root) = &self.config.asset_root
                    && let Some(object) = candidate.as_object_mut()
                {
                    object.insert(
                        "resourceBase".to_owned(),
                        json!({
                            "kind": "directory",
                            "path": Path::new(root).join(SKILL_NAME).display().to_string(),
                        }),
                    );
                }
                Ok(json!({ "candidates": [candidate], "complete": true }))
            }
            SkillRead::PersistentFailure(message) => {
                self.report_persistent(&message);
                Ok(json!({ "candidates": [], "complete": true }))
            }
            SkillRead::TransientFailure(error) => Err(error),
        }
    }
}

/// The per-activation shell state.
#[derive(Debug)]
pub struct ShellState {
    link: HostLink,
    provider: Provider,
    token: Mutex<Option<String>>,
}

impl ShellState {
    /// Builds the shell over one resolved config.
    #[must_use]
    pub fn new(link: HostLink, config: RowConfig) -> Self {
        Self {
            link,
            provider: Provider::new(config),
            token: Mutex::new(None),
        }
    }

    /// Registers the provider with the `skills` service (dsh
    /// `ctx.skills.registerProvider`).
    fn register_provider(&self) -> Result<String, String> {
        let payload = json!({
            "name": PROVIDER_NAME,
            "list": { "service": skill_office::SERVICE_NAME, "method": skill_office::METHOD_PROVIDER_LIST },
            "get": { "service": skill_office::SERVICE_NAME, "method": skill_office::METHOD_PROVIDER_GET },
        });
        let bytes = serde_json::to_vec(&payload)
            .map_err(|error| format!("skill-office provider register encode failed: {error}"))?;
        let reply = self.link.require(
            skills::SERVICE_NAME,
            skills::METHOD_REGISTER_PROVIDER,
            &bytes,
        )?;
        let document: Value = serde_json::from_slice(&reply)
            .map_err(|error| format!("skill-office provider register decode failed: {error}"))?;
        let token = document
            .get("token")
            .and_then(Value::as_str)
            .filter(|token| !token.is_empty())
            .ok_or_else(|| "skill-office provider register reply lacks token".to_owned())?
            .to_owned();
        *self
            .token
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = Some(token.clone());
        Ok(token)
    }

    /// Unregisters the provider (teardown).
    fn unregister_provider(&self) {
        let token = self
            .token
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .take();
        let Some(token) = token else {
            return;
        };
        let Ok(bytes) = serde_json::to_vec(&json!({ "token": token })) else {
            return;
        };
        let _ = self.link.require_status(
            skills::SERVICE_NAME,
            skills::METHOD_UNREGISTER_PROVIDER,
            &bytes,
        );
    }
}

/// The static descriptor the loader consumes.
pub(crate) fn descriptor_json() -> String {
    json!({
        "name": PLUGIN_NAME,
        "version": env!("CARGO_PKG_VERSION"),
        "provide": [skill_office::SERVICE_NAME],
        "inject": [skills::SERVICE_NAME],
        "listen": {},
    })
    .to_string()
}

/// Writes one activation refusal where an operator can read it.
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
    let link = HostLink::new(unsafe { *host });
    let state = Box::new(ShellState::new(link, config));
    if let Err(error) = link.grant(skills::SERVICE_NAME, skill_office::SERVICE_NAME) {
        report_setup_failure(&format!("grant failed: {error}"));
        return std::ptr::null_mut();
    }
    if let Err(error) = state.register_provider() {
        report_setup_failure(&error);
        return std::ptr::null_mut();
    }
    Box::into_raw(state).cast::<c_void>()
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
    let reply = match dispatch(state, method, payload) {
        Ok(reply) => reply,
        Err(error) => {
            let body = json!({ "error": { "name": "Error", "message": error } }).to_string();
            // SAFETY: host buffer contract.
            let _ = unsafe { write_out(body.as_bytes(), out, out_cap, out_len) };
            return STATUS_FAILED;
        }
    };
    // SAFETY: host buffer contract.
    if unsafe { write_out(&reply, out, out_cap, out_len) } {
        STATUS_OK
    } else {
        STATUS_CAPACITY
    }
}

/// Serves one method of this plugin's callback face.
fn dispatch(state: &ShellState, method: u32, payload: &[u8]) -> Result<Vec<u8>, String> {
    let reply = match method {
        skill_office::METHOD_DESCRIBE => json!({
            "plugin": PLUGIN_NAME,
            "service": skill_office::SERVICE_NAME,
            "methods": ["describe", "providerList", "providerGet"],
        }),
        skill_office::METHOD_PROVIDER_LIST => {
            let _request: Value = if payload.is_empty() {
                json!({})
            } else {
                serde_json::from_slice(payload)
                    .map_err(|error| format!("{PLUGIN_NAME} payload must be JSON: {error}"))?
            };
            state.provider.list_skills()?
        }
        skill_office::METHOD_PROVIDER_GET => {
            let request: Value = if payload.is_empty() {
                json!({})
            } else {
                serde_json::from_slice(payload)
                    .map_err(|error| format!("{PLUGIN_NAME} payload must be JSON: {error}"))?
            };
            let name = request
                .get("name")
                .and_then(Value::as_str)
                .unwrap_or_default();
            if name == SKILL_NAME {
                json!({ "skill": state.provider.load_skill()? })
            } else {
                json!({ "skill": null })
            }
        }
        other => return Err(format!("unknown {PLUGIN_NAME} method {other}")),
    };
    serde_json::to_vec(&reply).map_err(|error| format!("reply encode: {error}"))
}

pub(crate) unsafe extern "C" fn teardown(handle: *mut c_void) {
    if handle.is_null() {
        return;
    }
    // SAFETY: the handle was produced by `setup` and torn down exactly once.
    let state = unsafe { Box::from_raw(handle.cast::<ShellState>()) };
    state.unregister_provider();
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
