//! Load-time validation and routed-model policy resolution for the basic
//! compaction backend (dsh compaction-basic/src/config.ts 1:1).
//!
//! fr config keys are kebab-case (the dsh camelCase keys converted per the
//! naming rule), and the user-facing validation messages name the same keys
//! in kebab-case. The `resolveCompactSpec` diagnostics keep the dsh wording
//! verbatim where the words name computed or adapter quantities, not config
//! keys (`contextWindow`, `reservedCompletionTokens`, `retainTokens`).
//!
//! The dsh numeric discipline is mirrored exactly: config integers accept
//! any JSON number with a zero fractional part within the JS safe-integer
//! range, and the pressure math multiplies in `f64` and floors, so both
//! sides derive identical budgets from identical inputs.

use std::collections::HashSet;

use fr_wire::ids::SAFE_INTEGER_MAX;
use serde_json::Value;

use crate::types::ToolResultLimits;

/// Default request-pressure fraction for every routed model.
const DEFAULT_THRESHOLD_RATIO: f64 = 0.9;

/// Default tokens of the context window the pressure trigger keeps free.
const DEFAULT_HEADROOM_TOKENS: i64 = 32_768;

/// Default summary output cap when neither a cap nor a headroom is configured.
const DEFAULT_SUMMARY_TOKENS: i64 = 65_536;

/// Default verbatim-tail fraction for every routed model.
const DEFAULT_RETAIN_RATIO: f64 = 0.16;

/// Default window fraction capping a checkpoint's recent dialogue.
const DEFAULT_QUOTE_RATIO: f64 = 0.16;

/// Default absolute cap on that dialogue.
const DEFAULT_QUOTE_TOKENS: i64 = 32_768;

/// Default smallest output cap a summary request is sent with.
const DEFAULT_MIN_SUMMARY_TOKENS: i64 = 16_384;

/// Default budgets for cutting long tool arguments and results in a
/// checkpoint's recent dialogue and in a summary request that did not fit.
const DEFAULT_SUMMARY_TOOL_RESULT_LIMITS: ToolResultLimits = ToolResultLimits {
    threshold_chars: 2_048,
    head_chars: 1_536,
    tail_chars: 448,
};

/// Default most times one compaction drops its oldest messages from a
/// summary request that did not fit.
const DEFAULT_MAX_SUMMARY_OMISSIONS: i64 = 3;

/// Default consecutive failed step-boundary compactions before steps stop
/// requesting summaries.
const DEFAULT_MAX_PRESSURE_FAILURES: i64 = 3;

/// Default retries after canonical context overflow (`0` disables).
const DEFAULT_MAX_OVERFLOW_RETRIES: i64 = 1;

/// Code-point length of the pruner's cut marker (the dsh
/// `PRUNE_MARKER_CHARS`; the pruner's own marker is the source of truth and
/// a test compares the two).
const PRUNE_MARKER_CHARS: u64 = 39;

/// Complete public top-level configuration key set (the dsh
/// `POLICY_CONFIG_KEYS` fields plus the table-level keys; the exact-target
/// key set reuses the same policy fields, and the three pruner keys plus
/// the three spill keys join the one-crate namespace per PRD 4.5).
const BASIC_COMPACT_CONFIG_KEYS: [&str; 25] = [
    "threshold-ratio",
    "headroom-tokens",
    "retain-tail",
    "retain-ratio",
    "retain-tokens",
    "quote-ratio",
    "quote-tokens",
    "quote-before-summary",
    "include-failed-tool-calls",
    "summarization-provider",
    "summarization-model",
    "max-tokens",
    "min-summary-tokens",
    "max-summary-omissions",
    "summary-tool-result-limits",
    "max-pressure-failures",
    "max-overflow-retries",
    "model-policies",
    "auto",
    "threshold-chars",
    "head-chars",
    "tail-chars",
    "max-inline-tokens",
    "spill-root",
    "cleanup-period-days",
];

/// Complete exact-target override key set.
const MODEL_POLICY_KEYS: [&str; 19] = [
    "provider",
    "model",
    "threshold-ratio",
    "headroom-tokens",
    "retain-tail",
    "retain-ratio",
    "retain-tokens",
    "quote-ratio",
    "quote-tokens",
    "quote-before-summary",
    "include-failed-tool-calls",
    "summarization-provider",
    "summarization-model",
    "max-tokens",
    "min-summary-tokens",
    "max-summary-omissions",
    "summary-tool-result-limits",
    "max-pressure-failures",
    "max-overflow-retries",
];

/// Target-specific pressure configuration failure eligible for warning
/// suppression (the engine deduplicates one warning per `target_key`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TargetPressureConfigError {
    /// The exact provider/model route used as the warning key.
    pub target_key: String,
    message: String,
}

impl TargetPressureConfigError {
    /// Create one classified pressure-config failure.
    pub fn new(target_key: impl Into<String>, message: impl Into<String>) -> Self {
        Self {
            target_key: target_key.into(),
            message: message.into(),
        }
    }

    /// The actionable configuration failure detail.
    #[must_use]
    pub fn message(&self) -> &str {
        &self.message
    }
}

impl std::fmt::Display for TargetPressureConfigError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.message)
    }
}

impl std::error::Error for TargetPressureConfigError {}

/// Exactly one validated retention form (dsh `ResolvedRetention`; the dsh
/// `retainRatio | retainTokens` discriminated union).
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum ResolvedRetention {
    /// Recent context retained as a fraction of the message budget.
    Ratio(f64),
    /// Absolute recent-context budget in tokens.
    Tokens(i64),
}

/// The exact routed provider/model pair a policy targets (dsh
/// `Pick<LlmCallConfig, 'provider' | 'model'>`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RouteTarget {
    /// Registered provider route.
    pub provider: String,
    /// Exact routed model id.
    pub model: String,
}

