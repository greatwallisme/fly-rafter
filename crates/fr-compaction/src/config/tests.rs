use super::*;
use serde_json::json;

const PROVIDER: &str = "mock-provider";
const MODEL: &str = "mock-model";

fn expect_error(config: &serde_json::Value, fragment: &str) {
    let message = resolve_config(config).expect_err(fragment);
    assert!(
        message.contains(fragment),
        "expected {fragment:?} in {message:?}"
    );
}

/// The spill keys join the one-crate namespace: the cap, the root,
/// and the sweep period resolve with their dsh refusal texts.
#[test]
fn spill_keys_resolve_with_their_refusals() {
    let resolved = resolve_config(&json!({
        "max-inline-tokens": 12_500,
        "spill-root": "/var/spill",
        "cleanup-period-days": 0,
    }))
    .expect("spill config");
    assert_eq!(resolved.spill_max_inline_tokens, Some(12_500));
    assert_eq!(resolved.spill_root.as_deref(), Some("/var/spill"));
    assert_eq!(resolved.spill_cleanup_period_days, 0);
    // The dsh defaults: the cap omitted keeps the policy inert and
    // the sweep defaults to 30 days.
    let defaults = resolve_config(&json!({})).expect("defaults");
    assert_eq!(defaults.spill_max_inline_tokens, None);
    assert_eq!(defaults.spill_root, None);
    assert_eq!(defaults.spill_cleanup_period_days, 30);
}

/// The cap refusal keeps the dsh verbatim skeleton (the plugin
/// prefix and the trailing `(got N)` clause included).
#[test]
fn the_cap_refusal_is_verbatim() {
    let negative = resolve_config(&json!({ "max-inline-tokens": -5 })).expect_err("negative cap");
    assert_eq!(
        negative,
        "spill-policy: max-inline-tokens must be a non-negative integer (got -5)"
    );
    let fractional =
        resolve_config(&json!({ "max-inline-tokens": 5.5 })).expect_err("fractional cap");
    assert_eq!(
        fractional,
        "spill-policy: max-inline-tokens must be a non-negative integer (got 5.5)"
    );
}

/// The spill-local keys validate their shapes.
#[test]
fn the_spill_local_keys_validate() {
    let error = resolve_config(&json!({ "spill-root": 5 })).expect_err("root shape");
    assert_eq!(error, "spill-local: spill-root must be a string");
    let error = resolve_config(&json!({ "cleanup-period-days": -1 })).expect_err("negative period");
    assert_eq!(
        error,
        "spill-local: cleanup-period-days (-1) must be a non-negative integer"
    );
    // An unknown spill key still rides the vocabulary gate.
    let error = resolve_config(&json!({ "spill-cleanup-days": 5 })).expect_err("unknown key");
    assert!(error.contains("spill-cleanup-days"), "{error}");
}

#[test]
fn uses_low_friction_service_wide_defaults() {
    let resolved = resolve_config(&json!({})).expect("defaults");
    assert_eq!(
        resolved,
        ResolvedConfig {
            threshold_ratio: 0.9,
            headroom_tokens: 32_768,
            retain_tail: false,
            retention: ResolvedRetention::Ratio(0.16),
            quote_ratio: 0.16,
            quote_tokens: 32_768,
            quote_before_summary: false,
            include_failed_tool_calls: false,
            summarization_provider: String::new(),
            summarization_model: String::new(),
            max_tokens: 65_536,
            min_summary_tokens: 16_384,
            max_summary_omissions: 3,
            summary_tool_result_limits: ToolResultLimits {
                threshold_chars: 2_048,
                head_chars: 1_536,
                tail_chars: 448,
            },
            max_pressure_failures: 3,
            max_overflow_retries: 1,
            model_policies: Vec::new(),
            auto: true,
            prune: crate::pruner::PruneConfig {
                threshold_chars: 8_192,
                head_chars: 4_096,
                tail_chars: 1_024,
            },
            spill_max_inline_tokens: None,
            spill_root: None,
            spill_cleanup_period_days: 30,
        }
    );
    // A null config maps to the dsh default-parameter face.
    assert_eq!(resolve_config(&Value::Null).expect("null"), resolved);
}

