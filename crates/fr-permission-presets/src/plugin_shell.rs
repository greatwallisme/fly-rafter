//! The C-ABI dylib plugin shell (PRD 4.5): fr-permission-presets'
//! artifact surface over the dougong dynamic channel.
//!
//! The plugin provides the `permission-presets` service and wires itself
//! into the assembly at `setup`: it grants the session-projections relay
//! the right to call its fold endpoint (Q110′A′ — the registration's
//! fold-call leg rides the runtime grant, so fr-session's inject list
//! stays open to future registrants), reads the deployment's sandbox
//! mode over the `sandbox-policy` seam (a missing seam is the
//! unconfined-executor misconfiguration and declines the activation),
//! declares its one durable event, and registers the `permissions`
//! projection. The `session/created` listener (Q106-A) seeds every new
//! session before its first turn. The preset table and the composition
//! default come from the activation row (`presets`, `default-preset`,
//! dsh `static Config`); absent keys fall back to the bundle's table, so
//! an unpatched row keeps the pre-channel behaviour.
//!
//! The command registration itself lands with the Phase 18 fr-commands
//! ownership flip; the behavior face lives in the domain and is pinned
//! there.

use std::sync::Arc;
use std::sync::atomic::Ordering as AtomicOrdering;

use dougong_abi::{
    ABI_VERSION, HostExports, PluginExports, STATUS_CAPACITY, STATUS_FAILED, STATUS_OK, write_out,
};
use serde_json::{Value, json};

use crate::service::{self, PresetService};
use crate::{
    ApprovalPolicy, ApprovalSetPolicy, ColdLog, PROJECTION_KEY, PROJECTION_STATE_VERSION,
    PermissionPresets, PresetSpec, SandboxMode, SandboxModeRead, SessionLog,
    baked_default_approval_policy, baked_default_preset, baked_presets,
};

/// The dylib artifact's plugin name.
pub const PLUGIN_NAME: &str = "fr-permission-presets";

/// The `session/created` event id in the descriptor listen map.
pub const EVENT_SESSION_CREATED: u32 = 1;

/// The `session/created` event name (the Q43-A pump's mirror edge).
pub const EVENT_SESSION_CREATED_NAME: &str = "session/created";

/// The `session/disposed` event id in the descriptor listen map (the
/// per-session fold-entry reclamation; the working-directory twin).
pub const EVENT_SESSION_DISPOSED: u32 = 2;

/// The `session/disposed` event name.
pub const EVENT_SESSION_DISPOSED_NAME: &str = "session/disposed";

/// The descriptor the loader consumes: provides `permission-presets`,
/// injects the four consumed services (Q104′A), and listens for the
/// session-created mirror edge.
const DESCRIPTOR: &[u8] = concat!(
    "{\"name\":\"fr-permission-presets\",\"version\":\"",
    env!("CARGO_PKG_VERSION"),
    "\",\"provide\":[\"permission-presets\"],\"inject\":[\"sandbox-policy\",",
    "\"approval\",\"session-persistence\",\"session-projections\"],",
    "\"listen\":{\"session/created\":1,\"session/disposed\":2}}"
)
.as_bytes();

/// One copied host vtable with the outbound arms this shell uses:
/// require (every wired seam) and grant (the relay's fold-call right).
#[derive(Debug, Clone, Copy)]
pub struct HostLink {
    host: HostExports,
}

// SAFETY: the ABI vtable contract allows require/grant from any plugin
// thread, concurrently; the copy stays valid until this activation's
// `teardown` returns, and this shell never outlives its activation.
unsafe impl Send for HostLink {}

// SAFETY: sharing one copy only issues concurrent vtable calls, which the
// same contract explicitly allows.
unsafe impl Sync for HostLink {}

impl HostLink {
    /// Wraps a vtable copied at `setup`.
    const fn new(host: HostExports) -> Self {
        Self { host }
    }

    /// Grants `target`'s provider the right to require `granted` (D31;
    /// fail-closed statuses surface to the caller).
    fn grant(&self, target: &str, granted: &str) -> Result<(), String> {
        // SAFETY: the copied vtable is live until this activation's
        // `teardown` returns; both name buffers live for the call.
        let status = unsafe {
            (self.host.grant)(
                self.host.host_handle,
                target.as_ptr(),
                target.len(),
                granted.as_ptr(),
                granted.len(),
            )
        };
        if status == STATUS_OK {
            Ok(())
        } else {
            Err(format!(
                "grant {granted} to {target} failed with host status {status}"
            ))
        }
    }

    /// Performs one synchronous cross-plugin call (growable buffer
    /// protocol).
    fn require(&self, service: &str, method: u32, payload: &[u8]) -> Result<Vec<u8>, String> {
        let mut cap = fr_wire::outbound::INITIAL_REPLY_CAPACITY;
        loop {
            let mut buf = vec![0_u8; cap];
            let mut len = 0_usize;
            // SAFETY: same vtable lifetime contract as `grant`; buffers
            // are caller-owned per the export-table contract.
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
            if status == STATUS_CAPACITY {
                if cap >= fr_wire::outbound::MAX_REPLY_CAPACITY {
                    return Err(format!(
                        "reply still exceeds {} bytes",
                        fr_wire::outbound::MAX_REPLY_CAPACITY
                    ));
                }
                cap = cap.saturating_mul(2);
                continue;
            }
            buf.truncate(len);
            if status == STATUS_OK {
                return Ok(buf);
            }
            return Err(format!(
                "require {service}.{method} failed with host status {status}: {}",
                String::from_utf8_lossy(&buf)
            ));
        }
    }
}

/// The session-log seam over the `'session-persistence'` service.
struct WireSessionLog {
    link: HostLink,
}

impl SessionLog for WireSessionLog {
    fn append(&self, session: &str, type_name: &str, data: Value) -> Result<(), String> {
        let payload = json!({ "id": session, "type": type_name, "data": data });
        let bytes = serde_json::to_vec(&payload)
            .map_err(|error| format!("permission append encode failed: {error}"))?;
        self.link
            .require(
                fr_wire::services::session_persistence::SERVICE_NAME,
                fr_wire::services::session_persistence::METHOD_SESSION_APPEND,
                &bytes,
            )
            .map(|_| ())
    }

