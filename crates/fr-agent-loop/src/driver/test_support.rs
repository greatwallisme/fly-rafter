use super::AgentOptions;
use super::DrainedGeneration;
use super::DriverDeps;
use super::DriverError;
use super::InstructionsBridge;
use super::LoopDriver;
use super::PreparedCall;
use super::PromptAssembly;
use super::RestoreView;
use super::SessionReads;
use super::SkillPreStep;
use super::SystemPromptFace;
use super::ToolExecution;
use super::ToolExecutionMode;
use super::ToolExecutionResult;
use super::ToolPrepared;
use super::ToolSettlement;
use super::ToolsFace;
use crate::agent_events::AgentEvents;
use crate::outbound::Outbound;
use crate::plugin_shell::InboundCommand;
use crate::plugin_shell::SessionMap;
use crate::plugin_shell::session_mailbox;
use crate::session_client::SessionClientError;
use dougong_abi::HostExports;
use dougong_abi::STATUS_OK;
use fr_llm::adapter::GenerateOptions;
use fr_llm::adapter::LlmCallConfig;
use fr_llm::adapter::RequestMessage;
use fr_llm::adapter::ResolvedModelInfo;
use fr_llm::error::LlmError;
use fr_wire::event::CancelCause;
use fr_wire::event::EpochHeader;
use fr_wire::event::SessionEventData;
use fr_wire::event::SurfaceOp;
use fr_wire::ids::ToolCallId;
use fr_wire::message::Message;
use fr_wire::stream::KnownStreamChunk;
use fr_wire::stream::StreamChunk;
use std::ffi::c_void;
use std::sync::Arc;
use std::sync::Mutex;
use std::sync::atomic::AtomicU64;
use std::sync::atomic::Ordering;
use std::time::Duration;
use std::time::Instant;

/// The in-memory session the fake provider and the read seam share:
/// every append commits a typed event; the read faces fold over the
/// committed log (the single-writer simplification of the service
/// contract).
pub(super) struct TestSession {
    pub(super) next_seq: u64,
    pub(super) events: Vec<fr_wire::event::SessionEvent>,
    pub(super) begins: usize,
    /// A one-shot append refusal (the seam-fault probe for a journal
    /// commit failure): the next append of the armed event type fails
    /// without committing, then the cell clears.
    pub(super) fail_append: Option<String>,
}

impl TestSession {
    pub(super) fn new() -> Self {
        Self {
            next_seq: 0,
            events: Vec::new(),
            begins: 0,
            fail_append: None,
        }
    }

    /// Arms the one-shot refusal for the named event type.
    pub(super) fn refuse_next_append(&mut self, type_name: &str) {
        self.fail_append = Some(type_name.to_owned());
    }

    /// Consumes the armed refusal when the payload's type matches.
    fn refuses(&mut self, payload: &serde_json::Value) -> bool {
        match (&self.fail_append, payload["type"].as_str()) {
            (Some(armed), Some(type_name)) if armed == type_name => {
                self.fail_append = None;
                true
            }
            _ => false,
        }
    }

    /// Appends one typed `request/header` event as a previous instance
    /// would have logged it (the resumed-session fixture).
    pub(super) fn log_header(&mut self, header: EpochHeader) {
        self.events.push(fr_wire::event::SessionEvent {
            seq: fr_wire::SessionSeq::new(self.next_seq)
                .expect("fixture seqs stay within the safe-integer domain"),
            time: 1_700_000_000_000,
            data: SessionEventData::RequestHeader(fr_wire::event::RequestHeaderData {
                header,
                reason: fr_wire::event::RequestHeaderReason::Initial,
                starts_series: None,
                extra: fr_wire::RawObject::new(),
            }),
            ignorable: None,
            surface_op: None,
            source_event_seqs: None,
        });
        self.next_seq += 1;
    }

    pub(super) fn append(&mut self, payload: &serde_json::Value) -> fr_wire::event::SessionEvent {
        let event = fr_wire::event::SessionEvent {
            seq: fr_wire::SessionSeq::new(self.next_seq)
                .expect("fixture seqs stay within the safe-integer domain"),
            time: 1_700_000_000_000,
            data: decode_event(
                payload["type"].as_str().unwrap_or_default(),
                &payload["data"],
            ),
            ignorable: None,
            surface_op: payload
                .get("surfaceOp")
                .and_then(|v| serde_json::from_value(v.clone()).ok()),
            source_event_seqs: payload
                .get("sourceEventSeqs")
                .and_then(|v| serde_json::from_value::<Vec<fr_wire::SessionSeq>>(v.clone()).ok()),
        };
        self.next_seq += 1;
        self.events.push(event.clone());
        event
    }

    pub(super) fn typed(&self, name: &str) -> Vec<&fr_wire::event::SessionEvent> {
        self.events
            .iter()
            .filter(|event| event.event_type() == name)
            .collect()
    }
}

/// Decodes one appended data payload back into typed event data (the
/// fake folds only the faces the driver reads).
pub(super) fn decode_event(type_name: &str, data: &serde_json::Value) -> SessionEventData {
    match type_name {
        "turn/start" => SessionEventData::TurnStart(
            serde_json::from_value(data.clone()).expect("turn/start data"),
        ),
        "turn/end" => {
            SessionEventData::TurnEnd(serde_json::from_value(data.clone()).expect("turn/end data"))
        }
        "step/start" => SessionEventData::StepStart(
            serde_json::from_value(data.clone()).expect("step start data"),
        ),
        "step/end" => {
            SessionEventData::StepEnd(serde_json::from_value(data.clone()).expect("step end data"))
        }
        "user/message" => SessionEventData::UserMessage(
            serde_json::from_value(data.clone()).expect("user message"),
        ),
        "developer/message" => SessionEventData::DeveloperMessage(
            serde_json::from_value(data.clone()).expect("developer message"),
        ),
        "system/message" => SessionEventData::SystemMessage(
            serde_json::from_value(data.clone()).expect("system message"),
        ),
        "assistant/message" => SessionEventData::AssistantMessage(
            serde_json::from_value(data.clone()).expect("assistant message"),
        ),
        "assistant/attempt" => SessionEventData::AssistantAttempt(
            serde_json::from_value(data.clone()).expect("assistant attempt"),
        ),
        "tool/call" => {
            SessionEventData::ToolCall(serde_json::from_value(data.clone()).expect("tool call"))
        }
        "tool/result" => {
            SessionEventData::ToolResult(serde_json::from_value(data.clone()).expect("tool result"))
        }
        "request/header" => SessionEventData::RequestHeader(
            serde_json::from_value(data.clone()).expect("request header"),
        ),
        "request/context" => SessionEventData::RequestContext(
            serde_json::from_value(data.clone()).expect("request context"),
        ),
        "agent/inbox/spliced" => SessionEventData::Unknown(fr_wire::event::UnknownEventData {
            type_name: "agent/inbox/spliced".to_owned(),
            data: serde_json::from_value(data.clone()).expect("inbox splice"),
        }),
        other => SessionEventData::Unknown(fr_wire::event::UnknownEventData {
            type_name: other.to_owned(),
            data: serde_json::from_value(data.clone()).expect("unknown data"),
        }),
    }
}