/// A partial tool-result cut budget (dsh `Partial<ToolResultLimits>`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct PartialToolResultLimits {
    /// Text length above which the middle of a result is cut.
    pub threshold_chars: Option<u64>,
    /// Leading characters kept.
    pub head_chars: Option<u64>,
    /// Trailing characters kept.
    pub tail_chars: Option<u64>,
}

/// One exact provider/model override, validated (dsh
/// `ModelCompactPolicyConfig`; the retention alternatives collapse into
/// [`ResolvedRetention`]).
#[derive(Debug, Clone, PartialEq)]
pub struct ModelCompactPolicyConfig {
    /// Registered provider route to match.
    pub provider: String,
    /// Exact routed model id to match within `provider`.
    pub model: String,
    /// Window fraction override.
    pub threshold_ratio: Option<f64>,
    /// Pressure headroom override.
    pub headroom_tokens: Option<i64>,
    /// Whether to keep the newest messages after the checkpoint.
    pub retain_tail: Option<bool>,
    /// Retention override, in whichever form the config declared.
    pub retention: Option<ResolvedRetention>,
    /// Recent-dialogue window fraction override.
    pub quote_ratio: Option<f64>,
    /// Recent-dialogue absolute cap override.
    pub quote_tokens: Option<i64>,
    /// Whether to place the quoted dialogue before the summary.
    pub quote_before_summary: Option<bool>,
    /// Whether to record tool calls whose result is an error.
    pub include_failed_tool_calls: Option<bool>,
    /// Summary provider override; set together with the model.
    pub summarization_provider: Option<String>,
    /// Summary model override; set together with the provider.
    pub summarization_model: Option<String>,
    /// Summary generation cap override.
    pub max_tokens: Option<i64>,
    /// Smallest summary output cap override.
    pub min_summary_tokens: Option<i64>,
    /// Most summary-request omissions override.
    pub max_summary_omissions: Option<i64>,
    /// Summary tool-result cut budgets override.
    pub summary_tool_result_limits: Option<PartialToolResultLimits>,
    /// Consecutive pressure-failure limit override.
    pub max_pressure_failures: Option<i64>,
    /// Overflow recovery retries override.
    pub max_overflow_retries: Option<i64>,
}

/// Validated immutable config whose target-specific defaults remain
/// unresolved (dsh `ResolvedConfig`).
#[derive(Debug, Clone, PartialEq)]
#[expect(
    clippy::struct_excessive_bools,
    reason = "the dsh ResolvedConfig carries independent boolean policy flags; collapsing them into an enum would obscure the config face"
)]
pub struct ResolvedConfig {
    /// Window fraction for pressure.
    pub threshold_ratio: f64,
    /// Pressure headroom kept free of the context window.
    pub headroom_tokens: i64,
    /// Whether to keep the newest messages after the checkpoint.
    pub retain_tail: bool,
    /// The service-wide retention form.
    pub retention: ResolvedRetention,
    /// Window fraction capping a checkpoint's recent dialogue.
    pub quote_ratio: f64,
    /// Absolute cap on that dialogue.
    pub quote_tokens: i64,
    /// Whether to place the quoted dialogue before the summary.
    pub quote_before_summary: bool,
    /// Whether to record tool calls whose result is an error.
    pub include_failed_tool_calls: bool,
    /// Default summary provider; empty inherits the conversation target.
    pub summarization_provider: String,
    /// Default summary model; empty inherits the conversation target.
    pub summarization_model: String,
    /// Summary generation cap.
    pub max_tokens: i64,
    /// Smallest output cap a summary request is sent with.
    pub min_summary_tokens: i64,
    /// Most times one compaction drops its oldest messages from a summary
    /// request that did not fit.
    pub max_summary_omissions: i64,
    /// Budgets for cutting long tool arguments and results.
    pub summary_tool_result_limits: ToolResultLimits,
    /// Consecutive failed step-boundary compactions before steps stop
    /// requesting summaries.
    pub max_pressure_failures: i64,
    /// Maximum retries after canonical context overflow.
    pub max_overflow_retries: i64,
    /// Validated exact-target overrides, in declaration order.
    pub model_policies: Vec<ModelCompactPolicyConfig>,
    /// Whether automatic step-boundary listeners are enabled.
    pub auto: bool,
    /// Validated pruner budgets (the dsh `ToolResultPruneConfig`; the
    /// keys join the one-crate namespace per PRD 4.5).
    pub prune: crate::pruner::PruneConfig,
    /// The spill-policy cap (`max-inline-tokens`); `None` leaves the
    /// spill-policy inert (the dsh apply's omitted-config early return).
    pub spill_max_inline_tokens: Option<u64>,
    /// The spill root (`spill-root`); `None` uses the private default
    /// under the OS temp dir (the dsh `root`).
    pub spill_root: Option<String>,
    /// Days after which a spill file is sweep-eligible (`cleanup-period-days`,
    /// default 30; `0` disables the sweep entirely — the dsh
    /// `cleanupPeriodDays`).
    pub spill_cleanup_period_days: u64,
}

/// Fully merged policy for one routed conversation target, before capacity
/// scaling (dsh `ResolvedTargetPolicy`).
#[derive(Debug, Clone, PartialEq)]
pub struct ResolvedTargetPolicy {
    /// The matched route.
    pub target: RouteTarget,
    /// Merged window fraction for pressure.
    pub threshold_ratio: f64,
    /// Merged pressure headroom.
    pub headroom_tokens: i64,
    /// Merged retain-tail flag.
    pub retain_tail: bool,
    /// Merged retention form.
    pub retention: ResolvedRetention,
    /// Merged recent-dialogue window fraction.
    pub quote_ratio: f64,
    /// Merged recent-dialogue absolute cap.
    pub quote_tokens: i64,
    /// Merged quote-before-summary flag.
    pub quote_before_summary: bool,
    /// Merged include-failed-tool-calls flag.
    pub include_failed_tool_calls: bool,
    /// Merged summary provider.
    pub summarization_provider: String,
    /// Merged summary model.
    pub summarization_model: String,
    /// Merged summary generation cap.
    pub max_tokens: i64,
    /// Merged smallest summary output cap.
    pub min_summary_tokens: i64,
    /// Merged summary-request omission limit.
    pub max_summary_omissions: i64,
    /// Merged summary tool-result cut budgets.
    pub summary_tool_result_limits: ToolResultLimits,
    /// Merged pressure-failure limit.
    pub max_pressure_failures: i64,
    /// Merged overflow recovery retries.
    pub max_overflow_retries: i64,
}