#[test]
fn defaults_summary_generation_to_headroom_and_keeps_explicit_caps() {
    assert_eq!(
        resolve_config(&json!({"headroom-tokens": 16_384}))
            .expect("headroom")
            .max_tokens,
        16_384
    );
    assert_eq!(
        resolve_config(&json!({"headroom-tokens": 0, "max-tokens": 32}))
            .expect("explicit")
            .max_tokens,
        32
    );
    let policy = |value: serde_json::Value| {
        let config = resolve_config(&value).expect("config");
        resolve_target_policy(&config, PROVIDER, MODEL).max_tokens
    };
    assert_eq!(
        policy(json!({
            "model-policies": [
                {"provider": PROVIDER, "model": MODEL, "headroom-tokens": 16_384}
            ]
        })),
        16_384
    );
    assert_eq!(
        policy(json!({
            "max-tokens": 512,
            "model-policies": [
                {"provider": PROVIDER, "model": MODEL, "headroom-tokens": 0}
            ]
        })),
        512
    );
    assert_eq!(
        policy(json!({
            "max-tokens": 512,
            "model-policies": [
                {"provider": PROVIDER, "model": MODEL, "headroom-tokens": 0, "max-tokens": 32}
            ]
        })),
        32
    );
}

#[test]
fn rejects_a_zero_summary_cap_inherited_from_headroom() {
    expect_error(
        &json!({"headroom-tokens": 0}),
        "BasicCompactionConfig.max-tokens (explicit or from headroom-tokens) (0) \
         must be a positive integer",
    );
    expect_error(
        &json!({
            "model-policies": [
                {"provider": PROVIDER, "model": MODEL, "headroom-tokens": 0}
            ]
        }),
        "model-policies[0].max-tokens (explicit or from headroom-tokens) (0) \
         must be a positive integer",
    );
}

#[test]
fn resolves_threshold_and_retention_overrides_independently() {
    let threshold_only = resolve_config(&json!({"threshold-ratio": 0.5})).expect("threshold");
    assert_eq!(threshold_only.threshold_ratio, 0.5);
    assert_eq!(threshold_only.retention, ResolvedRetention::Ratio(0.16));

    let retention_only = resolve_config(&json!({"retain-tokens": 70})).expect("retention");
    assert_eq!(retention_only.threshold_ratio, 0.9);
    assert_eq!(retention_only.retention, ResolvedRetention::Tokens(70));
}

#[test]
fn merges_exact_policy_overrides_and_scales_ratios_per_model() {
    let config = resolve_config(&json!({
        "headroom-tokens": 0,
        "max-tokens": 8192,
        "threshold-ratio": 0.8,
        "retain-tail": true,
        "retain-ratio": 0.1,
        "summarization-provider": "summary-provider",
        "summarization-model": "summary-model",
        "model-policies": [{
            "provider": "small-provider",
            "model": "shared-id",
            "threshold-ratio": 0.5,
            "headroom-tokens": 600,
            "retain-tokens": 120,
        }],
    }))
    .expect("config");
    let small = resolve_target_policy(&config, "small-provider", "shared-id");
    let other = resolve_target_policy(&config, "large-provider", "shared-id");

    let small_spec = resolve_compact_spec(&small, 1_000, 0).expect("small");
    assert_eq!(small_spec.threshold_tokens, 400);
    assert_eq!(small_spec.retain_tokens, 120);
    let other_spec = resolve_compact_spec(&other, 2_000, 0).expect("other");
    assert_eq!(other_spec.threshold_tokens, 1_600);
    assert_eq!(other_spec.retain_tokens, 200);

    let ratio_config = resolve_config(&json!({
        "headroom-tokens": 0,
        "max-tokens": 8192,
        "retain-tail": true,
        "retain-tokens": 200,
        "model-policies": [{
            "provider": "ratio-provider",
            "model": "ratio-model",
            "threshold-ratio": 0.6,
            "retain-ratio": 0.2,
            "summarization-provider": "summary-provider",
            "summarization-model": "summary-model",
            "max-tokens": 512,
            "max-overflow-retries": 3,
        }],
    }))
    .expect("ratio config");
    let ratio = resolve_target_policy(&ratio_config, "ratio-provider", "ratio-model");
    let spec = resolve_compact_spec(&ratio, 2_000, 0).expect("ratio spec");
    assert_eq!(spec.threshold_tokens, 1_200);
    assert_eq!(spec.retain_tokens, 400);
    assert_eq!(spec.summarization_provider, "summary-provider");
    assert_eq!(spec.summarization_model, "summary-model");
    assert_eq!(spec.max_tokens, 512);
    assert_eq!(spec.max_overflow_retries, 3);
}

