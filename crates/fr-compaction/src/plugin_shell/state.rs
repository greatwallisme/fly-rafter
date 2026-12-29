use super::{HostLink, SpillArm, run_startup_sweep};
use crate::config::ResolvedConfig;
use crate::meter::SurfaceMeasurement;
use crate::region::MeterView;
use crate::region::SessionView;
use crate::session_view::RemoteSessionView;
use crate::spill_local::LocalSpillStore;
use serde::Deserialize;
use serde_json::Value;
use std::collections::HashMap;
use std::collections::HashSet;
use std::sync::Mutex;
use std::sync::mpsc;

/// The consumer-side wire mirror of the `agent/pre-step` payload (the
/// dsh payload injects the agent; the wire names the session).
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct PreStepMirror {
    pub(super) session_id: String,
    #[serde(default)]
    pub(super) model_selection: Option<ModelSelectionMirror>,
}

/// The step's fixed model selection carried by the pre-step payload.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct ModelSelectionMirror {
    pub(super) provider: String,
    pub(super) model: String,
    #[serde(default)]
    pub(super) reasoning_effort: Option<String>,
}

/// The consumer-side wire mirror of the `agent/status` payload.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct StatusMirror {
    pub(super) session_id: String,
    pub(super) status: String,
}

/// The consumer-side wire mirror of the `session/event` payload: the
/// listener reads the event type only (the overflow bookkeeping arm).
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct SessionEventMirror {
    pub(super) session_id: String,
    pub(super) event: EventKindMirror,
}

/// Only the event type is needed by this listener; the rest of the event
/// (assistant messages can be hundreds of KiB) is skipped without allocating
/// a `Value` tree.
#[derive(Deserialize)]
pub(super) struct EventKindMirror {
    #[serde(rename = "type", default)]
    pub(super) kind: Option<String>,
}

/// The consumer-side wire mirror of the `session/disposed` payload: the
/// terminal edge names the session only.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct DisposedMirror {
    pub(super) session_id: String,
}

/// The consumer-side wire mirror of the `agent/request-finish` payload's
/// finish reason and call config (the overflow arm reads the code; the
/// image-offload arm reads the offload count; the lowered-cap arm reads
/// `maxTokens`).
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct RequestFinishMirror {
    pub(super) session_id: String,
    pub(super) reason: FinishReasonMirror,
}

/// The decoded finish reason facts the request-finish arms consume.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct FinishReasonMirror {
    #[serde(default)]
    pub(super) kind: Option<String>,
    #[serde(default)]
    pub(super) failure: Option<FailureMirror>,
    /// Present when `LlmRuntime` lowered the output cap to fit the window.
    #[serde(default)]
    pub(super) max_tokens: Option<u64>,
}

/// The decoded failure facts the request-finish arms consume.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct FailureMirror {
    #[serde(default)]
    pub(super) code: Option<String>,
    /// With code `IMAGE_OFFLOAD_REQUIRED`: how many more of the oldest
    /// retained occurrences the route needs offloaded.
    #[serde(default)]
    pub(super) offload_images: Option<u64>,
}

/// The `compaction/summary-error` wire payload (the dsh
/// `{session, sourceEventSeqs, error, signal?}` shape; the signal has no
/// wire form — the recovery consumer's own cancellation rides its
/// caller).
#[derive(serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct SummaryErrorEvent<'a> {
    pub(super) session_id: &'a str,
    pub(super) source_event_seqs: Vec<u64>,
    pub(super) error: FailureFacts<'a>,
}

/// The error facts the summary-error payload carries (the dsh thrown
/// `LlmError`: message, code, and the full provider failure when one
/// applies — the image-offload consumer reads `offloadImages` off it).
#[derive(serde::Serialize)]
pub(super) struct FailureFacts<'a> {
    pub(super) message: &'a str,
    pub(super) code: Option<&'a str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(super) failure: Option<&'a fr_wire::Failure>,
}

/// One relay job: the dispatch the foreign entry cannot originate
/// itself, answered on the one-shot reply channel.
pub(super) struct RelayJob {
    pub(super) event: String,
    pub(super) mode: u32,
    pub(super) payload: Vec<u8>,
    pub(super) reply: mpsc::Sender<Result<Vec<u8>, String>>,
}

