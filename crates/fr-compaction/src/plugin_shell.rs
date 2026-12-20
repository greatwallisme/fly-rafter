//! The C-ABI dylib plugin shell (PRD 4.5): fr-compaction's artifact
//! surface over the dougong dynamic channel.
//!
//! Kernel-family edge: this module (and the [`HostLink`] wrapper) are
//! the only `dougong-abi` consumers; the rest of the crate stays a plain
//! rlib.
//!
//! The shell provides the `'compaction'` service: the compact-now arm
//! (the dsh `compactNow` / `/compact` behavior face) and the two spill
//! callback endpoints, plus the describe echo. The compact-now job runs
//! inside the caller's frame over the agent service's remote maintenance
//! window (the dsh `runMaintenance` admission split across the
//! BEGIN/POLL/END faces; the Q2=2 cancellation ruling): a `require`
//! frame re-entering the loop's own job callback would deterministically
//! refuse (`STATUS_REENTRANCY`), and a push-style abort would arrive
//! only after the job finished.
//!
//! The four automatic-compaction listeners mount as kernel listeners
//! (the dsh `ctx.on` faces; the 2026-11-02 ruling: each plugin
//! self-registers, the loop stays lean). Both waterfall listeners pass
//! through the CPS protocol: the dsh pre-step listener always calls
//! `next()` after its work, and the request-error listener either rules
//! `{kind: 'retry'}` (a short-circuit chain value) or defers like the
//! rest of the chain.
//!
//! The `auto` config gate mirrors the dsh registration gate: the kernel
//! delivers declared events unconditionally, so the handlers consult
//! the resolved flag where the dsh plugin would not have registered.
//!
//! The summary-error recovery hook dispatches `compaction/summary-error`
//! through the plugin-owned relay thread: an on-event (or call) foreign
//! entry may not originate a dispatch (deterministic
//! `STATUS_REENTRANCY`), so the recovery wait blocks on the relay's
//! reply while the dispatch runs on the relay's clean stack.
//!
//! Thread discipline: the relay and the startup sweep are the only
//! plugin-owned threads; `teardown` joins them before returning (vtable
//! calls after `teardown` are documented undefined behavior).

use std::collections::{HashMap, HashSet};
use std::sync::Mutex;
use std::sync::mpsc;

use dougong_abi::{
    ABI_VERSION, MODE_WATERFALL, PluginExports, STATUS_CAPACITY, STATUS_DEFERRED, STATUS_FAILED,
    STATUS_OK, write_out,
};
use fr_llm::error::{CONTEXT_WINDOW_EXCEEDED_CODE, IMAGE_OFFLOAD_REQUIRED_CODE};
use fr_llm::generation::{
    AbortRequest, BeginReply, BeginRequest, DrainReply, DrainRequest, WireGenerateOptions,
    WireModelInfo,
};
use serde::Deserialize;
use serde_json::Value;

use crate::config::{ResolvedConfig, resolve_config, resolve_target_policy};
use crate::engine::{
    EngineDeps, EngineError, ModelCapacity, compact_if_needed, compact_now, conversation_target,
    routed_target,
};
use crate::llm_face::{
    SummarizeStream, SummarizeTarget, resolve_summarization_target, summarize_with_llm,
};
use crate::meter::SurfaceMeasurement;
use crate::region::{CompactionError, MeterView, RegionDeps, SessionView};
use crate::session_view::RemoteSessionView;
use crate::spill::SaveTextSpill;
use crate::spill_cleanup::{gather_sweep_roots, sweep_spill_roots};
use crate::spill_local::LocalSpillStore;
use crate::spill_policy::{ImagePrice, SpillSeams, bound as spill_bound, is_image};
use crate::summarizer::{CompactionFailure, SummarizationInput, SummaryResult};
use crate::types::{ManualCompactionError, ManualCompactionErrorCode};

/// The dylib artifact's plugin name.
pub const PLUGIN_NAME: &str = "fr-compaction";

/// The provided service name and its selectors (the shared protocol
/// table; the compact-now arm lands with the 17h batch).
pub use fr_wire::services::compaction::{METHOD_COMPACT_NOW, METHOD_DESCRIBE, SERVICE_NAME};

/// The listened event ids the descriptor's listen map binds.
pub const EV_PRE_STEP: u32 = 1;
/// The listened event ids the descriptor's listen map binds.
pub const EV_STATUS: u32 = 2;
/// The listened event ids the descriptor's listen map binds.
pub const EV_SESSION_EVENT: u32 = 3;
/// The listened event ids the descriptor's listen map binds.
pub const EV_REQUEST_ERROR: u32 = 4;
/// The session lifecycle's terminal edge (the per-session table
/// reclamation; the dsh reference's `WeakMap` dies with the session
/// object).
pub const EV_DISPOSED: u32 = 5;

/// The descriptor the loader consumes: provides the `'compaction'` and
/// `'spill-store'` services (the fr-sandbox two-service precedent), injects
/// the consumed services (plus the `tools` face the spill endpoints
/// register into; the attachments and fs reads stay soft — the dsh
/// `ctx.get` absence arms), and listens for the four automatic-compaction
/// events. The version is sourced from crate metadata so it cannot drift
/// from the artifact.
const DESCRIPTOR: &[u8] = concat!(
    "{\"name\":\"fr-compaction\",\"version\":\"",
    env!("CARGO_PKG_VERSION"),
    "\",\"provide\":[\"compaction\",\"spill-store\"],\"inject\":[\"llm\",",
    "\"token-meter\",\"session-persistence\",\"agent\",\"tools\"],",
    "\"listen\":{\"agent/pre-step\":1,\"agent/status\":2,\"session/event-assistant\":3,",
    "\"agent/request-error\":4,\"session/disposed\":5}}"
)
.as_bytes();

/// The consumer-side wire mirror of the `agent/pre-step` payload (the
/// dsh payload injects the agent; the wire names the session).
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct PreStepMirror {
    session_id: String,
}

/// The consumer-side wire mirror of the `agent/status` payload.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct StatusMirror {
    session_id: String,
    status: String,
}

/// The consumer-side wire mirror of the `session/event` payload: the
/// listener reads the event type only (the overflow bookkeeping arm).
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct SessionEventMirror {
    session_id: String,
    event: EventKindMirror,
}

/// Only the event type is needed by this listener; the rest of the event
/// (assistant messages can be hundreds of KiB) is skipped without allocating
/// a `Value` tree.
#[derive(Deserialize)]
struct EventKindMirror {
    #[serde(rename = "type", default)]
    kind: Option<String>,
}

/// The consumer-side wire mirror of the `session/disposed` payload: the
/// terminal edge names the session only.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct DisposedMirror {
    session_id: String,
}

/// The consumer-side wire mirror of the `agent/request-error` payload's
/// failure facts (the overflow arm reads the code; the image-offload
/// arm reads the offload count).
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct RequestErrorMirror {
    session_id: String,
    failure: FailureMirror,
}

/// The decoded failure facts the request-error arms consume.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct FailureMirror {
    #[serde(default)]
    code: Option<String>,
    /// With code `IMAGE_OFFLOAD_REQUIRED`: how many more of the oldest
    /// retained occurrences the route needs offloaded.
    #[serde(default)]
    offload_images: Option<u64>,
}

/// The `compaction/summary-error` wire payload (the dsh
/// `{session, sourceEventSeqs, error, signal?}` shape; the signal has no
/// wire form — the recovery consumer's own cancellation rides its
/// caller).
#[derive(serde::Serialize)]
#[serde(rename_all = "camelCase")]
struct SummaryErrorEvent<'a> {
    session_id: &'a str,
    source_event_seqs: Vec<u64>,
    error: FailureFacts<'a>,
}

/// The error facts the summary-error payload carries (the dsh thrown
/// `LlmError`: message, code, and the full provider failure when one
/// applies — the image-offload consumer reads `offloadImages` off it).
#[derive(serde::Serialize)]
struct FailureFacts<'a> {
    message: &'a str,
    code: Option<&'a str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    failure: Option<&'a fr_wire::Failure>,
}

/// The typed outbound seam (the batch-2a per-crate link judgment): one
/// copied vtable, callable from any plugin thread until `teardown`
/// returns.
#[derive(Debug, Clone, Copy)]
pub struct HostLink {
    host: dougong_abi::HostExports,
}

// SAFETY: the ABI vtable contract states every entry is callable from
// any plugin thread, concurrently, with host-side panic containment; the
// copy stays valid until this activation's `teardown` returns and the
// shell joins every thread holding a copy before then.
unsafe impl Send for HostLink {}
// SAFETY: sharing one copy across threads only ever issues concurrent
// vtable calls, which the same contract explicitly allows.
unsafe impl Sync for HostLink {}

impl HostLink {
    /// Wraps a vtable copied at `setup`.
    #[must_use]
    pub const fn new(host: dougong_abi::HostExports) -> Self {
        Self { host }
    }

