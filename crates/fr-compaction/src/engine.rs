//! The replay-aware compaction pipeline (dsh compaction-basic/src/index.ts
//! `compactIfNeeded` port, plus the target helpers it shares with the
//! summarizer).
//!
//! Both triggers price the latest durable routed request envelope; the
//! overflow trigger bypasses the threshold and retained-tail policy so it
//! can force one useful balanced reduction, while the pressure trigger
//! resolves the routed model's capacity and checks its target-specific
//! threshold first. The model-free prune pass (dsh `toolResultPruner`)
//! is an optional sibling service: the dsh soft-get shape means an
//! absent pruner skips the pass, and the fr probe rides the same shape
//! (the pruner's own face lands with its batch).
//!
//! The manual face ([`compact_now`], the dsh `compactNow` job body)
//! skips the threshold math entirely: it selects one useful range with
//! `retainTokens 0` and transacts standalone (the dsh `owner: null`,
//! `selected-span` stability), so the region layer classifies every
//! in-transaction failure into the manual codes.
//!
//! The transaction itself is [`crate::region::compact_surface_region`]
//! with the auto-path options (`current-turn` owner, whole-surface
//! stability); every pricing decision rides the injected meter.

use crate::config::{
    ResolvedCompactSpec, ResolvedConfig, ResolvedTargetPolicy, TargetPressureConfigError,
    resolve_compact_spec, resolve_target_policy,
};
use crate::region::{
    CompactionError, RegionDeps, SessionView, TransactionOptions, assert_no_active_compaction,
    compact_surface_region, select_compactable_range,
};
use crate::summarizer::{CompactionFailure, SummarizationInput, SummaryResult};
use crate::types::{CompactionResult, CompactionTrigger};

/// One route's capacity facts (the dsh `ModelInfo` shape the pressure
/// trigger consumes: the context window plus the adapter's per-request
/// default output cap).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ModelCapacity {
    /// The adapter-declared full window, when the route declares one.
    pub context_window: Option<i64>,
    /// The per-request default output cap, when the adapter materializes
    /// one.
    pub default_max_tokens: Option<u64>,
}

/// The summary-error recovery hook's seam: `true` re-prepares and
/// retries. The view rides the call so a durable recovery reflects in
/// the transaction's own view.
pub type RecoverHook<'a> =
    &'a mut dyn FnMut(&CompactionFailure, &[fr_wire::SessionSeq], &mut dyn SessionView) -> bool;

/// The engine's seams (dsh `BasicCompactionEngine`'s member services).
///
/// The meter, the summarizer hook, the recovery hook, the capacity
/// lookup, and the optional pruner: borrowed per pipeline run; the
/// shell constructs them over the wire faces (the pruner in-process).
pub struct EngineDeps<'a> {
    /// The effective token meter.
    pub meter: &'a dyn crate::region::MeterView,
    /// The summarizer hook — the engine's sole customization point.
    pub summarize:
        &'a mut dyn FnMut(&SummarizationInput) -> Result<SummaryResult, CompactionFailure>,
    /// The summary-error recovery hook; `true` re-prepares and retries.
    /// The view rides the call so a durable recovery reflects in the
    /// transaction's own view.
    pub recover: RecoverHook<'a>,
    /// The routed model's capacity facts (the dsh
    /// `ctx.llm.resolveModelInfo` projection).
    pub model_capacity: &'a mut dyn FnMut(&str, &str) -> Result<ModelCapacity, String>,
    /// The optional model-free prune pass (the dsh `ctx.get
    /// ('toolResultPruner')` soft seam): `None` skips the pass.
    pub prune: Option<PruneHook<'a>>,
    /// Renders one uploaded file as the handle text a model request sends
    /// for it (dsh `fileText`).
    pub file_text: &'a dyn Fn(&fr_wire::content::FileAttachmentRef) -> String,
}

/// The optional model-free prune pass's seam.
pub type PruneHook<'a> =
    &'a mut dyn FnMut(&mut dyn SessionView) -> Result<crate::pruner::PruneResult, String>;

impl std::fmt::Debug for EngineDeps<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("EngineDeps").finish_non_exhaustive()
    }
}

/// The pipeline's failure face: the target-specific config rejection
/// (the pressure trigger's warned-once key rides it), the transaction's
/// own errors, and the plain diagnostics.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum EngineError {
    /// A target-specific pressure-config rejection.
    TargetPressure(TargetPressureConfigError),
    /// The compaction transaction failed.
    Region(CompactionError),
    /// Any other backend diagnostic, carried verbatim.
    Plain(String),
}

impl EngineError {
    /// The verbatim diagnostic message.
    #[must_use]
    pub fn message(&self) -> &str {
        match self {
            Self::TargetPressure(error) => error.message(),
            Self::Region(error) => match error {
                CompactionError::Manual(manual) => manual.message(),
                CompactionError::Failure(failure) => failure.message(),
            },
            Self::Plain(message) => message,
        }
    }

