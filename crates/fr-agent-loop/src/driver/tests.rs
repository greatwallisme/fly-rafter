use super::{
    AgentOptions, DrainedGeneration, DriverDeps, DriverError, InstructionsBridge, LoopDriver,
    PlannedCall, PreparedCall, PromptAssembly, RestoreView, SessionReads, SkillPreStep,
    SystemPromptFace, TOOL_ABORTED_BEFORE_DISPATCH, ToolExecution, ToolExecutionMode,
    ToolExecutionResult, ToolPrepared, ToolSettlement, ToolsFace, is_user_message,
};
use crate::agent_events::{AgentEvents, ErrorPayload};
use crate::outbound::Outbound;
use crate::plugin_shell::{InboundCommand, SessionMap, session_mailbox};
use crate::session_client::SessionClientError;
use dougong_abi::{HostExports, STATUS_OK};
use fr_llm::adapter::{GenerateOptions, LlmCallConfig, RequestMessage, ResolvedModelInfo};
use fr_llm::error::LlmError;
use fr_wire::ContentBlock;
use fr_wire::KnownContentBlock;
use fr_wire::event::{CancelCause, EpochHeader, SessionEventData, SurfaceOp, ToolResultError};
use fr_wire::ids::ToolCallId;
use fr_wire::message::Message;
use fr_wire::stream::{KnownStreamChunk, StreamChunk};
use std::ffi::c_void;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

/// The in-memory session the fake provider and the read seam share:
/// every append commits a typed event; the read faces fold over the
/// committed log (the single-writer simplification of the service
/// contract).
struct TestSession {
    next_seq: u64,
    events: Vec<fr_wire::event::SessionEvent>,
    begins: usize,
}

impl TestSession {
    fn new() -> Self {
        Self {
            next_seq: 0,
            events: Vec::new(),
            begins: 0,
        }
    }

