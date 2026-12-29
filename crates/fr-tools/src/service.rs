// Rust guideline compliant 2026-10-28
//! The `'tools'` service face over the dougong dynamic channel (Q101′A).
//!
//! Two halves live here. The dispatch surface mirrors the registry's
//! segmented scheduling face for the agent loop (prepare → dispatch →
//! settle pull → finalize/finish) plus the composite execute, wire
//! schemas, execution mode, and a token-keyed cancel (the wire carries no
//! signal object, so cancellation aborts the registry-stored caller
//! signal). The listener registration face mounts third-party policy
//! endpoints into the three decision stages; because a dylib plugin can
//! only answer synchronous calls, each endpoint is driven through the
//! two-leg continue-token protocol: the enter leg offers
//! delegate-or-final, a delegate runs the remaining chain in-process, and
//! the exit leg hands the downstream outcome back for the endpoint's
//! final say (decision Q101′A + F3: arm-deadline / continue / stop).
//!
//! Endpoint failure is fail-closed the way a throwing listener fails the
//! call in dsh: pre-execute denies, execute authors an error result,
//! post-execute blocks — policy is never bypassed by a dead endpoint.

use std::collections::VecDeque;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::thread::JoinHandle;
use std::time::Duration;

use dougong_abi::{HostExports, STATUS_CAPACITY, STATUS_OK};
use fr_timeout::{AbortKind, DeadlineSignal};
use fr_wire::content::ContentBlock;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::registry::{
    ApprovalOutcome, ApprovalSeam, ListenerRegistration, ModeRegistration, RestrictionRegistration,
    ToolRegistry, ToolsEmitter,
};
use crate::signal::ToolSignal;
use crate::types::{
    PostToolDecision, PreToolDecision, ToolExecution, ToolExecutionInput, ToolExecutionResult,
    ToolExecutionToken, ToolPresentationMode, text_content,
};

mod step;
pub use step::WireToolCallParent;
use step::wire_schemas_scope;

/// The service name this face provides.
pub const SERVICE_NAME: &str = "tools";

/// The dylib artifact's plugin name.
pub const PLUGIN_NAME: &str = "fr-tools";

/// Reports the shell metadata.
pub const METHOD_DESCRIBE: u32 = 0;
/// Mounts one policy endpoint into a decision stage.
pub const METHOD_REGISTER_LISTENER: u32 = 1;
/// Removes one mounted endpoint.
pub const METHOD_UNREGISTER_LISTENER: u32 = 2;
/// The concurrency mode of one call.
pub const METHOD_EXECUTION_MODE: u32 = 3;
/// Stage 1 of the segmented scheduling face.
pub const METHOD_PREPARE: u32 = 4;
/// Stage 2 (fast-path enqueue; the outcome settles asynchronously).
pub const METHOD_DISPATCH: u32 = 5;
/// Pulls the settlements that have arrived, in settle order.
///
/// The optional `{agent}` filter scopes the drain to the calls minted
/// for that agent (Q8A, 2026-11-04); `null`, `{}`, or an empty payload
/// drains everything (the single-agent callers and the earlier wire
/// shape).
pub const METHOD_SETTLED: u32 = 6;
/// Stage 3 for a post-result settlement.
pub const METHOD_FINALIZE: u32 = 7;
/// Stage 4 for a final-result settlement.
pub const METHOD_FINISH: u32 = 8;
/// The composite pipeline on the calling thread.
pub const METHOD_EXECUTE: u32 = 9;
/// The model-facing schema projection for the current mode.
pub const METHOD_WIRE_SCHEMAS: u32 = 10;
/// Aborts the caller signal of one in-flight call.
pub const METHOD_CANCEL: u32 = 11;
/// Installs or clears the wire approval endpoint (Q109-A).
///
/// `{endpoint: {service, method}}` installs; `{}` clears, restoring
/// the ask degrade. The approval provider's setup installs itself.
pub const METHOD_SET_APPROVAL: u32 = 12;

/// Install or clear the reserved PTC transport (the `run_code` bridge;
/// the registration carries inline schema fields and wire endpoints,
/// the `WireToolDefinition` build judgment).
pub const METHOD_SET_PTC_TRANSPORT: u32 = 15;

/// The mode-independent full tool enumeration (the PTC bridge's SDK
/// declaration body and program binding set; additive read, unlike the
/// model-facing projection a non-native mode collapses).
pub const METHOD_LIST_ALL: u32 = 16;

/// Append deferred contexts and a turn conclusion to one live
/// execution (the remote wire body's `deferContext`/`concludeTurn`
/// stand-in for the `run_code` bridge's commit leg).
pub const METHOD_DEFER_CONTEXTS: u32 = 17;

/// Run the `tools/ptc-dispatch-log` chain over one settled sub-dispatch
/// (the bridge's contained `shapeDispatchLog` invoker over the wire).
pub const METHOD_SHAPE_DISPATCH_LOG: u32 = 18;

/// Runs one prepared dispatch body synchronously and returns its
/// settle (the `run_code` bridge's per-run private scheduler).
///
/// The shared settle queue and its agent-keyed drain stay the native
/// loop's exclusive channel, so the bridge's nested dispatches never
/// publish there — no second consumer ever forms.
pub const METHOD_DISPATCH_WAIT: u32 = 19;

/// Reads one in-flight call's cancellation state (`{token}` →
/// `{aborted, timeout_code?}`; the read-only probe for wire-body tools).
pub const METHOD_ABORT_STATE: u32 = 20;

/// Mirror of `tools/change` (the tool set changed).
pub const EVENT_TOOLS_CHANGE: &str = "tools/change";
/// Mirror of `tools/result` (one frozen final result).
pub const EVENT_TOOLS_RESULT: &str = "tools/result";
/// Settle wake for the scheduler consumer (the `llm/chunk-ready` pattern
/// applied to the tools fabric: notify, then pull through `settled`).
pub const EVENT_TOOLS_SETTLED: &str = "tools/settled";

/// One copied host vtable with the two outbound arms this face uses
/// (require + emit; the fr-system-prompt `RequireSeam` judgment widened
/// with the emit entry the notification mirrors need).
#[derive(Debug, Clone, Copy)]
pub struct HostSeam {
    host: HostExports,
}

// SAFETY: the ABI vtable contract allows require/emit from any plugin
// thread, concurrently; the copy stays valid until this activation's
// `teardown` returns, and this face never outlives its activation.
unsafe impl Send for HostSeam {}

// SAFETY: sharing one copy only issues concurrent vtable calls, which the
// same contract explicitly allows.
unsafe impl Sync for HostSeam {}

impl HostSeam {
    /// Wraps a vtable copied at `setup`.
    #[must_use]
    pub const fn new(host: HostExports) -> Self {
        Self { host }
    }

    /// Performs one synchronous cross-plugin call (growable buffer
    /// protocol; `STATUS_CAPACITY` doubles up to the 16 MiB ceiling).
    fn require(&self, service: &str, method: u32, payload: &[u8]) -> Result<Vec<u8>, String> {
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
            if status == STATUS_CAPACITY {
                if cap >= fr_wire::outbound::MAX_REPLY_CAPACITY {
                    return Err(format!(
                        "endpoint reply still exceeds {} bytes",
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
                "endpoint require {service}.{method} failed with host status {status}: {}",
                String::from_utf8_lossy(&buf)
            ));
        }
    }

    /// Publishes one fire-and-forget event to the kernel bus.
    fn emit(&self, event: &str, payload: &[u8]) -> Result<(), String> {
        // SAFETY: same vtable lifetime contract as `require`.
        let status = unsafe {
            (self.host.emit)(
                self.host.host_handle,
                event.as_ptr(),
                event.len(),
                payload.as_ptr(),
                payload.len(),
            )
        };
        if status == STATUS_OK {
            Ok(())
        } else {
            Err(format!("emit {event} failed with host status {status}"))
        }
    }

    /// Registers one activation-scoped grant (the D31 primitive): the
    /// target activation may call this activation's `granted` service.
    pub(crate) fn grant(&self, target: &str, granted: &str) -> Result<(), String> {
        // SAFETY: same vtable lifetime contract as `require`; both names
        // are read-only byte strings for the call.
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

    /// The inbound call's caller activation id, when one exists (the
    /// kernel-authoritative registration owner).
    fn caller_activation(&self) -> Option<u64> {
        let mut buf = [0_u8; 64];
        let mut len = 0_usize;
        // SAFETY: the copied vtable is live; the out buffer is
        // caller-owned.
        let status = unsafe {
            (self.host.caller_activation)(
                self.host.host_handle,
                buf.as_mut_ptr(),
                buf.len(),
                &raw mut len,
            )
        };
        if status != STATUS_OK {
            return None;
        }
        let doc: Value = serde_json::from_slice(&buf[..len]).ok()?;
        doc.get("activation").and_then(Value::as_u64)
    }

    /// Whether one activation id is live (the orphaned-teardown prune).
    fn activation_alive(&self, id: u64) -> bool {
        // SAFETY: the copied vtable is live; the probe is read-only.
        unsafe { (self.host.activation_alive)(self.host.host_handle, id) == STATUS_OK }
    }
}

/// One mounted wire registration: the registry disposer plus the
/// registering activation's owner key (the `watch` release face).
struct WireRegistration {
    /// Kept alive for its `Drop` (the deregistration disposer).
    _registration: crate::registry::ToolRegistration,
    owner: Option<u64>,
    /// The system-prompt section this tool's guidance registered, when any
    /// (unregistered with the tool).
    guidance_section: Option<String>,
}

/// One server-held restriction with its request fingerprint (the
/// idempotent re-selection face of [`ToolsService::serve_restrict`]).
struct BoundRestriction {
    /// The canonical request shape this entry was compiled from.
    fingerprint: String,
    /// Kept alive for its `Drop` (the restriction lifter).
    _registration: RestrictionRegistration,
}

/// One server-held presentation mode (the idempotent re-declaration face
/// of [`ToolsService::serve_present_as`]).
struct BoundMode {
    /// The declared mode.
    mode: ToolPresentationMode,
    /// Kept alive for its `Drop` (the mode reset).
    _registration: ModeRegistration,
}

/// The canonical fingerprint of one restriction request: the sorted
/// allow/deny/managed name lists, so the same preset re-selecting after a
/// global set change stays idempotent while any differing filter refuses.
#[must_use]
fn restrict_fingerprint(filter: &crate::registry::ToolRestriction) -> String {
    let axis = |names: &Option<Vec<String>>| {
        let mut sorted = names.clone().unwrap_or_default();
        sorted.sort();
        sorted.join(",")
    };
    format!(
        "allow=[{}];deny=[{}];managed=[{}]",
        axis(&filter.allow),
        axis(&filter.deny),
        axis(&filter.managed)
    )
}

/// The registry notification bridge: mirrors `tools/change` and
/// `tools/result` onto the kernel bus once the seam attaches.
#[derive(Debug, Default)]
pub struct ToolEvents {
    seam: Mutex<Option<HostSeam>>,
}

impl ToolEvents {
    /// Attaches the outbound vtable (the activation-window seam; until it
    /// attaches the mirrors are silent, like an absent listener).
    ///
    /// # Panics
    ///
    /// Panics when the seam slot's lock is poisoned by a concurrent
    /// panic (the single-attach discipline keeps the uncontended path
    /// lock-clean).
    pub fn attach(&self, seam: HostSeam) {
        *self
            .seam
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = Some(seam);
    }

    /// Best-effort mirror publish; listener-facing events never fail a
    /// pipeline path.
    fn publish(&self, event: &str, payload: &Value) {
        let guard = self
            .seam
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if let Some(seam) = *guard {
            let bytes = serde_json::to_vec(payload).unwrap_or_default();
            // A failed mirror is logged by the kernel, never propagated.
            let _ = seam.emit(event, &bytes);
        }
    }
}

impl ToolsEmitter for ToolEvents {
    fn tools_change(&self) {
        self.publish(EVENT_TOOLS_CHANGE, &Value::Null);
    }

    fn tools_result(&self, exec: &ToolExecution, result: &ToolExecutionResult) {
        self.publish(
            EVENT_TOOLS_RESULT,
            &serde_json::json!({
                "call": wire_execution(exec),
                "result": result,
            }),
        );
    }
}

/// One failed service call (the `{"error": ...}` `STATUS_FAILED` body).
#[derive(Debug)]
pub struct ServiceError(pub String);

impl std::fmt::Display for ServiceError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for ServiceError {}

pub use fr_wire::services::tools::{
    RegisterListenerReply, RegisterListenerRequest, UnregisterListenerRequest, WireEndpoint,
    WireStage,
};

/// The public identity of one registry-minted execution as it crosses the
/// wire (the signal stays registry-side, reachable through the token).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WireExecution {
    /// Registry-assigned identity (the cancel and settle key).
    pub token: ToolExecutionToken,
    /// Root model-requested call, resolved for every execution.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub root_call_id: Option<String>,
    /// Model-issued call identity.
    pub call_id: String,
    /// The tool name as requested.
    pub name: String,
    /// Binding-time schema, when a PTC inner call carried one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub schema: Option<crate::types::ToolSchema>,
    /// Frozen parsed arguments.
    pub arguments: Value,
    /// The agent on whose behalf the call runs.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub agent: Option<String>,
    /// The model route the call executes under, when the caller knows it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub route: Option<crate::types::ToolRoute>,
    /// Model step whose declarations admit this call (dsh `ToolStep`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tool_step: Option<u64>,
    /// The enclosing program execution, when nested.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub parent: Option<crate::types::ToolCallParent>,
}

/// Projects one execution onto its wire form.
#[must_use]
pub fn wire_execution(exec: &ToolExecution) -> WireExecution {
    WireExecution {
        token: exec.token,
        root_call_id: Some(exec.root_call_id.clone()),
        call_id: exec.call_id.clone(),
        name: exec.name.clone(),
        schema: exec.schema.clone(),
        arguments: exec.arguments.clone(),
        agent: exec.agent.clone(),
        route: exec.route.clone(),
        tool_step: exec.tool_step,
        parent: exec.parent.clone(),
    }
}

/// The caller-supplied description of one call (the wire form of
/// [`ToolExecutionInput`]; the registry mints the signal).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WireCall {
    /// Model-issued call identity.
    pub call_id: String,
    /// Root model-requested call; `None` for a root execution.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub root_call_id: Option<String>,
    /// The tool name as requested.
    pub name: String,
    /// Binding-time tool schema for a PTC inner call (never logged).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub schema: Option<crate::types::ToolSchema>,
    /// Parsed arguments (lossless JSON by construction).
    pub arguments: Value,
    /// The agent on whose behalf the call runs.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub agent: Option<String>,
    /// The model route the call executes under, when the caller knows it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub route: Option<crate::types::ToolRoute>,
    /// Model step whose declarations admit this call (dsh `ToolStep`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tool_step: Option<u64>,
    /// The enclosing program execution, when nested.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub parent: Option<WireToolCallParent>,
}

