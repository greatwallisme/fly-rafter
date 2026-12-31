// Rust guideline compliant 2026-11-23
//! The C-ABI dylib plugin shell for `fr-agent-preset` (W3-b; PRD 19.2
//! 条 52).
//!
//! The registry body (`crate::registry`) answers the roster, the document
//! reads, and the selection write chain; the shell drives the durable
//! seams over the copied host vtable (`session-persistence` append and
//! the `session-projections` state reads — the descriptor's static
//! injects) and publishes `agent-preset/selected` through the bus emit.

use crate::registry::{Registry, render_plugins_yaml};
use dougong_abi::{
    ABI_VERSION, HostExports, PluginExports, STATUS_CAPACITY, STATUS_DEFERRED, STATUS_FAILED,
    STATUS_OK, write_out,
};
pub use fr_host_link::HostLink;
use serde_json::{Value, json};

/// The dylib artifact's plugin name.
pub const PLUGIN_NAME: &str = "fr-agent-preset";

/// Every service this artifact provides.
pub const PROVIDED_SERVICES: &[&str] = &["agentPresets"];

/// Every service this artifact injects (descriptor static edges; PRD
/// 19.2 条 52).
///
/// The selection write chain appends the durable record through the
/// `session-persistence` face; the blank judgment reads the
/// `turnBoundary` projection through `session-projections`. The
/// preset-mode slice adds the executor's two write faces: the
/// restriction/presentation requires address the `tools` fabric and the
/// search-caps write addresses `builtin-tools` — declared static injects
/// so dougong's require gate (step 1: inject bypasses the grant table)
/// authorizes them and the assembler parks this activation until both
/// providers commit (the cycle check passes: neither fabric injects
/// agentPresets).
///
/// The pre-step plan-mode bridge requires `plan-mode` (provided by the
/// same `fr-tools-builtin` activation as `builtin-tools`): its waterfall
/// listener must not live in the fs provider itself, because dougong
/// holds that provider's instance lock across the deferred continuation
/// while downstream pre-step listeners resolve file/image paths through
/// `fs`.
pub const INJECTED_SERVICES: &[&str] = &[
    "session-persistence",
    "session-projections",
    "tools",
    "builtin-tools",
    "plan-mode",
];

/// Method selector: face metadata echo.
pub const METHOD_DESCRIBE: u32 = 0;

/// Method selector: the selection roster (the dsh `remoteExportList`).
pub const METHOD_ROSTER: u32 = 1;

/// Method selector: one declaration's plugins YAML (the dsh
/// `readDocument`).
pub const METHOD_READ_DOCUMENT: u32 = 2;

/// Method selector: the selection write chain (the dsh `select`).
pub const METHOD_SELECT: u32 = 3;

/// Method selector: the driver mount (the dsh `composeAgent` setup's
/// `presets.mount`; the executor's per-session consequences face).
pub const METHOD_MOUNT: u32 = 4;

/// Method selector: the declared-composition inventory (the dsh
/// `compositionInventory`; the plugin-inventory snapshot's
/// `agentPresets` join source).
pub const METHOD_COMPOSITIONS: u32 = 5;

/// Method selector: the identity resolve (the dsh `resolve`; the
/// default `selected-default ?? default` when the payload names none).
pub const METHOD_RESOLVE: u32 = 6;

/// The durable event type the selection appends (declared by
/// `fr-subagent`; the type vocabulary is shared, the writer changes).
pub const PRESET_SELECTED_EVENT: &str = "agent-preset/selected";

/// The projection key the blank judgment reads (the dsh
/// `turnBoundary`).
pub const TURN_BOUNDARY_KEY: &str = "turnBoundary";

mod composition;
mod descriptor;
#[cfg(test)]
mod tests_composition;
use composition::{EV_STATUS, payload_session};
use descriptor::descriptor_json;

/// The projection key the selection advances (the dsh `agentPreset`).
pub const AGENT_PRESET_KEY: &str = "agentPreset";

/// The descriptor listen id for `session/disposed` (the scoped
/// persistent-shell overlay cleanup edge).
pub const EV_SESSION_DISPOSED: u32 = 1;

/// The descriptor listen id for `agent/pre-step` (the plan-mode pending
/// selection boundary flush and narration bridge).
pub const EV_PRE_STEP: u32 = 2;