#[test]
fn reserves_headroom_without_deducting_the_output_cap() {
    let policy = resolve_target_policy(
        &resolve_config(&json!({})).expect("defaults"),
        PROVIDER,
        MODEL,
    );
    let rows = [
        (1_048_576, 256_000, 943_718, 0),
        (1_000_000, 0, 900_000, 0),
        (1_000_000, 100_000, 900_000, 0),
        (1_000_000, 134_464, 900_000, 0),
        (1_000_000, 256_000, 900_000, 0),
    ];
    for (window, output, threshold, retained) in rows {
        let spec = resolve_compact_spec(&policy, window, output).expect("spec");
        assert_eq!(spec.context_window, window);
        assert_eq!(spec.threshold_tokens, threshold, "window {window}");
        assert_eq!(spec.retain_tokens, retained, "window {window}");
        assert_eq!(
            spec.quote_tokens,
            resolve_quote_tokens(&policy, Some(window))
        );
    }
}

#[test]
fn rejects_headroom_that_exhausts_the_pressure_budget() {
    for headroom in [1_000, 1_500] {
        let policy = resolve_target_policy(
            &resolve_config(&json!({"headroom-tokens": headroom})).expect("config"),
            PROVIDER,
            MODEL,
        );
        let error = resolve_compact_spec(&policy, 1_000, 0).expect_err("exhausted");
        assert!(
            error.message().contains("leaving no pressure budget"),
            "headroom {headroom}: {}",
            error.message()
        );
    }
}

#[test]
fn rejects_ratio_retention_that_reaches_the_limited_threshold() {
    let policy = resolve_target_policy(
        &resolve_config(&json!({
            "headroom-tokens": 950,
            "retain-tail": true,
            "retain-ratio": 0.16,
            "summarization-provider": "summary-provider",
            "summarization-model": "summary-model",
        }))
        .expect("config"),
        PROVIDER,
        MODEL,
    );
    let error = resolve_compact_spec(&policy, 1_000, 500).expect_err("threshold");
    assert_eq!(
        error.message(),
        "BasicCompactionConfig: mock-provider/mock-model retainTokens (80) \
         must be less than threshold tokens 50"
    );
}

#[test]
fn rejects_a_reserve_that_leaves_no_message_budget_only_with_retain_tail() {
    let policy = resolve_target_policy(
        &resolve_config(&json!({
            "headroom-tokens": 0,
            "max-tokens": 8192,
            "retain-tail": true,
            "summarization-provider": "summary-provider",
            "summarization-model": "summary-model",
        }))
        .expect("defaults"),
        PROVIDER,
        MODEL,
    );
    let equal = resolve_compact_spec(&policy, 1_000, 1_000).expect_err("equal");
    assert!(
        equal.message().contains(
            "reserves 1000 completion tokens of its 1000-token \
                       context window, leaving no message budget"
        ),
        "{}",
        equal.message()
    );
    let over = resolve_compact_spec(&policy, 1_000, 1_500).expect_err("over");
    assert!(over.message().contains("leaving no message budget"));
    let negative = resolve_compact_spec(&policy, 1_000, -1).expect_err("negative");
    assert_eq!(
        negative.message(),
        "BasicCompactionConfig: reservedCompletionTokens (-1) must be a \
         non-negative integer"
    );
    let zero_window = resolve_compact_spec(&policy, 0, 0).expect_err("zero");
    assert_eq!(
        zero_window.message(),
        "BasicCompactionConfig: contextWindow (0) must be a positive integer"
    );
    // Without retainTail the reservation is not read: the same reserve
    // still resolves.
    let quoted = resolve_target_policy(
        &resolve_config(&json!({
            "headroom-tokens": 0,
            "max-tokens": 8192,
            "summarization-provider": "summary-provider",
            "summarization-model": "summary-model",
        }))
        .expect("defaults"),
        PROVIDER,
        MODEL,
    );
    resolve_compact_spec(&quoted, 1_000, 1_500)
        .expect("without retainTail the reserve is not read");
}

