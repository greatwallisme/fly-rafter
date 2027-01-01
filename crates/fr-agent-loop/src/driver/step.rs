use super::LoopDriver;
use super::instruction_flow::InstructionFlow;
use super::request::effective_selection;
use super::retry::AttemptEnd;
use super::turn_boundary::decode_pre_step_decision;
use super::{
    AdmissionInputs, AgentOptions, AssembleFacts, DriverError, EVENT_PRE_STEP, EnterStep,
    PreparedStep, RequestBuild, StepEndReason, is_runtime_context_message, is_user_message,
};
use crate::agent_events::ModelSelectionPayload;
use crate::agent_events::PreStepDecision;
use crate::agent_events::PreStepEventPayload;
use crate::agent_events::PreStepPayload;
use crate::inbox::InboxTarget;
use crate::model_selection::route_change_notice;
use crate::outbound::WATERFALL_MODE;
use crate::runtime_context::system_updates;
use fr_wire::RawObject;
use fr_wire::event::AppendOp;
use fr_wire::event::SurfaceOp;
use fr_wire::event::SystemMessageData;
use fr_wire::event::event_type;

/// Maps one pre-step dispatch failure: a coded listener error (the
/// model-switch `MODEL_SWITCH_COMPACTION_FAILED` refusal) becomes a coded
/// `LlmError`; every other failure stays the plain dispatch diagnostic.
fn pre_step_dispatch_error(error: &crate::outbound::DispatchError) -> DriverError {
    if let Ok(value) = serde_json::from_slice::<serde_json::Value>(&error.detail)
        && let Some(code) = value.get("code").and_then(serde_json::Value::as_str)
        && let Some(message) = value.get("error").and_then(serde_json::Value::as_str)
        && let Ok(llm) = fr_llm::error::LlmError::from_failure(&fr_wire::Failure {
            message: message.to_owned(),
            code: code.to_owned(),
            status: None,
            provider_retry_after_ms: None,
            request_id: None,
            trace_id: None,
            offload_images: None,
        })
    {
        return DriverError::Llm(llm);
    }
    DriverError::Dispatch(error.to_string())
}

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
            .inbox_mut()
            .claim(target, turn)
            .map_err(DriverError::Inbox)?;
        // The admitted follow-up selection pins this turn (dsh
        // `onInboxClaimed` + `pinTurn`): a later `SET_OPTIONS` cannot
        // touch the pinned turn and applies from the next step's snapshot
        // once the pin releases.
        self.io.mailbox().pin_selection(turn, &claimed);
        // The step's request selection is read once here (dsh
        // `selection.assembled`, captured at prompt assembly): the
        // route-change notice below and every attempt's request seed
        // consume the same snapshot, so a `SET_OPTIONS` landing mid-step
        // applies from the next step and can never split the two surfaces.
        // The logged header the notice compares against is the same
        // session-read snapshot the seed baselines on.
        let options = self.io.mailbox().effective_options(turn);
        self.state.set_assembled_options(options.clone());
        self.ensure_persisted_header()?;
        let (provider, model, reasoning_effort) = effective_selection(
            &options,
            self.state.persisted_header(),
            self.state.request_header_logged(),
            self.state.selection_recorded(),
        );
        let model_selection = ModelSelectionPayload {
            provider,
            model,
            reasoning_effort: reasoning_effort.map(|effort| effort.as_str().to_owned()),
        };
        let claimed_count = claimed.len();
        let committed = self
            .seams
            .reads_mut()
            .system_sections()
            .map_err(DriverError::Session)?;
        // The model step captures the entries the registry offers the Agent
        // now (dsh `ToolStep.capture` in preStep before assemble): the
        // assembly lists these declarations and every call of the step
        // executes only them.
        let tool_step = self
            .seams
            .tools_mut()
            .capture_step()
            .map_err(DriverError::Tool)?;
        // Every early return after `capture_step` must release the step;
        // the unified release below covers all `?` paths (dsh's preStep
        // releases the ToolStep in a finally-equivalent scope).
        let prepared: Result<PreparedStep, DriverError> = (|| {
            let facts = AssembleFacts {
                provider: Some(model_selection.provider.clone()),
                model: Some(model_selection.model.clone()),
                reasoning_effort: model_selection.reasoning_effort.clone(),
                committed_sections: Some(
                    committed
                        .sections
                        .iter()
                        .map(|section| section.name.clone())
                        .collect(),
                ),
                tool_step: Some(tool_step),
            };
            let assembly = self
                .seams
                .prompt_mut()
                .assemble(&facts)
                .map_err(DriverError::Prompt)?;
            self.poll()?;
            // The kernel chain runs the bus listeners first (dsh: one kernel
            // waterfall wraps every listener and the default tail; the fr port
            // keeps the in-process registry as the middle layer and the
            // runtime-context tail as the innermost). An untouched chain
            // reports the original payload bytes (the identity continuation);
            // a short-circuiting listener's chain value is the decision JSON.
            let wire = PreStepEventPayload {
                session_id: self.io.session_id().as_str().to_owned(),
                messages: claimed,
                turn,
                step,
                model_selection: model_selection.clone(),
            };
            let bytes = serde_json::to_vec(&wire).map_err(|error| {
                DriverError::Dispatch(format!("pre-step payload encode failed: {error}"))
            })?;
            // The instructions fold needs the claimed batch after the
            // waterfall consumed it (dsh's listener closes over `messages`).
            let claimed_copy = self
                .seams
                .instructions_present()
                .then(|| wire.messages.clone());
            let reply = self
                .io
                .events()
                .outbound()
                .dispatch(EVENT_PRE_STEP, WATERFALL_MODE, &bytes)
                .map_err(|error| pre_step_dispatch_error(&error))?;
            let decision = if reply == bytes {
                let runtime_context = self.journal.runtime_context();
                let next_id = self.io.next_id_ref();
                let joined = assembly.joined_sections.clone();
                let sections = assembly.context_sections.clone();
                self.io.events().waterfall_pre_step(
                    PreStepPayload {
                        messages: wire.messages,
                        turn,
                        step,
                        model_selection,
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
                    let (inbox, touched_paths) = self.state.inbox_and_touched_mut();
                    let flow = InstructionFlow::new(
                        inbox,
                        self.journal.runtime_context(),
                        self.io.next_id_ref(),
                        touched_paths,
                        self.seams.reads_mut(),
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
            let decision = match self.seams.skills_mut() {
                None => decision,
                Some(bridge) => match decision {
                    PreStepDecision::Reject => decision,
                    PreStepDecision::Enter {
                        messages,
                        starts_request_series,
                    } => {
                        let messages = bridge
                            .pre_step(self.io.session_id().as_str(), messages)
                            .map_err(DriverError::Skills)?;
                        PreStepDecision::Enter {
                            messages,
                            starts_request_series,
                        }
                    }
                },
            };
            let decision = match self.seams.take_instructions() {
                None => decision,
                Some(mut bridge) => {
                    let folded = {
                        let (inbox, touched_paths) = self.state.inbox_and_touched_mut();
                        let mut flow = InstructionFlow::new(
                            inbox,
                            self.journal.runtime_context(),
                            self.io.next_id_ref(),
                            touched_paths,
                            self.seams.reads_mut(),
                        );
                        flow.instructions_fold(
                            bridge.as_mut(),
                            claimed_copy.as_deref().unwrap_or_default(),
                            decision,
                            step,
                        )
                    };
                    self.seams.restore_instructions(bridge);
                    folded?
                }
            };
            let decision = self.append_route_change_notice(decision, &options, claimed_count, step);
            Ok(match decision {
                PreStepDecision::Reject => PreparedStep::Reject,
                PreStepDecision::Enter {
                    messages,
                    starts_request_series,
                } => PreparedStep::Enter(EnterStep {
                    messages,
                    starts_request_series,
                    assembly,
                    tool_step: Some(tool_step),
                }),
            })
        })();
        match prepared {
            Ok(PreparedStep::Enter(step)) => Ok(PreparedStep::Enter(step)),
            Ok(PreparedStep::Reject) => {
                self.seams.tools_mut().release_step(tool_step);
                Ok(PreparedStep::Reject)
            }
            Err(error) => {
                self.seams.tools_mut().release_step(tool_step);
                Err(error)
            }
        }
    }

    /// Appends the model-selection notice to an admitted batch (dsh
    /// `installModelSelection`'s `agent/pre-step` prepend listener,
    /// core/agent/src/model-selection.ts:113-131).
    ///
    /// The listener is outermost, so its post-`next` append lands after
    /// every inner listener: the runtime context, the skill injections and
    /// the instructions fold. The batch's last message then tells the
    /// model the turns above it came from another route; the first
    /// request a switched route serves carries it, and a failure before
    /// the header commits repeats it on the next request because the
    /// comparison reads the logged header.
    ///
    /// An empty batch the loop would skip stays empty — a notice never
    /// buys a request (dsh `decision.messages.length === 0 && (step === 1
    /// || messages.length > 0)`: the empty first step and the emptied
    /// offered continuation).
    fn append_route_change_notice(
        &self,
        decision: PreStepDecision,
        options: &AgentOptions,
        claimed_count: usize,
        step: u64,
    ) -> PreStepDecision {
        let (mut messages, starts_request_series) = match decision {
            PreStepDecision::Enter {
                messages,
                starts_request_series,
            } => (messages, starts_request_series),
            PreStepDecision::Reject => return decision,
        };
        if messages.is_empty() && (step == 1 || claimed_count > 0) {
            return PreStepDecision::Enter {
                messages,
                starts_request_series,
            };
        }
        // The same effective route and header fallback the request seed
        // applies, so the notice names the route the request runs under.
        let Some(logged) = self.state.persisted_header() else {
            return PreStepDecision::Enter {
                messages,
                starts_request_series,
            };
        };
        if let Some(notice) = route_change_notice(options, logged, self.io.next_id()) {
            messages.push(notice);
        }
        PreStepDecision::Enter {
            messages,
            starts_request_series,
        }
    }
    /// Executes one admitted step (dsh `step`): render once, then retry
    /// the request loop until one attempt settles.
    pub(super) fn step(&mut self, enter: &EnterStep) -> Result<Option<StepEndReason>, DriverError> {
        self.running_position("step outside running phase")?;
        let (turn, step) = self.running_position("step outside running phase")?;
        self.state.set_current_tool_step(enter.tool_step);
        self.poll()?;
        let mut first_attempt = true;
        loop {
            let (config, prepared) = self.prepare_request(turn, step)?;
            self.state.set_current_route(fr_tools::types::ToolRoute {
                provider: config.provider.clone(),
                model: config.model.clone(),
            });
            // `preStep` just assembled this prompt for this step; the first
            // attempt reuses it (the context providers resolved moments ago
            // on the same session state) instead of paying a second
            // cross-plugin context resolution round. Retries refresh so a
            // long backoff still re-reads dynamic context.
            let current = if first_attempt {
                enter.assembly.clone()
            } else {
                let facts = AssembleFacts {
                    provider: Some(config.provider.clone()),
                    model: Some(config.model.clone()),
                    reasoning_effort: config
                        .controls
                        .reasoning_effort
                        .as_ref()
                        .map(|effort| effort.as_str().to_owned()),
                    committed_sections: None,
                    tool_step: enter.tool_step,
                };
                self.seams
                    .prompt_mut()
                    .refresh_context(&enter.assembly, &facts)
                    .map_err(DriverError::Prompt)?
            };
            let context = self.journal.runtime_context().project(
                &current.joined_sections,
                &current.context_sections,
                || self.io.next_id(),
            );
            self.poll()?;
            let starts_request_series = first_attempt && enter.starts_request_series;
            let prepared_ref = prepared.as_ref();
            self.admit_step_inputs(
                enter,
                &AdmissionInputs {
                    context: context.as_ref(),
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
            context,
            first_attempt,
            turn,
            step,
        } = *admission;
        let state = self
            .seams
            .reads_mut()
            .system_sections()
            .map_err(DriverError::Session)?;
        let view = self
            .seams
            .reads_mut()
            .system_prompt_nodes()
            .map_err(DriverError::Session)?;
        let commits = system_updates(
            &state,
            &enter.assembly.system_sections,
            !first_attempt,
            &view,
            || self.io.next_id(),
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
            self.io.emit_user_admitted(self.io.session_id().as_str());
        }
        Ok(())
    }
}
