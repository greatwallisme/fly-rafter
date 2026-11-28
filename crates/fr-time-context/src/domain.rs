// Rust guideline compliant 2026-11-26
//! The request-clock domain: duration formatting, reading composition,
//! and the durable-injection schedule (dsh
//! `packages/context/time-context/src/index.ts` pure functions 1:1).
//!
//! Nothing here touches the session or the kernel. The dsh package keeps
//! the same split: `renderText` / `formatDuration` / `validateRefreshInterval`
//! are plain functions, and only `apply` talks to cordis.

/// The durable message-source kind this plugin owns (dsh `name`).
pub const SOURCE_KIND: &str = "time-context";

/// The section name one reading contributes (dsh
/// `sections: [{ name, text }]`).
pub const SECTION_NAME: &str = "time-context";

/// The default minimum interval between durable injections, in
/// milliseconds (dsh `refreshIntervalMs ?? 600_000`).
pub const DEFAULT_REFRESH_INTERVAL_MS: u64 = 600_000;

/// Formats a non-negative elapsed millisecond count as compact
/// whole-second units (dsh `formatDuration`).
///
/// The dsh body floors to whole seconds, splits days/hours/minutes, emits
/// only the non-zero leading units, and always emits the trailing seconds
/// component — so `0` renders `0s` and `60_000` renders `1m 0s`.
#[must_use]
pub fn format_duration(elapsed_ms: i64) -> String {
    let total_seconds = if elapsed_ms < 0 {
        0
    } else {
        // The dsh body takes `Math.floor(max(0, elapsedMs) / 1000)`; a
        // value past the u64 range would need a clock read centuries
        // beyond the representable instants, so the saturating cast is
        // total and never silently wraps.
        u64::try_from(elapsed_ms / 1_000).unwrap_or(u64::MAX)
    };
    let days = total_seconds / 86_400;
    let after_days = total_seconds % 86_400;
    let hours = after_days / 3_600;
    let after_hours = after_days % 3_600;
    let minutes = after_hours / 60;
    let seconds = after_hours % 60;
    let mut parts: Vec<String> = Vec::new();
    if days > 0 {
        parts.push(format!("{days}d"));
    }
    if hours > 0 {
        parts.push(format!("{hours}h"));
    }
    if minutes > 0 {
        parts.push(format!("{minutes}m"));
    }
    parts.push(format!("{seconds}s"));
    parts.join(" ")
}

/// The baseline a reading measures elapsed time from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Baseline {
    /// `step == 1`: the latest model-visible message.
    ModelVisibleMessage,
    /// `step > 1`: the preceding step context in the same turn.
    StepContext,
}

impl Baseline {
    /// The baseline for one step number (dsh `step === 1 ? ... : ...`).
    #[must_use]
    pub const fn for_step(step: u64) -> Self {
        if step == 1 {
            Self::ModelVisibleMessage
        } else {
            Self::StepContext
        }
    }

    /// The dsh baseline word the elapsed line carries.
    #[must_use]
    pub const fn label(self) -> &'static str {
        match self {
            Self::ModelVisibleMessage => "model-visible message",
            Self::StepContext => "step context",
        }
    }
}

/// The facts one reading renders from.
#[derive(Debug, Clone, Copy)]
pub struct ReadingInput {
    /// Epoch milliseconds the clock was sampled at.
    pub now_ms: i64,
    /// The turn the step belongs to.
    pub turn: u64,
    /// The step's number within the turn.
    pub step: u64,
    /// The baseline instant, or `None` when no baseline exists yet.
    pub previous_ms: Option<i64>,
}

/// Composes the three-line reading (dsh `renderText`).
///
/// The three lines are the package's own text:
/// `Time sampled while preparing turn {turn}, step {step}: {timestamp}`,
/// the browser-zone policy line, and
/// `Elapsed since the preceding {baseline}: {elapsed}.`
#[must_use]
pub fn render_reading(input: &ReadingInput, timestamp: &str, browser_text: &str) -> String {
    let baseline = Baseline::for_step(input.step);
    // Backward wall-clock movement clamps to zero (dsh `Math.max(0, …)`),
    // which `format_duration` already applies to a negative argument.
    let elapsed = input.previous_ms.map_or_else(
        || "unavailable".to_owned(),
        |previous| format_duration(input.now_ms.saturating_sub(previous)),
    );
    format!(
        "Time sampled while preparing turn {turn}, step {step}: {timestamp}\n\
{browser_text}\n\
Elapsed since the preceding {baseline}: {elapsed}.",
        turn = input.turn,
        step = input.step,
        baseline = baseline.label(),
    )
}