    /// Grants `target`'s provider the right to require `granted` (D31;
    /// the callback-endpoint authorization the spill registration uses).
    ///
    /// # Errors
    ///
    /// The host refusal status.
    pub fn grant(&self, target: &str, granted: &str) -> Result<(), String> {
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

    /// Performs one synchronous, blocking cross-plugin service call
    /// (the growable caller-owned buffer protocol).
    ///
    /// # Errors
    ///
    /// Returns the host status plus any JSON detail on a non-OK terminal
    /// status.
    pub fn require(&self, service: &str, method: u32, payload: &[u8]) -> Result<Vec<u8>, String> {
        self.require_with_initial(service, method, payload, INITIAL_REPLY_CAPACITY)
    }

    /// The require leg over an explicit initial capacity. Since dougong
    /// 0.7.3 a `STATUS_CAPACITY` retry is served from the deferred reply
    /// (the kernel no longer re-runs a mutating method); the explicit
    /// initial remains an optimization for known-large replies — the
    /// append face sizes from its request length.
    ///
    /// # Errors
    ///
    /// Returns the host status plus any JSON detail on a non-OK terminal
    /// status.
    pub fn require_with_initial(
        &self,
        service: &str,
        method: u32,
        payload: &[u8],
        initial_capacity: usize,
    ) -> Result<Vec<u8>, String> {
        let mut cap = initial_capacity.max(INITIAL_REPLY_CAPACITY);
        loop {
            let mut buf = vec![0_u8; cap];
            let mut len = 0_usize;
            // SAFETY: the copied vtable is live until this activation's
            // `teardown` returns; every holder (the shell entries and the
            // relay thread) is joined before then.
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
            buf.truncate(len);
            if status == STATUS_OK {
                return Ok(buf);
            }
            if status == STATUS_CAPACITY {
                if cap >= fr_wire::outbound::MAX_REPLY_CAPACITY {
                    return Err(format!(
                        "outbound require failed with host status {status}: \
                         reply still exceeds {} bytes",
                        fr_wire::outbound::MAX_REPLY_CAPACITY
                    ));
                }
                cap = cap.saturating_mul(2);
                continue;
            }
            return Err(format!(
                "outbound require failed with host status {status}: {}",
                String::from_utf8_lossy(&buf)
            ));
        }
    }

    /// Performs one synchronous five-mode kernel dispatch and returns
    /// the settled chain value (the identity continuation when the chain
    /// stayed untouched).
    ///
    /// # Errors
    ///
    /// Returns the host status plus the JSON detail triple on a listener
    /// failure.
    pub fn dispatch(&self, event: &str, mode: u32, payload: &[u8]) -> Result<Vec<u8>, String> {
        let mut cap = fr_wire::outbound::INITIAL_REPLY_CAPACITY;
        loop {
            let mut buf = vec![0_u8; cap];
            let mut len = 0_usize;
            // SAFETY: same vtable lifetime and thread discipline as
            // `require`.
            let status = unsafe {
                (self.host.dispatch)(
                    self.host.host_handle,
                    event.as_ptr(),
                    event.len(),
                    mode,
                    payload.as_ptr(),
                    payload.len(),
                    buf.as_mut_ptr(),
                    buf.len(),
                    &raw mut len,
                )
            };
            buf.truncate(len);
            if status == STATUS_OK {
                return Ok(buf);
            }
            if status == STATUS_CAPACITY {
                if cap >= fr_wire::outbound::MAX_REPLY_CAPACITY {
                    return Err(format!(
                        "outbound dispatch failed with host status {status}: \
                         reply still exceeds {} bytes",
                        fr_wire::outbound::MAX_REPLY_CAPACITY
                    ));
                }
                cap = cap.saturating_mul(2);
                continue;
            }
            return Err(format!(
                "outbound dispatch failed with host status {status}: {}",
                String::from_utf8_lossy(&buf)
            ));
        }
    }
}

/// The default first-pass reply capacity for idempotent reads.
const INITIAL_REPLY_CAPACITY: usize = 4096;

/// One relay job: the dispatch the foreign entry cannot originate
/// itself, answered on the one-shot reply channel.
struct RelayJob {
    event: String,
    mode: u32,
    payload: Vec<u8>,
    reply: mpsc::Sender<Result<Vec<u8>, String>>,
}

/// The plugin-owned dispatch relay: the B6 ruling made concrete. Foreign
/// entries park a job on the channel; the relay thread (a clean
/// plugin-owned stack) originates the dispatch and answers with the
/// settled chain value.
struct Relay {
    tx: mpsc::Sender<RelayJob>,
    handle: Option<std::thread::JoinHandle<()>>,
}

impl Relay {
    /// Spawns the relay thread over the copied link.
    #[must_use]
    fn spawn(link: HostLink) -> Self {
        let (tx, rx) = mpsc::channel::<RelayJob>();
        let handle = std::thread::spawn(move || {
            while let Ok(job) = rx.recv() {
                let outcome = link.dispatch(&job.event, job.mode, &job.payload);
                let _ = job.reply.send(outcome);
            }
        });
        Self {
            tx,
            handle: Some(handle),
        }
    }

    /// Dispatches one event through the relay and waits for the settled
    /// chain value.
    ///
    /// # Errors
    ///
    /// Returns the host rejection verbatim (or the relay's own
    /// disconnect, which cannot happen before `teardown` joins).
    fn dispatch(&self, event: &str, mode: u32, payload: &[u8]) -> Result<Vec<u8>, String> {
        let (reply_tx, reply_rx) = mpsc::channel();
        self.tx
            .send(RelayJob {
                event: event.to_owned(),
                mode,
                payload: payload.to_vec(),
                reply: reply_tx,
            })
            .map_err(|error| format!("compaction dispatch relay is not running: {error}"))?;
        reply_rx
            .recv()
            .map_err(|error| format!("compaction dispatch relay dropped the job: {error}"))?
    }

    /// Joins the relay thread (the sender drops here, so the loop
    /// observes the disconnect and exits).
    fn join(&mut self) {
        self.tx = {
            let (tx, _rx) = mpsc::channel();
            tx
        };
        if let Some(handle) = self.handle.take() {
            let _ = handle.join();
        }
    }
}

impl std::fmt::Debug for Relay {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Relay")
            .field("live", &self.handle.is_some())
            .finish_non_exhaustive()
    }
}

/// The activation-scoped shell state. The host serializes every foreign
/// entry per instance, so the bookkeeping sets need no locking; the
/// relay thread touches only the copied link.
pub struct ShellState {
    /// The copied outbound seam the entries and the relay share.
    link: HostLink,
    /// The resolved compaction configuration (the dsh
    /// `BasicCompactionEngine.config`).
    pub config: ResolvedConfig,
    /// The pressure-config targets already warned once (the dsh
    /// `warnedPressureConfigTargets` set).
    warned_pressure_targets: HashSet<String>,
    /// The overflow retry counters per session (the dsh
    /// `overflowRetries` map; the dsh `WeakMap` dies with the session
    /// object, the fr map lives for the process — the 17f备案 deviation).
    overflow_retries: HashMap<String, u32>,
    /// The sessions whose latest failure was a context overflow (the dsh
    /// `overflowAgents` map keyed by session id).
    overflow_sessions: HashSet<String>,
    /// The dispatch relay (the B6 ruling's plugin-owned thread).
    relay: Relay,
    /// The local spill backend (the dsh `spill-local` plugin folded into
    /// the one crate; the spill endpoints read it in-process — a
    /// self-instance require is the deterministic reentrancy refusal).
    spill: LocalSpillStore,
    /// The startup sweep thread (the dsh activation effect; joined at
    /// teardown). `None` when cleanup is disabled (`0` days).
    sweep: Option<std::thread::JoinHandle<()>>,
    /// The spill conversations awaiting their exit legs, keyed by the
    /// arm and the continue token (the enter facts the compose step
    /// reads). The key carries the arm because fr-tools numbers its
    /// listeners independently: each registered endpoint starts its
    /// token counter at 1, so the same token is normally in flight on
    /// both arms and a token-only key would make one arm's exit consume
    /// the other arm's facts.
    pending_spill: Mutex<HashMap<(SpillArm, u64), SpillEnterFacts>>,
}

/// The enter-leg facts one spill conversation composes against (the dsh
/// listener closure's captured `exec` and `result`).
#[derive(Debug, Clone)]
struct SpillEnterFacts {
    /// The finished call's session owner (`agent`).
    agent: Option<String>,
    /// The tool name as requested.
    name: String,
    /// The model-issued call identity.
    call_id: String,
    /// Token of the enclosing transport execution, when nested.
    parent: Option<serde_json::Value>,
    /// Whether the dispatch-stage result failed.
    is_error: bool,
    /// The dispatch-stage result content (the `decision.content ??
    /// result.content` fallback).
    content: Vec<fr_wire::ContentBlock>,
}

impl std::fmt::Debug for ShellState {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ShellState")
            .field("config", &self.config)
            .field("warned targets", &self.warned_pressure_targets.len())
            .field("overflow sessions", &self.overflow_sessions.len())
            .finish_non_exhaustive()
    }
}

impl ShellState {
    /// The warned-once pressure targets (test-visible introspection of
    /// the dsh `warnedPressureConfigTargets` set; the production field
    /// stays private).
    #[cfg(test)]
    fn warned_pressure_target_count(&self) -> usize {
        self.warned_pressure_targets.len()
    }

    /// Assembles the shell over explicit pieces (the tests drive the
    /// handlers without the loader). The spill backend roots at the
    /// configured root or the per-process private default; the startup
    /// sweep launches off-thread (the dsh activation effect: service
    /// availability is never delayed) when cleanup is enabled.
    ///
    /// # Panics
    ///
    /// Panics when the sweep thread cannot spawn (thread-exhaustion is
    /// an activation-host failure, not a policy state).
    #[must_use]
    pub fn assembled(link: HostLink, config: ResolvedConfig) -> Self {
        let spill = config
            .spill_root
            .as_ref()
            .map_or_else(LocalSpillStore::private, |root| {
                LocalSpillStore::rooted(std::path::PathBuf::from(root))
            });
        let sweep = (config.spill_cleanup_period_days > 0).then(|| {
            let root = spill.root().to_path_buf();
            let days = config.spill_cleanup_period_days;
            std::thread::Builder::new()
                .name("spill-sweep".to_owned())
                .spawn(move || run_startup_sweep(&root, days))
                .expect("spill sweep thread spawns")
        });
        Self {
            link,
            config,
            warned_pressure_targets: HashSet::new(),
            overflow_retries: HashMap::new(),
            overflow_sessions: HashSet::new(),
            relay: Relay::spawn(link),
            spill,
            sweep,
            pending_spill: Mutex::new(HashMap::new()),
        }
    }

    /// Joins the relay thread (the teardown discipline).
    pub fn join_relay(&mut self) {
        self.relay.join();
    }

    /// Joins every plugin-owned thread (the teardown discipline).
    pub fn join_threads(&mut self) {
        self.relay.join();
        if let Some(sweep) = self.sweep.take() {
            let _joined = sweep.join();
        }
    }

    /// Grants the `builtin-tools` face access to the `spill-store` service.
    ///
    /// `fr-tools-builtin` cannot declare `spill-store` in its descriptor
    /// inject: that would close the cycle `builtin-tools -> compaction ->
    /// agent -> skills/builtin-tools`. The D31 grant keeps the edge one-way
    /// and authorizes the capped-search spill save path.
    ///
    /// # Errors
    ///
    /// Returns the grant transport refusal.
    pub fn grant_spill_store(&self) -> Result<(), String> {
        self.link.grant(
            fr_wire::services::builtin::SERVICE_NAME,
            fr_wire::services::spill_store::SERVICE_NAME,
        )
    }

    /// Wires both spill capabilities into their consumer faces.
    ///
    /// # Errors
    ///
    /// Returns the grant or endpoint-registration refusal.
    pub fn wire_spill_services(&mut self) -> Result<(), String> {
        self.grant_spill_store()?;
        self.register_spill_endpoints()
    }

    /// Registers the spill endpoints into the `tools` decision stages
    /// (the dsh `ctx.on(..., {prepend: true})` pair; the Q101′A
    /// endpoint registration). The grant authorizes the tools face to
    /// call back into the `compaction` service; registration declining
    /// leaves the spill policy inert while the rest of the plugin stays
    /// alive (the dsh unmounted-plugin equivalence). No-op when the
    /// policy is disabled (`max-inline-tokens` omitted).
    ///
    /// # Errors
    ///
    /// The grant or registration transport refusal (the caller decides
    /// between activation abort and the inert degrade).
    pub fn register_spill_endpoints(&mut self) -> Result<(), String> {
        if self.config.spill_max_inline_tokens.is_none() {
            return Ok(());
        }
        self.link.grant("tools", "compaction")?;
        for stage in ["post-execute", "dispatch-log"] {
            let registration = serde_json::json!({
                "stage": stage,
                "endpoint": {
                    "service": "compaction",
                    "method": if stage == "post-execute" {
                        fr_wire::services::compaction::METHOD_SPILL_POST_EXECUTE
                    } else {
                        fr_wire::services::compaction::METHOD_SPILL_DISPATCH_LOG
                    },
                },
            });
            let payload = serde_json::to_vec(&registration)
                .map_err(|error| format!("spill registration encode failed: {error}"))?;
            self.link.require("tools", 1, &payload)?;
        }
        Ok(())
    }