/// The shell state: the activation registry plus the copied vtable.
#[derive(Debug)]
pub struct ShellState {
    /// One copied host vtable (the write chain's require/emit seams).
    pub host: Option<HostExports>,
    /// The activation-time registry (the boot-snapshot judgment).
    registry: std::sync::Mutex<Registry>,
    /// The session id of the deferred `agent/pre-step` invocation awaiting
    /// its waterfall continuation (`on_next`).
    pre_step_session: std::sync::Mutex<Option<String>>,
    /// The preset each mounted session's Agent was composed from (the dsh
    /// `composed` fact the status listener records): filled by `mount`, read
    /// when the Agent enters `running`.
    composed: std::sync::Mutex<std::collections::HashMap<String, String>>,
}

impl ShellState {
    /// Builds the state over one copied host and the resolved fr home (the
    /// registry's load face; the fr-settings environment facts judgment,
    /// matched to the host's own `fr_config::resolve_home` chain: `FR_HOME`
    /// then `~/.fly-rafter`).
    ///
    /// The home MUST resolve the same way the host and the other plugins do.
    /// Reading raw `FR_HOME` only (the pre-fix shape) made an ordinary
    /// `fr tui` — run without `FR_HOME`, so sessions still land under
    /// `~/.fly-rafter` via the OS-home fallback — load an EMPTY registry:
    /// `available: []`, "Unknown agent preset: standard", every session
    /// plain native, footer mode blank, `/preset` roster empty (the
    /// 2026-11-30 user-reported defect).
    ///
    /// # Errors
    ///
    /// The settings document failing to parse (the activation refuses —
    /// the same fail-closed shape the settings engine's degraded face
    /// replaced with `hasDocument:false`; the registry is a smaller face
    /// and refuses loudly so the operator sees the broken document).
    pub fn new(host: Option<HostExports>) -> Result<Self, String> {
        // The same chain the host uses (`fr_config::resolve_home`): a
        // non-blank `FR_HOME`, else `~/.fly-rafter`. A genuinely
        // unresolvable OS home folds to `Registry::empty()` (no document
        // to read) rather than aborting activation.
        let registry = match fr_config::resolve_home(None) {
            Ok(home) => {
                let profile = fr_config::process::var("FR_PROFILE").ok();
                let eval = fr_config::EvalContext::process(true);
                Registry::load(&home, profile.as_deref(), &eval)?
            }
            Err(_) => Registry::empty(),
        };
        Ok(Self {
            host,
            registry: std::sync::Mutex::new(registry),
            pre_step_session: std::sync::Mutex::new(None),
            composed: std::sync::Mutex::new(std::collections::HashMap::new()),
        })
    }

    /// The activation registry (the dispatch arms' read face).
    fn registry(&self) -> std::sync::MutexGuard<'_, Registry> {
        self.registry
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    /// The copied host link (the write chain's seams; `None` keeps the
    /// no-host test arm).
    fn link(&self) -> Option<HostLink> {
        self.host.as_ref().map(|host| HostLink::new(*host))
    }

    /// Flushes one session's pending plan-mode selection at an accepted
    /// pre-step boundary and returns the narration message, when any (the
    /// dsh `agent/pre-step` listener's `onBoundary` face).
    fn flush_plan_boundary(&self, session_id: &str) -> Result<Option<Value>, String> {
        let Some(link) = self.link() else {
            return Ok(None);
        };
        let payload = json!({ "agent": session_id });
        let bytes = serde_json::to_vec(&payload)
            .map_err(|error| format!("plan-mode boundary encode: {error}"))?;
        let reply = link.require(
            fr_wire::services::plan_mode::SERVICE_NAME,
            fr_wire::services::plan_mode::METHOD_PRE_STEP_BOUNDARY,
            &bytes,
        )?;
        let parsed: Value = serde_json::from_slice(&reply)
            .map_err(|error| format!("plan-mode boundary reply: {error}"))?;
        Ok(parsed
            .get("message")
            .filter(|message| !message.is_null())
            .cloned())
    }

