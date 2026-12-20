use super::{
    DisposedMirror, FailureFacts, HeaderOnlyView, HostLink, MaintenanceWindow, PreStepMirror,
    Relay, RemoteMeter, RequestErrorMirror, SessionEventMirror, ShellState, StatusMirror,
    SummaryErrorEvent, WindowAbortProbe, log_info, log_warn, log_warn_global,
};
use crate::config::ResolvedConfig;
use crate::config::resolve_target_policy;
use crate::engine::EngineDeps;
use crate::engine::EngineError;
use crate::engine::ModelCapacity;
use crate::engine::compact_if_needed;
use crate::engine::conversation_target;
use crate::engine::routed_target;
use crate::llm_face::SummarizeStream;
use crate::llm_face::SummarizeTarget;
use crate::llm_face::resolve_summarization_target;
use crate::llm_face::summarize_with_llm;
use crate::region::SessionView;
use crate::summarizer::CompactionFailure;
use crate::summarizer::SummarizationInput;
use crate::summarizer::SummaryResult;
use dougong_abi::MODE_WATERFALL;
use dougong_abi::STATUS_CAPACITY;
use dougong_abi::STATUS_DEFERRED;
use dougong_abi::STATUS_FAILED;
use dougong_abi::STATUS_OK;
use dougong_abi::write_out;
use fr_llm::error::CONTEXT_WINDOW_EXCEEDED_CODE;
use fr_llm::error::IMAGE_OFFLOAD_REQUIRED_CODE;
use fr_llm::generation::AbortRequest;
use fr_llm::generation::BeginReply;
use fr_llm::generation::BeginRequest;
use fr_llm::generation::DrainReply;
use fr_llm::generation::DrainRequest;
use fr_llm::generation::WireGenerateOptions;
use fr_llm::generation::WireModelInfo;
use serde::Deserialize;
use serde_json::Value;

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
pub(super) fn read_request_header(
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

/// Runs the pressure pipeline over the wire seams (the dsh
/// `compactIfNeeded(agent, 'pressure', signal)` call shape).
pub(super) fn run_pressure_compaction(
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
pub(super) fn run_offload_arm(
    state: &ShellState,
    session_id: &str,
    count: u64,
) -> Result<bool, String> {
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
pub(super) struct SummarizeHook {
    pub(super) link: HostLink,
    /// The captured target facts; a capture failure surfaces exactly
    /// where a summarize-time failure would (the dsh hook throws inside
    /// the transaction, so the failed close leaves the paired end event
    /// — the frozen-facts capture preserves that trace).
    pub(super) facts: Result<HookTargetFacts, CompactionFailure>,
    /// The maintenance window the manual arm runs under (`None` on the
    /// automatic paths): the abort poll polls it between drains.
    pub(super) window: Option<MaintenanceWindow>,
}

/// The captured target facts one summarize hook carries.
pub(super) struct HookTargetFacts {
    pub(super) provider: String,
    pub(super) model: String,
    pub(super) max_tokens: i64,
    pub(super) tool_history: Option<fr_wire::ToolHistory>,
    pub(super) session_id: String,
}

impl SummarizeHook {
    /// Captures the hook's facts from the refreshed view (the dsh live
    /// reads: the policy for the conversation target, then the call
    /// target through the policy's summarization pair).
    pub(super) fn capture(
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

    pub(super) fn run(
        &self,
        input: &SummarizationInput,
    ) -> Result<SummaryResult, CompactionFailure> {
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
pub(super) fn agent_route(
    link: &HostLink,
    session_id: &str,
) -> Result<Option<(String, String)>, String> {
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
pub(super) struct RecoverHook<'relay> {
    pub(super) session_id: String,
    pub(super) relay: &'relay Relay,
}

impl RecoverHook<'_> {
    pub(super) fn run(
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
pub(super) struct CapacityHook {
    pub(super) link: HostLink,
}

/// The prune hook (the dsh `ctx.get('toolResultPruner')` face): the
/// one-crate pruner over the wire-backed view and meter. The dsh
/// soft-get's absent arm stays expressible at the engine seam; the
/// one-crate assembly always provides it.
pub(super) struct PruneHook {
    pub(super) session_id: String,
    pub(super) link: HostLink,
    pub(super) config: crate::pruner::PruneConfig,
}

impl PruneHook {
    pub(super) fn run(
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
    pub(super) fn run(&self, provider: &str, model: &str) -> Result<ModelCapacity, String> {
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
pub(super) struct LlmStream {
    pub(super) link: HostLink,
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

/// Extracts the provider/model pair from one wire route object.
pub(super) fn route_of(value: Option<&Value>) -> Option<(String, String)> {
    let value = value?;
    let provider = value.get("provider")?.as_str()?.to_owned();
    let model = value.get("model")?.as_str()?.to_owned();
    Some((provider, model))
}

/// Serves one dispatched event: the four automatic-compaction listeners.
/// The waterfall pair either short-circuit (the chain value rides the
/// out-buffer) or defer (the host resolves the continuation into
/// `on_next`, which echoes the chain through).
pub(super) unsafe extern "C" fn on_event(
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
        unsafe { fr_host_link::read_host_slice(in_data, in_len) }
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
pub(super) unsafe extern "C" fn on_next(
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
        unsafe { fr_host_link::read_host_slice(data, len) }
    };
    let _ = handle;
    // SAFETY: host buffer contract; the echo is the pass-through.
    if unsafe { write_out(chain, out, cap, out_len) } {
        STATUS_OK
    } else {
        STATUS_CAPACITY
    }
}