/// One routed model's concrete pressure and retention budgets (dsh
/// `ResolvedCompactSpec`).
#[derive(Debug, Clone, PartialEq)]
pub struct ResolvedCompactSpec {
    /// The matched route.
    pub target: RouteTarget,
    /// Adapter-declared full window.
    pub context_window: i64,
    /// Whether to keep the newest messages after the checkpoint.
    pub retain_tail: bool,
    /// Merged window fraction for pressure.
    pub threshold_ratio: f64,
    /// Pressure trigger budget.
    pub threshold_tokens: i64,
    /// Verbatim-tail retention budget (`0` without `retain_tail`).
    pub retain_tokens: i64,
    /// Recent-dialogue budget a checkpoint may quote (`0` with `retain_tail`).
    pub quote_tokens: i64,
    /// Whether to place the quoted dialogue before the summary.
    pub quote_before_summary: bool,
    /// Whether to record tool calls whose result is an error.
    pub include_failed_tool_calls: bool,
    /// Merged summary provider.
    pub summarization_provider: String,
    /// Merged summary model.
    pub summarization_model: String,
    /// Merged summary generation cap.
    pub max_tokens: i64,
    /// Merged smallest summary output cap.
    pub min_summary_tokens: i64,
    /// Merged summary-request omission limit.
    pub max_summary_omissions: i64,
    /// Merged summary tool-result cut budgets.
    pub summary_tool_result_limits: ToolResultLimits,
    /// Merged pressure-failure limit.
    pub max_pressure_failures: i64,
    /// Merged overflow recovery retries.
    pub max_overflow_retries: i64,
}

/// Resolve and validate service defaults plus exact-target partial
/// overrides.
///
/// A `Value::Null` config maps to the dsh `config = {}` default parameter
/// (the loader face never produces other non-object shapes).
///
/// # Errors
///
/// Returns the dsh verbatim failure text (kebab-case keys) for unknown
/// keys, malformed values, invariant violations, and duplicate policies.
#[expect(
    clippy::too_many_lines,
    reason = "the dsh resolveConfig port stays one ordered validation-and-merge pass"
)]
pub fn resolve_config(config: &Value) -> Result<ResolvedConfig, String> {
    let empty = serde_json::Map::new();
    let map = match config {
        Value::Object(map) => map,
        _ => &empty,
    };
    validate_keys(map, &BASIC_COMPACT_CONFIG_KEYS, "BasicCompactionConfig")?;
    let defaults = parse_policy(map, "BasicCompactionConfig")?;
    if let Some(auto) = map.get("auto")
        && !auto.is_boolean()
    {
        return Err("BasicCompactionConfig: auto must be a boolean".to_owned());
    }

    let headroom_tokens = defaults.headroom_tokens.unwrap_or(DEFAULT_HEADROOM_TOKENS);
    let max_tokens = match map.get("max-tokens") {
        Some(value) => assert_positive_integer("BasicCompactionConfig.max-tokens", value)?,
        None => defaults.headroom_tokens.unwrap_or(DEFAULT_SUMMARY_TOKENS),
    };
    if max_tokens <= 0 {
        return Err(format!(
            "BasicCompactionConfig.max-tokens (explicit or from headroom-tokens) \
             ({max_tokens}) must be a positive integer"
        ));
    }
    let threshold_ratio = defaults.threshold_ratio.unwrap_or(DEFAULT_THRESHOLD_RATIO);
    let retain_tail = defaults.retain_tail.unwrap_or(false);
    let retention = defaults
        .retention
        .unwrap_or(ResolvedRetention::Ratio(DEFAULT_RETAIN_RATIO));
    if retain_tail {
        validate_ratio_retention(threshold_ratio, retention, "BasicCompactionConfig")?;
    }
    let quote_ratio = defaults.quote_ratio.unwrap_or(DEFAULT_QUOTE_RATIO);
    let quote_tokens = defaults.quote_tokens.unwrap_or(DEFAULT_QUOTE_TOKENS);
    let quote_before_summary = defaults.quote_before_summary.unwrap_or(false);
    let include_failed_tool_calls = defaults.include_failed_tool_calls.unwrap_or(false);
    let min_summary_tokens = resolve_min_summary_tokens(
        "BasicCompactionConfig",
        defaults.min_summary_tokens,
        max_tokens,
    )?;
    let max_summary_omissions = defaults
        .max_summary_omissions
        .unwrap_or(DEFAULT_MAX_SUMMARY_OMISSIONS);
    let summary_tool_result_limits = merge_tool_result_limits(
        DEFAULT_SUMMARY_TOOL_RESULT_LIMITS,
        defaults.summary_tool_result_limits,
    );
    assert_tool_result_limits_fit("BasicCompactionConfig", summary_tool_result_limits)?;
    let max_pressure_failures = defaults
        .max_pressure_failures
        .unwrap_or(DEFAULT_MAX_PRESSURE_FAILURES);
    let max_overflow_retries = defaults
        .max_overflow_retries
        .unwrap_or(DEFAULT_MAX_OVERFLOW_RETRIES);

    let model_policies = resolve_model_policies(map.get("model-policies"))?;
    let mut resolved_policies = Vec::with_capacity(model_policies.len());
    for (index, policy) in model_policies.into_iter().enumerate() {
        let name = format!("BasicCompactionConfig: model-policies[{index}]");
        let mut policy = policy;
        if policy.max_tokens.is_none()
            && map.get("max-tokens").is_none()
            && policy.headroom_tokens.is_some()
        {
            policy.max_tokens = policy.headroom_tokens;
        }
        let policy_max_tokens = policy.max_tokens.unwrap_or(max_tokens);
        if policy_max_tokens <= 0 {
            return Err(format!(
                "BasicCompactionConfig: model-policies[{index}].max-tokens \
                 (explicit or from headroom-tokens) ({policy_max_tokens}) must be \
                 a positive integer"
            ));
        }
        if policy.retain_tail.unwrap_or(retain_tail) {
            validate_ratio_retention(
                policy.threshold_ratio.unwrap_or(threshold_ratio),
                policy.retention.unwrap_or(retention),
                &name,
            )?;
        }
        policy.min_summary_tokens = Some(resolve_min_summary_tokens(
            &name,
            policy.min_summary_tokens.or(defaults.min_summary_tokens),
            policy_max_tokens,
        )?);
        assert_tool_result_limits_fit(
            &name,
            merge_tool_result_limits(
                summary_tool_result_limits,
                policy.summary_tool_result_limits,
            ),
        )?;
        resolved_policies.push(policy);
    }

    let prune = resolve_prune_config(map)?;
    let spill = resolve_spill_config(map)?;
    Ok(ResolvedConfig {
        threshold_ratio,
        headroom_tokens,
        retain_tail,
        retention,
        quote_ratio,
        quote_tokens,
        quote_before_summary,
        include_failed_tool_calls,
        summarization_provider: defaults.summarization_provider.unwrap_or_default(),
        summarization_model: defaults.summarization_model.unwrap_or_default(),
        max_tokens,
        min_summary_tokens,
        max_summary_omissions,
        summary_tool_result_limits,
        max_pressure_failures,
        max_overflow_retries,
        model_policies: resolved_policies,
        auto: map.get("auto").and_then(Value::as_bool).unwrap_or(true),
        prune,
        spill_max_inline_tokens: spill.0,
        spill_root: spill.1,
        spill_cleanup_period_days: spill.2,
    })
}