#[test]
fn rejects_a_trigger_that_leaves_less_than_min_summary_tokens() {
    let policy = resolve_target_policy(
        &resolve_config(&json!({
            "headroom-tokens": 4_096,
            "max-tokens": 8_192,
        }))
        .expect("config"),
        PROVIDER,
        MODEL,
    );
    let error = resolve_compact_spec(&policy, 10_000, 0).expect_err("summary room");
    assert!(
        error.message().contains("fewer than minSummaryTokens"),
        "{}",
        error.message()
    );
    // An explicit summarization target skips the check.
    let configured = resolve_target_policy(
        &resolve_config(&json!({
            "headroom-tokens": 4_096,
            "max-tokens": 8_192,
            "summarization-provider": "summary-provider",
            "summarization-model": "summary-model",
        }))
        .expect("config"),
        PROVIDER,
        MODEL,
    );
    resolve_compact_spec(&configured, 10_000, 0)
        .expect("an explicit summarization target skips the summary-room check");
}

#[test]
fn resolves_quote_tokens_and_retain_tail_forms() {
    let quoted = resolve_target_policy(
        &resolve_config(&json!({"quote-ratio": 0.1, "quote-tokens": 500})).expect("config"),
        PROVIDER,
        MODEL,
    );
    assert_eq!(resolve_quote_tokens(&quoted, Some(1_000)), 100);
    assert_eq!(resolve_quote_tokens(&quoted, Some(10_000)), 500);
    assert_eq!(resolve_quote_tokens(&quoted, None), 500);
    let retained = resolve_target_policy(
        &resolve_config(&json!({"retain-tail": true})).expect("config"),
        PROVIDER,
        MODEL,
    );
    assert_eq!(resolve_quote_tokens(&retained, Some(1_000)), 0);
}

#[test]
fn inherits_clears_and_replaces_the_summarization_pair() {
    let config = resolve_config(&json!({
        "summarization-provider": "default-provider",
        "summarization-model": "default-model",
        "model-policies": [
            {"provider": "inherit-provider", "model": MODEL},
            {
                "provider": "clear-provider",
                "model": MODEL,
                "summarization-provider": "",
                "summarization-model": "",
            },
            {
                "provider": "replace-provider",
                "model": MODEL,
                "summarization-provider": "replacement-provider",
                "summarization-model": "replacement-model",
            },
        ],
    }))
    .expect("config");
    let inherit = resolve_target_policy(&config, "inherit-provider", MODEL);
    assert_eq!(inherit.summarization_provider, "default-provider");
    assert_eq!(inherit.summarization_model, "default-model");
    let clear = resolve_target_policy(&config, "clear-provider", MODEL);
    assert_eq!(clear.summarization_provider, "");
    assert_eq!(clear.summarization_model, "");
    let replace = resolve_target_policy(&config, "replace-provider", MODEL);
    assert_eq!(replace.summarization_provider, "replacement-provider");
    assert_eq!(replace.summarization_model, "replacement-model");
}

