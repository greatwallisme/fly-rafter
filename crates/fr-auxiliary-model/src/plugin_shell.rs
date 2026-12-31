// Rust guideline compliant 2026-12-30
//! The C-ABI dylib shell for the `auxiliaryModel` service (dsh
//! `@deepseek-ai/dsh-auxiliary-model` 1:1).
//!
//! The shell parses the shared row configuration, holds the declaration and
//! preference tables, and resolves one task's route and reasoning effort
//! against the `llm` service catalog and model metadata.

use std::ffi::c_void;
use std::sync::Mutex;

use dougong_abi::{HostExports, STATUS_CAPACITY, STATUS_FAILED, STATUS_OK, write_out};
use fr_host_link::HostLink;
use fr_wire::services::auxiliary_model as wire;
use fr_wire::services::llm;
use serde_json::{Value, json};

use crate::config::{Config, Route};
use crate::core::{
    AutomaticPreview, AuxiliaryModelCore, DefaultEffort, DefaultModel, LlmSeam, LocalizedText,
    ModelError, ModelPreference, Notice, Preference, TaskDescriptor,
};

/// The dylib artifact's plugin name.
pub const PLUGIN_NAME: &str = "fr-auxiliary-model";

/// The static descriptor the loader consumes.
fn descriptor_json() -> String {
    json!({
        "name": PLUGIN_NAME,
        "version": env!("CARGO_PKG_VERSION"),
        "provide": [wire::SERVICE_NAME],
        "inject": ["llm"],
        "listen": {},
    })
    .to_string()
}

/// The model-catalog seam over the copied host vtable.
struct WireLlm {
    link: HostLink,
}

impl LlmSeam for WireLlm {
    fn list_models(&self, provider: &str) -> Result<Vec<String>, String> {
        let bytes = serde_json::to_vec(&json!({ "provider": provider }))
            .map_err(|error| format!("llm list-models encode failed: {error}"))?;
        let reply = self
            .link
            .require(llm::SERVICE_NAME, llm::METHOD_LIST_MODELS, &bytes)?;
        let parsed: Value = serde_json::from_slice(&reply)
            .map_err(|error| format!("llm list-models decode failed: {error}"))?;
        Ok(parsed
            .get("models")
            .and_then(Value::as_array)
            .map(|models| {
                models
                    .iter()
                    .filter_map(|model| model.get("id").and_then(Value::as_str).map(str::to_owned))
                    .collect()
            })
            .unwrap_or_default())
    }

    fn resolve_efforts(&self, provider: &str, model: &str) -> Result<Vec<String>, String> {
        let bytes = serde_json::to_vec(&json!({ "provider": provider, "model": model }))
            .map_err(|error| format!("llm resolve-model-info encode failed: {error}"))?;
        let reply = self
            .link
            .require(llm::SERVICE_NAME, llm::METHOD_RESOLVE_MODEL_INFO, &bytes)?;
        let parsed: Value = serde_json::from_slice(&reply)
            .map_err(|error| format!("llm resolve-model-info decode failed: {error}"))?;
        Ok(parsed
            .pointer("/reasoning/efforts")
            .and_then(Value::as_array)
            .map(|efforts| {
                efforts
                    .iter()
                    .filter_map(|effort| {
                        effort.get("id").and_then(Value::as_str).map(str::to_owned)
                    })
                    .collect()
            })
            .unwrap_or_default())
    }
}

/// Parses one `defaultModel` word.
fn parse_default_model(value: Option<&Value>) -> Result<DefaultModel, String> {
    match value.and_then(Value::as_str) {
        Some("primary") => Ok(DefaultModel::Primary),
        Some("auxiliary") => Ok(DefaultModel::Auxiliary),
        _ => Err("defaultModel must be \"primary\" or \"auxiliary\"".to_owned()),
    }
}