/// Resolves the spill keys (the dsh `spill-policy` cap and the dsh
/// `spill-local` backend config in the one-crate namespace; the dsh
/// verbatim refusal text keeps its plugin prefix). Defaults: the policy
/// stays inert when the cap is omitted; the sweep defaults to 30 days,
/// `0` disables it.
fn resolve_spill_config(
    map: &serde_json::Map<String, Value>,
) -> Result<(Option<u64>, Option<String>, u64), String> {
    let max_inline_tokens = match map.get("max-inline-tokens") {
        Some(value) => {
            // The dsh verbatim refusal keeps its skeleton (the kebab key
            // and the trailing `(got N)` clause included).
            let number = value.as_u64().ok_or_else(|| {
                format!(
                    "spill-policy: max-inline-tokens must be a non-negative integer (got {value})"
                )
            })?;
            Some(number)
        }
        None => None,
    };
    let root = match map.get("spill-root") {
        Some(value) => {
            let text = value
                .as_str()
                .ok_or_else(|| "spill-local: spill-root must be a string".to_owned())?;
            Some(text.to_owned())
        }
        None => None,
    };
    let cleanup_days = match map.get("cleanup-period-days") {
        Some(value) => non_negative_integer("spill-local: cleanup-period-days", value)?,
        None => 30,
    };
    Ok((max_inline_tokens, root, cleanup_days))
}

/// Resolves and validates the pruner budgets (the dsh
/// `ToolResultPruneConfig.resolveConfig` with the fr kebab keys; the
/// per-config diagnostic prefix stays verbatim). Defaults: 8192 / 4096
/// / 1024 code points; head + marker + tail must fit the threshold.
fn resolve_prune_config(
    map: &serde_json::Map<String, Value>,
) -> Result<crate::pruner::PruneConfig, String> {
    const DEFAULT_THRESHOLD_CHARS: u64 = 8_192;
    const DEFAULT_HEAD_CHARS: u64 = 4_096;
    const DEFAULT_TAIL_CHARS: u64 = 1_024;

    let threshold = match map.get("threshold-chars") {
        Some(value) => positive_integer("ToolResultPruneConfig: threshold-chars", value)?,
        None => DEFAULT_THRESHOLD_CHARS,
    };
    let head = match map.get("head-chars") {
        Some(value) => non_negative_integer("ToolResultPruneConfig: head-chars", value)?,
        None => DEFAULT_HEAD_CHARS,
    };
    let tail = match map.get("tail-chars") {
        Some(value) => non_negative_integer("ToolResultPruneConfig: tail-chars", value)?,
        None => DEFAULT_TAIL_CHARS,
    };
    let emitted = head + code_point_length(crate::pruner::PRUNE_MARKER) as u64 + tail;
    if emitted > threshold {
        return Err(format!(
            "ToolResultPruneConfig: head-chars + marker + tail-chars ({emitted}) \
             must be at most threshold-chars ({threshold})"
        ));
    }
    Ok(crate::pruner::PruneConfig {
        threshold_chars: threshold,
        head_chars: head,
        tail_chars: tail,
    })
}

/// `Number.isInteger(value) && value > 0`.
fn positive_integer(name: &str, value: &Value) -> Result<u64, String> {
    value.as_u64().map_or_else(
        || Err(format!("{name} ({value}) must be a positive integer")),
        |number| {
            if number == 0 {
                Err(format!("{name} (0) must be a positive integer"))
            } else {
                Ok(number)
            }
        },
    )
}

/// `Number.isInteger(value) && value >= 0`.
fn non_negative_integer(name: &str, value: &Value) -> Result<u64, String> {
    value.as_u64().map_or_else(
        || Err(format!("{name} ({value}) must be a non-negative integer")),
        Ok,
    )
}

/// Counts Unicode code points (the dsh `codePointLength` walk).
fn code_point_length(text: &str) -> usize {
    text.chars().count()
}