/// Serves the append contract over the shared test session.
pub(super) unsafe extern "C" fn serving_require(
    host: *mut c_void,
    _service: *const u8,
    _service_len: usize,
    method: u32,
    in_data: *const u8,
    in_len: usize,
    out_buf: *mut u8,
    cap: usize,
    out_len: *mut usize,
) -> i32 {
    // SAFETY: the vtable contract passes the test-owned box, valid
    // for the harness lifetime, and one readable payload slice.
    let session = unsafe { &*(host.cast::<Arc<Mutex<TestSession>>>()) };
    // SAFETY: `in_len` nonzero with `in_data` non-null, valid for
    // `in_len` readable bytes per the vtable contract.
    let payload: serde_json::Value = unsafe {
        serde_json::from_slice(fr_host_link::read_host_slice(in_data, in_len))
            .expect("append request is JSON")
    };
    let reply = if method == fr_wire::services::session_projections::METHOD_UPDATE {
        serde_json::Value::Null
    } else {
        let event = {
            let mut session = session.lock().expect("test session lock");
            if session.refuses(&payload) {
                return dougong_abi::STATUS_FAILED;
            }
            session.append(&payload)
        };
        serde_json::json!({
            "event": {
                "type": payload["type"],
                "seq": event.seq.get(),
                "time": event.time,
                "data": payload["data"],
            }
        })
    };
    let bytes = serde_json::to_vec(&reply).expect("reply serializes");
    // SAFETY: the vtable contract guarantees the caller-owned buffer.
    let written = unsafe { dougong_abi::write_out(&bytes, out_buf, cap, out_len) };
    if written {
        STATUS_OK
    } else {
        dougong_abi::STATUS_CAPACITY
    }
}

pub(super) unsafe extern "C" fn quiet_emit(
    _host: *mut c_void,
    _event: *const u8,
    _event_len: usize,
    _payload: *const u8,
    _payload_len: usize,
) -> i32 {
    STATUS_OK
}

/// One injectable session-read failure (the seam-fault probe).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum ReadFault {
    /// Fail the first `request_header` read.
    RequestHeader,
    /// Fail the first `surface_generation` read.
    SurfaceGeneration,
    /// Fail the first `derive_messages` read.
    DeriveMessages,
    /// Fail the first `system_prompt_nodes` read.
    SystemPromptNodes,
}

/// The read-seam double over the same committed log.
pub(super) struct TestReads {
    pub(super) session: Arc<Mutex<TestSession>>,
    /// A one-shot shared failure cell: the named method returns a
    /// transport refusal once, then heals (the availability probe).
    /// Shared so a test can arm it after the driver took the seam.
    pub(super) fault: Arc<Mutex<Option<ReadFault>>>,
}

impl TestReads {
    /// Consumes the armed fault when it names `which`.
    pub(super) fn injected(&self, which: ReadFault) -> Option<SessionClientError> {
        let armed = {
            let mut fault = self.fault.lock().expect("read fault lock");
            if *fault == Some(which) {
                *fault = None;
                true
            } else {
                false
            }
        };
        armed.then(|| SessionClientError::Reply(format!("injected {which:?} failure")))
    }
}

impl SessionReads for TestReads {
    fn restore(&mut self) -> Result<RestoreView, SessionClientError> {
        let session = self.session.lock().expect("test session lock");
        let surface = surface_seqs(&session.events);
        Ok(RestoreView {
            events: session.events.clone(),
            surface,
        })
    }

    fn request_header(&mut self) -> Result<Option<EpochHeader>, SessionClientError> {
        if let Some(error) = self.injected(ReadFault::RequestHeader) {
            return Err(error);
        }
        let session = self.session.lock().expect("test session lock");
        Ok(session
            .events
            .iter()
            .rev()
            .find_map(|event| match &event.data {
                SessionEventData::RequestHeader(data) => Some(data.header.clone()),
                _ => None,
            }))
    }

    fn request_context(
        &mut self,
    ) -> Result<Option<fr_wire::event::RequestContextData>, SessionClientError> {
        let session = self.session.lock().expect("test session lock");
        Ok(session
            .events
            .iter()
            .rev()
            .find_map(|event| match &event.data {
                SessionEventData::RequestContext(data) => Some(data.clone()),
                _ => None,
            }))
    }

    fn derive_messages(&mut self) -> Result<Vec<Message>, SessionClientError> {
        if let Some(error) = self.injected(ReadFault::DeriveMessages) {
            return Err(error);
        }
        let session = self.session.lock().expect("test session lock");
        Ok(session
            .events
            .iter()
            .filter_map(|event| match &event.data {
                SessionEventData::UserMessage(message)
                | SessionEventData::AssistantMessage(fr_wire::event::AssistantMessageData {
                    message,
                    ..
                }) if matches!(event.surface_op, Some(SurfaceOp::Append(_))) => {
                    Some(message.clone())
                }
                _ => None,
            })
            .collect())
    }

    fn tool_history(&mut self) -> Result<fr_wire::call_config::ToolHistory, SessionClientError> {
        Ok(fr_wire::call_config::ToolHistory {
            tools: Vec::new(),
            updates: Vec::new(),
        })
    }

    fn surface_generation(&mut self) -> Result<u64, SessionClientError> {
        if let Some(error) = self.injected(ReadFault::SurfaceGeneration) {
            return Err(error);
        }
        let session = self.session.lock().expect("test session lock");
        Ok(session
            .events
            .iter()
            .filter(|event| matches!(event.surface_op, Some(SurfaceOp::Replace(_))))
            .count() as u64)
    }

    fn system_prompt_nodes(
        &mut self,
    ) -> Result<crate::runtime_context::SystemNodesView, SessionClientError> {
        if let Some(error) = self.injected(ReadFault::SystemPromptNodes) {
            return Err(error);
        }
        let session = self.session.lock().expect("test session lock");
        let surface = surface_events(&session.events);
        let nodes = surface
            .iter()
            .filter_map(|event| match &event.data {
                SessionEventData::SystemMessage(data) => {
                    let is_empty = match &data.message {
                        Message::Known(known) => known.content().is_empty(),
                        Message::Other(_) => false,
                    };
                    Some(crate::runtime_context::SystemPromptNode {
                        seq: event.seq,
                        is_empty,
                    })
                }
                _ => None,
            })
            .collect();
        let surface_empty = surface.is_empty();
        drop(surface);
        drop(session);
        Ok(crate::runtime_context::SystemNodesView {
            nodes,
            surface_empty,
        })
    }

    fn system_sections(
        &mut self,
    ) -> Result<fr_system_prompt::admission::SectionAdmissions, SessionClientError> {
        let session = self.session.lock().expect("test session lock");
        let mut state = fr_system_prompt::admission::SectionAdmissions::default();
        for event in &session.events {
            state = fr_system_prompt::admission::apply(&state, event);
        }
        drop(session);
        Ok(state)
    }
}

/// The surviving surface events in order (append adds, replace swaps the
/// cited range for the replacing event).
fn surface_events(events: &[fr_wire::event::SessionEvent]) -> Vec<&fr_wire::event::SessionEvent> {
    let mut surface: Vec<&fr_wire::event::SessionEvent> = Vec::new();
    for event in events {
        match &event.surface_op {
            Some(SurfaceOp::Append(_)) => surface.push(event),
            Some(SurfaceOp::Replace(op)) => {
                let start = surface.iter().position(|entry| entry.seq == op.start_seq);
                let end = surface.iter().position(|entry| entry.seq == op.end_seq);
                if let (Some(start), Some(end)) = (start, end) {
                    surface.splice(start..=end, [event]);
                } else {
                    surface.push(event);
                }
            }
            None => {}
        }
    }
    surface
}

pub(super) fn surface_seqs(
    events: &[fr_wire::event::SessionEvent],
) -> std::collections::HashSet<fr_wire::SessionSeq> {
    events
        .iter()
        .filter(|event| matches!(event.surface_op, Some(SurfaceOp::Append(_))))
        .map(|event| event.seq)
        .collect()
}