    /// Returns the todo reminder message due at this accepted pre-step
    /// (the `fr-tools-builtin` todo-reminder domain read over the wire).
    fn todo_reminder_message(&self, session_id: &str) -> Option<Value> {
        let link = self.link()?;
        let payload = json!({ "agent": session_id });
        let bytes = serde_json::to_vec(&payload)
            .map_err(|error| format!("todo reminder encode: {error}"))
            .ok()?;
        let reply = match link.require(
            fr_wire::services::builtin::SERVICE_NAME,
            fr_wire::services::builtin::METHOD_TODO_REMINDER_PRE_STEP,
            &bytes,
        ) {
            Ok(reply) => reply,
            Err(error) => {
                eprintln!(
                    "fr-agent-preset: session \"{session_id}\" todo reminder read failed: {error}"
                );
                return None;
            }
        };
        let parsed: Value = serde_json::from_slice(&reply)
            .map_err(|error| format!("todo reminder reply: {error}"))
            .ok()?;
        parsed
            .get("message")
            .filter(|message| !message.is_null())
            .cloned()
    }

    /// Returns the PTC state-lost reminder due at this accepted pre-step
    /// (the fr-ptc `ptc` service method 7).
    fn ptc_state_lost_message(&self, session_id: &str) -> Option<Value> {
        let link = self.link()?;
        let payload = json!({ "agent": session_id });
        let bytes = serde_json::to_vec(&payload)
            .map_err(|error| format!("ptc reminder encode: {error}"))
            .ok()?;
        let reply = link
            .require("ptc", 7, &bytes)
            .map_err(|error| {
                eprintln!(
                    "fr-agent-preset: session \"{session_id}\" PTC state-lost read failed: {error}"
                );
            })
            .ok()?;
        let parsed: Value = serde_json::from_slice(&reply)
            .map_err(|error| format!("ptc reminder reply: {error}"))
            .ok()?;
        parsed
            .get("message")
            .filter(|message| !message.is_null())
            .cloned()
    }

    /// Appends the accepted pre-step extras to one decision: the plan-mode
    /// boundary narration and the todo reminder (dsh's prepended pre-step
    /// listeners append after the downstream decision).
    fn append_pre_step_extras(&self, session_id: &str, decision: &mut Value) {
        let narration = match self.flush_plan_boundary(session_id) {
            Ok(message) => message,
            Err(error) => {
                eprintln!(
                    "fr-agent-preset: session \"{session_id}\" plan-mode pre-step boundary flush failed: {error}"
                );
                None
            }
        };
        let reminder = self.todo_reminder_message(session_id);
        let ptc_reminder = self.ptc_state_lost_message(session_id);
        if let Some(object) = decision.as_object_mut() {
            let messages = object
                .entry("messages".to_owned())
                .or_insert_with(|| json!([]));
            if let Some(messages) = messages.as_array_mut() {
                if let Some(narration) = narration {
                    messages.push(narration);
                }
                if let Some(reminder) = reminder {
                    messages.push(reminder);
                }
                if let Some(reminder) = ptc_reminder {
                    messages.push(reminder);
                }
            }
        }
    }

    /// Reads one projection state through `session-projections` (the
    /// blank judgment and the idempotence read).
    fn projection_state(&self, session_id: &str, key: &str) -> Result<Option<Value>, String> {
        let Some(link) = self.link() else {
            return Ok(None);
        };
        let payload = json!({ "id": session_id, "key": key });
        let bytes =
            serde_json::to_vec(&payload).map_err(|error| format!("projection encode: {error}"))?;
        let reply = link.require(
            fr_wire::services::session_projections::SERVICE_NAME,
            fr_wire::services::session_projections::METHOD_STATE_OF,
            &bytes,
        )?;
        let parsed: Value =
            serde_json::from_slice(&reply).map_err(|error| format!("projection reply: {error}"))?;
        Ok(match parsed.get("state") {
            None | Some(Value::Null) => None,
            Some(state) => Some(state.clone()),
        })
    }

    /// Appends the durable selection record (the dsh
    /// `session.append('agent-preset/selected', ...)`).
    fn append_selection(&self, session_id: &str, agent_preset: &str) -> Result<(), String> {
        let Some(link) = self.link() else {
            return Err("the agent-preset activation carries no host vtable".to_owned());
        };
        let payload = json!({
            "id": session_id,
            "type": PRESET_SELECTED_EVENT,
            "data": { "agentPreset": agent_preset },
        });
        let bytes =
            serde_json::to_vec(&payload).map_err(|error| format!("append encode: {error}"))?;
        link.require(
            fr_wire::services::session_persistence::SERVICE_NAME,
            fr_wire::services::session_persistence::METHOD_SESSION_APPEND,
            &bytes,
        )?;
        Ok(())
    }