    fn read_from(&self, session: &str, from: u64) -> Result<ColdLog, String> {
        // The tail window: the session face takes a half-open index range,
        // so the owner's already-folded prefix never crosses the wire twice.
        let payload = json!({
            "id": session,
            "from": from,
            "includeSurface": false,
            "types": [
                "permission/preset",
                "sandbox/mode",
                "approval/policy",
                "session/end-seed",
            ],
        });
        let bytes = serde_json::to_vec(&payload)
            .map_err(|error| format!("permission read encode failed: {error}"))?;
        let reply = self.link.require(
            fr_wire::services::session_persistence::SERVICE_NAME,
            fr_wire::services::session_persistence::METHOD_SESSION_READ,
            &bytes,
        )?;
        let reply: Value = serde_json::from_slice(&reply)
            .map_err(|error| format!("permission read reply decode failed: {error}"))?;
        Ok(ColdLog {
            events: reply
                .get("events")
                .cloned()
                .and_then(|events| events.as_array().cloned())
                .unwrap_or_default(),
            total: reply.get("total").and_then(Value::as_u64),
            header: reply.get("header").cloned().unwrap_or(Value::Null),
        })
    }
}

/// The live sandbox-mode seam over the `'sandbox-policy'` service.
struct WireSandboxModeRead {
    link: HostLink,
}

impl SandboxModeRead for WireSandboxModeRead {
    fn sandbox_mode(&self) -> Result<SandboxMode, String> {
        let reply = self.link.require(
            fr_wire::services::sandbox_policy::SERVICE_NAME,
            fr_wire::services::sandbox_policy::METHOD_SANDBOX_MODE,
            b"{}",
        )?;
        let reply: Value = serde_json::from_slice(&reply)
            .map_err(|error| format!("sandbox mode reply decode failed: {error}"))?;
        let word = reply
            .get("mode")
            .and_then(Value::as_str)
            .ok_or_else(|| "sandbox mode reply requires a mode word".to_owned())?;
        SandboxMode::parse(word)
            .ok_or_else(|| format!("sandbox mode reply carries an invalid word \"{word}\""))
    }
}

/// The notice-carrying approval write seam over the `'approval'`
/// service's set-policy face (the command path only).
struct WireApprovalSetPolicy {
    link: HostLink,
}

impl ApprovalSetPolicy for WireApprovalSetPolicy {
    fn set_policy(&self, agent: &str, policy: ApprovalPolicy) -> Result<(), String> {
        let payload = json!({ "agent": agent, "policy": policy.as_str() });
        let bytes = serde_json::to_vec(&payload)
            .map_err(|error| format!("permission set-policy encode failed: {error}"))?;
        self.link
            .require(
                fr_wire::services::approval::SERVICE_NAME,
                fr_wire::services::approval::METHOD_SET_POLICY,
                &bytes,
            )
            .map(|_| ())
    }
}

/// The initial-permission pin lane: the `session/created` hook forwards
/// the session to this worker instead of running the pin inline, so the
/// pin's session-log operations park OFF the plugin lane — no instance
/// lock is held while they wait, which arms no wait-graph edges and
/// cannot close the cross-lane reentrancy cycle the 2026-11-12 kernel
/// lanes surfaced (presets pin ↔ session-persistence fold).
///
/// The lane is bounded and its teardown is budgeted (permissions-sandbox
/// review item 3): the dougong ABI promises nothing about how long a
/// wedged host `require` may park, so neither the lane depth nor the
/// teardown wait may lean on "the pin will fail fast after the flip".
/// A lane at capacity refuses the seed fail-closed (the kernel logs the
/// listener failure) instead of parking the plugin lane, and a worker
/// that has not settled within the join budget is abandoned with a
/// diagnostic rather than wedging teardown.
///
/// Sessions the lane may hold. A healthy pin is a handful of fast
/// cross-plugin calls, so this room absorbs any realistic creation
/// burst; past it, seeding refuses rather than parking the kernel lane
/// (the exact parking this off-lane design exists to prevent).
const PIN_LANE_CAPACITY: usize = 64;

/// The teardown wait for the pin worker. Generously above a healthy
/// pin's few requires, far below any operator-noticeable teardown.
const PIN_LANE_JOIN_BUDGET: std::time::Duration = std::time::Duration::from_secs(2);

/// The worker-settled poll interval while the join budget runs.
const PIN_LANE_JOIN_POLL: std::time::Duration = std::time::Duration::from_millis(25);

/// The worker's failure record: every pin failure is counted, the last
/// one is kept, and each is written to the process stderr as it happens
/// (the only sink the ABI exposes). `teardown` reads the summary, so a
/// run of silent session seeds cannot disappear into a scrollback.
#[derive(Default)]
struct PinFailures {
    count: std::sync::atomic::AtomicU64,
    last: std::sync::Mutex<Option<String>>,
}

impl PinFailures {
    fn record(&self, session: &str, error: &str) {
        self.count.fetch_add(1, AtomicOrdering::Relaxed);
        *fr_wire::sync::lock(&self.last) = Some(format!("{session}: {error}"));
        eprintln!("[fr-permission-presets] initial-permission pin failed for {session}: {error}");
    }

    /// The teardown summary; `None` when every pin succeeded.
    fn summary(&self) -> Option<String> {
        let count = self.count.load(AtomicOrdering::Relaxed);
        if count == 0 {
            return None;
        }
        let last = fr_wire::sync::lock(&self.last).clone().unwrap_or_default();
        Some(format!(
            "{count} initial-permission pin(s) failed during this activation; last: {last}"
        ))
    }
}

enum PinLane {
    /// Production shape: one plain worker thread over a bounded lane;
    /// teardown stops accepting, joins within the budget, and abandons
    /// a still-stuck worker with a diagnostic.
    Worker {
        tx: std::sync::mpsc::SyncSender<String>,
        failures: Arc<PinFailures>,
        join: std::thread::JoinHandle<()>,
    },
    /// Test shape: the pin runs inline on the caller thread, keeping the
    /// seam-requires assertions synchronous.
    #[cfg(test)]
    Inline {
        domain: PermissionPresets,
        log: Arc<WireSessionLog>,
        mode_read: Arc<WireSandboxModeRead>,
    },
}

impl PinLane {
    /// Spawns the worker thread. `None` declines the activation when the
    /// thread cannot spawn (fail-closed, matching the wiring doctrine).
    fn spawn(
        domain: PermissionPresets,
        log: Arc<WireSessionLog>,
        mode_read: Arc<WireSandboxModeRead>,
    ) -> Option<Self> {
        let (tx, rx) = std::sync::mpsc::sync_channel::<String>(PIN_LANE_CAPACITY);
        let failures = Arc::new(PinFailures::default());
        let worker_failures = Arc::clone(&failures);
        let join = std::thread::Builder::new()
            .name("fr-presets-pin".to_owned())
            .spawn(move || {
                while let Ok(session) = rx.recv() {
                    if let Err(error) =
                        domain.pin_initial_permission(&session, log.as_ref(), mode_read.as_ref())
                    {
                        // The synchronous listener surfaced pin failures
                        // through the kernel's listener-failure log;
                        // off-lane the record (stderr line + count) is
                        // the surface, and teardown carries the summary.
                        worker_failures.record(&session, &error);
                    }
                }
            })
            .ok()?;
        Some(Self::Worker { tx, failures, join })
    }