pub(super) fn single_text(message: &Message) -> Option<String> {
    let Message::Known(known) = message else {
        return None;
    };
    match known.content().first() {
        Some(fr_wire::ContentBlock::Known(fr_wire::KnownContentBlock::Text { text })) => {
            Some(text.clone())
        }
        _ => None,
    }
}

/// The prompt double: one fixed assembly (empty sections, no tools).
pub(super) struct FixedPrompt {
    pub(super) text: &'static str,
}

impl SystemPromptFace for FixedPrompt {
    fn assemble(
        &mut self,
        _facts: &crate::driver::AssembleFacts,
    ) -> Result<PromptAssembly, String> {
        Ok(self.assembly())
    }

    fn refresh_context(
        &mut self,
        _assembly: &PromptAssembly,
        _facts: &crate::driver::AssembleFacts,
    ) -> Result<PromptAssembly, String> {
        Ok(self.assembly())
    }
}

impl FixedPrompt {
    pub(super) fn assembly(&self) -> PromptAssembly {
        PromptAssembly {
            rendered_prompt: self.text.to_owned(),
            system_sections: Vec::new(),
            context_sections: Vec::new(),
            joined_sections: String::new(),
            tools: Vec::new(),
        }
    }
}

/// One scripted generation: the chunks buffered at `begin`, with an
/// optional mid-stream cancel injected after the first drain.
pub(super) struct Script {
    pub(super) chunks: Vec<StreamChunk>,
    pub(super) cancel_after_first_batch: bool,
    /// A waking input injected right after the cancel (the
    /// waking-after-abort classification probe).
    pub(super) followup_after_cancel: bool,
    /// Fail `prepare_call` with `NO_ADAPTER` (the middleware-route
    /// tolerance probe).
    pub(super) prepare_no_adapter: bool,
}

/// The LLM double (Q84-B2 face over scripted generations).
pub(super) struct ScriptedLlm {
    pub(super) session: Arc<Mutex<TestSession>>,
    pub(super) mailbox: Option<Arc<crate::plugin_shell::SessionMailbox>>,
    pub(super) scripts: std::collections::VecDeque<Script>,
    pub(super) prepared: Vec<LlmCallConfig>,
    pub(super) in_history: bool,
    /// The model-visible batch each `begin` received, in request
    /// order (the pre-step decision consumption probe).
    pub(super) requests: Vec<Vec<RequestMessage>>,
}

impl ScriptedLlm {
    pub(super) fn text_generation(text: &str) -> Script {
        Script {
            chunks: vec![
                StreamChunk::Known(KnownStreamChunk::TextDelta {
                    index: 0,
                    text: text.to_owned(),
                }),
                finish_stop(),
            ],
            cancel_after_first_batch: false,
            followup_after_cancel: false,
            prepare_no_adapter: false,
        }
    }
}

/// One script whose answer requests `count` tool calls (the blocks
/// the assembler folds into tool-call content).
pub(super) fn with_tool_calls(count: usize) -> Script {
    let mut chunks = Vec::new();
    for index in 0..u64::try_from(count).expect("fixture count fits u64") {
        let id = ToolCallId::new(format!("call-{index}"));
        chunks.push(StreamChunk::Known(KnownStreamChunk::BlockStart {
            index,
            block_type: "tool-call".to_owned(),
        }));
        chunks.push(StreamChunk::Known(KnownStreamChunk::ToolCallDelta {
            index,
            id: id.clone(),
            name: Some("bash".to_owned()),
            arguments_delta: "{}".to_owned(),
        }));
        chunks.push(StreamChunk::Known(KnownStreamChunk::BlockEnd {
            index,
            block: fr_wire::ContentBlock::Known(fr_wire::KnownContentBlock::ToolCall {
                id,
                name: "bash".to_owned(),
                arguments: "{}".to_owned(),
            }),
        }));
    }
    chunks.push(StreamChunk::Known(KnownStreamChunk::Finish {
        reason: fr_wire::FinishReason::Known(fr_wire::call_config::FinishReasonKind::ToolCalls),
        replay_state: None,
        request_id: None,
        trace_id: None,
    }));
    Script {
        chunks,
        cancel_after_first_batch: false,
        followup_after_cancel: false,
        prepare_no_adapter: false,
    }
}

pub(super) fn finish_stop() -> StreamChunk {
    StreamChunk::Known(KnownStreamChunk::Finish {
        reason: fr_wire::FinishReason::Known(fr_wire::call_config::FinishReasonKind::Stop),
        replay_state: None,
        request_id: None,
        trace_id: None,
    })
}

pub(super) fn finish_error(message: &str) -> StreamChunk {
    StreamChunk::Known(KnownStreamChunk::Finish {
        reason: fr_wire::FinishReason::Known(fr_wire::call_config::FinishReasonKind::Error {
            failure: fr_wire::Failure {
                message: message.to_owned(),
                code: "SERVER".to_owned(),
                status: Some(500),
                provider_retry_after_ms: None,
                request_id: None,
                offload_images: None,
                trace_id: None,
            },
        }),
        replay_state: None,
        request_id: None,
        trace_id: None,
    })
}

impl super::LlmFace for ScriptedLlm {
    fn prepare_call(&mut self, config: &LlmCallConfig) -> Result<PreparedCall, LlmError> {
        self.prepared.push(config.clone());
        if self
            .scripts
            .front()
            .is_some_and(|script| script.prepare_no_adapter)
        {
            return Err(LlmError::try_new(
                "no adapter registered for provider \"p\"",
                "NO_ADAPTER",
                None,
                None,
                None,
                None,
            )
            .expect("the static no-adapter rejection is impossible"));
        }
        Ok(PreparedCall {
            prepared_id: None,
            config: config.clone(),
            model: ResolvedModelInfo {
                system_prompt_update: self
                    .in_history
                    .then_some(fr_wire::call_config::SystemPromptUpdate::InHistory),
                ..ResolvedModelInfo::default()
            },
            adapter_defaults: None,
            retry_policy: None,
        })
    }

    fn begin(
        &mut self,
        request: &GenerateOptions,
        _prepared: Option<&PreparedCall>,
    ) -> Result<String, LlmError> {
        self.session.lock().expect("test session lock").begins += 1;
        self.requests.push(request.messages.clone());
        let id = format!(
            "g{}",
            self.session.lock().expect("test session lock").begins
        );
        Ok(id)
    }

    fn drain(&mut self, generation: &str) -> Result<DrainedGeneration, LlmError> {
        let index: usize = generation[1..].parse().expect("generation index");
        let Some(script) = self.scripts.get_mut(index - 1) else {
            return Ok(DrainedGeneration::default());
        };
        if script.chunks.is_empty() {
            return Ok(DrainedGeneration {
                chunks: Vec::new(),
                done: true,
            });
        }
        let cancel_now = script.cancel_after_first_batch;
        let followup = script.followup_after_cancel;
        let take = if cancel_now { 1 } else { script.chunks.len() };
        let chunks: Vec<StreamChunk> = script.chunks.drain(..take).collect();
        let done = script.chunks.is_empty();
        if cancel_now {
            // Deliver the cancel with the first batch: the driver's
            // next poll applies it mid-stream, after the batch's
            // chunks are already visible.
            if let Some(mailbox) = &self.mailbox {
                mailbox.enqueue(InboundCommand::Cancel {
                    cause: CancelCause::User,
                    keep_inbox: false,
                });
                if followup {
                    mailbox.enqueue(InboundCommand::Input {
                        target: crate::inbox::InboxTarget::NextStep,
                        message: user_message("wake", "after abort"),
                        wakeup: true,
                    });
                }
            }
            script.cancel_after_first_batch = false;
        }
        Ok(DrainedGeneration { chunks, done })
    }