    /// Opens the session view over the wire face (a full read per
    /// handling; compaction is rare and the transaction's appends
    /// reflect locally).
    fn open_session(&self, session_id: &str) -> Result<RemoteSessionView, String> {
        RemoteSessionView::open(&self.link, session_id)
    }
}

/// The open maintenance window facts one compact-now job works under
/// (the dsh `runMaintenance` job's `agentSignal`; the capability token
/// the loop minted at BEGIN).
#[derive(Debug, Clone)]
struct MaintenanceWindow {
    session_id: String,
    token: String,
}

/// The open maintenance window with its close obligation (the dsh
/// `runMaintenance` `finally`): dropping the guard closes the window on
/// the loop face, so a panic inside the transaction or an early return
/// cannot strand the session's idle admission — the loop would then
/// answer every BEGIN with the busy refusal until the process restarts.
///
/// The explicit [`WindowGuard::close`] is the normal path and keeps the
/// close refusal loud (an open window is an fr bug); the `Drop` arm is
/// the unwind path and only reports the refusal to the warn sink.
struct WindowGuard<'a> {
    link: &'a HostLink,
    window: Option<MaintenanceWindow>,
}

impl<'a> WindowGuard<'a> {
    const fn open(link: &'a HostLink, session_id: String, token: String) -> Self {
        Self {
            link,
            window: Some(MaintenanceWindow { session_id, token }),
        }
    }

    /// The window facts the job body polls and hands to the summarizer.
    const fn window(&self) -> &MaintenanceWindow {
        self.window
            .as_ref()
            .expect("the guard owns the window until it closes")
    }

    /// Closes the window and surfaces the loop refusal (the dsh finally's
    /// loud failure).
    ///
    /// # Errors
    ///
    /// The loop's close refusal.
    fn close(mut self) -> Result<(), String> {
        match self.window.take() {
            Some(window) => maintenance_end(self.link, &window.session_id, &window.token),
            None => Ok(()),
        }
    }
}

impl Drop for WindowGuard<'_> {
    fn drop(&mut self) {
        let Some(window) = self.window.take() else {
            return;
        };
        if let Err(error) = maintenance_end(self.link, &window.session_id, &window.token) {
            log_warn_global(&format!(
                "manual compaction maintenance window close failed: {error}"
            ));
        }
    }
}

/// Opens the remote maintenance window (the dsh `runMaintenance`
/// admission): the loop face's refusal is the busy class by construction
/// (a running turn or another open window), so the caller maps every
/// rejection onto the dsh busy error verbatim.
fn maintenance_begin(link: &HostLink, session_id: &str) -> Result<String, String> {
    let request = serde_json::json!({ "sessionId": session_id });
    let reply = link.require(
        fr_wire::services::agent::SERVICE_NAME,
        fr_wire::services::agent::METHOD_MAINTENANCE_BEGIN,
        &serde_json::to_vec(&request).map_err(|error| error.to_string())?,
    )?;
    let reply: Value = serde_json::from_slice(&reply).map_err(|error| error.to_string())?;
    reply
        .get("token")
        .and_then(Value::as_str)
        .map(str::to_owned)
        .ok_or_else(|| "maintenance begin reply is invalid: no token".to_owned())
}

/// Reads the window's abort flag (the dsh `agentSignal.aborted` wire
/// face).
fn maintenance_poll(link: &HostLink, session_id: &str, token: &str) -> Result<bool, String> {
    let request = serde_json::json!({ "sessionId": session_id, "token": token });
    let reply = link.require(
        fr_wire::services::agent::SERVICE_NAME,
        fr_wire::services::agent::METHOD_MAINTENANCE_POLL,
        &serde_json::to_vec(&request).map_err(|error| error.to_string())?,
    )?;
    let reply: Value = serde_json::from_slice(&reply).map_err(|error| error.to_string())?;
    reply
        .get("aborted")
        .and_then(Value::as_bool)
        .ok_or_else(|| "maintenance poll reply is invalid: no aborted flag".to_owned())
}

/// Closes the window (the dsh `finally` admission release; the loop
/// converges idle and replays a latched wake on its own side).
fn maintenance_end(link: &HostLink, session_id: &str, token: &str) -> Result<(), String> {
    let request = serde_json::json!({ "sessionId": session_id, "token": token });
    link.require(
        fr_wire::services::agent::SERVICE_NAME,
        fr_wire::services::agent::METHOD_MAINTENANCE_END,
        &serde_json::to_vec(&request).map_err(|error| error.to_string())?,
    )?;
    Ok(())
}

/// The summarize hook's abort probe (the dsh `AbortSignal.any` leg): an
/// open manual window polls the maintenance face; an automatic compaction
/// polls the agent's queued-cancel marker so Esc/Ctrl+C aborts a long
/// pre-step summary instead of parking the driver until the LLM settles.
struct WindowAbortProbe {
    link: HostLink,
    session_id: String,
    window: Option<MaintenanceWindow>,
}

impl WindowAbortProbe {
    fn poll(&self) -> bool {
        if let Some(window) = &self.window {
            // A poll refusal means the window no longer matches (an fr bug,
            // not a cancellation): the probe stays unraised and the failure
            // surfaces at the window close.
            return maintenance_poll(&self.link, &window.session_id, &window.token)
                .unwrap_or(false);
        }
        let request = serde_json::json!({ "sessionId": self.session_id });
        let Ok(bytes) = serde_json::to_vec(&request) else {
            return false;
        };
        let Ok(reply) = self.link.require(
            fr_wire::services::agent::SERVICE_NAME,
            fr_wire::services::agent::METHOD_STATUS,
            &bytes,
        ) else {
            return false;
        };
        let Ok(value) = serde_json::from_slice::<Value>(&reply) else {
            return false;
        };
        value
            .get("cancelPending")
            .and_then(Value::as_bool)
            .unwrap_or(false)
    }
}

/// The compact-now request mirror (the dsh
/// `compactNow(agent, signal, sourceCommandId?)` wire face: the signal
/// rides the caller's maintenance window, not the payload).
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct CompactNowRequest {
    session_id: String,
    #[serde(default)]
    source_command_id: Option<String>,
}

/// Encodes one classified manual-compaction failure over the wire (the
/// dsh thrown `ManualCompactionError`; the llmError document precedent —
/// the caller parses the document out of the failed-status detail).
fn manual_error_document(error: &ManualCompactionError) -> String {
    serde_json::json!({
        "manualCompactionError": {
            "code": error.code.as_str(),
            "message": error.message(),
        }
    })
    .to_string()
}

/// Serves the compact-now face (the dsh `compactNow`): opens the remote
/// maintenance window, transacts one useful standalone reduction, and
/// closes the window in a `finally` discipline. The classified failures
/// ride the [`manual_error_document`] face; any other diagnostic is a
/// transport failure.
///
/// # Errors
///
/// The busy document on admission refusal, the classified document for
/// the in-transaction manual failures, and the raw diagnostic for
/// unclassified failures. A window-close refusal (an fr bug that would
/// strand the idle admission) is logged to the warn sink instead of
/// replacing the settled compaction answer.
fn serve_compact_now(state: &ShellState, payload: &[u8]) -> Result<Vec<u8>, String> {
    let request: CompactNowRequest = serde_json::from_slice(payload)
        .map_err(|error| format!("compact-now payload is invalid: {error}"))?;
    // The dsh admission: `runMaintenance` refuses synchronously off-idle,
    // and `compactNow` wraps every admission refusal in the busy error
    // verbatim (the loop face's rejection is the busy class by
    // construction; the raw diagnostic lands in the warn sink).
    let token = match maintenance_begin(&state.link, &request.session_id) {
        Ok(token) => token,
        Err(error) => {
            log_warn(
                state,
                &format!("manual compaction admission refused: {error}"),
            );
            return Err(manual_error_document(&ManualCompactionError::new(
                ManualCompactionErrorCode::Busy,
                "manual compaction requires an idle agent with no waking queued work",
            )));
        }
    };
    let window = WindowGuard::open(&state.link, request.session_id.clone(), token.clone());
    // The dsh job's entry `throwIfAborted`: a cancel racing the
    // admission classifies cancelled before any work starts.
    let mut outcome = if maintenance_poll(&state.link, &request.session_id, &token).unwrap_or(false)
    {
        Err(CompactionError::Manual(ManualCompactionError::new(
            ManualCompactionErrorCode::Cancelled,
            "manual compaction was cancelled",
        )))
    } else {
        run_manual_compaction(state, &request, window.window())
    };
    // The dsh catch's arbitration: an agent-side abort classifies
    // cancelled ahead of the raw failure (the poll is the wire face of
    // `agentSignal.aborted`; there is no separate caller signal to
    // disambiguate).
    if outcome.is_err()
        && maintenance_poll(&state.link, &request.session_id, &token).unwrap_or(false)
    {
        outcome = Err(CompactionError::Manual(ManualCompactionError::new(
            ManualCompactionErrorCode::Cancelled,
            "manual compaction was cancelled",
        )));
    }
    // The dsh `finally`: the window closes and the loop converges idle
    // regardless of the outcome. A close refusal is an fr bug that would
    // strand the idle admission, so it is reported loudly to the warn
    // sink — but it is logged, never returned in place of the compaction
    // result: the transaction already committed (or already classified
    // its own failure), and replacing that answer with a close error would
    // hide both the committed summary and the real failure class (P2-6).
    // The guard's `Drop` covers the unwind paths (a panic in the
    // transaction) with the same sink.
    if let Err(error) = window.close() {
        log_warn(
            state,
            &format!(
                "manual compaction maintenance window close failed after the transaction settled: {error}"
            ),
        );
    }
    match outcome {
        Ok(result) => serde_json::to_vec(&serde_json::json!({ "result": result }))
            .map_err(|error| format!("compact-now reply encode failed: {error}")),
        Err(CompactionError::Manual(manual)) => Err(manual_error_document(&manual)),
        Err(CompactionError::Failure(failure)) => Err(failure.message().to_owned()),
    }
}

/// Runs the manual transaction (the dsh `compactNow` job body): one
/// useful standalone reduction over the wire seams — no threshold math,
/// no prune pass, no capacity lookup (the dsh job body's exact seam set:
/// meter, summarize with the window's abort poll, recover).
fn run_manual_compaction(
    state: &ShellState,
    request: &CompactNowRequest,
    window: &MaintenanceWindow,
) -> Result<Option<crate::types::CompactionResult>, CompactionError> {
    let mut view = state
        .open_session(&request.session_id)
        .map_err(|error| CompactionError::Failure(CompactionFailure::Other(error)))?;
    let meter = RemoteMeter {
        link: state.link,
        session_id: request.session_id.clone(),
        include_nodes: true,
    };
    let summarize = SummarizeHook::capture(
        state.link,
        &state.config,
        &view,
        &request.session_id,
        Some(window.clone()),
    );
    let recover = RecoverHook {
        session_id: request.session_id.clone(),
        relay: &state.relay,
    };
    let flush_session = request.session_id.clone();
    let link = state.link;
    let mut deps = RegionDeps {
        meter: &meter,
        summarize: &mut |input| summarize.run(input),
        recover: &mut |failure, seqs, view| recover.run(failure, seqs, view),
    };
    let mut flush = move || {
        let payload = serde_json::json!({ "id": flush_session });
        let reply = link.require(
            fr_wire::services::session_persistence::SERVICE_NAME,
            fr_wire::services::session_persistence::METHOD_SESSION_FLUSH,
            &serde_json::to_vec(&payload).map_err(|error| error.to_string())?,
        )?;
        serde_json::from_slice::<Value>(&reply)
            .map(|_| ())
            .map_err(|error| format!("flush reply decode: {error}"))
    };
    compact_now(
        &mut view,
        &mut deps,
        request.source_command_id.clone(),
        Some(&mut flush),
    )
}