/// JavaScript's safe-integer ceiling: 2^53 - 1.
const MAX_SAFE_INTEGER: f64 = 9_007_199_254_740_991.0;

/// Validates one refresh interval and answers its millisecond value.
///
/// The dsh check is `Number.isSafeInteger(x) && x >= 0`; it refuses
/// negatives, fractions, values past the safe-integer ceiling, infinities,
/// and NaN. The rendered value is `String(x)` verbatim, so the operator
/// sees the same spelling the dsh diagnostic carried.
///
/// # Errors
///
/// Returns the dsh diagnostic text (`time-context: refreshIntervalMs must
/// be a non-negative safe integer, got <value>`) when the value is not a
/// non-negative safe integer.
pub fn validate_refresh_interval(value: f64) -> Result<u64, String> {
    let refuse = |rendered: String| {
        format!(
            "time-context: refreshIntervalMs must be a non-negative safe integer, got {rendered}"
        )
    };
    if value.is_nan() {
        return Err(refuse("NaN".to_owned()));
    }
    if value.is_infinite() {
        return Err(refuse(if value.is_sign_negative() {
            "-Infinity".to_owned()
        } else {
            "Infinity".to_owned()
        }));
    }
    if value < 0.0 {
        return Err(refuse(render_js_number(value)));
    }
    if value.fract() != 0.0 {
        return Err(refuse(render_js_number(value)));
    }
    if value > MAX_SAFE_INTEGER {
        return Err(refuse(render_js_number(value)));
    }
    #[expect(
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        reason = "the value is a non-negative whole number at or below 2^53 - 1, so the u64 cast is exact"
    )]
    Ok(value as u64)
}

/// Renders one integral f64 the way JavaScript `String(n)` would for the
/// values this validator admits: no exponent, no trailing `.0`.
fn render_js_number(value: f64) -> String {
    if value.fract() == 0.0 {
        format!("{value:.0}")
    } else {
        format!("{value}")
    }
}

/// Whether one injection is due under the schedule (dsh `apply`'s
/// `refreshIntervalMs > 0` arm).
///
/// A zero interval injects at every eligible step; a positive interval
/// suppresses an injection that falls within that many milliseconds of
/// the latest one. A backwards clock (the sample predates the latest
/// injection) never suppresses, matching the dsh guard's
/// `now >= lastInjection` term.
#[must_use]
pub fn injection_due(now_ms: i64, last_injection_ms: Option<i64>, interval_ms: u64) -> bool {
    if interval_ms == 0 {
        return true;
    }
    let Some(last) = last_injection_ms else {
        return true;
    };
    if now_ms < last {
        return true;
    }
    let elapsed = now_ms.saturating_sub(last);
    let interval = i64::try_from(interval_ms).unwrap_or(i64::MAX);
    elapsed >= interval
}

#[cfg(test)]
mod tests {
    use super::{
        Baseline, ReadingInput, format_duration, injection_due, render_reading,
        validate_refresh_interval,
    };

    #[test]
    fn durations_render_compact_whole_second_units() {
        // The dsh suite's rendered durations.
        assert_eq!(format_duration(90_061_000), "1d 1h 1m 1s");
        assert_eq!(format_duration(61_000), "1m 1s");
        assert_eq!(format_duration(0), "0s");
        // A sub-second remainder is floored away.
        assert_eq!(format_duration(999), "0s");
        // A backward clock clamps to zero.
        assert_eq!(format_duration(-5_000), "0s");
        // The leading zero components drop; the trailing seconds stay.
        assert_eq!(format_duration(60_000), "1m 0s");
        assert_eq!(format_duration(3_600_000), "1h 0s");
        assert_eq!(format_duration(86_400_000), "1d 0s");
    }

    #[test]
    fn the_baseline_follows_the_step_number() {
        assert_eq!(Baseline::for_step(1), Baseline::ModelVisibleMessage);
        assert_eq!(Baseline::for_step(2), Baseline::StepContext);
        assert_eq!(Baseline::for_step(9), Baseline::StepContext);
        assert_eq!(
            Baseline::ModelVisibleMessage.label(),
            "model-visible message"
        );
        assert_eq!(Baseline::StepContext.label(), "step context");
    }