    fn abort(&mut self, _generation: &str) -> Result<(), LlmError> {
        Ok(())
    }

    fn release(&mut self, _generation: &str) -> Result<(), LlmError> {
        Ok(())
    }
}

/// One scheduler-order observation: a dispatch with the in-flight
/// count after it, or a settled-drain with the drained ids and the
/// remaining in-flight count.
#[derive(Clone, Debug, PartialEq)]
pub(super) enum Transition {
    Dispatch(String, usize),
    Drain(Vec<String>, usize),
}

/// The tools double: configurable mode (per-call overrides for mixed
/// groups, a dispatch-time flip for lazy reclassification); dispatch
/// settles through the mailbox notification so the scheduler's wait
/// path is real, and every dispatch/drain lands on a timeline the
/// scheduling pins assert over.
pub(super) struct ScriptedTools {
    pub(super) mailbox: Option<Arc<crate::plugin_shell::SessionMailbox>>,
    pub(super) mode: ToolExecutionMode,
    /// Per-call-id mode overrides (the mixed-group probe).
    pub(super) mode_overrides: std::collections::HashMap<String, ToolExecutionMode>,
    /// Flip the target call to `Exclusive` once the trigger call
    /// dispatches (the lazy-reclassification probe).
    pub(super) flip_on_dispatch: Option<(String, String)>,
    pub(super) results: std::collections::VecDeque<ToolExecutionResult>,
    pub(super) settled: Vec<(ToolCallId, ToolSettlement)>,
    pub(super) dispatches: Vec<ToolExecution>,
    /// Enqueue a cancel when the first dispatch runs (the tool-abort
    /// probe): later pool calls never start.
    pub(super) cancel_on_dispatch: bool,
    /// The dispatched-but-undrained call ids, and the dispatch/drain
    /// order with in-flight counts.
    pub(super) in_flight_now: Vec<String>,
    pub(super) timeline: Vec<Transition>,
    /// A one-shot settle-pull failure (the tools-availability probe):
    /// the next `settled` reports it instead of the queue.
    pub(super) settle_fault: Option<String>,
    /// Captured model steps (dsh `ToolStep.capture`).
    pub(super) captured: usize,
    /// Released model step ids (dsh `ToolStep` lifetime).
    pub(super) released: Vec<u64>,
    /// Apply one live selection when the named call dispatches (the
    /// mid-turn model switch probe).
    pub(super) switch_on_dispatch: Option<(String, crate::plugin_shell::RouteSelection)>,
}

/// The base parallel tools double over one mailbox.
pub(super) fn base_tools(mailbox: &Arc<crate::plugin_shell::SessionMailbox>) -> ScriptedTools {
    ScriptedTools {
        mailbox: Some(Arc::clone(mailbox)),
        mode: ToolExecutionMode::Parallel,
        mode_overrides: std::collections::HashMap::new(),
        flip_on_dispatch: None,
        results: Vec::new().into(),
        settled: Vec::new(),
        dispatches: Vec::new(),
        cancel_on_dispatch: false,
        in_flight_now: Vec::new(),
        timeline: Vec::new(),
        settle_fault: None,
        captured: 0,
        released: Vec::new(),
        switch_on_dispatch: None,
    }
}

impl ToolsFace for ScriptedTools {
    fn capture_step(&mut self) -> Result<u64, String> {
        self.captured += 1;
        Ok(7)
    }

    fn release_step(&mut self, step: u64) {
        self.released.push(step);
    }

    fn execution_mode(&mut self, exec: &ToolExecution) -> ToolExecutionMode {
        self.mode_overrides
            .get(exec.call_id.as_str())
            .copied()
            .unwrap_or(self.mode)
    }

    fn prepare(&mut self, exec: &ToolExecution) -> Result<ToolPrepared, String> {
        Ok(ToolPrepared::Dispatch { exec: exec.clone() })
    }

    fn dispatch(&mut self, exec: &ToolExecution) -> Result<(), String> {
        self.dispatches.push(exec.clone());
        let id = exec.call_id.to_string();
        if let Some((trigger, target)) = self.flip_on_dispatch.clone()
            && id == trigger
        {
            self.mode_overrides
                .insert(target, ToolExecutionMode::Exclusive);
            self.flip_on_dispatch = None;
        }
        if self
            .switch_on_dispatch
            .as_ref()
            .is_some_and(|(call, _)| *call == id)
            && let Some((_, selection)) = self.switch_on_dispatch.take()
            && let Some(mailbox) = &self.mailbox
        {
            mailbox.apply_selection(&selection);
        }
        self.in_flight_now.push(id.clone());
        self.timeline
            .push(Transition::Dispatch(id, self.in_flight_now.len()));
        if self.cancel_on_dispatch {
            self.cancel_on_dispatch = false;
            if let Some(mailbox) = &self.mailbox {
                mailbox.enqueue(InboundCommand::Cancel {
                    cause: CancelCause::User,
                    keep_inbox: false,
                });
            }
        }
        let result = self.results.pop_front().unwrap_or(ToolExecutionResult {
            content: vec![fr_wire::ContentBlock::Known(
                fr_wire::KnownContentBlock::Text {
                    text: "done".to_owned(),
                },
            )],
            is_error: false,
            error: None,
            meta: None,
            additional_contexts: Vec::new(),
            concludes_turn: false,
        });
        self.settled.push((
            exec.call_id.clone(),
            ToolSettlement {
                result,
                needs_post: false,
            },
        ));
        if let Some(mailbox) = &self.mailbox {
            mailbox.notify_tool_settled();
        }
        Ok(())
    }

    fn settled(&mut self) -> Result<Vec<(ToolCallId, ToolSettlement)>, String> {
        if let Some(fault) = self.settle_fault.take() {
            return Err(fault);
        }
        let taken = std::mem::take(&mut self.settled);
        let drained: Vec<String> = taken.iter().map(|(id, _)| id.to_string()).collect();
        for id in &drained {
            if let Some(position) = self.in_flight_now.iter().position(|live| live == id) {
                self.in_flight_now.remove(position);
            }
        }
        if !drained.is_empty() {
            self.timeline
                .push(Transition::Drain(drained, self.in_flight_now.len()));
        }
        Ok(taken)
    }

    fn finalize(
        &mut self,
        _exec: &ToolExecution,
        result: ToolExecutionResult,
    ) -> Result<ToolExecutionResult, String> {
        Ok(result)
    }

    fn finish(
        &mut self,
        _exec: &ToolExecution,
        result: ToolExecutionResult,
    ) -> Result<ToolExecutionResult, String> {
        Ok(result)
    }
}

/// A lock-shared double handle: the driver consumes the boxed face,
/// the test retains the Arc for inspection.
pub(super) struct SharedLlm(pub(super) Arc<Mutex<ScriptedLlm>>);

impl super::LlmFace for SharedLlm {
    fn prepare_call(&mut self, config: &LlmCallConfig) -> Result<PreparedCall, LlmError> {
        self.0.lock().expect("llm double lock").prepare_call(config)
    }

    fn begin(
        &mut self,
        request: &GenerateOptions,
        prepared: Option<&PreparedCall>,
    ) -> Result<String, LlmError> {
        self.0
            .lock()
            .expect("llm double lock")
            .begin(request, prepared)
    }