    /// The warning-suppression key when the failure is a
    /// target-specific pressure-config rejection (the dsh
    /// `warnedPressureConfigTargets` set).
    #[must_use]
    pub const fn target_key(&self) -> Option<&str> {
        match self {
            Self::TargetPressure(error) => Some(error.target_key.as_str()),
            _ => None,
        }
    }
}

impl std::fmt::Display for EngineError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.message())
    }
}

impl std::error::Error for EngineError {}

/// Resolve the exact provider/model durably routed for the latest
/// request (dsh `routedTarget`): both spellings non-empty.
#[must_use]
pub fn routed_target(view: &dyn SessionView) -> Option<(String, String)> {
    let header = view.request_header()?;
    let config = &header.config;
    if config.provider.is_empty() || config.model.is_empty() {
        return None;
    }
    Some((config.provider.clone(), config.model.clone()))
}

/// Resolve the conversation target used to select an optional policy
/// override and the summarization fallback (dsh `conversationTarget`):
/// the routed pair first, then the declared agent route.
#[must_use]
pub fn conversation_target(
    view: &dyn SessionView,
    agent_route: Option<(&str, &str)>,
) -> Option<(String, String)> {
    if let Some(routed) = routed_target(view) {
        return Some(routed);
    }
    let (provider, model) = agent_route?;
    if provider.is_empty() || model.is_empty() {
        return None;
    }
    Some((provider.to_owned(), model.to_owned()))
}

/// Output tokens the routed request reserves (dsh
/// `reservedCompletionTokens`): the effective envelope's own cap wins,
/// else the adapter's per-request default; no declared cap reserves
/// nothing.
#[must_use]
pub fn reserved_completion_tokens(view: &dyn SessionView, default_max_tokens: Option<u64>) -> i64 {
    let configured = view
        .request_header()
        .map(|header| header.config.controls.max_tokens)
        .unwrap_or_default();
    configured.map_or_else(
        || i64::try_from(default_max_tokens.unwrap_or(0)).unwrap_or(i64::MAX),
        |tokens| i64::try_from(tokens).unwrap_or(i64::MAX),
    )
}

/// Compacts for replayed step-boundary pressure or one
/// provider-confirmed context overflow (dsh `compactIfNeeded`):
/// `Ok(None)` when no summary ran, the latest result otherwise.
///
/// # Errors
///
/// Returns the pipeline's failure face: the target config rejection,
/// the transaction's errors, or the retries-exhausted diagnostic.
pub fn compact_if_needed(
    view: &mut dyn SessionView,
    deps: &mut EngineDeps<'_>,
    config: &ResolvedConfig,
    trigger: CompactionTrigger,
) -> Result<Option<CompactionResult>, Box<EngineError>> {
    let Some((provider, model)) = routed_target(view) else {
        return Ok(None);
    };
    let policy = resolve_target_policy(config, &provider, &model);
    let mut measurement = measure(view, deps.meter)?;

    if trigger == CompactionTrigger::ContextOverflow {
        // Overflow always qualifies; the retained-tail policy bypasses
        // to force one useful balanced reduction. The model-free pass
        // lands before the range selection, then the measurement
        // refreshes through the singleton replay fold (the dsh
        // overflow arm).
        if let Some(prune) = deps.prune.as_mut() {
            prune(view).map_err(|error| Box::new(EngineError::Plain(error)))?;
            measurement = measure(view, deps.meter)?;
        }
        let Some((start, end)) = select(view, &measurement, 0, false)? else {
            return Ok(None);
        };
        let options = options_from_policy(&policy, None, None);
        return compact_region(view, deps, start, end, &options)
            .map(Some)
            .map_err(|error| Box::new(EngineError::Region(*error)));
    }

    let info = (deps.model_capacity)(&provider, &model)
        .map_err(|error| Box::new(EngineError::Plain(error)))?;
    let spec = resolve_pressure_spec(view, &provider, &model, &policy, info, None)?;
    if below(&measurement, &spec) {
        return Ok(None);
    }
    let Some((start, end)) = select(
        view,
        &measurement,
        spec.retain_tokens.max(0).cast_unsigned(),
        true,
    )?
    else {
        return Ok(None);
    };
    let range_tokens = range_tokens(&measurement, start, end);
    let checkpoint_limit = spec.threshold_tokens.saturating_sub(
        i64::try_from(measurement.total_tokens)
            .unwrap_or(i64::MAX)
            .saturating_sub(i64::try_from(range_tokens).unwrap_or(i64::MAX)),
    );
    let options = options_from_spec(&spec, Some(checkpoint_limit));
    let result = compact_region(view, deps, start, end, &options)
        .map_err(|error| Box::new(EngineError::Region(*error)))?;
    let measurement = measure(view, deps.meter)?;
    if below(&measurement, &spec) {
        return Ok(Some(result));
    }
    Err(Box::new(EngineError::Plain(format!(
        "compaction still above threshold ({} estimated tokens >= threshold {})",
        measurement.total_tokens, spec.threshold_tokens
    ))))
}

