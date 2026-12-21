use super::types::{EventSink, append_typed_event};
use super::{DriverError, EVENT_REQUEST_ERROR, PreparedCall, StepEndReason, llm_error};
use crate::agent_events::AgentEvents;
use crate::agent_events::RequestErrorEventPayload;
use crate::agent_events::RequestErrorPayload;
use crate::outbound::WATERFALL_MODE;
use crate::plugin_shell::RetryWait;
use crate::plugin_shell::SessionMailbox;
use fr_llm::adapter::GenerateOptions;
use fr_wire::ids::SessionId;

/// The decoded retry ruling handed to the step loop (the 18c Q1A
/// carrier): `InProcess` is the middleware face (no retry identity —
/// the durable `llm/retry-started` pair belongs to the provider chain),
/// `Scheduled` is the wire ruling with its full identity.
#[derive(Debug, Clone, PartialEq)]
pub(super) enum RetryRuling {
    /// The in-process middleware face (the registry returned `Retry`;
    /// the only variant that face carries).
    InProcess,
    Scheduled {
        delay_ms: f64,
        retry_id: Option<String>,
        retry: Option<u64>,
    },
}

/// How one attempt ended for the step's retry loop.
pub(super) enum AttemptEnd {
    /// The retry waterfall ruled a retry.
    Retry,
    /// The attempt settled; the step ends with this reason.
    Done(Option<StepEndReason>),
}

/// The narrow state view the retry ruling and wait operate on.
pub(super) struct RetryFlow<'a> {
    session_id: &'a SessionId,
    events: &'a AgentEvents,
    mailbox: &'a SessionMailbox,
    journal: &'a mut dyn EventSink,
}

impl<'a> RetryFlow<'a> {
    pub(super) fn new(
        session_id: &'a SessionId,
        events: &'a AgentEvents,
        mailbox: &'a SessionMailbox,
        journal: &'a mut dyn EventSink,
    ) -> Self {
        Self {
            session_id,
            events,
            mailbox,
            journal,
        }
    }

    /// Rules one failed attempt's retry through the kernel chain first
    /// (the 17f outbound wiring): bus listeners rule before the
    /// in-process registry; an untouched chain keeps the no-retry
    /// default. A listener's ruling carries the full retry identity
    /// (delay, chain id, retry number — the 18c Q1A two-stage carrier);
    /// a listener failure or a malformed ruling is contained to the
    /// in-process default (the dsh waterfall's listener-rejection
    /// containment).
    pub(super) fn retry_ruling(
        &self,
        turn: u64,
        step: u64,
        request: &GenerateOptions,
        prepared: Option<&PreparedCall>,
        failure: &fr_wire::Failure,
    ) -> Result<Option<RetryRuling>, DriverError> {
        let wire = RequestErrorEventPayload {
            session_id: self.session_id.as_str().to_owned(),
            turn,
            step,
            provider: request.provider.clone(),
            failure: failure.clone(),
            retry_policy: prepared
                .and_then(|p| p.retry_policy.as_ref())
                .map(fr_llm::generation::WireRetryPolicy::from),
        };
        let bytes = serde_json::to_vec(&wire).map_err(|error| {
            DriverError::Dispatch(format!("request-error payload encode failed: {error}"))
        })?;
        let in_process = || {
            Ok(self
                .events
                .waterfall_request_error(
                    RequestErrorPayload {
                        turn,
                        step,
                        provider: request.provider.clone(),
                        failure: failure.clone(),
                        retry_policy: prepared.and_then(|p| p.retry_policy.clone()),
                    },
                    Box::new(|_| None),
                )
                .map(|_| RetryRuling::InProcess))
        };
        // The dsh waterfall contains a listener failure to the
        // default: the loop survives and the classification reads
        // the original attempt's failure.
        let Ok(reply) =
            self.events
                .outbound()
                .dispatch(EVENT_REQUEST_ERROR, WATERFALL_MODE, &bytes)
        else {
            return in_process();
        };
        if reply == bytes {
            return in_process();
        }
        match fr_llm_retry::wire::decode_retry_decision(&reply) {
            Some(fr_llm_retry::wire::RetryDecision {
                delay_ms,
                retry_id,
                retry,
            }) => Ok(Some(RetryRuling::Scheduled {
                delay_ms,
                retry_id,
                retry,
            })),
            // A malformed ruling is contained to the default.
            None => in_process(),
        }
    }
    /// Runs the scheduled retry's loop-side half (the 18c Q1A carrier):
    /// the cancellable park for the delay (cancel and shutdown break
    /// through immediately — the dsh `cancellableDelay` on its own
    /// thread), then the durable transition after the wait. The
    /// in-process face carries no identity and skips the append.
    pub(super) fn settle_retry_wait(
        &mut self,
        turn: u64,
        step: u64,
        failure: &fr_wire::Failure,
        delay_ms: f64,
        wire_retry_id: Option<&str>,
        wire_retry: Option<u64>,
    ) -> Result<(), DriverError> {
        if delay_ms > 0.0 {
            // The ruling carries milliseconds; `from_secs_f64` takes
            // seconds (the 511s park bug the e2e caught).
            match self.mailbox.wait_retry_backoff(
                std::time::Instant::now()
                    + std::time::Duration::from_secs_f64(delay_ms.max(0.0) / 1000.0),
            ) {
                RetryWait::Deadline => {}
                // The dsh cancelled wait returns undefined: no
                // `llm/retry-started`, and the original failure
                // propagates for the run loop's classification.
                RetryWait::Aborted | RetryWait::Shutdown => {
                    return Err(DriverError::Llm(llm_error(failure)));
                }
            }
        }
        if let (Some(retry_id), Some(retry)) = (wire_retry_id, wire_retry) {
            append_typed_event(
                self.journal,
                fr_llm_retry::wire::EVENT_LLM_RETRY_STARTED,
                &fr_llm_retry::wire::LlmRetryStartedEventData {
                    retry_id: retry_id.to_owned(),
                    turn,
                    step,
                    retry,
                },
                None,
                None,
            )?;
        }
        Ok(())
    }
}