/// Serves one `'compaction'` service method invocation (the pure JSON
/// face so the shell surface stays testable).
///
/// # Errors
///
/// Returns the failure text the host surfaces as `STATUS_FAILED`.
pub fn dispatch(method: u32, payload: &[u8], state: &mut ShellState) -> Result<Vec<u8>, String> {
    match method {
        METHOD_DESCRIBE => Ok(serde_json::to_vec(&serde_json::json!({
            "name": PLUGIN_NAME,
            "service": SERVICE_NAME,
            "abiVersion": ABI_VERSION,
        }))
        .unwrap_or_default()),
        METHOD_COMPACT_NOW => serve_compact_now(state, payload),
        fr_wire::services::compaction::METHOD_SPILL_POST_EXECUTE => {
            serve_spill_endpoint(state, payload, SpillArm::PostExecute)
        }
        fr_wire::services::compaction::METHOD_SPILL_DISPATCH_LOG => {
            serve_spill_endpoint(state, payload, SpillArm::DispatchLog)
        }
        fr_wire::services::spill_store::METHOD_SAVE_TEXT => {
            let save: SaveTextSpill = serde_json::from_slice(payload)
                .map_err(|error| format!("save-text payload is invalid: {error}"))?;
            let reference = crate::spill::SpillStore::save_text(&state.spill, &save)?;
            serde_json::to_vec(&reference)
                .map_err(|error| format!("save-text reply encode failed: {error}"))
        }
        _ => {
            let _ = payload;
            Err(format!("unknown compaction method {method}"))
        }
    }
}

/// The spill endpoint arm a frame belongs to (the Q101′A segment).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
enum SpillArm {
    /// The `tools/post-execute` callback.
    PostExecute,
    /// The `tools/ptc-dispatch-log` callback.
    DispatchLog,
}

/// Serves one spill two-leg frame (the dsh listener bodies): the enter
/// leg always defers (the dsh listener calls `next()` first); the exit
/// leg composes the listener's answer over the downstream decision.
///
/// # Errors
///
/// The malformed-frame refusal (the caller's wire shape, so a decode
/// failure is a tools-shell bug, not listener work).
fn serve_spill_endpoint(
    state: &ShellState,
    payload: &[u8],
    arm: SpillArm,
) -> Result<Vec<u8>, String> {
    let frame: Value = serde_json::from_slice(payload)
        .map_err(|error| format!("spill frame is invalid: {error}"))?;
    match frame.get("leg").and_then(Value::as_str) {
        Some("enter") => {
            let (token, facts) = match arm {
                SpillArm::PostExecute => {
                    let enter: SpillEnterMirror = serde_json::from_value(frame)
                        .map_err(|error| format!("spill enter frame is invalid: {error}"))?;
                    let facts = SpillEnterFacts {
                        agent: enter.call.agent,
                        name: enter.call.name,
                        call_id: enter.call.call_id,
                        parent: enter.call.parent,
                        is_error: enter.result.is_error(),
                        content: enter.result.content(),
                    };
                    (enter.token, facts)
                }
                SpillArm::DispatchLog => {
                    let enter: SpillLogEnterMirror = serde_json::from_value(frame)
                        .map_err(|error| format!("spill enter frame is invalid: {error}"))?;
                    let facts = SpillEnterFacts {
                        agent: enter.dispatch.exec.agent,
                        name: enter.dispatch.name,
                        call_id: enter.dispatch.sub_call_id,
                        parent: enter.dispatch.exec.parent,
                        is_error: enter.dispatch.is_error,
                        content: enter.dispatch.content,
                    };
                    (enter.token, facts)
                }
            };
            state
                .pending_spill
                .lock()
                .expect("pending spill lock")
                .insert((arm, token), facts);
            serde_json::to_vec(&serde_json::json!({ "kind": "delegate" }))
                .map_err(|error| format!("spill reply encode failed: {error}"))
        }
        Some("exit") => match arm {
            SpillArm::PostExecute => serve_spill_post_execute_exit(state, arm, &frame),
            SpillArm::DispatchLog => serve_spill_dispatch_log_exit(state, arm, &frame),
        },
        other => Err(format!("spill frame leg is invalid: {other:?}")),
    }
}

/// The `tools/post-execute` exit leg (the dsh post-execute listener
/// body): the gate skips non-accept decisions, value replacements, and
/// the read tool; the PTC-parent text-only arm rides the dispatch-log
/// path; everything else bounds and composes the replacement.
fn serve_spill_post_execute_exit(
    state: &ShellState,
    arm: SpillArm,
    frame: &Value,
) -> Result<Vec<u8>, String> {
    let exit: SpillExitMirror = serde_json::from_value(frame.clone())
        .map_err(|error| format!("spill exit frame is invalid: {error}"))?;
    let facts = state
        .pending_spill
        .lock()
        .expect("pending spill lock")
        .remove(&(arm, exit.token));
    let Some(facts) = facts else {
        return Err(format!(
            "spill conversation {} has no enter leg (state bug)",
            exit.token
        ));
    };
    let Some(decision) = exit.decision else {
        return Err("spill exit frame lacks decision".to_owned());
    };
    // The dsh gate: `decision.kind !== 'accept' || Object.hasOwn(decision,
    // 'value') || exec.name === 'read'` — the decision passes untouched.
    let untouched = |decision: &Value| -> Result<Vec<u8>, String> {
        serde_json::to_vec(&serde_json::json!({
            "kind": "final",
            "decision": decision,
        }))
        .map_err(|error| format!("spill reply encode failed: {error}"))
    };
    if decision.get("kind").and_then(Value::as_str) != Some("accept")
        || decision.get("value").is_some_and(|value| !value.is_null())
        || facts.name == "read"
    {
        return untouched(&decision);
    }
    let has_images = decision_content(&decision, &facts).iter().any(is_image);
    if facts.parent.is_some() && !has_images {
        // Text-only PTC bindings retain their asynchronous log-only
        // spill path.
        return untouched(&decision);
    }
    let content = decision_content(&decision, &facts);
    let retained = run_spill_bound(
        state,
        facts.agent.as_deref(),
        &content,
        &facts.name,
        &facts.call_id,
        if facts.parent.is_some() {
            "dispatch"
        } else {
            "result"
        },
    );
    let Some(retained) = retained else {
        return untouched(&decision);
    };
    // The PTC outer-result capture: an error-free image dispatch whose
    // replacement lost its images ferries the retained blocks as a
    // ptc-mode context message.
    let ptc_context =
        (facts.parent.is_some() && !facts.is_error && has_images && !retained.iter().any(is_image))
            .then(|| ptc_mode_message(&retained));
    let decision = compose_accept(&decision, &retained, ptc_context);
    serde_json::to_vec(&serde_json::json!({
        "kind": "final",
        "decision": decision,
    }))
    .map_err(|error| format!("spill reply encode failed: {error}"))
}

/// The `tools/ptc-dispatch-log` exit leg (the dsh dispatch-log listener
/// body): the bounded log copy replaces the settled content when the
/// bound reshapes it.
fn serve_spill_dispatch_log_exit(
    state: &ShellState,
    arm: SpillArm,
    frame: &Value,
) -> Result<Vec<u8>, String> {
    let exit: SpillLogExitMirror = serde_json::from_value(frame.clone())
        .map_err(|error| format!("spill exit frame is invalid: {error}"))?;
    let facts = state
        .pending_spill
        .lock()
        .expect("pending spill lock")
        .remove(&(arm, exit.token));
    let Some(facts) = facts else {
        return Err(format!(
            "spill conversation {} has no enter leg (state bug)",
            exit.token
        ));
    };
    let retained = run_spill_bound(
        state,
        facts.agent.as_deref(),
        &exit.content,
        &facts.name,
        &facts.call_id,
        "dispatch",
    );
    let content = retained.unwrap_or(exit.content);
    serde_json::to_vec(&serde_json::json!({
        "kind": "final",
        "content": content,
    }))
    .map_err(|error| format!("spill reply encode failed: {error}"))
}

/// Runs the bound over the shell's seams, rendering the dsh catch-all
/// as the warn-plus-keep-inline outcome.
fn run_spill_bound(
    state: &ShellState,
    session_id: Option<&str>,
    content: &[fr_wire::ContentBlock],
    tool_name: &str,
    call_id: &str,
    label: &str,
) -> Option<Vec<fr_wire::ContentBlock>> {
    let max_tokens = state.config.spill_max_inline_tokens?;
    let seams = WireSpillSeams {
        link: &state.link,
        store: &state.spill,
    };
    match spill_bound(
        &seams, max_tokens, session_id, content, tool_name, call_id, label,
    ) {
        Ok(retained) => retained,
        Err(reason) => {
            spill_warn(&spill_failure_notice(&reason));
            None
        }
    }
}

/// The spill catch-all's warning skeleton (the dsh
/// `ctx.logger.warn(`spill-policy: ${reason}; keeping the inline
/// content`)` face): one composable so the 1:1 wording stays pinned.
fn spill_failure_notice(reason: &str) -> String {
    format!("spill-policy: {reason}; keeping the inline content")
}

/// The decision's content: a content replacement wins over the enter
/// leg's dispatch-stage content (the dsh
/// `decision.content ?? result.content`).
fn decision_content(decision: &Value, facts: &SpillEnterFacts) -> Vec<fr_wire::ContentBlock> {
    let replaced = decision
        .get("content")
        .and_then(Value::as_array)
        .map(|blocks| {
            blocks
                .iter()
                .cloned()
                .map(|block| {
                    serde_json::from_value::<fr_wire::ContentBlock>(block)
                        .unwrap_or_else(|_| crate::spill_policy::text_block(""))
                })
                .collect::<Vec<_>>()
        });
    let Some(replaced) = replaced else {
        return facts.content.clone();
    };
    replaced
}

/// Composes the accept decision over the replacement (the dsh
/// `{kind:'accept', content: retained, ...additionalContexts}` spread).
fn compose_accept(
    decision: &Value,
    retained: &[fr_wire::ContentBlock],
    ptc_context: Option<Value>,
) -> Value {
    let mut composed = serde_json::json!({
        "kind": "accept",
        "content": retained,
    });
    let mut contexts = decision
        .get("additionalContexts")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    if let Some(context) = ptc_context {
        contexts.push(context);
    }
    if !contexts.is_empty() {
        composed["additionalContexts"] = Value::Array(contexts);
    }
    composed
}