/// Compacts for one proposed destination header (dsh `compactPressure`).
///
/// The model-switch pre-step check prices the destination route before the
/// loop records the new request header. With `require_below_threshold`, a
/// missing safe range or a still-above-threshold result is an error.
///
/// # Errors
///
/// Returns the pipeline's failure face; the model-switch caller maps any
/// failure to `MODEL_SWITCH_COMPACTION_FAILED`.
pub fn compact_pressure_for_header(
    view: &mut dyn SessionView,
    deps: &mut EngineDeps<'_>,
    config: &ResolvedConfig,
    provider: &str,
    model: &str,
    header: &fr_wire::event::EpochHeader,
    require_below_threshold: bool,
) -> Result<Option<CompactionResult>, Box<EngineError>> {
    let policy = resolve_target_policy(config, provider, model);
    let measurement = deps
        .meter
        .measure_with_header(view, Some(header))
        .map_err(|error| Box::new(EngineError::Plain(error)))?;
    let info = (deps.model_capacity)(provider, model)
        .map_err(|error| Box::new(EngineError::Plain(error)))?;
    let spec = resolve_pressure_spec(view, provider, model, &policy, info, Some(header))?;
    if below(&measurement, &spec) {
        return Ok(None);
    }
    let Some((start, end)) = select(
        view,
        &measurement,
        spec.retain_tokens.max(0).cast_unsigned(),
        true,
    )?
    else {
        if !require_below_threshold {
            return Ok(None);
        }
        return Err(Box::new(EngineError::Plain(format!(
            "no safe compaction range can reduce context below threshold \
             ({} estimated tokens >= threshold {})",
            measurement.total_tokens, spec.threshold_tokens
        ))));
    };
    let range_tokens = range_tokens(&measurement, start, end);
    let checkpoint_limit = spec.threshold_tokens.saturating_sub(
        i64::try_from(measurement.total_tokens)
            .unwrap_or(i64::MAX)
            .saturating_sub(i64::try_from(range_tokens).unwrap_or(i64::MAX)),
    );
    let options = options_from_spec(&spec, Some(checkpoint_limit));
    let result = compact_region(view, deps, start, end, &options)
        .map_err(|error| Box::new(EngineError::Region(*error)))?;
    let measurement = deps
        .meter
        .measure_with_header(view, Some(header))
        .map_err(|error| Box::new(EngineError::Plain(error)))?;
    if below(&measurement, &spec) {
        return Ok(Some(result));
    }
    Err(Box::new(EngineError::Plain(format!(
        "compaction still above threshold ({} estimated tokens >= threshold {})",
        measurement.total_tokens, spec.threshold_tokens
    ))))
}

/// The route-priced tokens of one selected range.
fn range_tokens(
    measurement: &crate::meter::SurfaceMeasurement,
    start: fr_wire::SessionSeq,
    end: fr_wire::SessionSeq,
) -> u64 {
    measurement
        .nodes
        .iter()
        .filter(|node| node.seq >= start.get() && node.seq <= end.get())
        .map(|node| node.tokens)
        .sum()
}

/// The transaction options from one resolved target policy (dsh
/// `routedBudgets` plus the pressure checkpoint limit).
fn options_from_policy(
    policy: &ResolvedTargetPolicy,
    checkpoint_limit_tokens: Option<i64>,
    context_window: Option<i64>,
) -> crate::region::TransactionOptions<'static> {
    crate::region::TransactionOptions {
        owner: crate::region::BracketOwner::CurrentTurn,
        stability: crate::region::StabilityRule::WholeSurface,
        flush: None,
        source_command_id: None,
        quote_tokens: crate::config::resolve_quote_tokens(policy, context_window),
        quote_before_summary: policy.quote_before_summary,
        include_failed_tool_calls: policy.include_failed_tool_calls,
        checkpoint_limit_tokens,
        max_summary_omissions: policy.max_summary_omissions,
        tool_result_limits: policy.summary_tool_result_limits,
    }
}

/// The transaction options from one resolved compact spec.
fn options_from_spec(
    spec: &ResolvedCompactSpec,
    checkpoint_limit_tokens: Option<i64>,
) -> crate::region::TransactionOptions<'static> {
    crate::region::TransactionOptions {
        owner: crate::region::BracketOwner::CurrentTurn,
        stability: crate::region::StabilityRule::WholeSurface,
        flush: None,
        source_command_id: None,
        quote_tokens: spec.quote_tokens,
        quote_before_summary: spec.quote_before_summary,
        include_failed_tool_calls: spec.include_failed_tool_calls,
        checkpoint_limit_tokens,
        max_summary_omissions: spec.max_summary_omissions,
        tool_result_limits: spec.summary_tool_result_limits,
    }
}

/// Prices the session through the injected meter (the dsh singleton
/// replay fold).
fn measure(
    view: &dyn SessionView,
    meter: &dyn crate::region::MeterView,
) -> Result<crate::meter::SurfaceMeasurement, Box<EngineError>> {
    meter
        .measure(view)
        .map_err(|error| Box::new(EngineError::Plain(error)))
}

/// Selects one compactable range (the balance-checked selection).
fn select(
    view: &dyn SessionView,
    measurement: &crate::meter::SurfaceMeasurement,
    retain_tokens: u64,
    keep_unread: bool,
) -> Result<Option<(fr_wire::SessionSeq, fr_wire::SessionSeq)>, Box<EngineError>> {
    select_compactable_range(view, measurement, retain_tokens, keep_unread)
        .map_err(|error| Box::new(EngineError::Plain(error)))
}