impl WireCall {
    /// Rebuilds the registry input (a fresh caller signal; the registry
    /// stores it under the minted token for the cancel path).
    #[must_use]
    pub fn into_input(self) -> ToolExecutionInput {
        ToolExecutionInput {
            call_id: self.call_id,
            root_call_id: self.root_call_id,
            name: self.name,
            schema: self.schema,
            arguments: self.arguments,
            agent: self.agent,
            route: self.route,
            tool_step: self.tool_step,
            parent: self.parent.map(WireToolCallParent::into_parent),
            signal: ToolSignal::plain(DeadlineSignal::new()),
        }
    }
}

/// Stage 1 outcome: which stage the scheduler drives next.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "kebab-case")]
pub enum WirePreparation {
    /// Run the around-dispatch and body stages.
    Dispatch {
        /// The minted execution.
        exec: WireExecution,
    },
    /// Skip dispatch; the result still receives post-execute.
    PostResult {
        /// The minted execution.
        exec: WireExecution,
        /// The pre-dispatch outcome.
        result: ToolExecutionResult,
    },
    /// Skip post-execute; the result already matches failure semantics.
    FinalResult {
        /// The minted execution.
        exec: WireExecution,
        /// The terminal outcome.
        result: ToolExecutionResult,
    },
}

/// Which scheduler stage one settled dispatch hands the consumer.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum WireSettleKind {
    /// The result still receives post-execute (drive `finalize`).
    PostResult,
    /// The result already matches failure semantics (drive `finish`).
    FinalResult,
}

/// One settled dispatch, in settle order.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WireSettle {
    /// The minted execution identity.
    pub token: ToolExecutionToken,
    /// Which scheduler stage the result belongs to.
    pub kind: WireSettleKind,
    /// The dispatch-stage outcome.
    pub result: ToolExecutionResult,
}

/// The execution-mode request.
#[derive(Debug, Serialize, Deserialize)]
pub struct ExecutionModeRequest {
    /// The tool name as requested.
    pub name: String,
    /// Parsed arguments.
    pub arguments: Value,
    /// Whether the call is a transport sub-dispatch.
    pub nested: bool,
    /// The agent on whose behalf the call runs, when bound (the session
    /// overlay scope).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub agent: Option<String>,
    /// Model step whose declarations admit the call (dsh `ToolStep`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tool_step: Option<u64>,
}

/// The dispatch request (fast-path enqueue).
#[derive(Debug, Serialize, Deserialize)]
pub struct DispatchRequest {
    /// The minted execution identity.
    pub token: ToolExecutionToken,
}

/// The dispatch-wait request: the token plus an optional bounded slice.
///
/// Without `timeout_ms` the call keeps the original run-to-settle contract;
/// with it, the call returns `{"pending": true, "token": ...}` when the
/// body has not settled yet so the caller can release the tools instance
/// lock between slices (and cancellation can enter).
#[derive(Debug, Serialize, Deserialize)]
pub struct DispatchWaitRequest {
    /// The minted execution identity.
    pub token: ToolExecutionToken,
    /// The bounded wait slice in milliseconds; absent waits to settle.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub timeout_ms: Option<u64>,
}

/// The finalize request.
#[derive(Debug, Serialize, Deserialize)]
pub struct FinalizeRequest {
    /// The minted execution identity.
    pub token: ToolExecutionToken,
    /// The settled dispatch result.
    pub result: ToolExecutionResult,
}

/// The finish request.
#[derive(Debug, Serialize, Deserialize)]
pub struct FinishRequest {
    /// The minted execution identity.
    pub token: ToolExecutionToken,
    /// The terminal result.
    pub result: ToolExecutionResult,
}

/// The cancel request.
#[derive(Debug, Serialize, Deserialize)]
pub struct CancelRequest {
    /// The minted execution identity.
    pub token: ToolExecutionToken,
}

/// The abort-state reply: the caller signal's visible state.
#[derive(Debug, Serialize)]
pub struct AbortStateReply {
    /// Whether the caller signal has aborted at all.
    pub aborted: bool,
    /// The timeout classification code when a deadline fired first.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub timeout_code: Option<String>,
}

/// The set-approval request (Q109-A): one wire approval endpoint, or
/// none to restore the ask degrade.
#[derive(Debug, Deserialize)]
pub struct SetApprovalRequest {
    /// The endpoint to install; absent clears the seam.
    #[serde(default)]
    pub endpoint: Option<ApprovalEndpoint>,
}

/// The set-ptc-transport request: one wire-backed `run_code`
/// registration, or none to clear the reserved transport.
#[derive(Debug, Deserialize)]
pub struct SetPtcTransportRequest {
    /// The transport registration; absent clears the slot.
    #[serde(default)]
    pub registration: Option<WireToolRegistration>,
}

/// The restrict request (the preset executor's visibility face): one
/// calling agent's allow/deny filter over the inherited global layer.
#[derive(Debug, Deserialize)]
pub struct RestrictRequest {
    /// The calling agent the restriction binds to.
    #[serde(default)]
    pub agent: Option<String>,
    /// Global tool names that stay visible; absent leaves the axis open.
    #[serde(default)]
    pub allow: Option<Vec<String>>,
    /// Global tool names removed from visibility; absent leaves the axis
    /// open.
    #[serde(default)]
    pub deny: Option<Vec<String>>,
    /// Names the `allow` axis controls; globals outside this set pass the
    /// allow axis (the preset executor's builtin-only mask).
    #[serde(default)]
    pub managed: Option<Vec<String>>,
}

/// The present-as request: one calling agent's presentation mode.
#[derive(Debug, Deserialize)]
pub struct PresentAsRequest {
    /// The calling agent the mode binds to.
    #[serde(default)]
    pub agent: Option<String>,
    /// The dsh presentation vocabulary (`native` / `ptc`).
    pub mode: String,
    /// Replaces an existing declaration instead of refusing (the preset
    /// executor's re-selection face: one composition selects one
    /// presentation, and re-selecting a different preset IS a new
    /// composition; the dsh programmatic `presentAs` keeps its
    /// second-declaration refusal for non-preset callers).
    #[serde(default)]
    pub replace: bool,
}

/// The defer-contexts request: deferred user contexts and the turn
/// conclusion the `run_code` bridge's commit leg floats to the outer
/// execution.
#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DeferContextsRequest {
    /// The live execution token (the outer `run_code` call).
    pub token: ToolExecutionToken,
    /// The contexts deferred by successful sub-dispatches.
    #[serde(default)]
    pub contexts: Vec<fr_wire::Message>,
    /// Whether one sub-dispatch concluded the turn.
    #[serde(default)]
    pub concludes_turn: bool,
}

/// One approval provider's request endpoint.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ApprovalEndpoint {
    /// The providing dougong service name.
    pub service: String,
    /// The method selector for the ask.
    pub method: u32,
}

/// The approval seam over one wire endpoint: the ask becomes a
/// synchronous require; every transport or decode failure resolves
/// `unavailable` (fail closed, the way a missing answerer fails the dsh
/// question) and never bypasses the ask.
struct WireApprovalSeam {
    seam: HostSeam,
    endpoint: ApprovalEndpoint,
}

impl ApprovalSeam for WireApprovalSeam {
    fn request(
        &self,
        exec: &ToolExecution,
        reason: Option<&str>,
        display_reason: Option<&str>,
    ) -> ApprovalOutcome {
        // The registry's ask gate already refused agent-less calls, so
        // the agent is present here by construction.
        let Some(agent) = exec.agent.as_deref() else {
            return ApprovalOutcome::Unavailable;
        };
        let payload = serde_json::json!({
            "agent": agent,
            "tool_name": exec.name,
            "call_id": exec.call_id.as_str(),
            "reason": reason,
            "display_reason": display_reason.map(|text| serde_json::json!({ "en": text })),
        });
        let Ok(bytes) = serde_json::to_vec(&payload) else {
            return ApprovalOutcome::Unavailable;
        };
        let Ok(reply) = self
            .seam
            .require(&self.endpoint.service, self.endpoint.method, &bytes)
        else {
            return ApprovalOutcome::Unavailable;
        };
        let Ok(parsed) = serde_json::from_slice::<Value>(&reply) else {
            return ApprovalOutcome::Unavailable;
        };
        match parsed.get("outcome").and_then(Value::as_str) {
            Some("allowed-once") => ApprovalOutcome::AllowedOnce,
            Some("rejected") => ApprovalOutcome::Rejected,
            Some("cancelled") => ApprovalOutcome::Cancelled,
            _ => ApprovalOutcome::Unavailable,
        }
    }
}

