// Rust guideline compliant 2026-11-08
//! The `run_code` sandbox-escalation leg (dsh `sandbox/src/escalation.ts`).
//!
//! The 1:1 port of the `fr-sandbox` `escalation.rs` twin: argument-pairing
//! validation, the strictly-wider ladder, and the approval ask with the
//! verbatim refusal family.
//!
//! fr-sandbox's module is the in-process family for the builtin tools;
//! this port serves the `run_code` bridge across the dynamic channel, so
//! the approval ask rides the [`ApprovalResponder`] seam (production
//! wires it to the `approval` service; unit tests script it).

/// The closed escalation-target vocabulary (dsh `ESCALATION_TARGETS`):
/// every mode a call could ever escalate TO (`read-only` is the floor).
pub const ESCALATION_TARGETS: [&str; 2] = ["workspace-write", "danger-full-access"];

/// Whether the goal mode is strictly wider than the effective mode (the
/// dsh `WIDER_MODES` ladder).
#[must_use]
pub fn is_strictly_wider(effective_mode: &str, goal_mode: &str) -> bool {
    let ladder: &[&str] = match effective_mode {
        "read-only" => &["workspace-write", "danger-full-access"],
        "workspace-write" => &["danger-full-access"],
        _ => &[],
    };
    ladder.contains(&goal_mode)
}

/// The localized display-reason bundle (dsh `displayReason`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DisplayReason {
    /// The English sentence shown to the user.
    pub en: String,
    /// The Chinese sentence shown to the user.
    pub zh: String,
}

/// The closed outcome vocabulary of one escalation ask (dsh
/// `EscalationOutcome`, the approval wire words).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EscalationOutcome {
    /// The human approved this one escalation.
    AllowedOnce,
    /// The human rejected the escalation.
    Rejected,
    /// The ask was cancelled before an answer.
    Cancelled,
    /// No approval channel produced an answer.
    Unavailable,
}

impl EscalationOutcome {
    /// The wire word for this outcome.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::AllowedOnce => "allowed-once",
            Self::Rejected => "rejected",
            Self::Cancelled => "cancelled",
            Self::Unavailable => "unavailable",
        }
    }

    /// Parses the wire vocabulary; `None` outside it.
    #[must_use]
    pub fn parse(word: &str) -> Option<Self> {
        match word {
            "allowed-once" => Some(Self::AllowedOnce),
            "rejected" => Some(Self::Rejected),
            "cancelled" => Some(Self::Cancelled),
            "unavailable" => Some(Self::Unavailable),
            _ => None,
        }
    }
}

/// One escalation request, as [`approve_escalation`] judges it (dsh
/// `EscalationRequest`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EscalationRequest {
    /// The requested target mode.
    pub requested_mode: String,
    /// The model's one-sentence reason, shown verbatim inside the
    /// audit reason.
    pub justification: String,
    /// The call's effective mode (session override ?? composition
    /// default); repeating it needs no approval.
    pub effective_mode: String,
}

/// The minimal approval channel the escalation leg needs (dsh
/// `EscalationApprover`): one ask in, one outcome out.
pub trait ApprovalResponder: Send + Sync {
    /// Asks the turn-enclosed approval question.
    fn ask(&self, ask: &ApprovalAsk) -> EscalationOutcome;
}

/// The approval ask the wire request carries (the fr-approval
/// `METHOD_REQUEST` payload shape).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ApprovalAsk {
    /// The calling agent's session identity.
    pub agent: String,
    /// The tool name recorded on the approval request.
    pub tool_name: String,
    /// The tool-call id the approval prompt attaches to.
    pub call_id: String,
    /// The audit reason (verbatim, part of the grant's identity).
    pub reason: String,
    /// The localized display sentences for the prompt.
    pub display_reason: DisplayReason,
}

/// Validates the escalation argument pairing a tool schema cannot
/// express (dsh `validateEscalationArgs`).
///
/// `sandbox_permissions` and `justification` travel together, and the
/// justification must be a non-empty sentence.
///
/// # Errors
///
/// Returns the verbatim dsh refusal for the first violated pairing.
pub fn validate_escalation_args(
    sandbox_permissions: Option<&str>,
    justification: Option<&str>,
) -> Result<(), String> {
    if sandbox_permissions.is_some() && justification.is_none() {
        return Err("invalid escalation: sandbox_permissions requires a justification".to_owned());
    }
    if justification.is_some() && sandbox_permissions.is_none() {
        return Err(
            "invalid escalation: justification is only valid together with sandbox_permissions"
                .to_owned(),
        );
    }
    if let Some(justification) = justification
        && justification.trim().is_empty()
    {
        return Err("invalid justification: expected a non-empty sentence".to_owned());
    }
    Ok(())
}

