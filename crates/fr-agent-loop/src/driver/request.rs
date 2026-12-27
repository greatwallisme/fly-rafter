use super::LoopDriver;
use super::{
    AgentOptions, DriverError, PreparedCall, RequestBuild, developer_message, request_proposal,
    to_wire_config,
};
use crate::agent_events::RequestPayload;
use fr_llm::adapter::GenerateOptions;
use fr_llm::adapter::LlmCallConfig;
use fr_llm::adapter::RequestMessage;
use fr_wire::ContentBlock;
use fr_wire::KnownContentBlock;
use fr_wire::RawObject;
use fr_wire::SessionSeq;
use fr_wire::TrueOnly;
use fr_wire::call_config::CallControls;
use fr_wire::call_config::ToolSchema;
use fr_wire::event::AppendOp;
use fr_wire::event::DeveloperMessageData;
use fr_wire::event::EpochHeader;
use fr_wire::event::RequestContextData;
use fr_wire::event::RequestHeaderData;
use fr_wire::event::RequestHeaderReason;
use fr_wire::event::SurfaceOp;
use fr_wire::event::event_type;
use std::collections::HashSet;

/// The inputs of one request seed (dsh `prepareRequest`'s `seedConfig`).
#[derive(Clone, Copy)]
pub(super) struct RequestSeed<'a> {
    /// The selection effective for this step: the pre-step snapshot of
    /// the pin-then-declared read.
    pub(super) options: &'a AgentOptions,
    /// The session's latest request header (a resumed conversation's
    /// baseline); `None` on a fresh session.
    pub(super) header: Option<&'a EpochHeader>,
    /// Whether this instance already published a header: then `header`
    /// is the seed baseline instead of the selection alone.
    pub(super) header_logged: bool,
}

/// The config one request proposes: dsh `prepareRequest` composed with
/// the `installModelSelection` `agent/request` override.
///
/// dsh agent-loop/src/agent.ts:583-590 and core/agent/src/model-selection.ts:97-112;
/// fr inlines the override at the seed because no plugin listens to
/// `agent/request`.
///
/// The first request of an instance seeds from the selection alone: its
/// route, its explicit effort, and its output cap. A resumed instance
/// restores only an effort the logged header owns explicitly for that
/// exact model (dsh `persistedReasoningEffort`). Every later request seeds
/// from the logged header minus the adapter-derived values and then
/// overlays the selection's route and effort — so a `/model` switch
/// reaches the next request instead of riding the previous header, the
/// previous model's explicit effort never follows a switched route, and a
/// selection declaring no route keeps the logged one (the middleware
/// route tolerance).
#[must_use]
pub(super) fn request_seed(seed: RequestSeed<'_>) -> LlmCallConfig {
    let provider = seed.options.provider.clone().unwrap_or_default();
    let model = seed.options.model.clone().unwrap_or_default();
    let persisted_effort = seed
        .header
        .filter(|header| header.config.provider == provider && header.config.model == model)
        .filter(|header| {
            header
                .adapter_defaults
                .as_ref()
                .is_none_or(|defaults| defaults.reasoning_effort.is_none())
        })
        .and_then(|header| header.config.controls.reasoning_effort.clone());
    let effort = seed.options.reasoning_effort.clone().or(persisted_effort);
    let Some(header) = seed.header.filter(|_| seed.header_logged) else {
        return LlmCallConfig {
            provider,
            model,
            controls: CallControls {
                reasoning_effort: effort,
                max_tokens: seed.options.max_tokens,
                ..CallControls::default()
            },
            agent_loop: false,
        };
    };
    let mut config = request_proposal(header);
    if seed.options.provider.is_some() {
        config.provider = provider;
    }
    if seed.options.model.is_some() {
        config.model = model;
    }
    config.controls.reasoning_effort = effort;
    config
}

impl LoopDriver {
    /// Loads the session's logged header once per driver lifetime. dsh
    /// reads `session.requestHeader()` per step; the fr seam caches the
    /// snapshot because the full tool declaration list crosses the session
    /// wire. The pre-step route-change notice and the request seed read
    /// the same snapshot.
    pub(super) fn ensure_persisted_header(&mut self) -> Result<(), DriverError> {
        if !self.state.persisted_header_loaded() {
            let header = self
                .seams
                .reads_mut()
                .request_header()
                .map_err(DriverError::Session)?;
            self.state.load_persisted_header(header);
        }
        Ok(())
    }