    #[test]
    fn a_first_step_reading_measures_from_the_model_visible_message() {
        let text = render_reading(
            &ReadingInput {
                now_ms: 90_061_000,
                turn: 1,
                step: 1,
                previous_ms: Some(0),
            },
            "2026-07-15T09:01:01+08:00[Asia/Shanghai]",
            "Browser time zone for this request: Asia/Shanghai. \
Interpret otherwise-unqualified dates and times in this zone.",
        );
        assert_eq!(
            text,
            "Time sampled while preparing turn 1, step 1: 2026-07-15T09:01:01+08:00[Asia/Shanghai]\n\
Browser time zone for this request: Asia/Shanghai. \
Interpret otherwise-unqualified dates and times in this zone.\n\
Elapsed since the preceding model-visible message: 1d 1h 1m 1s."
        );
    }

    #[test]
    fn a_later_step_reading_measures_from_the_preceding_step_context() {
        let text = render_reading(
            &ReadingInput {
                now_ms: 61_000,
                turn: 3,
                step: 2,
                previous_ms: Some(0),
            },
            "2026-07-14T00:01:01+00:00[UTC]",
            "Browser time zone for this request: unavailable. \
Ask the user to clarify otherwise-unqualified dates and times.",
        );
        assert_eq!(
            text,
            "Time sampled while preparing turn 3, step 2: 2026-07-14T00:01:01+00:00[UTC]\n\
Browser time zone for this request: unavailable. \
Ask the user to clarify otherwise-unqualified dates and times.\n\
Elapsed since the preceding step context: 1m 1s."
        );
    }

    #[test]
    fn an_absent_baseline_reads_unavailable() {
        for step in [1_u64, 2] {
            let text = render_reading(
                &ReadingInput {
                    now_ms: 0,
                    turn: 1,
                    step,
                    previous_ms: None,
                },
                "2026-07-14T00:00:00+00:00[UTC]",
                "policy",
            );
            assert!(text.ends_with(": unavailable."), "{text}");
        }
    }

    #[test]
    fn a_backward_clock_clamps_the_elapsed_time() {
        let text = render_reading(
            &ReadingInput {
                now_ms: 0,
                turn: 1,
                step: 2,
                previous_ms: Some(5_000),
            },
            "t",
            "p",
        );
        assert!(text.ends_with(": 0s."), "{text}");
    }

    #[test]
    fn the_interval_validator_admits_non_negative_safe_integers() {
        assert_eq!(validate_refresh_interval(0.0), Ok(0));
        assert_eq!(validate_refresh_interval(600_000.0), Ok(600_000));
        assert_eq!(
            validate_refresh_interval(9_007_199_254_740_991.0),
            Ok(9_007_199_254_740_991)
        );
    }

    #[test]
    fn the_interval_validator_refuses_the_dsh_set_with_verbatim_text() {
        // The dsh suite's invalid list, with the `String()` spellings its
        // diagnostic carries.
        for (value, rendered) in [
            (-1.0, "-1"),
            (0.5, "0.5"),
            (9_007_199_254_740_992.0, "9007199254740992"),
            (f64::INFINITY, "Infinity"),
            (f64::NAN, "NaN"),
        ] {
            let error = validate_refresh_interval(value).expect_err("the value is refused");
            assert_eq!(
                error,
                format!(
                    "time-context: refreshIntervalMs must be a non-negative safe integer, got {rendered}"
                )
            );
        }
        let error = validate_refresh_interval(f64::NEG_INFINITY).expect_err("refused");
        assert!(error.ends_with("got -Infinity"), "{error}");
    }

    #[test]
    fn a_zero_interval_injects_at_every_eligible_step() {
        assert!(injection_due(1_000, Some(999_999), 0));
        assert!(injection_due(1_000, None, 0));
    }

    #[test]
    fn a_positive_interval_suppresses_only_inside_the_window() {
        // The dsh resume threshold: just below the interval suppresses,
        // exactly at it injects.
        assert!(!injection_due(599_999, Some(0), 600_000));
        assert!(injection_due(600_000, Some(0), 600_000));
        assert!(injection_due(600_001, Some(0), 600_000));
        // No recorded injection means nothing to compare against.
        assert!(injection_due(0, None, 600_000));
    }

    #[test]
    fn a_backward_clock_never_suppresses() {
        assert!(injection_due(500, Some(10_000), 600_000));
    }
}
