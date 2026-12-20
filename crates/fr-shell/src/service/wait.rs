use super::js_number;

/// The largest wire wait a caller may name (the dsh `MAX_TIMER_DELAY_MS`).
///
/// Every wire wait arm below sits inside the dougong instance lock, which
/// spans the whole call, so the bound is the platform timer ceiling rather
/// than a policy choice: dsh reaches it through `deadline()`'s
/// `assertTimerDelay` (`packages/util/timeout/src/index.ts:27-29`), which
/// `jobs-local`'s `waitJob` calls, so a dsh wait above it refuses too.
pub(super) const MAX_WIRE_WAIT_MS: f64 = fr_timeout::MAX_TIMER_DELAY_MS;

/// The one validated-millisecond gate (the P2-6 single site): turns one
/// wire timeout into the whole-millisecond value the `Duration` domain
/// takes, rejecting every value the domain cannot represent with the
/// caller's verbatim failure prefix.
///
/// The four wire handlers (subprocess wait/waitOutput, terminals sendWait,
/// jobs wait) used to repeat the positive-finite predicate and its error
/// text at their own call sites, which is how the NaN-to-0 ms default could
/// slip through a new arm (the 8o lesson: a permissive default hides the
/// contract break). Keeping the gate here makes "a validated millisecond
/// count" the only way into `Duration::from_millis`.
///
/// Two bounds beyond the plain positive-finite predicate, both dsh-faithful:
/// - `> MAX_WIRE_WAIT_MS` is refused: the dsh `deadline` arm refuses it
///   through `assertTimerDelay`, and a truncated `u64::MAX` would otherwise
///   saturate the `Instant` deadline into a wait that runs to completion.
/// - A positive sub-millisecond value schedules one millisecond, never a
///   zero-length wait: Node's timer floor (`setTimeout(0.5)` fires at 1 ms),
///   which a bare `as u64` truncation would lose.
///
/// # Errors
///
/// Returns `<failure prefix>: expected a positive number of milliseconds,
/// got <rendered value>` for a non-finite or non-positive value, or
/// `<failure prefix>: expected no more than <ceiling> milliseconds, got
/// <rendered value>` above [`MAX_WIRE_WAIT_MS`].
pub fn ms_checked(timeout_ms: f64, failure: &str) -> Result<u64, String> {
    if !timeout_ms.is_finite() || timeout_ms <= 0.0 {
        return Err(format!(
            "{failure}: expected a positive number of milliseconds, got {}",
            js_number(timeout_ms)
        ));
    }
    if timeout_ms > MAX_WIRE_WAIT_MS {
        return Err(format!(
            "{failure}: expected no more than {} milliseconds, got {}",
            js_number(MAX_WIRE_WAIT_MS),
            js_number(timeout_ms)
        ));
    }
    #[expect(
        clippy::cast_sign_loss,
        clippy::cast_possible_truncation,
        reason = "the gate above proves the value is finite, positive, and within the timer ceiling, so the truncation is exact"
    )]
    let whole = timeout_ms as u64;
    // Node's timer floor: a sub-millisecond delay schedules 1 ms.
    Ok(whole.max(1))
}