/// The cancel reply.
#[derive(Debug, Serialize, Deserialize)]
pub struct CancelReply {
    /// Whether the token named a live call.
    pub aborted: bool,
}

/// The deadline an execute-stage endpoint asks the adapter to arm (F3:
/// the signal object cannot cross the wire, so the guard sends its
/// parameters and the generic adapter does the arming).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ArmDeadline {
    /// The budget in milliseconds.
    pub ms: f64,
    /// The capability-owned classification code.
    pub code: String,
}

/// The per-service code interner.
///
/// fr-timeout reason codes are `&'static str` by design
/// (capability-owned constants), while the wire carries runtime text.
/// Each distinct code is leaked exactly once and cached, so growth is
/// bounded by the number of distinct policy codes the assembly ever
/// mounts (never per call).
pub type CodeInterner = Mutex<std::collections::HashMap<String, &'static str>>;

/// The longest code the interner accepts; longer text degrades to an
/// unarmed delegation instead of leaking unbounded bytes.
const MAX_CODE_BYTES: usize = 128;

/// Interns one wire code, or `None` when it is too long to trust.
fn intern_code(interner: &CodeInterner, code: &str) -> Option<&'static str> {
    let cached = {
        let map = interner
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        map.get(code).copied()
    };
    if let Some(static_code) = cached {
        return Some(static_code);
    }
    if code.len() > MAX_CODE_BYTES {
        return None;
    }
    let leaked: &'static str = Box::leak(code.to_owned().into_boxed_str());
    interner
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .insert(code.to_owned(), leaked);
    Some(leaked)
}

/// The final state of an armed deadline, reported on the exit leg.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DeadlineState {
    /// Whether the deadline fired at all.
    pub fired: bool,
    /// The timeout classification code, when a timeout (not an upstream
    /// cancel) won the first-abort race.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub timeout_code: Option<String>,
}

/// The leg of one two-leg endpoint conversation.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum WireLeg {
    /// Before the remaining chain runs.
    Enter,
    /// After a delegate, carrying the downstream outcome.
    Exit,
}

/// The pre-execute enter leg.
#[derive(Debug, Serialize, Deserialize)]
pub struct PreEnter {
    /// The stage (always `pre-execute`).
    pub stage: WireStage,
    /// The leg (always `enter`).
    pub leg: WireLeg,
    /// The continue token pairing this conversation.
    pub token: u64,
    /// The pending call.
    pub call: WireExecution,
}

/// The pre-execute exit leg.
#[derive(Debug, Serialize, Deserialize)]
pub struct PreExit {
    /// The stage (always `pre-execute`).
    pub stage: WireStage,
    /// The leg (always `exit`).
    pub leg: WireLeg,
    /// The continue token pairing this conversation.
    pub token: u64,
    /// The remaining chain's decision.
    pub decision: PreToolDecision,
}

/// The pre-execute reply.
#[derive(Debug, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "lowercase")]
pub enum PreReply {
    /// Run the remaining chain, then report back on the exit leg.
    Delegate,
    /// Decide here; the remaining listeners are skipped.
    Final {
        /// This listener's decision.
        decision: PreToolDecision,
    },
}

/// The execute enter leg.
#[derive(Debug, Serialize, Deserialize)]
pub struct ExecEnter {
    /// The stage (always `execute`).
    pub stage: WireStage,
    /// The leg (always `enter`).
    pub leg: WireLeg,
    /// The continue token pairing this conversation.
    pub token: u64,
    /// The allowed call about to dispatch.
    pub call: WireExecution,
    /// The tool's declared timeout budget, when any.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub timeout_ms: Option<f64>,
}

/// The execute exit leg.
#[derive(Debug, Serialize, Deserialize)]
pub struct ExecExit {
    /// The stage (always `execute`).
    pub stage: WireStage,
    /// The leg (always `exit`).
    pub leg: WireLeg,
    /// The continue token pairing this conversation.
    pub token: u64,
    /// The remaining chain's result (the body outcome when innermost).
    pub result: ToolExecutionResult,
    /// The armed deadline's final state, when one was armed.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub deadline: Option<DeadlineState>,
}

/// The flavor of an authored execute outcome.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum WireOutcome {
    /// The canonical result received from the continuation, unchanged.
    Canonical,
    /// An authored or modified result, normalized through the output
    /// contract.
    Authored,
}

/// The execute reply.
#[derive(Debug, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "lowercase")]
pub enum ExecReply {
    /// Run the remaining chain (optionally under an armed deadline), then
    /// report back on the exit leg.
    Delegate {
        /// The deadline the adapter should arm, when any.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        arm_deadline: Option<ArmDeadline>,
    },
    /// Decide here without running the remaining chain or the body.
    Final {
        /// The outcome flavor (authored results normalize through the
        /// output contract).
        outcome: WireOutcome,
        /// This listener's result.
        result: ToolExecutionResult,
    },
}

/// The post-execute enter leg.
#[derive(Debug, Serialize, Deserialize)]
pub struct PostEnter {
    /// The stage (always `post-execute`).
    pub stage: WireStage,
    /// The leg (always `enter`).
    pub leg: WireLeg,
    /// The continue token pairing this conversation.
    pub token: u64,
    /// The finished call.
    pub call: WireExecution,
    /// The dispatch-stage result under judgment.
    pub result: ToolExecutionResult,
}

/// The post-execute exit leg.
#[derive(Debug, Serialize, Deserialize)]
pub struct PostExit {
    /// The stage (always `post-execute`).
    pub stage: WireStage,
    /// The leg (always `exit`).
    pub leg: WireLeg,
    /// The continue token pairing this conversation.
    pub token: u64,
    /// The remaining chain's decision.
    pub decision: PostToolDecision,
}

/// The post-execute reply.
#[derive(Debug, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "lowercase")]
pub enum PostReply {
    /// Run the remaining chain, then report back on the exit leg.
    Delegate,
    /// Decide here; the remaining listeners are skipped.
    Final {
        /// This listener's decision.
        decision: PostToolDecision,
    },
}

/// The `tools/ptc-dispatch-log` wire view (the dsh `PtcDispatchLog`):
/// one settled `run_code` sub-dispatch about to be logged.
///
/// The session owner travels in the execution's `agent` (the dsh log
/// repeats it as the scope routing key; the fr execution already
/// carries it).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WireDispatchLog {
    /// The outer `run_code` execution.
    pub exec: WireExecution,
    /// Opaque sub-call id (new calls use `<parent>:ptc:<n>`).
    pub sub_call_id: String,
    /// The dispatched sub-tool name.
    pub name: String,
    /// Whether the sub-call settled as an error.
    pub is_error: bool,
    /// The sub-call's complete model-facing content (the rendered
    /// projection; the program itself received the structured value).
    pub content: Vec<ContentBlock>,
}

/// One dispatch-log endpoint listener: reshapes the durable log copy.
pub type DispatchLogListener = Arc<
    dyn Fn(&WireDispatchLog, &mut dyn FnMut() -> Vec<ContentBlock>) -> Vec<ContentBlock>
        + Send
        + Sync,
>;

/// The dispatch-log enter leg.
#[derive(Debug, Serialize, Deserialize)]
pub struct LogEnter {
    /// The stage (always `dispatch-log`).
    pub stage: WireStage,
    /// The leg (always `enter`).
    pub leg: WireLeg,
    /// The continue token pairing this conversation.
    pub token: u64,
    /// The settled sub-dispatch whose log copy is under judgment.
    pub dispatch: WireDispatchLog,
}

/// The dispatch-log exit leg.
#[derive(Debug, Serialize, Deserialize)]
pub struct LogExit {
    /// The stage (always `dispatch-log`).
    pub stage: WireStage,
    /// The leg (always `exit`).
    pub leg: WireLeg,
    /// The continue token pairing this conversation.
    pub token: u64,
    /// The remaining chain's content (the settled default when
    /// innermost).
    pub content: Vec<ContentBlock>,
}

/// The dispatch-log reply.
#[derive(Debug, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "lowercase")]
pub enum LogReply {
    /// Run the remaining chain, then report back on the exit leg.
    Delegate,
    /// Reshape here; the remaining listeners are skipped.
    Final {
        /// This listener's log content.
        content: Vec<ContentBlock>,
    },
}

/// Decodes one typed payload, mapping shape errors to the service
/// failure text.
/// Reads the optional calling-agent scope from a read payload: the
/// system-prompt assemble context carries `sessionId`, while direct callers
/// may send `agent`.
fn scoped_agent_field(payload: &[u8]) -> Result<Option<String>, ServiceError> {
    if payload.is_empty() {
        return Ok(None);
    }
    let value: Value = serde_json::from_slice(payload)
        .map_err(|error| ServiceError(format!("scope payload decode failed: {error}")))?;
    Ok(value
        .get("agent")
        .and_then(Value::as_str)
        .or_else(|| value.get("sessionId").and_then(Value::as_str))
        .map(str::to_owned))
}

fn decode<T: serde::de::DeserializeOwned>(payload: &[u8], entry: &str) -> Result<T, ServiceError> {
    serde_json::from_slice(payload)
        .map_err(|error| ServiceError(format!("tools {entry} payload is not valid: {error}")))
}

/// Encodes one reply.
fn encode<T: Serialize>(reply: &T) -> Result<Vec<u8>, ServiceError> {
    serde_json::to_vec(reply)
        .map_err(|error| ServiceError(format!("tools reply encoding failed: {error}")))
}

/// Reads the requester's optional agent filter of one `settled` pull
/// (Q8A, 2026-11-04): decodes leniently so the earlier wire shapes
/// (`null`, `{}`, an empty payload) keep draining everything, and a
/// missing `agent` key maps to no filter.
fn settled_agent_filter(payload: &[u8]) -> Result<Option<String>, ServiceError> {
    if payload.is_empty() {
        return Ok(None);
    }
    let value: serde_json::Value = decode(payload, "settled")?;
    let agent = value
        .get("agent")
        .and_then(serde_json::Value::as_str)
        .map(str::to_owned);
    Ok(agent)
}

/// The fail-closed denial of a dead pre-execute endpoint.
fn endpoint_denial(stage: &str, service: &str, method: u32, text: &str) -> PreToolDecision {
    PreToolDecision::Deny {
        reason: format!("tools/{stage} listener {service}.{method} failed: {text}"),
        info: None,
    }
}

/// The fail-closed error result of a dead execute endpoint.
fn endpoint_error_result(text: &str) -> ToolExecutionResult {
    ToolExecutionResult::Failure(crate::types::ToolExecutionFailure {
        content: text_content(&format!("Error: {text}")),
        error: crate::types::ToolFailure {
            message: text.to_owned(),
            info: None,
        },
        meta: None,
        additional_contexts: Vec::new(),
    })
}

/// The fail-closed block of a dead post-execute endpoint.
fn endpoint_block(text: &str) -> PostToolDecision {
    PostToolDecision::Block {
        feedback: text_content(&format!("Error: {text}")),
        additional_contexts: Vec::new(),
    }
}