    /// Publishes the bus notification (the dsh registry's
    /// `ctx.emit('agent-preset/selected', session.id, preset)`; the fr
    /// payload carries both facts in one document — the gateway's
    /// broadcast shape).
    fn emit_selected(&self, session_id: &str, agent_preset: &str) {
        let Some(host) = self.host else {
            return;
        };
        let body = json!({
            "sessionId": session_id,
            "agentPreset": agent_preset,
        });
        let Ok(bytes) = serde_json::to_vec(&body) else {
            return;
        };
        let event = PRESET_SELECTED_EVENT.as_bytes();
        // SAFETY: the copied vtable is live until this activation's
        // `teardown` returns (the emit seam contract; no worker holds a
        // reference to this call).
        let _status = unsafe {
            (host.emit)(
                host.host_handle,
                event.as_ptr(),
                event.len(),
                bytes.as_ptr(),
                bytes.len(),
            )
        };
    }

    /// The selection write chain's durable seams (the registry's `select`
    /// closure): the blank judgment, the idempotence read, the durable
    /// append, and the emit — guard order verbatim dsh.
    fn selection_seams(
        &self,
        session_id: &str,
        definition: &crate::registry::PresetDefinition,
    ) -> Result<String, Value> {
        let agent_preset = definition.id.as_str();
        // The blank judgment (the dsh `turnBoundary` read): a session
        // that already started a turn locks the selection.
        let boundary = self
            .projection_state(session_id, TURN_BOUNDARY_KEY)
            .map_err(|error| json!({ "internal": error }))?;
        if let Some(boundary) = boundary {
            let open = boundary.get("openTurnStartSeq");
            let last_turn = boundary.get("lastTurn").and_then(Value::as_u64);
            let started = match open {
                Some(Value::Null) | None => false,
                Some(_) => true,
            };
            if started || last_turn.unwrap_or(0) > 0 {
                return Err(json!({
                    "error": {
                        "code": "agent-preset/locked",
                        "message": "This session has already started",
                        "details": {
                            "sessionId": session_id,
                            "agentPreset": agent_preset,
                        },
                    },
                }));
            }
        }
        // The idempotence arm (the dsh read of the `agentPreset`
        // projection).
        let current = self
            .projection_state(session_id, AGENT_PRESET_KEY)
            .map_err(|error| json!({ "internal": error }))?;
        if current.as_ref().and_then(Value::as_str) == Some(agent_preset) {
            return Ok(agent_preset.to_owned());
        }
        // The durable record (the dsh append), then the emit (the dsh
        // event), then the committed id.
        self.append_selection(session_id, agent_preset)
            .map_err(|error| json!({ "internal": error }))?;
        self.emit_selected(session_id, agent_preset);
        // The executor's consequences face (the dsh mount's observable
        // projection): the tools restriction, the presentation mode, and
        // the search caps ride the same host vtable. A face failure is a
        // stderr diagnostic, never a selection error — the durable
        // record committed above, and the driver mount repairs any
        // partial application idempotently (Phase 9d).
        if let Some(link) = self.link() {
            for failure in crate::executor::apply_plan(
                &link,
                session_id,
                &crate::executor::tool_plan(&definition.plugins),
            ) {
                eprintln!(
                    "fr-agent-preset: preset \"{agent_preset}\" apply face failed for session \"{session_id}\": {failure}"
                );
            }
        }
        Ok(agent_preset.to_owned())
    }
}