/// Merge the exact provider/model override over the validated default
/// policy (detached result before model-capacity scaling).
#[must_use]
pub fn resolve_target_policy(
    config: &ResolvedConfig,
    provider: &str,
    model: &str,
) -> ResolvedTargetPolicy {
    let override_policy = config
        .model_policies
        .iter()
        .find(|policy| policy.provider == provider && policy.model == model);
    ResolvedTargetPolicy {
        target: RouteTarget {
            provider: provider.to_owned(),
            model: model.to_owned(),
        },
        threshold_ratio: override_policy
            .and_then(|policy| policy.threshold_ratio)
            .unwrap_or(config.threshold_ratio),
        headroom_tokens: override_policy
            .and_then(|policy| policy.headroom_tokens)
            .unwrap_or(config.headroom_tokens),
        retain_tail: override_policy
            .and_then(|policy| policy.retain_tail)
            .unwrap_or(config.retain_tail),
        retention: override_policy
            .and_then(|policy| policy.retention)
            .unwrap_or(config.retention),
        quote_ratio: override_policy
            .and_then(|policy| policy.quote_ratio)
            .unwrap_or(config.quote_ratio),
        quote_tokens: override_policy
            .and_then(|policy| policy.quote_tokens)
            .unwrap_or(config.quote_tokens),
        quote_before_summary: override_policy
            .and_then(|policy| policy.quote_before_summary)
            .unwrap_or(config.quote_before_summary),
        include_failed_tool_calls: override_policy
            .and_then(|policy| policy.include_failed_tool_calls)
            .unwrap_or(config.include_failed_tool_calls),
        summarization_provider: override_policy
            .and_then(|policy| policy.summarization_provider.clone())
            .unwrap_or_else(|| config.summarization_provider.clone()),
        summarization_model: override_policy
            .and_then(|policy| policy.summarization_model.clone())
            .unwrap_or_else(|| config.summarization_model.clone()),
        max_tokens: override_policy
            .and_then(|policy| policy.max_tokens)
            .unwrap_or(config.max_tokens),
        min_summary_tokens: override_policy
            .and_then(|policy| policy.min_summary_tokens)
            .unwrap_or(config.min_summary_tokens),
        max_summary_omissions: override_policy
            .and_then(|policy| policy.max_summary_omissions)
            .unwrap_or(config.max_summary_omissions),
        summary_tool_result_limits: merge_tool_result_limits(
            config.summary_tool_result_limits,
            override_policy.and_then(|policy| policy.summary_tool_result_limits),
        ),
        max_pressure_failures: override_policy
            .and_then(|policy| policy.max_pressure_failures)
            .unwrap_or(config.max_pressure_failures),
        max_overflow_retries: override_policy
            .and_then(|policy| policy.max_overflow_retries)
            .unwrap_or(config.max_overflow_retries),
    }
}

/// Scale one routed policy into concrete token budgets for its model
/// capacity.
///
/// Pressure is capped by both the window fraction and the window less
/// compaction headroom; the routed output reservation is not deducted.
/// Unless a summarization model is configured, the room above that trigger
/// must give a summary request `minSummaryTokens` of output. With
/// `retainTail` a retention ratio scales the window less the output
/// reservation; without it the recent-dialogue cap scales with the full
/// window.
///
/// # Errors
///
/// Returns the dsh verbatim [`TargetPressureConfigError`] when the window
/// or reservation is invalid, the headroom exhausts the pressure budget,
/// the trigger leaves a summary less than `minSummaryTokens` of output, or
/// the resolved retention reaches the pressure threshold.
#[expect(
    clippy::too_many_lines,
    reason = "the dsh resolveCompactSpec port keeps its validation, threshold, summary-room, and retention checks in one ordered function"
)]
pub fn resolve_compact_spec(
    policy: &ResolvedTargetPolicy,
    context_window: i64,
    reserved_completion_tokens: i64,
) -> Result<ResolvedCompactSpec, TargetPressureConfigError> {
    let target_key = format!("{}/{}", policy.target.provider, policy.target.model);
    let fail = |message: String| TargetPressureConfigError::new(target_key.clone(), message);
    if context_window <= 0 {
        return Err(fail(format!(
            "BasicCompactionConfig: contextWindow ({context_window}) must be a \
             positive integer"
        )));
    }
    if reserved_completion_tokens < 0 {
        return Err(fail(format!(
            "BasicCompactionConfig: reservedCompletionTokens \
             ({reserved_completion_tokens}) must be a non-negative integer"
        )));
    }
    let pressure_budget_tokens = context_window - policy.headroom_tokens;
    if pressure_budget_tokens <= 0 {
        return Err(fail(format!(
            "compaction-basic: {target_key} keeps {} headroom tokens free \
             of its {context_window}-token context window, leaving no pressure \
             budget; reduce compaction headroomTokens or configure a larger \
             adapter model contextWindow",
            policy.headroom_tokens
        )));
    }
    #[expect(
        clippy::cast_precision_loss,
        clippy::cast_possible_truncation,
        reason = "dsh does this math in JS Numbers (f64) and floors it; the budgets stay far below 2^53 and the floor is the specified truncation"
    )]
    let threshold_tokens = ((context_window as f64) * policy.threshold_ratio)
        .min(pressure_budget_tokens as f64)
        .floor() as i64;
    if policy.summarization_provider.is_empty() {
        let summary_tokens = fr_llm::output_cap::fitted_output_cap(
            policy.max_tokens,
            context_window,
            threshold_tokens,
        );
        if summary_tokens < policy.min_summary_tokens {
            return Err(fail(format!(
                "compaction-basic: {target_key} compacts at {threshold_tokens} tokens of its \
                 {context_window}-token context window, which leaves a summary at most \
                 {summary_tokens} output tokens, fewer than minSummaryTokens ({}); raise \
                 compaction headroomTokens, lower thresholdRatio, or lower minSummaryTokens",
                policy.min_summary_tokens
            )));
        }
    }
    let retain_tokens = if policy.retain_tail {
        let tokens = match policy.retention {
            ResolvedRetention::Tokens(tokens) => tokens,
            ResolvedRetention::Ratio(ratio) => {
                let message_budget_tokens = context_window - reserved_completion_tokens;
                if message_budget_tokens <= 0 {
                    return Err(fail(format!(
                        "compaction-basic: {target_key} reserves {reserved_completion_tokens} \
                         completion tokens of its {context_window}-token context window, \
                         leaving no message budget for retainRatio; configure the adapter \
                         model's contextWindow above the effective request maxTokens, or set \
                         retainTokens"
                    )));
                }
                #[expect(
                    clippy::cast_precision_loss,
                    clippy::cast_possible_truncation,
                    reason = "dsh does this math in JS Numbers (f64) and floors it; the budgets stay far below 2^53 and the floor is the specified truncation"
                )]
                {
                    (message_budget_tokens as f64 * ratio).floor() as i64
                }
            }
        };
        if tokens >= threshold_tokens {
            return Err(fail(format!(
                "BasicCompactionConfig: {}/{} retainTokens ({tokens}) must be \
                 less than threshold tokens {threshold_tokens}",
                policy.target.provider, policy.target.model
            )));
        }
        tokens
    } else {
        0
    };
    let quote_tokens = resolve_quote_tokens(policy, Some(context_window));
    Ok(ResolvedCompactSpec {
        target: policy.target.clone(),
        context_window,
        retain_tail: policy.retain_tail,
        threshold_ratio: policy.threshold_ratio,
        threshold_tokens,
        retain_tokens,
        quote_tokens,
        quote_before_summary: policy.quote_before_summary,
        include_failed_tool_calls: policy.include_failed_tool_calls,
        summarization_provider: policy.summarization_provider.clone(),
        summarization_model: policy.summarization_model.clone(),
        max_tokens: policy.max_tokens,
        min_summary_tokens: policy.min_summary_tokens,
        max_summary_omissions: policy.max_summary_omissions,
        summary_tool_result_limits: policy.summary_tool_result_limits,
        max_pressure_failures: policy.max_pressure_failures,
        max_overflow_retries: policy.max_overflow_retries,
    })
}

