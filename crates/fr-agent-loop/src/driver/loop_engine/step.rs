use super::super::{
    AdmissionInputs, DriverError, EVENT_PRE_STEP, EnterStep, PreparedCall, PreparedStep,
    RequestBuild, StepEndReason, assistant_message, developer_message, is_runtime_context_message,
    is_user_message, llm_error, request_proposal, to_wire_config, tool_call_views,
};
use crate::agent_events::AssistantStreamPayload;
use crate::agent_events::PreStepDecision;
use crate::agent_events::PreStepEventPayload;
use crate::agent_events::PreStepPayload;
use crate::agent_events::RequestPayload;
use crate::assistant_stream::AssistantStreamAttempt;
use crate::assistant_stream::FrameSink;
use crate::assistant_stream::RevisionAllocator;
use crate::assistant_stream::SettlementType;
use crate::inbox::InboxTarget;
use crate::outbound::WATERFALL_MODE;
use crate::runtime_context::SystemPromptDecisionInput;
use crate::runtime_context::project_system_prompt;
use fr_llm::adapter::GenerateOptions;
use fr_llm::adapter::LlmCallConfig;
use fr_llm::adapter::RequestMessage;
use fr_session::session::canonical_header;
use fr_wire::ContentBlock;
use fr_wire::KnownContentBlock;
use fr_wire::RawObject;
use fr_wire::SessionSeq;
use fr_wire::TrueOnly;
use fr_wire::call_config::CallControls;
use fr_wire::call_config::FinishReason;
use fr_wire::call_config::FinishReasonKind;
use fr_wire::call_config::SystemPromptUpdate;
use fr_wire::call_config::ToolSchema;
use fr_wire::event::AppendOp;
use fr_wire::event::AssistantAttemptData;
use fr_wire::event::AssistantMessageData;
use fr_wire::event::DeveloperMessageData;
use fr_wire::event::EpochHeader;
use fr_wire::event::RequestContextData;
use fr_wire::event::RequestHeaderData;
use fr_wire::event::RequestHeaderReason;
use fr_wire::event::SurfaceOp;
use fr_wire::event::SystemMessageData;
use fr_wire::event::TurnEndReasonKind;
use fr_wire::event::event_type;
use std::collections::HashSet;
use std::sync::Arc;
use std::sync::atomic::Ordering;

use super::super::instruction_flow::{InstructionFlow, tools_changed};
use super::super::retry::{AttemptEnd, RetryFlow, RetryRuling};
use super::super::turn_boundary::decode_pre_step_decision;
use super::LoopDriver;

