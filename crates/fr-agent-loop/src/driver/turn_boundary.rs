use super::DriverError;
use crate::agent_events::AgentEvents;
use crate::agent_events::PreStepDecision;
use crate::outbound::SERIAL_MODE;
use crate::phase::AbortLatch;
use crate::phase::Phase;
use crate::phase::PhaseMachine;
use crate::plugin_shell::SessionMailbox;
use fr_wire::ids::SessionId;
use fr_wire::message::Message;

/// Re-arms the running phase for the next turn (dsh `turn`'s fresh
/// `AbortController` epilogue, in place).
pub(super) fn arm_fresh_running_latch(machine: &mut PhaseMachine, mailbox: &SessionMailbox) {
    if let Phase::Running {
        abort,
        wake_requested,
        step,
        ..
    } = machine.phase_mut()
    {
        *abort = AbortLatch::new();
        *wake_requested = false;
        *step = 0;
    }
    mailbox.clear_cancel_pending();
}

/// `PreStepDecision` wire form: `{"kind":"reject"}` or
/// `{"kind":"enter","messages":[...],"startsRequestSeries"?}`).
///
/// # Errors
///
/// Returns the decode refusal mapped to the dispatch failure.
pub(super) fn decode_pre_step_decision(bytes: &[u8]) -> Result<PreStepDecision, DriverError> {
    #[derive(serde::Deserialize)]
    #[serde(tag = "kind", rename_all = "kebab-case")]
    enum WireDecision {
        Reject,
        Enter {
            messages: Vec<Message>,
            #[serde(
                default,
                rename = "startsRequestSeries",
                alias = "starts_request_series"
            )]
            starts_request_series: bool,
        },
    }
    let decision: WireDecision = serde_json::from_slice(bytes).map_err(|error| {
        DriverError::Dispatch(format!("pre-step chain value is not a decision: {error}"))
    })?;
    Ok(match decision {
        WireDecision::Reject => PreStepDecision::Reject,
        WireDecision::Enter {
            messages,
            starts_request_series,
        } => PreStepDecision::Enter {
            messages,
            starts_request_series,
        },
    })
}

/// Publishes the serial `agent/turn-stopping` event to the kernel bus
/// (the dsh in-process serial face has its cross-plugin twin here).
///
/// The loop thread is plugin-owned, so the await-mode dispatch is legal.
/// Listeners may steer through the agent service; the caller's following
/// `poll()` drains that command before the next inbox check.
///
/// # Errors
///
/// Returns the payload encode or outbound dispatch refusal.
pub(super) fn dispatch_turn_stopping(
    session_id: &SessionId,
    events: &AgentEvents,
    turn: u64,
) -> Result<(), DriverError> {
    let payload = serde_json::to_vec(&serde_json::json!({
        "sessionId": session_id.as_str(),
        "turn": turn,
    }))
    .map_err(|error| DriverError::Dispatch(format!("turn-stopping payload: {error}")))?;
    events
        .outbound()
        .dispatch(
            fr_wire::services::events::EVENT_TURN_STOPPING,
            SERIAL_MODE,
            &payload,
        )
        .map(|_reply| ())
        .map_err(|error| DriverError::Dispatch(error.to_string()))
}
