// Rust guideline compliant 2026-12-18
//! Merge matched hook outcomes into one most-restrictive result (dsh
//! `hook-protocol/src/merge.ts`).

use std::collections::BTreeMap;

use crate::types::{HookDecision, HookOutput};

/// The single decision a hook point resolves to after merging.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MergedDecision {
    /// No hook expressed a decision.
    None,
    /// At least one hook allowed and none asked or denied.
    Allow,
    /// The strictest decision was `ask`.
    Ask,
    /// The strictest decision was deny/block.
    Deny,
}

/// The folded outcome of every hook that matched one point.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MergedHookOutcome {
    /// The most-restrictive decision (`deny` > `ask` > `allow`).
    pub decision: MergedDecision,
    /// Reasons of the winning rank joined with a blank line.
    pub reason: Option<String>,
    /// Whether any hook requested a halt.
    pub stop: bool,
    /// The first halting hook's stop reason.
    pub stop_reason: Option<String>,
    /// Every hook's additional context in hook order.
    pub additional_context: Vec<String>,
    /// Every hook's system message in hook order.
    pub system_messages: Vec<String>,
}

/// Ranks one hook decision for the deny > ask > allow precedence.
const fn rank(decision: Option<HookDecision>) -> u8 {
    match decision {
        Some(HookDecision::Deny | HookDecision::Block) => 3,
        Some(HookDecision::Ask) => 2,
        Some(HookDecision::Approve | HookDecision::Allow) => 1,
        None => 0,
    }
}

/// Collapses a rank back to the merged decision.
const fn decision_for_rank(rank: u8) -> MergedDecision {
    match rank {
        3 => MergedDecision::Deny,
        2 => MergedDecision::Ask,
        1 => MergedDecision::Allow,
        _ => MergedDecision::None,
    }
}

/// Fold `outputs` (in hook order) into one most-restrictive outcome.
#[must_use]
pub fn merge_hook_outputs(outputs: &[HookOutput]) -> MergedHookOutcome {
    let mut max_rank = 0_u8;
    let mut reasons_by_rank: BTreeMap<u8, Vec<String>> = BTreeMap::new();
    let mut stop = false;
    let mut stop_reason = None;
    let mut additional_context = Vec::new();
    let mut system_messages = Vec::new();
    for output in outputs {
        let output_rank = rank(output.decision);
        if output_rank > max_rank {
            max_rank = output_rank;
        }
        if (output_rank == 3 || output_rank == 2)
            && let Some(reason) = output.reason.as_deref()
            && !reason.is_empty()
        {
            reasons_by_rank
                .entry(output_rank)
                .or_default()
                .push(reason.to_owned());
        }
        if output.continue_run == Some(false) && !stop {
            stop = true;
            if let Some(reason) = output.stop_reason.clone() {
                stop_reason = Some(reason);
            }
        }
        if let Some(context) = output.additional_context.as_ref()
            && !context.is_empty()
        {
            additional_context.push(context.clone());
        }
        if let Some(message) = output.system_message.as_ref()
            && !message.is_empty()
        {
            system_messages.push(message.clone());
        }
    }
    let reason = reasons_by_rank
        .get(&max_rank)
        .map(|reasons| reasons.join("\n\n"));
    MergedHookOutcome {
        decision: decision_for_rank(max_rank),
        reason,
        stop,
        stop_reason,
        additional_context,
        system_messages,
    }
}