/// Resolves one pressure trigger's target policy budgets after the
/// capacity lookup (shared by the full compaction pipeline and the
/// lightweight pre-step pressure probe).
fn resolve_pressure_spec(
    view: &dyn SessionView,
    provider: &str,
    model: &str,
    policy: &ResolvedTargetPolicy,
    info: ModelCapacity,
    header: Option<&fr_wire::event::EpochHeader>,
) -> Result<ResolvedCompactSpec, Box<EngineError>> {
    assert_no_active_compaction(view, "automatic pressure compaction")
        .map_err(|error| Box::new(EngineError::Region(CompactionError::Manual(error))))?;
    let target_key = format!("{provider}/{model}");
    let Some(context_window) = info.context_window else {
        return Err(Box::new(EngineError::TargetPressure(
            TargetPressureConfigError::new(
                target_key.clone(),
                format!(
                    "compaction-basic: no context capacity for {target_key}; \
                     configure contextWindow on that adapter model"
                ),
            ),
        )));
    };
    let reserved = header.map_or_else(
        || reserved_completion_tokens(view, info.default_max_tokens),
        |header| {
            header.config.controls.max_tokens.map_or_else(
                || i64::try_from(info.default_max_tokens.unwrap_or(0)).unwrap_or(i64::MAX),
                |tokens| i64::try_from(tokens).unwrap_or(i64::MAX),
            )
        },
    );
    resolve_compact_spec(policy, context_window, reserved)
        .map_err(|error| Box::new(EngineError::TargetPressure(error)))
}

/// Whether one pressure pre-step needs the full compaction pipeline.
///
/// Runs the cheap measurement/capacity/threshold half without requiring the
/// session's whole log (the pre-step probe only needs the request header).
///
/// # Errors
///
/// Returns the pipeline's target-config/capacity/meter failure face.
pub fn pressure_compaction_needed(
    view: &dyn SessionView,
    meter: &dyn crate::region::MeterView,
    model_capacity: &mut dyn FnMut(&str, &str) -> Result<ModelCapacity, String>,
    config: &ResolvedConfig,
) -> Result<bool, Box<EngineError>> {
    let Some((provider, model)) = routed_target(view) else {
        return Ok(false);
    };
    let policy = resolve_target_policy(config, &provider, &model);
    let measurement = meter
        .measure(view)
        .map_err(|error| Box::new(EngineError::Plain(error)))?;
    let info =
        model_capacity(&provider, &model).map_err(|error| Box::new(EngineError::Plain(error)))?;
    let spec = resolve_pressure_spec(view, &provider, &model, &policy, info, None)?;
    Ok(!below(&measurement, &spec))
}

/// The pressure gate: the measured total under the resolved threshold.
fn below(measurement: &crate::meter::SurfaceMeasurement, spec: &ResolvedCompactSpec) -> bool {
    measurement.total_tokens < u64::try_from(spec.threshold_tokens.max(0)).unwrap_or(u64::MAX)
}

/// Compacts one inclusive positional range with the auto-path options
/// (dsh `compactRegion`: `current-turn` owner, whole-surface stability,
/// no flush, no source command).
fn compact_region(
    view: &mut dyn SessionView,
    deps: &mut EngineDeps<'_>,
    start: fr_wire::SessionSeq,
    end: fr_wire::SessionSeq,
    options: &crate::region::TransactionOptions<'_>,
) -> Result<CompactionResult, Box<CompactionError>> {
    let mut region_deps = RegionDeps {
        meter: deps.meter,
        summarize: deps.summarize,
        recover: deps.recover,
        file_text: deps.file_text,
    };
    let mut options = crate::region::TransactionOptions {
        owner: options.owner,
        stability: options.stability,
        flush: None,
        source_command_id: options.source_command_id.clone(),
        quote_tokens: options.quote_tokens,
        quote_before_summary: options.quote_before_summary,
        include_failed_tool_calls: options.include_failed_tool_calls,
        checkpoint_limit_tokens: options.checkpoint_limit_tokens,
        max_summary_omissions: options.max_summary_omissions,
        tool_result_limits: options.tool_result_limits,
    };
    compact_surface_region(&mut region_deps, view, start, end, &mut options).map_err(Box::new)
}