/// Builds the ptc-mode context message (the dsh
/// `createUserMessage({content, source: {kind: 'ptc-mode'}})`; the
/// message id mints a fresh uuid v4 like every producer-side id).
fn ptc_mode_message(content: &[fr_wire::ContentBlock]) -> Value {
    serde_json::json!({
        "role": "user",
        "id": uuid::Uuid::new_v4().to_string(),
        "content": content,
        "source": { "kind": "ptc-mode" },
    })
}

/// The consumer-side mirror of the spill enter frame (the fr-tools
/// `PostEnter` wire shape; only the fields the listener composes
/// against ride the mirror).
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct SpillEnterMirror {
    token: u64,
    call: SpillCallMirror,
    result: SpillResultMirror,
}

/// The execution view the spill listener reads (the dsh `exec`:
/// owner, tool name, call identity, and the PTC parent token).
#[derive(Default, Deserialize)]
#[serde(rename_all = "camelCase")]
struct SpillCallMirror {
    #[serde(default)]
    call_id: String,
    #[serde(default)]
    name: String,
    #[serde(default)]
    agent: Option<String>,
    #[serde(default)]
    parent: Option<Value>,
}

/// The consumer-side mirror of the dispatch-log enter frame (the
/// fr-tools `LogEnter` shape; the outer execution plus the sub-dispatch
/// facts the spill bound composes against).
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct SpillLogEnterMirror {
    token: u64,
    dispatch: SpillDispatchMirror,
}

/// The sub-dispatch facts inside the dispatch-log enter frame.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct SpillDispatchMirror {
    #[serde(default)]
    exec: SpillCallMirror,
    #[serde(default)]
    sub_call_id: String,
    #[serde(default)]
    name: String,
    #[serde(default)]
    is_error: bool,
    #[serde(default)]
    content: Vec<fr_wire::ContentBlock>,
}

/// The result view the spill listener reads (the dsh `result`:
/// model-facing content and the failure flag).
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct SpillResultMirror {
    #[serde(default)]
    kind: String,
    #[serde(default)]
    content: Vec<fr_wire::ContentBlock>,
}

impl SpillResultMirror {
    /// Whether the dispatch-stage result failed.
    fn is_error(&self) -> bool {
        self.kind == "failure"
    }

    /// The model-facing content of either outcome.
    fn content(&self) -> Vec<fr_wire::ContentBlock> {
        self.content.clone()
    }
}

/// The consumer-side mirror of the post-execute exit frame (the
/// fr-tools `PostExit` shape; the decision stays a raw wire value the
/// gate reads field-wise).
#[derive(Deserialize)]
struct SpillExitMirror {
    token: u64,
    #[serde(default)]
    decision: Option<Value>,
}

/// The consumer-side mirror of the dispatch-log exit frame (the
/// fr-tools `LogExit` shape).
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct SpillLogExitMirror {
    token: u64,
    #[serde(default)]
    content: Vec<fr_wire::ContentBlock>,
}

/// Handles one `agent/pre-step` crossing (waterfall).
///
/// The dsh listener runs the pressure compaction between its abort
/// check and `next()`, warning once per misconfigured target; the fr
/// handler always defers — the chain value stays the loop's payload.
///
/// # Errors
///
/// Returns the failure text for a malformed payload (the loop's own
/// wire shape, so a decode failure is a loop-shell bug, not listener
/// work).
pub fn handle_pre_step(state: &mut ShellState, payload: &[u8]) -> Result<(), String> {
    let event: PreStepMirror = serde_json::from_slice(payload)
        .map_err(|error| format!("agent/pre-step payload is invalid: {error}"))?;
    if !state.config.auto {
        return Ok(());
    }
    match run_pressure_compaction(state, &event.session_id) {
        Ok(Some(result)) => {
            log_info(
                state,
                &format!(
                    "compaction (step pressure): shadowed {} surface nodes (seqs {}-{}, ~{} tokens)",
                    result.shadowed_seqs.len(),
                    result.shadowed_range.start.get(),
                    result.shadowed_range.end.get(),
                    result.shadowed_token_count,
                ),
            );
        }
        Ok(None) => {}
        Err(error) => match error.target_key() {
            Some(key) => {
                if state.warned_pressure_targets.insert(key.to_owned()) {
                    log_warn(
                        state,
                        &format!(
                            "step compaction failed: {}; continuing the turn",
                            error.message()
                        ),
                    );
                }
            }
            None => log_warn(
                state,
                &format!(
                    "step compaction failed: {}; continuing the turn",
                    error.message()
                ),
            ),
        },
    }
    Ok(())
}

/// Reads one session's latest request-header snapshot through the
/// persistence read face (the lightweight pre-step probe's only view fact).
fn read_request_header(
    link: HostLink,
    session_id: &str,
) -> Result<Option<fr_wire::event::EpochHeader>, String> {
    #[derive(Deserialize)]
    struct Reply {
        header: Option<fr_wire::event::EpochHeader>,
    }
    let payload = serde_json::to_vec(&serde_json::json!({ "id": session_id }))
        .map_err(|error| format!("request header request encode failed: {error}"))?;
    let reply = link.require(
        fr_wire::services::session_persistence::SERVICE_NAME,
        fr_wire::services::session_persistence::METHOD_REQUEST_HEADER,
        &payload,
    )?;
    let reply: Reply = serde_json::from_slice(&reply)
        .map_err(|error| format!("request header decode failed: {error}"))?;
    Ok(reply.header)
}

/// The pre-step pressure probe's view: only the routed request header is
/// read; the incremental meter owns the surface facts. Append is impossible
/// here, so any accidental transaction use fails loud.
struct HeaderOnlyView {
    header: Option<fr_wire::event::EpochHeader>,
}

impl SessionView for HeaderOnlyView {
    fn events(&self) -> &[fr_wire::SessionEvent] {
        &[]
    }

    fn surface_nodes(&self) -> &[fr_wire::SessionSeq] {
        &[]
    }

    fn replace_generation(&self) -> u64 {
        0
    }

    fn request_header(&self) -> Option<&fr_wire::event::EpochHeader> {
        self.header.as_ref()
    }

    fn append(
        &mut self,
        _request: crate::region::AppendRequest<'_>,
    ) -> Result<fr_wire::SessionEvent, String> {
        Err("header-only compaction probe cannot append".to_owned())
    }
}

/// Runs the pressure pipeline over the wire seams (the dsh
/// `compactIfNeeded(agent, 'pressure', signal)` call shape).
fn run_pressure_compaction(
    state: &ShellState,
    session_id: &str,
) -> Result<Option<crate::types::CompactionResult>, Box<EngineError>> {
    let meter = RemoteMeter {
        link: state.link,
        session_id: session_id.to_owned(),
        include_nodes: true,
    };
    let probe_meter = RemoteMeter {
        link: state.link,
        session_id: session_id.to_owned(),
        include_nodes: false,
    };
    // The pressure gate only needs the routed header and the incremental
    // meter measurement; opening (and parsing) the whole durable log on every
    // pre-step would turn a normal turn into an O(session length) scan. Only
    // when the threshold is actually crossed do we materialize the full view
    // for the compaction transaction itself.
    let header = match read_request_header(state.link, session_id) {
        Ok(header) => header,
        // `/clear` and session switching dispose the old session while a
        // turn's pre-step may still be winding down. A late probe must skip
        // quietly instead of reporting a failed compaction on a dead id.
        Err(error) if error.contains("is not live in this store") => return Ok(None),
        Err(error) => return Err(Box::new(EngineError::Plain(error))),
    };
    let probe = HeaderOnlyView { header };
    let capacity = CapacityHook { link: state.link };
    let mut capacity_run = |provider: &str, model: &str| capacity.run(provider, model);
    if !crate::engine::pressure_compaction_needed(
        &probe,
        &probe_meter,
        &mut capacity_run,
        &state.config,
    )? {
        return Ok(None);
    }
    let mut view = match state.open_session(session_id) {
        Ok(view) => view,
        Err(error) if error.contains("is not live in this store") => return Ok(None),
        Err(error) => return Err(Box::new(EngineError::Plain(error))),
    };
    let summarize = SummarizeHook::capture(state.link, &state.config, &view, session_id, None);
    let recover = RecoverHook {
        session_id: session_id.to_owned(),
        relay: &state.relay,
    };
    let prune = PruneHook {
        session_id: session_id.to_owned(),
        link: state.link,
        config: state.config.prune,
    };
    let capacity = CapacityHook { link: state.link };
    let mut deps = EngineDeps {
        meter: &meter,
        summarize: &mut |input| summarize.run(input),
        recover: &mut |failure, seqs, view| recover.run(failure, seqs, view),
        model_capacity: &mut |provider, model| capacity.run(provider, model),
        prune: Some(&mut |view| prune.run(view)),
    };
    compact_if_needed(
        &mut view,
        &mut deps,
        &state.config,
        crate::types::CompactionTrigger::Pressure,
    )
}

/// Handles one `agent/status` crossing (emit): an idle flip resets the
/// session's overflow retry sequence (the dsh `overflowRetries.delete`).
///
/// # Errors
///
/// Returns the failure text for a malformed payload.
pub fn handle_status(state: &mut ShellState, payload: &[u8]) -> Result<(), String> {
    let event: StatusMirror = serde_json::from_slice(payload)
        .map_err(|error| format!("agent/status payload is invalid: {error}"))?;
    if event.status == "idle" {
        state.overflow_retries.remove(&event.session_id);
    }
    Ok(())
}

/// Handles one `session/event` crossing (emit): a successful response
/// starts a fresh overflow-recovery sequence even when tool calls
/// continue the turn (the dsh `assistant/message` arm).
///
/// # Errors
///
/// Returns the failure text for a malformed payload.
pub fn handle_session_event(state: &mut ShellState, payload: &[u8]) -> Result<(), String> {
    let event: SessionEventMirror = serde_json::from_slice(payload)
        .map_err(|error| format!("session/event payload is invalid: {error}"))?;
    let event_type = event.event.kind.as_deref().unwrap_or_default();
    if event_type == "assistant/message" && state.overflow_sessions.contains(&event.session_id) {
        state.overflow_retries.remove(&event.session_id);
    }
    Ok(())
}

/// Handles one `session/disposed` crossing: the session's per-session
/// rows leave with it (the dsh `WeakMap` reclamation — `overflowRetries`
/// and `overflowAgents` both die with the session object there).
///
/// # Errors
///
/// Returns the failure text for a malformed payload.
pub fn handle_session_disposed(state: &mut ShellState, payload: &[u8]) -> Result<(), String> {
    let event: DisposedMirror = serde_json::from_slice(payload)
        .map_err(|error| format!("session/disposed payload is invalid: {error}"))?;
    state.overflow_retries.remove(&event.session_id);
    state.overflow_sessions.remove(&event.session_id);
    Ok(())
}