/// Calls one typed endpoint frame and decodes the typed reply.
fn call_endpoint<T: serde::de::DeserializeOwned>(
    seam: &HostSeam,
    endpoint: &WireEndpoint,
    frame: &impl Serialize,
) -> Result<T, String> {
    let payload =
        serde_json::to_vec(frame).map_err(|error| format!("listener frame encoding: {error}"))?;
    let reply = seam.require(&endpoint.service, endpoint.method, &payload)?;
    serde_json::from_slice(&reply).map_err(|error| format!("listener reply decode: {error}"))
}

/// Mounts one pre-execute endpoint adapter.
fn mount_pre_execute(
    seam: HostSeam,
    endpoint: WireEndpoint,
) -> impl Fn(&ToolExecution, &mut dyn FnMut() -> PreToolDecision) -> PreToolDecision + Send + Sync {
    let tokens = AtomicU64::new(1);
    move |exec, next| {
        let token = tokens.fetch_add(1, Ordering::Relaxed);
        let enter = PreEnter {
            stage: WireStage::PreExecute,
            leg: WireLeg::Enter,
            token,
            call: wire_execution(exec),
        };
        let reply: PreReply = match call_endpoint(&seam, &endpoint, &enter) {
            Ok(reply) => reply,
            Err(text) => {
                return endpoint_denial("pre-execute", &endpoint.service, endpoint.method, &text);
            }
        };
        match reply {
            PreReply::Final { decision } => decision,
            PreReply::Delegate => {
                let downstream = next();
                let exit = PreExit {
                    stage: WireStage::PreExecute,
                    leg: WireLeg::Exit,
                    token,
                    decision: downstream,
                };
                match call_endpoint(&seam, &endpoint, &exit) {
                    Ok(PreReply::Final { decision }) => decision,
                    Ok(PreReply::Delegate) => endpoint_denial(
                        "pre-execute",
                        &endpoint.service,
                        endpoint.method,
                        "exit leg must answer final",
                    ),
                    Err(text) => {
                        endpoint_denial("pre-execute", &endpoint.service, endpoint.method, &text)
                    }
                }
            }
        }
    }
}

/// Mounts one execute endpoint adapter (the generic arm-deadline
/// vocabulary of decision F3).
fn mount_execute(
    registry: Arc<ToolRegistry>,
    interner: Arc<CodeInterner>,
    seam: HostSeam,
    endpoint: WireEndpoint,
) -> impl Fn(
    &mut crate::registry::ToolDispatchView<'_>,
    &mut dyn FnMut(&mut crate::registry::ToolDispatchView<'_>) -> ToolExecutionResult,
) -> crate::registry::ToolExecuteOutcome
+ Send
+ Sync {
    let tokens = AtomicU64::new(1);
    move |view, next| {
        let token = tokens.fetch_add(1, Ordering::Relaxed);
        let timeout_ms = registry
            .get(&view.exec.name)
            .and_then(|tool| tool.timeout_ms());
        let enter = ExecEnter {
            stage: WireStage::Execute,
            leg: WireLeg::Enter,
            token,
            call: wire_execution(view.exec),
            timeout_ms,
        };
        let reply: ExecReply = match call_endpoint(&seam, &endpoint, &enter) {
            Ok(reply) => reply,
            Err(text) => {
                return crate::registry::ToolExecuteOutcome::Authored(endpoint_error_result(
                    &format!("tools/execute listener {} failed: {text}", endpoint.service),
                ));
            }
        };
        match reply {
            ExecReply::Final { outcome, result } => match outcome {
                WireOutcome::Canonical => crate::registry::ToolExecuteOutcome::Canonical(result),
                WireOutcome::Authored => crate::registry::ToolExecuteOutcome::Authored(result),
            },
            ExecReply::Delegate { arm_deadline } => {
                // The generic mechanism half of F3: build and arm the
                // deadline the endpoint asked for, swap the fused signal
                // in, delegate, restore, then report the deadline state.
                let armed = arm_deadline.and_then(|armed| {
                    let code = intern_code(&interner, &armed.code)?;
                    let deadline = fr_timeout::deadline(None, armed.ms, code).ok()?;
                    spawn_checker(deadline.clone(), armed.ms);
                    Some(deadline)
                });
                let upstream = Arc::clone(&view.signal);
                if let Some(deadline) = &armed {
                    let derived = ToolSignal::plain(deadline.signal().clone());
                    view.signal = ToolSignal::fuse(Arc::clone(&upstream), derived);
                }
                let result = next(view);
                view.signal = upstream;
                let deadline_state = armed.map(|deadline| {
                    let fired = deadline.check();
                    let timeout_code = deadline.signal().reason().and_then(|kind| match kind {
                        AbortKind::Timeout(reason) => Some(reason.code),
                        AbortKind::Upstream => None,
                    });
                    DeadlineState {
                        fired,
                        timeout_code: timeout_code.map(ToOwned::to_owned),
                    }
                });
                let exit = ExecExit {
                    stage: WireStage::Execute,
                    leg: WireLeg::Exit,
                    token,
                    result,
                    deadline: deadline_state,
                };
                match call_endpoint(&seam, &endpoint, &exit) {
                    Ok(ExecReply::Final { outcome, result }) => match outcome {
                        WireOutcome::Canonical => {
                            crate::registry::ToolExecuteOutcome::Canonical(result)
                        }
                        WireOutcome::Authored => {
                            crate::registry::ToolExecuteOutcome::Authored(result)
                        }
                    },
                    Ok(ExecReply::Delegate { .. }) => {
                        crate::registry::ToolExecuteOutcome::Authored(endpoint_error_result(
                            &format!(
                                "tools/execute listener {} failed: exit leg must answer final",
                                endpoint.service
                            ),
                        ))
                    }
                    Err(text) => {
                        crate::registry::ToolExecuteOutcome::Authored(endpoint_error_result(
                            &format!("tools/execute listener {} failed: {text}", endpoint.service),
                        ))
                    }
                }
            }
        }
    }
}

/// Arms the one-shot checker: a thread that sleeps the budget and then
/// advances the passive deadline so signal polls observe the expiry (the
/// fr-guard-timeout judgment; self-terminating right after its check).
fn spawn_checker(deadline: fr_timeout::Deadline, ms: f64) {
    #[expect(
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        reason = "JS Number parity: the timer consumes integer-truncated milliseconds"
    )]
    let millis = ms.max(0.0) as u64;
    std::thread::spawn(move || {
        let _outcome = fr_timeout::WaitToken::new().wait_for(Duration::from_millis(millis));
        let _expired = deadline.check();
    });
}

/// Mounts one post-execute endpoint adapter.
fn mount_post_execute(
    seam: HostSeam,
    endpoint: WireEndpoint,
) -> impl Fn(
    &ToolExecution,
    &ToolExecutionResult,
    &mut dyn FnMut() -> PostToolDecision,
) -> PostToolDecision
+ Send
+ Sync {
    let tokens = AtomicU64::new(1);
    move |exec, result, next| {
        let token = tokens.fetch_add(1, Ordering::Relaxed);
        let enter = PostEnter {
            stage: WireStage::PostExecute,
            leg: WireLeg::Enter,
            token,
            call: wire_execution(exec),
            result: result.clone(),
        };
        let reply: PostReply = match call_endpoint(&seam, &endpoint, &enter) {
            Ok(reply) => reply,
            Err(text) => {
                return endpoint_block(&format!(
                    "tools/post-execute listener {} failed: {text}",
                    endpoint.service
                ));
            }
        };
        match reply {
            PostReply::Final { decision } => decision,
            PostReply::Delegate => {
                let downstream = next();
                let exit = PostExit {
                    stage: WireStage::PostExecute,
                    leg: WireLeg::Exit,
                    token,
                    decision: downstream,
                };
                match call_endpoint(&seam, &endpoint, &exit) {
                    Ok(PostReply::Final { decision }) => decision,
                    Ok(PostReply::Delegate) => endpoint_block(&format!(
                        "tools/post-execute listener {} failed: exit leg must answer final",
                        endpoint.service
                    )),
                    Err(text) => endpoint_block(&format!(
                        "tools/post-execute listener {} failed: {text}",
                        endpoint.service
                    )),
                }
            }
        }
    }
}

/// Mounts one dispatch-log endpoint adapter (the Q101′A fourth segment).
/// A dead endpoint is the dsh containment (`shapeDispatchLog` catch):
/// the listener falls away and the original settled content is what gets
/// logged — never a pipeline failure.
fn mount_dispatch_log(
    seam: HostSeam,
    endpoint: WireEndpoint,
) -> impl Fn(&WireDispatchLog, &mut dyn FnMut() -> Vec<ContentBlock>) -> Vec<ContentBlock> + Send + Sync
{
    let tokens = AtomicU64::new(1);
    move |dispatch, next| {
        let token = tokens.fetch_add(1, Ordering::Relaxed);
        let enter = LogEnter {
            stage: WireStage::DispatchLog,
            leg: WireLeg::Enter,
            token,
            dispatch: dispatch.clone(),
        };
        let reply: LogReply = match call_endpoint(&seam, &endpoint, &enter) {
            Ok(reply) => reply,
            Err(_) => return next(),
        };
        match reply {
            LogReply::Final { content } => content,
            LogReply::Delegate => {
                let downstream = next();
                let exit = LogExit {
                    stage: WireStage::DispatchLog,
                    leg: WireLeg::Exit,
                    token,
                    content: downstream.clone(),
                };
                match call_endpoint(&seam, &endpoint, &exit) {
                    Ok(LogReply::Final { content }) => content,
                    // The exit leg must answer final; both refusals keep
                    // the settled content (the dsh containment).
                    _ => downstream,
                }
            }
        }
    }
}

/// Runs the dispatch-log chain: the default tail is the settled
/// content; each listener wraps the rest of the chain (the dsh
/// waterfall over `next()`).
fn run_dispatch_log_chain(
    listeners: &[DispatchLogListener],
    dispatch: &WireDispatchLog,
) -> Vec<ContentBlock> {
    match listeners.split_first() {
        None => dispatch.content.clone(),
        Some((listener, rest)) => {
            listener(dispatch, &mut || run_dispatch_log_chain(rest, dispatch))
        }
    }
}

/// One mounted registration (dropping it deregisters).
struct ListenerSlot {
    id: u64,
    /// Kept alive for its `Drop` (the deregistration disposer).
    _registration: Option<ListenerRegistration>,
    /// The dispatch-log segment stores its listener here instead of the
    /// registry (the bridge accesses the chain through the service; the
    /// dsh shapeDispatchLog stays runtime-private to the tools face too).
    dispatch_log: Option<DispatchLogListener>,
}

/// One private PTC dispatch body's completion slot. The body runs on a
/// plugin-owned worker while the serving slice waits on this condition;
/// bounded slices return to the caller without holding the tools instance
/// lock for the whole body.
struct DispatchWaitEntry {
    settle: Mutex<Option<WireSettle>>,
    ready: Condvar,
}

impl DispatchWaitEntry {
    const fn new() -> Self {
        Self {
            settle: Mutex::new(None),
            ready: Condvar::new(),
        }
    }

    fn complete(&self, settle: WireSettle) {
        {
            let mut slot = self
                .settle
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            *slot = Some(settle);
        }
        self.ready.notify_all();
    }

    fn wait(&self, timeout_ms: Option<u64>) -> Option<WireSettle> {
        let mut slot = self
            .settle
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if let Some(timeout_ms) = timeout_ms {
            if slot.is_none() {
                let (next, _) = self
                    .ready
                    .wait_timeout(slot, Duration::from_millis(timeout_ms))
                    .unwrap_or_else(std::sync::PoisonError::into_inner);
                slot = next;
            }
        } else {
            slot = self
                .ready
                .wait_while(slot, |slot| slot.is_none())
                .unwrap_or_else(std::sync::PoisonError::into_inner);
        }
        slot.clone()
    }
}