/// Scale the recent-dialogue caps to one context window (dsh
/// `resolveQuoteTokens`): the smaller cap in tokens, the absolute cap alone
/// without a window, or `0` with `retain_tail`.
#[must_use]
#[expect(
    clippy::cast_precision_loss,
    clippy::cast_possible_truncation,
    reason = "dsh does this math in JS Numbers (f64) and floors it; the budgets stay far below 2^53 and the floor is the specified truncation"
)]
pub fn resolve_quote_tokens(policy: &ResolvedTargetPolicy, context_window: Option<i64>) -> i64 {
    if policy.retain_tail {
        return 0;
    }
    context_window.map_or(policy.quote_tokens, |window| {
        policy
            .quote_tokens
            .min((window as f64 * policy.quote_ratio).floor() as i64)
    })
}

/// Resolve the smallest summary output cap: `min(16384, max_tokens)` by
/// default; an explicit value must not exceed `max_tokens`.
fn resolve_min_summary_tokens(
    name: &str,
    configured: Option<i64>,
    max_tokens: i64,
) -> Result<i64, String> {
    match configured {
        None => Ok(DEFAULT_MIN_SUMMARY_TOKENS.min(max_tokens)),
        Some(value) if value > max_tokens => Err(format!(
            "{name}.min-summary-tokens ({value}) must not exceed max-tokens ({max_tokens})"
        )),
        Some(value) => Ok(value),
    }
}

/// Merge one partial tool-result cut budget over a base.
fn merge_tool_result_limits(
    base: ToolResultLimits,
    override_limits: Option<PartialToolResultLimits>,
) -> ToolResultLimits {
    override_limits.map_or(base, |partial| ToolResultLimits {
        threshold_chars: partial.threshold_chars.unwrap_or(base.threshold_chars),
        head_chars: partial.head_chars.unwrap_or(base.head_chars),
        tail_chars: partial.tail_chars.unwrap_or(base.tail_chars),
    })
}

/// Reject budgets the pruner refuses when a summary request needs the cut:
/// the kept head, the marker, and the kept tail together must not exceed
/// the threshold.
fn assert_tool_result_limits_fit(name: &str, limits: ToolResultLimits) -> Result<(), String> {
    let kept_chars = limits.head_chars + PRUNE_MARKER_CHARS + limits.tail_chars;
    if kept_chars > limits.threshold_chars {
        return Err(format!(
            "{name}.summary-tool-result-limits: head-chars + marker + tail-chars \
             ({kept_chars}) must be at most threshold-chars ({})",
            limits.threshold_chars
        ));
    }
    Ok(())
}

/// The validated-and-extracted common policy fields of one scope.
struct ParsedPolicy {
    threshold_ratio: Option<f64>,
    headroom_tokens: Option<i64>,
    retain_tail: Option<bool>,
    retention: Option<ResolvedRetention>,
    quote_ratio: Option<f64>,
    quote_tokens: Option<i64>,
    quote_before_summary: Option<bool>,
    include_failed_tool_calls: Option<bool>,
    summarization_provider: Option<String>,
    summarization_model: Option<String>,
    max_tokens: Option<i64>,
    min_summary_tokens: Option<i64>,
    max_summary_omissions: Option<i64>,
    summary_tool_result_limits: Option<PartialToolResultLimits>,
    max_pressure_failures: Option<i64>,
    max_overflow_retries: Option<i64>,
}