/// Forces one useful idle-session compaction below the pressure
/// threshold (dsh `compactNow`'s job body).
///
/// Selects with `retainTokens 0` — `Ok(None)` when no safe useful range
/// exists — and transacts standalone with the selected-span stability
/// rule and the caller's durability flush, so the result resolves only
/// after the replacement checkpoint is durable. The admission refusal
/// (the dsh `runMaintenance` busy throw) and the abort checks live at
/// the shell's window face; every in-transaction failure arrives
/// already classified through the standalone owner (the region layer's
/// manual path).
///
/// # Errors
///
/// Returns the transaction's classified face (the manual codes on the
/// standalone owner) or the unclassified pre-transaction diagnostics
/// (measurement, range validation).
pub fn compact_now(
    view: &mut dyn SessionView,
    deps: &mut RegionDeps<'_>,
    config: &ResolvedConfig,
    source_command_id: Option<String>,
    flush: Option<&mut dyn FnMut() -> Result<(), String>>,
) -> Result<Option<CompactionResult>, CompactionError> {
    let measurement = deps
        .meter
        .measure(view)
        .map_err(CompactionFailure::Other)
        .map_err(CompactionError::Failure)?;
    let Some((start, end)) = select_compactable_range(view, &measurement, 0, true)
        .map_err(|message| CompactionError::Failure(CompactionFailure::Other(message)))?
    else {
        return Ok(None);
    };
    let policy = routed_target(view).map_or_else(
        || resolve_target_policy(config, "", ""),
        |(provider, model)| resolve_target_policy(config, &provider, &model),
    );
    let mut options = TransactionOptions {
        owner: crate::region::BracketOwner::Standalone,
        stability: crate::region::StabilityRule::SelectedSpan,
        flush,
        source_command_id,
        quote_tokens: crate::config::resolve_quote_tokens(&policy, view.request_context_window()),
        quote_before_summary: policy.quote_before_summary,
        include_failed_tool_calls: policy.include_failed_tool_calls,
        checkpoint_limit_tokens: None,
        max_summary_omissions: policy.max_summary_omissions,
        tool_result_limits: policy.summary_tool_result_limits,
    };
    compact_surface_region(deps, view, start, end, &mut options).map(Some)
}

#[cfg(test)]
mod tests {
    use super::{
        EngineDeps, ModelCapacity, compact_if_needed, conversation_target,
        reserved_completion_tokens, routed_target,
    };
    use crate::config::{ResolvedRetention, resolve_config};
    use crate::meter::{MeterSurfaceNode, SurfaceMeasurement};
    use crate::region::MeterView;
    use crate::region::{AppendRequest, SessionView};
    use crate::summarizer::{CompactionFailure, SummarizationInput, SummaryResult};
    use crate::types::{CompactionResult, CompactionTrigger};
    use fr_wire::SessionSeq;
    use fr_wire::event::EpochHeader;
    use fr_wire::message::Message;
    use fr_wire::{ContentBlock, KnownContentBlock};

    fn text_block(text: &str) -> ContentBlock {
        ContentBlock::Known(KnownContentBlock::Text {
            text: text.to_owned(),
        })
    }

    fn summary_of(text: &str) -> SummaryResult {
        SummaryResult {
            summary: vec![text_block(text)],
            raw_output: Some(vec![text_block(text)]),
            llm_stream_call: true,
            provider: "mock".to_owned(),
            model: "mock".to_owned(),
            max_tokens: Some(4_096),
            usage: None,
        }
    }

    fn user_message(text: &str) -> Message {
        serde_json::from_value(serde_json::json!({
            "role": "user",
            "id": format!("msg-{text}"),
            "content": [{ "type": "text", "text": text }],
            "source": { "kind": "user" },
        }))
        .expect("fixture message")
    }

    fn assistant_message(text: &str) -> Message {
        serde_json::from_value(serde_json::json!({
            "role": "assistant",
            "id": format!("reply-{text}"),
            "content": [{ "type": "text", "text": text }],
            "source": { "kind": "model", "provider": "deepseek", "model": "m1" },
        }))
        .expect("fixture message")
    }

    /// The in-memory session double over the same fold the region
    /// transaction drives (the region.rs test fixture shape).
    struct FakeSession {
        log: Vec<fr_wire::SessionEvent>,
        surface: Vec<SessionSeq>,
        generation: u64,
        header: Option<EpochHeader>,
    }

    impl FakeSession {
        fn new() -> Self {
            Self {
                log: Vec::new(),
                surface: Vec::new(),
                generation: 0,
                header: None,
            }
        }

        fn set_header(&mut self, provider: &str, model: &str, max_tokens: u64) {
            let header: EpochHeader = serde_json::from_value(serde_json::json!({
                "config": {
                    "provider": provider,
                    "model": model,
                    "maxTokens": max_tokens,
                },
            }))
            .expect("fixture header");
            self.header = Some(header);
        }

        fn seed_open_turn(&mut self) {
            let _ = self
                .append(AppendRequest {
                    type_name: "turn/start",
                    data: serde_json::json!({ "turn": 1 }),
                    surface_op: None,
                    source_event_seqs: None,
                })
                .expect("seed turn");
        }

        fn seed_messages(&mut self, count: usize) {
            for index in 0..count {
                let message = user_message(&format!("turn {index}"));
                let data = serde_json::json!({ "message": message });
                let _ = self
                    .append(AppendRequest {
                        type_name: "user/message",
                        data,
                        surface_op: None,
                        source_event_seqs: None,
                    })
                    .expect("seed append");
            }
        }