/// The plugin-owned dispatch relay: the B6 ruling made concrete. Foreign
/// entries park a job on the channel; the relay thread (a clean
/// plugin-owned stack) originates the dispatch and answers with the
/// settled chain value.
pub(super) struct Relay {
    pub(super) tx: mpsc::Sender<RelayJob>,
    pub(super) handle: Option<std::thread::JoinHandle<()>>,
}

impl Relay {
    /// Spawns the relay thread over the copied link.
    #[must_use]
    pub(super) fn spawn(link: HostLink) -> Self {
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
    pub(super) fn dispatch(
        &self,
        event: &str,
        mode: u32,
        payload: &[u8],
    ) -> Result<Vec<u8>, String> {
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
    pub(super) fn join(&mut self) {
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
    pub(super) link: HostLink,
    /// The resolved compaction configuration (the dsh
    /// `BasicCompactionEngine.config`).
    pub config: ResolvedConfig,
    /// The pressure-config targets already warned once (the dsh
    /// `warnedPressureConfigTargets` set).
    pub(super) warned_pressure_targets: HashSet<String>,
    /// The overflow retry counters per session (the dsh
    /// `overflowRetries` map; the dsh `WeakMap` dies with the session
    /// object, the fr map lives for the process — the 17f备案 deviation).
    pub(super) overflow_retries: HashMap<String, u32>,
    /// The sessions whose latest failure was a context overflow (the dsh
    /// `overflowAgents` map keyed by session id).
    pub(super) overflow_sessions: HashSet<String>,
    /// The dispatch relay (the B6 ruling's plugin-owned thread).
    pub(super) relay: Relay,
    /// The local spill backend (the dsh `spill-local` plugin folded into
    /// the one crate; the spill endpoints read it in-process — a
    /// self-instance require is the deterministic reentrancy refusal).
    pub(super) spill: LocalSpillStore,
    /// The startup sweep thread (the dsh activation effect; joined at
    /// teardown). `None` when cleanup is disabled (`0` days).
    pub(super) sweep: Option<std::thread::JoinHandle<()>>,
    /// The spill conversations awaiting their exit legs, keyed by the
    /// arm and the continue token (the enter facts the compose step
    /// reads). The key carries the arm because fr-tools numbers its
    /// listeners independently: each registered endpoint starts its
    /// token counter at 1, so the same token is normally in flight on
    /// both arms and a token-only key would make one arm's exit consume
    /// the other arm's facts.
    pub(super) pending_spill: Mutex<HashMap<(SpillArm, u64), SpillEnterFacts>>,
}

/// The enter-leg facts one spill conversation composes against (the dsh
/// listener closure's captured `exec` and `result`).
#[derive(Debug, Clone)]
pub(super) struct SpillEnterFacts {
    /// The finished call's session owner (`agent`).
    pub(super) agent: Option<String>,
    /// The tool name as requested.
    pub(super) name: String,
    /// The model-issued call identity.
    pub(super) call_id: String,
    /// Token of the enclosing transport execution, when nested.
    pub(super) parent: Option<serde_json::Value>,
    /// Whether the dispatch-stage result failed.
    pub(super) is_error: bool,
    /// The dispatch-stage result content (the `decision.content ??
    /// result.content` fallback).
    pub(super) content: Vec<fr_wire::ContentBlock>,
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
    pub(super) fn warned_pressure_target_count(&self) -> usize {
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
        self.link.grant(
            fr_wire::services::tools::SERVICE_NAME,
            fr_wire::services::compaction::SERVICE_NAME,
        )?;
        for (stage, method) in [
            (
                fr_wire::services::tools::WireStage::PostExecute,
                fr_wire::services::compaction::METHOD_SPILL_POST_EXECUTE,
            ),
            (
                fr_wire::services::tools::WireStage::DispatchLog,
                fr_wire::services::compaction::METHOD_SPILL_DISPATCH_LOG,
            ),
        ] {
            let registration = fr_wire::services::tools::RegisterListenerRequest {
                stage,
                tools: Vec::new(),
                endpoint: fr_wire::services::tools::WireEndpoint {
                    service: fr_wire::services::compaction::SERVICE_NAME.to_owned(),
                    method,
                },
            };
            let payload = serde_json::to_vec(&registration)
                .map_err(|error| format!("spill registration encode failed: {error}"))?;
            self.link.require(
                fr_wire::services::tools::SERVICE_NAME,
                fr_wire::services::tools::METHOD_REGISTER_LISTENER,
                &payload,
            )?;
        }
        Ok(())
    }

    /// Opens the session view over the wire face (a full read per
    /// handling; compaction is rare and the transaction's appends
    /// reflect locally).
    pub(super) fn open_session(&self, session_id: &str) -> Result<RemoteSessionView, String> {
        RemoteSessionView::open(&self.link, session_id)
    }
}

/// The consumer-side mirror of the spill enter frame (the fr-tools
/// `PostEnter` wire shape; only the fields the listener composes
/// against ride the mirror).
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct SpillEnterMirror {
    pub(super) token: u64,
    pub(super) call: SpillCallMirror,
    pub(super) result: SpillResultMirror,
}

/// The execution view the spill listener reads (the dsh `exec`:
/// owner, tool name, call identity, and the PTC parent token).
#[derive(Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct SpillCallMirror {
    #[serde(default)]
    pub(super) call_id: String,
    #[serde(default)]
    pub(super) name: String,
    #[serde(default)]
    pub(super) agent: Option<String>,
    #[serde(default)]
    pub(super) parent: Option<Value>,
}

/// The consumer-side mirror of the dispatch-log enter frame (the
/// fr-tools `LogEnter` shape; the outer execution plus the sub-dispatch
/// facts the spill bound composes against).
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct SpillLogEnterMirror {
    pub(super) token: u64,
    pub(super) dispatch: SpillDispatchMirror,
}

/// The sub-dispatch facts inside the dispatch-log enter frame.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct SpillDispatchMirror {
    #[serde(default)]
    pub(super) exec: SpillCallMirror,
    #[serde(default)]
    pub(super) sub_call_id: String,
    #[serde(default)]
    pub(super) name: String,
    #[serde(default)]
    pub(super) is_error: bool,
    #[serde(default)]
    pub(super) content: Vec<fr_wire::ContentBlock>,
}

/// The result view the spill listener reads (the dsh `result`:
/// model-facing content and the failure flag).
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct SpillResultMirror {
    #[serde(default)]
    pub(super) kind: String,
    #[serde(default)]
    pub(super) content: Vec<fr_wire::ContentBlock>,
}

impl SpillResultMirror {
    /// Whether the dispatch-stage result failed.
    pub(super) fn is_error(&self) -> bool {
        self.kind == "failure"
    }