/// The resolve face (the dsh `resolve(id?)`): the requested id, or the
/// registry default when the payload names none, with the broken
/// diagnostic beside the id. The registry guard is scoped to this helper
/// so it lifts before the reply encode (no guard held across the send).
fn serve_resolve(state: &ShellState, payload: &[u8]) -> Result<Vec<u8>, String> {
    // An empty payload is a legitimate resolve-the-default call (an entry
    // point asking which identity a session should run); absent and empty
    // are one arm, the `resolve(id?)` shape.
    let request: Value = if payload.is_empty() {
        Value::Null
    } else {
        serde_json::from_slice(payload).map_err(|error| format!("resolve payload: {error}"))?
    };
    let wanted = request
        .get("agentPreset")
        .and_then(Value::as_str)
        .filter(|id| !id.is_empty());
    let (id, broken) = {
        let registry = state.registry();
        match registry.resolve(wanted) {
            Ok(definition) => (definition.id.clone(), definition.broken.clone()),
            Err(failure) => {
                return Err(serde_json::to_string(&failure)
                    .unwrap_or_else(|_| "agent-preset/not-found".to_owned()));
            }
        }
    };
    let mut reply = serde_json::Map::new();
    reply.insert("agentPreset".to_owned(), json!(id));
    if let Some(broken) = broken {
        reply.insert("broken".to_owned(), json!(broken));
    }
    serde_json::to_vec(&Value::Object(reply)).map_err(|error| format!("resolve encode: {error}"))
}

/// The driver mount (the dsh `composeAgent` setup's `presets.mount`).
fn serve_mount(state: &ShellState, payload: &[u8]) -> Result<Vec<u8>, String> {
    let request: Value =
        serde_json::from_slice(payload).map_err(|error| format!("mount payload: {error}"))?;
    let session_id = request
        .get("sessionId")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_owned();
    if session_id.is_empty() {
        return Err("mount payload requires sessionId".to_owned());
    }
    // The explicit id form (the dsh preset mount call with an id): resolve
    // and mount the named definition, recording the composed fact the
    // running hook later writes when the log names none. Unknown or broken
    // definitions refuse with the structured registry failure.
    if let Some(id) = request
        .get("agentPreset")
        .and_then(Value::as_str)
        .filter(|id| !id.is_empty())
        .map(str::to_owned)
    {
        let Some(link) = state.link() else {
            return serde_json::to_vec(&json!({ "mounted": false }))
                .map_err(|error| format!("mount encode: {error}"));
        };
        let plan = {
            let registry = state.registry();
            let definition = registry.resolve_mountable(&id).map_err(|failure| {
                serde_json::to_string(&failure)
                    .unwrap_or_else(|_| "agent-preset/not-found".to_owned())
            })?;
            let plan = crate::executor::tool_plan(&definition.plugins);
            drop(registry);
            plan
        };
        let failures = crate::executor::apply_plan(&link, &session_id, &plan);
        state
            .composed
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .insert(session_id, id.clone());
        return serde_json::to_vec(&json!({
            "mounted": true,
            "agentPreset": id,
            "failures": failures,
        }))
        .map_err(|error| format!("mount encode: {error}"));
    }
    // Resolve the projection and apply the plan idempotently; every failure
    // degrades to the plain native session with a stderr diagnostic — the
    // mount never blocks the driver (dsh throws; fr's projection-first
    // resolution makes unknown or absent ids the legacy-session norm).
    let Some(link) = state.link() else {
        return serde_json::to_vec(&json!({ "mounted": false }))
            .map_err(|error| format!("mount encode: {error}"));
    };
    let registry = state.registry();
    let diagnostics = crate::executor::mount_for_session(&link, &session_id, &registry);
    drop(registry);
    for diagnostic in &diagnostics {
        eprintln!("fr-agent-preset: mount: {diagnostic}");
    }
    // The reply names the mounted preset when the projection
    // carried one, and carries the apply-face diagnostics: a
    // driver log that says "mounted" while the faces failed is
    // the silent-partial-apply lie this reply shape refuses.
    let preset = crate::executor::read_agent_preset_public(&link, &session_id);
    if let Some(preset) = &preset {
        state
            .composed
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .insert(session_id, preset.clone());
    }
    serde_json::to_vec(&json!({
        "mounted": preset.is_some(),
        "agentPreset": preset,
        "failures": diagnostics,
    }))
    .map_err(|error| format!("mount encode: {error}"))
}