    fn submit(&self, session: &str) -> Result<(), String> {
        match self {
            Self::Worker { tx, .. } => match tx.try_send(session.to_owned()) {
                Ok(()) => Ok(()),
                Err(std::sync::mpsc::TrySendError::Full(_)) => Err(format!(
                    "initial-permission pin lane is full; refusing the {session} seed \
                     (the worker is wedged or the creation burst exceeds the lane)"
                )),
                Err(std::sync::mpsc::TrySendError::Disconnected(_)) => {
                    Err("initial-permission pin lane is closed: the worker has exited".to_owned())
                }
            },
            #[cfg(test)]
            Self::Inline {
                domain,
                log,
                mode_read,
            } => domain.pin_initial_permission(session, log.as_ref(), mode_read.as_ref()),
        }
    }

    fn shutdown(self) {
        match self {
            Self::Worker { tx, failures, join } => {
                // Stop accepting first: a submit after this point fails
                // closed instead of queueing behind a wedged worker.
                drop(tx);
                // Bounded wait, then abandon: the ABI promises nothing
                // about a wedged host require, so the join must not lean
                // on the pin failing fast. Dropping an unfinished
                // `JoinHandle` detaches the worker — the leak-on-wedge is
                // the announced escape hatch, and the diagnostic names it.
                let deadline = std::time::Instant::now() + PIN_LANE_JOIN_BUDGET;
                let mut settled = false;
                while std::time::Instant::now() < deadline {
                    if join.is_finished() {
                        settled = true;
                        break;
                    }
                    std::thread::sleep(PIN_LANE_JOIN_POLL);
                }
                if settled {
                    // A finished thread reaps immediately; a panic in the
                    // worker is already on stderr via the panic hook, so
                    // the payload carries nothing the operator needs.
                    let _ = join.join();
                } else {
                    let budget = PIN_LANE_JOIN_BUDGET;
                    eprintln!(
                        "[fr-permission-presets] pin worker did not settle within {budget:?}; \
                         abandoning the thread"
                    );
                }
                if let Some(summary) = failures.summary() {
                    eprintln!("[fr-permission-presets] {summary}");
                }
            }
            #[cfg(test)]
            Self::Inline { .. } => {}
        }
    }
}

/// The shell state: the `'permission-presets'` service over one copied
/// vtable.
pub struct ShellState {
    service: PresetService,
    domain: PermissionPresets,
    /// The off-lane pin worker ([`PinLane`]).
    pin: PinLane,
}

impl std::fmt::Debug for ShellState {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ShellState")
            .field("service", &self.service)
            .field("domain", &self.domain)
            .finish_non_exhaustive()
    }
}

/// One activation row's config (dsh `static Config`): the preset table
/// and the composition default.
///
/// Absent keys keep the bundle table, so an unpatched row behaves
/// exactly as before the channel existed. A row that names `presets`
/// replaces the table wholesale (the dsh schema default is a value, not
/// a merge base).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RowConfig {
    /// Preset name to knob bundle, in declaration order.
    pub presets: Vec<(String, PresetSpec)>,
    /// Default for new sessions; `None` derives it from the composed
    /// sandbox and approval defaults.
    pub default_preset: Option<String>,
}

impl RowConfig {
    /// Parses the ABI v7 config bytes; absent, empty, or JSON `null`
    /// yields the bundle table. Unknown keys are ignored (the fr-tools
    /// precedent: the assembly rail owns the closed-object gate). An
    /// unknown sandbox/approval word or a non-object table declines the
    /// activation.
    fn parse(bytes: &[u8]) -> Result<Self, String> {
        let value: serde_json::Value = if bytes.is_empty() {
            serde_json::Value::Null
        } else {
            serde_json::from_slice(bytes)
                .map_err(|error| format!("fr-permission-presets config: {error}"))?
        };
        if value.is_null() {
            return Ok(Self {
                presets: baked_presets(),
                default_preset: baked_default_preset(),
            });
        }
        let presets = match value.get("presets") {
            None | Some(serde_json::Value::Null) => baked_presets(),
            Some(serde_json::Value::Object(table)) => {
                let mut presets = Vec::with_capacity(table.len());
                for (name, spec) in table {
                    presets.push((name.clone(), parse_preset(name, spec)?));
                }
                presets
            }
            Some(_) => {
                return Err("fr-permission-presets config: presets must be an object".to_owned());
            }
        };
        let default_preset = match value.get("default-preset") {
            None | Some(serde_json::Value::Null) => baked_default_preset(),
            Some(serde_json::Value::String(name)) => Some(name.clone()),
            Some(_) => {
                return Err(
                    "fr-permission-presets config: default-preset must be a string".to_owned(),
                );
            }
        };
        Ok(Self {
            presets,
            default_preset,
        })
    }
}

/// Parses one table entry; the two knob words are closed vocabularies.
fn parse_preset(name: &str, spec: &serde_json::Value) -> Result<PresetSpec, String> {
    let word = |key: &str| -> Result<&str, String> {
        spec.get(key)
            .and_then(serde_json::Value::as_str)
            .ok_or_else(|| format!("fr-permission-presets config: preset {name:?} requires {key}"))
    };
    let sandbox_word = word("sandbox")?;
    let sandbox = SandboxMode::parse(sandbox_word).ok_or_else(|| {
        format!(
            "fr-permission-presets config: preset {name:?} names unknown sandbox {sandbox_word:?}"
        )
    })?;
    let approval_word = word("approval")?;
    let approval = ApprovalPolicy::parse(approval_word).ok_or_else(|| {
        format!(
            "fr-permission-presets config: preset {name:?} names unknown approval {approval_word:?}"
        )
    })?;
    let optional = |key: &str| -> Result<Option<String>, String> {
        match spec.get(key) {
            None | Some(serde_json::Value::Null) => Ok(None),
            Some(serde_json::Value::String(text)) => Ok(Some(text.clone())),
            Some(_) => Err(format!(
                "fr-permission-presets config: preset {name:?} field {key} must be a string"
            )),
        }
    };
    Ok(PresetSpec {
        sandbox,
        approval,
        name: optional("name")?,
        description: optional("description")?,
    })
}

