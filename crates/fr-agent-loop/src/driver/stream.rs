use super::LoopDriver;
use super::retry::{AttemptEnd, RetryFlow, RetryRuling};
use super::{DriverError, PreparedCall, assistant_message, llm_error, tool_call_views};
use crate::agent_events::AssistantStreamPayload;
use crate::assistant_stream::AssistantStreamAttempt;
use crate::assistant_stream::FrameSink;
use crate::assistant_stream::RevisionAllocator;
use crate::assistant_stream::SettlementType;
use fr_llm::adapter::GenerateOptions;
use fr_wire::RawObject;
use fr_wire::TrueOnly;
use fr_wire::call_config::FinishReason;
use fr_wire::call_config::FinishReasonKind;
use fr_wire::event::AppendOp;
use fr_wire::event::AssistantAttemptData;
use fr_wire::event::AssistantMessageData;
use fr_wire::event::SurfaceOp;
use fr_wire::event::TurnEndReasonKind;
use fr_wire::event::event_type;
use std::sync::Arc;
use std::sync::atomic::Ordering;

impl LoopDriver {
    /// Builds one attempt frame publisher bound to this driver's counters
    /// (dsh the `AssistantStreamAttempt` construction).
    pub(super) fn begin_attempt(&mut self, turn: u64, step: u64) -> AssistantStreamAttempt {
        let attempt = self.state.next_attempt();
        let revision = Arc::clone(self.state.assistant_stream_revision());
        let events = self.io.events_handle();
        let session_id = self.io.session_id().as_str().to_owned();
        let next_revision: RevisionAllocator =
            Box::new(move || revision.fetch_add(1, Ordering::Relaxed) + 1);
        let emit: FrameSink = Box::new(move |frame| {
            events.emit_assistant_stream(&AssistantStreamPayload {
                session_id: session_id.clone(),
                frame: frame.clone(),
            });
        });
        AssistantStreamAttempt::new(
            self.io.session_id(),
            attempt,
            turn,
            step,
            next_revision,
            emit,
        )
    }
    /// Consumes one generation (dsh the stream for-await): begin, start,
    /// then poll-drain-park until the terminal batch lands. On any
    /// failure the generation is best-effort aborted; the settlement
    /// below derives from the delivered prefix.
    pub(super) fn consume_stream(
        &mut self,
        request: &GenerateOptions,
        prepared: Option<&PreparedCall>,
        live: &mut AssistantStreamAttempt,
        started: &mut bool,
    ) -> Result<(), DriverError> {
        let generation = self
            .seams
            .llm_mut()
            .begin(request, prepared)
            .map_err(DriverError::Llm)?;
        let result = self.pump_generation(&generation, live, started);
        if result.is_err() {
            // Best effort: flag the worker cancelled, then discard the
            // buffered tail — the interrupted settlement below already
            // derives from the delivered prefix, so nothing will drain
            // again and the buffer would otherwise outlive the attempt.
            drop(self.seams.llm_mut().abort(&generation));
            drop(self.seams.llm_mut().release(&generation));
        }
        result
    }
    pub(super) fn pump_generation(
        &mut self,
        generation: &str,
        live: &mut AssistantStreamAttempt,
        started: &mut bool,
    ) -> Result<(), DriverError> {
        self.poll()?;
        live.start();
        *started = true;
        loop {
            self.poll()?;
            let drained = self
                .seams
                .llm_mut()
                .drain(generation)
                .map_err(DriverError::Llm)?;
            let time = self.io.clock();
            for chunk in drained.chunks {
                live.push(time, chunk)
                    .map_err(|rejection| DriverError::Text(rejection.to_string()))?;
            }
            if drained.done {
                // dsh checks the signal once more after the loop ends.
                return self.poll();
            }
            // No frame waits on a parked loop (PRD 22 batching).
            self.io.events().flush_stream_mirror();
            self.io.mailbox().wait_step();
        }
    }
    /// Settles one interrupted or failed stream (dsh the catch arm):
    /// aborted with visible content commits an interrupted
    /// `assistant/message`, otherwise an `assistant/attempt`.
    pub(super) fn settle_interrupted(
        &mut self,
        turn: u64,
        step: u64,
        request: &GenerateOptions,
        live: &mut AssistantStreamAttempt,
    ) -> Result<(), DriverError> {
        let aborted = self.abort_cause().is_some();
        if aborted {
            let content = live.interrupted_blocks();
            if !content.is_empty() {
                let message = assistant_message(
                    self.io.next_id(),
                    content,
                    &request.provider,
                    &request.model,
                    live,
                )?;
                let stream = live.stream();
                let usage = live.usage();
                let driver = &mut *self;
                live.settle(SettlementType::AssistantMessage, move || {
                    driver
                        .journal
                        .commit(
                            event_type::ASSISTANT_MESSAGE,
                            &AssistantMessageData {
                                turn,
                                step,
                                message,
                                stream,
                                usage,
                                interrupted: Some(TrueOnly),
                                extra: RawObject::new(),
                            },
                            Some(&SurfaceOp::Append(AppendOp)),
                            None,
                        )
                        .map(|event| event.seq)
                })?;
                return Ok(());
            }
        }
        let stream = live.stream();
        let driver = &mut *self;
        live.settle(SettlementType::AssistantAttempt, move || {
            driver
                .journal
                .commit(
                    event_type::ASSISTANT_ATTEMPT,
                    &AssistantAttemptData {
                        turn,
                        step,
                        stream,
                        extra: RawObject::new(),
                    },
                    None,
                    None,
                )
                .map(|event| event.seq)
        })?;
        Ok(())
    }
    /// Settles one completed stream (dsh the post-stream block): failed
    /// finishes settle an attempt and consult the retry waterfall;
    /// successful ones commit the message and continue into tools.
    #[expect(
        clippy::too_many_lines,
        reason = "the dsh post-stream settlement and retry branch stay one block"
    )]
    pub(super) fn finish_attempt(
        &mut self,
        turn: u64,
        step: u64,
        request: &GenerateOptions,
        prepared: Option<&PreparedCall>,
        live: &mut AssistantStreamAttempt,
    ) -> Result<AttemptEnd, DriverError> {
        let finish = live.finish();
        let failure = match &finish {
            FinishReason::Known(
                FinishReasonKind::Error { failure } | FinishReasonKind::Aborted { failure },
            ) => Some(failure.clone()),
            _ => None,
        };
        // A failed attempt is logged before the request-finish waterfall
        // (the dsh order); a non-failure attempt is logged only after the
        // waterfall returns, and only when it is discarded for a retry.
        if failure.is_some() {
            self.settle_attempt(turn, step, live)?;
        }
        let attempt_id = live.attempt_id.clone();
        let usage = live.usage();
        let ruling = RetryFlow::new(
            self.io.session_id(),
            self.io.events(),
            self.io.mailbox(),
            &mut self.journal,
        )
        .request_finish_ruling(
            turn,
            step,
            request,
            prepared,
            &attempt_id,
            &finish,
            usage,
        )?;
        self.poll()?;
        if let Some(ruling) = ruling {
            if failure.is_none() {
                self.settle_attempt(turn, step, live)?;
            }
            let (delay_ms, wire_retry_id, wire_retry) = match ruling {
                RetryRuling::InProcess => (0.0, None, None),
                RetryRuling::Scheduled {
                    delay_ms,
                    retry_id,
                    retry,
                } => (delay_ms, retry_id, retry),
            };
            let failure_for_wait = failure.clone().unwrap_or_else(|| fr_wire::Failure {
                message: "retry requested".to_owned(),
                code: "RETRY".to_owned(),
                status: None,
                provider_retry_after_ms: None,
                request_id: None,
                offload_images: None,
                trace_id: None,
            });
            RetryFlow::new(
                self.io.session_id(),
                self.io.events(),
                self.io.mailbox(),
                &mut self.journal,
            )
            .settle_retry_wait(
                turn,
                step,
                &failure_for_wait,
                delay_ms,
                wire_retry_id.as_deref(),
                wire_retry,
            )?;
            return Ok(AttemptEnd::Retry);
        }
        if let Some(failure) = failure {
            return Err(DriverError::Llm(llm_error(&failure)));
        }
        let message = assistant_message(
            self.io.next_id(),
            live.blocks()
                .map_err(|error| DriverError::Text(error.to_string()))?,
            &request.provider,
            &request.model,
            live,
        )?;
        {
            let settle_message = message.clone();
            let stream = live.stream();
            let usage = live.usage();
            let driver = &mut *self;
            live.settle(SettlementType::AssistantMessage, move || {
                driver
                    .journal
                    .commit(
                        event_type::ASSISTANT_MESSAGE,
                        &AssistantMessageData {
                            turn,
                            step,
                            message: settle_message,
                            stream,
                            usage,
                            interrupted: None,
                            extra: RawObject::new(),
                        },
                        Some(&SurfaceOp::Append(AppendOp)),
                        None,
                    )
                    .map(|event| event.seq)
            })?;
        }
        if matches!(
            finish,
            FinishReason::Known(FinishReasonKind::MaxTokens { .. })
        ) {
            return Ok(AttemptEnd::Done(Some(TurnEndReasonKind::MaxTokens)));
        }
        let tool_calls = tool_call_views(&message);
        if tool_calls.is_empty() {
            return Ok(AttemptEnd::Done(Some(TurnEndReasonKind::Completed)));
        }
        let concluded = self.execute_tool_calls(turn, step, &tool_calls)?;
        Ok(AttemptEnd::Done(
            concluded.then_some(TurnEndReasonKind::Completed),
        ))
    }

    /// Logs one discarded attempt as `assistant/attempt` (the dsh
    /// `live.settle('assistant/attempt', ...)`).
    fn settle_attempt(
        &mut self,
        turn: u64,
        step: u64,
        live: &mut AssistantStreamAttempt,
    ) -> Result<(), DriverError> {
        let stream = live.stream();
        let driver = &mut *self;
        live.settle(SettlementType::AssistantAttempt, move || {
            driver
                .journal
                .commit(
                    event_type::ASSISTANT_ATTEMPT,
                    &AssistantAttemptData {
                        turn,
                        step,
                        stream,
                        extra: RawObject::new(),
                    },
                    None,
                    None,
                )
                .map(|event| event.seq)
        })?;
        Ok(())
    }
}