        fn seed_conversation(&mut self, pairs: usize) {
            for index in 0..pairs {
                let user = user_message(&format!("turn {index}"));
                let _ = self
                    .append(AppendRequest {
                        type_name: "user/message",
                        data: serde_json::json!({ "message": user }),
                        surface_op: None,
                        source_event_seqs: None,
                    })
                    .expect("seed user");
                let assistant = assistant_message(&format!("reply {index}"));
                let _ = self
                    .append(AppendRequest {
                        type_name: "assistant/message",
                        data: serde_json::json!({
                            "turn": 1,
                            "step": index + 1,
                            "message": assistant,
                        }),
                        surface_op: None,
                        source_event_seqs: None,
                    })
                    .expect("seed assistant");
            }
        }
    }

    impl SessionView for FakeSession {
        fn events(&self) -> &[fr_wire::SessionEvent] {
            &self.log
        }

        fn surface_nodes(&self) -> &[SessionSeq] {
            &self.surface
        }

        fn replace_generation(&self) -> u64 {
            self.generation
        }

        fn request_header(&self) -> Option<&EpochHeader> {
            self.header.as_ref()
        }

        fn append(&mut self, request: AppendRequest<'_>) -> Result<fr_wire::SessionEvent, String> {
            let event: fr_wire::SessionEvent = serde_json::from_value(serde_json::json!({
                "type": request.type_name,
                "seq": self.log.len() as u64,
                "time": 1_700_000_000_000_i64,
                "data": request.data,
            }))
            .map_err(|error| format!("fixture event decode: {error}"))?;
            if matches!(
                request.type_name,
                "user/message" | "assistant/message" | "system/message"
            ) {
                self.surface.push(event.seq);
            }
            self.log.push(event);
            Ok(self.log.last().expect("just pushed").clone())
        }
    }

    /// The fixed-price meter double (the region.rs fixture shape).
    struct FakeMeter {
        per_node: u64,
        checkpoint_estimate: u64,
        /// The per-node price activating after the first measure (the
        /// prune's shrink probe).
        reprice_after_first_measure: Option<u64>,
        measures: std::cell::RefCell<usize>,
    }

    impl FakeMeter {
        fn new(per_node: u64) -> Self {
            Self {
                per_node,
                checkpoint_estimate: 20,
                reprice_after_first_measure: None,
                measures: std::cell::RefCell::new(0),
            }
        }
    }

    impl MeterView for FakeMeter {
        fn measure(&self, session: &dyn SessionView) -> Result<SurfaceMeasurement, String> {
            let count = {
                let mut measures = self.measures.borrow_mut();
                let count = *measures;
                *measures += 1;
                count
            };
            let price = self
                .reprice_after_first_measure
                .filter(|_| count >= 1)
                .unwrap_or(self.per_node);
            let nodes: Vec<MeterSurfaceNode> = session
                .surface_nodes()
                .iter()
                .map(|seq| MeterSurfaceNode {
                    seq: seq.get(),
                    tokens: price,
                    heuristic_tokens: price,
                })
                .collect();
            let total = price * nodes.len() as u64;
            Ok(SurfaceMeasurement {
                log_revision: session.events().len() as u64,
                baseline: crate::meter::MeasurementBaseline::None { tokens: 0 },
                surface_delta_tokens: i64::try_from(total).unwrap_or(i64::MAX),
                total_tokens: total,
                surface_tokens: total,
                nodes,
            })
        }

        fn estimate_message(&self, _message: &Message) -> u64 {
            self.checkpoint_estimate
        }
    }

    fn no_file(_: &fr_wire::content::FileAttachmentRef) -> String {
        "[file]".to_owned()
    }