/// The service state behind the `'tools'` dynamic-channel face.
pub struct ToolsService {
    registry: Arc<ToolRegistry>,
    events: Arc<ToolEvents>,
    seam: Option<HostSeam>,
    listeners: Vec<ListenerSlot>,
    next_listener_id: u64,
    /// Executions minted by `prepare` and not yet finished (the token
    /// key the segmented methods share with cancel and settle).
    in_flight: Arc<Mutex<std::collections::HashMap<ToolExecutionToken, ToolExecution>>>,
    settles: Arc<Mutex<VecDeque<WireSettle>>>,
    /// Private PTC dispatch bodies keyed by token (bounded-wait slices).
    dispatch_waits: Mutex<std::collections::HashMap<ToolExecutionToken, Arc<DispatchWaitEntry>>>,
    /// Plugin-owned threads driving those private PTC dispatch bodies.
    dispatch_workers: Mutex<Vec<JoinHandle<()>>>,
    workers: Vec<JoinHandle<()>>,
    interner: Arc<CodeInterner>,
    /// The wire-registered tools' disposer records, keyed by name (the
    /// dsh register disposer; `METHOD_UNREGISTER` takes one by key, and
    /// `METHOD_RELEASE_BY_OWNER` drops every record of one activation).
    wire_registrations: std::collections::HashMap<String, WireRegistration>,
    /// The per-agent restriction records the service holds (the preset
    /// executor's visibility face over the wire; one entry per bound
    /// agent, replaced only by the same agent's identical re-selection).
    restrictions: std::collections::HashMap<String, BoundRestriction>,
    /// The per-agent presentation-mode records the service holds (the
    /// preset executor's ptc face over the wire; same replacement rule).
    modes: std::collections::HashMap<String, BoundMode>,
    /// Serialized `wire-schemas` replies keyed by scope, carrying the
    /// registry revision they were built from. Unchanged tool sets reuse the
    /// encoded bytes instead of deep-cloning and re-serializing every schema
    /// on every prompt assembly.
    schema_cache: std::collections::HashMap<Option<String>, (u64, Vec<u8>)>,
}

impl std::fmt::Debug for ToolsService {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ToolsService")
            .field("seam", &self.seam)
            .field("listener_count", &self.listeners.len())
            .finish_non_exhaustive()
    }
}

impl ToolsService {
    /// Builds the service over one registry; `try_new` wires the
    /// notification mirrors, `attach` adds the outbound seam at setup.
    #[must_use]
    pub fn new(registry: Arc<ToolRegistry>, events: Arc<ToolEvents>) -> Self {
        Self {
            registry,
            events,
            seam: None,
            listeners: Vec::new(),
            next_listener_id: 1,
            in_flight: Arc::new(Mutex::new(std::collections::HashMap::new())),
            settles: Arc::new(Mutex::new(VecDeque::new())),
            dispatch_waits: Mutex::new(std::collections::HashMap::new()),
            dispatch_workers: Mutex::new(Vec::new()),
            workers: Vec::new(),
            interner: Arc::new(Mutex::new(std::collections::HashMap::new())),
            wire_registrations: std::collections::HashMap::new(),
            restrictions: std::collections::HashMap::new(),
            modes: std::collections::HashMap::new(),
            schema_cache: std::collections::HashMap::new(),
        }
    }

    /// Attaches the outbound vtable (activation window) and mounts it on
    /// the mirrors.
    pub fn attach(&mut self, seam: HostSeam) {
        self.events.attach(seam);
        self.seam = Some(seam);
    }