/// Parses one `defaultEffort` word.
fn parse_default_effort(value: Option<&Value>) -> Result<DefaultEffort, String> {
    match value.and_then(Value::as_str) {
        Some("lowest") => Ok(DefaultEffort::Lowest),
        Some("inherit") => Ok(DefaultEffort::Inherit),
        _ => Err("defaultEffort must be \"lowest\" or \"inherit\"".to_owned()),
    }
}

/// Parses one optional task label (`LocalizedText`).
fn parse_label(value: Option<&Value>) -> Result<Option<LocalizedText>, String> {
    match value {
        None | Some(Value::Null) => Ok(None),
        Some(value) => LocalizedText::parse(value).map(Some),
    }
}

/// Parses one optional `notice` word (dsh `notice` union).
fn parse_notice(value: Option<&Value>) -> Result<Option<Notice>, String> {
    match value.and_then(Value::as_str) {
        None => Ok(None),
        Some("history") => Ok(Some(Notice::History)),
        Some("fullAccess") => Ok(Some(Notice::FullAccess)),
        Some("sessionLog") => Ok(Some(Notice::SessionLog)),
        Some(_) => Err("notice must be \"history\", \"fullAccess\", or \"sessionLog\"".to_owned()),
    }
}

/// Parses one task descriptor request (the registration names it `id`,
/// the select request names it `task`).
fn parse_task(request: &Value) -> Result<TaskDescriptor, String> {
    let id = request
        .get("task")
        .or_else(|| request.get("id"))
        .and_then(Value::as_str)
        .filter(|id| !id.is_empty())
        .ok_or_else(|| "id must be a non-empty string".to_owned())?;
    Ok(TaskDescriptor {
        id: id.to_owned(),
        label: parse_label(request.get("label"))?,
        notice: parse_notice(request.get("notice"))?,
        default_model: parse_default_model(request.get("defaultModel"))?,
        default_effort: parse_default_effort(request.get("defaultEffort"))?,
    })
}

/// Parses one preference row request (dsh `AuxiliaryTaskPreference`).
fn parse_preference(request: &Value) -> Result<(String, Preference), String> {
    let task = request
        .get("task")
        .and_then(Value::as_str)
        .filter(|task| !task.is_empty())
        .ok_or_else(|| "task must be a non-empty string".to_owned())?;
    let model = match request.get("model") {
        None | Some(Value::Null) => None,
        Some(Value::String(word)) if word == "auxiliary" => Some(ModelPreference::Auxiliary),
        Some(Value::String(word)) if word == "primary" => Some(ModelPreference::Primary),
        Some(Value::Object(_)) => Some(ModelPreference::Exact(Route::parse(&request["model"])?)),
        Some(_) => {
            return Err(
                "model must be \"auxiliary\", \"primary\", or {provider, model}".to_owned(),
            );
        }
    };
    let reasoning_effort = match request.get("reasoningEffort") {
        None | Some(Value::Null) => None,
        Some(Value::String(effort)) if !effort.is_empty() => Some(effort.clone()),
        Some(_) => return Err("reasoningEffort must be a non-empty string".to_owned()),
    };
    Ok((
        task.to_owned(),
        Preference {
            model,
            reasoning_effort,
        },
    ))
}

/// Parses the optional primary route of one select request.
fn parse_primary(request: &Value) -> Result<Option<Route>, String> {
    match request.get("primary") {
        None | Some(Value::Null) => Ok(None),
        Some(value) => Route::parse(value).map(Some),
    }
}

/// One activation's service state.
struct ShellState {
    link: HostLink,
    core: Mutex<AuxiliaryModelCore>,
}

/// Encodes one failure into the wire error envelope.
fn error_envelope(error: &ModelError) -> Vec<u8> {
    let mut envelope = serde_json::Map::new();
    envelope.insert("name".to_owned(), json!(error.name));
    envelope.insert("message".to_owned(), json!(error.message));
    if let Some(code) = error.code {
        envelope.insert("code".to_owned(), json!(code));
    }
    json!({ "error": envelope }).to_string().into_bytes()
}