    fn drain(&mut self, generation: &str) -> Result<DrainedGeneration, LlmError> {
        self.0.lock().expect("llm double lock").drain(generation)
    }

    fn abort(&mut self, generation: &str) -> Result<(), LlmError> {
        self.0.lock().expect("llm double lock").abort(generation)
    }

    fn release(&mut self, generation: &str) -> Result<(), LlmError> {
        self.0.lock().expect("llm double lock").release(generation)
    }
}

pub(super) struct SharedTools(pub(super) Arc<Mutex<ScriptedTools>>);

impl ToolsFace for SharedTools {
    fn capture_step(&mut self) -> Result<u64, String> {
        self.0.lock().expect("tools double lock").capture_step()
    }

    fn release_step(&mut self, step: u64) {
        self.0.lock().expect("tools double lock").release_step(step);
    }

    fn execution_mode(&mut self, exec: &ToolExecution) -> ToolExecutionMode {
        self.0
            .lock()
            .expect("tools double lock")
            .execution_mode(exec)
    }

    fn prepare(&mut self, exec: &ToolExecution) -> Result<ToolPrepared, String> {
        self.0.lock().expect("tools double lock").prepare(exec)
    }

    fn dispatch(&mut self, exec: &ToolExecution) -> Result<(), String> {
        self.0.lock().expect("tools double lock").dispatch(exec)
    }

    fn settled(&mut self) -> Result<Vec<(ToolCallId, ToolSettlement)>, String> {
        self.0.lock().expect("tools double lock").settled()
    }

    fn finalize(
        &mut self,
        exec: &ToolExecution,
        result: ToolExecutionResult,
    ) -> Result<ToolExecutionResult, String> {
        self.0
            .lock()
            .expect("tools double lock")
            .finalize(exec, result)
    }

    fn finish(
        &mut self,
        exec: &ToolExecution,
        result: ToolExecutionResult,
    ) -> Result<ToolExecutionResult, String> {
        self.0
            .lock()
            .expect("tools double lock")
            .finish(exec, result)
    }

    fn cancel_in_flight(&mut self) {
        self.0.lock().expect("tools double lock").cancel_in_flight();
    }
}

/// The prompt double with a mutable tool list (the tool-delta gate
/// probe): turns swap the assembled tools between assembles.
pub(super) struct MutablePrompt {
    pub(super) text: &'static str,
    pub(super) tools: Arc<Mutex<Vec<fr_wire::call_config::ToolSchema>>>,
}

impl SystemPromptFace for MutablePrompt {
    fn assemble(
        &mut self,
        _facts: &crate::driver::AssembleFacts,
    ) -> Result<PromptAssembly, String> {
        Ok(PromptAssembly {
            rendered_prompt: self.text.to_owned(),
            system_sections: Vec::new(),
            context_sections: Vec::new(),
            joined_sections: String::new(),
            tools: self.tools.lock().expect("prompt tools lock").clone(),
        })
    }

    fn refresh_context(
        &mut self,
        assembly: &PromptAssembly,
        _facts: &crate::driver::AssembleFacts,
    ) -> Result<PromptAssembly, String> {
        Ok(assembly.clone())
    }
}

/// The harness twin with the mutable prompt (the tool-gate tests);
/// returns the prompt's tool-list handle alongside the harness.
pub(super) fn harness_with_prompt(
    scripts: Vec<Script>,
    in_history: bool,
    initial_tools: Vec<fr_wire::call_config::ToolSchema>,
) -> (Harness, Arc<Mutex<Vec<fr_wire::call_config::ToolSchema>>>) {
    let session = Arc::new(Mutex::new(TestSession::new()));
    let admitted: Arc<Mutex<Vec<String>>> = Arc::new(Mutex::new(Vec::new()));
    let read_fault: Arc<Mutex<Option<ReadFault>>> = Arc::new(Mutex::new(None));
    let session_handle = Box::into_raw(Box::new(Arc::clone(&session)));
    let outbound = Outbound::new(HostExports {
        grant: crate::outbound::quiet_grant,
        dispatch: crate::outbound::identity_dispatch,
        host_handle: session_handle.cast::<c_void>(),
        require: serving_require,
        emit: quiet_emit,
        realm_spawn: fr_wire::vtable::realm_stubs::spawn,
        realm_retire: fr_wire::vtable::realm_stubs::retire,
        realm_require: fr_wire::vtable::realm_stubs::require,
        ..fr_wire::vtable::inert_host_exports()
    });
    let events = Arc::new(AgentEvents::new(outbound, Arc::new(|_warning: &str| {})));
    let map = SessionMap::new(outbound);
    let mailbox = session_mailbox(&map, "s1");
    let reads = TestReads {
        session: Arc::clone(&session),
        fault: Arc::clone(&read_fault),
    };
    let next_counter = Arc::new(AtomicU64::new(0));
    let next_id = Box::new(move || {
        fr_wire::MessageId::new(format!(
            "id-{}",
            next_counter.fetch_add(1, Ordering::Relaxed)
        ))
    });
    let prompt_tools = Arc::new(Mutex::new(initial_tools));
    let tools = Arc::new(Mutex::new(base_tools(&mailbox)));
    let llm = Arc::new(Mutex::new(ScriptedLlm {
        session: Arc::clone(&session),
        mailbox: Some(Arc::clone(&mailbox)),
        scripts: scripts.into(),
        prepared: Vec::new(),
        requests: Vec::new(),
        in_history,
    }));
    let driver = LoopDriver::new(
        "s1",
        AgentOptions {
            provider: Some("p".to_owned()),
            model: Some("m".to_owned()),
            reasoning_effort: None,
            max_tokens: None,
        },
        Arc::clone(&mailbox),
        Arc::clone(&events),
        DriverDeps {
            reads: Box::new(reads),
            prompt: Box::new(MutablePrompt {
                text: "system",
                tools: Arc::clone(&prompt_tools),
            }),
            llm: Box::new(SharedLlm(Arc::clone(&llm))),
            tools: Box::new(SharedTools(Arc::clone(&tools))),
            instructions: None,
            skills: None,
            clock: Box::new(|| 1_700_000_000_000),
            next_id,
            max_parallel_tool_calls: Box::new(move || 10),
            emit_user_admitted: {
                let admitted = Arc::clone(&admitted);
                Box::new(move |agent: &str| {
                    admitted
                        .lock()
                        .expect("admitted lock")
                        .push(agent.to_owned());
                })
            },
        },
    )
    .expect("driver restores");
    (
        Harness {
            session,
            mailbox,
            driver,
            tools,
            llm,
            admitted,
            read_fault,
        },
        prompt_tools,
    )
}

pub(super) struct Harness {
    pub(super) session: Arc<Mutex<TestSession>>,
    pub(super) mailbox: Arc<crate::plugin_shell::SessionMailbox>,
    pub(super) driver: LoopDriver,
    pub(super) tools: Arc<Mutex<ScriptedTools>>,
    /// The scripted LLM double handle (the request-consumption probe).
    pub(super) llm: Arc<Mutex<ScriptedLlm>>,
    /// The recorded `agent/user-admitted` emissions (Q102′A).
    pub(super) admitted: Arc<Mutex<Vec<String>>>,
    /// The session-read fault cell armed by the availability probes.
    pub(super) read_fault: Arc<Mutex<Option<ReadFault>>>,
}

pub(super) fn user_message(id: &str, text: &str) -> Message {
    serde_json::from_value(serde_json::json!({
        "role": "user",
        "id": id,
        "content": [{ "type": "text", "text": text }],
        "source": { "kind": "user" },
    }))
    .expect("fixture message")
}

