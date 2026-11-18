// Rust guideline compliant 2026-11-06
//! Delegation-depth accounting (dsh `subagent/src/depth.ts` and the
//! `resolveChildDepth` half of `child-agent.ts` 1:1).
//!
//! The persisted session header is the monotone floor: a resumed child
//! arrives with fresh runtime options, and counting it from zero would
//! let it delegate as if it were top-level.

use serde_json::Value;

use crate::domain::SubagentError;

/// The `Number.MAX_SAFE_INTEGER` bound (dsh `Number.isSafeInteger`):
/// a JSON number above this cannot represent an exact integer.
pub const MAX_SAFE_INTEGER: u64 = 9_007_199_254_740_991;

/// The dsh `assertSubagentMaxDepth` refusal text, verbatim.
pub const MAX_DEPTH_REFUSAL: &str = "subagent maxDepth must be a non-negative safe integer";

/// Reads one agent's delegation depth, treating absence as top-level
/// depth zero (dsh `delegationDepthOf`).
///
/// # Errors
///
/// Returns the type refusal when the runtime value is not a
/// non-negative integer (the dsh `TypeError`).
pub fn delegation_depth_of(
    header_depth: Option<u64>,
    runtime_depth: Option<u64>,
) -> Result<u64, String> {
    if let Some(runtime) = runtime_depth {
        // u64 cannot be negative; the -0 check has no Rust carrier.
        return Ok(header_depth.unwrap_or(0).max(runtime));
    }
    Ok(header_depth.unwrap_or(0))
}

/// Resolves the child's delegation depth from its parent and enforces
/// an optional cap (dsh `resolveChildDepth`).
///
/// # Errors
///
/// Returns the depth refusal when the resolved depth exceeds `max_depth`
/// (the dsh `SubagentDepthError` text verbatim).
pub fn resolve_child_depth(
    parent_depth: u64,
    max_depth: Option<u64>,
) -> Result<u64, SubagentError> {
    let child_depth = parent_depth.saturating_add(1);
    if let Some(cap) = max_depth
        && child_depth > cap
    {
        return Err(SubagentError::depth(child_depth, cap));
    }
    Ok(child_depth)
}

/// Rejects a recursion cap that cannot represent an exact delegation
/// depth (dsh `assertSubagentMaxDepth`).
///
/// The check must run on the raw JSON value, not on a decoded `u64`:
/// `Value::as_u64` answers `None` for `1.5`, `-1`, and out-of-range
/// numbers alike, which would silently downgrade a malformed cap to
/// "no cap" (dsh throws `TypeError` instead — the same silent-`None`
/// family as the v4 version gate).
///
/// Absent and explicit `null` both mean "no cap" (the dsh `undefined`
/// arm; the schema's union admits `null` as the omitted spelling).
///
/// # Errors
///
/// Returns [`MAX_DEPTH_REFUSAL`] when the value is not a non-negative
/// safe integer.
pub fn assert_max_depth(value: Option<&Value>) -> Result<Option<u64>, String> {
    match value {
        None | Some(Value::Null) => Ok(None),
        Some(value) => {
            // The integral test comes first so a fractional number never
            // passes by way of `as_u64`; the bound then pins the
            // safe-integer range.
            let integral = value.as_f64().is_some_and(|number| number.fract() == 0.0);
            match value.as_u64() {
                Some(depth) if integral && depth <= MAX_SAFE_INTEGER => Ok(Some(depth)),
                _ => Err(MAX_DEPTH_REFUSAL.to_owned()),
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{delegation_depth_of, resolve_child_depth};

    #[test]
    fn the_header_is_the_monotone_floor_for_resumed_children() {
        assert_eq!(delegation_depth_of(None, None), Ok(0));
        assert_eq!(delegation_depth_of(Some(2), None), Ok(2));
        // A runtime DEEPER than the header wins; a shallower runtime
        // can never lower the persisted floor.
        assert_eq!(delegation_depth_of(Some(2), Some(3)), Ok(3));
        assert_eq!(delegation_depth_of(Some(3), Some(1)), Ok(3));
    }

    #[test]
    fn the_resolved_depth_enforces_the_cap_verbatim() {
        assert_eq!(resolve_child_depth(0, Some(1)), Ok(1));
        // Parent depth one at cap one: the child at depth two refuses.
        let error = resolve_child_depth(1, Some(1)).expect_err("the cap refuses");
        assert_eq!(error.message, "subagent depth 2 exceeds maxDepth 1");
        let error = resolve_child_depth(2, Some(2)).expect_err("the cap refuses");
        assert_eq!(error.code, "DEPTH_LIMIT");
        assert_eq!(error.message, "subagent depth 3 exceeds maxDepth 2");
        // No cap: the depth still advances.
        assert_eq!(resolve_child_depth(4, None), Ok(5));
        // Depth zero forbids delegation: the first child already fails.
        let error = resolve_child_depth(0, Some(0)).expect_err("depth zero forbids");
        assert_eq!(error.message, "subagent depth 1 exceeds maxDepth 0");
    }

    #[test]
    fn a_cap_that_cannot_name_an_exact_depth_refuses() {
        use super::{MAX_DEPTH_REFUSAL, MAX_SAFE_INTEGER, assert_max_depth};
        use serde_json::json;

        // Absence and explicit null are the dsh `undefined` arm.
        assert_eq!(assert_max_depth(None), Ok(None));
        assert_eq!(assert_max_depth(Some(&json!(null))), Ok(None));
        // A plain non-negative safe integer is the only accepted shape.
        assert_eq!(assert_max_depth(Some(&json!(0))), Ok(Some(0)));
        assert_eq!(assert_max_depth(Some(&json!(3))), Ok(Some(3)));
        assert_eq!(
            assert_max_depth(Some(&json!(MAX_SAFE_INTEGER))),
            Ok(Some(MAX_SAFE_INTEGER))
        );
        // A fractional value, a negative value, and an out-of-range value
        // must all refuse: `Value::as_u64` alone answers `None` for each,
        // and the caller reading that `None` as "no cap" is the defect
        // this pins (a malformed cap silently means unlimited depth).
        for value in [
            json!(1.5),
            json!(-1),
            json!(-0.0),
            json!(MAX_SAFE_INTEGER + 1),
            json!("3"),
            json!(true),
        ] {
            assert_eq!(
                assert_max_depth(Some(&value)),
                Err(MAX_DEPTH_REFUSAL.to_owned()),
                "{value} must refuse"
            );
        }
    }
}