/// Locks the core, tolerating a poisoned holder (plain state; a panic must
/// not escape an `extern "C"` entry and abort the host).
fn lock_core(state: &ShellState) -> std::sync::MutexGuard<'_, AuxiliaryModelCore> {
    state
        .core
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

/// Publishes the `auxiliary-model/changed` notification (dsh `notify`).
fn emit_changed(state: &ShellState) {
    if let Err(error) = state.link.emit_checked(wire::EVENT_CHANGED, b"{}") {
        eprintln!("fr-auxiliary-model: {error}");
    }
}

/// The `register-task` arm.
fn register_task(state: &ShellState, request: &Value) -> Result<Value, ModelError> {
    let descriptor = parse_task(request).map_err(ModelError::plain)?;
    let owner = state.link.caller_activation();
    let changed = lock_core(state).register_task(owner, descriptor)?;
    if changed {
        emit_changed(state);
    }
    Ok(json!({ "registered": true }))
}

/// The `register-preference` arm.
fn register_preference(state: &ShellState, request: &Value) -> Result<Value, ModelError> {
    let (task, preference) = parse_preference(request).map_err(ModelError::plain)?;
    let owner = state.link.caller_activation();
    lock_core(state).register_preference(owner, &task, preference)?;
    Ok(json!({ "registered": true }))
}

/// The `unregister-preference` arm.
fn unregister_preference(state: &ShellState, request: &Value) -> Result<Value, ModelError> {
    let task = request
        .get("task")
        .and_then(Value::as_str)
        .filter(|task| !task.is_empty())
        .ok_or_else(|| ModelError::plain("task must be a non-empty string"))?;
    lock_core(state).unregister_preference(task);
    Ok(json!({ "unregistered": true }))
}

/// The `select` arm.
fn select(state: &ShellState, request: &Value) -> Result<Value, ModelError> {
    let task = parse_task(request).map_err(ModelError::plain)?;
    let primary = parse_primary(request).map_err(ModelError::plain)?;
    let selection =
        lock_core(state).select(&task, primary.as_ref(), &WireLlm { link: state.link })?;
    if let Some(warning) = &selection.warning {
        eprintln!("fr-auxiliary-model: {warning}");
    }
    let mut reply = serde_json::Map::new();
    reply.insert("route".to_owned(), json!(selection.route));
    if let Some(effort) = &selection.reasoning_effort {
        reply.insert("reasoningEffort".to_owned(), json!(effort));
    }
    Ok(Value::Object(reply))
}

/// The `list` arm (dsh `AuxiliarySlotDescriptor` rows).
fn list(state: &ShellState) -> Value {
    let tasks: Vec<Value> = lock_core(state)
        .list()
        .into_iter()
        .map(|task| {
            let mut entry = serde_json::Map::new();
            entry.insert(
                "settingsNs".to_owned(),
                json!(format!("auxiliary-model-{}", task.id)),
            );
            if let Some(notice) = task.notice {
                entry.insert("notice".to_owned(), json!(notice));
            }
            entry.insert("id".to_owned(), json!(task.id));
            if let Some(label) = task.label {
                entry.insert("label".to_owned(), json!(label));
            }
            entry.insert("defaultModel".to_owned(), json!(task.default_model));
            entry.insert("defaultEffort".to_owned(), json!(task.default_effort));
            Value::Object(entry)
        })
        .collect();
    json!({ "tasks": tasks })
}

/// Parses the `previewAutomatic` catalog map (`{provider: [models] | null}`).
fn parse_catalog(
    request: &Value,
) -> Result<std::collections::BTreeMap<String, Option<Vec<String>>>, String> {
    let Some(map) = request.get("catalog").and_then(Value::as_object) else {
        return Err("catalog must be an object".to_owned());
    };
    let mut catalog = std::collections::BTreeMap::new();
    for (provider, listing) in map {
        let models = match listing {
            Value::Null => None,
            Value::Array(items) => Some(
                items
                    .iter()
                    .map(|item| {
                        item.as_str()
                            .filter(|id| !id.is_empty())
                            .map(str::to_owned)
                            .ok_or_else(|| "catalog entries must be non-empty strings".to_owned())
                    })
                    .collect::<Result<Vec<_>, _>>()?,
            ),
            _ => return Err("catalog entries must be arrays or null".to_owned()),
        };
        catalog.insert(provider.clone(), models);
    }
    Ok(catalog)
}