pub(super) fn harness(scripts: Vec<Script>) -> Harness {
    harness_with(
        scripts,
        ToolExecutionMode::Parallel,
        false,
        Vec::new(),
        10,
        |_| {},
        None,
    )
}

/// Builds a minimal driver over empty scripts with a caller-owned
/// parallel-limit closure (the config-contract rejection tests).
pub(super) fn zero_limit_driver(
    max_parallel_tool_calls: Box<dyn Fn() -> usize + Send>,
) -> Result<LoopDriver, DriverError> {
    let session = Arc::new(Mutex::new(TestSession::new()));
    let read_fault: Arc<Mutex<Option<ReadFault>>> = Arc::new(Mutex::new(None));
    let session_handle = Box::into_raw(Box::new(Arc::clone(&session)));
    let outbound = Outbound::new(HostExports {
        grant: crate::outbound::quiet_grant,
        dispatch: crate::outbound::identity_dispatch,
        host_handle: session_handle.cast::<c_void>(),
        require: serving_require,
        emit: quiet_emit,
        realm_spawn: fr_wire::vtable::realm_stubs::spawn,
        realm_retire: fr_wire::vtable::realm_stubs::retire,
        realm_require: fr_wire::vtable::realm_stubs::require,
        ..fr_wire::vtable::inert_host_exports()
    });
    let events = Arc::new(AgentEvents::new(outbound, Arc::new(|_warning: &str| {})));
    let map = SessionMap::new(outbound);
    let mailbox = session_mailbox(&map, "s1");
    let reads = TestReads {
        session: Arc::clone(&session),
        fault: Arc::clone(&read_fault),
    };
    let llm = Arc::new(Mutex::new(ScriptedLlm {
        session: Arc::clone(&session),
        mailbox: Some(Arc::clone(&mailbox)),
        scripts: Vec::new().into(),
        prepared: Vec::new(),
        requests: Vec::new(),
        in_history: false,
    }));
    let tools = Arc::new(Mutex::new(ScriptedTools {
        mailbox: Some(Arc::clone(&mailbox)),
        mode: ToolExecutionMode::Parallel,
        mode_overrides: std::collections::HashMap::new(),
        flip_on_dispatch: None,
        results: Vec::new().into(),
        settled: Vec::new(),
        dispatches: Vec::new(),
        cancel_on_dispatch: false,
        in_flight_now: Vec::new(),
        timeline: Vec::new(),
        settle_fault: None,
        captured: 0,
        released: Vec::new(),
        switch_on_dispatch: None,
    }));
    LoopDriver::new(
        "s1",
        AgentOptions {
            provider: Some("p".to_owned()),
            model: Some("m".to_owned()),
            reasoning_effort: None,
            max_tokens: None,
        },
        Arc::clone(&mailbox),
        Arc::clone(&events),
        DriverDeps {
            reads: Box::new(reads),
            prompt: Box::new(FixedPrompt { text: "system" }),
            llm: Box::new(SharedLlm(Arc::clone(&llm))),
            tools: Box::new(SharedTools(Arc::clone(&tools))),
            instructions: None,
            skills: None,
            clock: Box::new(|| 1_700_000_000_000),
            next_id: Box::new(|| fr_wire::MessageId::new("id-0".to_owned())),
            max_parallel_tool_calls,
            emit_user_admitted: Box::new(|_agent: &str| {}),
        },
    )
}

pub(super) fn harness_with(
    scripts: Vec<Script>,
    mode: ToolExecutionMode,
    in_history: bool,
    tool_results: Vec<ToolExecutionResult>,
    max_parallel: usize,
    setup: impl FnOnce(&mut AgentEvents),
    instructions: Option<Box<dyn InstructionsBridge>>,
) -> Harness {
    let session = Arc::new(Mutex::new(TestSession::new()));
    let admitted: Arc<Mutex<Vec<String>>> = Arc::new(Mutex::new(Vec::new()));
    let read_fault: Arc<Mutex<Option<ReadFault>>> = Arc::new(Mutex::new(None));
    let session_handle = Box::into_raw(Box::new(Arc::clone(&session)));
    let outbound = Outbound::new(HostExports {
        grant: crate::outbound::quiet_grant,
        dispatch: crate::outbound::identity_dispatch,
        host_handle: session_handle.cast::<c_void>(),
        require: serving_require,
        emit: quiet_emit,
        realm_spawn: fr_wire::vtable::realm_stubs::spawn,
        realm_retire: fr_wire::vtable::realm_stubs::retire,
        realm_require: fr_wire::vtable::realm_stubs::require,
        ..fr_wire::vtable::inert_host_exports()
    });
    let mut events = AgentEvents::new(outbound, Arc::new(|_warning: &str| {}));
    setup(&mut events);
    let events = Arc::new(events);
    let map = SessionMap::new(outbound);
    let mailbox = session_mailbox(&map, "s1");
    let reads = TestReads {
        session: Arc::clone(&session),
        fault: Arc::clone(&read_fault),
    };
    let next_counter = Arc::new(AtomicU64::new(0));
    let next_id = Box::new(move || {
        fr_wire::MessageId::new(format!(
            "id-{}",
            next_counter.fetch_add(1, Ordering::Relaxed)
        ))
    });
    let tools = Arc::new(Mutex::new(ScriptedTools {
        mailbox: Some(Arc::clone(&mailbox)),
        mode,
        mode_overrides: std::collections::HashMap::new(),
        flip_on_dispatch: None,
        results: tool_results.into(),
        settled: Vec::new(),
        dispatches: Vec::new(),
        cancel_on_dispatch: false,
        in_flight_now: Vec::new(),
        timeline: Vec::new(),
        settle_fault: None,
        captured: 0,
        released: Vec::new(),
        switch_on_dispatch: None,
    }));
    let llm = Arc::new(Mutex::new(ScriptedLlm {
        session: Arc::clone(&session),
        mailbox: Some(Arc::clone(&mailbox)),
        scripts: scripts.into(),
        prepared: Vec::new(),
        requests: Vec::new(),
        in_history,
    }));
    let driver = LoopDriver::new(
        "s1",
        AgentOptions {
            provider: Some("p".to_owned()),
            model: Some("m".to_owned()),
            reasoning_effort: None,
            max_tokens: None,
        },
        Arc::clone(&mailbox),
        Arc::clone(&events),
        DriverDeps {
            reads: Box::new(reads),
            prompt: Box::new(FixedPrompt { text: "system" }),
            llm: Box::new(SharedLlm(Arc::clone(&llm))),
            tools: Box::new(SharedTools(Arc::clone(&tools))),
            instructions,
            skills: None,
            clock: Box::new(|| 1_700_000_000_000),
            next_id,
            max_parallel_tool_calls: Box::new(move || max_parallel),
            emit_user_admitted: {
                let admitted = Arc::clone(&admitted);
                Box::new(move |agent: &str| {
                    admitted
                        .lock()
                        .expect("admitted lock")
                        .push(agent.to_owned());
                })
            },
        },
    )
    .expect("driver restores");
    Harness {
        session,
        mailbox,
        driver,
        tools,
        llm,
        admitted,
        read_fault,
    }
}

/// Spawns the driver thread; the guard requests shutdown and joins on
/// drop so a failed assertion cannot strand the thread.
pub(super) struct DriverThread {
    pub(super) mailbox: Arc<crate::plugin_shell::SessionMailbox>,
    pub(super) handle: Option<std::thread::JoinHandle<()>>,
}

