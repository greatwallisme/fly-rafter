use super::LoopDriver;
use super::{
    DriverError, PreparedCall, RequestBuild, developer_message, request_proposal, to_wire_config,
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

impl LoopDriver {
    /// Resolves the request config and binds its adapter (dsh
    /// `prepareRequest`), tolerating `NO_ADAPTER` for middleware-proposed
    /// routes.
    pub(super) fn prepare_request(
        &mut self,
        turn: u64,
        step: u64,
    ) -> Result<(LlmCallConfig, Option<PreparedCall>), DriverError> {
        // The persisted header is the session's single-writer baseline. Read
        // it once per driver lifetime (resume/first step); daemon steps reuse
        // the cached snapshot instead of serializing the full tool declaration
        // list over the session wire every step.
        if !self.state.persisted_header_loaded() {
            let header = self
                .seams
                .reads_mut()
                .request_header()
                .map_err(DriverError::Session)?;
            self.state.load_persisted_header(header);
        }
        // The effective route: the turn-pinned selection first, then the
        // live declared options (the M3 ACP model-control face).
        let options = self
            .io
            .mailbox()
            .pinned_selection(turn)
            .unwrap_or_else(|| self.io.mailbox().declared_options());
        let route = LlmCallConfig {
            provider: options.provider.clone().unwrap_or_default(),
            model: options.model.clone().unwrap_or_default(),
            controls: CallControls::default(),
            agent_loop: false,
        };
        // A loop instance starts from its declared route, restoring only
        // an explicit effort owned by that exact model.
        let persisted_effort = self
            .state
            .persisted_header()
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
        let seed = if self.state.request_header_logged() {
            let Some(persisted) = self.state.persisted_header() else {
                return Err(DriverError::Text(format!(
                    "agent \"{}\": logged request header is missing from the session read",
                    self.io.session_id()
                )));
            };
            request_proposal(persisted)
        } else {
            let mut seed = route;
            seed.controls.reasoning_effort = effort;
            seed.controls.max_tokens = options.max_tokens;
            seed
        };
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