/// Resolves a sandbox permission request before the program runs (dsh
/// `approveEscalation`, verbatim refusals).
///
/// Repeating the call's effective mode returns it without approval; a
/// strictly wider mode requires approval and applies only to this call;
/// narrower or unsupported targets, a missing approval channel or
/// agent, and non-grant outcomes throw before execution.
///
/// # Errors
///
/// Returns the verbatim dsh refusal for the failed arm; the granted
/// mode is the success value, consumed by the one call that asked.
pub fn approve_escalation(
    request: &EscalationRequest,
    responder: Option<&dyn ApprovalResponder>,
    agent: Option<&str>,
    tool_name: &str,
    call_id: &str,
) -> Result<String, String> {
    let mode_word = request.requested_mode.as_str();
    if request.effective_mode == mode_word {
        return Ok(request.effective_mode.clone());
    }
    let granted = if is_strictly_wider(&request.effective_mode, mode_word) {
        mode_word
    } else {
        return Err(format!(
            "sandbox escalation to \"{mode_word}\" is not strictly wider than this call's current \
             \"{}\" mode",
            request.effective_mode
        ));
    };
    let Some(responder) = responder else {
        return Err(format!(
            "sandbox escalation to \"{mode_word}\" requires approval, but no approval service is \
             composed"
        ));
    };
    let Some(agent) = agent else {
        return Err(format!(
            "sandbox escalation to \"{mode_word}\" requires approval, but the call has no agent to \
             route it through"
        ));
    };
    let outcome = responder.ask(&ApprovalAsk {
        agent: agent.to_owned(),
        tool_name: tool_name.to_owned(),
        call_id: call_id.to_owned(),
        reason: format!("escalate sandbox to {granted}: {}", request.justification),
        display_reason: DisplayReason {
            en: format!(
                "Allow this operation with {} permissions: {}",
                granted, request.justification
            ),
            zh: format!(
                "允许本次操作使用 {} 权限：{}",
                granted, request.justification
            ),
        },
    });
    match outcome {
        EscalationOutcome::AllowedOnce => Ok(granted.to_owned()),
        EscalationOutcome::Rejected => Err(format!(
            "the user rejected escalating this program to \"{granted}\"; it stays denied, so stop \
             and explain instead of working around it"
        )),
        EscalationOutcome::Cancelled => Err(format!(
            "approval for escalating to \"{granted}\" was cancelled"
        )),
        EscalationOutcome::Unavailable => Err(format!(
            "sandbox escalation to \"{granted}\" requires approval, but no approval channel is \
             available"
        )),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Mutex;

    /// The scripted responder: a fixed outcome plus the recorded asks.
    struct ScriptedResponder {
        outcome: EscalationOutcome,
        asks: Mutex<Vec<ApprovalAsk>>,
    }

    impl ApprovalResponder for ScriptedResponder {
        fn ask(&self, ask: &ApprovalAsk) -> EscalationOutcome {
            self.asks
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .push(ask.clone());
            self.outcome
        }
    }

    fn responder(outcome: EscalationOutcome) -> ScriptedResponder {
        ScriptedResponder {
            outcome,
            asks: Mutex::new(Vec::new()),
        }
    }

    fn request(requested: &str, effective: &str) -> EscalationRequest {
        EscalationRequest {
            requested_mode: requested.to_owned(),
            justification: "need wider access".to_owned(),
            effective_mode: effective.to_owned(),
        }
    }

    /// The widened-ask path composes the verbatim audit reason and the
    /// localized display bundle.
    #[test]
    fn granted_wider_mode_composes_the_ask() {
        let asker = responder(EscalationOutcome::AllowedOnce);
        let granted = approve_escalation(
            &request("danger-full-access", "workspace-write"),
            Some(&asker),
            Some("agent-1"),
            "run_code",
            "call_9",
        );
        assert_eq!(granted, Ok("danger-full-access".to_owned()));
        let asks = asker.asks.into_inner().unwrap_or_default();
        assert_eq!(asks.len(), 1);
        assert_eq!(asks[0].agent, "agent-1");
        assert_eq!(asks[0].tool_name, "run_code");
        assert_eq!(asks[0].call_id, "call_9");
        assert_eq!(
            asks[0].reason,
            "escalate sandbox to danger-full-access: need wider access"
        );
        assert_eq!(
            asks[0].display_reason.en,
            "Allow this operation with danger-full-access permissions: need wider access"
        );
        assert_eq!(
            asks[0].display_reason.zh,
            "允许本次操作使用 danger-full-access 权限：need wider access"
        );
    }

    #[test]
    fn escalation_paths_resolve() {
        // The same mode never asks.
        let granted = approve_escalation(
            &request("workspace-write", "workspace-write"),
            None,
            None,
            "run_code",
            "call_1",
        );
        assert_eq!(granted, Ok("workspace-write".to_owned()));

        // A non-target and a narrower goal refuse before any ask.
        let asker = responder(EscalationOutcome::AllowedOnce);
        let not_target = approve_escalation(
            &request("read-only", "workspace-write"),
            Some(&asker),
            Some("agent-1"),
            "run_code",
            "call_2",
        );
        assert_eq!(
            not_target,
            Err(
                "sandbox escalation to \"read-only\" is not strictly wider than this call's \
                 current \"workspace-write\" mode"
                    .to_owned()
            )
        );
        let narrower = approve_escalation(
            &request("workspace-write", "danger-full-access"),
            Some(&asker),
            Some("agent-1"),
            "run_code",
            "call_3",
        );
        assert!(narrower.is_err(), "{narrower:?}");
        assert!(
            asker
                .asks
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .is_empty(),
            "no ask fires for the refused arms"
        );

        // Widening without a channel or an agent refuses verbatim.
        let no_channel = approve_escalation(
            &request("danger-full-access", "read-only"),
            None,
            Some("agent-1"),
            "run_code",
            "call_4",
        );
        assert_eq!(
            no_channel,
            Err(
                "sandbox escalation to \"danger-full-access\" requires approval, but no approval \
                 service is composed"
                    .to_owned()
            )
        );
        let no_agent = approve_escalation(
            &request("danger-full-access", "read-only"),
            Some(&responder(EscalationOutcome::AllowedOnce)),
            None,
            "run_code",
            "call_5",
        );
        assert_eq!(
            no_agent,
            Err(
                "sandbox escalation to \"danger-full-access\" requires approval, but the call \
                 has no agent to route it through"
                    .to_owned()
            )
        );
    }

    #[test]
    fn non_grant_outcomes_throw() {
        for (outcome, message) in [
            (
                EscalationOutcome::Rejected,
                "the user rejected escalating this program to \"danger-full-access\"; it stays \
                 denied, so stop and explain instead of working around it",
            ),
            (
                EscalationOutcome::Cancelled,
                "approval for escalating to \"danger-full-access\" was cancelled",
            ),
            (
                EscalationOutcome::Unavailable,
                "sandbox escalation to \"danger-full-access\" requires approval, but no approval \
                 channel is available",
            ),
        ] {
            let refusal = approve_escalation(
                &request("danger-full-access", "workspace-write"),
                Some(&responder(outcome)),
                Some("agent-1"),
                "run_code",
                "call_6",
            );
            assert_eq!(refusal, Err(message.to_owned()), "{outcome:?}");
        }
    }

    #[test]
    fn pairing_and_justification_validate() {
        assert_eq!(validate_escalation_args(None, None), Ok(()));
        assert_eq!(
            validate_escalation_args(Some("workspace-write"), None),
            Err("invalid escalation: sandbox_permissions requires a justification".to_owned())
        );
        assert_eq!(
            validate_escalation_args(None, Some("why")),
            Err(
                "invalid escalation: justification is only valid together with \
                 sandbox_permissions"
                    .to_owned()
            )
        );
        assert_eq!(
            validate_escalation_args(Some("workspace-write"), Some("   ")),
            Err("invalid justification: expected a non-empty sentence".to_owned())
        );
        assert_eq!(
            validate_escalation_args(Some("workspace-write"), Some("need it")),
            Ok(())
        );
    }

    #[test]
    fn outcome_words_round_trip() {
        for word in ["allowed-once", "rejected", "cancelled", "unavailable"] {
            let outcome = EscalationOutcome::parse(word).expect("the wire word parses");
            assert_eq!(outcome.as_str(), word);
        }
        assert!(EscalationOutcome::parse("allowed").is_none());
    }
}