/// Dispatches one inbound method call.
///
/// # Errors
///
/// Returns the failure the host surfaces as `STATUS_FAILED`: the
/// structured `{error: {code, message, details}}` document for domain
/// refusals (the dsh `RemoteError` shapes), plain text for fabric faults.
pub fn dispatch(state: &ShellState, method: u32, payload: &[u8]) -> Result<Vec<u8>, String> {
    match method {
        METHOD_DESCRIBE => serde_json::to_vec(&json!({
            "name": PLUGIN_NAME,
            "service": PROVIDED_SERVICES.first().copied().unwrap_or_default(),
            "abiVersion": ABI_VERSION,
        }))
        .map_err(|error| format!("describe encode: {error}")),
        METHOD_ROSTER => {
            let _ = payload;
            let roster = state.registry().roster();
            serde_json::to_vec(&roster).map_err(|error| format!("roster encode: {error}"))
        }
        METHOD_COMPOSITIONS => {
            let _ = payload;
            let compositions = state.registry().compositions();
            serde_json::to_vec(&compositions)
                .map_err(|error| format!("compositions encode: {error}"))
        }
        METHOD_RESOLVE => serve_resolve(state, payload),
        METHOD_READ_DOCUMENT => {
            let request: Value = serde_json::from_slice(payload)
                .map_err(|error| format!("read-document payload: {error}"))?;
            let wanted = request
                .get("agentPreset")
                .and_then(Value::as_str)
                .unwrap_or_default();
            let registry = state.registry();
            let resolve = registry.resolve(Some(wanted));
            let definition = match resolve {
                Ok(definition) => definition,
                Err(failure) => {
                    return Err(serde_json::to_string(&failure)
                        .unwrap_or_else(|_| "agent-preset/not-found".to_owned()));
                }
            };
            let content = render_plugins_yaml(&definition.plugins);
            let document = definition.document(&content);
            let bytes =
                serde_json::to_vec(&document).map_err(|error| format!("document encode: {error}"));
            drop(registry);
            Ok(bytes?)
        }
        METHOD_SELECT => {
            let request: Value = serde_json::from_slice(payload)
                .map_err(|error| format!("select payload: {error}"))?;
            let session_id = request
                .get("agentId")
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_owned();
            let agent_preset = request
                .get("agentPreset")
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_owned();
            if session_id.is_empty() || agent_preset.is_empty() {
                return Err("select payload requires agentId and agentPreset".to_owned());
            }
            let committed = state
                .registry()
                .select(&session_id, &agent_preset, &mut |definition| {
                    state.selection_seams(&session_id, definition)
                })
                .map_err(|failure| {
                    serde_json::to_string(&failure).unwrap_or_else(|_| "select refused".to_owned())
                })?;
            serde_json::to_vec(&json!({ "agentPreset": committed }))
                .map_err(|error| format!("select encode: {error}"))
        }
        METHOD_MOUNT => serve_mount(state, payload),
        other => Err(format!("unknown {PLUGIN_NAME} method {other}")),
    }
}

unsafe extern "C" fn plugin_name(out: *mut u8, cap: usize, len: *mut usize) -> i32 {
    // SAFETY: the host guarantees a `cap`-sized out-buffer and a writable
    // `len` slot (export-table contract).
    if unsafe { write_out(PLUGIN_NAME.as_bytes(), out, cap, len) } {
        STATUS_OK
    } else {
        STATUS_CAPACITY
    }
}

unsafe extern "C" fn descriptor(out: *mut u8, cap: usize, len: *mut usize) -> i32 {
    let text = descriptor_json();
    // SAFETY: same host buffer contract as `plugin_name`.
    if unsafe { write_out(text.as_bytes(), out, cap, len) } {
        STATUS_OK
    } else {
        STATUS_CAPACITY
    }
}

unsafe extern "C" fn setup(
    host: *const HostExports,
    _config: *const u8,
    _config_len: usize,
) -> *mut std::os::raw::c_void {
    let copied = if host.is_null() {
        None
    } else {
        // SAFETY: the vtable contract guarantees validity for this call;
        // copying by value is the sanctioned pattern (dylib-plugin.md).
        Some(unsafe { *host })
    };
    let state = match ShellState::new(copied) {
        Ok(state) => state,
        // The registry refuses a broken settings document fail-closed
        // (the dsh activation-diagnostic shape; stderr carries the
        // operator's repair path).
        Err(error) => {
            eprintln!("fr-agent-preset: activation failed: {error}");
            return std::ptr::null_mut();
        }
    };
    Box::into_raw(Box::new(state)).cast::<std::ffi::c_void>()
}