impl LoopDriver {
    /// Proposes one step boundary (dsh `preStep`): claim, assemble,
    /// waterfall, with abort checks around the assembled prompt.
    #[expect(
        clippy::too_many_lines,
        reason = "the dsh preStep port stays one waterfall-to-decision block"
    )]
    pub(super) fn pre_step(
        &mut self,
        target: InboxTarget,
        turn: u64,
        step: u64,
    ) -> Result<PreparedStep, DriverError> {
        self.running_position("pre-step outside running phase")?;
        let claimed = self
            .state
            .inbox
            .claim(target, turn)
            .map_err(DriverError::Inbox)?;
        // The admitted follow-up selection pins this turn (dsh
        // `onInboxClaimed` + `pinTurn`); a later `SET_OPTIONS` only
        // affects the next turn.
        self.io.mailbox.pin_selection(turn, &claimed);
        let assembly = self.seams.prompt.assemble().map_err(DriverError::Prompt)?;
        self.poll()?;
        // The kernel chain runs the bus listeners first (dsh: one kernel
        // waterfall wraps every listener and the default tail; the fr port
        // keeps the in-process registry as the middle layer and the
        // runtime-context tail as the innermost). An untouched chain
        // reports the original payload bytes (the identity continuation);
        // a short-circuiting listener's chain value is the decision JSON.
        let wire = PreStepEventPayload {
            session_id: self.io.session_id.as_str().to_owned(),
            messages: claimed,
            turn,
            step,
        };
        let bytes = serde_json::to_vec(&wire).map_err(|error| {
            DriverError::Dispatch(format!("pre-step payload encode failed: {error}"))
        })?;
        // The instructions fold needs the claimed batch after the
        // waterfall consumed it (dsh's listener closes over `messages`).
        let claimed_copy = self
            .seams
            .instructions
            .is_some()
            .then(|| wire.messages.clone());
        let reply = self
            .io
            .events
            .outbound()
            .dispatch(EVENT_PRE_STEP, WATERFALL_MODE, &bytes)
            .map_err(|error| DriverError::Dispatch(error.to_string()))?;
        let decision = if reply == bytes {
            let runtime_context = self.journal.runtime_context();
            let next_id = &self.io.next_id;
            let joined = assembly.joined_sections.clone();
            let sections = assembly.context_sections.clone();
            self.io.events.waterfall_pre_step(
                PreStepPayload {
                    messages: wire.messages,
                    turn,
                    step,
                },
                Box::new(move |payload| {
                    let context = runtime_context.project(&joined, &sections, next_id);
                    let mut messages = payload.messages;
                    if let Some(context) = context {
                        messages.push(context);
                    }
                    PreStepDecision::Enter {
                        messages,
                        starts_request_series: false,
                    }
                }),
            )
        } else {
            let decision = decode_pre_step_decision(&reply)?;
            // The kernel chain short-circuited, so the in-process
            // runtime-context tail (the innermost continuation in dsh's
            // single waterfall) never ran. dsh's order is
            // `[...claimed, context, reading]`: the prepended listener
            // appends after a tail that has already put the snapshot in
            // the batch. A short-circuiting listener appends its own
            // messages after the batch it received, so every message past
            // the claimed prefix is a post-context append and the snapshot
            // belongs before them.
            {
                let flow = InstructionFlow::new(
                    &mut self.state.inbox,
                    self.journal.runtime_context(),
                    self.io.next_id.as_ref(),
                    &mut self.state.touched_paths,
                    self.seams.reads.as_mut(),
                );
                flow.insert_runtime_context_after_batch(
                    decision,
                    &wire.messages,
                    &assembly.joined_sections,
                    &assembly.context_sections,
                )
            }
        };
        self.poll()?;
        // The skills pre-step transform (the 16f batch-2 service band):
        // called only on an `Enter` decision (dsh both pre-step
        // listeners early-return a reject untouched), after the
        // runtime-context tail and before the workspace-instructions
        // fold — the skill injections land last in the batch.
        let decision = match self.seams.skills.as_mut() {
            None => decision,
            Some(bridge) => match decision {
                PreStepDecision::Reject => decision,
                PreStepDecision::Enter {
                    messages,
                    starts_request_series,
                } => {
                    let messages = bridge
                        .pre_step(self.io.session_id.as_str(), messages)
                        .map_err(DriverError::Skills)?;
                    PreStepDecision::Enter {
                        messages,
                        starts_request_series,
                    }
                }
            },
        };
        let decision = match self.seams.instructions.take() {
            None => decision,
            Some(mut bridge) => {
                let folded = {
                    let mut flow = InstructionFlow::new(
                        &mut self.state.inbox,
                        self.journal.runtime_context(),
                        self.io.next_id.as_ref(),
                        &mut self.state.touched_paths,
                        self.seams.reads.as_mut(),
                    );
                    flow.instructions_fold(
                        bridge.as_mut(),
                        claimed_copy.as_deref().unwrap_or_default(),
                        decision,
                        step,
                    )
                };
                self.seams.instructions = Some(bridge);
                folded?
            }
        };
        Ok(match decision {
            PreStepDecision::Reject => PreparedStep::Reject,
            PreStepDecision::Enter {
                messages,
                starts_request_series,
            } => PreparedStep::Enter(EnterStep {
                messages,
                starts_request_series,
                assembly,
            }),
        })
    }
    /// Executes one admitted step (dsh `step`): render once, then retry
    /// the request loop until one attempt settles.
    pub(super) fn step(&mut self, enter: &EnterStep) -> Result<Option<StepEndReason>, DriverError> {
        self.running_position("step outside running phase")?;
        let (turn, step) = self.running_position("step outside running phase")?;
        self.poll()?;
        let rendered_prompt = enter.assembly.rendered_prompt.clone();
        let mut first_attempt = true;
        loop {
            let (config, prepared, persisted_header) = self.prepare_request(turn, step)?;
            self.state.current_route = Some(fr_tools::types::ToolRoute {
                provider: config.provider.clone(),
                model: config.model.clone(),
            });
            let current = self
                .seams
                .prompt
                .refresh_context(&enter.assembly)
                .map_err(DriverError::Prompt)?;
            let context = self.journal.runtime_context().project(
                &current.joined_sections,
                &current.context_sections,
                || (self.io.next_id)(),
            );
            self.poll()?;
            let starts_request_series = first_attempt && enter.starts_request_series;
            let prepared_ref = prepared.as_ref();
            let in_history = prepared_ref.is_some_and(|p| {
                p.model.system_prompt_update == Some(SystemPromptUpdate::InHistory)
            });
            let surface_generation = self
                .seams
                .reads
                .surface_generation()
                .map_err(DriverError::Session)?;
            let starts_series = starts_request_series
                || self.state.request_surface_generation != surface_generation
                || (prepared_ref.is_none_or(|p| p.model.tool_update.is_none())
                    && tools_changed(persisted_header.as_ref(), &enter.assembly.tools));
            self.admit_step_inputs(
                enter,
                &AdmissionInputs {
                    rendered_prompt: &rendered_prompt,
                    context: context.as_ref(),
                    in_history,
                    starts_series,
                    first_attempt,
                    turn,
                    step,
                },
            )?;
            first_attempt = false;
            let request = self.build_request(RequestBuild {
                config: &config,
                prepared: prepared_ref,
                tools: &enter.assembly.tools,
                turn,
                step,
                starts_request_series,
                baseline: persisted_header.as_ref(),
            })?;

            let mut live = self.begin_attempt(turn, step);
            let mut started = false;
            let stream_result =
                self.consume_stream(&request, prepared_ref, &mut live, &mut started);
            match stream_result {
                Ok(()) => {}
                Err(error) => {
                    if !started {
                        return Err(error);
                    }
                    let settled = self.settle_interrupted(turn, step, &request, &mut live);
                    if let Err(settlement_error) = settled {
                        return Err(DriverError::Settlement {
                            source: Box::new(error),
                            settlement: Box::new(settlement_error),
                        });
                    }
                    return Err(error);
                }
            }
            let attempt = self.finish_attempt(turn, step, &request, prepared_ref, &mut live);
            match attempt {
                Ok(AttemptEnd::Retry) => {}
                Ok(AttemptEnd::Done(end)) => return Ok(end),
                Err(error) => {
                    if !live.ended() {
                        live.abandon();
                    }
                    return Err(error);
                }
            }
        }
    }
    /// Commits one attempt's model-visible input (dsh step's admission
    /// block): the system-prompt projection's commits, then the claimed
    /// batch with the runtime-context snapshot admitted exactly once.
    pub(super) fn admit_step_inputs(
        &mut self,
        enter: &EnterStep,
        admission: &AdmissionInputs<'_>,
    ) -> Result<(), DriverError> {
        let AdmissionInputs {
            rendered_prompt,
            context,
            in_history,
            starts_series,
            first_attempt,
            turn,
            step,
        } = *admission;
        let nodes = self
            .seams
            .reads
            .system_prompt_nodes()
            .map_err(DriverError::Session)?;
        let commits = project_system_prompt(
            &nodes,
            rendered_prompt,
            SystemPromptDecisionInput {
                in_history,
                starts_series,
            },
            || (self.io.next_id)(),
        );
        for commit in commits {
            self.journal.commit(
                event_type::SYSTEM_MESSAGE,
                &SystemMessageData {
                    turn,
                    step,
                    message: commit.message.clone(),
                    extra: RawObject::new(),
                },
                Some(&commit.intent.surface_op),
                commit.intent.source_event_seqs.as_deref(),
            )?;
        }
        // The runtime-context snapshot is admitted exactly once per step:
        // at the first owned slot, or failing that after the loop
        // (retries never re-admit it).
        let mut context_admitted = false;
        if first_attempt {
            for message in &enter.messages {
                if is_runtime_context_message(message) {
                    if let (true, Some(snapshot)) = (!context_admitted, context) {
                        self.journal.commit(
                            event_type::USER_MESSAGE,
                            snapshot,
                            Some(&SurfaceOp::Append(AppendOp)),
                            None,
                        )?;
                        context_admitted = true;
                    }
                } else {
                    self.journal.commit(
                        event_type::USER_MESSAGE,
                        message,
                        Some(&SurfaceOp::Append(AppendOp)),
                        None,
                    )?;
                }
            }
        }
        if let (false, Some(snapshot)) = (context_admitted, context) {
            self.journal.commit(
                event_type::USER_MESSAGE,
                snapshot,
                Some(&SurfaceOp::Append(AppendOp)),
                None,
            )?;
        }
        // The user-interjection mirror (Q102′A): fire-and-forget once per
        // admitted batch that carries a user-source message (the dsh
        // `agent/pre-step` reset predicate), after the batch committed.
        if first_attempt && enter.messages.iter().any(is_user_message) {
            (self.io.emit_user_admitted)(self.io.session_id.as_str());
        }
        Ok(())
    }
    /// Resolves the request config and binds its adapter (dsh
    /// `prepareRequest`), tolerating `NO_ADAPTER` for middleware-proposed
    /// routes.
    pub(super) fn prepare_request(
        &mut self,
        turn: u64,
        step: u64,
    ) -> Result<(LlmCallConfig, Option<PreparedCall>, Option<EpochHeader>), DriverError> {
        let persisted = self
            .seams
            .reads
            .request_header()
            .map_err(DriverError::Session)?;
        // The effective route: the turn-pinned selection first, then the
        // live declared options (the M3 ACP model-control face).
        let options = self
            .io
            .mailbox
            .pinned_selection(turn)
            .unwrap_or_else(|| self.io.mailbox.declared_options());
        let route = LlmCallConfig {
            provider: options.provider.clone().unwrap_or_default(),
            model: options.model.clone().unwrap_or_default(),
            controls: CallControls::default(),
            agent_loop: false,
        };
        // A loop instance starts from its declared route, restoring only
        // an explicit effort owned by that exact model.
        let persisted_effort = persisted
            .as_ref()
            .filter(|header| {
                header.config.provider == route.provider && header.config.model == route.model
            })
            .filter(|header| {
                header
                    .adapter_defaults
                    .as_ref()
                    .is_none_or(|defaults| defaults.reasoning_effort.is_none())
            })
            .and_then(|header| header.config.controls.reasoning_effort.clone());
        let effort = options.reasoning_effort.clone().or(persisted_effort);
        let seed = if self.state.request_header_logged {
            request_proposal(
                persisted
                    .as_ref()
                    .expect("the instance logged the header it now folds"),
            )
        } else {
            let mut seed = route;
            seed.controls.reasoning_effort = effort;
            seed.controls.max_tokens = options.max_tokens;
            seed
        };
        let proposed = self
            .io
            .events
            .waterfall_request(RequestPayload { turn, step }, Box::new(move |_| seed));
        self.poll()?;
        if proposed.provider.is_empty() || proposed.model.is_empty() {
            return Err(DriverError::Text(format!(
                "agent \"{}\" has no provider/model: set AgentOptions.provider and AgentOptions.model or supply both via the agent/request waterfall",
                self.io.session_id
            )));
        }
        match self.seams.llm.prepare_call(&proposed) {
            Ok(prepared) => Ok((prepared.config.clone(), Some(prepared), persisted)),
            Err(error) if error.code() == "NO_ADAPTER" => Ok((proposed, None, persisted)),
            Err(error) => Err(DriverError::Llm(error)),
        }
    }
    /// Logs the resolved header snapshot (dsh buildRequest's three-state
    /// publication): the first request is `initial`/`resume`, a changed
    /// canonical header is `change` with the tool delta, and an unchanged
    /// header on a series boundary is `series` alone. The change test is
    /// the dsh `headerEquals` (order-sensitive wire-JSON schema compare).
    pub(in crate::driver) fn log_request_header(
        &mut self,
        header: &EpochHeader,
        baseline: Option<&EpochHeader>,
        starts_series: bool,
    ) -> Result<Option<SessionSeq>, DriverError> {
        if !self.state.request_header_logged {
            let reason = if baseline.is_none() {
                RequestHeaderReason::Initial
            } else {
                RequestHeaderReason::Resume
            };
            let event = self.journal.commit(
                event_type::REQUEST_HEADER,
                &RequestHeaderData {
                    header: header.clone(),
                    reason,
                    starts_series: starts_series.then_some(TrueOnly),
                    extra: RawObject::new(),
                },
                None,
                None,
            )?;
            self.state.request_header_logged = true;
            return Ok(Some(event.seq));
        }
        if baseline.is_none_or(|logged| !fr_session::session::header_equals(logged, header)) {
            let event = self.journal.commit(
                event_type::REQUEST_HEADER,
                &RequestHeaderData {
                    header: header.clone(),
                    reason: RequestHeaderReason::Change,
                    starts_series: starts_series.then_some(TrueOnly),
                    extra: RawObject::new(),
                },
                None,
                None,
            )?;
            return Ok(Some(event.seq));
        }
        if starts_series {
            self.journal.commit(
                event_type::REQUEST_HEADER,
                &RequestHeaderData {
                    header: header.clone(),
                    reason: RequestHeaderReason::Series,
                    starts_series: None,
                    extra: RawObject::new(),
                },
                None,
                None,
            )?;
        }
        Ok(None)
    }
    /// Appends the `developer/message` describing tool additions and removals
    /// against the baseline header (dsh the tool-delta developer turn). The
    /// `headerSeq` is carried exactly when an addition is present.
    pub(super) fn commit_tool_delta(
        &mut self,
        baseline: &EpochHeader,
        tools: &[ToolSchema],
        turn: u64,
        step: u64,
        header_seq: SessionSeq,
    ) -> Result<(), DriverError> {
        let previous: HashSet<&str> = baseline
            .tools
            .as_deref()
            .unwrap_or_default()
            .iter()
            .map(|tool| tool.name.as_str())
            .collect();
        let current: HashSet<&str> = tools.iter().map(|tool| tool.name.as_str()).collect();
        let additions: Vec<ContentBlock> = tools
            .iter()
            .filter(|tool| !previous.contains(tool.name.as_str()))
            .map(|tool| {
                ContentBlock::Known(KnownContentBlock::ToolAddition {
                    tool_name: tool.name.clone(),
                })
            })
            .collect();
        let mut content = additions.clone();
        content.extend(
            baseline
                .tools
                .as_deref()
                .unwrap_or_default()
                .iter()
                .filter(|tool| !current.contains(tool.name.as_str()))
                .map(|tool| {
                    ContentBlock::Known(KnownContentBlock::ToolRemoval {
                        tool_name: tool.name.clone(),
                    })
                }),
        );
        if content.is_empty() {
            return Ok(());
        }
        let message = developer_message((self.io.next_id)(), content);
        self.journal.commit(
            event_type::DEVELOPER_MESSAGE,
            &DeveloperMessageData {
                turn,
                step,
                message,
                header_seq: (!additions.is_empty()).then_some(header_seq),
                extra: RawObject::new(),
            },
            Some(&SurfaceOp::Append(AppendOp)),
            None,
        )?;
        Ok(())
    }
    /// Logs the resolved envelope and derives the request from the
    /// admitted surface (dsh `buildRequest`). The derived messages are
    /// freshly read values; Rust ownership is the freeze.
    pub(super) fn build_request(
        &mut self,
        input: RequestBuild<'_>,
    ) -> Result<GenerateOptions, DriverError> {
        let RequestBuild {
            config,
            prepared,
            tools,
            turn,
            step,
            starts_request_series,
            baseline,
        } = input;
        let surface_generation = self
            .seams
            .reads
            .surface_generation()
            .map_err(DriverError::Session)?;
        let header = canonical_header(&EpochHeader {
            config: to_wire_config(config),
            adapter_defaults: prepared.and_then(|p| p.adapter_defaults),
            tools: (!tools.is_empty()).then(|| tools.to_vec()),
        });
        let starts_series =
            starts_request_series || self.state.request_surface_generation != surface_generation;
        let header_seq = self.log_request_header(&header, baseline, starts_series)?;
        if let (Some(baseline), Some(header_seq)) = (baseline, header_seq) {
            self.commit_tool_delta(baseline, tools, turn, step, header_seq)?;
        }
        self.state.request_surface_generation = surface_generation;

        let request_context = RequestContextData {
            provider: config.provider.clone(),
            model: config.model.clone(),
            context_window: prepared.and_then(|p| p.model.context.map(|c| c.context_window)),
            system_prompt_update: prepared.and_then(|p| p.model.system_prompt_update),
            extra: RawObject::new(),
        };
        if self
            .seams
            .reads
            .request_context()
            .map_err(DriverError::Session)?
            .as_ref()
            != Some(&request_context)
        {
            self.journal
                .commit(event_type::REQUEST_CONTEXT, &request_context, None, None)?;
        }
        self.poll()?;
        let messages = self
            .seams
            .reads
            .derive_messages()
            .map_err(DriverError::Session)?
            .into_iter()
            .map(RequestMessage::Durable)
            .collect();
        Ok(GenerateOptions {
            provider: config.provider.clone(),
            model: config.model.clone(),
            reasoning_effort: config.controls.reasoning_effort.clone(),
            messages,
            system: None,
            tools: header.tools,
            tool_history: Some(
                self.seams
                    .reads
                    .tool_history()
                    .map_err(DriverError::Session)?,
            ),
            temperature: config.controls.temperature,
            max_tokens: config.controls.max_tokens,
            stop: config.controls.stop.clone(),
            signal: None,
            session_id: Some(self.io.session_id.clone()),
            purpose: None,
        })
    }
    /// Builds one attempt frame publisher bound to this driver's counters
    /// (dsh the `AssistantStreamAttempt` construction).
    pub(super) fn begin_attempt(&mut self, turn: u64, step: u64) -> AssistantStreamAttempt {
        self.state.assistant_attempt_counter += 1;
        let attempt = self.state.assistant_attempt_counter;
        let revision = Arc::clone(&self.state.assistant_stream_revision);
        let events = Arc::clone(&self.io.events);
        let session_id = self.io.session_id.as_str().to_owned();
        let next_revision: RevisionAllocator =
            Box::new(move || revision.fetch_add(1, Ordering::Relaxed) + 1);
        let emit: FrameSink = Box::new(move |frame| {
            events.emit_assistant_stream(&AssistantStreamPayload {
                session_id: session_id.clone(),
                frame: frame.clone(),
            });
        });
        AssistantStreamAttempt::new(
            &self.io.session_id,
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
            .llm
            .begin(request, prepared)
            .map_err(DriverError::Llm)?;
        let result = self.pump_generation(&generation, live, started);
        if result.is_err() {
            // Best effort: flag the worker cancelled, then discard the
            // buffered tail — the interrupted settlement below already
            // derives from the delivered prefix, so nothing will drain
            // again and the buffer would otherwise outlive the attempt.
            drop(self.seams.llm.abort(&generation));
            drop(self.seams.llm.release(&generation));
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
            let drained = self.seams.llm.drain(generation).map_err(DriverError::Llm)?;
            let time = (self.io.clock)();
            for chunk in drained.chunks {
                live.push(time, chunk)
                    .map_err(|rejection| DriverError::Text(rejection.to_string()))?;
            }
            if drained.done {
                // dsh checks the signal once more after the loop ends.
                return self.poll();
            }
            // No frame waits on a parked loop (PRD 22 batching).
            self.io.events.flush_stream_mirror();
            self.io.mailbox.wait_step();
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
                    (self.io.next_id)(),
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
        if let Some(failure) = failure {
            {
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
            }
            let ruling = RetryFlow::new(
                &self.io.session_id,
                &self.io.events,
                &self.io.mailbox,
                &mut self.journal,
            )
            .retry_ruling(turn, step, request, prepared, &failure)?;
            self.poll()?;
            let Some(ruling) = ruling else {
                return Err(DriverError::Llm(llm_error(&failure)));
            };
            let (delay_ms, wire_retry_id, wire_retry) = match ruling {
                RetryRuling::InProcess => (0.0, None, None),
                RetryRuling::Scheduled {
                    delay_ms,
                    retry_id,
                    retry,
                } => (delay_ms, retry_id, retry),
            };
            RetryFlow::new(
                &self.io.session_id,
                &self.io.events,
                &self.io.mailbox,
                &mut self.journal,
            )
            .settle_retry_wait(
                turn,
                step,
                &failure,
                delay_ms,
                wire_retry_id.as_deref(),
                wire_retry,
            )?;
            return Ok(AttemptEnd::Retry);
        }
        let message = assistant_message(
            (self.io.next_id)(),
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
        if matches!(finish, FinishReason::Known(FinishReasonKind::MaxTokens)) {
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
}