/// Runs the request-error image-offload arm: the durable surface
/// repair (the dsh listener's offload-and-retry ruling).
///
/// The dsh `signal.aborted` short-circuit has no wire face: the loop
/// driver polls its latch before dispatching, and a cancel landing
/// mid-dispatch cannot reach a foreign entry (the 17f documented
/// deviation; the auto path only).
fn run_offload_arm(state: &ShellState, session_id: &str, count: u64) -> Result<bool, String> {
    let mut view = state.open_session(session_id)?;
    let surface = view.surface_nodes().to_vec();
    crate::image_offload::offload_oldest_images(&mut view, &surface, count)
}

/// Handles one `agent/request-error` crossing (waterfall).
///
/// One provider-confirmed context overflow arms the recovery sequence —
/// the pipeline compacts past the threshold and rules `{kind: 'retry'}`
/// when durable surface progress landed, else preserves the original
/// error.
///
/// # Errors
///
/// Returns the failure text for a malformed payload or a pipeline
/// refusal the dsh listener would have propagated (the config
/// resolution throw).
pub fn handle_request_error(state: &mut ShellState, payload: &[u8]) -> Result<bool, String> {
    let event: RequestErrorMirror = serde_json::from_slice(payload)
        .map_err(|error| format!("agent/request-error payload is invalid: {error}"))?;
    // The image-offload arm first (the dsh request-error listener pair;
    // the codes are disjoint so the shared entry dispatches by code).
    if event.failure.code.as_deref() == Some(IMAGE_OFFLOAD_REQUIRED_CODE)
        && let Some(count) = event.failure.offload_images
    {
        return run_offload_arm(state, &event.session_id, count);
    }
    if event.failure.code.as_deref() != Some(CONTEXT_WINDOW_EXCEEDED_CODE) {
        return Ok(false);
    }
    // The dsh listener's `signal.aborted` short-circuit has no wire
    // face: the loop driver polls its latch before dispatching, and a
    // cancel landing mid-dispatch cannot reach a foreign entry (the 17f
    // documented deviation; the auto path only).
    state.overflow_sessions.insert(event.session_id.clone());
    let mut view = state.open_session(&event.session_id)?;
    let Some((provider, model)) = routed_target(&view) else {
        return Ok(false);
    };
    let policy = resolve_target_policy(&state.config, &provider, &model);
    let retries = state
        .overflow_retries
        .get(&event.session_id)
        .copied()
        .unwrap_or(0);
    let retry_budget = u32::try_from(policy.max_overflow_retries.max(0)).unwrap_or(u32::MAX);
    if retries >= retry_budget {
        return Ok(false);
    }

    let meter = RemoteMeter {
        link: state.link,
        session_id: event.session_id.clone(),
        include_nodes: true,
    };
    let generation_before = view.replace_generation();
    let summarize =
        SummarizeHook::capture(state.link, &state.config, &view, &event.session_id, None);
    let recover = RecoverHook {
        session_id: event.session_id.clone(),
        relay: &state.relay,
    };
    let prune = PruneHook {
        session_id: event.session_id.clone(),
        link: state.link,
        config: state.config.prune,
    };
    let capacity = CapacityHook { link: state.link };
    let mut deps = EngineDeps {
        meter: &meter,
        summarize: &mut |input| summarize.run(input),
        recover: &mut |failure, seqs, view| recover.run(failure, seqs, view),
        model_capacity: &mut |provider, model| capacity.run(provider, model),
        prune: Some(&mut |view| prune.run(view)),
    };
    match compact_if_needed(
        &mut view,
        &mut deps,
        &state.config,
        crate::types::CompactionTrigger::ContextOverflow,
    ) {
        Ok(outcome) => {
            if view.replace_generation() <= generation_before {
                return Ok(false);
            }
            if let Some(result) = outcome {
                log_info(
                    state,
                    &format!(
                        "compaction (context overflow recovery): shadowed {} surface nodes \
                     (seqs {}-{}, ~{} tokens)",
                        result.shadowed_seqs.len(),
                        result.shadowed_range.start.get(),
                        result.shadowed_range.end.get(),
                        result.shadowed_token_count,
                    ),
                );
            }
            state.overflow_retries.insert(event.session_id, retries + 1);
            Ok(true)
        }
        Err(error) => {
            // A model-free prune can land before later summary work
            // fails; that durable reduction is sufficient retry proof
            // (the dsh comment's discipline — the 17g prune arm rides
            // the same generation check).
            if view.replace_generation() > generation_before {
                log_warn(
                    state,
                    &format!(
                        "context-overflow compaction failed after durable surface progress: {}; \
                     retrying from the replacement surface",
                        error.message()
                    ),
                );
                state.overflow_retries.insert(event.session_id, retries + 1);
                return Ok(true);
            }
            log_warn(
                state,
                &format!(
                    "context-overflow compaction failed: {}; preserving the original request error",
                    error.message()
                ),
            );
            Ok(false)
        }
    }
}

/// The summarizer hook (the dsh `summarize` override): the policy and
/// call targets, tool history, and the session id resolve at handler
/// entry — the dsh hook reads the live session, and the transaction
/// writes no tool-affecting event before summarization, so the captured
/// facts are identical values (the 17f frozen-facts judgment).
struct SummarizeHook {
    link: HostLink,
    /// The captured target facts; a capture failure surfaces exactly
    /// where a summarize-time failure would (the dsh hook throws inside
    /// the transaction, so the failed close leaves the paired end event
    /// — the frozen-facts capture preserves that trace).
    facts: Result<HookTargetFacts, CompactionFailure>,
    /// The maintenance window the manual arm runs under (`None` on the
    /// automatic paths): the abort poll polls it between drains.
    window: Option<MaintenanceWindow>,
}

/// The captured target facts one summarize hook carries.
struct HookTargetFacts {
    provider: String,
    model: String,
    max_tokens: i64,
    tool_history: Option<fr_wire::ToolHistory>,
    session_id: String,
}

impl SummarizeHook {
    /// Captures the hook's facts from the refreshed view (the dsh live
    /// reads: the policy for the conversation target, then the call
    /// target through the policy's summarization pair).
    fn capture(
        link: HostLink,
        config: &ResolvedConfig,
        view: &dyn SessionView,
        session_id: &str,
        window: Option<MaintenanceWindow>,
    ) -> Self {
        let agent = agent_route(&link, session_id).map_err(|error| {
            CompactionFailure::Other(format!("agent route lookup failed: {error}"))
        });
        let facts = agent.and_then(|agent| {
            let policy = conversation_target(
                view,
                agent
                    .as_ref()
                    .map(|route| (route.0.as_str(), route.1.as_str())),
            )
            .map(|(p, m)| resolve_target_policy(config, &p, &m));
            let (configured_provider, configured_model, max_tokens) = policy.as_ref().map_or_else(
                || {
                    (
                        config.summarization_provider.clone(),
                        config.summarization_model.clone(),
                        config.max_tokens,
                    )
                },
                |policy| {
                    (
                        policy.summarization_provider.clone(),
                        policy.summarization_model.clone(),
                        policy.max_tokens,
                    )
                },
            );
            let routed = view
                .request_header()
                .filter(|header| {
                    !header.config.provider.is_empty() && !header.config.model.is_empty()
                })
                .map(|header| (header.config.provider.clone(), header.config.model.clone()));
            let target = resolve_summarization_target(
                &configured_provider,
                &configured_model,
                routed.as_ref().map(|(p, _)| p.as_str()),
                routed.as_ref().map(|(_, m)| m.as_str()),
                agent.as_ref().map(|(p, _)| p.as_str()),
                agent.as_ref().map(|(_, m)| m.as_str()),
            )
            .map_err(CompactionFailure::Other)?;
            let mut projection = fr_session::ToolHistoryProjection::default();
            for event in view.events() {
                projection.apply(event);
            }
            Ok(HookTargetFacts {
                provider: target.provider,
                model: target.model,
                max_tokens,
                tool_history: Some(projection.snapshot()),
                session_id: session_id.to_owned(),
            })
        });
        Self {
            link,
            facts,
            window,
        }
    }

    fn run(&self, input: &SummarizationInput) -> Result<SummaryResult, CompactionFailure> {
        let facts = match &self.facts {
            Ok(facts) => facts,
            Err(failure) => return Err(failure.clone()),
        };
        let mut stream = LlmStream { link: self.link };
        // The maintenance window's abort poll rides the token the
        // compact-now arm captured; the automatic paths have no window
        // and never abort mid-summarization.
        // The large-Err face boxes internally; the region seam keeps the
        // 17e-established plain failure type.
        let probe = WindowAbortProbe {
            link: self.link,
            session_id: facts.session_id.clone(),
            window: self.window.clone(),
        };
        summarize_with_llm(
            &mut stream,
            &SummarizeTarget {
                provider: facts.provider.clone(),
                model: facts.model.clone(),
            },
            facts.max_tokens,
            input,
            &facts.session_id,
            facts.tool_history.clone(),
            &mut || probe.poll(),
        )
        .map_err(|error| *error)
    }
}

/// Reads the declared agent route (the dsh `agent.options` fallback; the
/// query face's additive route fields).
fn agent_route(link: &HostLink, session_id: &str) -> Result<Option<(String, String)>, String> {
    let request = serde_json::json!({ "sessionId": session_id });
    let reply = link.require(
        fr_wire::services::agent::SERVICE_NAME,
        fr_wire::services::agent::METHOD_STATUS,
        &serde_json::to_vec(&request).map_err(|error| error.to_string())?,
    )?;
    let reply: Value = serde_json::from_slice(&reply).map_err(|error| error.to_string())?;
    let provider = reply.get("provider").and_then(Value::as_str);
    let model = reply.get("model").and_then(Value::as_str);
    Ok(provider
        .zip(model)
        .map(|(p, m)| (p.to_owned(), m.to_owned())))
}

/// The summary-error recovery hook (the dsh `regionDependencies.recover`):
/// dispatches the waterfall through the relay and decodes the chain
/// value — the identity continuation means no listener answered
/// (recover `false`), a short-circuiting listener's value decodes as the
/// recovery ruling.
struct RecoverHook<'relay> {
    session_id: String,
    relay: &'relay Relay,
}