impl ShellState {
    /// Assembles the state over one copied vtable, wiring the whole
    /// registration sequence; `None` declines the activation
    /// fail-closed (any grant, mode, validation, declaration, or
    /// registration refusal leaves the assembly without a permission
    /// seam rather than a half-wired one).
    #[must_use]
    pub fn try_new(link: Option<HostLink>, config: &RowConfig) -> Option<Self> {
        let link = link?;
        // The relay's fold-call right: fr-session's activation may require
        // this plugin's fold endpoint (Q110′A′).
        link.grant(
            fr_wire::services::session_projections::SERVICE_NAME,
            service::SERVICE_NAME,
        )
        .ok()?;
        // The confining-executor check: a failed or absent mode read is
        // the unconfined composition (the domain carries the verbatim
        // refusal).
        let mode = WireSandboxModeRead { link }.sandbox_mode().ok();
        let domain = PermissionPresets::try_new(
            config.presets.clone(),
            config.default_preset.clone(),
            mode.as_ref(),
            baked_default_approval_policy(),
        )
        .ok()?;
        let declared = json!({ "types": ["permission/preset"] });
        let bytes = serde_json::to_vec(&declared).ok()?;
        link.require(
            fr_wire::services::session_persistence::SERVICE_NAME,
            fr_wire::services::session_persistence::METHOD_DECLARE_EVENT_TYPES,
            &bytes,
        )
        .ok()?;
        let registration = json!({
            "key": PROJECTION_KEY,
            "stateVersion": PROJECTION_STATE_VERSION,
            "fold": { "service": service::SERVICE_NAME, "method": service::METHOD_FOLD },
            "view": { "service": service::SERVICE_NAME, "method": service::METHOD_VIEW },
            "eventTypes": [
                "permission/preset",
                "sandbox/mode",
                "approval/policy",
                "session/end-seed",
            ],
        });
        let bytes = serde_json::to_vec(&registration).ok()?;
        link.require(
            fr_wire::services::session_projections::SERVICE_NAME,
            fr_wire::services::session_projections::METHOD_REGISTER,
            &bytes,
        )
        .ok()?;
        let log = Arc::new(WireSessionLog { link });
        let mode_read = Arc::new(WireSandboxModeRead { link });
        let wired_service = PresetService::new(
            domain.clone(),
            Arc::clone(&log) as Arc<dyn SessionLog>,
            Arc::clone(&mode_read) as Arc<dyn SandboxModeRead>,
            Arc::new(WireApprovalSetPolicy { link }) as Arc<dyn crate::ApprovalSetPolicy>,
        );
        let pin = PinLane::spawn(domain.clone(), Arc::clone(&log), Arc::clone(&mode_read))?;
        Some(Self {
            service: wired_service,
            domain,
            pin,
        })
    }

    /// Test constructor: identical wiring with the pin running inline so
    /// the seam-requires assertions stay synchronous.
    #[cfg(test)]
    fn try_new_inline(link: Option<HostLink>, config: &RowConfig) -> Option<Self> {
        let link = link?;
        // The relay's fold-call right: fr-session's activation may require
        // this plugin's fold endpoint (Q110′A′).
        link.grant(
            fr_wire::services::session_projections::SERVICE_NAME,
            service::SERVICE_NAME,
        )
        .ok()?;
        let mode = WireSandboxModeRead { link }.sandbox_mode().ok();
        let domain = PermissionPresets::try_new(
            config.presets.clone(),
            config.default_preset.clone(),
            mode.as_ref(),
            baked_default_approval_policy(),
        )
        .ok()?;
        let declared = json!({ "types": ["permission/preset"] });
        let bytes = serde_json::to_vec(&declared).ok()?;
        link.require(
            fr_wire::services::session_persistence::SERVICE_NAME,
            fr_wire::services::session_persistence::METHOD_DECLARE_EVENT_TYPES,
            &bytes,
        )
        .ok()?;
        let registration = json!({
            "key": PROJECTION_KEY,
            "stateVersion": PROJECTION_STATE_VERSION,
            "fold": { "service": service::SERVICE_NAME, "method": service::METHOD_FOLD },
            // The inline (test) constructor must declare the SAME view as the
            // production one: a shared key whose registrants disagree on its
            // wire visibility is refused outright (the relay's consistency
            // gate), so a divergence here would break every inline-bench test.
            "view": { "service": service::SERVICE_NAME, "method": service::METHOD_VIEW },
            "eventTypes": [
                "permission/preset",
                "sandbox/mode",
                "approval/policy",
                "session/end-seed",
            ],
        });
        let bytes = serde_json::to_vec(&registration).ok()?;
        link.require(
            fr_wire::services::session_projections::SERVICE_NAME,
            fr_wire::services::session_projections::METHOD_REGISTER,
            &bytes,
        )
        .ok()?;
        let log = Arc::new(WireSessionLog { link });
        let mode_read = Arc::new(WireSandboxModeRead { link });
        let wired_service = PresetService::new(
            domain.clone(),
            Arc::clone(&log) as Arc<dyn SessionLog>,
            Arc::clone(&mode_read) as Arc<dyn SandboxModeRead>,
            Arc::new(WireApprovalSetPolicy { link }) as Arc<dyn crate::ApprovalSetPolicy>,
        );
        let pin = PinLane::Inline {
            domain: domain.clone(),
            log,
            mode_read,
        };
        Some(Self {
            service: wired_service,
            domain,
            pin,
        })
    }

    /// Handles one notified event (the `session/created` seeding hook).
    ///
    /// # Errors
    ///
    /// Returns the failure the host logs for the listener.
    fn serve_event(&self, event: u32, payload: &[u8]) -> Result<(), String> {
        let name = match event {
            EVENT_SESSION_CREATED => EVENT_SESSION_CREATED_NAME,
            EVENT_SESSION_DISPOSED => EVENT_SESSION_DISPOSED_NAME,
            other => return Err(format!("unexpected event id {other}")),
        };
        let payload: Value =
            serde_json::from_slice(payload).map_err(|error| format!("{name} decode: {error}"))?;
        let session = payload
            .get("sessionId")
            .and_then(Value::as_str)
            .ok_or_else(|| format!("{name} payload requires a sessionId"))?;
        if event == EVENT_SESSION_DISPOSED {
            // The session's fold entry leaves with it (the table is bounded
            // by the live session count, not by every session ever seen).
            self.domain.forget_session(session);
            return Ok(());
        }
        self.pin.submit(session)
    }
}