impl DriverThread {
    pub(super) fn spawn(
        mut driver: LoopDriver,
        mailbox: Arc<crate::plugin_shell::SessionMailbox>,
    ) -> Self {
        let handle = std::thread::spawn(move || driver.run());
        Self {
            mailbox,
            handle: Some(handle),
        }
    }
}

impl Drop for DriverThread {
    fn drop(&mut self) {
        self.mailbox.request_shutdown();
        if let Some(handle) = self.handle.take() {
            let _ = handle.join();
        }
    }
}

pub(super) fn self_events(session: &Arc<Mutex<TestSession>>) -> Vec<String> {
    session
        .lock()
        .expect("test session lock")
        .events
        .iter()
        .map(|event| event.event_type().to_owned())
        .collect()
}

/// Waits until the predicate holds over the committed log, or panics
/// with the deadline message.
pub(super) fn wait_for(
    session: &Arc<Mutex<TestSession>>,
    predicate: impl Fn(&TestSession) -> bool,
    what: &str,
) {
    let deadline = Instant::now() + Duration::from_secs(5);
    while Instant::now() < deadline {
        if predicate(&session.lock().expect("test session lock")) {
            return;
        }
        std::thread::sleep(Duration::from_millis(5));
    }
    let names: Vec<String> = self_events(session);
    panic!("timed out waiting for {what}; events: {names:?}");
}

pub(super) fn turn_end_reason(
    session: &Arc<Mutex<TestSession>>,
    index: usize,
) -> serde_json::Value {
    let locked = session.lock().expect("test session lock");
    let reason =
        serde_json::to_value(&locked.typed("turn/end")[index].data).expect("reason serializes");
    drop(locked);
    reason
}

/// The highest in-flight count a timeline ever reached.
pub(super) fn max_in_flight(timeline: &[Transition]) -> usize {
    timeline
        .iter()
        .map(|transition| match transition {
            Transition::Dispatch(_, count) | Transition::Drain(_, count) => *count,
        })
        .max()
        .unwrap_or(0)
}

/// One recorded `compose` call (claimed, pending, touched).
pub(super) struct RecordedCompose {
    pub(super) claimed: Vec<Message>,
    pub(super) pending: Vec<Message>,
    pub(super) touched: Vec<String>,
}

/// The instructions-bridge double: returns a fixed desired message
/// and records every call's inputs.
pub(super) struct RecordingBridge {
    pub(super) desired: Option<Message>,
    pub(super) calls: Arc<Mutex<Vec<RecordedCompose>>>,
}

impl InstructionsBridge for RecordingBridge {
    fn compose(
        &mut self,
        _next_id: &dyn Fn() -> fr_wire::ids::MessageId,
        claimed: &[Message],
        pending: &[Message],
        touched: &[String],
        _surface: &[Message],
    ) -> Result<Option<Message>, String> {
        self.calls
            .lock()
            .expect("test bridge lock")
            .push(RecordedCompose {
                claimed: claimed.to_vec(),
                pending: pending.to_vec(),
                touched: touched.to_vec(),
            });
        Ok(self.desired.clone())
    }
}

pub(super) fn instruction_message(id: &str) -> Message {
    serde_json::from_value(serde_json::json!({
        "role": "user",
        "id": id,
        "content": [{ "type": "text", "text": "workspace guide" }],
        "source": {
            "kind": "agent-instructions",
            "form": "instructions",
            "baseline": true,
            "changes": []
        },
    }))
    .expect("fixture message")
}

/// The durable inbox state, folded from the committed splice events
/// (the restore path; the live driver owns its copy until teardown).
pub(super) fn folded_inbox(session: &Arc<Mutex<TestSession>>) -> crate::inbox::InboxState {
    let locked = session.lock().expect("test session lock");
    let mut state = crate::inbox::InboxState::default();
    for event in &locked.events {
        if event.event_type() != "agent/inbox/spliced" {
            continue;
        }
        let fr_wire::event::SessionEventData::Unknown(unknown) = &event.data else {
            continue;
        };
        let splice: crate::inbox::InboxSplice =
            serde_json::from_value(serde_json::Value::Object(unknown.data.clone()))
                .expect("fixture splices carry the payload shape");
        state = crate::inbox::fold_inbox(&state, event.seq.get(), &splice)
            .expect("fixture splices fold");
    }
    drop(locked);
    state
}

/// One message's source kind, when its shape carries one.
pub(super) fn kinds_of(message: &Message) -> String {
    serde_json::to_value(message).expect("message serializes")["source"]["kind"]
        .as_str()
        .expect("a fixture source kind")
        .to_owned()
}

/// The kinds of the committed `user/message` events, in order.
pub(super) fn user_message_kinds(session: &Arc<Mutex<TestSession>>) -> Vec<String> {
    let locked = session.lock().expect("test session lock");
    locked
        .events
        .iter()
        .filter(|event| event.event_type() == "user/message")
        .map(|event| {
            let data = serde_json::to_value(&event.data).expect("event data serializes");
            data["source"]["kind"]
                .as_str()
                .expect("a user/message source kind")
                .to_owned()
        })
        .collect()
}

/// One scripted generation requesting a single `read` call with a
/// `file_path` argument.
pub(super) fn read_call_script() -> Script {
    let arguments = r#"{"file_path":"/proj/AGENTS.md"}"#.to_owned();
    Script {
        chunks: vec![
            StreamChunk::Known(KnownStreamChunk::BlockStart {
                index: 0,
                block_type: "tool-call".to_owned(),
            }),
            StreamChunk::Known(KnownStreamChunk::ToolCallDelta {
                index: 0,
                id: ToolCallId::new("call-0".to_owned()),
                name: Some("read".to_owned()),
                arguments_delta: arguments.clone(),
            }),
            StreamChunk::Known(KnownStreamChunk::BlockEnd {
                index: 0,
                block: fr_wire::ContentBlock::Known(fr_wire::KnownContentBlock::ToolCall {
                    id: ToolCallId::new("call-0".to_owned()),
                    name: "read".to_owned(),
                    arguments,
                }),
            }),
            StreamChunk::Known(KnownStreamChunk::Finish {
                reason: fr_wire::FinishReason::Known(
                    fr_wire::call_config::FinishReasonKind::ToolCalls,
                ),
                replay_state: None,
                request_id: None,
                trace_id: None,
            }),
        ],
        cancel_after_first_batch: false,
        followup_after_cancel: false,
        prepare_no_adapter: false,
    }
}

/// The skills-bridge double: records every received batch's source
/// kinds, optionally injects one skill-invocation message, and
/// optionally fails.
pub(super) struct SkillsDouble {
    pub(super) calls: Arc<Mutex<Vec<Vec<String>>>>,
    pub(super) inject: Option<Message>,
    pub(super) fail: Option<String>,
}

impl SkillPreStep for SkillsDouble {
    fn pre_step(&mut self, _session: &str, messages: Vec<Message>) -> Result<Vec<Message>, String> {
        if let Some(error) = &self.fail {
            return Err(error.clone());
        }
        let kinds: Vec<String> = messages.iter().map(kinds_of).collect();
        self.calls.lock().expect("test bridge lock").push(kinds);
        let mut messages = messages;
        if let Some(injection) = self.inject.take() {
            messages.push(injection);
        }
        Ok(messages)
    }
}

pub(super) fn skill_injection(id: &str) -> Message {
    serde_json::from_value(serde_json::json!({
        "role": "user",
        "id": id,
        "content": [{ "type": "text", "text": "<skill_content>body</skill_content>" }],
        "source": { "kind": "skill-invocation", "name": "pdf", "form": "instructions" },
    }))
    .expect("fixture message")
}