/// Validate the fields common to defaults and exact-target partial
/// overrides, extracting the values in the same pass (dsh `validatePolicy`
/// plus the extraction its callers repeat).
#[expect(
    clippy::too_many_lines,
    reason = "the dsh validatePolicy port validates every policy key in one ordered pass"
)]
fn parse_policy(
    config: &serde_json::Map<String, Value>,
    name: &str,
) -> Result<ParsedPolicy, String> {
    let threshold_ratio = match config.get("threshold-ratio") {
        Some(value) => Some(assert_ratio(&format!("{name}.threshold-ratio"), value)?),
        None => None,
    };
    let headroom_tokens = match config.get("headroom-tokens") {
        Some(value) => Some(assert_non_negative_integer(
            &format!("{name}.headroom-tokens"),
            value,
        )?),
        None => None,
    };
    let retain_tail = match config.get("retain-tail") {
        Some(value) => Some(assert_boolean(&format!("{name}.retain-tail"), value)?),
        None => None,
    };
    let retain_ratio = match config.get("retain-ratio") {
        Some(value) => Some(assert_ratio(&format!("{name}.retain-ratio"), value)?),
        None => None,
    };
    let retain_tokens = match config.get("retain-tokens") {
        Some(value) => Some(assert_non_negative_integer(
            &format!("{name}.retain-tokens"),
            value,
        )?),
        None => None,
    };
    if retain_ratio.is_some() && retain_tokens.is_some() {
        return Err(format!(
            "{name}: retain-ratio and retain-tokens are mutually exclusive"
        ));
    }
    let quote_ratio = match config.get("quote-ratio") {
        Some(value) => Some(assert_ratio(&format!("{name}.quote-ratio"), value)?),
        None => None,
    };
    let quote_tokens = match config.get("quote-tokens") {
        Some(value) => Some(assert_non_negative_integer(
            &format!("{name}.quote-tokens"),
            value,
        )?),
        None => None,
    };
    let quote_before_summary = match config.get("quote-before-summary") {
        Some(value) => Some(assert_boolean(
            &format!("{name}.quote-before-summary"),
            value,
        )?),
        None => None,
    };
    let include_failed_tool_calls = match config.get("include-failed-tool-calls") {
        Some(value) => Some(assert_boolean(
            &format!("{name}.include-failed-tool-calls"),
            value,
        )?),
        None => None,
    };
    let max_tokens = match config.get("max-tokens") {
        Some(value) => Some(assert_positive_integer(
            &format!("{name}.max-tokens"),
            value,
        )?),
        None => None,
    };
    let min_summary_tokens = match config.get("min-summary-tokens") {
        Some(value) => Some(assert_positive_integer(
            &format!("{name}.min-summary-tokens"),
            value,
        )?),
        None => None,
    };
    let max_summary_omissions = match config.get("max-summary-omissions") {
        Some(value) => Some(assert_non_negative_integer(
            &format!("{name}.max-summary-omissions"),
            value,
        )?),
        None => None,
    };
    let summary_tool_result_limits = match config.get("summary-tool-result-limits") {
        Some(value) => Some(parse_tool_result_limits(
            &format!("{name}.summary-tool-result-limits"),
            value,
        )?),
        None => None,
    };
    let max_pressure_failures = match config.get("max-pressure-failures") {
        Some(value) => Some(assert_positive_integer(
            &format!("{name}.max-pressure-failures"),
            value,
        )?),
        None => None,
    };
    let max_overflow_retries = match config.get("max-overflow-retries") {
        Some(value) => Some(assert_non_negative_integer(
            &format!("{name}.max-overflow-retries"),
            value,
        )?),
        None => None,
    };
    let summarization_provider = parse_optional_string(
        &format!("{name}.summarization-provider"),
        config.get("summarization-provider"),
    )?;
    let summarization_model = parse_optional_string(
        &format!("{name}.summarization-model"),
        config.get("summarization-model"),
    )?;
    validate_summarization_pair(
        name,
        summarization_provider.as_deref(),
        summarization_model.as_deref(),
    )?;
    let retention = match (retain_tokens, retain_ratio) {
        (Some(tokens), _) => Some(ResolvedRetention::Tokens(tokens)),
        (None, Some(ratio)) => Some(ResolvedRetention::Ratio(ratio)),
        (None, None) => None,
    };
    Ok(ParsedPolicy {
        threshold_ratio,
        headroom_tokens,
        retain_tail,
        retention,
        quote_ratio,
        quote_tokens,
        quote_before_summary,
        include_failed_tool_calls,
        summarization_provider,
        summarization_model,
        max_tokens,
        min_summary_tokens,
        max_summary_omissions,
        summary_tool_result_limits,
        max_pressure_failures,
        max_overflow_retries,
    })
}

/// Parse one `summary-tool-result-limits` object (dsh
/// `validatePolicy`'s nested checks).
fn parse_tool_result_limits(name: &str, value: &Value) -> Result<PartialToolResultLimits, String> {
    let Some(map) = value.as_object() else {
        return Err(format!("{name} must be an object"));
    };
    let threshold_chars = match map.get("threshold-chars") {
        Some(value) => Some(positive_integer(&format!("{name}.threshold-chars"), value)?),
        None => None,
    };
    let head_chars = match map.get("head-chars") {
        Some(value) => Some(non_negative_integer(&format!("{name}.head-chars"), value)?),
        None => None,
    };
    let tail_chars = match map.get("tail-chars") {
        Some(value) => Some(non_negative_integer(&format!("{name}.tail-chars"), value)?),
        None => None,
    };
    Ok(PartialToolResultLimits {
        threshold_chars,
        head_chars,
        tail_chars,
    })
}

/// Require one scope to omit, clear, or replace the summarization target as
/// a pair.
fn validate_summarization_pair(
    name: &str,
    provider: Option<&str>,
    model: Option<&str>,
) -> Result<(), String> {
    let (Some(provider), Some(model)) = (provider, model) else {
        if provider.is_none() && model.is_none() {
            return Ok(());
        }
        return Err(format!(
            "{name}: summarization-provider and summarization-model must be set \
             together as an empty or non-empty pair"
        ));
    };
    if provider.is_empty() != model.is_empty() {
        return Err(format!(
            "{name}: summarization-provider and summarization-model must be set \
             together as an empty or non-empty pair"
        ));
    }
    Ok(())
}