    /// Resolves the request config and binds its adapter (dsh
    /// `prepareRequest`), tolerating `NO_ADAPTER` for middleware-proposed
    /// routes.
    ///
    /// The seed reads the step's pre-step selection snapshot
    /// (`TurnState::assembled_options`), so every attempt of one step
    /// routes the same.
    pub(super) fn prepare_request(
        &mut self,
        turn: u64,
        step: u64,
    ) -> Result<(LlmCallConfig, Option<PreparedCall>), DriverError> {
        self.ensure_persisted_header()?;
        // An instance that logged a header holds its snapshot: the seed
        // baseline is a logged fact, never a stale guess.
        if self.state.request_header_logged() && self.state.persisted_header().is_none() {
            return Err(DriverError::Text(format!(
                "agent \"{}\": logged request header is missing from the session read",
                self.io.session_id()
            )));
        }
        let seed = request_seed(RequestSeed {
            options: self.state.assembled_options(),
            header: self.state.persisted_header(),
            header_logged: self.state.request_header_logged(),
        });
        let proposed = self
            .io
            .events()
            .waterfall_request(RequestPayload { turn, step }, Box::new(move |_| seed));
        self.poll()?;
        if proposed.provider.is_empty() || proposed.model.is_empty() {
            return Err(DriverError::Text(format!(
                "agent \"{}\" has no provider/model: set AgentOptions.provider and AgentOptions.model or supply both via the agent/request waterfall",
                self.io.session_id()
            )));
        }
        match self.seams.llm_mut().prepare_call(&proposed) {
            Ok(prepared) => Ok((prepared.config.clone(), Some(prepared))),
            Err(error) if error.code() == "NO_ADAPTER" => Ok((proposed, None)),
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
        if !self.state.request_header_logged() {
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
            self.state.mark_request_header_logged();
            return Ok(Some(event.seq));
        }
        if baseline.is_none_or(|logged| {
            !std::ptr::eq(logged, header) && !fr_session::session::header_equals(logged, header)
        }) {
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
        let message = developer_message(self.io.next_id(), content);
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
    #[expect(
        clippy::too_many_lines,
        reason = "the request build keeps the durable header/context/message sequence in one ordered path"
    )]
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
        } = input;
        let surface_generation = self
            .seams
            .reads_mut()
            .surface_generation()
            .map_err(DriverError::Session)?;
        // Build the canonical envelope directly: canonical_header(&header)
        // would deep-clone the full tool declaration list a second time.
        let adapter_defaults = prepared
            .and_then(|p| p.adapter_defaults)
            .filter(|defaults| {
                defaults.reasoning_effort.is_some() || defaults.max_tokens.is_some()
            });
        let config_wire = to_wire_config(config);
        let starts_series =
            starts_request_series || self.state.request_surface_generation() != surface_generation;
        let baseline = self.state.take_persisted_header();
        let header_logged_before = self.state.request_header_logged();
        // Stable steps reuse the persisted header object: comparing the tool
        // slice directly avoids cloning ~50 schemas and re-serializing the
        // whole declaration list on every request.
        let same_as_baseline = baseline.as_ref().is_some_and(|logged| {
            logged.config == config_wire
                && logged.adapter_defaults == adapter_defaults
                && logged.tools.as_deref().unwrap_or_default() == tools
        });
        let owned_header = if same_as_baseline {
            None
        } else {
            Some(EpochHeader {
                config: config_wire,
                adapter_defaults,
                tools: (!tools.is_empty()).then(|| tools.to_vec()),
            })
        };
        let header_seq = if let Some(header) = owned_header.as_ref().or(baseline.as_ref()) {
            self.log_request_header(header, baseline.as_ref(), starts_series)?
        } else {
            return Err(DriverError::Text(format!(
                "agent \"{}\": request header baseline is missing",
                self.io.session_id()
            )));
        };
        if let (Some(baseline), Some(header_seq)) = (baseline.as_ref(), header_seq) {
            self.commit_tool_delta(baseline, tools, turn, step, header_seq)?;
        }
        // A committed initial/resume/change header becomes the next step's
        // cached baseline; an unchanged/series step keeps the existing one.
        let header_committed = !header_logged_before || header_seq.is_some();
        if header_committed {
            let next = match owned_header {
                Some(header) => header,
                None => baseline
                    .as_ref()
                    .ok_or_else(|| {
                        DriverError::Text(format!(
                            "agent \"{}\": logged request header is missing",
                            self.io.session_id()
                        ))
                    })?
                    .clone(),
            };
            self.state.restore_persisted_header(Some(next));
            // A committed header or tool delta may have changed the
            // declaration history; re-validate the tool-history cache on the
            // next request assembly.
            self.state.set_tool_history_unneeded(false);
        } else {
            self.state.restore_persisted_header(baseline);
        }
        self.state
            .set_request_surface_generation(surface_generation);

        let request_context = RequestContextData {
            provider: config.provider.clone(),
            model: config.model.clone(),
            context_window: prepared.and_then(|p| p.model.context.map(|c| c.context_window)),
            system_prompt_update: prepared.and_then(|p| p.model.system_prompt_update),
            extra: RawObject::new(),
        };
        if self
            .seams
            .reads_mut()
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
            .reads_mut()
            .derive_messages()
            .map_err(DriverError::Session)?
            .into_iter()
            .map(RequestMessage::Durable)
            .collect();
        // With no declaration updates and the logged tool list equal to the
        // active one, the provider projection with `tool_history: None` is
        // byte-identical to the folded history (it falls back to the current
        // tools); remember that fact and skip the full tool-list read/transfer
        // until a header or tool delta commits.
        let tool_history = if self.state.tool_history_unneeded() {
            None
        } else {
            let history = self
                .seams
                .reads_mut()
                .tool_history()
                .map_err(DriverError::Session)?;
            let equivalent = history.updates.is_empty()
                && fr_session::session::header_tools_equal(Some(&history.tools), tools);
            if equivalent {
                self.state.set_tool_history_unneeded(true);
                None
            } else {
                Some(history)
            }
        };
        Ok(GenerateOptions {
            provider: config.provider.clone(),
            model: config.model.clone(),
            reasoning_effort: config.controls.reasoning_effort.clone(),
            messages,
            system: None,
            tools: (!tools.is_empty()).then(|| tools.to_vec()),
            tool_history,
            temperature: config.controls.temperature,
            max_tokens: config.controls.max_tokens,
            stop: config.controls.stop.clone(),
            signal: None,
            session_id: Some(self.io.session_id().clone()),
            purpose: None,
        })
    }
}