impl RecoverHook<'_> {
    fn run(
        &self,
        failure: &CompactionFailure,
        seqs: &[fr_wire::SessionSeq],
        view: &mut dyn crate::region::SessionView,
    ) -> bool {
        // The in-process image-offload consumer (the dsh summary-error
        // listener): the built-in answers before any external dispatch
        // (the dsh waterfall's registration order), and a kernel
        // round-trip to self mid-entry is deterministically refused by
        // the per-instance lock (the D-V3-3 wait graph), so the
        // built-in arm runs here against the transaction's own view.
        if let CompactionFailure::Llm {
            code: Some(code),
            failure: Some(provider_failure),
            ..
        } = failure
            && code == IMAGE_OFFLOAD_REQUIRED_CODE
            && let Some(count) = provider_failure.offload_images
        {
            match crate::image_offload::offload_oldest_images(view, seqs, count) {
                Ok(true) => return true,
                Ok(false) => {}
                Err(error) => {
                    log_warn_global(&format!("compaction summary-error offload failed: {error}"));
                    return false;
                }
            }
        }
        let error = FailureFacts {
            message: failure.message(),
            code: match failure {
                CompactionFailure::Llm { code, .. } => code.as_deref(),
                _ => None,
            },
            failure: match failure {
                CompactionFailure::Llm { failure, .. } => failure.as_deref(),
                _ => None,
            },
        };
        let payload = SummaryErrorEvent {
            session_id: &self.session_id,
            source_event_seqs: seqs.iter().map(|seq| seq.get()).collect(),
            error,
        };
        let bytes = match serde_json::to_vec(&payload) {
            Ok(bytes) => bytes,
            Err(error) => {
                log_warn_global(&format!(
                    "compaction summary-error payload encode failed: {error}"
                ));
                return false;
            }
        };
        let reply = self
            .relay
            .dispatch(
                fr_wire::services::events::EVENT_SUMMARY_ERROR,
                MODE_WATERFALL,
                &bytes,
            )
            .unwrap_or_else(|error| {
                log_warn_global(&format!(
                    "compaction summary-error dispatch failed: {error}"
                ));
                bytes.clone()
            });
        if reply == bytes {
            return false;
        }
        let value: Value = match serde_json::from_slice(&reply) {
            Ok(value) => value,
            Err(_) => return false,
        };
        // The dsh `if (await recover(...))` truthiness: a JSON true (or
        // any truthy scalar the listener returns) rules recovery.
        match value {
            Value::Bool(flag) => flag,
            Value::Null | Value::Object(_) | Value::Array(_) => false,
            Value::Number(number) => number.as_f64().is_some_and(|value| value != 0.0),
            Value::String(text) => !text.is_empty(),
        }
    }
}

/// The capacity hook (the dsh `ctx.llm.resolveModelInfo` projection).
struct CapacityHook {
    link: HostLink,
}

/// The prune hook (the dsh `ctx.get('toolResultPruner')` face): the
/// one-crate pruner over the wire-backed view and meter. The dsh
/// soft-get's absent arm stays expressible at the engine seam; the
/// one-crate assembly always provides it.
struct PruneHook {
    session_id: String,
    link: HostLink,
    config: crate::pruner::PruneConfig,
}

impl PruneHook {
    fn run(
        &self,
        view: &mut dyn crate::region::SessionView,
    ) -> Result<crate::pruner::PruneResult, String> {
        let meter = RemoteMeter {
            link: self.link,
            session_id: self.session_id.clone(),
            include_nodes: true,
        };
        crate::pruner::prune_session(view, &meter, &self.config)
    }
}

impl CapacityHook {
    fn run(&self, provider: &str, model: &str) -> Result<ModelCapacity, String> {
        let request = serde_json::json!({ "provider": provider, "model": model });
        let reply = self.link.require(
            fr_wire::services::llm::SERVICE_NAME,
            fr_wire::services::llm::METHOD_RESOLVE_MODEL_INFO,
            &serde_json::to_vec(&request).map_err(|error| error.to_string())?,
        )?;
        let info: WireModelInfo = serde_json::from_slice(&reply)
            .map_err(|error| format!("model info decode: {error}"))?;
        Ok(ModelCapacity {
            context_window: info
                .context
                .as_ref()
                .and_then(|context| i64::try_from(context.context_window).ok()),
            default_max_tokens: info.default_max_tokens,
        })
    }
}

/// The LLM stream face over the `'llm'` service (the dsh
/// `ctx.llm.stream` pull trio).
struct LlmStream {
    link: HostLink,
}

impl SummarizeStream for LlmStream {
    fn resolve_model_info(
        &mut self,
        provider: &str,
        model: &str,
    ) -> Result<fr_llm::generation::WireModelInfo, String> {
        let request = serde_json::json!({ "provider": provider, "model": model });
        let reply = self.link.require(
            fr_wire::services::llm::SERVICE_NAME,
            fr_wire::services::llm::METHOD_RESOLVE_MODEL_INFO,
            &serde_json::to_vec(&request).map_err(|error| error.to_string())?,
        )?;
        serde_json::from_slice(&reply).map_err(|error| format!("model info decode: {error}"))
    }

    fn begin(&mut self, request: WireGenerateOptions) -> Result<String, String> {
        let request = BeginRequest {
            request,
            prepared_id: None,
        };
        let reply = self.link.require(
            fr_wire::services::llm::SERVICE_NAME,
            fr_wire::services::llm::METHOD_BEGIN,
            &serde_json::to_vec(&request).map_err(|error| error.to_string())?,
        )?;
        let reply: BeginReply = serde_json::from_slice(&reply)
            .map_err(|error| format!("begin reply decode: {error}"))?;
        Ok(reply.generation_id)
    }

    fn drain(&mut self, generation: &str) -> Result<DrainReply, String> {
        let request = DrainRequest {
            generation_id: generation.to_owned(),
        };
        let reply = self.link.require(
            fr_wire::services::llm::SERVICE_NAME,
            fr_wire::services::llm::METHOD_DRAIN,
            &serde_json::to_vec(&request).map_err(|error| error.to_string())?,
        )?;
        serde_json::from_slice(&reply).map_err(|error| format!("drain reply decode: {error}"))
    }

    fn abort(&mut self, generation: &str) -> Result<(), String> {
        let request = AbortRequest {
            generation_id: generation.to_owned(),
        };
        self.link.require(
            fr_wire::services::llm::SERVICE_NAME,
            fr_wire::services::llm::METHOD_ABORT,
            &serde_json::to_vec(&request).map_err(|error| error.to_string())?,
        )?;
        Ok(())
    }
}

/// The token-meter face over the `'token-meter'` service (the dsh
/// `ctx.tokenMeter` reads).
struct RemoteMeter {
    link: HostLink,
    session_id: String,
    include_nodes: bool,
}

impl MeterView for RemoteMeter {
    fn measure(&self, session: &dyn SessionView) -> Result<SurfaceMeasurement, String> {
        #[derive(serde::Serialize)]
        #[serde(rename_all = "camelCase")]
        struct MeasureRequest<'a> {
            id: &'a str,
            request_header: Option<&'a fr_wire::event::EpochHeader>,
            include_nodes: bool,
        }
        let request = serde_json::to_vec(&MeasureRequest {
            id: &self.session_id,
            request_header: session.request_header(),
            include_nodes: self.include_nodes,
        })
        .map_err(|error| error.to_string())?;
        let reply = self.link.require(
            fr_wire::services::token_meter::SERVICE_NAME,
            fr_wire::services::token_meter::METHOD_MEASURE,
            &request,
        )?;
        serde_json::from_slice(&reply).map_err(|error| format!("measurement decode: {error}"))
    }

    fn estimate_message(&self, message: &fr_wire::Message) -> u64 {
        let payload = serde_json::to_vec(&serde_json::json!({ "message": message }));
        let Ok(payload) = payload else {
            return 0;
        };
        let reply = self.link.require(
            fr_wire::services::token_meter::SERVICE_NAME,
            fr_wire::services::token_meter::METHOD_ESTIMATE_MESSAGE,
            &payload,
        );
        let Ok(reply) = reply else {
            return 0;
        };
        serde_json::from_slice::<serde_json::Value>(&reply)
            .ok()
            .and_then(|value| value.get("tokens").and_then(Value::as_u64))
            .unwrap_or(0)
    }
}

/// One informational compaction log line (the dsh `ctx.logger.info`).
fn log_info(_state: &ShellState, message: &str) {
    eprintln!("{message}");
}

/// One compaction warning (the dsh `ctx.logger.warn`).
fn log_warn(_state: &ShellState, message: &str) {
    eprintln!("{message}");
}

/// The relay-side warning sink (no shell borrow crosses the thread).
fn log_warn_global(message: &str) {
    eprintln!("{message}");
}

/// The spill warning sink (the dsh `ctx.logger.warn` in the spill
/// catch-all template).
fn spill_warn(message: &str) {
    eprintln!("{message}");
}

/// Runs the one-shot startup sweep (the dsh `runCleanup`): discover the
/// prior default roots plus the active root, sweep at the age cutoff.
/// Best-effort — every filesystem failure lands in the warn sink.
fn run_startup_sweep(root: &std::path::Path, days: u64) {
    const MS_PER_DAY: u64 = 24 * 60 * 60 * 1000;
    let cutoff = now_ms().saturating_sub(days.saturating_mul(MS_PER_DAY));
    let warn = |message: &str| log_warn_global(message);
    let roots = gather_sweep_roots(root, &std::env::temp_dir(), &warn);
    sweep_spill_roots(&roots, signed_cutoff(cutoff), &warn);
}

/// The JS-Number-parity millisecond clock (the dsh `Date.now()`).
#[must_use]
#[expect(
    clippy::cast_possible_truncation,
    reason = "millisecond wall clocks fit the u64 window exactly"
)]
fn now_ms() -> u64 {
    let elapsed = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default();
    elapsed.as_millis() as u64
}

/// The sweep cutoff at the signed width the cleanup walk prices.
#[must_use]
#[expect(
    clippy::cast_possible_wrap,
    reason = "the millisecond cutoff stays far below i64::MAX"
)]
const fn signed_cutoff(cutoff: u64) -> i64 {
    cutoff as i64
}

/// The spill-policy wire seams: the require clients the endpoints read
/// (the dsh `ctx` faces; the attachments and fs reads stay soft — an
/// undeclared or uncommitted provider is the absent arm). The local
/// backend rides the struct (the one-crate fold).
struct WireSpillSeams<'a> {
    link: &'a HostLink,
    store: &'a LocalSpillStore,
}