    /// Joins every in-flight dispatch worker (the teardown discipline:
    /// plugin-owned threads never outlive the activation).
    ///
    /// # Panics
    ///
    /// Panics when the dispatch-worker lock is poisoned.
    pub fn join_workers(&mut self) {
        for worker in self.workers.drain(..) {
            let _ = worker.join();
        }
        let private = std::mem::take(
            &mut *self
                .dispatch_workers
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner),
        );
        for worker in private {
            let _ = worker.join();
        }
    }

    /// Registers one private PTC dispatch worker, joining any already
    /// finished handles so a long-lived session does not retain one
    /// `JoinHandle` per historical sub-dispatch.
    fn track_dispatch_worker(&self, worker: JoinHandle<()>) {
        let mut finished = Vec::new();
        {
            let mut workers = self
                .dispatch_workers
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            let mut live = Vec::with_capacity(workers.len() + 1);
            for handle in workers.drain(..) {
                if handle.is_finished() {
                    finished.push(handle);
                } else {
                    live.push(handle);
                }
            }
            live.push(worker);
            *workers = live;
        }
        for handle in finished {
            let _ = handle.join();
        }
    }

    /// The hosted registry (tests drive registrations and tools).
    #[must_use]
    pub const fn registry(&self) -> &Arc<ToolRegistry> {
        &self.registry
    }

    /// Serves one method invocation.
    ///
    /// # Errors
    ///
    /// Installs or clears the reserved `run_code` transport (the
    /// `set-ptc-transport` wire arm).
    fn serve_set_ptc_transport_arm(&self, payload: &[u8]) -> Result<Vec<u8>, ServiceError> {
        let request: SetPtcTransportRequest = decode(payload, "set-ptc-transport")?;
        match request.registration {
            Some(registration) => {
                let seam = self.seam.ok_or_else(|| {
                    ServiceError(
                        "tools set-ptc-transport requires the attached host seam".to_owned(),
                    )
                })?;
                let definition =
                    WireToolDefinition::build(seam, registration, Arc::clone(&self.interner));
                self.registry.set_ptc_transport(Some(Arc::new(definition)));
            }
            None => self.registry.set_ptc_transport(None),
        }
        encode(&serde_json::json!({}))
    }

    /// Runs one prepared dispatch body on a plugin-owned worker and returns
    /// its settle. `timeout_ms` bounds each wait slice so the tools instance
    /// lock is released between slices (the PTC scheduler polls cancellation
    /// and the agent loop can call `cancel`); absent waits to completion.
    fn serve_dispatch_wait_arm(&self, payload: &[u8]) -> Result<Vec<u8>, ServiceError> {
        let request: DispatchWaitRequest = decode(payload, "dispatch-wait")?;
        let exec = self
            .in_flight
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .get(&request.token)
            .cloned();
        let Some(exec) = exec else {
            return Err(ServiceError(format!(
                "tools dispatch-wait: unknown token {}",
                request.token
            )));
        };
        let entry = {
            let mut waits = self
                .dispatch_waits
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            if let Some(entry) = waits.get(&request.token) {
                Arc::clone(entry)
            } else {
                let entry = Arc::new(DispatchWaitEntry::new());
                let worker_entry = Arc::clone(&entry);
                let registry = Arc::clone(&self.registry);
                let spawned = std::thread::Builder::new()
                    .name("fr-tools-dispatch-wait".to_owned())
                    .spawn(move || {
                        let settled =
                            std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                                registry.dispatch_scheduled(&exec)
                            }));
                        let settle = match settled {
                            Ok(Ok(crate::registry::ScheduledDispatch::PostResult(result))) => {
                                WireSettle {
                                    token: request.token,
                                    kind: WireSettleKind::PostResult,
                                    result,
                                }
                            }
                            Ok(Ok(crate::registry::ScheduledDispatch::FinalResult(result))) => {
                                WireSettle {
                                    token: request.token,
                                    kind: WireSettleKind::FinalResult,
                                    result,
                                }
                            }
                            Ok(Err(result)) => WireSettle {
                                token: request.token,
                                kind: WireSettleKind::FinalResult,
                                result: *result,
                            },
                            Err(_) => WireSettle {
                                token: request.token,
                                kind: WireSettleKind::FinalResult,
                                result: crate::types::ToolExecutionResult::Failure(
                                    crate::types::ToolExecutionFailure {
                                        error: crate::types::ToolFailure {
                                            message:
                                                "tools dispatch-wait: the body thread panicked"
                                                    .to_owned(),
                                            info: None,
                                        },
                                        content: Vec::new(),
                                        meta: None,
                                        additional_contexts: Vec::new(),
                                    },
                                ),
                            },
                        };
                        worker_entry.complete(settle);
                    });
                let worker = match spawned {
                    Ok(worker) => worker,
                    Err(error) => {
                        return Err(ServiceError(format!(
                            "tools dispatch-wait: the body thread refused to start: {error}"
                        )));
                    }
                };
                self.track_dispatch_worker(worker);
                waits.insert(request.token, Arc::clone(&entry));
                entry
            }
        };
        let Some(settle) = entry.wait(request.timeout_ms) else {
            return encode(&serde_json::json!({
                "pending": true,
                "token": request.token,
            }));
        };
        self.dispatch_waits
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .remove(&request.token);
        encode(&settle)
    }

    /// The Phase 21 additive PTC-scheduler arms (pure additive, zero
    /// collapse/visibility semantic change): the reserved transport
    /// install, the global listing, the outer-context deferral, the
    /// dispatch-log reshape, and the run-synchronous body settle.
    ///
    /// # Errors
    ///
    /// The payload decode refusal, the missing host seam, or the
    /// unknown settle token.
    fn serve_ptc_scheduled(&self, method: u32, payload: &[u8]) -> Result<Vec<u8>, ServiceError> {
        match method {
            METHOD_SET_PTC_TRANSPORT => self.serve_set_ptc_transport_arm(payload),
            METHOD_LIST_ALL => {
                let agent = scoped_agent_field(payload)?;
                encode(&serde_json::json!({
                    "schemas": self.registry.listed_tools_for(agent.as_deref()),
                }))
            }
            METHOD_DEFER_CONTEXTS => {
                let request: DeferContextsRequest = decode(payload, "defer-contexts")?;
                self.registry.defer_contexts(
                    request.token,
                    request.contexts,
                    request.concludes_turn,
                );
                encode(&serde_json::json!({}))
            }
            METHOD_SHAPE_DISPATCH_LOG => {
                let dispatch: WireDispatchLog = decode(payload, "shape-dispatch-log")?;
                let content = self.shape_dispatch_log(&dispatch);
                encode(&serde_json::json!({ "content": content }))
            }
            METHOD_DISPATCH_WAIT => self.serve_dispatch_wait_arm(payload),
            other => Err(ServiceError(format!(
                "unknown {PLUGIN_NAME} method {other}"
            ))),
        }
    }

    /// Returns the failure the host surfaces as `STATUS_FAILED`.
    ///
    /// # Errors
    ///
    /// The payload decode refusal, the missing host seam, or a method
    /// body's own refusal family.
    ///
    /// # Panics
    ///
    /// Panics when an internal state lock (in-flight, settle, interner)
    /// is poisoned by a concurrent panic; every lock guard is short-lived
    /// and panic-free on its own path.
    #[expect(
        clippy::too_many_lines,
        reason = "one dispatch arm per service method keeps the face comparable"
    )]
    pub fn serve(&mut self, method: u32, payload: &[u8]) -> Result<Vec<u8>, ServiceError> {
        match method {
            METHOD_DESCRIBE => encode(&serde_json::json!({
                "name": PLUGIN_NAME,
                "service": SERVICE_NAME,
                "abiVersion": dougong_abi::ABI_VERSION,
            })),
            METHOD_REGISTER_LISTENER => self.serve_register_listener(payload),
            METHOD_UNREGISTER_LISTENER => self.serve_unregister_listener(payload),
            METHOD_EXECUTION_MODE => {
                let request: ExecutionModeRequest = decode(payload, "execution-mode")?;
                let mode = self.registry.execution_mode_for(
                    request.agent.as_deref(),
                    &request.name,
                    &request.arguments,
                    request.nested,
                    request.tool_step,
                );
                encode(&mode)
            }
            METHOD_PREPARE => self.serve_prepare(payload),
            METHOD_DISPATCH => {
                let request: DispatchRequest = decode(payload, "dispatch")?;
                let exec = self
                    .in_flight
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner)
                    .get(&request.token)
                    .cloned();
                let Some(exec) = exec else {
                    return Err(ServiceError(format!(
                        "tools dispatch: unknown token {}",
                        request.token
                    )));
                };
                self.spawn_dispatch(exec);
                encode(&serde_json::json!({}))
            }
            METHOD_SETTLED => {
                let agent = settled_agent_filter(payload)?;
                let drained = self.drain_settles(agent.as_deref());
                encode(&drained)
            }
            METHOD_FINALIZE => {
                let request: FinalizeRequest = decode(payload, "finalize")?;
                let exec = self.take_in_flight(request.token, "finalize")?;
                let result = self.registry.finalize_scheduled(&exec, request.result);
                encode(&result)
            }
            METHOD_FINISH => {
                let request: FinishRequest = decode(payload, "finish")?;
                let exec = self.take_in_flight(request.token, "finish")?;
                let result = self.registry.finish(&exec, request.result);
                encode(&result)
            }
            METHOD_EXECUTE => {
                let call: WireCall = decode(payload, "execute")?;
                let result = self.registry.execute(&call.into_input());
                encode(&result)
            }
            METHOD_WIRE_SCHEMAS => {
                let (agent, known_revision, tool_step) = wire_schemas_scope(payload)?;
                let revision = self.registry.revision();
                if known_revision == Some(revision) {
                    return encode(&serde_json::json!({
                        "unchanged": true,
                        "revision": revision,
                    }));
                }
                // A model step's declarations come from its captured entries
                // (dsh `ToolStep.declarations`), not the registry's current
                // view: additions and replacements made while the model
                // responds take effect in the next step.
                if let Some(step) = tool_step {
                    return self.serve_wire_schemas_step(agent.as_deref(), step, revision);
                }
                if let Some((cached_revision, body)) = self.schema_cache.get(&agent)
                    && *cached_revision == revision
                {
                    return Ok(body.clone());
                }
                let (schemas, known_names) = self
                    .registry
                    .wire_schemas_for(agent.as_deref())
                    .map_err(ServiceError)?;
                // The restriction-allowed names BEFORE the presentation-mode
                // collapse; the prompt gates tool-guidance sections on this
                // set so `ptc` keeps the guidance of every tool its preset
                // allows even though its model-facing schemas collapse to the
                // transport (dsh mounts the tool plugins regardless of mode).
                let available_names = self.registry.available_tool_names(agent.as_deref());
                let body = encode(&serde_json::json!({
                    "schemas": schemas,
                    "knownNames": known_names,
                    "availableNames": available_names,
                    "revision": revision,
                }))?;
                self.schema_cache.insert(agent, (revision, body.clone()));
                Ok(body)
            }
            METHOD_CANCEL => {
                let request: CancelRequest = decode(payload, "cancel")?;
                let aborted = self.registry.abort_caller(request.token);
                encode(&CancelReply { aborted })
            }
            METHOD_ABORT_STATE => {
                let request: CancelRequest = decode(payload, "abort-state")?;
                let (aborted, timeout_code) = self.registry.abort_state(request.token);
                encode(&AbortStateReply {
                    aborted,
                    timeout_code,
                })
            }
            METHOD_SET_APPROVAL => {
                let request: SetApprovalRequest = decode(payload, "set-approval")?;
                match request.endpoint {
                    Some(endpoint) => {
                        let seam = self.seam.ok_or_else(|| {
                            ServiceError(
                                "tools set-approval requires the attached host seam".to_owned(),
                            )
                        })?;
                        self.registry
                            .set_approval(Some(Arc::new(WireApprovalSeam { seam, endpoint })));
                    }
                    None => self.registry.set_approval(None),
                }
                encode(&serde_json::json!({}))
            }
            fr_wire::services::tools::METHOD_REGISTER => self.serve_register(payload),
            fr_wire::services::tools::METHOD_UNREGISTER => self.serve_unregister(payload),
            fr_wire::services::tools::METHOD_RELEASE_BY_OWNER => self.serve_release(payload),
            fr_wire::services::tools::METHOD_RESTRICT => self.serve_restrict(payload),
            fr_wire::services::tools::METHOD_PRESENT_AS => self.serve_present_as(payload),
            fr_wire::services::tools::METHOD_CAPTURE_STEP => self.serve_capture_step(payload),
            fr_wire::services::tools::METHOD_RELEASE_STEP => self.serve_release_step(payload),
            fr_wire::services::tools::METHOD_SET_AGENT_TOOLS => self.serve_set_agent_tools(payload),
            METHOD_SET_PTC_TRANSPORT
            | METHOD_LIST_ALL
            | METHOD_DEFER_CONTEXTS
            | METHOD_SHAPE_DISPATCH_LOG
            | METHOD_DISPATCH_WAIT => self.serve_ptc_scheduled(method, payload),
            other => Err(ServiceError(format!(
                "unknown {PLUGIN_NAME} method {other}"
            ))),
        }
    }

    /// Mounts one endpoint-backed definition (the register face); the
    /// disposer record stays in the service until unregister.
    ///
    /// # Errors
    ///
    /// The missing host seam, the payload decode refusal, or the
    /// registry's registration failure family.
    fn serve_register(&mut self, payload: &[u8]) -> Result<Vec<u8>, ServiceError> {
        let seam = self.seam.ok_or_else(|| {
            ServiceError("tools register requires the attached host seam".to_owned())
        })?;
        self.prune_dead_wire_registrations();
        let request: WireToolRegistration = decode(payload, "register")?;
        let scope = request.agent.clone();
        let conditional = request.conditional.unwrap_or(false);
        let definition = WireToolDefinition::build(seam, request, Arc::clone(&self.interner));
        let name = crate::definition::ToolDefinition::name(&definition).to_owned();
        let guidance = crate::definition::ToolDefinition::guidance(&definition).cloned();
        let registration = match &scope {
            Some(agent) => self.registry.register_scoped(agent, Arc::new(definition)),
            None if conditional => self.registry.register_agent_tool(Arc::new(definition)),
            None => self.registry.register(Arc::new(definition)),
        }
        .map_err(|error| ServiceError(error.to_string()))?;
        let guidance_section = match &guidance {
            Some(guidance) => match self.register_guidance(&name, guidance) {
                Ok(section) => Some(section),
                Err(error) => {
                    drop(registration);
                    return Err(error);
                }
            },
            None => None,
        };
        let id = scope.map_or_else(|| name.clone(), |agent| format!("{agent}\u{0}{name}"));
        self.wire_registrations.insert(
            id.clone(),
            WireRegistration {
                _registration: registration,
                owner: seam.caller_activation(),
                guidance_section,
            },
        );
        encode(&serde_json::json!({ "id": id }))
    }

    /// Restricts one agent's inherited global layer (the preset
    /// executor's visibility face). The disposer lives server-side, so
    /// the wire caller never holds a Drop: a repeat of the identical
    /// filter is the dsh idempotent re-selection (the compiled entry is
    /// replaced, never stacked), and a differing filter for a bound
    /// agent refuses instead of silently intersecting.
    ///
    /// # Errors
    ///
    /// The missing agent, the registry's restriction refusals verbatim
    /// (empty filter, the reserved name, unknown globals), and the
    /// conflicting re-selection.
    fn serve_restrict(&mut self, payload: &[u8]) -> Result<Vec<u8>, ServiceError> {
        let request: RestrictRequest = decode(payload, "restrict")?;
        let agent = request
            .agent
            .filter(|agent| !agent.is_empty())
            .ok_or_else(|| ServiceError("tools restrict payload requires agent".to_owned()))?;
        let filter = crate::registry::ToolRestriction {
            allow: request.allow,
            deny: request.deny,
            managed: request.managed,
        };
        let fingerprint = restrict_fingerprint(&filter);
        if let Some(bound) = self.restrictions.get(&agent)
            && bound.fingerprint == fingerprint
        {
            // The identical re-selection: keep the compiled entry, skip
            // the re-validation (a changed global set must not flip an
            // already-mounted session's allow names to unknown).
            return encode(&serde_json::json!({ "agent": agent, "idempotent": true }));
        }
        let registration = self
            .registry
            .restrict(&agent, filter)
            .map_err(|error| ServiceError(error.to_string()))?;
        self.restrictions.insert(
            agent.clone(),
            BoundRestriction {
                fingerprint,
                _registration: registration,
            },
        );
        encode(&serde_json::json!({ "agent": agent, "idempotent": false }))
    }

    /// Declares one agent's presentation mode (the preset executor's
    /// ptc face). The disposer lives server-side; the identical
    /// re-declaration is idempotent, a differing one refuses (the dsh
    /// one-composition-one-presentation rule over the wire).
    ///
    /// # Errors
    ///
    /// The missing agent, an unknown mode word, and the conflicting
    /// re-declaration.
    fn serve_present_as(&mut self, payload: &[u8]) -> Result<Vec<u8>, ServiceError> {
        let request: PresentAsRequest = decode(payload, "present-as")?;
        let agent = request
            .agent
            .filter(|agent| !agent.is_empty())
            .ok_or_else(|| ServiceError("tools present-as payload requires agent".to_owned()))?;
        let mode = match request.mode.as_str() {
            "native" => ToolPresentationMode::Native,
            "ptc" => ToolPresentationMode::Ptc,
            other => {
                return Err(ServiceError(format!(
                    "tools present-as mode \"{other}\" is not a presentation mode (native | ptc)"
                )));
            }
        };
        if let Some(bound) = self.modes.get(&agent)
            && bound.mode == mode
        {
            return encode(&serde_json::json!({ "agent": agent, "idempotent": true }));
        }
        if self.modes.contains_key(&agent) && !request.replace {
            return Err(ServiceError(format!(
                "tools.presentAs(\"{}\") conflicts with the mode already declared for this scope; one composition selects one presentation",
                request.mode
            )));
        }
        let registration = if request.replace {
            self.registry
                .present_as_replace(&agent, mode)
                .map_err(|error| ServiceError(error.to_string()))?
        } else {
            self.registry
                .present_as(&agent, mode)
                .map_err(|error| ServiceError(error.to_string()))?
        };
        self.modes.insert(
            agent.clone(),
            BoundMode {
                _registration: registration,
                mode,
            },
        );
        encode(&serde_json::json!({ "agent": agent, "idempotent": false }))
    }

    /// Stage 1: mint the execution, track it under its token, and answer
    /// the public identity (the live caller signal stays registry-side).
    ///
    /// # Panics
    ///
    /// Panics when the in-flight lock is poisoned by a concurrent panic.
    fn serve_prepare(&self, payload: &[u8]) -> Result<Vec<u8>, ServiceError> {
        let call: WireCall = decode(payload, "prepare")?;
        let preparation = self.registry.prepare_scheduled(&call.into_input());
        let (wired, token, exec) = match preparation {
            crate::registry::ScheduledPreparation::Dispatch(exec) => (
                WirePreparation::Dispatch {
                    exec: wire_execution(&exec),
                },
                exec.token,
                exec,
            ),
            crate::registry::ScheduledPreparation::PostResult(exec, result) => (
                WirePreparation::PostResult {
                    exec: wire_execution(&exec),
                    result,
                },
                exec.token,
                exec,
            ),
            crate::registry::ScheduledPreparation::FinalResult(exec, result) => (
                WirePreparation::FinalResult {
                    exec: wire_execution(&exec),
                    result,
                },
                exec.token,
                exec,
            ),
        };
        self.in_flight
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .insert(token, exec);
        encode(&wired)
    }

    /// Runs the `tools/ptc-dispatch-log` chain over one settled
    /// sub-dispatch and returns the content the durable log carries.
    ///
    /// The dsh `shapeDispatchLog` face: the `run_code` bridge's private
    /// invoker — the registration waterfall is the public extension
    /// point. The default tail is the settled content; a dead endpoint
    /// falls away (the mounter's containment), so the chain always
    /// answers.
    #[must_use]
    pub fn shape_dispatch_log(&self, dispatch: &WireDispatchLog) -> Vec<ContentBlock> {
        let listeners: Vec<DispatchLogListener> = self
            .listeners
            .iter()
            .filter_map(|slot| slot.dispatch_log.clone())
            .collect();
        run_dispatch_log_chain(&listeners, dispatch)
    }

    fn serve_register_listener(&mut self, payload: &[u8]) -> Result<Vec<u8>, ServiceError> {
        let request: RegisterListenerRequest = decode(payload, "register-listener")?;
        let Some(seam) = self.seam else {
            return Err(ServiceError(
                "tools register-listener: no host seam attached".to_owned(),
            ));
        };
        let tools = request.tools.clone();
        let (registration, dispatch_log) = match request.stage {
            WireStage::PreExecute => {
                let mounted = mount_pre_execute(seam, request.endpoint);
                let filter = tools;
                (
                    Some(self.registry.on_pre_execute(Arc::new(
                        move |exec: &ToolExecution, next: &mut dyn FnMut() -> PreToolDecision| {
                            if filter.is_empty() || filter.iter().any(|name| name == &exec.name) {
                                mounted(exec, next)
                            } else {
                                next()
                            }
                        },
                    ))),
                    None,
                )
            }
            WireStage::Execute => (
                Some(self.registry.on_execute(Arc::new(mount_execute(
                    Arc::clone(&self.registry),
                    Arc::clone(&self.interner),
                    seam,
                    request.endpoint,
                )))),
                None,
            ),
            WireStage::PostExecute => {
                let mounted = mount_post_execute(seam, request.endpoint);
                let filter = tools;
                (
                    Some(self.registry.on_post_execute(Arc::new(
                        move |exec: &ToolExecution,
                              result: &ToolExecutionResult,
                              next: &mut dyn FnMut() -> PostToolDecision| {
                            if filter.is_empty() || filter.iter().any(|name| name == &exec.name) {
                                mounted(exec, result, next)
                            } else {
                                next()
                            }
                        },
                    ))),
                    None,
                )
            }
            WireStage::DispatchLog => (
                None,
                Some(Arc::new(mount_dispatch_log(seam, request.endpoint)) as DispatchLogListener),
            ),
        };
        let id = self.next_listener_id;
        self.next_listener_id += 1;
        self.listeners.push(ListenerSlot {
            id,
            _registration: registration,
            dispatch_log,
        });
        encode(&RegisterListenerReply { id })
    }

    fn serve_unregister_listener(&mut self, payload: &[u8]) -> Result<Vec<u8>, ServiceError> {
        let request: UnregisterListenerRequest = decode(payload, "unregister-listener")?;
        let index = self.listeners.iter().position(|slot| slot.id == request.id);
        match index {
            Some(index) => {
                // Dropping the slot drops the registration disposer, which
                // deregisters from the stage list.
                self.listeners.remove(index);
                encode(&serde_json::json!({}))
            }
            None => Err(ServiceError(format!(
                "tools unregister-listener: unknown id {}",
                request.id
            ))),
        }
    }

    /// Spawns one dispatch worker (the slow-work invariant: the service
    /// method returns immediately, the pipeline runs on a plugin-owned
    /// thread, the settle queue plus the `tools/settled` event carry the
    /// outcome back).
    fn spawn_dispatch(&mut self, exec: ToolExecution) {
        let registry = Arc::clone(&self.registry);
        let settles = Arc::clone(&self.settles);
        let seam = self.seam;
        let token = exec.token;
        let worker = std::thread::Builder::new()
            .name("tools-dispatch".to_owned())
            .spawn(move || {
                let settle = match registry.dispatch_scheduled(&exec) {
                    Ok(crate::registry::ScheduledDispatch::PostResult(result)) => WireSettle {
                        token,
                        kind: WireSettleKind::PostResult,
                        result,
                    },
                    Ok(crate::registry::ScheduledDispatch::FinalResult(result)) => WireSettle {
                        token,
                        kind: WireSettleKind::FinalResult,
                        result,
                    },
                    Err(result) => WireSettle {
                        token,
                        kind: WireSettleKind::FinalResult,
                        result: *result,
                    },
                };
                settles
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner)
                    .push_back(settle);
                if let Some(seam) = seam {
                    let bytes = serde_json::to_vec(&serde_json::json!({ "token": token }))
                        .unwrap_or_default();
                    // A failed wake is logged by the kernel; the consumer
                    // also polls settles at its step boundaries.
                    let _ = seam.emit(EVENT_TOOLS_SETTLED, &bytes);
                }
            })
            .map_err(|error| ServiceError(format!("tools dispatch spawn: {error}")));
        if let Ok(worker) = worker {
            // Join finished dispatch workers so their OS thread stacks are
            // released instead of accumulating one `JoinHandle` per historical
            // tool call (the 2026-12-25 multi-subagent soak measured ~1 leaked
            // stack per tool call).
            let mut live = Vec::with_capacity(self.workers.len() + 1);
            for handle in self.workers.drain(..) {
                if handle.is_finished() {
                    let _ = handle.join();
                } else {
                    live.push(handle);
                }
            }
            live.push(worker);
            self.workers = live;
        }
    }

    /// Drains the settle queue. With a filter, only the settles whose
    /// minted execution carries this agent leave the queue (Q8A: the
    /// dsh scheduler is per-loop private, so one session's pull must
    /// never consume another session's settle); the rest keep their
    /// order for their own pull. An execution already gone from the
    /// in-flight map never matches a filter (fail closed: its settle
    /// stays for the unfiltered drain).
    fn drain_settles(&self, agent: Option<&str>) -> Vec<WireSettle> {
        let mut settles = self
            .settles
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let Some(agent) = agent else {
            return settles.drain(..).collect();
        };
        let owners: std::collections::HashSet<u64> = self
            .in_flight
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .iter()
            .filter(|(_, exec)| exec.agent.as_deref() == Some(agent))
            .map(|(token, _)| *token)
            .collect();
        let (drained, leftover): (Vec<_>, Vec<_>) = settles
            .drain(..)
            .partition(|settle| owners.contains(&settle.token));
        *settles = leftover.into();
        drained
    }
    fn take_in_flight(
        &self,
        token: ToolExecutionToken,
        entry: &str,
    ) -> Result<ToolExecution, ServiceError> {
        self.dispatch_waits
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .remove(&token);
        self.in_flight
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .remove(&token)
            .ok_or_else(|| ServiceError(format!("tools {entry}: unknown token {token}")))
    }
}

