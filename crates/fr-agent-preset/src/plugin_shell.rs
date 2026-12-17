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

/// The projection key the selection advances (the dsh `agentPreset`).
pub const AGENT_PRESET_KEY: &str = "agentPreset";

/// The descriptor listen id for `session/disposed` (the scoped
/// persistent-shell overlay cleanup edge).
pub const EV_SESSION_DISPOSED: u32 = 1;

/// The descriptor listen id for `agent/pre-step` (the plan-mode pending
/// selection boundary flush and narration bridge).
pub const EV_PRE_STEP: u32 = 2;

/// The static descriptor the loader consumes.
fn descriptor_json() -> String {
    json!({
        "name": PLUGIN_NAME,
        "version": env!("CARGO_PKG_VERSION"),
        "provide": PROVIDED_SERVICES,
        "inject": INJECTED_SERVICES,
        // The two listeners: a disposed session's scoped persistent-shell
        // overlay dies with its agent scope (the dsh mounted subtree's
        // effect teardown); the pre-step waterfall bridges the plan-mode
        // owner's boundary flush and narration without holding the fs
        // provider's instance lock across downstream listeners.
        "listen": {
            "session/disposed": i64::from(EV_SESSION_DISPOSED),
            "agent/pre-step": i64::from(EV_PRE_STEP),
        },
    })
    .to_string()
}

/// The copied host vtable with the require/emit the write chain needs.
///
/// `Debug` is manual: `HostExports` is a raw vtable (function pointers,
/// no useful formatting), so the derive would print pointer noise.
impl std::fmt::Debug for HostLink {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("HostLink").finish_non_exhaustive()
    }
}

/// The copied vtable record (the executor's write chain seam type; the
/// `ShellState` owns one per activation).
pub struct HostLink {
    pub(crate) host: HostExports,
}

impl HostLink {
    /// Performs one synchronous cross-plugin call (growable buffer
    /// protocol; the copied-vtable require contract).
    pub(crate) fn require(
        &self,
        service: &str,
        method: u32,
        payload: &[u8],
    ) -> Result<Vec<u8>, String> {
        let mut cap = fr_wire::outbound::INITIAL_REPLY_CAPACITY;
        loop {
            let mut buf = vec![0_u8; cap];
            let mut len = 0_usize;
            // SAFETY: the copied vtable is live until this activation's
            // `teardown` returns; buffers are caller-owned per the
            // export-table contract.
            let status = unsafe {
                (self.host.require)(
                    self.host.host_handle,
                    service.as_ptr(),
                    service.len(),
                    method,
                    payload.as_ptr(),
                    payload.len(),
                    buf.as_mut_ptr(),
                    buf.len(),
                    &raw mut len,
                )
            };
            if status == dougong_abi::STATUS_CAPACITY {
                if cap >= fr_wire::outbound::MAX_REPLY_CAPACITY {
                    return Err(format!(
                        "require {service}.{method} still exceeds {cap} bytes"
                    ));
                }
                cap *= 2;
                continue;
            }
            buf.truncate(len);
            if status == dougong_abi::STATUS_OK {
                return Ok(buf);
            }
            return Err(format!(
                "require {service}.{method} failed with host status {status}: {}",
                String::from_utf8_lossy(&buf)
            ));
        }
    }
}

// SAFETY: the ABI vtable contract allows require/emit/grant from any
// plugin thread, concurrently; the copy stays valid until this
// activation's `teardown` returns (the fr-settings HostLink precedent).
unsafe impl Send for HostLink {}