/// Validate, detach, and reject duplicate exact-target policies (dsh
/// `resolveModelPolicies`).
fn resolve_model_policies(
    configured: Option<&Value>,
) -> Result<Vec<ModelCompactPolicyConfig>, String> {
    let Some(configured) = configured else {
        return Ok(Vec::new());
    };
    let Some(list) = configured.as_array() else {
        return Err("BasicCompactionConfig: model-policies must be an array".to_owned());
    };
    let mut seen = HashSet::new();
    let mut policies = Vec::with_capacity(list.len());
    for (index, source) in list.iter().enumerate() {
        let name = format!("BasicCompactionConfig: model-policies[{index}]");
        let policy = parse_model_policy(source, &name)?;
        let key = format!("{}\u{0}{}", policy.provider, policy.model);
        if !seen.insert(key) {
            return Err(format!(
                "BasicCompactionConfig: duplicate model policy for {}/{}",
                policy.provider, policy.model
            ));
        }
        policies.push(policy);
    }
    Ok(policies)
}

/// Validate one untrusted exact-target override and narrow its type (dsh
/// `assertModelPolicy`).
fn parse_model_policy(source: &Value, name: &str) -> Result<ModelCompactPolicyConfig, String> {
    let Some(map) = source.as_object() else {
        return Err(format!("{name} must be an object"));
    };
    validate_keys(map, &MODEL_POLICY_KEYS, name)?;
    let provider = assert_non_empty_string(&format!("{name}.provider"), map.get("provider"))?;
    let model = assert_non_empty_string(&format!("{name}.model"), map.get("model"))?;
    let parsed = parse_policy(map, name)?;
    Ok(ModelCompactPolicyConfig {
        provider,
        model,
        threshold_ratio: parsed.threshold_ratio,
        headroom_tokens: parsed.headroom_tokens,
        retain_tail: parsed.retain_tail,
        retention: parsed.retention,
        quote_ratio: parsed.quote_ratio,
        quote_tokens: parsed.quote_tokens,
        quote_before_summary: parsed.quote_before_summary,
        include_failed_tool_calls: parsed.include_failed_tool_calls,
        summarization_provider: parsed.summarization_provider,
        summarization_model: parsed.summarization_model,
        max_tokens: parsed.max_tokens,
        min_summary_tokens: parsed.min_summary_tokens,
        max_summary_omissions: parsed.max_summary_omissions,
        summary_tool_result_limits: parsed.summary_tool_result_limits,
        max_pressure_failures: parsed.max_pressure_failures,
        max_overflow_retries: parsed.max_overflow_retries,
    })
}

/// Reject a capacity-independent retention conflict at plugin load.
fn validate_ratio_retention(
    threshold_ratio: f64,
    retention: ResolvedRetention,
    name: &str,
) -> Result<(), String> {
    if let ResolvedRetention::Ratio(ratio) = retention
        && ratio >= threshold_ratio
    {
        return Err(format!(
            "{name}: retain-ratio ({ratio}) must be less than the resolved \
             threshold-ratio ({threshold_ratio})"
        ));
    }
    Ok(())
}

/// Reject stale or misspelled keys before defaults can hide them.
fn validate_keys(
    config: &serde_json::Map<String, Value>,
    keys: &[&str],
    name: &str,
) -> Result<(), String> {
    for key in config.keys() {
        if !keys.contains(&key.as_str()) {
            return Err(format!("{name}: unknown key \"{key}\""));
        }
    }
    Ok(())
}

/// Parse an optional string field (dsh `typeof provider !== 'string'`
/// checks).
fn parse_optional_string(name: &str, value: Option<&Value>) -> Result<Option<String>, String> {
    value.map_or_else(
        || Ok(None),
        |value| {
            value.as_str().map_or_else(
                || Err(format!("{name} must be a string")),
                |text| Ok(Some(text.to_owned())),
            )
        },
    )
}

/// The JS `String(value)` face for error text: raw string content, JSON
/// rendering for the other scalars (the assert faces only ever fire on
/// scalars).
fn js_display(value: &Value) -> String {
    match value {
        Value::String(text) => text.clone(),
        other => other.to_string(),
    }
}

/// The integer face of a JSON number under the JS safe-integer discipline.
#[expect(
    clippy::cast_precision_loss,
    clippy::cast_possible_truncation,
    reason = "dsh checks these values as JS Numbers; the admitted face is a safe integer, so both casts are exact on it"
)]
fn as_safe_integer(value: &Value) -> Option<i64> {
    let number = value.as_f64()?;
    if number.fract() != 0.0 || number.abs() > (SAFE_INTEGER_MAX as f64) {
        return None;
    }
    Some(number as i64)
}

fn assert_ratio(name: &str, value: &Value) -> Result<f64, String> {
    let Some(number) = value.as_f64() else {
        return Err(format!(
            "{name} ({}) must be a number in (0, 1]",
            js_display(value)
        ));
    };
    if number <= 0.0 || number > 1.0 {
        return Err(format!("{name} ({number}) must be a number in (0, 1]"));
    }
    Ok(number)
}

fn assert_boolean(name: &str, value: &Value) -> Result<bool, String> {
    value.as_bool().map_or_else(
        || Err(format!("{name} ({}) must be a boolean", js_display(value))),
        Ok,
    )
}

fn assert_non_negative_integer(name: &str, value: &Value) -> Result<i64, String> {
    match as_safe_integer(value) {
        Some(number) if number >= 0 => Ok(number),
        _ => Err(format!(
            "{name} ({}) must be a non-negative integer",
            js_display(value)
        )),
    }
}

fn assert_positive_integer(name: &str, value: &Value) -> Result<i64, String> {
    match as_safe_integer(value) {
        Some(number) if number > 0 => Ok(number),
        _ => Err(format!(
            "{name} ({}) must be a positive integer",
            js_display(value)
        )),
    }
}

fn assert_non_empty_string(name: &str, value: Option<&Value>) -> Result<String, String> {
    match value.and_then(Value::as_str) {
        Some(text) if !text.is_empty() => Ok(text.to_owned()),
        _ => Err(format!("{name} must be a non-empty string")),
    }
}

#[cfg(test)]
mod tests;