    /// The model-facing content of either outcome.
    pub(super) fn content(&self) -> Vec<fr_wire::ContentBlock> {
        self.content.clone()
    }
}

/// The consumer-side mirror of the post-execute exit frame (the
/// fr-tools `PostExit` shape; the decision stays a raw wire value the
/// gate reads field-wise).
#[derive(Deserialize)]
pub(super) struct SpillExitMirror {
    pub(super) token: u64,
    #[serde(default)]
    pub(super) decision: Option<Value>,
}

/// The consumer-side mirror of the dispatch-log exit frame (the
/// fr-tools `LogExit` shape).
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct SpillLogExitMirror {
    pub(super) token: u64,
    #[serde(default)]
    pub(super) content: Vec<fr_wire::ContentBlock>,
}

/// The pre-step pressure probe's view: only the routed request header is
/// read; the incremental meter owns the surface facts. Append is impossible
/// here, so any accidental transaction use fails loud.
pub(super) struct HeaderOnlyView {
    pub(super) header: Option<fr_wire::event::EpochHeader>,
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

/// The token-meter face over the `'token-meter'` service (the dsh
/// `ctx.tokenMeter` reads).
pub(super) struct RemoteMeter {
    pub(super) link: HostLink,
    pub(super) session_id: String,
    pub(super) include_nodes: bool,
}

impl RemoteMeter {
    fn measure_with(
        &self,
        session: &dyn SessionView,
        header: Option<&fr_wire::event::EpochHeader>,
    ) -> Result<SurfaceMeasurement, String> {
        #[derive(serde::Serialize)]
        #[serde(rename_all = "camelCase")]
        struct MeasureRequest<'a> {
            id: &'a str,
            request_header: Option<&'a fr_wire::event::EpochHeader>,
            include_nodes: bool,
        }
        let request = serde_json::to_vec(&MeasureRequest {
            id: &self.session_id,
            request_header: header.or_else(|| session.request_header()),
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
}

impl MeterView for RemoteMeter {
    fn measure(&self, session: &dyn SessionView) -> Result<SurfaceMeasurement, String> {
        self.measure_with(session, None)
    }

    fn measure_with_header(
        &self,
        session: &dyn SessionView,
        header: Option<&fr_wire::event::EpochHeader>,
    ) -> Result<SurfaceMeasurement, String> {
        self.measure_with(session, header)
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