// SAFETY: sharing one copy only issues concurrent vtable calls, which the
// same contract explicitly allows.
unsafe impl Sync for HostLink {}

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
                let profile = std::env::var("FR_PROFILE").ok();
                let eval = fr_config::EvalContext::process(true);
                Registry::load(&home, profile.as_deref(), &eval)?
            }
            Err(_) => Registry::empty(),
        };
        Ok(Self {
            host,
            registry: std::sync::Mutex::new(registry),
            pre_step_session: std::sync::Mutex::new(None),
        })
    }

    /// The activation registry (the dispatch arms' read face).
    fn registry(&self) -> std::sync::MutexGuard<'_, Registry> {
        self.registry
            .lock()
            .expect("agent-preset registry lock poisoned")
    }

    /// The copied host link (the write chain's seams; `None` keeps the
    /// no-host test arm).
    fn link(&self) -> Option<HostLink> {
        self.host.as_ref().map(|host| HostLink { host: *host })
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
        METHOD_MOUNT => {
            let request: Value = serde_json::from_slice(payload)
                .map_err(|error| format!("mount payload: {error}"))?;
            let session_id = request
                .get("sessionId")
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_owned();
            if session_id.is_empty() {
                return Err("mount payload requires sessionId".to_owned());
            }
            // The driver mount (the dsh `composeAgent` setup's
            // `presets.mount`): resolve the projection and apply the
            // plan idempotently. Every failure mode degrades to the
            // plain native session with a stderr diagnostic — the mount
            // must never block the session driver (the dsh mount throw
            // kills the agent, but fr's projection-first resolution
            // makes unknown/absent ids the legacy-session norm).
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
            serde_json::to_vec(&json!({
                "mounted": preset.is_some(),
                "agentPreset": preset,
                "failures": diagnostics,
            }))
            .map_err(|error| format!("mount encode: {error}"))
        }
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
        unsafe { std::slice::from_raw_parts(in_data, in_len) }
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

/// Extracts the session id from an `agent/pre-step` or `session/disposed`
/// event payload, preserving the decode/field reason for diagnostics.
fn payload_session(payload: &[u8]) -> Result<String, String> {
    let parsed: Value = serde_json::from_slice(payload)
        .map_err(|error| format!("event payload is invalid: {error}"))?;
    parsed
        .get("sessionId")
        .and_then(Value::as_str)
        .map(str::to_owned)
        .ok_or_else(|| "event payload requires a string sessionId".to_owned())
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
        unsafe { std::slice::from_raw_parts(in_data, in_len) }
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
            let narration =
                pending
                    .as_deref()
                    .and_then(|session| match state.flush_plan_boundary(session) {
                        Ok(message) => message,
                        Err(error) => {
                            eprintln!(
                                "fr-agent-preset: plan-mode pre-step boundary flush failed: {error}"
                            );
                            None
                        }
                    });
            let mut decision = json!({
                "kind": "enter",
                "messages": serde_json::from_slice::<Value>(payload)
                    .ok()
                    .and_then(|value| value.get("messages").cloned())
                    .unwrap_or_else(|| json!([])),
            });
            if let Some(narration) = narration
                && let Some(messages) = decision.get_mut("messages").and_then(Value::as_array_mut)
            {
                messages.push(narration);
            }
            let body = decision.to_string();
            // SAFETY: host buffer contract.
            if unsafe { write_out(body.as_bytes(), out, cap, out_len) } {
                STATUS_OK
            } else {
                STATUS_CAPACITY
            }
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
            // The disposed session's scoped persistent-shell overlay is
            // dropped (the dsh mounted subtree dies with the agent scope).
            // The clear is idempotent; a transport refusal is a stderr
            // diagnostic, never a chain bail — the session is gone either
            // way.
            if let Some(link) = state.link()
                && let Err(error) = crate::executor::clear_persistent_shell(&link, &session)
            {
                eprintln!(
                    "fr-agent-preset: session \"{session}\" disposed: persistent-shell clear failed: {error}"
                );
            }
            // SAFETY: host buffer contract; the notify-only listener's
            // empty object reply.
            if unsafe { write_out(b"{}", out, cap, out_len) } {
                STATUS_OK
            } else {
                STATUS_CAPACITY
            }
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
        unsafe { std::slice::from_raw_parts(data, len) }
    };
    let Some(session) = pending else {
        // SAFETY: host buffer contract; the echo is the pass-through.
        return if unsafe { write_out(chain, out, cap, out_len) } {
            STATUS_OK
        } else {
            STATUS_CAPACITY
        };
    };
    let Ok(mut decision) = serde_json::from_slice::<Value>(chain) else {
        // SAFETY: host buffer contract; an unreadable chain echoes.
        return if unsafe { write_out(chain, out, cap, out_len) } {
            STATUS_OK
        } else {
            STATUS_CAPACITY
        };
    };
    if decision.get("kind").and_then(Value::as_str) != Some("enter") {
        // SAFETY: host buffer contract; a rejected step takes no
        // narration.
        return if unsafe { write_out(chain, out, cap, out_len) } {
            STATUS_OK
        } else {
            STATUS_CAPACITY
        };
    }
    let narration = match state.flush_plan_boundary(&session) {
        Ok(message) => message,
        Err(error) => {
            eprintln!(
                "fr-agent-preset: session \"{session}\" plan-mode pre-step boundary flush failed: {error}"
            );
            None
        }
    };
    let Some(narration) = narration else {
        // SAFETY: host buffer contract; no narration echoes the chain.
        return if unsafe { write_out(chain, out, cap, out_len) } {
            STATUS_OK
        } else {
            STATUS_CAPACITY
        };
    };
    if let Some(object) = decision.as_object_mut() {
        let messages = object
            .entry("messages".to_owned())
            .or_insert_with(|| json!([]));
        if let Some(messages) = messages.as_array_mut() {
            messages.push(narration);
        }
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
mod tests {
    use super::{
        AGENT_PRESET_KEY, METHOD_COMPOSITIONS, METHOD_MOUNT, METHOD_READ_DOCUMENT, METHOD_RESOLVE,
        METHOD_ROSTER, METHOD_SELECT, PLUGIN_NAME, PROVIDED_SERVICES, ShellState,
        TURN_BOUNDARY_KEY, descriptor_json, dispatch,
    };
    use serde_json::{Value, json};
    use std::sync::Mutex;

    fn bare_state() -> ShellState {
        ShellState::new(None).expect("the empty registry loads")
    }

    /// A state whose registry carries the given definitions (the loader
    /// output shape, bypassing the document read).
    fn state_with(
        definitions: Vec<crate::registry::PresetDefinition>,
        default_id: &str,
    ) -> ShellState {
        let state = bare_state();
        {
            let mut registry = state.registry();
            registry.set_for_test(definitions, default_id.to_owned());
        }
        state
    }

    /// A scripted host: the projection reads answer from a table, the
    /// append and the emit land in logs (the write-chain doubles).
    struct ScriptedHost {
        states: Mutex<std::collections::BTreeMap<String, Value>>,
        headers: Mutex<std::collections::BTreeMap<String, Value>>,
        appends: Mutex<Vec<(String, String, Value)>>,
        emits: Mutex<Vec<(String, Value)>>,
        plan_message: Mutex<Option<Value>>,
        plan_calls: Mutex<Vec<Value>>,
    }

    /// The require vtable half (the projection read and the append log;
    /// the pure dispatch lives in [`scripted_reply`]).
    unsafe extern "C" fn scripted_require(
        _handle: *mut std::ffi::c_void,
        service: *const u8,
        service_len: usize,
        _method: u32,
        payload: *const u8,
        payload_len: usize,
        out: *mut u8,
        cap: usize,
        out_len: *mut usize,
    ) -> i32 {
        // SAFETY: the host contract delivers `service`/`payload` valid for
        // their lengths for this call (the export-table contract; the
        // empty-payload arm never dereferences).
        let service =
            std::str::from_utf8(unsafe { std::slice::from_raw_parts(service, service_len) })
                .unwrap_or_default();
        let payload: Value = if payload_len == 0 {
            Value::Null
        } else {
            // SAFETY: the payload pointer is valid for `payload_len` bytes
            // when the length is nonzero (the host contract above).
            serde_json::from_slice(unsafe { std::slice::from_raw_parts(payload, payload_len) })
                .unwrap_or(Value::Null)
        };
        let reply = scripted_reply(service, &payload);
        let body = serde_json::to_vec(&reply).unwrap_or_default();
        let len = body.len().min(cap);
        // SAFETY: `out`/`out_len` are the caller-owned buffer slots the
        // host guarantees for this call (the export-table contract).
        unsafe {
            std::ptr::copy_nonoverlapping(body.as_ptr(), out, len);
            *out_len = len;
        }
        dougong_abi::STATUS_OK
    }

    /// The emit vtable half (the bus notification log).
    unsafe extern "C" fn scripted_emit(
        _handle: *mut std::ffi::c_void,
        event: *const u8,
        event_len: usize,
        payload: *const u8,
        payload_len: usize,
    ) -> i32 {
        // SAFETY: the host contract delivers `event`/`payload` valid for
        // their lengths for this call (the emit seam contract).
        let event = std::str::from_utf8(unsafe { std::slice::from_raw_parts(event, event_len) })
            .unwrap_or_default()
            .to_owned();
        let payload: Value = if payload_len == 0 {
            Value::Null
        } else {
            // SAFETY: the payload pointer is valid for `payload_len` bytes
            // when the length is nonzero (the emit seam contract).
            serde_json::from_slice(unsafe { std::slice::from_raw_parts(payload, payload_len) })
                .unwrap_or(Value::Null)
        };
        if let Some(host) = scripted_current() {
            host.emits.lock().expect("emits").push((event, payload));
        }
        0
    }

    impl ScriptedHost {
        unsafe fn build_exports() -> dougong_abi::HostExports {
            dougong_abi::HostExports {
                host_handle: std::ptr::null_mut(),
                require: scripted_require,
                grant: fr_wire::vtable::inert_host_exports().grant,
                emit: scripted_emit,
                dispatch: fr_wire::vtable::inert_host_exports().dispatch,
                realm_spawn: fr_wire::vtable::realm_stubs::spawn,
                realm_retire: fr_wire::vtable::realm_stubs::retire,
                realm_require: fr_wire::vtable::realm_stubs::require,
                ..fr_wire::vtable::inert_host_exports()
            }
        }

        /// Leaks one scripted host and hands out its exports (the test
        /// registry; the process outlives the test).
        fn leak() -> (&'static Self, dougong_abi::HostExports) {
            let host = Box::leak(Box::new(Self::fresh()));
            Self::install(host);
            // SAFETY: the vtable pointers are the plain test functions
            // above (no host state is dereferenced through them).
            let exports = unsafe { Self::build_exports() };
            (host, exports)
        }

        fn fresh() -> Self {
            Self {
                states: Mutex::new(std::collections::BTreeMap::new()),
                headers: Mutex::new(std::collections::BTreeMap::new()),
                appends: Mutex::new(Vec::new()),
                emits: Mutex::new(Vec::new()),
                plan_message: Mutex::new(None),
                plan_calls: Mutex::new(Vec::new()),
            }
        }

        fn install(host: &'static Self) {
            // The lock-free pointer swap (the callbacks read it with no
            // lock; a test holding the serial guard owns the slot for its
            // whole body, so no concurrent install can race).
            scripted_pointer().store(
                std::ptr::from_ref(host).cast_mut(),
                std::sync::atomic::Ordering::Release,
            );
        }
    }

    /// The scripted reply for one require call (the projection state read
    /// and the session append log; the pure half of the require vtable).
    fn scripted_reply(service: &str, payload: &Value) -> Value {
        if service == "session-projections" {
            // The state-of payload keys the session by `id` (the
            // session-projections serve_state_of contract; the
            // `sessionId` spelling was the W3-b field drift this slice
            // fixed — the double reads the same contract).
            let session = payload
                .get("id")
                .and_then(Value::as_str)
                .unwrap_or_default();
            let key = payload
                .get("key")
                .and_then(Value::as_str)
                .unwrap_or_default();
            let Some(host) = scripted_current() else {
                return json!({ "state": Value::Null });
            };
            let state = {
                let states = host.states.lock().expect("states");
                states
                    .get(session)
                    .and_then(|rows| rows.get(key))
                    .cloned()
                    .unwrap_or(Value::Null)
            };
            json!({ "state": state })
        } else if service == "session-persistence" {
            if let Some(host) = scripted_current() {
                let session = payload
                    .get("id")
                    .and_then(Value::as_str)
                    .unwrap_or_default()
                    .to_owned();
                let event_type = payload
                    .get("type")
                    .and_then(Value::as_str)
                    .unwrap_or_default()
                    .to_owned();
                let data = payload.get("data").cloned().unwrap_or(Value::Null);
                if event_type.is_empty() {
                    // A session read (method-less table: the header fallback
                    // the driver mount's projection read falls back to). The
                    // reply carries the live session header.
                    let header = host
                        .headers
                        .lock()
                        .expect("headers")
                        .get(&session)
                        .cloned()
                        .unwrap_or(Value::Null);
                    return json!({ "header": header });
                }
                host.appends
                    .lock()
                    .expect("appends")
                    .push((session, event_type, data));
            }
            json!({})
        } else if service == "plan-mode" {
            let message = scripted_current().and_then(|host| {
                host.plan_calls
                    .lock()
                    .expect("plan calls")
                    .push(payload.clone());
                host.plan_message.lock().expect("plan message").take()
            });
            json!({ "message": message })
        } else {
            json!({})
        }
    }

    /// The installed host pointer slot (lock-free: see
    /// [`scripted_current`]).
    fn scripted_pointer() -> &'static std::sync::atomic::AtomicPtr<ScriptedHost> {
        static SCRIPTED_CURRENT: std::sync::atomic::AtomicPtr<ScriptedHost> =
            std::sync::atomic::AtomicPtr::new(std::ptr::null_mut());
        &SCRIPTED_CURRENT
    }

    /// The installed host pointer (lock-free: the serial guard owns the
    /// slot for a test's whole body, and the callbacks read it without
    /// any lock — locking here would re-enter the guard and deadlock).
    fn scripted_current() -> Option<&'static ScriptedHost> {
        let pointer = scripted_pointer().load(std::sync::atomic::Ordering::Acquire);
        if pointer.is_null() {
            None
        } else {
            // SAFETY: the pointer came from `Box::leak` (valid for the
            // process lifetime); the aliasing is read-only.
            Some(unsafe { &*pointer })
        }
    }

    /// The serial guard every scripted-host test holds for its whole
    /// body (the test-statics judgment: one shared static host per
    /// binary; parallel tests would cross-contaminate the logs and the
    /// projection tables). The guard serializes the tests; the callbacks
    /// never take it.
    fn take_serial() -> std::sync::MutexGuard<'static, ()> {
        static SERIAL: std::sync::OnceLock<Mutex<()>> = std::sync::OnceLock::new();
        SERIAL
            .get_or_init(|| Mutex::new(()))
            .lock()
            .expect("serial")
    }

    fn definition(id: &str, order: f64) -> crate::registry::PresetDefinition {
        crate::registry::PresetDefinition {
            id: id.to_owned(),
            name: Some(id.to_owned()),
            description: None,
            order: Some(order),
            plugins: json!([
                {"id": "tool-a", "name": "fr-tools", "config": {"read": true}},
            ]),
            broken: None,
        }
    }

    #[test]
    fn descriptor_declares_the_w3b_row_shape() {
        let value: serde_json::Value =
            serde_json::from_str(&descriptor_json()).expect("descriptor is JSON");
        assert_eq!(value["name"], PLUGIN_NAME);
        assert_eq!(value["provide"], serde_json::json!(PROVIDED_SERVICES));
        assert_eq!(
            value["inject"],
            serde_json::json!([
                "session-persistence",
                "session-projections",
                "tools",
                "builtin-tools",
                "plan-mode"
            ])
        );
    }

    #[test]
    fn pre_step_bridges_the_plan_mode_boundary_flush_and_narration() {
        let _serial = take_serial();
        let (host, exports) = ScriptedHost::leak();
        let narration = json!({
            "role": "user",
            "id": "narration-1",
            "content": [{"type": "text", "text": "The user switched this session to plan mode."}],
            "source": {"kind": "plan-mode", "form": "notice", "summary": "plan mode"},
        });
        host.plan_message
            .lock()
            .expect("plan message")
            .replace(narration.clone());
        let mut state = bare_state();
        state.host = Some(exports);
        let payload = br#"{"sessionId":"session-x","messages":[{"role":"user","id":"m1","content":[{"type":"text","text":"hi"}]}],"turn":1,"step":1}"#;
        let mut out = vec![0_u8; 4096];
        let mut len = 0_usize;
        // SAFETY: `out`/`len` follow the export-table buffer contract and
        // the state pointer is live for the call.
        let status = unsafe {
            super::on_event(
                std::ptr::from_mut(&mut state).cast::<std::ffi::c_void>(),
                super::EV_PRE_STEP,
                0,
                payload.as_ptr(),
                payload.len(),
                1,
                out.as_mut_ptr(),
                out.len(),
                &raw mut len,
            )
        };
        assert_eq!(status, dougong_abi::STATUS_DEFERRED);
        let chain = br#"{"kind":"enter","messages":[{"role":"user","id":"m1","content":[{"type":"text","text":"hi"}]}]}"#;
        // SAFETY: same export-table buffer/state contract as the call above.
        let status = unsafe {
            super::on_next(
                std::ptr::from_mut(&mut state).cast::<std::ffi::c_void>(),
                super::EV_PRE_STEP,
                dougong_abi::STATUS_OK,
                chain.as_ptr(),
                chain.len(),
                out.as_mut_ptr(),
                out.len(),
                &raw mut len,
            )
        };
        assert_eq!(status, super::STATUS_OK);
        let parsed: Value = serde_json::from_slice(&out[..len]).expect("settled decision is JSON");
        assert_eq!(parsed["kind"], "enter");
        assert_eq!(parsed["messages"][0]["id"], "m1");
        assert_eq!(parsed["messages"][1], narration);
        let calls = host.plan_calls.lock().expect("plan calls");
        assert_eq!(calls.len(), 1);
        assert_eq!(calls[0], json!({ "agent": "session-x" }));

        // A rejected downstream decision takes no narration and does not
        // flush the pending boundary again.
        drop(calls);
        host.plan_message
            .lock()
            .expect("plan message")
            .replace(narration);
        let mut out = vec![0_u8; 4096];
        let mut len = 0_usize;
        // SAFETY: same export-table buffer/state contract as above.
        let status = unsafe {
            super::on_event(
                std::ptr::from_mut(&mut state).cast::<std::ffi::c_void>(),
                super::EV_PRE_STEP,
                0,
                payload.as_ptr(),
                payload.len(),
                1,
                out.as_mut_ptr(),
                out.len(),
                &raw mut len,
            )
        };
        assert_eq!(status, dougong_abi::STATUS_DEFERRED);
        let rejected = br#"{"kind":"reject"}"#;
        // SAFETY: same export-table buffer/state contract as above.
        let status = unsafe {
            super::on_next(
                std::ptr::from_mut(&mut state).cast::<std::ffi::c_void>(),
                super::EV_PRE_STEP,
                dougong_abi::STATUS_OK,
                rejected.as_ptr(),
                rejected.len(),
                out.as_mut_ptr(),
                out.len(),
                &raw mut len,
            )
        };
        assert_eq!(status, super::STATUS_OK);
        assert_eq!(&out[..len], rejected);
        assert_eq!(
            host.plan_calls.lock().expect("plan calls").len(),
            1,
            "a reject leaves the plan-mode boundary untouched"
        );
    }

    #[test]
    fn malformed_pre_step_payload_keeps_its_error_detail() {
        let _serial = take_serial();
        let mut state = bare_state();
        let malformed = br#"{"messages":[]}"#;
        let mut out = vec![0_u8; 512];
        let mut len = 0_usize;
        // SAFETY: `out`/`len` follow the export-table buffer contract and
        // the state pointer is live for the call.
        let status = unsafe {
            super::on_event(
                std::ptr::from_mut(&mut state).cast::<std::ffi::c_void>(),
                super::EV_PRE_STEP,
                0,
                malformed.as_ptr(),
                malformed.len(),
                1,
                out.as_mut_ptr(),
                out.len(),
                &raw mut len,
            )
        };
        assert_eq!(status, super::STATUS_FAILED);
        let parsed: Value = serde_json::from_slice(&out[..len]).expect("error body is JSON");
        assert!(
            parsed["error"]
                .as_str()
                .is_some_and(|text| text.contains("sessionId")),
            "{parsed}"
        );
    }

    #[test]
    fn the_roster_lists_the_definitions_with_the_default_marked() {
        let state = state_with(
            vec![definition("ptc", 2.0), definition("standard", 1.0)],
            "standard",
        );
        let reply = dispatch(&state, METHOD_ROSTER, b"").expect("roster");
        let parsed: Value = serde_json::from_slice(&reply).expect("json");
        let rows = parsed["presets"].as_array().expect("array");
        assert_eq!(rows.len(), 2);
        assert_eq!(rows[0]["id"], "ptc");
        assert_eq!(rows[0]["isDefault"], false);
        assert_eq!(rows[1]["id"], "standard");
        assert_eq!(rows[1]["isDefault"], true);
    }

    /// The 2026-11-30 user-reported blank-mode defect: the registry MUST
    /// load the same home the host resolves, so an ordinary `fr tui` (no
    /// `FR_HOME`, sessions under `~/.fly-rafter`) still finds the four
    /// declared presets. The pre-fix `ShellState::new` read raw `FR_HOME`
    /// only and fell to `Registry::empty()` when it was unset, so every
    /// session ran plain native (`available: []`, "Unknown agent preset").
    ///
    /// This drives `ShellState::new` itself (NOT `Registry::load`, which
    /// always loads the builtin layers regardless of the env branch) with
    /// `FR_HOME` removed, proving the activation resolves through the OS
    /// home the same way the host does.
    #[test]
    fn shell_state_new_resolves_the_registry_without_fr_home() {
        let _serial = take_serial();
        let saved_home = std::env::var("FR_HOME").ok();
        let saved_profile = std::env::var("FR_PROFILE").ok();
        // SAFETY: the serial lock makes this the only env-mutating test
        // running; values are restored before the lock drops.
        unsafe {
            std::env::remove_var("FR_HOME");
            std::env::remove_var("FR_PROFILE");
        }
        let state = ShellState::new(None).expect("activation resolves a registry");
        if let Some(home) = saved_home {
            // SAFETY: the serial lock makes this the only env-mutating test
            // running; restoring the prior value keeps the environment for
            // the rest of the suite.
            unsafe { std::env::set_var("FR_HOME", home) };
        }
        if let Some(profile) = saved_profile {
            // SAFETY: same serial-lock guarantee as the restore above.
            unsafe { std::env::set_var("FR_PROFILE", profile) };
        }
        let reply = dispatch(&state, METHOD_ROSTER, b"").expect("roster");
        let parsed: Value = serde_json::from_slice(&reply).expect("json");
        let ids: Vec<String> = parsed["presets"]
            .as_array()
            .expect("presets array")
            .iter()
            .filter_map(|row| row.get("id").and_then(Value::as_str).map(str::to_owned))
            .collect();
        for wanted in ["standard", "ptc", "minimal", "cordis"] {
            assert!(
                ids.iter().any(|id| id == wanted),
                "an FR_HOME-less activation still carries the {wanted} preset: {ids:?}"
            );
        }
    }

    /// The home-resolution regression: an unset/blank `FR_HOME` MUST fold to
    /// the OS-home `~/.fly-rafter` (the host's own `fr_config::resolve_home`
    /// chain), not to "no registry". A set, non-blank `FR_HOME` is used as
    /// written.
    #[test]
    fn the_home_resolution_folds_unset_fr_home_to_the_os_home() {
        let os_home = std::env::home_dir().expect("the OS home resolves in tests");
        let expected = os_home.join(fr_config::FR_HOME_DIR_NAME);
        // The fix resolves through `fr_config::resolve_home`, which folds a
        // blank/unset FR_HOME to the OS home; the unit under test is that
        // exact function so the chain cannot drift from the host.
        assert_eq!(
            fr_config::resolve_home_from(None, None).expect("resolves"),
            fr_config::resolve_home_from(None, Some("   ")).expect("resolves"),
            "a blank FR_HOME equals unset"
        );
        assert_eq!(
            fr_config::resolve_home_from(None, None).expect("resolves"),
            expected,
            "unset FR_HOME resolves to the OS-home .fly-rafter, the same home the host loads"
        );
    }

    #[test]
    fn the_compositions_face_projects_one_group_per_definition() {
        let state = state_with(
            vec![definition("ptc", 2.0), definition("standard", 1.0)],
            "standard",
        );
        let reply = dispatch(&state, METHOD_COMPOSITIONS, b"").expect("compositions");
        let parsed: Value = serde_json::from_slice(&reply).expect("json");
        let groups = parsed["agentPresets"].as_array().expect("groups");
        assert_eq!(groups.len(), 2);
        assert_eq!(groups[0]["id"], "ptc");
        assert_eq!(groups[0]["isDefault"], false);
        assert_eq!(groups[1]["id"], "standard");
        assert_eq!(groups[1]["isDefault"], true);
        // The helper definition's single tool row flattens to one row.
        assert_eq!(
            groups[1]["rows"],
            json!([{ "entryId": "tool-a", "moduleName": "fr-tools", "enabled": true }])
        );
    }

    #[test]
    fn read_document_renders_the_plugins_yaml() {
        let state = state_with(vec![definition("standard", 1.0)], "standard");
        let reply = dispatch(
            &state,
            METHOD_READ_DOCUMENT,
            br#"{"agentPreset":"standard"}"#,
        )
        .expect("document");
        let parsed: Value = serde_json::from_slice(&reply).expect("json");
        assert_eq!(parsed["agentPreset"], "standard");
        let content = parsed["content"].as_str().expect("content");
        assert!(content.contains("id: tool-a"), "{content}");
        assert!(content.contains("name: fr-tools"), "{content}");
        assert!(content.contains("config:"), "{content}");
    }

    #[test]
    fn an_unknown_preset_refuses_with_the_verbatim_not_found() {
        let state = state_with(vec![definition("standard", 1.0)], "standard");
        let error = dispatch(
            &state,
            METHOD_READ_DOCUMENT,
            br#"{"agentPreset":"no-such"}"#,
        )
        .expect_err("unknown");
        let parsed: Value = serde_json::from_str(&error).expect("error json");
        assert_eq!(parsed["error"]["code"], "agent-preset/not-found");
        assert_eq!(parsed["error"]["message"], "Unknown agent preset: no-such");
        assert_eq!(parsed["error"]["details"]["available"], json!(["standard"]));
    }

    /// The resolve face answers the requested id, and an absent payload
    /// resolves the registry default (the dsh `resolve(id?)`): the create
    /// arms read the same identity the roster stamps as `isDefault`.
    #[test]
    fn resolve_answers_the_requested_id_and_falls_back_to_the_default() {
        let state = state_with(
            vec![definition("ptc", 2.0), definition("standard", 1.0)],
            "standard",
        );
        let named =
            dispatch(&state, METHOD_RESOLVE, br#"{"agentPreset":"ptc"}"#).expect("named resolve");
        let parsed: Value = serde_json::from_slice(&named).expect("json");
        assert_eq!(parsed["agentPreset"], "ptc");
        assert!(parsed.get("broken").is_none());
        // An empty payload and an empty body are the same default arm.
        for payload in [&b""[..], br"{}", br#"{"agentPreset":""}"#] {
            let reply = dispatch(&state, METHOD_RESOLVE, payload).expect("default resolve");
            let parsed: Value = serde_json::from_slice(&reply).expect("json");
            assert_eq!(parsed["agentPreset"], "standard", "payload {payload:?}");
        }
    }

    /// A resolve naming an unknown id refuses the registry's not-found
    /// document verbatim (the same refusal `readDocument` rides).
    #[test]
    fn resolve_refuses_an_unknown_id_verbatim() {
        let state = state_with(vec![definition("standard", 1.0)], "standard");
        let error =
            dispatch(&state, METHOD_RESOLVE, br#"{"agentPreset":"no-such"}"#).expect_err("unknown");
        let parsed: Value = serde_json::from_str(&error).expect("error json");
        assert_eq!(parsed["error"]["code"], "agent-preset/not-found");
        assert_eq!(parsed["error"]["message"], "Unknown agent preset: no-such");
        assert_eq!(parsed["error"]["details"]["available"], json!(["standard"]));
    }

    /// A broken declaration still resolves, carrying the diagnostic (the
    /// dsh `resolve` returns `{id, broken}` — the caller decides whether
    /// a broken identity is startable).
    #[test]
    fn resolve_reports_a_broken_declaration_beside_its_id() {
        let mut broken = definition("cordis", 4.0);
        broken.broken = Some("Duplicate agent preset: cordis".to_owned());
        let state = state_with(vec![broken], "cordis");
        let reply = dispatch(&state, METHOD_RESOLVE, b"").expect("resolve");
        let parsed: Value = serde_json::from_slice(&reply).expect("json");
        assert_eq!(parsed["agentPreset"], "cordis");
        assert_eq!(parsed["broken"], "Duplicate agent preset: cordis");
    }

    #[test]
    fn a_blank_session_selects_appends_and_emits() {
        let _serial = take_serial();
        let (host, exports) = ScriptedHost::leak();
        host.states.lock().expect("states").insert(
            "session-x".to_owned(),
            json!({
                TURN_BOUNDARY_KEY: {"openTurnStartSeq": null, "lastTurn": 0},
                AGENT_PRESET_KEY: Value::Null,
            }),
        );
        let state = state_with(
            vec![definition("ptc", 2.0), definition("standard", 1.0)],
            "standard",
        );
        let mut state = state;
        state.host = Some(exports);
        let reply = dispatch(
            &state,
            METHOD_SELECT,
            br#"{"agentId":"session-x","agentPreset":"ptc"}"#,
        )
        .expect("select");
        let parsed: Value = serde_json::from_slice(&reply).expect("json");
        assert_eq!(parsed["agentPreset"], "ptc");
        let appends = host.appends.lock().expect("appends");
        assert_eq!(appends.len(), 1);
        assert_eq!(appends[0].0, "session-x");
        assert_eq!(appends[0].1, "agent-preset/selected");
        assert_eq!(appends[0].2, json!({"agentPreset": "ptc"}));
        let emits = host.emits.lock().expect("emits");
        assert_eq!(emits.len(), 1);
        assert_eq!(emits[0].0, "agent-preset/selected");
        assert_eq!(
            emits[0].1,
            json!({"sessionId": "session-x", "agentPreset": "ptc"})
        );
    }

    #[test]
    fn a_started_session_locks_the_selection() {
        let _serial = take_serial();
        let (host, exports) = ScriptedHost::leak();
        host.states.lock().expect("states").insert(
            "session-x".to_owned(),
            json!({
                TURN_BOUNDARY_KEY: {"openTurnStartSeq": 4, "lastTurn": 0},
            }),
        );
        let state = state_with(vec![definition("ptc", 2.0)], "standard");
        let mut state = state;
        state.host = Some(exports);
        let error = dispatch(
            &state,
            METHOD_SELECT,
            br#"{"agentId":"session-x","agentPreset":"ptc"}"#,
        )
        .expect_err("locked");
        let parsed: Value = serde_json::from_str(&error).expect("error json");
        assert_eq!(parsed["error"]["code"], "agent-preset/locked");
        assert_eq!(
            parsed["error"]["message"],
            "This session has already started"
        );
        assert_eq!(
            parsed["error"]["details"],
            json!({"sessionId": "session-x", "agentPreset": "ptc"})
        );
        assert!(host.appends.lock().expect("appends").is_empty());
    }

    #[test]
    fn a_matching_selection_is_idempotent() {
        let _serial = take_serial();
        let (host, exports) = ScriptedHost::leak();
        host.states.lock().expect("states").insert(
            "session-x".to_owned(),
            json!({
                TURN_BOUNDARY_KEY: {"openTurnStartSeq": null, "lastTurn": 0},
                AGENT_PRESET_KEY: "ptc",
            }),
        );
        let state = state_with(vec![definition("ptc", 2.0)], "standard");
        let mut state = state;
        state.host = Some(exports);
        let reply = dispatch(
            &state,
            METHOD_SELECT,
            br#"{"agentId":"session-x","agentPreset":"ptc"}"#,
        )
        .expect("select");
        let parsed: Value = serde_json::from_slice(&reply).expect("json");
        assert_eq!(parsed["agentPreset"], "ptc");
        assert!(
            host.appends.lock().expect("appends").is_empty(),
            "no re-append"
        );
        assert!(host.emits.lock().expect("emits").is_empty(), "no re-emit");
    }

    #[test]
    fn the_real_loader_exports_carry_the_row_shape() {
        // The W0 shape checks stay (the export table is unchanged; only
        // the state, the dispatch, and the two listeners grew).
        let value: serde_json::Value =
            serde_json::from_str(&descriptor_json()).expect("descriptor is JSON");
        assert_eq!(
            value["listen"],
            serde_json::json!({
                "session/disposed": super::EV_SESSION_DISPOSED,
                "agent/pre-step": super::EV_PRE_STEP,
            })
        );
    }

    #[test]
    fn describe_reports_the_first_provided_service() {
        let reply = dispatch(&bare_state(), 0, b"").expect("describe succeeds");
        let value: serde_json::Value = serde_json::from_slice(&reply).expect("describe is JSON");
        assert_eq!(value["name"], PLUGIN_NAME);
        assert_eq!(value["service"], PROVIDED_SERVICES[0]);
    }

    #[test]
    fn unknown_methods_fail_loud() {
        let error = dispatch(&bare_state(), 99, b"").expect_err("unknown method fails");
        assert!(error.contains("unknown"), "{error}");
    }

    #[test]
    fn mount_without_a_host_answers_mounted_false() {
        let state = bare_state();
        let reply = dispatch(&state, METHOD_MOUNT, br#"{"sessionId":"session-x"}"#)
            .expect("mount degrades");
        let parsed: Value = serde_json::from_slice(&reply).expect("json");
        assert_eq!(parsed["mounted"], false);
    }

    #[test]
    fn mount_requires_the_session_id() {
        let state = bare_state();
        let error = dispatch(&state, METHOD_MOUNT, br"{}").expect_err("no session");
        assert!(error.contains("requires sessionId"), "{error}");
    }

    /// A mount over the scripted host with a selected preset: the
    /// projection read answers the id and the executor faces ride the
    /// same require seam (the tools restrict/presentAs and the
    /// builtin caps writes land in the require log).
    #[test]
    fn mount_applies_the_selected_presets_plan() {
        use crate::plugin_shell::METHOD_MOUNT;
        let _serial = take_serial();
        let (host, exports) = ScriptedHost::leak();
        host.states.lock().expect("states").insert(
            "session-x".to_owned(),
            json!({ crate::plugin_shell::AGENT_PRESET_KEY: "minimal" }),
        );
        let state = state_with(
            vec![definition("minimal", 1.0), definition("standard", 2.0)],
            "standard",
        );
        // The test definition's plugins list carries one fr-tools row;
        // extend it to the minimal shape the executor maps (a tool-fs
        // row with the four gates).
        state.registry().definition_plugins_for_test(
            0,
            json!([
                {"id": "tool-fs", "name": "fr-tools", "config": {
                    "read": false, "readImage": true, "write": false, "edit": false}},
            ]),
        );
        // The scripted host's require log: the executor's three faces
        // (restrict + caps) plus the projection read ride it.
        let mut state = state;
        state.host = Some(exports);
        let reply = dispatch(&state, METHOD_MOUNT, br#"{"sessionId":"session-x"}"#).expect("mount");
        let parsed: Value = serde_json::from_slice(&reply).expect("json");
        assert_eq!(parsed["mounted"], true);
        assert_eq!(parsed["agentPreset"], "minimal");
        // The scripted host records no separate require log (the
        // scripted_require answers everything OK); the assertion face is
        // the mounted answer plus the projection read resolving. The
        // executor's own tests pin the plan compilation; the wire
        // round-trips pin the faces (fr-tools restrict/presentAs).
    }

    /// A freshly-created live session has no projection cell yet (its log
    /// is not materialized), so the mount's projection read misses; the
    /// header fallback recovers the create-carried preset. Without it the
    /// session would mount nothing and run plain native while its header
    /// claims the preset — the exact 2026-11-29 9i defect.
    #[test]
    fn mount_falls_back_to_the_session_header_preset() {
        use crate::plugin_shell::METHOD_MOUNT;
        let _serial = take_serial();
        let (host, exports) = ScriptedHost::leak();
        // No projection state (the unmaterialized live session); the header
        // carries the create-time preset.
        host.headers
            .lock()
            .expect("headers")
            .insert("session-x".to_owned(), json!({ "agentPreset": "minimal" }));
        let state = state_with(
            vec![definition("minimal", 1.0), definition("standard", 2.0)],
            "standard",
        );
        state.registry().definition_plugins_for_test(
            0,
            json!([
                {"id": "tool-fs", "name": "fr-tools", "config": {
                    "read": false, "readImage": true, "write": false, "edit": false}},
            ]),
        );
        let mut state = state;
        state.host = Some(exports);
        let reply = dispatch(&state, METHOD_MOUNT, br#"{"sessionId":"session-x"}"#).expect("mount");
        let parsed: Value = serde_json::from_slice(&reply).expect("json");
        assert_eq!(parsed["mounted"], true);
        assert_eq!(parsed["agentPreset"], "minimal");
    }
}