#[test]
#[expect(
    clippy::too_many_lines,
    reason = "the table-driven rejection test keeps every invalid probe in one place"
)]
fn rejects_invalid_top_level_values() {
    let bad: Vec<(serde_json::Value, &str)> = vec![
        (json!({"max-tokens": 0}), "max-tokens"),
        (json!({"max-tokens": 0}), "must be a positive integer"),
        (
            json!({"headroom-tokens": -1}),
            "headroom-tokens (-1) must be a non-negative integer",
        ),
        (
            json!({"headroom-tokens": 0.5}),
            "headroom-tokens (0.5) must be a non-negative integer",
        ),
        (
            json!({"headroom-tokens": "65536"}),
            "headroom-tokens (65536) must be a non-negative integer",
        ),
        (
            json!({"model-policies": [
                {"provider": PROVIDER, "model": MODEL, "headroom-tokens": -1}
            ]}),
            "model-policies[0].headroom-tokens (-1) must be a non-negative \
             integer",
        ),
        (
            json!({"compaction-retries": 1}),
            "BasicCompactionConfig: unknown key \"compaction-retries\"",
        ),
        (
            json!({"max-overflow-retries": -1}),
            "max-overflow-retries (-1) must be a non-negative integer",
        ),
        (json!({"auto": "yes"}), "auto must be a boolean"),
        (
            json!({"retain-tail": "yes"}),
            "retain-tail (yes) must be a boolean",
        ),
        (
            json!({"quote-before-summary": 1}),
            "quote-before-summary (1) must be a boolean",
        ),
        (
            json!({"include-failed-tool-calls": "no"}),
            "include-failed-tool-calls (no) must be a boolean",
        ),
        (
            json!({"min-summary-tokens": 0}),
            "min-summary-tokens (0) must be a positive integer",
        ),
        (
            json!({"max-summary-omissions": -1}),
            "max-summary-omissions (-1) must be a non-negative integer",
        ),
        (
            json!({"max-pressure-failures": 0}),
            "max-pressure-failures (0) must be a positive integer",
        ),
        (
            json!({"summary-tool-result-limits": 5}),
            "summary-tool-result-limits must be an object",
        ),
        (
            json!({"summary-tool-result-limits": {"threshold-chars": 0}}),
            "summary-tool-result-limits.threshold-chars (0) must be a positive integer",
        ),
        (
            json!({"summary-tool-result-limits": {"head-chars": -1}}),
            "summary-tool-result-limits.head-chars (-1) must be a non-negative integer",
        ),
        (
            json!({"summary-tool-result-limits": {"tail-chars": -1}}),
            "summary-tool-result-limits.tail-chars (-1) must be a non-negative integer",
        ),
        (
            json!({"summary-tool-result-limits": {"threshold-chars": 100, "head-chars": 100}}),
            "summary-tool-result-limits: head-chars + marker + tail-chars",
        ),
        (
            json!({"min-summary-tokens": 100, "max-tokens": 50}),
            "min-summary-tokens (100) must not exceed max-tokens (50)",
        ),
        (
            json!({"summarization-provider": 1}),
            "summarization-provider must be a string",
        ),
        (
            json!({"summarization-model": 1}),
            "summarization-model must be a string",
        ),
        (
            json!({"summarization-provider": MODEL}),
            "must be set together",
        ),
        (
            json!({"summarization-model": MODEL}),
            "must be set together",
        ),
        (
            json!({"summarization-provider": ""}),
            "must be set together",
        ),
        (json!({"summarization-model": ""}), "must be set together"),
        (
            json!({"threshold-ratio": 0}),
            "threshold-ratio (0) must be a number in (0, 1]",
        ),
        (
            json!({"threshold-ratio": 1.1}),
            "threshold-ratio (1.1) must be a number in (0, 1]",
        ),
        (
            json!({"retain-tail": true, "retain-ratio": 0.9}),
            "retain-ratio (0.9) must be less than the resolved \
             threshold-ratio (0.9)",
        ),
        (
            json!({"retain-tail": true, "threshold-ratio": 0.1}),
            "retain-ratio (0.16) must be less than the resolved \
             threshold-ratio (0.1)",
        ),
        (
            json!({"retain-tokens": -1}),
            "retain-tokens (-1) must be a non-negative integer",
        ),
        (
            json!({"retain-ratio": 0.2, "retain-tokens": 100}),
            "retain-ratio and retain-tokens are mutually exclusive",
        ),
        (
            json!({"quote-ratio": 0}),
            "quote-ratio (0) must be a number in (0, 1]",
        ),
        (
            json!({"quote-tokens": -1}),
            "quote-tokens (-1) must be a non-negative integer",
        ),
        (
            json!({"models": {}}),
            "BasicCompactionConfig: unknown key \"models\"",
        ),
        (
            json!({"thresholdRato": 0.5}),
            "BasicCompactionConfig: unknown key \"thresholdRato\"",
        ),
    ];
    for (config, fragment) in bad {
        expect_error(&config, fragment);
    }
}