    fn deps<'a>(
        meter: &'a FakeMeter,
        summarize: &'a mut dyn FnMut(
            &SummarizationInput,
        ) -> Result<SummaryResult, CompactionFailure>,
        recover: super::RecoverHook<'a>,
        capacity: &'a mut dyn FnMut(&str, &str) -> Result<ModelCapacity, String>,
        prune: Option<super::PruneHook<'a>>,
    ) -> EngineDeps<'a> {
        EngineDeps {
            meter,
            summarize,
            recover,
            model_capacity: capacity,
            prune,
            file_text: &no_file,
        }
    }

    fn config() -> crate::config::ResolvedConfig {
        resolve_config(&serde_json::json!({})).expect("default config resolves")
    }

    fn no_capacity(_provider: &str, _model: &str) -> ModelCapacity {
        ModelCapacity {
            context_window: None,
            default_max_tokens: None,
        }
    }

    fn capacity(window: i64) -> impl Fn(&str, &str) -> Result<ModelCapacity, String> {
        move |_provider, _model| {
            Ok(ModelCapacity {
                context_window: Some(window),
                default_max_tokens: Some(4_096),
            })
        }
    }

    fn ok_summarize(_input: &SummarizationInput) -> SummaryResult {
        summary_of("a summary that frames small")
    }

    fn no_recover()
    -> impl FnMut(&CompactionFailure, &[SessionSeq], &mut dyn crate::region::SessionView) -> bool
    {
        |_failure, _seqs, _view| false
    }

    #[test]
    fn routed_and_conversation_targets_walk_the_sources() {
        let mut session = FakeSession::new();
        assert_eq!(routed_target(&session), None);
        assert_eq!(
            conversation_target(&session, Some(("agent-p", "agent-m"))),
            Some(("agent-p".to_owned(), "agent-m".to_owned()))
        );
        session.set_header("deepseek", "m1", 8_192);
        assert_eq!(
            routed_target(&session),
            Some(("deepseek".to_owned(), "m1".to_owned()))
        );
        assert_eq!(
            conversation_target(&session, Some(("", ""))),
            Some(("deepseek".to_owned(), "m1".to_owned())),
            "an empty agent route never overrides the routed pair"
        );
    }

    #[test]
    fn reserved_tokens_prefer_the_envelope_cap_then_the_adapter_default() {
        let mut session = FakeSession::new();
        session.set_header("deepseek", "m1", 1_024);
        assert_eq!(reserved_completion_tokens(&session, Some(8_192)), 1_024);
        let bare = FakeSession::new();
        assert_eq!(reserved_completion_tokens(&bare, Some(8_192)), 8_192);
        assert_eq!(reserved_completion_tokens(&bare, None), 0);
    }

    #[test]
    fn unrouted_sessions_never_compact() {
        let mut session = FakeSession::new();
        session.seed_messages(5);
        let meter = FakeMeter::new(1_000);
        let summarize =
            &mut |input: &SummarizationInput| Ok::<_, CompactionFailure>(ok_summarize(input));
        let mut recover = no_recover();
        let mut capacity = capacity(262_144);
        let mut engine = deps(&meter, summarize, &mut recover, &mut capacity, None);
        let outcome = compact_if_needed(
            &mut session,
            &mut engine,
            &config(),
            CompactionTrigger::Pressure,
        )
        .expect("unrouted sessions return null");
        assert_eq!(outcome, None);
    }

    #[test]
    fn pressure_below_threshold_never_compacts() {
        let mut session = FakeSession::new();
        session.set_header("deepseek", "m1", 1_024);
        session.seed_messages(2);
        let meter = FakeMeter::new(10);
        let summarize =
            &mut |input: &SummarizationInput| Ok::<_, CompactionFailure>(ok_summarize(input));
        let mut recover = no_recover();
        let mut capacity = capacity(262_144);
        let mut engine = deps(&meter, summarize, &mut recover, &mut capacity, None);
        let outcome = compact_if_needed(
            &mut session,
            &mut engine,
            &config(),
            CompactionTrigger::Pressure,
        )
        .expect("under-threshold sessions return null");
        assert_eq!(outcome, None);
    }

    #[test]
    fn missing_capacity_rejects_with_the_target_key() {
        let mut session = FakeSession::new();
        session.set_header("deepseek", "m1", 1_024);
        session.seed_messages(4);
        let meter = FakeMeter::new(1_000);
        let summarize =
            &mut |input: &SummarizationInput| Ok::<_, CompactionFailure>(ok_summarize(input));
        let mut recover = no_recover();
        let cap = &mut |provider: &str, model: &str| Ok::<_, String>(no_capacity(provider, model));
        let mut engine = deps(&meter, summarize, &mut recover, cap, None);
        let error = compact_if_needed(
            &mut session,
            &mut engine,
            &config(),
            CompactionTrigger::Pressure,
        )
        .expect_err("no capacity");
        assert_eq!(
            error.target_key(),
            Some("deepseek/m1"),
            "the warned-once suppression key rides the failure"
        );
        assert_eq!(
            error.message(),
            "compaction-basic: no context capacity for deepseek/m1; configure \
             contextWindow on that adapter model"
        );
    }

    /// The dsh 0.4 pressure arm does not run the model-free prune pass;
    /// only context-overflow recovery prunes.
    #[test]
    fn pressure_does_not_run_the_prune_pass() {
        let mut session = FakeSession::new();
        session.set_header("deepseek", "m1", 1_024);
        session.seed_open_turn();
        session.seed_conversation(2);
        let mut meter = FakeMeter::new(60_000);
        meter.reprice_after_first_measure = Some(10);
        let pruned = std::cell::Cell::new(false);
        let summarize =
            &mut |input: &SummarizationInput| Ok::<_, CompactionFailure>(ok_summarize(input));
        let mut recover = no_recover();
        let mut cap = capacity(262_144);
        let mut prune = |_: &mut dyn crate::region::SessionView| {
            pruned.set(true);
            Ok(crate::pruner::PruneResult {
                pruned: Vec::new(),
                chars_removed: 0,
            })
        };
        let mut engine = deps(&meter, summarize, &mut recover, &mut cap, Some(&mut prune));
        let outcome = compact_if_needed(
            &mut session,
            &mut engine,
            &config(),
            CompactionTrigger::Pressure,
        )
        .expect("pressure compaction lands");
        assert!(outcome.is_some(), "the pressure arm compacts");
        assert!(!pruned.get(), "the pressure arm does not prune");
    }

    #[test]
    fn overflow_compacts_once_bypassing_the_threshold() {
        let mut session = FakeSession::new();
        session.set_header("deepseek", "m1", 1_024);
        session.seed_open_turn();
        session.seed_conversation(2);
        let meter = FakeMeter::new(10);
        let summarize =
            &mut |input: &SummarizationInput| Ok::<_, CompactionFailure>(ok_summarize(input));
        let mut recover = no_recover();
        let mut cap = capacity(262_144);
        let mut engine = deps(&meter, summarize, &mut recover, &mut cap, None);
        let outcome = compact_if_needed(
            &mut session,
            &mut engine,
            &config(),
            CompactionTrigger::ContextOverflow,
        )
        .expect("overflow compaction lands");
        let result: CompactionResult = outcome.expect("one compaction ran");
        let types: Vec<&str> = session
            .events()
            .iter()
            .map(fr_wire::SessionEvent::event_type)
            .collect();
        assert!(types.contains(&"compaction/start"));
        assert!(types.contains(&"compaction/summary"));
        assert!(types.contains(&"compaction/end"));
        assert!(result.start_seq.get() > 0);
    }

    #[test]
    fn pressure_retry_loop_exhausts_with_the_verbatim_error() {
        let mut session = FakeSession::new();
        session.set_header("deepseek", "m1", 1_024);
        session.seed_open_turn();
        session.seed_conversation(2);
        let meter = FakeMeter::new(60_000);
        let summarize =
            &mut |input: &SummarizationInput| Ok::<_, CompactionFailure>(ok_summarize(input));
        let mut recover = no_recover();
        let mut cap = capacity(262_144);
        let mut engine = deps(&meter, summarize, &mut recover, &mut cap, None);
        let error = compact_if_needed(
            &mut session,
            &mut engine,
            &config(),
            CompactionTrigger::Pressure,
        )
        .expect_err("the fixed-price meter never drops below the threshold");
        let default_config = config();
        let policy = crate::config::resolve_target_policy(&default_config, "deepseek", "m1");
        let spec = crate::config::resolve_compact_spec(&policy, 262_144, 1_024)
            .expect("fixture spec resolves");
        let final_total = session.surface_nodes().len() as u64 * 60_000;
        assert_eq!(
            error.message(),
            format!(
                "compaction still above threshold ({final_total} estimated tokens >= threshold {})",
                spec.threshold_tokens
            ),
            "the dsh still-above-threshold text pins verbatim"
        );
    }

    #[test]
    fn retention_policy_reaches_the_selection() {
        let resolved = resolve_config(&serde_json::json!({
            "retain-tokens": 50,
        }))
        .expect("configured retention resolves");
        assert_eq!(resolved.retention, ResolvedRetention::Tokens(50));
    }

    /// The manual face transacts standalone (`turn: null`, selected-span
    /// stability) and runs the durability flush before the result
    /// resolves (the dsh `compactNow` options shape).
    #[test]
    fn compact_now_transacts_standalone_and_flushes() {
        let mut session = FakeSession::new();
        session.seed_conversation(2);
        let meter = FakeMeter::new(10_000);
        let summarize =
            &mut |input: &SummarizationInput| Ok::<_, CompactionFailure>(ok_summarize(input));
        let mut recover = no_recover();
        let flushed = std::cell::Cell::new(false);
        let mut flush = || -> Result<(), String> {
            flushed.set(true);
            Ok(())
        };
        let mut region_deps = super::RegionDeps {
            meter: &meter,
            summarize,
            recover: &mut recover,
            file_text: &no_file,
        };
        let outcome = super::compact_now(
            &mut session,
            &mut region_deps,
            &config(),
            Some("cmd-1".to_owned()),
            Some(&mut flush),
        )
        .expect("manual compaction lands");
        let result: CompactionResult = outcome.expect("one compaction ran");
        assert_eq!(result.source_command_id.as_deref(), Some("cmd-1"));
        assert!(flushed.get(), "the flush ran inside the transaction");
        let start = session
            .events()
            .iter()
            .find(|event| event.event_type() == "compaction/start")
            .expect("start event");
        let start_data = serde_json::to_value(&start.data).expect("start data encodes");
        assert_eq!(
            start_data.get("turn"),
            Some(&serde_json::Value::Null),
            "the standalone bracket carries the wire-null owner"
        );
        assert_eq!(
            start_data.get("sourceCommandId"),
            Some(&serde_json::json!("cmd-1"))
        );
    }

    /// The no-range arm returns `Ok(None)` without touching the log or
    /// the flush (the dsh `compactNow` `null` outcome).
    #[test]
    fn compact_now_without_a_range_returns_null() {
        let mut session = FakeSession::new();
        let meter = FakeMeter::new(10_000);
        let summarize =
            &mut |input: &SummarizationInput| Ok::<_, CompactionFailure>(ok_summarize(input));
        let mut recover = no_recover();
        let mut flush = || -> Result<(), String> { Ok(()) };
        let mut region_deps = super::RegionDeps {
            meter: &meter,
            summarize,
            recover: &mut recover,
            file_text: &no_file,
        };
        let outcome = super::compact_now(
            &mut session,
            &mut region_deps,
            &config(),
            None,
            Some(&mut flush),
        )
        .expect("no range is not a failure");
        assert_eq!(outcome, None);
        assert!(session.events().is_empty(), "the log stayed untouched");
    }
}