unsafe extern "C" fn call(
    handle: *mut std::os::raw::c_void,
    method: u32,
    in_data: *const u8,
    in_len: usize,
    out: *mut u8,
    cap: usize,
    out_len: *mut usize,
) -> i32 {
    if handle.is_null() {
        return STATUS_FAILED;
    }
    // The host contract delivers `in_data` valid for `in_len` readable
    // bytes; an empty payload arrives as null/0.
    let payload: &[u8] = if in_len == 0 || in_data.is_null() {
        &[]
    } else {
        // SAFETY: `in_len` is nonzero and `in_data` non-null here, valid
        // for `in_len` readable bytes per the host contract.
        unsafe { fr_host_link::read_host_slice(in_data, in_len) }
    };
    // SAFETY: the handle was produced by `setup` and is valid until the
    // matching `teardown`; the host serializes calls per the export-table
    // contract.
    let state = unsafe { &*(handle.cast::<ShellState>()) };
    let reply = match dispatch(state, method, payload) {
        Ok(reply) => reply,
        Err(text) => {
            let body = json!({ "error": text }).to_string();
            // SAFETY: host buffer contract.
            let _ = unsafe { write_out(body.as_bytes(), out, cap, out_len) };
            return STATUS_FAILED;
        }
    };
    // SAFETY: host buffer contract.
    if unsafe { write_out(&reply, out, cap, out_len) } {
        STATUS_OK
    } else {
        STATUS_CAPACITY
    }
}

unsafe extern "C" fn on_event(
    handle: *mut std::os::raw::c_void,
    event: u32,
    _mode: u32,
    in_data: *const u8,
    in_len: usize,
    next_available: u32,
    out: *mut u8,
    cap: usize,
    out_len: *mut usize,
) -> i32 {
    if handle.is_null() {
        return STATUS_FAILED;
    }
    // SAFETY: live handle per the export-table contract.
    let state = unsafe { &*(handle.cast::<ShellState>()) };
    let payload: &[u8] = if in_len == 0 || in_data.is_null() {
        &[]
    } else {
        // SAFETY: `in_len` is nonzero and `in_data` non-null here, valid
        // for `in_len` readable bytes per the host contract.
        unsafe { fr_host_link::read_host_slice(in_data, in_len) }
    };
    match event {
        EV_PRE_STEP => {
            let session = match payload_session(payload) {
                Ok(session) => session,
                Err(error) => {
                    let body = json!({ "error": error }).to_string();
                    // SAFETY: host buffer contract.
                    let _ = unsafe { write_out(body.as_bytes(), out, cap, out_len) };
                    return STATUS_FAILED;
                }
            };
            if let Ok(mut slot) = state.pre_step_session.lock() {
                *slot = Some(session);
            } else {
                return STATUS_FAILED;
            }
            if next_available == 1 {
                return STATUS_DEFERRED;
            }
            // No continuation: settle the boundary flush directly and
            // answer the identity decision built from the payload batch.
            let pending = state
                .pre_step_session
                .lock()
                .ok()
                .and_then(|mut slot| slot.take());
            let mut decision = json!({
                "kind": "enter",
                "messages": serde_json::from_slice::<Value>(payload)
                    .ok()
                    .and_then(|value| value.get("messages").cloned())
                    .unwrap_or_else(|| json!([])),
            });
            if let Some(session) = pending.as_deref() {
                state.append_pre_step_extras(session, &mut decision);
            }
            let body = decision.to_string();
            // SAFETY: host buffer contract.
            if unsafe { write_out(body.as_bytes(), out, cap, out_len) } {
                STATUS_OK
            } else {
                STATUS_CAPACITY
            }
        }
        EV_STATUS => {
            composition::serve_status(state, payload);
            // SAFETY: the host out-buffer contract for this call.
            unsafe { composition::empty_reply(out, cap, out_len) }
        }
        EV_SESSION_DISPOSED => {
            let Ok(session) = payload_session(payload) else {
                return STATUS_FAILED;
            };
            if let Ok(mut slot) = state.pre_step_session.lock()
                && slot.as_deref() == Some(session.as_str())
            {
                *slot = None;
            }
            composition::forget_composed(state, &session);
            // The disposed session's scoped persistent-shell overlay dies with
            // the agent scope; a refusal is a stderr diagnostic, never a bail.
            if let Some(link) = state.link()
                && let Err(error) = crate::executor::clear_persistent_shell(&link, &session)
            {
                eprintln!(
                    "fr-agent-preset: session \"{session}\" disposed: persistent-shell clear failed: {error}"
                );
            }
            // SAFETY: the host out-buffer contract for this call.
            unsafe { composition::empty_reply(out, cap, out_len) }
        }
        _ => STATUS_FAILED,
    }
}