impl SpillSeams for WireSpillSeams<'_> {
    fn estimate(&self, blocks: &[fr_wire::ContentBlock]) -> Result<u64, String> {
        let payload = serde_json::json!({ "blocks": blocks });
        let bytes = serde_json::to_vec(&payload)
            .map_err(|error| format!("estimate encode failed: {error}"))?;
        let reply = self.link.require(
            fr_wire::services::token_meter::SERVICE_NAME,
            fr_wire::services::token_meter::METHOD_ESTIMATE_CONTENT,
            &bytes,
        )?;
        let parsed: Value = serde_json::from_slice(&reply)
            .map_err(|error| format!("estimate decode failed: {error}"))?;
        parsed
            .get("tokens")
            .and_then(Value::as_u64)
            .ok_or_else(|| "estimate reply lacks tokens".to_owned())
    }

    fn price_images(
        &self,
        provider: &str,
        model: &str,
        images: &[fr_wire::ContentBlock],
    ) -> Result<Vec<ImagePrice>, String> {
        let payload = serde_json::json!({ "provider": provider, "model": model, "images": images });
        let bytes = serde_json::to_vec(&payload)
            .map_err(|error| format!("pricing encode failed: {error}"))?;
        let reply = self.link.require(
            fr_wire::services::llm::SERVICE_NAME,
            fr_wire::services::llm::METHOD_IMAGE_REQUEST_PRICING,
            &bytes,
        )?;
        let parsed: Value = serde_json::from_slice(&reply)
            .map_err(|error| format!("pricing decode failed: {error}"))?;
        let prices = parsed
            .get("prices")
            .ok_or_else(|| "pricing reply lacks prices".to_owned())?;
        if prices.is_null() {
            // A route without declared pricing keeps the estimator (the
            // dsh soft-get `undefined` folds into the same refusal as a
            // missing route).
            return Err(crate::spill_policy::no_image_calculator());
        }
        let prices = prices
            .as_array()
            .ok_or_else(|| "pricing reply is not a list".to_owned())?;
        prices
            .iter()
            .map(|price| {
                Ok(ImagePrice {
                    visual_tokens: price
                        .get("visualTokens")
                        .and_then(Value::as_u64)
                        .ok_or_else(|| "price lacks visualTokens".to_owned())?,
                    text: price
                        .get("text")
                        .and_then(Value::as_str)
                        .ok_or_else(|| "price lacks text".to_owned())?
                        .to_owned(),
                })
            })
            .collect()
    }

    fn image_access(&self, reference: &fr_wire::ImageAttachmentRef) -> Option<String> {
        let payload = serde_json::json!({ "ref": reference });
        let bytes = serde_json::to_vec(&payload).ok()?;
        // The attachments and fs reads stay soft: a refused require is
        // the absent provider (the dsh `ctx.get` undefined pair).
        let reply = self
            .link
            .require(
                fr_wire::services::attachments::SERVICE_NAME,
                fr_wire::services::attachments::METHOD_IMAGE_HOST_PATH,
                &bytes,
            )
            .ok()?;
        let parsed: Value = serde_json::from_slice(&reply).ok()?;
        let host_path = parsed.get("path")?.as_str()?.to_owned();
        let map = serde_json::json!({ "hostPath": host_path });
        let bytes = serde_json::to_vec(&map).ok()?;
        let reply = self
            .link
            .require(
                fr_wire::services::fs::SERVICE_NAME,
                fr_wire::services::fs::METHOD_PROCESS_PATH_FROM_HOST_PATH,
                &bytes,
            )
            .ok()?;
        let parsed: Value = serde_json::from_slice(&reply).ok()?;
        parsed.get("path")?.as_str().map(str::to_owned)
    }

    fn request_header_route(&self, session_id: &str) -> Result<Option<(String, String)>, String> {
        let payload = serde_json::json!({ "id": session_id });
        let bytes = serde_json::to_vec(&payload)
            .map_err(|error| format!("request-header encode failed: {error}"))?;
        let reply = self.link.require(
            fr_wire::services::session_persistence::SERVICE_NAME,
            fr_wire::services::session_persistence::METHOD_REQUEST_HEADER,
            &bytes,
        )?;
        let parsed: Value = serde_json::from_slice(&reply)
            .map_err(|error| format!("request-header decode failed: {error}"))?;
        // The `{header: {config}, reason}` envelope (the session-view
        // precedent); the config carries the routed provider/model.
        let config = parsed.get("header").and_then(|header| header.get("config"));
        Ok(route_of(config))
    }

    fn agent_route(&self, session_id: &str) -> Result<Option<(String, String)>, String> {
        let payload = serde_json::json!({ "sessionId": session_id });
        let bytes = serde_json::to_vec(&payload)
            .map_err(|error| format!("agent status encode failed: {error}"))?;
        let reply = self.link.require(
            fr_wire::services::agent::SERVICE_NAME,
            fr_wire::services::agent::METHOD_STATUS,
            &bytes,
        )?;
        let parsed: Value = serde_json::from_slice(&reply)
            .map_err(|error| format!("agent status decode failed: {error}"))?;
        Ok(route_of(Some(&parsed)))
    }

    fn save_text(&self, save: &SaveTextSpill) -> Result<crate::spill::SpillRef, String> {
        // The one-crate fold: the spill endpoints read the local backend
        // in-process (a self-instance require is the deterministic
        // reentrancy refusal).
        crate::spill::SpillStore::save_text(self.store, save)
    }
}

/// Extracts the provider/model pair from one wire route object.
fn route_of(value: Option<&Value>) -> Option<(String, String)> {
    let value = value?;
    let provider = value.get("provider")?.as_str()?.to_owned();
    let model = value.get("model")?.as_str()?.to_owned();
    Some((provider, model))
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

/// Declares the compaction plugin's durable event types at activation (the
/// dsh `SessionEventMap` merge declares `compaction/start|summary|end|prune`).
/// The session read-path vocabulary gate refuses a stored log carrying an
/// undeclared required event type, so a compaction write that is never
/// declared makes the whole session unreadable (D21). The idempotent ENSURE
/// face tolerates a redundant re-activation declare.
///
/// # Errors
///
/// The declaration transport refusal (the caller aborts activation).
fn declare_events(link: &HostLink) -> Result<(), String> {
    let types = [
        crate::types::event_type::START,
        crate::types::event_type::SUMMARY,
        crate::types::event_type::END,
        crate::types::event_type::PRUNE,
    ];
    let payload = serde_json::to_vec(&serde_json::json!({ "types": types }))
        .map_err(|error| format!("event declaration encode failed: {error}"))?;
    link.require(
        fr_wire::services::session_persistence::SERVICE_NAME,
        fr_wire::services::session_persistence::METHOD_DECLARE_EVENT_TYPES_ENSURE,
        &payload,
    )
    .map(|_| ())
}

unsafe extern "C" fn setup(
    host: *const dougong_abi::HostExports,
    config: *const u8,
    config_len: usize,
) -> *mut std::os::raw::c_void {
    if host.is_null() {
        // Without the vtable the listeners cannot reach any consumed
        // service: fail the activation loudly instead of half-alive.
        return std::ptr::null_mut();
    }
    let config_bytes: &[u8] = if config.is_null() {
        b"null"
    } else {
        // SAFETY: the activation contract keeps `config` readable for
        // this call; absent config arrives as null (the fr-ptc judgment).
        unsafe { std::slice::from_raw_parts(config, config_len) }
    };
    let Ok(config_value) = serde_json::from_slice::<serde_json::Value>(config_bytes) else {
        return std::ptr::null_mut();
    };
    if fr_schema::validate_plugin_config("fr-compaction", &config_value).is_err() {
        return std::ptr::null_mut();
    }
    let Ok(resolved) = resolve_config(&config_value) else {
        // A row the resolver refuses declines activation fail-closed.
        return std::ptr::null_mut();
    };
    // SAFETY: the host exports pointer is valid for the duration of
    // `setup`; the vtable is copied by value (v3 contract).
    let exports = unsafe { *host };
    let link = HostLink::new(exports);
    if let Err(error) = declare_events(&link) {
        // A session log carrying a compaction event must read back (D21):
        // refuse activation rather than write an undeclared event type. The
        // dougong ABI reports only "setup returned null", so the refusal
        // reason goes to stderr here.
        eprintln!("fr-compaction: activation refused: event-type declaration failed: {error}");
        return std::ptr::null_mut();
    }
    let mut state = ShellState::assembled(link, resolved);
    if let Err(error) = state.grant_spill_store() {
        eprintln!("fr-compaction: activation refused: spill-store grant failed: {error}");
        state.join_threads();
        return std::ptr::null_mut();
    }
    if let Err(error) = state.register_spill_endpoints() {
        eprintln!(
            "fr-compaction: spill endpoint registration failed: {error}; continuing without tools spill listeners"
        );
    }
    Box::into_raw(Box::new(state)).cast::<std::os::raw::c_void>()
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
    // SAFETY: the host passes back a handle previously returned by `setup`
    // and not yet released via `teardown`.
    let state = unsafe { &mut *(handle.cast::<ShellState>()) };
    let payload: &[u8] = if in_len == 0 || in_data.is_null() {
        &[]
    } else {
        // SAFETY: `in_len` is nonzero and `in_data` non-null here, valid
        // for `in_len` readable bytes per the host contract.
        unsafe { std::slice::from_raw_parts(in_data, in_len) }
    };
    let reply = match dispatch(method, payload, state) {
        Ok(reply) => reply,
        Err(message) => {
            let body = serde_json::json!({ "error": message }).to_string();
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

/// Serves one dispatched event: the four automatic-compaction listeners.
/// The waterfall pair either short-circuit (the chain value rides the
/// out-buffer) or defer (the host resolves the continuation into
/// `on_next`, which echoes the chain through).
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
    let state = unsafe { &mut *(handle.cast::<ShellState>()) };
    let payload: &[u8] = if in_len == 0 || in_data.is_null() {
        &[]
    } else {
        // SAFETY: `in_len` is nonzero and `in_data` non-null here, valid
        // for `in_len` readable bytes per the host contract.
        unsafe { std::slice::from_raw_parts(in_data, in_len) }
    };
    let outcome: Result<Option<Vec<u8>>, String> = match event {
        EV_PRE_STEP => handle_pre_step(state, payload).map(|()| None),
        EV_STATUS => handle_status(state, payload).map(|()| None),
        EV_SESSION_EVENT => handle_session_event(state, payload).map(|()| None),
        EV_DISPOSED => handle_session_disposed(state, payload).map(|()| None),
        EV_REQUEST_ERROR => handle_request_error(state, payload).map(|retry| {
            retry.then(|| {
                // The short-circuit chain value (the dsh
                // `{ kind: 'retry' }` ruling).
                br#"{"kind":"retry"}"#.to_vec()
            })
        }),
        _ => Err(format!("unknown compaction event {event}")),
    };
    match outcome {
        Ok(reply) => {
            if let Some(chain_value) = reply {
                // SAFETY: host buffer contract.
                if unsafe { write_out(&chain_value, out, cap, out_len) } {
                    return STATUS_OK;
                }
                return STATUS_CAPACITY;
            }
            if next_available == 1 {
                return STATUS_DEFERRED;
            }
            // SAFETY: host buffer contract; an empty JSON object reply.
            if unsafe { write_out(b"{}", out, cap, out_len) } {
                STATUS_OK
            } else {
                STATUS_CAPACITY
            }
        }
        Err(message) => {
            let body = serde_json::json!({ "error": message }).to_string();
            // SAFETY: host buffer contract.
            let _ = unsafe { write_out(body.as_bytes(), out, cap, out_len) };
            STATUS_FAILED
        }
    }
}

/// Delivers one deferred waterfall continuation: the listener passes the
/// rest of the chain through (its output becomes the chain value here).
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
    if handle.is_null() || chain_status != STATUS_OK {
        return STATUS_FAILED;
    }
    let chain: &[u8] = if len == 0 || data.is_null() {
        &[]
    } else {
        // SAFETY: the host passes one readable continuation payload per
        // the export-table contract.
        unsafe { std::slice::from_raw_parts(data, len) }
    };
    let _ = handle;
    // SAFETY: host buffer contract; the echo is the pass-through.
    if unsafe { write_out(chain, out, cap, out_len) } {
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
    let mut state = unsafe { Box::from_raw(handle.cast::<ShellState>()) };
    state.join_threads();
}

/// Export table for the fr-compaction dylib artifact; the host resolves
/// this symbol by name at load time.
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