/// The `preview-automatic` arm.
fn preview_automatic(state: &ShellState, request: &Value) -> Result<Value, ModelError> {
    let catalog = parse_catalog(request).map_err(ModelError::plain)?;
    let preview = lock_core(state).preview_automatic(&catalog);
    let automatic = match preview {
        AutomaticPreview::Route(route) => json!(route),
        AutomaticPreview::Primary => json!("primary"),
        AutomaticPreview::Blocked => Value::Null,
    };
    Ok(json!({ "automatic": automatic }))
}

/// The `release-by-owner` arm.
fn release_owner(state: &ShellState, request: &Value) -> Result<Value, ModelError> {
    let owner = request
        .get("owner")
        .and_then(Value::as_u64)
        .ok_or_else(|| ModelError::plain("release payload requires an owner"))?;
    let changed = lock_core(state).release_owner(owner);
    if changed {
        emit_changed(state);
    }
    Ok(json!({}))
}

/// Serves one inbound `auxiliaryModel` call.
fn dispatch(state: &ShellState, method: u32, payload: &[u8]) -> Result<Vec<u8>, ModelError> {
    let request: Value = if payload.is_empty() {
        json!({})
    } else {
        serde_json::from_slice(payload)
            .map_err(|error| ModelError::plain(format!("payload must be JSON: {error}")))?
    };
    let reply = match method {
        wire::METHOD_DESCRIBE => json!({
            "plugin": PLUGIN_NAME,
            "service": wire::SERVICE_NAME,
            "abiVersion": dougong_abi::ABI_VERSION,
        }),
        wire::METHOD_REGISTER_TASK => register_task(state, &request)?,
        wire::METHOD_REGISTER_PREFERENCE => register_preference(state, &request)?,
        wire::METHOD_UNREGISTER_PREFERENCE => unregister_preference(state, &request)?,
        wire::METHOD_SELECT => select(state, &request)?,
        wire::METHOD_LIST => list(state),
        wire::METHOD_RELEASE_BY_OWNER => release_owner(state, &request)?,
        wire::METHOD_PREVIEW_AUTOMATIC => preview_automatic(state, &request)?,
        other => {
            return Err(ModelError::plain(format!(
                "unknown {PLUGIN_NAME} method {other}"
            )));
        }
    };
    serde_json::to_vec(&reply)
        .map_err(|error| ModelError::plain(format!("reply encode failed: {error}")))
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
    let config_bytes: &[u8] = if config.is_null() {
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
    let config = match Config::parse(&value) {
        Ok(config) => config,
        Err(error) => {
            report_setup_failure(&error);
            return std::ptr::null_mut();
        }
    };
    // SAFETY: the vtable pointer is valid for this call; the copy stays
    // callable until teardown returns.
    let vtable = unsafe { *host };
    let state = ShellState {
        link: HostLink::new(vtable),
        core: Mutex::new(AuxiliaryModelCore::new(config)),
    };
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
    match dispatch(state, method, bytes) {
        Ok(reply) => {
            // SAFETY: the out buffer and length slot are caller-owned.
            if unsafe { write_out(&reply, out, out_cap, out_len) } {
                STATUS_OK
            } else {
                STATUS_CAPACITY
            }
        }
        Err(error) => {
            // SAFETY: same host buffer contract.
            let _ = unsafe { write_out(&error_envelope(&error), out, out_cap, out_len) };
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
    let _ = unsafe { Box::from_raw(handle.cast::<ShellState>()) };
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
    // No listeners are declared; the host never routes events here.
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
    // No waterfall is declared.
    STATUS_FAILED
}

#[cfg(test)]
mod tests;