/// The output contract on the register wire (dsh `output { schema,
/// render, presentationMeta? }` with the projections endpoint-ized).
#[derive(Debug, Serialize, Deserialize)]
pub struct WireToolOutput {
    /// The canonical output JSON Schema (asserted subset at registration).
    pub schema: Value,
    /// The render projection endpoint.
    pub render: WireEndpoint,
    /// The presentation projection endpoint.
    #[serde(
        default,
        rename = "presentationMeta",
        skip_serializing_if = "Option::is_none"
    )]
    pub presentation_meta: Option<WireEndpoint>,
}

/// One per-session description reply (the `describe` endpoint's body).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WireDescription {
    /// The description the calling session sees.
    pub description: String,
}

/// The register request (the dsh tool definition wire form).
#[derive(Debug, Deserialize)]
pub struct WireToolRegistration {
    /// Tool name (unique within its layer: the global layer, or the
    /// session overlay named by `agent`).
    pub name: String,
    /// The owning session for a scoped registration (the M3 ACP MCP
    /// mounts); absent for the global layer.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub agent: Option<String>,
    /// Model-facing description.
    pub description: String,
    /// The per-session description endpoint, when the wording depends on
    /// per-session config (the glob page under one preset's search caps).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub describe: Option<WireEndpoint>,
    /// Raw JSON Schema parameters object.
    pub parameters: Value,
    /// The canonical output contract.
    pub output: WireToolOutput,
    /// The body endpoint.
    pub execute: WireEndpoint,
    /// Cooperative timeout budget in milliseconds.
    #[serde(default, rename = "timeoutMs", skip_serializing_if = "Option::is_none")]
    pub timeout_ms: Option<f64>,
    /// Sibling-overlap opt-in.
    #[serde(
        default,
        rename = "isConcurrencySafe",
        skip_serializing_if = "Option::is_none"
    )]
    pub is_concurrency_safe: Option<bool>,
    /// Deferred-loading request.
    #[serde(
        default,
        rename = "deferLoading",
        skip_serializing_if = "Option::is_none"
    )]
    pub defer_loading: Option<bool>,
    /// Execution-prepared content endpoint.
    #[serde(
        default,
        rename = "projectContent",
        skip_serializing_if = "Option::is_none"
    )]
    pub project_content: Option<WireEndpoint>,
    /// Last-mile content endpoint.
    #[serde(
        default,
        rename = "finalizeContent",
        skip_serializing_if = "Option::is_none"
    )]
    pub finalize_content: Option<WireEndpoint>,
    /// Pending-state presentation endpoint.
    #[serde(
        default,
        rename = "presentCall",
        skip_serializing_if = "Option::is_none"
    )]
    pub present_call: Option<WireEndpoint>,
    /// Completed-state presentation endpoint.
    #[serde(
        default,
        rename = "presentResult",
        skip_serializing_if = "Option::is_none"
    )]
    pub present_result: Option<WireEndpoint>,
    /// System prompt guidance registered with the tool (dsh
    /// `ToolDefinition.guidance`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub guidance: Option<crate::definition::ToolGuidance>,
    /// Whether the tool belongs to the Agent tool registry (dsh the
    /// included `AgentToolRegistry`): listed unscoped, offered to an Agent
    /// only after `set-agent-tools` names it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub conditional: Option<bool>,
}

/// The body reply (the dsh `Result<Value, ToolError>` over the wire).
#[derive(Debug, Deserialize)]
#[serde(untagged)]
enum WireBodyReply {
    /// The canonical value.
    Value { value: Value },
    /// The body failure (the code routes; absent codes are non-routing).
    Error { error: WireBodyError },
}

/// The wire body failure.
#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct WireBodyError {
    /// The harness error code, when the remote raised a coded one.
    #[serde(default)]
    code: Option<String>,
    /// The structured failure.
    #[serde(default)]
    message: Option<String>,
    /// The remote error class name.
    #[serde(default)]
    name: Option<String>,
}

/// One endpoint-backed definition (dsh tool object over the wire): the
/// registry trait's every projection rides its endpoint.
struct WireToolDefinition {
    name: String,
    spec: WireToolRegistration,
    seam: HostSeam,
    interner: Arc<CodeInterner>,
    output: crate::definition::ToolOutput,
}