#[test]
#[expect(
    clippy::too_many_lines,
    reason = "the table-driven rejection test keeps every invalid policy probe in one place"
)]
fn rejects_invalid_model_policy_entries() {
    let bad: Vec<(serde_json::Value, &str)> = vec![
        (
            json!({"model-policies": [
                {"provider": PROVIDER, "model": MODEL, "headroom-tokens": -1}
            ]}),
            "model-policies[0].headroom-tokens (-1) must be a non-negative \
             integer",
        ),
        (
            json!({"model-policies": {}}),
            "model-policies must be an array",
        ),
        (
            json!({"model-policies": [1]}),
            "model-policies[0] must be an object",
        ),
        (
            json!({"model-policies": [null]}),
            "model-policies[0] must be an object",
        ),
        (
            json!({"model-policies": [[]]}),
            "model-policies[0] must be an object",
        ),
        (
            json!({"model-policies": [{"provider": 1, "model": MODEL}]}),
            "provider must be a non-empty string",
        ),
        (
            json!({"model-policies": [{"provider": "", "model": MODEL}]}),
            "provider must be a non-empty string",
        ),
        (
            json!({"model-policies": [{"provider": PROVIDER, "model": 1}]}),
            "model must be a non-empty string",
        ),
        (
            json!({"model-policies": [{"provider": PROVIDER, "model": ""}]}),
            "model must be a non-empty string",
        ),
        (
            json!({"model-policies": [
                {"provider": PROVIDER, "model": MODEL, "summarization-provider": 1}
            ]}),
            "model-policies[0].summarization-provider must be a string",
        ),
        (
            json!({
                "summarization-provider": "default-provider",
                "summarization-model": "default-model",
                "model-policies": [
                    {"provider": PROVIDER, "model": MODEL, "summarization-model": ""}
                ],
            }),
            "model-policies[0]: summarization-provider and summarization-model \
             must be set together",
        ),
        (
            json!({
                "summarization-provider": "default-provider",
                "summarization-model": "default-model",
                "model-policies": [
                    {"provider": PROVIDER, "model": MODEL, "summarization-provider": ""}
                ],
            }),
            "model-policies[0]: summarization-provider and summarization-model \
             must be set together",
        ),
        (
            json!({"model-policies": [
                {"provider": PROVIDER, "model": MODEL, "retain-ratio": 0.2, "retain-tokens": 100}
            ]}),
            "model-policies[0]: retain-ratio and retain-tokens are mutually \
             exclusive",
        ),
        (
            json!({"model-policies": [
                {"provider": PROVIDER, "model": MODEL, "retain-tail": true, "threshold-ratio": 0.1}
            ]}),
            "model-policies[0]: retain-ratio (0.16) must be less than the \
             resolved threshold-ratio (0.1)",
        ),
        (
            json!({"model-policies": [
                {"provider": PROVIDER, "model": MODEL, "retain-tail": true, "retain-ratio": 0.9}
            ]}),
            "model-policies[0]: retain-ratio (0.9) must be less than the \
             resolved threshold-ratio (0.9)",
        ),
        (
            json!({"model-policies": [
                {"provider": PROVIDER, "model": MODEL, "min-summary-tokens": 100, "max-tokens": 50}
            ]}),
            "model-policies[0].min-summary-tokens (100) must not exceed max-tokens (50)",
        ),
        (
            json!({"model-policies": [
                {"provider": PROVIDER, "model": MODEL},
                {"provider": PROVIDER, "model": MODEL},
            ]}),
            "duplicate model policy for mock-provider/mock-model",
        ),
    ];
    for (config, fragment) in bad {
        expect_error(&config, fragment);
    }
}

#[test]
fn pressure_invariants_reject_at_spec_time() {
    let invalid = resolve_target_policy(
        &resolve_config(&json!({
            "headroom-tokens": 0,
            "max-tokens": 8192,
            "threshold-ratio": 0.5,
            "retain-tail": true,
            "retain-tokens": 500,
            "summarization-provider": "summary-provider",
            "summarization-model": "summary-model",
        }))
        .expect("config"),
        PROVIDER,
        MODEL,
    );
    let error = resolve_compact_spec(&invalid, 1_000, 0).expect_err("invalid");
    assert!(
        error
            .message()
            .contains("retainTokens (500) must be less than threshold tokens 500"),
        "{}",
        error.message()
    );
    assert_eq!(error.target_key, "mock-provider/mock-model");
    // The load-time arm: a retain ratio at or past the resolved
    // threshold refuses when the configuration resolves (the plugin
    // load face).
    let error = resolve_config(&json!({
        "retain-tail": true,
        "retain-ratio": 0.9,
    }))
    .expect_err("ratio past the threshold");
    assert!(
        error.contains("must be less than the resolved threshold-ratio"),
        "{error}"
    );
}