/// One dispatch-controlled harness host: the require face serves the
/// session double while the dispatch face replays the scripted reply
/// (the identity echo when none is set) and records every crossing.
pub(super) struct DispatchHost {
    pub(super) session: Arc<Mutex<TestSession>>,
    pub(super) calls: Mutex<Vec<(String, Vec<u8>)>>,
    /// The scripted chain value per event name; an unlisted event
    /// keeps the identity echo (an untouched chain).
    pub(super) replies: Mutex<std::collections::HashMap<String, Vec<u8>>>,
}

/// The dispatch double over [`DispatchHost`]: replies with the
/// scripted bytes (an untouched chain echoes the payload), after
/// recording `(event, payload)`.
pub(super) unsafe extern "C" fn dispatch_host_dispatch(
    host: *mut c_void,
    event: *const u8,
    event_len: usize,
    _mode: u32,
    payload: *const u8,
    payload_len: usize,
    out_buf: *mut u8,
    cap: usize,
    out_len: *mut usize,
) -> i32 {
    // SAFETY: `host` is the `DispatchHost` the helper installed.
    let state = unsafe { &*host.cast::<DispatchHost>() };
    // SAFETY: slice-validity per the vtable contract.
    let payload_bytes = unsafe { fr_host_link::read_host_slice(payload, payload_len) }.to_vec();
    // SAFETY: same slice-validity contract for the event name.
    let event_name =
        unsafe { String::from_utf8_lossy(fr_host_link::read_host_slice(event, event_len)) }
            .into_owned();
    state
        .calls
        .lock()
        .expect("dispatch log lock")
        .push((event_name.clone(), payload_bytes.clone()));
    let reply = state
        .replies
        .lock()
        .expect("dispatch replies lock")
        .remove(&event_name)
        .unwrap_or_else(|| payload_bytes.clone());
    // SAFETY: the caller-owned out-buffer per the buffer protocol.
    let written = unsafe { dougong_abi::write_out(&reply, out_buf, cap, out_len) };
    if written {
        STATUS_OK
    } else {
        dougong_abi::STATUS_CAPACITY
    }
}

/// The require double over [`DispatchHost`]: the serving behavior of
/// [`serving_require`] with the host unwrapped one level.
///
/// # Safety
///
/// The vtable contract: `host` aliases a live [`DispatchHost`]; the
/// payload slice and out-buffer follow the caller-owned protocol.
pub(super) unsafe extern "C" fn dispatch_host_require(
    host: *mut c_void,
    _service: *const u8,
    _service_len: usize,
    method: u32,
    in_data: *const u8,
    in_len: usize,
    out_buf: *mut u8,
    cap: usize,
    out_len: *mut usize,
) -> i32 {
    // SAFETY: the host box lives as long as the harness (the test
    // holds the `Arc` through the driver thread's join).
    let state = unsafe { &*host.cast::<DispatchHost>() };
    // SAFETY: `in_len` nonzero with `in_data` non-null per the
    // vtable contract, valid for `in_len` readable bytes.
    let payload: serde_json::Value = unsafe {
        serde_json::from_slice(fr_host_link::read_host_slice(in_data, in_len))
            .expect("append request is JSON")
    };
    let reply = if method == fr_wire::services::session_projections::METHOD_UPDATE {
        serde_json::Value::Null
    } else {
        let event = state
            .session
            .lock()
            .expect("test session lock")
            .append(&payload);
        serde_json::json!({
            "event": {
                "type": payload["type"],
                "seq": event.seq.get(),
                "time": event.time,
                "data": payload["data"],
            }
        })
    };
    let bytes = serde_json::to_vec(&reply).expect("reply serializes");
    // SAFETY: the caller-owned buffer per the buffer protocol.
    let written = unsafe { dougong_abi::write_out(&bytes, out_buf, cap, out_len) };
    if written {
        STATUS_OK
    } else {
        dougong_abi::STATUS_CAPACITY
    }
}

/// Builds the harness over a dispatch-controlled outbound: the reply
/// starts unset (the identity echo) and the test scripts it through
/// the returned host.
pub(super) fn harness_with_dispatch(
    scripts: Vec<Script>,
    session: Arc<Mutex<TestSession>>,
    host: Arc<DispatchHost>,
) -> (Harness, Arc<DispatchHost>) {
    // The vtable handle gives up one refcount; the test's own `host`
    // binding keeps the pointee alive through the harness lifetime.
    let raw = Arc::into_raw(Arc::clone(&host));
    let outbound = Outbound::new(HostExports {
        grant: crate::outbound::quiet_grant,
        dispatch: dispatch_host_dispatch,
        host_handle: raw.cast::<c_void>().cast_mut(),
        require: dispatch_host_require,
        emit: quiet_emit,
        realm_spawn: fr_wire::vtable::realm_stubs::spawn,
        realm_retire: fr_wire::vtable::realm_stubs::retire,
        realm_require: fr_wire::vtable::realm_stubs::require,
        ..fr_wire::vtable::inert_host_exports()
    });
    let events = Arc::new(AgentEvents::new(outbound, Arc::new(|_warning: &str| {})));
    let map = SessionMap::new(outbound);
    let mailbox = session_mailbox(&map, "s1");
    let read_fault: Arc<Mutex<Option<ReadFault>>> = Arc::new(Mutex::new(None));
    let reads = TestReads {
        session: Arc::clone(&session),
        fault: Arc::clone(&read_fault),
    };
    let next_counter = Arc::new(AtomicU64::new(0));
    let next_id = Box::new(move || {
        fr_wire::MessageId::new(format!(
            "id-{}",
            next_counter.fetch_add(1, Ordering::Relaxed)
        ))
    });
    let tools = Arc::new(Mutex::new(ScriptedTools {
        mailbox: Some(Arc::clone(&mailbox)),
        mode: ToolExecutionMode::Parallel,
        mode_overrides: std::collections::HashMap::new(),
        flip_on_dispatch: None,
        results: Vec::new().into(),
        settled: Vec::new(),
        dispatches: Vec::new(),
        cancel_on_dispatch: false,
        in_flight_now: Vec::new(),
        timeline: Vec::new(),
        settle_fault: None,
        captured: 0,
        released: Vec::new(),
        switch_on_dispatch: None,
    }));
    let llm = Arc::new(Mutex::new(ScriptedLlm {
        session: Arc::clone(&session),
        mailbox: Some(Arc::clone(&mailbox)),
        scripts: scripts.into(),
        prepared: Vec::new(),
        requests: Vec::new(),
        in_history: false,
    }));
    let driver = LoopDriver::new(
        "s1",
        AgentOptions {
            provider: Some("p".to_owned()),
            model: Some("m".to_owned()),
            reasoning_effort: None,
            max_tokens: None,
        },
        Arc::clone(&mailbox),
        Arc::clone(&events),
        DriverDeps {
            reads: Box::new(reads),
            prompt: Box::new(FixedPrompt { text: "system" }),
            llm: Box::new(SharedLlm(Arc::clone(&llm))),
            tools: Box::new(SharedTools(Arc::clone(&tools))),
            instructions: None,
            skills: None,
            clock: Box::new(|| 1_700_000_000_000),
            next_id,
            max_parallel_tool_calls: Box::new(|| 10),
            emit_user_admitted: Box::new(|_id: &str| {}),
        },
    )
    .expect("harness driver constructs");
    let harness = Harness {
        driver,
        session,
        mailbox,
        llm,
        tools,
        admitted: Arc::new(Mutex::new(Vec::new())),
        read_fault: Arc::new(Mutex::new(None)),
    };
    (harness, host)
}