impl WireToolDefinition {
    /// Builds the definition and closes its projections over the seam.
    fn build(seam: HostSeam, spec: WireToolRegistration, interner: Arc<CodeInterner>) -> Self {
        let render_seam = seam;
        let name = spec.name.clone();
        // The render closure diagnoses a shape violation by tool name; the
        // definition keeps its own copy below.
        let render_name = name.clone();
        let render_endpoint = spec.output.render.clone();
        let render: crate::definition::RenderProjector = Arc::new(move |agent, args, value| {
            // The public tool name rides the frame's `name` key: the
            // connection-side render twin closes over the raw name in dsh,
            // and a wire frame cannot close over anything — the name is
            // the carrier (the args are the model's call arguments and
            // never carry it). The calling agent rides `agent` so a
            // per-session projection (the glob page under one preset's
            // search caps) sees which session it renders for.
            let frame = serde_json::json!({
                "args": args,
                "value": value,
                "name": render_name,
                "agent": agent,
            });
            match call_endpoint::<Vec<fr_wire::ContentBlock>>(
                &render_seam,
                &render_endpoint,
                &frame,
            ) {
                Ok(blocks) => blocks,
                Err(error) => {
                    // A render reply that cannot decode means the model would
                    // silently receive nothing while the UI card still shows a
                    // successful call (the web tools shipped exactly that way).
                    // Keep the turn alive but make the shape violation visible
                    // instead of indistinguishable from an empty result.
                    eprintln!("tool render reply for {render_name} failed: {error}");
                    Vec::new()
                }
            }
        });
        let presentation_meta = spec.output.presentation_meta.clone().map(|endpoint| {
            let projector: crate::definition::PresentationProjector =
                Arc::new(move |agent, args, value| {
                    let frame = serde_json::json!({ "args": args, "value": value, "agent": agent });
                    call_endpoint::<Value>(&seam, &endpoint, &frame).unwrap_or(Value::Null)
                });
            projector
        });
        Self {
            name,
            output: {
                let schema = spec.output.schema.clone();
                crate::definition::ToolOutput {
                    schema,
                    render,
                    presentation_meta,
                }
            },
            spec,
            seam,
            interner,
        }
    }

    /// Calls the body endpoint and maps the reply onto the registry's
    /// error vocabulary: a coded remote error keeps its code (routable,
    /// dsh `HarnessError` parity); a plain one carries no info (the dsh
    /// plain-error shape) under a non-routing static marker.
    fn call_body(&self, exec: &ToolExecution) -> Result<Value, crate::types::ToolError> {
        let frame = serde_json::json!({ "call": wire_execution(exec) });
        let reply: WireBodyReply =
            call_endpoint(&self.seam, &self.spec.execute, &frame).map_err(|error| {
                crate::types::ToolError::new("EXECUTION_FAILED", exec.name.as_str(), &error)
            })?;
        match reply {
            WireBodyReply::Value { value } => Ok(value),
            WireBodyReply::Error { error } => {
                let message = error
                    .message
                    .unwrap_or_else(|| "tool body failed".to_owned());
                let name = error.name.unwrap_or_else(|| exec.name.clone());
                error.code.as_deref().map_or_else(
                    // A plain remote error carries no info (the dsh
                    // plain-error shape) under a non-routing marker.
                    || {
                        Err(crate::types::ToolError::new(
                            "EXECUTION_FAILED",
                            &name,
                            &message,
                        ))
                    },
                    // A coded remote error keeps its code routable (dsh
                    // `HarnessError` parity); an over-long code degrades
                    // into the message under the same marker.
                    |code| {
                        intern_code(&self.interner, code).map_or_else(
                            || {
                                Err(crate::types::ToolError {
                                    code: "EXECUTION_FAILED",
                                    failure: crate::types::ToolFailure {
                                        message: format!("{code}: {message}"),
                                        info: None,
                                    },
                                })
                            },
                            |static_code| {
                                Err(crate::types::ToolError::new(static_code, &name, &message))
                            },
                        )
                    },
                )
            }
        }
    }
}

impl crate::definition::ToolDefinition for WireToolDefinition {
    fn name(&self) -> &str {
        &self.name
    }

    fn description(&self) -> &str {
        &self.spec.description
    }

    fn description_for(&self, agent: Option<&str>) -> std::borrow::Cow<'_, str> {
        // A definition whose wording depends on per-session config asks its
        // owner for the description that session sees (the glob page under
        // one preset's search caps). Absent an endpoint the static
        // description stands.
        let Some(endpoint) = &self.spec.describe else {
            return std::borrow::Cow::Borrowed(&self.spec.description);
        };
        let frame = serde_json::json!({ "agent": agent });
        match call_endpoint::<crate::service::WireDescription>(&self.seam, endpoint, &frame) {
            Ok(reply) => std::borrow::Cow::Owned(reply.description),
            Err(error) => {
                eprintln!("tool description reply for {} failed: {error}", self.name);
                std::borrow::Cow::Borrowed(&self.spec.description)
            }
        }
    }

    fn parameters(&self) -> &Value {
        &self.spec.parameters
    }

    fn output(&self) -> &crate::definition::ToolOutput {
        &self.output
    }

    fn guidance(&self) -> Option<&crate::definition::ToolGuidance> {
        self.spec.guidance.as_ref()
    }

    fn execute(
        &self,
        _args: &Value,
        exec: &ToolExecution,
        signal: Arc<crate::signal::ToolSignal>,
        _run: &mut crate::definition::ToolRunContext<'_>,
    ) -> Result<Value, crate::types::ToolError> {
        // The per-call abort watcher (the Q16a-6 kill carrier): while the
        // body runs, one plugin-owned thread polls the fused signal and
        // kills the call's jobs through the fr-shell kill-by-tool-call
        // face — the only face the instance locks leave reachable
        // mid-dispatch (the tools fabric and the tool plugin hold their
        // own locks for the whole call; fr-shell's frees between the
        // body's bounded wait slices). The watcher is joined before this
        // call returns, so a promoted/background job outliving the call
        // is never killed by it (the dsh shape: the in-body kill exists
        // only while the call waits).
        let watcher = AbortWatcher::arm(self.seam, exec.call_id.clone(), Arc::clone(&signal));
        let outcome = self.call_body(exec);
        watcher.disarm();
        outcome
    }

    fn defer_loading(&self) -> bool {
        self.spec.defer_loading.unwrap_or(false)
    }

    fn timeout_ms(&self) -> Option<f64> {
        self.spec.timeout_ms
    }

    fn concurrency_safe(&self, _args: &Value) -> Option<bool> {
        self.spec.is_concurrency_safe
    }

    fn project_content(
        &self,
        exec: &ToolExecution,
        result: &ToolExecutionResult,
    ) -> Option<Vec<fr_wire::ContentBlock>> {
        let endpoint = self.spec.project_content.as_ref()?;
        let frame = serde_json::json!({ "call": wire_execution(exec), "result": result });
        call_endpoint::<Option<Vec<fr_wire::ContentBlock>>>(&self.seam, endpoint, &frame)
            .ok()
            .flatten()
    }

    fn finalize_content(
        &self,
        exec: &ToolExecution,
        result: &ToolExecutionResult,
    ) -> Option<Vec<fr_wire::ContentBlock>> {
        let endpoint = self.spec.finalize_content.as_ref()?;
        let frame = serde_json::json!({ "call": wire_execution(exec), "result": result });
        call_endpoint::<Option<Vec<fr_wire::ContentBlock>>>(&self.seam, endpoint, &frame)
            .ok()
            .flatten()
    }

    fn present_call(&self, args: &Value) -> Option<crate::presentation::ToolCallView> {
        let endpoint = self.spec.present_call.as_ref()?;
        // Soft-wrapped like the built tools: invalid arguments present as
        // the generic rendering instead of failing (a presentation-grade
        // projection never rejects the call).
        let violations =
            crate::json_schema::validate_json_schema_value(&self.spec.parameters, args, "");
        if !violations.is_empty() {
            return None;
        }
        call_endpoint::<Option<crate::presentation::ToolCallView>>(
            &self.seam,
            endpoint,
            &serde_json::json!({ "args": args }),
        )
        .ok()
        .flatten()
    }

    fn present_result(
        &self,
        args: &Value,
        result: &crate::types::ToolResult,
    ) -> Option<crate::presentation::ToolResultView> {
        let endpoint = self.spec.present_result.as_ref()?;
        let violations =
            crate::json_schema::validate_json_schema_value(&self.spec.parameters, args, "");
        if !violations.is_empty() {
            return None;
        }
        call_endpoint::<Option<crate::presentation::ToolResultView>>(
            &self.seam,
            endpoint,
            &serde_json::json!({ "args": args, "result": result }),
        )
        .ok()
        .flatten()
    }
}

/// The per-call abort watcher (the Q16a-6 kill carrier): one plugin-owned
/// thread per wire-tool execution, polling the fused signal and killing
/// the call's jobs through the fr-shell kill-by-tool-call face the moment
/// any leg aborts. The kill is best-effort: an unauthorized or absent
/// jobs face (no fr-shell in the composition, a job-less tool) fails the
/// one require deterministically and the watcher exits — it never blocks
/// or retries. The dsh counterpart is the tool body's own `stop` on the
/// wait rejection; the watcher exists because the body's plugin instance
/// is lock-blocked for the whole call.
struct AbortWatcher {
    stop: Arc<std::sync::atomic::AtomicBool>,
    handle: Option<std::thread::JoinHandle<()>>,
}

/// The kill reason the watcher carries (the dsh `stop('tool call
/// aborted')` reason verbatim; the shell-tool bodies map a settlement
/// carrying it to the structured abort).
const ABORT_KILL_REASON: &str = "tool call aborted";

/// The watcher poll interval. An abort reaches the kill request within
/// one interval; the fr-shell wait slices are sized so the queued kill
/// lands before the body's next slice re-locks the instance.
const WATCHER_POLL: Duration = Duration::from_millis(50);

impl AbortWatcher {
    /// Arms one watcher over the fused signal of one in-flight call.
    fn arm(seam: HostSeam, call_id: String, signal: Arc<ToolSignal>) -> Self {
        let stop = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let thread_stop = Arc::clone(&stop);
        let handle = std::thread::Builder::new()
            .name("fr-tools-abort-watcher".to_owned())
            .spawn(move || {
                while !thread_stop.load(std::sync::atomic::Ordering::Acquire) {
                    if signal.is_aborted() {
                        // One best-effort kill attempt, then the watcher
                        // is spent (dsh kills once per wait rejection).
                        let payload = serde_json::json!({
                            "call_id": call_id,
                            "reason": ABORT_KILL_REASON,
                        });
                        if let Ok(bytes) = serde_json::to_vec(&payload) {
                            let _ = seam.require(
                                fr_wire::services::jobs::SERVICE_NAME,
                                fr_wire::services::jobs::METHOD_KILL_BY_TOOL_CALL,
                                &bytes,
                            );
                        }
                        break;
                    }
                    let _outcome = fr_timeout::WaitToken::new().wait_for(WATCHER_POLL);
                }
            })
            .ok();
        Self { stop, handle }
    }

    /// Stops and joins the watcher (the plugin-owned-thread discipline:
    /// no watcher outlives its call, so teardown needs no extra join).
    fn disarm(self) {
        self.stop.store(true, std::sync::atomic::Ordering::Release);
        if let Some(handle) = self.handle {
            let _ = handle.join();
        }
    }
}
