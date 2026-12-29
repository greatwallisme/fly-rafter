use super::LoopDriver;
use super::turn_boundary::{arm_fresh_running_latch, dispatch_turn_stopping};
use super::{DriverError, PreparedStep, TurnFlow, turn_failure};
use crate::agent_events::TurnStoppingPayload;
use crate::inbox::InboxTarget;
use crate::phase::Phase;
use fr_session::repair::OpenTurnCloseCause;
use fr_session::repair::ToolCallRecovery;
use fr_wire::RawObject;
use fr_wire::event::StepBoundsData;
use fr_wire::event::TurnEndData;
use fr_wire::event::TurnEndReason;
use fr_wire::event::TurnEndReasonKind;
use fr_wire::event::TurnStartData;
use fr_wire::event::event_type;

impl LoopDriver {
    /// Opens one turn before claiming its first proposed step (dsh
    /// `turn`): the early poll escapes before any durable write; every
    /// later exit assigns a turn ending and appends `turn/end`.
    pub(super) fn turn(&mut self) -> Result<bool, DriverError> {
        if !matches!(self.state.machine().phase(), Phase::Running { .. }) {
            return Err(self.throw_error(DriverError::Text(format!(
                "agent \"{}\": turn without driver reservation",
                self.io.session_id()
            ))));
        }
        let (mut turn_number, _) = self.running_position("turn without driver reservation")?;
        self.poll()?;
        turn_number += 1;
        let turn = turn_number;
        self.journal
            .commit(
                event_type::TURN_START,
                &TurnStartData {
                    turn,
                    extra: RawObject::new(),
                },
                None,
                None,
            )
            .map_err(|error| self.throw_error(error))?;
        if let Phase::Running { turn: current, .. } = self.state.machine_mut().phase_mut() {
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
        let end = self.journal.commit(
            event_type::TURN_END,
            &TurnEndData {
                turn,
                reason,
                extra: RawObject::new(),
            },
            None,
            None,
        );
        self.io.mailbox().release_turn_selection(turn);
        match (result, end) {
            (_, Err(error)) => Err(self.throw_error(error)),
            (Err(error), Ok(_)) => Err(error),
            (Ok(TurnFlow::EarlyFalse), Ok(_)) => Ok(false),
            (Ok(TurnFlow::Epilogue), Ok(_)) => {
                if !self.state.inbox().has_pending() {
                    return Ok(false);
                }
                // A fresh latch makes a wake latched on the old one
                // stale: the live driver claims the queue itself.
                arm_fresh_running_latch(self.state.machine_mut(), self.io.mailbox());
                Ok(true)
            }
        }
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
            let step = match self.state.machine().phase() {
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
            if matches!(self.state.machine().phase(), Phase::Running { step: 0, .. })
                && enter.messages.is_empty()
            {
                *turn_ends = Some(TurnEndReason::Known(TurnEndReasonKind::Completed));
                return Ok(TurnFlow::EarlyFalse);
            }
            self.poll()?;
            self.journal.commit(
                event_type::STEP_START,
                &StepBoundsData {
                    turn,
                    step,
                    extra: RawObject::new(),
                },
                None,
                None,
            )?;
            if let Phase::Running { step: current, .. } = self.state.machine_mut().phase_mut() {
                *current = step;
            }
            self.journal
                .begin_step_recovery(ToolCallRecovery::new(OpenTurnCloseCause::Interrupted));
            let step_result = self.step(&enter);
            if let Some(tool_step) = enter.tool_step {
                self.seams.tools_mut().release_step(tool_step);
            }
            let step_result = match step_result {
                Ok(end) => Ok(end),
                Err(error) => match self.journal.recover_step_results() {
                    Ok(()) => Err(error),
                    Err(recovery_error) => Err(DriverError::StepRecovery {
                        step: Box::new(error),
                        recovery: Box::new(recovery_error),
                    }),
                },
            };
            // finally: stop the recovery observer, then close the step.
            self.journal.clear_step_recovery();
            if let Err(end_error) = self.journal.commit(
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
            if turn_ends.is_some() && self.state.inbox().next_step().is_empty() {
                self.io
                    .events()
                    .serial_turn_stopping(TurnStoppingPayload { turn })
                    .map_err(DriverError::Listener)?;
                dispatch_turn_stopping(self.io.session_id(), self.io.events(), turn)?;
                self.poll()?;
            }
            if turn_ends.is_some() && self.state.inbox().next_step().is_empty() {
                return Ok(TurnFlow::Epilogue);
            }
            target = InboxTarget::NextStep;
        }
    }
}