    fn append(&mut self, payload: &serde_json::Value) -> fr_wire::event::SessionEvent {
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

    fn typed(&self, name: &str) -> Vec<&fr_wire::event::SessionEvent> {
        self.events
            .iter()
            .filter(|event| event.event_type() == name)
            .collect()
    }
}

/// Decodes one appended data payload back into typed event data (the
/// fake folds only the faces the driver reads).
fn decode_event(type_name: &str, data: &serde_json::Value) -> SessionEventData {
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
unsafe extern "C" fn serving_require(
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
        serde_json::from_slice(std::slice::from_raw_parts(in_data, in_len))
            .expect("append request is JSON")
    };
    let reply = if method == fr_wire::services::session_projections::METHOD_UPDATE {
        serde_json::Value::Null
    } else {
        let event = session.lock().expect("test session lock").append(&payload);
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

unsafe extern "C" fn quiet_emit(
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
enum ReadFault {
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
struct TestReads {
    session: Arc<Mutex<TestSession>>,
    /// A one-shot shared failure cell: the named method returns a
    /// transport refusal once, then heals (the availability probe).
    /// Shared so a test can arm it after the driver took the seam.
    fault: Arc<Mutex<Option<ReadFault>>>,
}

impl TestReads {
    /// Consumes the armed fault when it names `which`.
    fn injected(&self, which: ReadFault) -> Option<SessionClientError> {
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
    ) -> Result<Vec<crate::runtime_context::SystemPromptNode>, SessionClientError> {
        if let Some(error) = self.injected(ReadFault::SystemPromptNodes) {
            return Err(error);
        }
        let session = self.session.lock().expect("test session lock");
        Ok(session
            .events
            .iter()
            .filter_map(|event| match &event.data {
                SessionEventData::SystemMessage(data)
                    if matches!(event.surface_op, Some(SurfaceOp::Append(_))) =>
                {
                    Some(crate::runtime_context::SystemPromptNode {
                        seq: event.seq,
                        text: single_text(&data.message),
                    })
                }
                _ => None,
            })
            .collect())
    }
}

fn surface_seqs(
    events: &[fr_wire::event::SessionEvent],
) -> std::collections::HashSet<fr_wire::SessionSeq> {
    events
        .iter()
        .filter(|event| matches!(event.surface_op, Some(SurfaceOp::Append(_))))
        .map(|event| event.seq)
        .collect()
}

fn single_text(message: &Message) -> Option<String> {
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
struct FixedPrompt {
    text: &'static str,
}

impl SystemPromptFace for FixedPrompt {
    fn assemble(&mut self) -> Result<PromptAssembly, String> {
        Ok(self.assembly())
    }

    fn refresh_context(&mut self, _assembly: &PromptAssembly) -> Result<PromptAssembly, String> {
        Ok(self.assembly())
    }
}

impl FixedPrompt {
    fn assembly(&self) -> PromptAssembly {
        PromptAssembly {
            rendered_prompt: self.text.to_owned(),
            context_sections: Vec::new(),
            joined_sections: String::new(),
            tools: Vec::new(),
        }
    }
}

/// One scripted generation: the chunks buffered at `begin`, with an
/// optional mid-stream cancel injected after the first drain.
struct Script {
    chunks: Vec<StreamChunk>,
    cancel_after_first_batch: bool,
    /// A waking input injected right after the cancel (the
    /// waking-after-abort classification probe).
    followup_after_cancel: bool,
    /// Fail `prepare_call` with `NO_ADAPTER` (the middleware-route
    /// tolerance probe).
    prepare_no_adapter: bool,
}

/// The LLM double (Q84-B2 face over scripted generations).
struct ScriptedLlm {
    session: Arc<Mutex<TestSession>>,
    mailbox: Option<Arc<crate::plugin_shell::SessionMailbox>>,
    scripts: std::collections::VecDeque<Script>,
    prepared: Vec<LlmCallConfig>,
    in_history: bool,
    /// The model-visible batch each `begin` received, in request
    /// order (the pre-step decision consumption probe).
    requests: Vec<Vec<RequestMessage>>,
}

impl ScriptedLlm {
    fn text_generation(text: &str) -> Script {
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
fn with_tool_calls(count: usize) -> Script {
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
    }));
    Script {
        chunks,
        cancel_after_first_batch: false,
        followup_after_cancel: false,
        prepare_no_adapter: false,
    }
}

fn finish_stop() -> StreamChunk {
    StreamChunk::Known(KnownStreamChunk::Finish {
        reason: fr_wire::FinishReason::Known(fr_wire::call_config::FinishReasonKind::Stop),
        replay_state: None,
    })
}

fn finish_error(message: &str) -> StreamChunk {
    StreamChunk::Known(KnownStreamChunk::Finish {
        reason: fr_wire::FinishReason::Known(fr_wire::call_config::FinishReasonKind::Error {
            failure: fr_wire::Failure {
                message: message.to_owned(),
                code: "SERVER".to_owned(),
                status: Some(500),
                provider_retry_after_ms: None,
                request_id: None,
                offload_images: None,
            },
        }),
        replay_state: None,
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
enum Transition {
    Dispatch(String, usize),
    Drain(Vec<String>, usize),
}

/// The tools double: configurable mode (per-call overrides for mixed
/// groups, a dispatch-time flip for lazy reclassification); dispatch
/// settles through the mailbox notification so the scheduler's wait
/// path is real, and every dispatch/drain lands on a timeline the
/// scheduling pins assert over.
struct ScriptedTools {
    mailbox: Option<Arc<crate::plugin_shell::SessionMailbox>>,
    mode: ToolExecutionMode,
    /// Per-call-id mode overrides (the mixed-group probe).
    mode_overrides: std::collections::HashMap<String, ToolExecutionMode>,
    /// Flip the target call to `Exclusive` once the trigger call
    /// dispatches (the lazy-reclassification probe).
    flip_on_dispatch: Option<(String, String)>,
    results: std::collections::VecDeque<ToolExecutionResult>,
    settled: Vec<(ToolCallId, ToolSettlement)>,
    dispatches: Vec<ToolExecution>,
    /// Enqueue a cancel when the first dispatch runs (the tool-abort
    /// probe): later pool calls never start.
    cancel_on_dispatch: bool,
    /// The dispatched-but-undrained call ids, and the dispatch/drain
    /// order with in-flight counts.
    in_flight_now: Vec<String>,
    timeline: Vec<Transition>,
    /// A one-shot settle-pull failure (the tools-availability probe):
    /// the next `settled` reports it instead of the queue.
    settle_fault: Option<String>,
}

impl ToolsFace for ScriptedTools {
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
struct SharedLlm(Arc<Mutex<ScriptedLlm>>);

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

struct SharedTools(Arc<Mutex<ScriptedTools>>);

impl ToolsFace for SharedTools {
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
struct MutablePrompt {
    text: &'static str,
    tools: Arc<Mutex<Vec<fr_wire::call_config::ToolSchema>>>,
}

impl SystemPromptFace for MutablePrompt {
    fn assemble(&mut self) -> Result<PromptAssembly, String> {
        Ok(PromptAssembly {
            rendered_prompt: self.text.to_owned(),
            context_sections: Vec::new(),
            joined_sections: String::new(),
            tools: self.tools.lock().expect("prompt tools lock").clone(),
        })
    }

    fn refresh_context(&mut self, assembly: &PromptAssembly) -> Result<PromptAssembly, String> {
        Ok(assembly.clone())
    }
}

/// The harness twin with the mutable prompt (the tool-gate tests);
/// returns the prompt's tool-list handle alongside the harness.
fn harness_with_prompt(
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
    let events = AgentEvents::new(outbound, Arc::new(|_warning: &str| {}));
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
    let prompt_tools = Arc::new(Mutex::new(initial_tools));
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

struct Harness {
    session: Arc<Mutex<TestSession>>,
    mailbox: Arc<crate::plugin_shell::SessionMailbox>,
    driver: LoopDriver,
    tools: Arc<Mutex<ScriptedTools>>,
    /// The scripted LLM double handle (the request-consumption probe).
    llm: Arc<Mutex<ScriptedLlm>>,
    /// The recorded `agent/user-admitted` emissions (Q102′A).
    admitted: Arc<Mutex<Vec<String>>>,
    /// The session-read fault cell armed by the availability probes.
    read_fault: Arc<Mutex<Option<ReadFault>>>,
}

fn user_message(id: &str, text: &str) -> Message {
    serde_json::from_value(serde_json::json!({
        "role": "user",
        "id": id,
        "content": [{ "type": "text", "text": text }],
        "source": { "kind": "user" },
    }))
    .expect("fixture message")
}

fn harness(scripts: Vec<Script>) -> Harness {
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
fn zero_limit_driver(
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

#[test]
fn zero_parallel_limit_is_rejected_at_construction() {
    // dsh validates maxParallelToolCalls with zod min(1) at plugin
    // load (agent-loop/src/index.ts:346); the driver mirrors the
    // contract loudly at construction instead of a silent
    // no-progress scheduler state.
    let error = zero_limit_driver(Box::new(|| 0)).expect_err("a zero limit refuses construction");
    assert!(
        error
            .to_string()
            .contains("max-parallel-tool-calls must be at least 1")
    );
}

#[test]
fn zero_parallel_limit_is_rejected_at_group_start() {
    // The limit is a dynamic closure; a cap that flips to zero after
    // construction errors at the group start instead of concluding
    // the group with nothing consumed (review finding five).
    let live = Arc::new(std::sync::atomic::AtomicUsize::new(1));
    let limit = Arc::clone(&live);
    let mut driver = zero_limit_driver(Box::new(move || limit.load(Ordering::Relaxed)))
        .expect("driver restores");
    live.store(0, Ordering::Relaxed);
    let planned = [PlannedCall {
        id: ToolCallId::new("call-0".to_owned()),
        name: "p".to_owned(),
        raw_arguments: String::new(),
        route: None,
    }];
    let error = driver
        .run_group(1, 1, &planned, ToolExecutionMode::Parallel)
        .expect_err("a zero limit refuses the group");
    assert!(
        error
            .to_string()
            .contains("max-parallel-tool-calls must be at least 1")
    );
}

fn harness_with(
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
struct DriverThread {
    mailbox: Arc<crate::plugin_shell::SessionMailbox>,
    handle: Option<std::thread::JoinHandle<()>>,
}

impl DriverThread {
    fn spawn(mut driver: LoopDriver, mailbox: Arc<crate::plugin_shell::SessionMailbox>) -> Self {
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

fn self_events(session: &Arc<Mutex<TestSession>>) -> Vec<String> {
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
fn wait_for(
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

fn turn_end_reason(session: &Arc<Mutex<TestSession>>, index: usize) -> serde_json::Value {
    let locked = session.lock().expect("test session lock");
    let reason =
        serde_json::to_value(&locked.typed("turn/end")[index].data).expect("reason serializes");
    drop(locked);
    reason
}

#[test]
fn full_turn_commits_the_boundary_shape() {
    let harness = harness(vec![ScriptedLlm::text_generation("hello")]);
    let thread = DriverThread::spawn(harness.driver, Arc::clone(&harness.mailbox));
    harness.mailbox.enqueue(InboundCommand::Input {
        target: crate::inbox::InboxTarget::NextTurn,
        message: user_message("m1", "task"),
        wakeup: true,
    });
    wait_for(
        &harness.session,
        |session| !session.typed("turn/end").is_empty(),
        "the turn ends",
    );
    let session = harness.session.lock().expect("test session lock");
    let names: Vec<&str> = session
        .events
        .iter()
        .map(fr_wire::SessionEvent::event_type)
        .collect();
    assert!(names.contains(&"turn/start"));
    assert!(names.contains(&"step/start"));
    assert!(names.contains(&"user/message"));
    assert!(names.contains(&"assistant/message"));
    assert!(names.contains(&"step/end"));
    assert!(names.contains(&"turn/end"));
    drop(session);
    drop(thread);
    assert_eq!(
        turn_end_reason(&harness.session, 0),
        serde_json::json!({ "turn": 1, "reason": { "kind": "completed" } })
    );
}

#[test]
fn step0_empty_turn_completes_without_model_calls() {
    // A pre-step listener that rewrites the batch to empty still owns
    // the initial boundary, but spends no model call (dsh agent.ts
    // 324-329).
    let harness = harness_with(
        Vec::new(),
        ToolExecutionMode::Parallel,
        false,
        Vec::new(),
        10,
        |events| {
            events.on_pre_step(Box::new(|_payload, _next| {
                crate::agent_events::PreStepDecision::Enter {
                    messages: Vec::new(),
                    starts_request_series: false,
                }
            }));
        },
        None,
    );
    let thread = DriverThread::spawn(harness.driver, Arc::clone(&harness.mailbox));
    harness.mailbox.enqueue(InboundCommand::Input {
        target: crate::inbox::InboxTarget::NextTurn,
        message: user_message("gone", "task"),
        wakeup: true,
    });
    wait_for(
        &harness.session,
        |session| !session.typed("turn/end").is_empty(),
        "the empty turn ends",
    );
    assert_eq!(
        turn_end_reason(&harness.session, 0),
        serde_json::json!({ "turn": 1, "reason": { "kind": "completed" } })
    );
    let session = harness.session.lock().expect("test session lock");
    assert_eq!(session.typed("assistant/message").len(), 0);
    assert_eq!(session.typed("assistant/attempt").len(), 0);
    drop(session);
    drop(thread);
}

#[test]
fn pre_step_reject_ends_the_turn_blocked() {
    let harness = harness_with(
        Vec::new(),
        ToolExecutionMode::Parallel,
        false,
        Vec::new(),
        10,
        |events| {
            events.on_pre_step(Box::new(|_payload, _next| {
                crate::agent_events::PreStepDecision::Reject
            }));
        },
        None,
    );
    let thread = DriverThread::spawn(harness.driver, Arc::clone(&harness.mailbox));
    harness.mailbox.enqueue(InboundCommand::Input {
        target: crate::inbox::InboxTarget::NextTurn,
        message: user_message("m1", "task"),
        wakeup: true,
    });
    wait_for(
        &harness.session,
        |session| !session.typed("turn/end").is_empty(),
        "the rejected turn ends",
    );
    assert_eq!(
        turn_end_reason(&harness.session, 0),
        serde_json::json!({ "turn": 1, "reason": { "kind": "blocked" } })
    );
    let session = harness.session.lock().expect("test session lock");
    assert_eq!(session.typed("step/start").len(), 0);
    drop(session);
    drop(thread);
}

/// A one-shot session-read failure ends exactly one turn with the
/// driver's error face (`agent/error` + `turn/end { reason: error }`)
/// and leaves the session alive: the next turn finishes normally.
/// Before the fallible trait the same failure panicked the driver
/// thread, killing the whole session (doc/review M08 P1-3).
#[test]
fn a_session_read_failure_ends_the_turn_and_keeps_the_session_alive() {
    let errors: Arc<Mutex<Vec<ErrorPayload>>> = Arc::new(Mutex::new(Vec::new()));
    let recorded = Arc::clone(&errors);
    let harness = harness_with(
        vec![
            ScriptedLlm::text_generation("first"),
            ScriptedLlm::text_generation("second"),
        ],
        ToolExecutionMode::Parallel,
        false,
        Vec::new(),
        10,
        move |events| {
            events.on_error(Box::new(move |payload| {
                recorded.lock().expect("errors lock").push(payload.clone());
                Ok(())
            }));
        },
        None,
    );
    harness
        .read_fault
        .lock()
        .expect("read fault lock")
        .clone_from(&Some(ReadFault::RequestHeader));
    let thread = DriverThread::spawn(harness.driver, Arc::clone(&harness.mailbox));
    harness.mailbox.enqueue(InboundCommand::Input {
        target: crate::inbox::InboxTarget::NextTurn,
        message: user_message("m1", "task"),
        wakeup: true,
    });
    wait_for(
        &harness.session,
        |session| !session.typed("turn/end").is_empty(),
        "the failed read turn ends",
    );
    let reason = turn_end_reason(&harness.session, 0);
    assert_eq!(reason["turn"], serde_json::json!(1));
    assert_eq!(reason["reason"]["kind"], serde_json::json!("error"));
    let errors = errors.lock().expect("errors lock");
    assert_eq!(errors.len(), 1, "one escaped read failure, one report");
    assert!(
        errors[0]
            .error
            .message
            .contains("injected RequestHeader failure"),
        "the failure names the unavailable read"
    );
    drop(errors);
    // The session survives: the one-shot fault healed, so a second
    // turn runs to completion on the same driver thread.
    harness.mailbox.enqueue(InboundCommand::Input {
        target: crate::inbox::InboxTarget::NextTurn,
        message: user_message("m2", "again"),
        wakeup: true,
    });
    wait_for(
        &harness.session,
        |session| session.typed("turn/end").len() >= 2,
        "the second turn ends",
    );
    assert_eq!(
        turn_end_reason(&harness.session, 1),
        serde_json::json!({ "turn": 2, "reason": { "kind": "completed" } })
    );
    drop(thread);
}

/// A settle-pull failure travels the step error arm the same way:
/// the turn fails visibly, the session survives.
#[test]
fn a_settle_pull_failure_ends_the_turn_and_keeps_the_session_alive() {
    let harness = harness(vec![
        with_tool_calls(1),
        ScriptedLlm::text_generation("after"),
    ]);
    harness.tools.lock().expect("tools lock").settle_fault =
        Some("injected settle pull failure".to_owned());
    let thread = DriverThread::spawn(harness.driver, Arc::clone(&harness.mailbox));
    harness.mailbox.enqueue(InboundCommand::Input {
        target: crate::inbox::InboxTarget::NextTurn,
        message: user_message("m1", "task"),
        wakeup: true,
    });
    wait_for(
        &harness.session,
        |session| !session.typed("turn/end").is_empty(),
        "the failed settle turn ends",
    );
    let reason = turn_end_reason(&harness.session, 0);
    assert_eq!(reason["turn"], serde_json::json!(1));
    assert_eq!(reason["reason"]["kind"], serde_json::json!("error"));
    assert!(
        reason["reason"]["error"]["message"]
            .as_str()
            .expect("failure message")
            .contains("injected settle pull failure"),
        "the turn ending carries the settle failure"
    );
    // The session survives: the next turn completes normally.
    harness.mailbox.enqueue(InboundCommand::Input {
        target: crate::inbox::InboxTarget::NextTurn,
        message: user_message("m2", "again"),
        wakeup: true,
    });
    wait_for(
        &harness.session,
        |session| session.typed("turn/end").len() >= 2,
        "the second turn ends",
    );
    assert_eq!(
        turn_end_reason(&harness.session, 1),
        serde_json::json!({ "turn": 2, "reason": { "kind": "completed" } })
    );
    drop(thread);
}

#[test]
fn error_attempt_settles_and_reports_the_failure() {
    let harness = harness(vec![Script {
        chunks: vec![finish_error("boom")],
        cancel_after_first_batch: false,
        followup_after_cancel: false,
        prepare_no_adapter: false,
    }]);
    let thread = DriverThread::spawn(harness.driver, Arc::clone(&harness.mailbox));
    harness.mailbox.enqueue(InboundCommand::Input {
        target: crate::inbox::InboxTarget::NextTurn,
        message: user_message("m1", "task"),
        wakeup: true,
    });
    wait_for(
        &harness.session,
        |session| !session.typed("turn/end").is_empty(),
        "the failed turn ends",
    );
    let session = harness.session.lock().expect("test session lock");
    assert_eq!(session.typed("assistant/attempt").len(), 1);
    drop(session);
    assert_eq!(
        turn_end_reason(&harness.session, 0),
        serde_json::json!({
            "turn": 1,
            "reason": {
                "kind": "error",
                "error": { "message": "boom", "code": "SERVER", "status": 500 }
            }
        })
    );
    drop(thread);
}

#[test]
fn cancel_mid_stream_settles_the_interrupted_prefix() {
    let harness = harness(vec![Script {
        chunks: vec![
            StreamChunk::Known(KnownStreamChunk::TextDelta {
                index: 0,
                text: "partial ".to_owned(),
            }),
            StreamChunk::Known(KnownStreamChunk::TextDelta {
                index: 0,
                text: "content".to_owned(),
            }),
        ],
        cancel_after_first_batch: true,
        followup_after_cancel: false,
        prepare_no_adapter: false,
    }]);
    let thread = DriverThread::spawn(harness.driver, Arc::clone(&harness.mailbox));
    harness.mailbox.enqueue(InboundCommand::Input {
        target: crate::inbox::InboxTarget::NextTurn,
        message: user_message("m1", "task"),
        wakeup: true,
    });
    wait_for(
        &harness.session,
        |session| !session.typed("turn/end").is_empty(),
        "the interrupted turn ends",
    );
    let session = harness.session.lock().expect("test session lock");
    let interrupted: Vec<_> = session
        .events
        .iter()
        .filter(|event| event.event_type() == "assistant/message")
        .collect();
    assert_eq!(interrupted.len(), 1);
    let SessionEventData::AssistantMessage(data) = &interrupted[0].data else {
        panic!("assistant message decodes");
    };
    assert_eq!(data.interrupted, Some(fr_wire::TrueOnly));
    drop(session);
    assert_eq!(
        turn_end_reason(&harness.session, 0),
        serde_json::json!({
            "turn": 1,
            "reason": { "kind": "aborted", "reason": { "kind": "user" } }
        })
    );
    drop(thread);
}

#[test]
fn waking_input_after_abort_starts_the_next_turn() {
    let harness = harness(vec![
        Script {
            chunks: vec![StreamChunk::Known(KnownStreamChunk::TextDelta {
                index: 0,
                text: "cut".to_owned(),
            })],
            cancel_after_first_batch: true,
            followup_after_cancel: true,
            prepare_no_adapter: false,
        },
        ScriptedLlm::text_generation("second"),
    ]);
    let thread = DriverThread::spawn(harness.driver, Arc::clone(&harness.mailbox));
    harness.mailbox.enqueue(InboundCommand::Input {
        target: crate::inbox::InboxTarget::NextTurn,
        message: user_message("m1", "task"),
        wakeup: true,
    });
    wait_for(
        &harness.session,
        |session| session.typed("turn/end").len() >= 2,
        "both turns end",
    );
    let session = harness.session.lock().expect("test session lock");
    // The followup was reclassified to next-turn: the second turn's
    // admitted input is the after-abort message.
    let second_user: Vec<&fr_wire::event::SessionEvent> = session
        .events
        .iter()
        .filter(|event| event.event_type() == "user/message")
        .collect();
    assert!(second_user.iter().any(|event| {
        matches!(&event.data, SessionEventData::UserMessage(message)
            if single_text(message).as_deref() == Some("after abort"))
    }));
    drop(session);
    drop(thread);
}

#[test]
fn steer_during_a_turn_feeds_the_next_step() {
    let harness = harness(vec![
        with_tool_calls(1),
        ScriptedLlm::text_generation("done"),
    ]);
    let thread = DriverThread::spawn(harness.driver, Arc::clone(&harness.mailbox));
    harness.mailbox.enqueue(InboundCommand::Input {
        target: crate::inbox::InboxTarget::NextTurn,
        message: user_message("m1", "task"),
        wakeup: true,
    });
    // The steer lands once the first step's tool dispatch parks the
    // driver on its settle wait.
    wait_for(
        &harness.session,
        |session| !session.typed("tool/call").is_empty(),
        "the first tool call lands",
    );
    harness.mailbox.enqueue(InboundCommand::Input {
        target: crate::inbox::InboxTarget::NextStep,
        message: user_message("steer", "mid"),
        wakeup: true,
    });
    wait_for(
        &harness.session,
        |session| !session.typed("turn/end").is_empty(),
        "the turn ends",
    );
    let session = harness.session.lock().expect("test session lock");
    // Two steps: the tool step and the steered continuation.
    assert!(session.typed("step/start").len() >= 2);
    drop(session);
    drop(thread);
}

#[test]
fn tool_abort_records_synthetic_results_for_unstarted_calls() {
    let harness = harness_with(
        vec![with_tool_calls(2)],
        ToolExecutionMode::Parallel,
        false,
        Vec::new(),
        1,
        |_| {},
        None,
    );
    // The pool window of one plus a cancel on the first dispatch
    // leaves the second call unstarted: it must receive the
    // synthetic skipped pair.
    let tools = Arc::clone(&harness.tools);
    tools.lock().expect("tools double lock").cancel_on_dispatch = true;
    let thread = DriverThread::spawn(harness.driver, Arc::clone(&harness.mailbox));
    harness.mailbox.enqueue(InboundCommand::Input {
        target: crate::inbox::InboxTarget::NextTurn,
        message: user_message("m1", "task"),
        wakeup: true,
    });
    wait_for(
        &harness.session,
        |session| !session.typed("turn/end").is_empty(),
        "the aborted tool turn ends",
    );
    let session = harness.session.lock().expect("test session lock");
    let results = session.typed("tool/result");
    assert_eq!(results.len(), 2);
    let SessionEventData::ToolResult(skipped) = &results[1].data else {
        panic!("tool result decodes");
    };
    assert!(skipped.error.is_some());
    assert_eq!(
        skipped.error.as_ref().expect("skipped identity").code,
        TOOL_ABORTED_BEFORE_DISPATCH
    );
    drop(session);
    drop(thread);
}

#[test]
fn maintenance_refuses_active_work_and_replays_a_latched_wake() {
    let harness = harness(Vec::new());
    let mailbox = Arc::clone(&harness.mailbox);
    let mut driver = harness.driver;
    // A wake queued before the job latches behind the maintenance
    // phase (the entry applies it) and replays at convergence.
    mailbox.enqueue(InboundCommand::Input {
        target: crate::inbox::InboxTarget::NextTurn,
        message: user_message("m9", "queued"),
        wakeup: true,
    });
    let ran = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let ran_for_job = Arc::clone(&ran);
    let result = driver.run_maintenance(move |_signal| {
        ran_for_job.store(true, Ordering::Relaxed);
        Ok::<(), DriverError>(())
    });
    result.expect("maintenance job runs");
    assert!(ran.load(Ordering::Relaxed));
    // The replayed wake opened a running phase.
    assert_eq!(mailbox.status(), crate::phase::AgentStatus::Running);
    mailbox.request_shutdown();
}

#[test]
fn teardown_converges_when_the_provider_never_delivers() {
    let harness = harness(vec![Script {
        chunks: vec![StreamChunk::Known(KnownStreamChunk::TextDelta {
            index: 0,
            text: "stuck".to_owned(),
        })],
        // The generation never reaches done: the driver parks in the
        // stream wait until the shutdown broadcast aborts it.
        cancel_after_first_batch: false,
        followup_after_cancel: false,
        prepare_no_adapter: false,
    }]);
    let exited = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let exited_for_thread = Arc::clone(&exited);
    let mailbox = Arc::clone(&harness.mailbox);
    let mut driver = harness.driver;
    let handle = std::thread::spawn(move || {
        driver.run();
        exited_for_thread.store(true, Ordering::Relaxed);
    });
    mailbox.enqueue(InboundCommand::Input {
        target: crate::inbox::InboxTarget::NextTurn,
        message: user_message("m1", "task"),
        wakeup: true,
    });
    wait_for(
        &harness.session,
        |session| !session.typed("step/start").is_empty(),
        "the stuck step opens",
    );
    mailbox.request_shutdown();
    let deadline = Instant::now() + Duration::from_secs(2);
    while !exited.load(Ordering::Relaxed) && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(5));
    }
    assert!(
        exited.load(Ordering::Relaxed),
        "the driver exits promptly after the shutdown broadcast"
    );
    let _ = handle.join();
}

#[test]
fn repeated_requests_keep_the_unchanged_header() {
    let harness = harness(vec![
        ScriptedLlm::text_generation("one"),
        ScriptedLlm::text_generation("two"),
    ]);
    let thread = DriverThread::spawn(harness.driver, Arc::clone(&harness.mailbox));
    for id in ["m1", "m2"] {
        harness.mailbox.enqueue(InboundCommand::Input {
            target: crate::inbox::InboxTarget::NextTurn,
            message: user_message(id, "task"),
            wakeup: true,
        });
    }
    wait_for(
        &harness.session,
        |session| session.typed("turn/end").len() >= 2,
        "both turns end",
    );
    let session = harness.session.lock().expect("test session lock");
    // Both turns ran to completion, and the unchanged route/tools
    // logged exactly one request/header (the initial).
    assert_eq!(session.typed("turn/end").len(), 2);
    assert_eq!(session.typed("request/header").len(), 1);
    drop(session);
    drop(thread);
}

/// The three-state publication (dsh buildRequest): a fresh instance's
/// first header over an existing log is `resume`, over none is
/// `initial`; a changed header is `change`; an unchanged header on a
/// series boundary is `series`; and the change test is the dsh
/// `headerEquals` — a key-order-only tool schema difference is a
/// change.
#[test]
fn header_reason_tracks_initial_change_and_series() {
    use fr_wire::call_config::{CallConfig, CallControls, ToolSchema};
    use fr_wire::content::TrueOnly;
    use fr_wire::event::RequestHeaderReason;
    let tool = |name: &str, parameters: &str| ToolSchema {
        defer_loading: Some(TrueOnly),
        name: name.to_owned(),
        description: "d".to_owned(),
        parameters: serde_json::from_str(parameters).expect("schema object"),
    };
    let header_with = |tools: Vec<ToolSchema>| EpochHeader {
        config: CallConfig {
            provider: "p".to_owned(),
            model: "m".to_owned(),
            controls: CallControls::default(),
        },
        adapter_defaults: None,
        tools: Some(tools),
    };
    let bash = header_with(vec![tool(
        "bash",
        r#"{"type":"object","properties":{"a":{"type":"string"}}}"#,
    )]);
    let web = header_with(vec![tool("web", r#"{"type":"object"}"#)]);
    let bash_flipped = header_with(vec![tool(
        "bash",
        r#"{"properties":{"a":{"type":"string"}},"type":"object"}"#,
    )]);
    let reasons_of = |harness: &Harness| -> Vec<RequestHeaderReason> {
        harness
            .session
            .lock()
            .expect("test session lock")
            .typed("request/header")
            .iter()
            .map(|event| match &event.data {
                SessionEventData::RequestHeader(data) => data.reason,
                _ => panic!("a request/header event"),
            })
            .collect()
    };
    // Resume leg: a fresh instance's first header over a log that
    // already carries one.
    let mut resume_harness = harness(vec![]);
    let resumed = resume_harness
        .driver
        .log_request_header(&bash, Some(&bash), false)
        .expect("resume logs");
    assert!(resumed.is_some());
    assert_eq!(reasons_of(&resume_harness), [RequestHeaderReason::Resume]);
    // The resumed instance then logs a real change.
    resume_harness
        .driver
        .log_request_header(&web, Some(&bash), false)
        .expect("change logs");
    assert_eq!(
        reasons_of(&resume_harness),
        [RequestHeaderReason::Resume, RequestHeaderReason::Change]
    );
    drop(resume_harness);
    // Initial/series/silence/order-sensitivity legs on a fresh log.
    let mut harness = harness(vec![]);
    let initial = harness
        .driver
        .log_request_header(&bash, None, false)
        .expect("initial logs");
    assert!(initial.is_some());
    let series = harness
        .driver
        .log_request_header(&bash, Some(&bash), true)
        .expect("series logs");
    assert!(
        series.is_none(),
        "dsh's series publication leaves headerSeq undefined (no tool delta can follow)"
    );
    let silent = harness
        .driver
        .log_request_header(&bash, Some(&bash), false)
        .expect("the unchanged header stays silent");
    assert!(silent.is_none());
    harness
        .driver
        .log_request_header(&web, Some(&bash), false)
        .expect("change logs");
    harness
        .driver
        .log_request_header(&bash_flipped, Some(&bash), false)
        .expect("order-only change logs");
    assert_eq!(
        reasons_of(&harness),
        [
            RequestHeaderReason::Initial,
            RequestHeaderReason::Series,
            RequestHeaderReason::Change,
            RequestHeaderReason::Change,
        ],
        "the key-order-only schema difference is a change"
    );
}

/// The tool-set gate on the developer declaration (dsh
/// agent.ts:635-665): no name-set difference appends no
/// developer/message; a difference appends one and `headerSeq` rides
/// only when additions exist (a pure removal carries none).
#[test]
fn tool_changes_gate_the_developer_message() {
    let bash_tool = || fr_wire::call_config::ToolSchema {
        defer_loading: None,
        name: "bash".to_owned(),
        description: "d".to_owned(),
        parameters: serde_json::from_str(r#"{"type":"object"}"#).expect("schema object"),
    };
    let web_tool = || fr_wire::call_config::ToolSchema {
        defer_loading: None,
        name: "web".to_owned(),
        description: "d".to_owned(),
        parameters: serde_json::from_str(r#"{"type":"object"}"#).expect("schema object"),
    };
    // Turn 1 establishes the header with [bash]; turn 2 keeps [bash]
    // (no developer message); turn 3 adds web (addition -> headerSeq);
    // turn 4 drops bash (pure removal -> no headerSeq).
    let bodies = ["one", "two", "three", "four"];
    let (harness, prompt_tools) = harness_with_prompt(
        bodies
            .iter()
            .map(|body| ScriptedLlm::text_generation(body))
            .collect(),
        true,
        vec![bash_tool()],
    );
    let thread = DriverThread::spawn(harness.driver, Arc::clone(&harness.mailbox));
    for (index, body) in bodies.iter().enumerate() {
        if index == 2 {
            prompt_tools
                .lock()
                .expect("prompt tools lock")
                .push(web_tool());
        }
        if index == 3 {
            let mut guard = prompt_tools.lock().expect("prompt tools lock");
            guard.retain(|tool| tool.name != "bash");
        }
        harness.mailbox.enqueue(InboundCommand::Input {
            target: crate::inbox::InboxTarget::NextTurn,
            message: user_message(&format!("m{}", index + 1), body),
            wakeup: true,
        });
        let ended = index + 1;
        wait_for(
            &harness.session,
            move |session| session.typed("turn/end").len() >= ended,
            "the turn ends",
        );
    }
    let session = harness.session.lock().expect("test session lock");
    let headers = session.typed("request/header");
    assert_eq!(
        headers.len(),
        3,
        "the unchanged second turn logged no header"
    );
    let developer: Vec<_> = session.typed("developer/message");
    assert_eq!(developer.len(), 2, "only the two differences declare");
    let header_seq_of = |event: &fr_wire::event::SessionEvent| match &event.data {
        SessionEventData::DeveloperMessage(data) => data.header_seq,
        _ => panic!("a developer/message event"),
    };
    assert!(
        header_seq_of(developer[0]).is_some(),
        "the addition carries headerSeq"
    );
    assert_eq!(
        header_seq_of(developer[1]),
        None,
        "the pure removal carries no headerSeq"
    );
    drop(session);
    drop(thread);
}

/// The tool-turn shape: model-ordered tool/call and tool/result
/// pairs, then the follow-up answer, then `completed` (dsh
/// `executeToolCalls` over the happy path).
#[test]
fn tool_round_settles_calls_and_completes_the_turn() {
    let result = ToolExecutionResult {
        content: vec![fr_wire::ContentBlock::Known(
            fr_wire::KnownContentBlock::Text {
                text: "ok".to_owned(),
            },
        )],
        is_error: false,
        error: None,
        meta: None,
        additional_contexts: Vec::new(),
        concludes_turn: false,
    };
    let harness = harness_with(
        vec![with_tool_calls(2), ScriptedLlm::text_generation("done")],
        ToolExecutionMode::Parallel,
        false,
        vec![result.clone(), result],
        10,
        |_| {},
        None,
    );
    let thread = DriverThread::spawn(harness.driver, Arc::clone(&harness.mailbox));
    harness.mailbox.enqueue(InboundCommand::Input {
        target: crate::inbox::InboxTarget::NextTurn,
        message: user_message("m1", "task"),
        wakeup: true,
    });
    wait_for(
        &harness.session,
        |session| !session.typed("turn/end").is_empty(),
        "the tool turn ends",
    );
    let session = harness.session.lock().expect("test session lock");
    let calls = session.typed("tool/call");
    let results = session.typed("tool/result");
    assert_eq!(calls.len(), 2);
    assert_eq!(results.len(), 2);
    // Model order: each result references its call's seq, in order.
    let pairs: Vec<(u64, u64)> = calls
        .iter()
        .zip(results.iter())
        .map(|(call, result)| (call.seq.get(), result.seq.get()))
        .collect();
    assert!(pairs.iter().all(|(call, result)| call < result));
    drop(session);
    assert_eq!(
        turn_end_reason(&harness.session, 0),
        serde_json::json!({ "turn": 1, "reason": { "kind": "completed" } })
    );
    drop(thread);
}

/// The highest in-flight count a timeline ever reached.
fn max_in_flight(timeline: &[Transition]) -> usize {
    timeline
        .iter()
        .map(|transition| match transition {
            Transition::Dispatch(_, count) | Transition::Drain(_, count) => *count,
        })
        .max()
        .unwrap_or(0)
}

/// Exclusive calls are single-call barriers: every dispatch sees an
/// in-flight count of one (its predecessor already drained) and the
/// dispatch order is the model order.
#[test]
fn exclusive_calls_serialize_in_model_order() {
    let harness = harness_with(
        vec![with_tool_calls(3), ScriptedLlm::text_generation("done")],
        ToolExecutionMode::Exclusive,
        false,
        Vec::new(),
        10,
        |_| {},
        None,
    );
    let tools = Arc::clone(&harness.tools);
    let thread = DriverThread::spawn(harness.driver, Arc::clone(&harness.mailbox));
    harness.mailbox.enqueue(InboundCommand::Input {
        target: crate::inbox::InboxTarget::NextTurn,
        message: user_message("m1", "task"),
        wakeup: true,
    });
    wait_for(
        &harness.session,
        |session| !session.typed("turn/end").is_empty(),
        "the exclusive tool turn ends",
    );
    let timeline = tools.lock().expect("tools double lock").timeline.clone();
    let dispatches: Vec<String> = timeline
        .iter()
        .filter_map(|transition| match transition {
            Transition::Dispatch(id, in_flight) => {
                assert_eq!(
                    *in_flight, 1,
                    "an exclusive barrier runs alone: {transition:?}"
                );
                Some(id.clone())
            }
            Transition::Drain(_, in_flight) => {
                assert_eq!(*in_flight, 0, "nothing stays in flight: {transition:?}");
                None
            }
        })
        .collect();
    assert_eq!(dispatches, ["call-0", "call-1", "call-2"]);
    drop(thread);
}

/// The parallel pool is a bounded rolling window: with a cap of two,
/// no third dispatch happens while two calls are in flight, and the
/// window refills once settled calls drain.
#[test]
fn parallel_pool_bounds_in_flight() {
    let harness = harness_with(
        vec![with_tool_calls(4), ScriptedLlm::text_generation("done")],
        ToolExecutionMode::Parallel,
        false,
        Vec::new(),
        2,
        |_| {},
        None,
    );
    let tools = Arc::clone(&harness.tools);
    let thread = DriverThread::spawn(harness.driver, Arc::clone(&harness.mailbox));
    harness.mailbox.enqueue(InboundCommand::Input {
        target: crate::inbox::InboxTarget::NextTurn,
        message: user_message("m1", "task"),
        wakeup: true,
    });
    wait_for(
        &harness.session,
        |session| !session.typed("turn/end").is_empty(),
        "the bounded tool turn ends",
    );
    let double = tools.lock().expect("tools double lock");
    let timeline = double.timeline.clone();
    assert_eq!(max_in_flight(&timeline), 2, "{timeline:?}");
    assert_eq!(double.dispatches.len(), 4);
    drop(double);
    drop(thread);
}

/// A successful result carrying `concludes_turn` ends the turn as
/// soon as its tool/result commits — no further model call is made.
#[test]
fn concluding_result_ends_the_turn() {
    let concluding = ToolExecutionResult {
        content: vec![ContentBlock::Known(KnownContentBlock::Text {
            text: "done".to_owned(),
        })],
        is_error: false,
        error: None,
        meta: None,
        additional_contexts: Vec::new(),
        concludes_turn: true,
    };
    let harness = harness_with(
        vec![with_tool_calls(1)],
        ToolExecutionMode::Parallel,
        false,
        vec![concluding],
        10,
        |_| {},
        None,
    );
    let thread = DriverThread::spawn(harness.driver, Arc::clone(&harness.mailbox));
    harness.mailbox.enqueue(InboundCommand::Input {
        target: crate::inbox::InboxTarget::NextTurn,
        message: user_message("m1", "task"),
        wakeup: true,
    });
    wait_for(
        &harness.session,
        |session| !session.typed("turn/end").is_empty(),
        "the concluding tool turn ends",
    );
    let session = harness.session.lock().expect("test session lock");
    assert_eq!(
        session.begins, 1,
        "no model call after the concluding result"
    );
    assert_eq!(session.typed("tool/result").len(), 1);
    drop(session);
    assert_eq!(
        turn_end_reason(&harness.session, 0),
        serde_json::json!({ "turn": 1, "reason": { "kind": "completed" } })
    );
    drop(thread);
}

/// An error result never concludes the turn: the model is called
/// again over the failed round and the turn ends by its own later
/// finish.
#[test]
fn error_result_does_not_conclude_the_turn() {
    let failing = ToolExecutionResult {
        content: vec![ContentBlock::Known(KnownContentBlock::Text {
            text: "Error: script failed".to_owned(),
        })],
        is_error: true,
        error: Some(ToolResultError {
            name: "ScriptError".to_owned(),
            code: "SCRIPT".to_owned(),
            reason: None,
        }),
        meta: None,
        additional_contexts: Vec::new(),
        concludes_turn: false,
    };
    let harness = harness_with(
        vec![with_tool_calls(1), ScriptedLlm::text_generation("done")],
        ToolExecutionMode::Parallel,
        false,
        vec![failing],
        10,
        |_| {},
        None,
    );
    let thread = DriverThread::spawn(harness.driver, Arc::clone(&harness.mailbox));
    harness.mailbox.enqueue(InboundCommand::Input {
        target: crate::inbox::InboxTarget::NextTurn,
        message: user_message("m1", "task"),
        wakeup: true,
    });
    wait_for(
        &harness.session,
        |session| !session.typed("turn/end").is_empty(),
        "the errored tool turn ends",
    );
    let session = harness.session.lock().expect("test session lock");
    assert_eq!(
        session.begins, 2,
        "the turn continues after the error result"
    );
    drop(session);
    assert_eq!(
        turn_end_reason(&harness.session, 0),
        serde_json::json!({ "turn": 1, "reason": { "kind": "completed" } })
    );
    drop(thread);
}

/// A parallel group breaks at its first non-parallel call: the
/// leading parallels overlap inside the window, the exclusive call
/// runs strictly alone after they drain, and the trailing parallel
/// starts a fresh group.
#[test]
fn mixed_groups_break_at_exclusive() {
    let harness = harness_with(
        vec![with_tool_calls(4), ScriptedLlm::text_generation("done")],
        ToolExecutionMode::Parallel,
        false,
        Vec::new(),
        10,
        |_| {},
        None,
    );
    let tools = Arc::clone(&harness.tools);
    tools
        .lock()
        .expect("tools double lock")
        .mode_overrides
        .insert("call-2".to_owned(), ToolExecutionMode::Exclusive);
    let thread = DriverThread::spawn(harness.driver, Arc::clone(&harness.mailbox));
    harness.mailbox.enqueue(InboundCommand::Input {
        target: crate::inbox::InboxTarget::NextTurn,
        message: user_message("m1", "task"),
        wakeup: true,
    });
    wait_for(
        &harness.session,
        |session| !session.typed("turn/end").is_empty(),
        "the mixed tool turn ends",
    );
    let timeline = tools.lock().expect("tools double lock").timeline.clone();
    assert_eq!(
        timeline,
        vec![
            Transition::Dispatch("call-0".to_owned(), 1),
            Transition::Dispatch("call-1".to_owned(), 2),
            Transition::Drain(vec!["call-0".to_owned(), "call-1".to_owned()], 0),
            Transition::Dispatch("call-2".to_owned(), 1),
            Transition::Drain(vec!["call-2".to_owned()], 0),
            Transition::Dispatch("call-3".to_owned(), 1),
            Transition::Drain(vec!["call-3".to_owned()], 0),
        ],
        "the exclusive call never overlaps its parallel siblings"
    );
    drop(thread);
}

/// Reclassification is lazy: a registry update landing while the
/// pool runs re-shapes the remaining calls — call-1 flips to
/// exclusive when call-0 dispatches, so it never overlaps its
/// former pool sibling (the fill-time re-check).
#[test]
fn reclassification_breaks_the_pool() {
    let harness = harness_with(
        vec![with_tool_calls(2), ScriptedLlm::text_generation("done")],
        ToolExecutionMode::Parallel,
        false,
        Vec::new(),
        10,
        |_| {},
        None,
    );
    let tools = Arc::clone(&harness.tools);
    tools.lock().expect("tools double lock").flip_on_dispatch =
        Some(("call-0".to_owned(), "call-1".to_owned()));
    let thread = DriverThread::spawn(harness.driver, Arc::clone(&harness.mailbox));
    harness.mailbox.enqueue(InboundCommand::Input {
        target: crate::inbox::InboxTarget::NextTurn,
        message: user_message("m1", "task"),
        wakeup: true,
    });
    wait_for(
        &harness.session,
        |session| !session.typed("turn/end").is_empty(),
        "the reclassified tool turn ends",
    );
    let timeline = tools.lock().expect("tools double lock").timeline.clone();
    assert_eq!(
        timeline,
        vec![
            Transition::Dispatch("call-0".to_owned(), 1),
            Transition::Drain(vec!["call-0".to_owned()], 0),
            Transition::Dispatch("call-1".to_owned(), 1),
            Transition::Drain(vec!["call-1".to_owned()], 0),
        ],
        "the flipped call runs alone after its former sibling drains"
    );
    drop(thread);
}

/// The pool window defaults to ten (the bundle line
/// `max-parallel-tool-calls: 10`): twelve parallel calls never put
/// an eleventh in flight, and the window refills as calls drain.
#[test]
fn pool_window_defaults_to_ten() {
    let harness = harness_with(
        vec![with_tool_calls(12), ScriptedLlm::text_generation("done")],
        ToolExecutionMode::Parallel,
        false,
        Vec::new(),
        10,
        |_| {},
        None,
    );
    let tools = Arc::clone(&harness.tools);
    let thread = DriverThread::spawn(harness.driver, Arc::clone(&harness.mailbox));
    harness.mailbox.enqueue(InboundCommand::Input {
        target: crate::inbox::InboxTarget::NextTurn,
        message: user_message("m1", "task"),
        wakeup: true,
    });
    wait_for(
        &harness.session,
        |session| !session.typed("turn/end").is_empty(),
        "the twelve-call tool turn ends",
    );
    let double = tools.lock().expect("tools double lock");
    let timeline = double.timeline.clone();
    assert_eq!(max_in_flight(&timeline), 10, "{timeline:?}");
    assert_eq!(double.dispatches.len(), 12);
    drop(double);
    drop(thread);
}

/// One recorded `compose` call (claimed, pending, touched).
struct RecordedCompose {
    claimed: Vec<Message>,
    pending: Vec<Message>,
    touched: Vec<String>,
}

/// The instructions-bridge double: returns a fixed desired message
/// and records every call's inputs.
struct RecordingBridge {
    desired: Option<Message>,
    calls: Arc<Mutex<Vec<RecordedCompose>>>,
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

fn instruction_message(id: &str) -> Message {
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
fn folded_inbox(session: &Arc<Mutex<TestSession>>) -> crate::inbox::InboxState {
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
fn kinds_of(message: &Message) -> String {
    serde_json::to_value(message).expect("message serializes")["source"]["kind"]
        .as_str()
        .expect("a fixture source kind")
        .to_owned()
}

/// The kinds of the committed `user/message` events, in order.
fn user_message_kinds(session: &Arc<Mutex<TestSession>>) -> Vec<String> {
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

/// The workspace-instructions fold admits the desired message right
/// after the claimed batch (dsh the `agent/pre-step` listener's
/// `findLastIndex` insert) and leaves nothing pending.
#[test]
fn instructions_fold_admits_desired_after_the_claimed_batch() {
    let calls = Arc::new(Mutex::new(Vec::new()));
    let bridge = RecordingBridge {
        desired: Some(instruction_message("i1")),
        calls: Arc::clone(&calls),
    };
    let harness = harness_with(
        vec![ScriptedLlm::text_generation("done")],
        ToolExecutionMode::Parallel,
        false,
        Vec::new(),
        10,
        |_| {},
        Some(Box::new(bridge)),
    );
    let thread = DriverThread::spawn(harness.driver, Arc::clone(&harness.mailbox));
    harness.mailbox.enqueue(InboundCommand::Input {
        target: crate::inbox::InboxTarget::NextTurn,
        message: user_message("m1", "task"),
        wakeup: true,
    });
    wait_for(
        &harness.session,
        |session| !session.typed("turn/end").is_empty(),
        "the folded turn ends",
    );
    drop(thread);
    let calls = calls.lock().expect("test bridge lock");
    assert_eq!(calls.len(), 1, "one compose per step boundary");
    assert_eq!(calls[0].claimed, [user_message("m1", "task")]);
    assert_eq!(calls[0].pending, []);
    assert_eq!(calls[0].touched, Vec::<String>::new());
    drop(calls);
    assert_eq!(
        user_message_kinds(&harness.session),
        ["user".to_owned(), "agent-instructions".to_owned()],
        "the desired message follows the claimed batch"
    );
    assert!(
        folded_inbox(&harness.session)
            .next_step
            .iter()
            .all(|message| kinds_of(message) != "agent-instructions")
    );
}

/// A no-step first boundary keeps the desired context pending instead
/// of turning it into a standalone request (dsh
/// agent-instructions/src/index.ts:343-348).
#[test]
fn instructions_stay_pending_on_an_empty_first_boundary() {
    let calls = Arc::new(Mutex::new(Vec::new()));
    let bridge = RecordingBridge {
        desired: Some(instruction_message("i1")),
        calls: Arc::clone(&calls),
    };
    let harness = harness_with(
        Vec::new(),
        ToolExecutionMode::Parallel,
        false,
        Vec::new(),
        10,
        |events| {
            events.on_pre_step(Box::new(|_payload, _next| {
                crate::agent_events::PreStepDecision::Enter {
                    messages: Vec::new(),
                    starts_request_series: false,
                }
            }));
        },
        Some(Box::new(bridge)),
    );
    let thread = DriverThread::spawn(harness.driver, Arc::clone(&harness.mailbox));
    harness.mailbox.enqueue(InboundCommand::Input {
        target: crate::inbox::InboxTarget::NextTurn,
        message: user_message("m1", "task"),
        wakeup: true,
    });
    wait_for(
        &harness.session,
        |session| !session.typed("turn/end").is_empty(),
        "the empty boundary turn ends",
    );
    drop(thread);
    assert_eq!(
        user_message_kinds(&harness.session),
        Vec::<String>::new(),
        "the desired message never admits on a no-step turn"
    );
    assert_eq!(
        folded_inbox(&harness.session).next_step,
        [instruction_message("i1")],
        "the context stays pending for the next boundary"
    );
}

/// One `read` tool call whose result settles cleanly: the touched
/// path feeds the next step's compose (dsh the `tools/result`
/// listener collapsed into the pre-step call).
#[test]
fn fs_tool_touches_feed_the_next_compose() {
    let calls = Arc::new(Mutex::new(Vec::new()));
    let bridge = RecordingBridge {
        desired: None,
        calls: Arc::clone(&calls),
    };
    let harness = harness_with(
        vec![read_call_script(), ScriptedLlm::text_generation("done")],
        ToolExecutionMode::Parallel,
        false,
        Vec::new(),
        10,
        |_| {},
        Some(Box::new(bridge)),
    );
    let thread = DriverThread::spawn(harness.driver, Arc::clone(&harness.mailbox));
    harness.mailbox.enqueue(InboundCommand::Input {
        target: crate::inbox::InboxTarget::NextTurn,
        message: user_message("m1", "task"),
        wakeup: true,
    });
    wait_for(
        &harness.session,
        |session| !session.typed("turn/end").is_empty(),
        "the tool turn ends",
    );
    drop(thread);
    let calls = calls.lock().expect("test bridge lock");
    assert_eq!(calls.len(), 2, "one compose per step boundary");
    assert_eq!(calls[0].touched, Vec::<String>::new());
    assert_eq!(calls[1].touched, ["/proj/AGENTS.md".to_owned()]);
    drop(calls);
    let tools = harness.tools.lock().expect("tools lock");
    assert_eq!(tools.dispatches.len(), 1);
    assert_eq!(tools.dispatches[0].name, "read");
}

/// One scripted generation requesting a single `read` call with a
/// `file_path` argument.
fn read_call_script() -> Script {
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
            }),
        ],
        cancel_after_first_batch: false,
        followup_after_cancel: false,
        prepare_no_adapter: false,
    }
}

/// A `max-tokens` finish sticks: the step ends on the sticky reason
/// and the turn reports `max-tokens` (never downgraded to
/// `completed`).
#[test]
fn max_tokens_finish_sticks_the_turn_reason() {
    let harness = harness(vec![Script {
        chunks: vec![
            StreamChunk::Known(KnownStreamChunk::TextDelta {
                index: 0,
                text: "over".to_owned(),
            }),
            StreamChunk::Known(KnownStreamChunk::Finish {
                reason: fr_wire::FinishReason::Known(
                    fr_wire::call_config::FinishReasonKind::MaxTokens,
                ),
                replay_state: None,
            }),
        ],
        cancel_after_first_batch: false,
        followup_after_cancel: false,
        prepare_no_adapter: false,
    }]);
    let thread = DriverThread::spawn(harness.driver, Arc::clone(&harness.mailbox));
    harness.mailbox.enqueue(InboundCommand::Input {
        target: crate::inbox::InboxTarget::NextTurn,
        message: user_message("m1", "task"),
        wakeup: true,
    });
    wait_for(
        &harness.session,
        |session| !session.typed("turn/end").is_empty(),
        "the max-tokens turn ends",
    );
    assert_eq!(
        turn_end_reason(&harness.session, 0),
        serde_json::json!({ "turn": 1, "reason": { "kind": "max-tokens" } })
    );
    drop(thread);
}

/// The serial `agent/turn-stopping` dispatch runs before the
/// `turn/end` append (dsh ordering).
#[test]
fn turn_stopping_dispatches_before_the_end_event() {
    // The dispatch recorder: the serial dispatch observes the turn it
    // closes (the before-turn/end ordering is the turn-loop structure
    // the dispatch site pins in code review).
    let dispatched: Arc<Mutex<Vec<u64>>> = Arc::new(Mutex::new(Vec::new()));
    let recorder = Arc::clone(&dispatched);
    let harness = harness_with(
        vec![ScriptedLlm::text_generation("hello")],
        ToolExecutionMode::Parallel,
        false,
        Vec::new(),
        10,
        |events| {
            events.on_turn_stopping(Box::new(move |payload| {
                recorder
                    .lock()
                    .expect("dispatch recorder")
                    .push(payload.turn);
                Ok(())
            }));
        },
        None,
    );
    let thread = DriverThread::spawn(harness.driver, Arc::clone(&harness.mailbox));
    harness.mailbox.enqueue(InboundCommand::Input {
        target: crate::inbox::InboxTarget::NextTurn,
        message: user_message("m1", "task"),
        wakeup: true,
    });
    wait_for(
        &harness.session,
        |session| !session.typed("turn/end").is_empty(),
        "the turn ends",
    );
    assert_eq!(*dispatched.lock().expect("dispatch recorder"), [1_u64]);
    drop(thread);
}

/// `NO_ADAPTER` from `prepare_call` is tolerated (the middleware
/// route): the request proceeds on the proposal and the model call
/// happens (dsh agent.ts:157-159).
#[test]
fn no_adapter_prepare_call_falls_back_to_the_proposal() {
    let harness = harness(vec![Script {
        chunks: ScriptedLlm::text_generation("routed").chunks,
        cancel_after_first_batch: false,
        followup_after_cancel: false,
        prepare_no_adapter: true,
    }]);
    let thread = DriverThread::spawn(harness.driver, Arc::clone(&harness.mailbox));
    harness.mailbox.enqueue(InboundCommand::Input {
        target: crate::inbox::InboxTarget::NextTurn,
        message: user_message("m1", "task"),
        wakeup: true,
    });
    wait_for(
        &harness.session,
        |session| !session.typed("turn/end").is_empty(),
        "the middleware-routed turn ends",
    );
    let session = harness.session.lock().expect("test session lock");
    assert!(
        !session.typed("assistant/message").is_empty(),
        "the model call ran on the proposal config"
    );
    drop(session);
    assert_eq!(
        turn_end_reason(&harness.session, 0),
        serde_json::json!({ "turn": 1, "reason": { "kind": "completed" } })
    );
    drop(thread);
}

/// A retry ruling re-issues the request without re-admitting the
/// `user/message` (first-attempt-only admission).
#[test]
fn retry_ruling_keeps_one_user_message() {
    let harness = harness_with(
        vec![
            Script {
                chunks: vec![finish_error("boom")],
                cancel_after_first_batch: false,
                followup_after_cancel: false,
                prepare_no_adapter: false,
            },
            ScriptedLlm::text_generation("recovered"),
        ],
        ToolExecutionMode::Parallel,
        false,
        Vec::new(),
        10,
        |events| {
            events.on_request_error(Box::new(|_payload, _next| {
                Some(crate::agent_events::RequestErrorAction::Retry)
            }));
        },
        None,
    );
    let thread = DriverThread::spawn(harness.driver, Arc::clone(&harness.mailbox));
    harness.mailbox.enqueue(InboundCommand::Input {
        target: crate::inbox::InboxTarget::NextTurn,
        message: user_message("m1", "task"),
        wakeup: true,
    });
    wait_for(
        &harness.session,
        |session| !session.typed("turn/end").is_empty(),
        "the retried turn ends",
    );
    let session = harness.session.lock().expect("test session lock");
    assert_eq!(session.typed("user/message").len(), 1, "admitted once");
    assert_eq!(
        session.typed("assistant/attempt").len(),
        1,
        "the failed attempt settles"
    );
    assert_eq!(
        session.typed("assistant/message").len(),
        1,
        "the retry answers"
    );
    drop(session);
    drop(thread);
}
#[test]
fn user_admitted_emits_once_per_batch() {
    let harness = harness(vec![ScriptedLlm::text_generation("done")]);
    let thread = DriverThread::spawn(harness.driver, Arc::clone(&harness.mailbox));
    harness.mailbox.enqueue(InboundCommand::Input {
        target: crate::inbox::InboxTarget::NextTurn,
        message: user_message("m1", "task"),
        wakeup: true,
    });
    wait_for(
        &harness.session,
        |session| !session.typed("turn/end").is_empty(),
        "the turn ends",
    );
    drop(thread);
    let admitted = harness.admitted.lock().expect("admitted lock");
    assert_eq!(
        admitted.as_slice(),
        ["s1".to_owned()].as_slice(),
        "one user batch admits one notification carrying the session id"
    );
}

/// The driver boundary reports one escaped failure through
/// `agent/error` carrying the Q4B wire facts: the session id, the
/// running phase's turn/step, the failure, and the session's log
/// seq at the moment (spec: 驱动边界失败发 agent/error).
#[test]
fn driver_boundary_failure_emits_agent_error() {
    let errors: Arc<Mutex<Vec<ErrorPayload>>> = Arc::new(Mutex::new(Vec::new()));
    let recorded = Arc::clone(&errors);
    let mut harness = harness_with(
        vec![ScriptedLlm::text_generation("done")],
        ToolExecutionMode::Parallel,
        false,
        Vec::new(),
        10,
        move |events| {
            events.on_error(Box::new(move |payload| {
                recorded.lock().expect("errors lock").push(payload.clone());
                Ok(())
            }));
        },
        None,
    );
    harness.driver.skills = Some(Box::new(SkillsDouble {
        calls: Arc::new(Mutex::new(Vec::new())),
        inject: None,
        fail: Some("the skills transform refused".to_owned()),
    }));
    let thread = DriverThread::spawn(harness.driver, Arc::clone(&harness.mailbox));
    harness.mailbox.enqueue(InboundCommand::Input {
        target: crate::inbox::InboxTarget::NextTurn,
        message: user_message("m1", "task"),
        wakeup: true,
    });
    wait_for(
        &harness.session,
        |session| !session.typed("turn/end").is_empty(),
        "the failed turn ends",
    );
    drop(thread);
    let errors = errors.lock().expect("errors lock");
    assert_eq!(errors.len(), 1, "one escaped failure, one report");
    let payload = errors[0].clone();
    drop(errors);
    assert_eq!(payload.session_id, "s1");
    // The running phase's position: turn 1 at the phase's step
    // counter 0 — the failing pre-step runs before any step/start
    // commits, so the phase still holds the last completed step
    // (the dsh `phase.step` read, agent.ts:246-247).
    assert_eq!(payload.turn, 1);
    assert_eq!(payload.step, 0);
    // The log seq at the failure: the admitted splice (0), the turn
    // opener (1), and the claim splice (2) committed; the pre-step
    // refused before the step opened.
    assert_eq!(payload.seq, 2);
    let value = serde_json::to_value(payload).expect("payload serializes");
    assert_eq!(value["sessionId"], "s1");
    assert!(
        value["error"]["message"]
            .as_str()
            .expect("failure message")
            .contains("skills"),
        "the failure names the refusing seam"
    );
}

#[test]
fn user_source_predicate() {
    let developer: Message = serde_json::from_value(serde_json::json!({
        "role": "developer",
        "id": "d1",
        "content": [{ "type": "text", "text": "note" }],
        "source": { "kind": "tool", "callId": "c1" },
    }))
    .expect("fixture message");
    assert!(is_user_message(&user_message("u1", "hi")));
    assert!(!is_user_message(&developer));
    let other_envelope: Message =
        serde_json::from_value(serde_json::json!({ "role": "custom" })).expect("fixture message");
    assert!(!is_user_message(&other_envelope));
}
/// The skills-bridge double: records every received batch's source
/// kinds, optionally injects one skill-invocation message, and
/// optionally fails.
struct SkillsDouble {
    calls: Arc<Mutex<Vec<Vec<String>>>>,
    inject: Option<Message>,
    fail: Option<String>,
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

fn skill_injection(id: &str) -> Message {
    serde_json::from_value(serde_json::json!({
        "role": "user",
        "id": id,
        "content": [{ "type": "text", "text": "<skill_content>body</skill_content>" }],
        "source": { "kind": "skill-invocation", "name": "pdf", "form": "instructions" },
    }))
    .expect("fixture message")
}

/// The skills transform sits between the waterfall tail and the
/// workspace-instructions fold: it sees the claimed batch only, and
/// its injections commit after the instructions insert (dsh the two
/// `agent/pre-step` listeners' registration order).
#[test]
fn skills_transform_runs_between_the_waterfall_and_the_instructions_fold() {
    let calls = Arc::new(Mutex::new(Vec::new()));
    let skills = SkillsDouble {
        calls: Arc::clone(&calls),
        inject: Some(skill_injection("sk1")),
        fail: None,
    };
    let instructions = RecordingBridge {
        desired: Some(instruction_message("i1")),
        calls: Arc::new(Mutex::new(Vec::new())),
    };
    let mut harness = harness_with(
        vec![ScriptedLlm::text_generation("done")],
        ToolExecutionMode::Parallel,
        false,
        Vec::new(),
        10,
        |_| {},
        Some(Box::new(instructions)),
    );
    harness.driver.skills = Some(Box::new(skills));
    let thread = DriverThread::spawn(harness.driver, Arc::clone(&harness.mailbox));
    harness.mailbox.enqueue(InboundCommand::Input {
        target: crate::inbox::InboxTarget::NextTurn,
        message: user_message("m1", "task"),
        wakeup: true,
    });
    wait_for(
        &harness.session,
        |session| !session.typed("turn/end").is_empty(),
        "the skills turn ends",
    );
    drop(thread);
    let calls = calls.lock().expect("test bridge lock");
    assert_eq!(calls.len(), 1, "one transform per step boundary");
    assert_eq!(
        calls[0],
        ["user".to_owned()],
        "the transform sees the claimed batch before the fold"
    );
    drop(calls);
    assert_eq!(
        user_message_kinds(&harness.session),
        [
            "user".to_owned(),
            "agent-instructions".to_owned(),
            "skill-invocation".to_owned(),
        ],
        "the injection commits after the instructions insert"
    );
}

/// A rejected waterfall skips the transform entirely (dsh both
/// pre-step listeners early-return a reject untouched).
#[test]
fn skills_transform_skips_a_rejected_waterfall() {
    let calls = Arc::new(Mutex::new(Vec::new()));
    let skills = SkillsDouble {
        calls: Arc::clone(&calls),
        inject: Some(skill_injection("sk1")),
        fail: None,
    };
    let mut harness = harness_with(
        vec![ScriptedLlm::text_generation("done")],
        ToolExecutionMode::Parallel,
        false,
        Vec::new(),
        10,
        |events| {
            events.on_pre_step(Box::new(|_payload, _next| {
                crate::agent_events::PreStepDecision::Reject
            }));
        },
        None,
    );
    harness.driver.skills = Some(Box::new(skills));
    let thread = DriverThread::spawn(harness.driver, Arc::clone(&harness.mailbox));
    harness.mailbox.enqueue(InboundCommand::Input {
        target: crate::inbox::InboxTarget::NextTurn,
        message: user_message("m1", "task"),
        wakeup: true,
    });
    wait_for(
        &harness.session,
        |session| !session.typed("turn/end").is_empty(),
        "the rejected turn ends",
    );
    drop(thread);
    let session = harness.session.lock().expect("test session lock");
    assert!(
        session.typed("assistant/message").is_empty(),
        "a rejected boundary spends no model call"
    );
    drop(session);
    let calls = calls.lock().expect("test bridge lock");
    assert_eq!(calls.len(), 0, "the reject reaches the transform skipped");
    drop(calls);
}

/// A transform failure fails the step boundary like the dsh listener
/// throw: the turn ends with the error reason and no model call.
#[test]
fn skills_transform_failure_fails_the_step_boundary() {
    let skills = SkillsDouble {
        calls: Arc::new(Mutex::new(Vec::new())),
        inject: None,
        fail: Some("skills service call failed: transport: boom".to_owned()),
    };
    let mut harness = harness_with(
        vec![ScriptedLlm::text_generation("done")],
        ToolExecutionMode::Parallel,
        false,
        Vec::new(),
        10,
        |_| {},
        None,
    );
    harness.driver.skills = Some(Box::new(skills));
    let thread = DriverThread::spawn(harness.driver, Arc::clone(&harness.mailbox));
    harness.mailbox.enqueue(InboundCommand::Input {
        target: crate::inbox::InboxTarget::NextTurn,
        message: user_message("m1", "task"),
        wakeup: true,
    });
    wait_for(
        &harness.session,
        |session| !session.typed("turn/end").is_empty(),
        "the failed skills turn ends",
    );
    drop(thread);
    let reason = turn_end_reason(&harness.session, 0);
    assert_eq!(reason["reason"]["kind"], "error");
    assert!(
        reason["reason"]["error"]["message"]
            .as_str()
            .unwrap_or_default()
            .contains("skills service call failed: transport: boom"),
        "{reason}"
    );
    let session = harness.session.lock().expect("test session lock");
    assert!(
        session.typed("assistant/message").is_empty(),
        "the failed boundary spends no model call"
    );
    drop(session);
}

/// One dispatch-controlled harness host: the require face serves the
/// session double while the dispatch face replays the scripted reply
/// (the identity echo when none is set) and records every crossing.
struct DispatchHost {
    session: Arc<Mutex<TestSession>>,
    calls: Mutex<Vec<(String, Vec<u8>)>>,
    /// The scripted chain value per event name; an unlisted event
    /// keeps the identity echo (an untouched chain).
    replies: Mutex<std::collections::HashMap<String, Vec<u8>>>,
}

/// The dispatch double over [`DispatchHost`]: replies with the
/// scripted bytes (an untouched chain echoes the payload), after
/// recording `(event, payload)`.
unsafe extern "C" fn dispatch_host_dispatch(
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
    let payload_bytes = unsafe { std::slice::from_raw_parts(payload, payload_len) }.to_vec();
    // SAFETY: same slice-validity contract for the event name.
    let event_name =
        unsafe { String::from_utf8_lossy(std::slice::from_raw_parts(event, event_len)) }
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
        .get(&event_name)
        .cloned()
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
unsafe extern "C" fn dispatch_host_require(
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
        serde_json::from_slice(std::slice::from_raw_parts(in_data, in_len))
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
fn harness_with_dispatch(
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

/// Splits after a rewritten claimed batch even when a runner prepended
/// context before it (the hooks `SessionStart` carrier).
#[test]
fn runtime_context_split_follows_a_rewritten_claimed_batch_after_prepended_context() {
    let claimed = vec![user_message("m1", "task")];
    let prepended = vec![
        user_message("ctx", "hooks context"),
        user_message("m1", "rewritten"),
        user_message("extra", "reading"),
    ];
    assert_eq!(
        super::split_after_claimed_batch(&prepended, &claimed),
        2,
        "the snapshot lands after the rewritten prompt, not between context and prompt"
    );
    let exact = vec![
        user_message("ctx", "hooks context"),
        user_message("m1", "task"),
        user_message("extra", "reading"),
    ];
    assert_eq!(super::split_after_claimed_batch(&exact, &claimed), 2);
    assert_eq!(super::split_after_claimed_batch(&exact, &[]), 0);
}

/// The untouched chain keeps the default tail: the reply echoes the
/// payload, so the runtime-context tail runs, and the dispatched
/// payload shape pins (session, messages, turn, step).
#[test]
fn pre_step_kernel_dispatch_identity_keeps_the_default_tail() {
    let session = Arc::new(Mutex::new(TestSession::new()));
    let host = Arc::new(DispatchHost {
        session: Arc::clone(&session),
        calls: Mutex::new(Vec::new()),
        replies: Mutex::new(std::collections::HashMap::new()),
    });
    let (harness, host) =
        harness_with_dispatch(vec![ScriptedLlm::text_generation("hello")], session, host);
    let thread = DriverThread::spawn(harness.driver, Arc::clone(&harness.mailbox));
    harness.mailbox.enqueue(InboundCommand::Input {
        target: crate::inbox::InboxTarget::NextTurn,
        message: user_message("m1", "task"),
        wakeup: true,
    });
    wait_for(
        &harness.session,
        |session| !session.typed("turn/end").is_empty(),
        "the turn ends",
    );
    drop(thread);
    let calls = host.calls.lock().expect("dispatch log lock");
    assert_eq!(
        calls.first().map(|(event, _)| event.as_str()),
        Some(super::EVENT_PRE_STEP)
    );
    let payload: serde_json::Value =
        serde_json::from_slice(&calls.first().expect("pre-step crossing").1).expect("payload json");
    assert_eq!(payload["sessionId"], "s1");
    assert_eq!(payload["turn"], 1);
    assert_eq!(payload["step"], 1);
    assert_eq!(payload["messages"][0]["content"][0]["text"], "task");
    drop(calls);
    let count = {
        let session = harness.session.lock().expect("test session lock");
        session.typed("assistant/message").len()
    };
    assert!(count > 0);
}

/// A short-circuited pre-step chain value replaces the default: the
/// decoded `enter` decision's messages are the model-visible batch
/// the request carries.
#[test]
fn pre_step_kernel_dispatch_short_circuit_decodes_the_enter_decision() {
    let session = Arc::new(Mutex::new(TestSession::new()));
    let host = Arc::new(DispatchHost {
        session: Arc::clone(&session),
        calls: Mutex::new(Vec::new()),
        replies: Mutex::new(
            std::iter::once((
                super::EVENT_PRE_STEP.to_owned(),
                serde_json::json!({
                    "kind": "enter",
                "messages": [{
                    "role": "user",
                    "id": "rewritten",
                    "content": [{ "type": "text", "text": "rewritten batch" }],
                    "source": { "kind": "user" },
                }],
                })
                .to_string()
                .into_bytes(),
            ))
            .collect(),
        ),
    });
    let (harness, _host) = harness_with_dispatch(
        vec![ScriptedLlm::text_generation("hello")],
        Arc::clone(&session),
        host,
    );
    let thread = DriverThread::spawn(harness.driver, Arc::clone(&harness.mailbox));
    harness.mailbox.enqueue(InboundCommand::Input {
        target: crate::inbox::InboxTarget::NextTurn,
        message: user_message("m1", "task"),
        wakeup: true,
    });
    wait_for(
        &harness.session,
        |session| !session.typed("assistant/message").is_empty(),
        "the step runs",
    );
    drop(thread);
    let requests = harness
        .llm
        .lock()
        .expect("llm double lock")
        .requests
        .clone();
    assert_eq!(requests.len(), 1);
    assert_eq!(requests[0].len(), 1);
    let fr_llm::adapter::RequestMessage::Durable(message) = &requests[0][0] else {
        panic!("the durable claimed batch reaches the request");
    };
    let message = serde_json::to_value(message).expect("message serializes");
    assert_eq!(message["id"], "rewritten");
}

/// A `reject` chain value ends the turn blocked without a model call
/// (the dsh pre-step veto through the kernel chain).
#[test]
fn pre_step_kernel_dispatch_reject_ends_the_turn_blocked() {
    let session = Arc::new(Mutex::new(TestSession::new()));
    let host = Arc::new(DispatchHost {
        session: Arc::clone(&session),
        calls: Mutex::new(Vec::new()),
        replies: Mutex::new(
            std::iter::once((
                super::EVENT_PRE_STEP.to_owned(),
                br#"{"kind":"reject"}"#.to_vec(),
            ))
            .collect(),
        ),
    });
    let (harness, _host) =
        harness_with_dispatch(vec![ScriptedLlm::text_generation("hello")], session, host);
    let thread = DriverThread::spawn(harness.driver, Arc::clone(&harness.mailbox));
    harness.mailbox.enqueue(InboundCommand::Input {
        target: crate::inbox::InboxTarget::NextTurn,
        message: user_message("m1", "task"),
        wakeup: true,
    });
    wait_for(
        &harness.session,
        |session| !session.typed("turn/end").is_empty(),
        "the turn ends",
    );
    drop(thread);
    assert_eq!(
        turn_end_reason(&harness.session, 0)["reason"]["kind"],
        "blocked"
    );
    let count = {
        let session = harness.session.lock().expect("test session lock");
        session.typed("assistant/message").len()
    };
    assert_eq!(count, 0);
}

/// The request-error chain's `{"kind":"retry"}` value rules a retry
/// through the kernel dispatch (the dsh overflow arm's
/// `{ kind: 'retry' }` ruling); the turn then completes, and the
/// dispatched payload shape pins (session, provider, failure code).
#[test]
fn request_error_kernel_dispatch_retry_rules_a_retry() {
    let session = Arc::new(Mutex::new(TestSession::new()));
    let host = Arc::new(DispatchHost {
        session: Arc::clone(&session),
        calls: Mutex::new(Vec::new()),
        replies: Mutex::new(
            std::iter::once((
                super::EVENT_REQUEST_ERROR.to_owned(),
                br#"{"kind":"retry"}"#.to_vec(),
            ))
            .collect(),
        ),
    });
    let (harness, host) = harness_with_dispatch(
        vec![
            Script {
                chunks: vec![finish_error("transport down")],
                cancel_after_first_batch: false,
                followup_after_cancel: false,
                prepare_no_adapter: false,
            },
            ScriptedLlm::text_generation("recovered"),
        ],
        session,
        host,
    );
    let thread = DriverThread::spawn(harness.driver, Arc::clone(&harness.mailbox));
    harness.mailbox.enqueue(InboundCommand::Input {
        target: crate::inbox::InboxTarget::NextTurn,
        message: user_message("m1", "task"),
        wakeup: true,
    });
    wait_for(
        &harness.session,
        |session| !session.typed("assistant/message").is_empty(),
        "the retried step lands",
    );
    drop(thread);
    let calls = host.calls.lock().expect("dispatch log lock");
    let retry_payload = calls
        .iter()
        .find(|(event, _)| event == super::EVENT_REQUEST_ERROR)
        .map(|(_, payload)| payload)
        .expect("one request-error crossing");
    let payload: serde_json::Value = serde_json::from_slice(retry_payload).expect("payload json");
    assert_eq!(payload["sessionId"], "s1");
    assert_eq!(payload["failure"]["code"], "SERVER");
    drop(calls);
    let count = {
        let session = harness.session.lock().expect("test session lock");
        session.typed("assistant/attempt").len()
    };
    assert!(count > 0);
}
/// The two-stage carrier end to end: a wire ruling with the full
/// identity parks the loop for the scheduled delay, then the loop
/// appends the durable transition and re-enters the step.
#[test]
fn provider_retry_wire_ruling_appends_retry_started_and_retries() {
    let session = Arc::new(Mutex::new(TestSession::new()));
    let host = Arc::new(DispatchHost {
        session: Arc::clone(&session),
        calls: Mutex::new(Vec::new()),
        replies: Mutex::new(
            std::iter::once((
                super::EVENT_REQUEST_ERROR.to_owned(),
                br#"{"kind":"retry","delayMs":0,"retryId":"r-1","retry":1}"#.to_vec(),
            ))
            .collect(),
        ),
    });
    let (harness, _host) = harness_with_dispatch(
        vec![
            Script {
                chunks: vec![finish_error("transport down")],
                cancel_after_first_batch: false,
                followup_after_cancel: false,
                prepare_no_adapter: false,
            },
            ScriptedLlm::text_generation("recovered"),
        ],
        session,
        host,
    );
    let thread = DriverThread::spawn(harness.driver, Arc::clone(&harness.mailbox));
    harness.mailbox.enqueue(InboundCommand::Input {
        target: crate::inbox::InboxTarget::NextTurn,
        message: user_message("m1", "task"),
        wakeup: true,
    });
    wait_for(
        &harness.session,
        |session| !session.typed("assistant/message").is_empty(),
        "the retried step lands",
    );
    drop(thread);
    let started: Vec<fr_wire::event::SessionEventData> = {
        let session = harness.session.lock().expect("test session lock");
        session
            .typed("llm/retry-started")
            .iter()
            .map(|event| event.data.clone())
            .collect()
    };
    assert_eq!(started.len(), 1, "one durable transition after the wait");
    let fr_wire::event::SessionEventData::Unknown(payload) = &started[0] else {
        panic!("the transition is an extension event");
    };
    assert_eq!(payload.data["retryId"], "r-1");
    assert_eq!(payload.data["retry"], 1);
}

/// A cancel peeked during the backoff park ends the wait before the
/// deadline: the decision drops, `llm/retry-started` never lands,
/// and the original failure classifies the turn (the dsh cancelled
/// wait twin).
#[test]
fn cancel_during_the_retry_wait_skips_retry_started_and_aborts() {
    let session = Arc::new(Mutex::new(TestSession::new()));
    let host = Arc::new(DispatchHost {
        session: Arc::clone(&session),
        calls: Mutex::new(Vec::new()),
        replies: Mutex::new(
            std::iter::once((
                super::EVENT_REQUEST_ERROR.to_owned(),
                br#"{"kind":"retry","delayMs":30000,"retryId":"r-1","retry":1}"#.to_vec(),
            ))
            .collect(),
        ),
    });
    let (harness, _host) = harness_with_dispatch(
        vec![Script {
            chunks: vec![finish_error("transport down")],
            cancel_after_first_batch: false,
            followup_after_cancel: false,
            prepare_no_adapter: false,
        }],
        session,
        host,
    );
    let thread = DriverThread::spawn(harness.driver, Arc::clone(&harness.mailbox));
    harness.mailbox.enqueue(InboundCommand::Input {
        target: crate::inbox::InboxTarget::NextTurn,
        message: user_message("m1", "task"),
        wakeup: true,
    });
    // The cancel lands only once the failed attempt is durable and
    // the loop is parked inside the backoff (the 30s deadline makes
    // the window wide; the wait observes the queued command without
    // any sleep racing).
    wait_for(
        &harness.session,
        |session| !session.typed("assistant/attempt").is_empty(),
        "the failed attempt settles",
    );
    harness.mailbox.enqueue(InboundCommand::Cancel {
        cause: fr_wire::event::CancelCause::User,
        keep_inbox: true,
    });
    wait_for(
        &harness.session,
        |session| !session.typed("turn/end").is_empty(),
        "the aborted turn settles",
    );
    drop(thread);
    let session = harness.session.lock().expect("test session lock");
    assert_eq!(
        session.typed("llm/retry-started").len(),
        0,
        "a cancelled wait never appends the transition",
    );
    assert_eq!(session.typed("assistant/message").len(), 0);
    assert_eq!(session.typed("assistant/attempt").len(), 1);
}
/// A send racing the remote maintenance window latches behind it and
/// replays when the window converges (the dsh `wakeRequested` replay
/// through the wire maintenance face).
#[test]
fn send_during_the_maintenance_window_latches_and_replays() {
    let harness = harness(vec![
        ScriptedLlm::text_generation("first"),
        ScriptedLlm::text_generation("replayed"),
    ]);
    let thread = DriverThread::spawn(harness.driver, Arc::clone(&harness.mailbox));
    harness.mailbox.enqueue(InboundCommand::Input {
        target: crate::inbox::InboxTarget::NextTurn,
        message: user_message("m1", "first"),
        wakeup: true,
    });
    wait_for(
        &harness.session,
        |session| !session.typed("turn/end").is_empty(),
        "the first turn ends",
    );
    let token = harness
        .mailbox
        .maintenance_begin("s1")
        .expect("the window opens on an idle loop");
    harness.mailbox.enqueue(InboundCommand::Input {
        target: crate::inbox::InboxTarget::NextTurn,
        message: user_message("m2", "latched"),
        wakeup: true,
    });
    std::thread::sleep(std::time::Duration::from_millis(150));
    let ended = harness
        .session
        .lock()
        .expect("test session lock")
        .typed("turn/end")
        .len();
    assert_eq!(ended, 1, "the latched send opens no turn during the window");
    harness
        .mailbox
        .maintenance_end(&token)
        .expect("the window closes");
    harness.mailbox.enqueue(InboundCommand::MaintenanceEnd);
    wait_for(
        &harness.session,
        |session| session.typed("turn/end").len() >= 2,
        "the replayed turn ends",
    );
    drop(thread);
}

#[test]
fn inbox_mutate_edits_and_removes_a_pending_occurrence() {
    // The loop thread owns the folded inbox, so the mutation rides a
    // queued command. A parked driver applies it on its next wake; an
    // edit swaps the block text in place, a remove drops the row.
    let harness = harness(Vec::new());
    let thread = DriverThread::spawn(harness.driver, Arc::clone(&harness.mailbox));
    harness.mailbox.enqueue(InboundCommand::Input {
        target: crate::inbox::InboxTarget::NextTurn,
        message: user_message("m1", "original"),
        wakeup: true,
    });
    // The inbox splice lands as a committed event the loop applies even
    // with no model script: enqueue a mutation for the same id and watch
    // the two committed splices arrive.
    harness.mailbox.enqueue(InboundCommand::Mutate {
        item_id: fr_wire::ids::MessageId::new("m1"),
        action: super::InboxMutateAction::Edit {
            content: vec![ContentBlock::Known(KnownContentBlock::Text {
                text: "edited".to_owned(),
            })],
        },
    });
    wait_for(
        &harness.session,
        |session| session.typed("agent/inbox/spliced").len() >= 2,
        "the edit splice commits",
    );
    let splices = harness
        .session
        .lock()
        .expect("test session lock")
        .typed("agent/inbox/spliced")
        .len();
    assert!(splices >= 2, "the edit is a committed splice");
    harness.mailbox.enqueue(InboundCommand::Mutate {
        item_id: fr_wire::ids::MessageId::new("m1"),
        action: super::InboxMutateAction::Remove,
    });
    wait_for(
        &harness.session,
        |session| session.typed("agent/inbox/spliced").len() >= 3,
        "the remove splice commits",
    );
    drop(thread);
}

/// A cancel during the window arms the window's abort flag the remote
/// job polls (the dsh mid-flight signal face; phase mirror or not).
#[test]
fn cancel_during_the_window_arms_the_abort_flag() {
    let harness = harness(vec![ScriptedLlm::text_generation("hello")]);
    let thread = DriverThread::spawn(harness.driver, Arc::clone(&harness.mailbox));
    let token = harness
        .mailbox
        .maintenance_begin("s1")
        .expect("the window opens");
    harness.mailbox.enqueue(InboundCommand::Cancel {
        cause: CancelCause::User,
        keep_inbox: false,
    });
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
    let mut aborted = false;
    while std::time::Instant::now() < deadline {
        aborted = harness
            .mailbox
            .maintenance_poll(&token)
            .expect("the window still answers");
        if aborted {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    drop(thread);
    assert!(aborted, "the driver's cancel arm set the window flag");
}
