use super::{DriverError, LoopDriver, PreparedStep, TurnFlow, turn_failure};
use crate::agent_events::PreStepDecision;
use crate::agent_events::TurnStoppingPayload;
use crate::inbox::InboxTarget;
use crate::outbound::SERIAL_MODE;
use crate::phase::AbortLatch;
use crate::phase::Phase;
use fr_session::repair::OpenTurnCloseCause;
use fr_session::repair::ToolCallRecovery;
use fr_wire::RawObject;
use fr_wire::SessionSeq;
use fr_wire::event::AppendOp;
use fr_wire::event::SessionEvent;
use fr_wire::event::SessionEventData;
use fr_wire::event::StepBoundsData;
use fr_wire::event::SurfaceOp;
use fr_wire::event::TurnEndData;
use fr_wire::event::TurnEndReason;
use fr_wire::event::TurnEndReasonKind;
use fr_wire::event::TurnStartData;
use fr_wire::event::event_type;
use fr_wire::message::Message;

impl LoopDriver {
    /// Commits one typed event and feeds it to the observers (dsh's
    /// `session/event` observer: runtime-context retention always, the
    /// step's tool recovery while a step runs; the driver's own appends
    /// are the whole observable stream in this slice — cross-writer
    /// observation attaches with the Phase 18 fabric).
    pub(super) fn commit<T: serde::Serialize>(
        &mut self,
        type_name: &str,
        data: &T,
        surface_op: Option<&SurfaceOp>,
        source_event_seqs: Option<&[SessionSeq]>,
    ) -> Result<SessionEvent, DriverError> {
        let value =
            serde_json::to_value(data).map_err(|error| DriverError::Text(error.to_string()))?;
        let event = self
            .client
            .append(type_name, &value, surface_op, source_event_seqs)?;
        self.last_seq = event.seq.get();
        self.runtime_context.observe(&event);
        if let Some(recovery) = &mut self.step_recovery {
            recovery.observe(&event);
        }
        Ok(event)
    }
    /// Opens one turn before claiming its first proposed step (dsh
    /// `turn`): the early poll escapes before any durable write; every
    /// later exit assigns a turn ending and appends `turn/end`.
    pub(super) fn turn(&mut self) -> Result<bool, DriverError> {
        if !matches!(self.machine.phase(), Phase::Running { .. }) {
            return Err(self.throw_error(DriverError::Text(format!(
                "agent \"{}\": turn without driver reservation",
                self.session_id
            ))));
        }
        let (mut turn_number, _) = self.running_position("turn without driver reservation")?;
        self.poll()?;
        turn_number += 1;
        let turn = turn_number;
        self.commit(
            event_type::TURN_START,
            &TurnStartData {
                turn,
                extra: RawObject::new(),
            },
            None,
            None,
        )
        .map_err(|error| self.throw_error(error))?;
        if let Phase::Running { turn: current, .. } = self.machine.phase_mut() {
            *current = turn;
        }

        let mut turn_ends: Option<TurnEndReason> = None;
        let result = self.turn_body(turn, &mut turn_ends);
        let reason = match &result {
            Ok(_) => turn_ends
                .take()
                .expect("every completed turn assigns an ending"),
            Err(error) => {
                let reason = match error {
                    DriverError::Aborted(cause) => {
                        TurnEndReason::Known(TurnEndReasonKind::Aborted {
                            reason: cause.clone(),
                        })
                    }
                    other => TurnEndReason::Known(TurnEndReasonKind::Error {
                        error: turn_failure(other),
                    }),
                };
                self.emit_error(error);
                reason
            }
        };
        // finally: every exit appends the turn ending and releases the
        // turn's pinned selection (dsh `releaseTurn`).
        let end = self.commit(
            event_type::TURN_END,
            &TurnEndData {
                turn,
                reason,
                extra: RawObject::new(),
            },
            None,
            None,
        );
        self.mailbox.release_turn_selection(turn);
        match (result, end) {
            (_, Err(error)) => Err(self.throw_error(error)),
            (Err(error), Ok(_)) => Err(error),
            (Ok(TurnFlow::EarlyFalse), Ok(_)) => Ok(false),
            (Ok(TurnFlow::Epilogue), Ok(_)) => {
                if !self.inbox.has_pending() {
                    return Ok(false);
                }
                // A fresh latch makes a wake latched on the old one
                // stale: the live driver claims the queue itself.
                self.arm_fresh_running_latch();
                Ok(true)
            }
        }
    }
    /// Re-arms the running phase for the next turn (dsh `turn`'s fresh
    /// `AbortController` epilogue, in place).
    pub(super) fn arm_fresh_running_latch(&mut self) {
        if let Phase::Running {
            abort,
            wake_requested,
            step,
            ..
        } = self.machine.phase_mut()
        {
            *abort = AbortLatch::new();
            *wake_requested = false;
            *step = 0;
        }
        self.mailbox.clear_cancel_pending();
    }
    /// The turn's step loop (dsh `turn`'s try block).
    pub(super) fn turn_body(
        &mut self,
        turn: u64,
        turn_ends: &mut Option<TurnEndReason>,
    ) -> Result<TurnFlow, DriverError> {
        let mut target = InboxTarget::NextTurn;
        loop {
            self.poll()?;
            let step = match self.machine.phase() {
                Phase::Running { step, .. } => step + 1,
                _ => unreachable!("the running phase holds across the turn"),
            };
            let decision = self.pre_step(target, turn, step)?;
            let enter = match decision {
                PreparedStep::Reject => {
                    *turn_ends = Some(TurnEndReason::Known(TurnEndReasonKind::Blocked));
                    return Ok(TurnFlow::EarlyFalse);
                }
                PreparedStep::Enter(enter) => enter,
            };
            if turn_ends.is_some() && enter.messages.is_empty() {
                // A removed waking message or an enter decision rewritten
                // to empty still owns the boundary but spends no model
                // call: silently keep the recorded ending.
                return Ok(TurnFlow::Epilogue);
            }
            if matches!(self.machine.phase(), Phase::Running { step: 0, .. })
                && enter.messages.is_empty()
            {
                *turn_ends = Some(TurnEndReason::Known(TurnEndReasonKind::Completed));
                return Ok(TurnFlow::EarlyFalse);
            }
            self.poll()?;
            self.commit(
                event_type::STEP_START,
                &StepBoundsData {
                    turn,
                    step,
                    extra: RawObject::new(),
                },
                None,
                None,
            )?;
            if let Phase::Running { step: current, .. } = self.machine.phase_mut() {
                *current = step;
            }
            self.step_recovery = Some(ToolCallRecovery::new(OpenTurnCloseCause::Interrupted));
            let step_result = self.step(&enter);
            let step_result = match step_result {
                Ok(end) => Ok(end),
                Err(error) => match self.recover_step_results() {
                    Ok(()) => Err(error),
                    Err(recovery_error) => Err(DriverError::StepRecovery {
                        step: Box::new(error),
                        recovery: Box::new(recovery_error),
                    }),
                },
            };
            // finally: stop the recovery observer, then close the step.
            self.step_recovery = None;
            if let Err(end_error) = self.commit(
                event_type::STEP_END,
                &StepBoundsData {
                    turn,
                    step,
                    extra: RawObject::new(),
                },
                None,
                None,
            ) {
                return Err(self.throw_error(end_error));
            }
            let step_end = step_result?;
            // max-tokens stays sticky: a later completed step must not
            // downgrade the turn outcome.
            if !matches!(
                turn_ends,
                Some(TurnEndReason::Known(TurnEndReasonKind::MaxTokens))
            ) {
                *turn_ends = step_end.map(TurnEndReason::Known);
            }
            self.poll()?;
            if turn_ends.is_some() && self.inbox.next_step().is_empty() {
                self.events
                    .serial_turn_stopping(TurnStoppingPayload { turn })
                    .map_err(DriverError::Listener)?;
                self.dispatch_turn_stopping(turn)?;
                self.poll()?;
            }
            if turn_ends.is_some() && self.inbox.next_step().is_empty() {
                return Ok(TurnFlow::Epilogue);
            }
            target = InboxTarget::NextStep;
        }
    }
    /// Appends the recovery results for a failed step's unanswered tool
    /// calls (dsh the catch-block `toolRecovery.results()` loop).
    pub(super) fn recover_step_results(&mut self) -> Result<(), DriverError> {
        let Some(recovery) = self.step_recovery.take() else {
            return Ok(());
        };
        for event in recovery
            .results()
            .map_err(|error| DriverError::Text(error.to_string()))?
        {
            let data = match &event.data {
                SessionEventData::ToolResult(data) => serde_json::to_value(data)
                    .map_err(|error| DriverError::Text(error.to_string()))?,
                _ => continue,
            };
            let seqs = event.source_event_seqs.clone();
            self.commit(
                event_type::TOOL_RESULT,
                &data,
                Some(&SurfaceOp::Append(AppendOp)),
                seqs.as_deref(),
            )?;
        }
        Ok(())
    }
    /// `PreStepDecision` wire form: `{"kind":"reject"}` or
    /// `{"kind":"enter","messages":[...],"startsRequestSeries"?}`).
    pub(super) fn decode_pre_step_decision(bytes: &[u8]) -> Result<PreStepDecision, DriverError> {
        #[derive(serde::Deserialize)]
        #[serde(tag = "kind", rename_all = "kebab-case")]
        enum WireDecision {
            Reject,
            Enter {
                messages: Vec<Message>,
                #[serde(default)]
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
    pub(super) fn dispatch_turn_stopping(&self, turn: u64) -> Result<(), DriverError> {
        let payload = serde_json::to_vec(&serde_json::json!({
            "sessionId": self.session_id.as_str(),
            "turn": turn,
        }))
        .map_err(|error| DriverError::Dispatch(format!("turn-stopping payload: {error}")))?;
        self.events
            .outbound()
            .dispatch(
                fr_wire::services::events::EVENT_TURN_STOPPING,
                SERIAL_MODE,
                &payload,
            )
            .map(|_reply| ())
            .map_err(|error| DriverError::Dispatch(error.to_string()))
    }
}