unsafe extern "C" fn on_next(
    handle: *mut std::os::raw::c_void,
    _event: u32,
    chain_status: i32,
    data: *const u8,
    len: usize,
    out: *mut u8,
    cap: usize,
    out_len: *mut usize,
) -> i32 {
    if handle.is_null() {
        return STATUS_FAILED;
    }
    // SAFETY: live handle per the export-table contract.
    let state = unsafe { &*(handle.cast::<ShellState>()) };
    let pending = state
        .pre_step_session
        .lock()
        .ok()
        .and_then(|mut slot| slot.take());
    if chain_status != STATUS_OK {
        return STATUS_FAILED;
    }
    let chain: &[u8] = if len == 0 || data.is_null() {
        &[]
    } else {
        // SAFETY: the host passes one readable continuation payload per
        // the export-table contract.
        unsafe { fr_host_link::read_host_slice(data, len) }
    };
    let Some(session) = pending else {
        // SAFETY: host buffer contract; the echo is the pass-through.
        return if unsafe { write_out(chain, out, cap, out_len) } {
            STATUS_OK
        } else {
            STATUS_CAPACITY
        };
    };
    let Ok(chain_value) = serde_json::from_slice::<Value>(chain) else {
        // SAFETY: host buffer contract; an unreadable chain echoes.
        return if unsafe { write_out(chain, out, cap, out_len) } {
            STATUS_OK
        } else {
            STATUS_CAPACITY
        };
    };
    // The waterfall's identity continuation hands back the loop's own
    // payload (`{sessionId,messages,turn,step,modelSelection}`) when no
    // listener decided; a settled decision carries `kind`. A rejected or
    // unknown decision takes no extras.
    let mut decision = match chain_value.get("kind").and_then(Value::as_str) {
        Some("enter") => chain_value,
        Some(_) => {
            // SAFETY: host buffer contract; a rejected step takes no
            // extras.
            return if unsafe { write_out(chain, out, cap, out_len) } {
                STATUS_OK
            } else {
                STATUS_CAPACITY
            };
        }
        None => {
            let Some(messages) = chain_value.get("messages").and_then(Value::as_array) else {
                // SAFETY: host buffer contract; an unrecognized chain
                // echoes.
                return if unsafe { write_out(chain, out, cap, out_len) } {
                    STATUS_OK
                } else {
                    STATUS_CAPACITY
                };
            };
            json!({ "kind": "enter", "messages": messages.clone() })
        }
    };
    let before = decision
        .get("messages")
        .and_then(Value::as_array)
        .map_or(0, Vec::len);
    state.append_pre_step_extras(&session, &mut decision);
    let after = decision
        .get("messages")
        .and_then(Value::as_array)
        .map_or(0, Vec::len);
    if after == before {
        // No extras: echo the chain bytes verbatim (the identity
        // continuation stays byte-stable for the loop's untouched path).
        // SAFETY: host buffer contract.
        return if unsafe { write_out(chain, out, cap, out_len) } {
            STATUS_OK
        } else {
            STATUS_CAPACITY
        };
    }
    let body = decision.to_string();
    // SAFETY: host buffer contract.
    if unsafe { write_out(body.as_bytes(), out, cap, out_len) } {
        STATUS_OK
    } else {
        STATUS_CAPACITY
    }
}

unsafe extern "C" fn teardown(handle: *mut std::os::raw::c_void) {
    if handle.is_null() {
        return;
    }
    // SAFETY: the handle was produced by `setup` and torn down exactly once.
    drop(unsafe { Box::from_raw(handle.cast::<ShellState>()) });
}

/// Export table for the `fr-agent-preset` dylib artifact.
#[unsafe(no_mangle)]
pub static DOUGONG_PLUGIN_EXPORTS: PluginExports = PluginExports {
    abi_version: ABI_VERSION,
    name: plugin_name,
    descriptor,
    setup,
    call,
    on_event,
    on_next,
    teardown,
};

#[cfg(test)]
mod tests;