/// Serves one method invocation against the shell state.
///
/// # Errors
///
/// Returns the failure the host surfaces as `STATUS_FAILED`.
pub fn dispatch(state: &ShellState, method: u32, payload: &[u8]) -> Result<Vec<u8>, String> {
    state.service.serve(method, payload)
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
    // SAFETY: same host buffer contract as `plugin_name`.
    if unsafe { write_out(DESCRIPTOR, out, cap, len) } {
        STATUS_OK
    } else {
        STATUS_CAPACITY
    }
}

unsafe extern "C" fn setup(
    host: *const HostExports,
    config: *const u8,
    config_len: usize,
) -> *mut std::os::raw::c_void {
    let config_bytes: &[u8] = if config.is_null() {
        b"null"
    } else {
        // SAFETY: the activation contract keeps `config` readable
        // for this call; absent config arrives as null.
        unsafe { std::slice::from_raw_parts(config, config_len) }
    };
    let config_value: serde_json::Value = match serde_json::from_slice(config_bytes) {
        Ok(value) => value,
        Err(_) => return std::ptr::null_mut(),
    };
    if fr_schema::validate_plugin_config("fr-permission-presets", &config_value).is_err() {
        return std::ptr::null_mut();
    }
    let Ok(row) = RowConfig::parse(config_bytes) else {
        // A row the rail accepts but the reader cannot honour declines
        // the activation fail-closed.
        return std::ptr::null_mut();
    };
    let link = if host.is_null() {
        None
    } else {
        // SAFETY: the vtable contract guarantees validity for this call;
        // copying by value is the sanctioned pattern (dylib-plugin.md).
        Some(HostLink::new(unsafe { *host }))
    };
    let Some(state) = ShellState::try_new(link, &row) else {
        // Decline activation (null handle): a half-wired permission seam
        // must not exist.
        return std::ptr::null_mut();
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
    // matching `teardown`; the host serializes calls per the
    // export-table contract.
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
    _next_available: u32,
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
    // matching `teardown`.
    let state = unsafe { &*(handle.cast::<ShellState>()) };
    // Seeding failures surface to the host (dsh pin throws at the
    // created edge); the event face carries no veto either way.
    //
    // The reply contract mirrors the fr-agent-loop shell: the handled
    // notification answers with an empty JSON object and a failure
    // carries its detail. A bare `STATUS_OK` with an untouched buffer
    // leaves the reply empty, and the host bridge decodes the empty
    // bytes as the chain value — the spurious
    // `listener_failure: payload_codec` EOF this listener used to log
    // on every `session/created` (2026-11-06 finding).
    match state.serve_event(event, payload) {
        Ok(()) => {
            // SAFETY: the host contract hands a `cap`-sized out-buffer
            // with a writable `len` slot.
            if unsafe { write_out(b"{}", out, cap, out_len) } {
                STATUS_OK
            } else {
                STATUS_CAPACITY
            }
        }
        Err(message) => {
            let body = serde_json::json!({ "error": message }).to_string();
            // SAFETY: same caller-owned buffer contract.
            let _ = unsafe { write_out(body.as_bytes(), out, cap, out_len) };
            STATUS_FAILED
        }
    }
}

const unsafe extern "C" fn on_next(
    _handle: *mut std::os::raw::c_void,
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

unsafe extern "C" fn teardown(handle: *mut std::os::raw::c_void) {
    if handle.is_null() {
        return;
    }
    // SAFETY: the handle was produced by `setup` and torn down exactly
    // once.
    let state = unsafe { Box::from_raw(handle.cast::<ShellState>()) };
    // Join the pin worker before the seams drop; bounded — post-flip
    // session-log calls fail and the loop exits on the closed channel.
    state.pin.shutdown();
}

/// Export table for the fr-permission-presets dylib artifact.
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
    use super::RowConfig;
    /// Test double for the host side of `dispatch` (D32): no fr test drives an
    /// outbound dispatch, so any surprise call fails loudly.
    #[cfg(test)]
    const unsafe extern "C" fn noop_dispatch(
        _host: *mut std::ffi::c_void,
        _event: *const u8,
        _event_len: usize,
        _mode: u32,
        _payload: *const u8,
        _payload_len: usize,
        _out_buf: *mut u8,
        _cap: usize,
        _out_len: *mut usize,
    ) -> i32 {
        dougong_abi::STATUS_FAILED
    }
    use super::{DESCRIPTOR, PLUGIN_NAME, ShellState, dispatch};
    use crate::service::{METHOD_CATALOG, METHOD_COMMAND, METHOD_DESCRIBE, METHOD_FOLD};
    use dougong_abi::HostExports;
    use serde_json::{Value, json};
    use std::sync::{Arc, Mutex};

    /// One recorded outbound call.
    #[derive(Debug, Clone, PartialEq)]
    struct Outbound {
        service: String,
        method: u32,
        payload: Value,
    }

    /// A fake host recording every grant and require; the mode read
    /// answers `workspace-write`, everything else answers `{}`.
    #[derive(Debug, Default)]
    struct FakeHost {
        grants: Mutex<Vec<(String, String)>>,
        requires: Mutex<Vec<Outbound>>,
    }

    // SAFETY: the recorded state is only touched behind its mutexes from
    // the vtable callbacks, which the ABI contract may invoke from any
    // plugin thread.
    unsafe impl Send for FakeHost {}
    // SAFETY: same mutex-only access contract as `Send`.
    unsafe impl Sync for FakeHost {}

    fn exports(host: &FakeHost) -> HostExports {
        HostExports {
            host_handle: std::ptr::from_ref(host)
                .cast::<std::os::raw::c_void>()
                .cast_mut(),
            require: fake_require,
            emit: fake_emit,
            grant: fake_grant,
            dispatch: noop_dispatch,
            realm_spawn: fr_wire::vtable::realm_stubs::spawn,
            realm_retire: fr_wire::vtable::realm_stubs::retire,
            realm_require: fr_wire::vtable::realm_stubs::require,
            ..fr_wire::vtable::inert_host_exports()
        }
    }

    unsafe extern "C" fn fake_require(
        host: *mut std::os::raw::c_void,
        service: *const u8,
        service_len: usize,
        method: u32,
        in_data: *const u8,
        in_len: usize,
        out: *mut u8,
        cap: usize,
        out_len: *mut usize,
    ) -> i32 {
        // SAFETY: the fake vtable's own contract — the handle is the
        // FakeHost reference the test set.
        let host = unsafe { &*(host.cast::<FakeHost>()) };
        // SAFETY: the name buffer is valid for `service_len` per the
        // vtable contract.
        let service = unsafe {
            String::from_utf8_lossy(std::slice::from_raw_parts(service, service_len)).into_owned()
        };
        let payload: Value = if in_len == 0 || in_data.is_null() {
            Value::Null
        } else {
            // SAFETY: nonzero length with a non-null pointer, valid for
            // `in_len` bytes.
            serde_json::from_slice(unsafe { std::slice::from_raw_parts(in_data, in_len) })
                .unwrap_or(Value::Null)
        };
        host.requires.lock().expect("lock").push(Outbound {
            service: service.clone(),
            method,
            payload,
        });
        let reply: &[u8] = if service == "sandbox-policy"
            && method == fr_wire::services::sandbox_policy::METHOD_SANDBOX_MODE
        {
            br#"{"mode":"workspace-write"}"#
        } else {
            br"{}"
        };
        // SAFETY: caller-owned out-buffer contract.
        if unsafe { dougong_abi::write_out(reply, out, cap, out_len) } {
            dougong_abi::STATUS_OK
        } else {
            dougong_abi::STATUS_CAPACITY
        }
    }

    unsafe extern "C" fn fake_emit(
        _host: *mut std::os::raw::c_void,
        _event: *const u8,
        _event_len: usize,
        _payload: *const u8,
        _payload_len: usize,
    ) -> i32 {
        dougong_abi::STATUS_OK
    }

    unsafe extern "C" fn fake_grant(
        host: *mut std::os::raw::c_void,
        target: *const u8,
        target_len: usize,
        granted: *const u8,
        granted_len: usize,
    ) -> i32 {
        // SAFETY: the fake vtable's own contract.
        let host = unsafe { &*(host.cast::<FakeHost>()) };
        // SAFETY: the name buffers are valid for their lengths per the
        // vtable contract.
        let target = unsafe {
            String::from_utf8_lossy(std::slice::from_raw_parts(target, target_len)).into_owned()
        };
        // SAFETY: same buffer contract.
        let granted = unsafe {
            String::from_utf8_lossy(std::slice::from_raw_parts(granted, granted_len)).into_owned()
        };
        host.grants.lock().expect("lock").push((target, granted));
        dougong_abi::STATUS_OK
    }

    fn linked_state() -> (super::ShellState, Vec<(String, String)>, Vec<Outbound>) {
        linked_state_with(&RowConfig::parse(b"null").expect("the bundle table"))
    }

    fn linked_state_with(
        config: &super::RowConfig,
    ) -> (super::ShellState, Vec<(String, String)>, Vec<Outbound>) {
        let host = Box::leak(Box::new(FakeHost::default())) as &'static FakeHost;
        let state = ShellState::try_new(Some(super::HostLink::new(exports(host))), config)
            .expect("wiring succeeds against the scripted host");
        let wiring = host.grants.lock().expect("lock").clone();
        let requires = host.requires.lock().expect("lock").clone();
        (state, wiring, requires)
    }

    /// The activation row outranks the bundle table. The regression this
    /// pins: the shell validated the row and then enabled the three
    /// hard-coded entries, so a user patch could add or remove presets
    /// with no visible effect.
    #[test]
    fn the_row_config_replaces_the_bundle_table() {
        let row = RowConfig::parse(
            br#"{"presets":{"strict":{"sandbox":"read-only","approval":"never","name":"Strict","description":"No writes, no prompts."}},"default-preset":"strict"}"#,
        )
        .expect("row config");
        let (state, _wiring, _requires) = linked_state_with(&row);
        let catalog: Value =
            serde_json::from_slice(&dispatch(&state, METHOD_CATALOG, b"{}").expect("catalog"))
                .expect("json");
        let names: Vec<&str> = catalog["options"]
            .as_array()
            .expect("options")
            .iter()
            .filter_map(|option| option.get("value").and_then(Value::as_str))
            .collect();
        assert_eq!(names, vec!["strict"], "the row's table is the only table");
        assert_eq!(catalog["default_preset"], "strict");
    }

    /// Absent keys keep the bundle table, so an unpatched row behaves as
    /// before the channel existed.
    #[test]
    fn an_absent_row_key_keeps_the_bundle_table() {
        let row = RowConfig::parse(b"{}").expect("empty row");
        assert_eq!(row.presets, crate::baked_presets());
        assert_eq!(row.default_preset, crate::baked_default_preset());
        assert!(
            RowConfig::parse(
                br#"{"presets":{"x":{"sandbox":"read-everything","approval":"ask"}}}"#
            )
            .is_err(),
            "an out-of-vocabulary sandbox refuses"
        );
        assert!(
            RowConfig::parse(
                br#"{"presets":{"x":{"sandbox":"read-only","approval":"sometimes"}}}"#
            )
            .is_err(),
            "an out-of-vocabulary approval refuses"
        );
        assert!(
            RowConfig::parse(br#"{"presets":[]}"#).is_err(),
            "a non-object table refuses"
        );
    }

    #[test]
    fn descriptor_declares_service_injects_and_listener() {
        let parsed: Value = serde_json::from_slice(DESCRIPTOR).expect("json");
        assert_eq!(parsed["name"], PLUGIN_NAME);
        assert_eq!(parsed["provide"], json!(["permission-presets"]));
        assert_eq!(
            parsed["inject"],
            json!([
                "sandbox-policy",
                "approval",
                "session-persistence",
                "session-projections"
            ])
        );
        let listen = parsed["listen"].as_object().expect("listen map");
        assert_eq!(
            listen,
            &{
                let mut map = serde_json::Map::new();
                map.insert(
                    super::EVENT_SESSION_CREATED_NAME.to_owned(),
                    json!(super::EVENT_SESSION_CREATED),
                );
                map.insert(
                    super::EVENT_SESSION_DISPOSED_NAME.to_owned(),
                    json!(super::EVENT_SESSION_DISPOSED),
                );
                map
            },
            "seeding on created and reclaiming on disposed"
        );
    }

    #[test]
    fn setup_wires_the_full_registration_sequence() {
        let (_state, grants, requires) = linked_state();
        assert_eq!(
            grants,
            vec![(
                "session-projections".to_owned(),
                "permission-presets".to_owned()
            )],
            "the relay's fold-call right rides the runtime grant"
        );
        let targets: Vec<(String, u32)> = requires
            .iter()
            .map(|call| (call.service.clone(), call.method))
            .collect();
        assert_eq!(
            targets,
            vec![
                (
                    "sandbox-policy".to_owned(),
                    fr_wire::services::sandbox_policy::METHOD_SANDBOX_MODE
                ),
                ("session-persistence".to_owned(), 0),
                ("session-projections".to_owned(), 1000),
            ],
            "mode read, event declaration, projection registration — in order"
        );
        assert_eq!(
            requires[2].payload,
            json!({
                "key": "permissions",
                "stateVersion": 2,
                "fold": { "service": "permission-presets", "method": 2 },
                "view": { "service": "permission-presets", "method": 4 },
                "eventTypes": [
                    "permission/preset",
                    "sandbox/mode",
                    "approval/policy",
                    "session/end-seed",
                ],
            })
        );
    }

    #[test]
    fn a_null_host_declines_the_activation() {
        let row = RowConfig::parse(b"null").expect("the bundle table");
        assert!(ShellState::try_new(None, &row).is_none());
    }

    #[test]
    fn a_refused_registration_declines_the_activation() {
        #[derive(Debug, Default)]
        struct RefusingHost {
            requires: Mutex<Vec<Outbound>>,
        }
        // SAFETY: recorded state only touches its mutex.
        unsafe impl Send for RefusingHost {}
        // SAFETY: same mutex-only access contract.
        unsafe impl Sync for RefusingHost {}
        unsafe extern "C" fn refusing_require(
            host: *mut std::os::raw::c_void,
            service: *const u8,
            service_len: usize,
            method: u32,
            _in_data: *const u8,
            _in_len: usize,
            out: *mut u8,
            cap: usize,
            out_len: *mut usize,
        ) -> i32 {
            // SAFETY: the fake vtable's own contract.
            let host = unsafe { &*(host.cast::<RefusingHost>()) };
            // SAFETY: the name buffer is valid for `service_len` per
            // the vtable contract.
            let service = unsafe {
                String::from_utf8_lossy(std::slice::from_raw_parts(service, service_len))
                    .into_owned()
            };
            host.requires.lock().expect("lock").push(Outbound {
                service: service.clone(),
                method,
                payload: Value::Null,
            });
            if service == "session-projections" {
                return dougong_abi::STATUS_FAILED;
            }
            let reply: &[u8] = if service == "sandbox-policy" {
                br#"{"mode":"workspace-write"}"#
            } else {
                br"{}"
            };
            // SAFETY: caller-owned out-buffer contract.
            if unsafe { dougong_abi::write_out(reply, out, cap, out_len) } {
                dougong_abi::STATUS_OK
            } else {
                dougong_abi::STATUS_CAPACITY
            }
        }
        unsafe extern "C" fn ok_grant(
            _host: *mut std::os::raw::c_void,
            _target: *const u8,
            _target_len: usize,
            _granted: *const u8,
            _granted_len: usize,
        ) -> i32 {
            dougong_abi::STATUS_OK
        }
        let host = Box::leak(Box::new(RefusingHost::default())) as &'static RefusingHost;
        let exports = HostExports {
            host_handle: std::ptr::from_ref(host)
                .cast::<std::os::raw::c_void>()
                .cast_mut(),
            require: refusing_require,
            emit: fake_emit,
            grant: ok_grant,
            dispatch: noop_dispatch,
            realm_spawn: fr_wire::vtable::realm_stubs::spawn,
            realm_retire: fr_wire::vtable::realm_stubs::retire,
            realm_require: fr_wire::vtable::realm_stubs::require,
            ..fr_wire::vtable::inert_host_exports()
        };
        assert!(
            ShellState::try_new(
                Some(super::HostLink::new(exports)),
                &RowConfig::parse(b"null").expect("the bundle table"),
            )
            .is_none(),
            "a refused projection registration must decline the whole activation"
        );
    }

    #[test]
    fn the_service_face_runs_over_the_wired_state() {
        let (state, _grants, _requires) = linked_state();
        let reply = dispatch(&state, METHOD_DESCRIBE, b"null").expect("describe");
        let parsed: Value = serde_json::from_slice(&reply).expect("json");
        assert_eq!(parsed["name"], "permission-presets");

        let reply = dispatch(&state, METHOD_CATALOG, b"{}").expect("catalog");
        let parsed: Value = serde_json::from_slice(&reply).expect("json");
        assert_eq!(parsed["default_preset"], "workspace-write");

        let payload = json!({
            "header": { "id": "s1" },
            "inheritedEventCount": 0,
            "events": [{ "type": "permission/preset", "data": { "preset": "read-only" } }],
        });
        let reply = dispatch(&state, METHOD_FOLD, payload.to_string().as_bytes()).expect("fold");
        let parsed: Value = serde_json::from_slice(&reply).expect("json");
        assert_eq!(parsed["state"]["preset"], "read-only");
        assert_eq!(parsed["state"]["seeded"], false);

        // The command face reads the (empty) log over the wire seam and
        // settles the current preset.
        let payload = json!({ "agent": "s1", "rawInput": "" });
        let reply =
            dispatch(&state, METHOD_COMMAND, payload.to_string().as_bytes()).expect("command");
        let parsed: Value = serde_json::from_slice(&reply).expect("json");
        assert_eq!(parsed["kind"], "success");
        assert_eq!(
            parsed["text"],
            "current preset workspace-write (available: read-only, workspace-write, danger-full-access)"
        );
    }

    /// Both constructors must register the projection key with the SAME view
    /// declaration: the relay refuses a shared key whose registrants disagree
    /// on its wire visibility, so a divergence between the production and
    /// inline paths would break every inline-bench test.
    #[test]
    fn both_constructors_declare_the_same_registration() {
        fn registration_of(requires: &[Outbound]) -> Value {
            requires
                .iter()
                .find(|call| {
                    call.service == "session-projections"
                        && call.method == fr_wire::services::session_projections::METHOD_REGISTER
                })
                .map(|call| call.payload.clone())
                .expect("the projection registration is issued")
        }

        let (_, _, production) = linked_state();
        let production = registration_of(&production);
        let host = Box::leak(Box::new(FakeHost::default())) as &'static FakeHost;
        let row = RowConfig::parse(b"null").expect("the bundle table");
        ShellState::try_new_inline(Some(super::HostLink::new(exports(host))), &row)
            .expect("the inline wiring succeeds");
        let inline = registration_of(&host.requires.lock().expect("lock"));

        assert_eq!(
            production, inline,
            "the two constructors must register the identical unit"
        );
        assert_eq!(
            production["view"],
            json!({ "service": "permission-presets", "method": crate::service::METHOD_VIEW }),
            "the registration carries the permissions view endpoint"
        );
        assert_eq!(
            crate::service::METHOD_VIEW,
            fr_wire::services::permission_presets::METHOD_VIEW,
            "the local selector binds the fr-wire table"
        );
    }

    #[test]
    fn the_created_listener_seeds_through_the_wire_seams() {
        let host = Box::leak(Box::new(FakeHost::default())) as &'static FakeHost;
        let row = RowConfig::parse(b"null").expect("the bundle table");
        let state = ShellState::try_new_inline(Some(super::HostLink::new(exports(host))), &row)
            .expect("wiring succeeds against the scripted host");
        state
            .serve_event(1, br#"{"sessionId":"s-new"}"#)
            .expect("seed runs");
        let requires = host.requires.lock().expect("lock").clone();
        // Setup drove three requires; the seed read comes next.
        assert_eq!(
            requires[3].service,
            "session-persistence".to_owned(),
            "the seed reads the log first"
        );
        let appends: Vec<Outbound> = requires
            .iter()
            .filter(|call| {
                call.method == fr_wire::services::session_persistence::METHOD_SESSION_APPEND
            })
            .cloned()
            .collect();
        assert_eq!(
            appends.len(),
            3,
            "the fresh-session seed drives three appends"
        );
        assert_eq!(appends[0].payload["id"], "s-new");
        assert_eq!(appends[0].payload["type"], "permission/preset");
        assert_eq!(
            appends[0].payload["data"],
            json!({ "preset": "workspace-write" })
        );
        assert_eq!(appends[1].payload["type"], "sandbox/mode");
        assert_eq!(
            appends[1].payload["data"],
            json!({ "mode": "workspace-write" })
        );
        assert_eq!(appends[2].payload["type"], "approval/policy");
        assert_eq!(appends[2].payload["data"], json!({ "policy": "ask" }));

        // An unexpected event id refuses.
        assert!(state.serve_event(7, b"{}").is_err());
    }

    /// The emit-mode reply contract: a handled notification answers with
    /// an empty JSON object — never a bare `STATUS_OK` with an untouched
    /// buffer, which the host bridge decodes as an empty chain value and
    /// logs a spurious `listener_failure: payload_codec` EOF (the
    /// 2026-11-06 finding).
    #[test]
    fn on_event_answers_handled_notifications_with_an_empty_object() {
        let host = Box::leak(Box::new(FakeHost::default())) as &'static FakeHost;
        let state = Box::new(
            ShellState::try_new_inline(
                Some(super::HostLink::new(exports(host))),
                &RowConfig::parse(b"null").expect("the bundle table"),
            )
            .expect("wiring succeeds against the scripted host"),
        );
        let handle = std::ptr::from_ref(state.as_ref()).cast_mut().cast();
        let payload = br#"{"sessionId":"s-new"}"#;
        let mut out = [0_u8; 64];
        let mut len = 0_usize;
        // SAFETY: the handle aliases the boxed state (alive for the
        // call); the payload and out-buffer are valid for the call per
        // the export-table contract.
        let status = unsafe {
            super::on_event(
                handle,
                1,
                0,
                payload.as_ptr(),
                payload.len(),
                0,
                out.as_mut_ptr(),
                out.len(),
                &raw mut len,
            )
        };
        assert_eq!(status, dougong_abi::STATUS_OK);
        assert_eq!(&out[..len], b"{}");
    }

    /// A full pin lane refuses the seed instead of parking the plugin
    /// lane (review item 3): the bounded lane turns a wedged worker into
    /// a fail-closed listener error the kernel logs, never an unbounded
    /// park of the creation edge.
    #[test]
    fn a_full_pin_lane_refuses_the_seed_rather_than_parking() {
        let (tx, rx) = std::sync::mpsc::sync_channel::<String>(super::PIN_LANE_CAPACITY);
        // Hold the receiver so nothing drains the lane.
        std::mem::forget(rx);
        // Fill every slot: only a saturated lane refuses.
        for slot in 0..super::PIN_LANE_CAPACITY {
            tx.send(format!("s-fill-{slot}"))
                .expect("the lane holds exactly its capacity");
        }
        let lane = super::PinLane::Worker {
            tx,
            failures: Arc::new(super::PinFailures::default()),
            join: std::thread::spawn(|| {}),
        };
        let refusal = lane
            .submit("s-full")
            .expect_err("a lane at capacity refuses");
        assert!(
            refusal.contains("pin lane is full"),
            "the refusal names the wedged lane: {refusal}"
        );
        lane.shutdown();
    }

    /// A pin failure is recorded, not just printed: the count and the
    /// last failure survive in the shared record, and `teardown` prints
    /// the summary — the operator surface when a run of session seeds
    /// fails silently off-lane.
    #[test]
    fn a_pin_failure_lands_in_the_teardown_record() {
        let failures = super::PinFailures::default();
        assert!(failures.summary().is_none(), "a clean run has no summary");
        failures.record("s-1", "read refused");
        failures.record("s-2", "append refused");
        let summary = failures.summary().expect("failures are visible");
        assert!(summary.starts_with("2 initial-permission pin(s) failed"));
        assert!(summary.contains("s-2: append refused"), "{summary}");
    }

    /// The teardown join is budgeted: a worker wedged past the budget is
    /// abandoned (the handle drops, the thread detaches) inside the
    /// budget instead of parking teardown forever. The wedge must NOT
    /// sit in `rx.recv()` — closing the sender would unblock that — so
    /// the worker parks on an address nobody owns, the shape of a host
    /// `require` that never returns.
    #[test]
    fn teardown_abandons_a_wedged_pin_worker_within_the_budget() {
        use std::time::Instant;
        let (tx, _rx) = std::sync::mpsc::sync_channel::<String>(1);
        let parked = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let worker_parked = Arc::clone(&parked);
        let join = std::thread::spawn(move || {
            worker_parked.store(true, std::sync::atomic::Ordering::Release);
            loop {
                std::thread::park();
            }
        });
        while !parked.load(std::sync::atomic::Ordering::Acquire) {
            std::hint::spin_loop();
        }
        let lane = super::PinLane::Worker {
            tx,
            failures: Arc::new(super::PinFailures::default()),
            join,
        };
        let started = Instant::now();
        lane.shutdown();
        assert!(
            started.elapsed() < super::PIN_LANE_JOIN_BUDGET + std::time::Duration::from_secs(1),
            "teardown returns within the join budget, not the worker's lifetime"
        );
        // The abandoned worker never unparks; the detached thread dies
        // with the process, so dropping the handle is the only reaping.
    }
}

// Rust guideline compliant 2026-10-29
