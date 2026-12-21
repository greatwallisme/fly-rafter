use super::{
    DriverError, InstructionsBridge, PlannedCall, SessionReads, ToolExecution, ToolExecutionResult,
};
use crate::agent_events::PreStepDecision;
use crate::assistant_stream::AssistantStreamAttempt;
use crate::inbox::InboxTarget;
use crate::loop_inbox::LoopInbox;
use crate::runtime_context::RuntimeContextProjection;
use fr_wire::ContentBlock;
use fr_wire::KnownContentBlock;
use fr_wire::RawObject;
use fr_wire::call_config::ToolSchema;
use fr_wire::event::EpochHeader;
use fr_wire::ids::MessageId;
use fr_wire::ids::ToolCallId;
use fr_wire::message::KnownMessage;
use fr_wire::message::KnownMessageSource;
use fr_wire::message::Message;
use fr_wire::message::MessageSource;

/// Whether one message carries a user source (the dsh `source.kind ===
/// "user"` predicate of the repeat-chain reset; runtime-context snapshots
/// ride `Other` and never count).
pub(super) fn is_user_message(message: &Message) -> bool {
    match message {
        Message::Known(known) => matches!(
            known.source(),
            fr_wire::message::MessageSource::Known(
                fr_wire::message::KnownMessageSource::User { .. }
            )
        ),
        Message::Other(_) => false,
    }
}

/// Whether one message is a runtime-context snapshot (the dsh source
/// kind rides `MessageSource::Other`).
pub(super) fn is_runtime_context_message(message: &Message) -> bool {
    match message {
        Message::Known(known) => matches!(
            known.source(),
            MessageSource::Other(map) if map.get("kind").and_then(|v| v.as_str()) == Some(crate::runtime_context::SOURCE_KIND)
        ),
        Message::Other(_) => false,
    }
}

/// Returns the index right after the claimed batch inside `messages`.
///
/// The exact slice is preferred (a listener that appended after the batch
/// it received); when the batch was rewritten in place (content edits keep
/// the message ids) after a listener prepended context, the last message
/// carrying a claimed id anchors the split so the runtime-context snapshot
/// still follows the batch instead of landing between the prepended
/// context and the prompt. The old prefix-length bound stays the fallback
/// when neither anchor survives.
pub(super) fn split_after_claimed_batch(messages: &[Message], claimed: &[Message]) -> usize {
    if claimed.is_empty() {
        return 0;
    }
    if let Some(start) = messages
        .windows(claimed.len())
        .position(|window| window == claimed)
    {
        return start + claimed.len();
    }
    let claimed_ids: Vec<&MessageId> = claimed
        .iter()
        .filter_map(crate::inbox::message_id)
        .collect();
    messages
        .iter()
        .rposition(|message| {
            crate::inbox::message_id(message).is_some_and(|id| claimed_ids.contains(&id))
        })
        .map_or_else(|| claimed.len().min(messages.len()), |index| index + 1)
}

/// The workspace-instructions source kind (dsh
/// `agent-instructions/src/state.ts:122`; the provider crate's wire
/// vocabulary checks the same literal).
pub(super) const INSTRUCTIONS_SOURCE_KIND: &str = "agent-instructions";

/// The fs tools whose successful results touch workspace instructions
/// (dsh `FILE_TOUCH_TOOL_NAMES`).
pub(super) const FILE_TOUCH_TOOLS: [&str; 3] = ["read", "write", "edit"];

/// The instruction-relevant view of one message: its source document and
/// content, the pair dsh `sameContextPayload` deep-compares.
pub(super) fn instruction_view(
    message: &Message,
) -> Option<(serde_json::Value, serde_json::Value)> {
    let value = serde_json::to_value(message).ok()?;
    let object = value.as_object()?;
    Some((
        object
            .get("source")
            .cloned()
            .unwrap_or(serde_json::Value::Null),
        object
            .get("content")
            .cloned()
            .unwrap_or(serde_json::Value::Null),
    ))
}

/// Whether one message carries the workspace-instructions source (dsh
/// `isAgentInstructionsMessage`).
pub(super) fn is_agent_instructions_message(message: &Message) -> bool {
    match message {
        Message::Known(known) => matches!(
            known.source(),
            MessageSource::Other(map) if map.get("kind").and_then(|v| v.as_str()) == Some(INSTRUCTIONS_SOURCE_KIND)
        ),
        Message::Other(_) => false,
    }
}

/// Whether two messages share the instruction payload (dsh
/// `sameContextPayload`: deep-equal content and source; the id is not
/// part of the identity).
pub(super) fn same_instruction_payload(left: &Message, right: &Message) -> bool {
    match (instruction_view(left), instruction_view(right)) {
        (Some(left), Some(right)) => left == right,
        _ => false,
    }
}

/// The pending workspace-instruction messages of the next-step queue, in
/// order (dsh `agent.inbox.nextStep.filter(isAgentInstructionsMessage)`).
pub(super) fn pending_instructions(inbox: &LoopInbox) -> Vec<Message> {
    inbox
        .next_step()
        .iter()
        .filter(|message| is_agent_instructions_message(message))
        .cloned()
        .collect()
}

/// One pending instruction message's id (every inbox message carries a
/// readable identity by the splice contract).
pub(super) fn instruction_id(message: &Message) -> &MessageId {
    crate::inbox::message_id(message)
        .expect("an inbox-resident message carries a readable id by the splice contract")
}

/// The wire `role` tag of one message, when the shape carries one.
pub(super) fn message_role(message: &Message) -> Option<&'static str> {
    match message {
        Message::Known(known) => Some(known.role_name()),
        Message::Other(_) => None,
    }
}

/// The path one successful fs-tool execution touched, when its arguments
/// carry one (dsh `filePathFromExecution`: read/write/edit only, a
/// trimmed non-empty string `file_path`).
pub(super) fn touched_path(exec: &ToolExecution) -> Option<String> {
    if !FILE_TOUCH_TOOLS.contains(&exec.name.as_str()) {
        return None;
    }
    let path = exec.arguments.get("file_path")?.as_str()?.trim();
    (!path.is_empty()).then(|| path.to_owned())
}

/// Builds one assistant message from assembled blocks (dsh
/// `createAssistantMessage`): the source carries the producing route and
/// the replay envelope when one survived assembly.
pub(super) fn assistant_message(
    id: MessageId,
    content: Vec<ContentBlock>,
    provider: &str,
    model: &str,
    live: &AssistantStreamAttempt,
) -> Result<Message, DriverError> {
    let replay_state = live
        .replay_state()
        .map_err(|error| DriverError::Text(error.to_string()))?;
    Ok(Message::Known(Box::new(KnownMessage::Assistant {
        id,
        content,
        source: MessageSource::Known(KnownMessageSource::Model {
            provider: provider.to_owned(),
            model: model.to_owned(),
            replay_state: replay_state
                .map(serde_json::to_value)
                .transpose()
                .map_err(|error| DriverError::Text(error.to_string()))?,
            extra: RawObject::new(),
        }),
        extra: RawObject::new(),
    })))
}

/// Builds one developer message for the tool-registry source (dsh
/// `createDeveloperMessage`).
pub(super) fn developer_message(id: MessageId, content: Vec<ContentBlock>) -> Message {
    let mut source = RawObject::new();
    source.insert("kind".to_owned(), serde_json::json!("tool-registry"));
    Message::Known(Box::new(KnownMessage::Developer {
        id,
        content,
        source: MessageSource::Other(source),
        extra: RawObject::new(),
    }))
}

/// Returns a copy of one pending message with its content replaced (the
/// dsh `agent.inbox.replace` edit arm: identity and source survive, only
/// the blocks change).
pub(super) fn rewrite_content(message: &Message, content: &[ContentBlock]) -> Message {
    let Message::Known(known) = message else {
        return message.clone();
    };
    let replaced = match known.as_ref() {
        KnownMessage::User {
            id, source, extra, ..
        } => KnownMessage::User {
            id: id.clone(),
            content: content.to_vec(),
            source: source.clone(),
            extra: extra.clone(),
        },
        KnownMessage::System {
            id, source, extra, ..
        } => KnownMessage::System {
            id: id.clone(),
            content: content.to_vec(),
            source: source.clone(),
            extra: extra.clone(),
        },
        KnownMessage::Developer {
            id, source, extra, ..
        } => KnownMessage::Developer {
            id: id.clone(),
            content: content.to_vec(),
            source: source.clone(),
            extra: extra.clone(),
        },
        // A queued assistant or tool message is not an editable prompt; keep
        // it verbatim (the shell gates edits to text-only queue occurrences).
        KnownMessage::Assistant { .. } | KnownMessage::Tool { .. } => return message.clone(),
    };
    Message::Known(Box::new(replaced))
}

/// Builds one tool-role result message (dsh `createToolResultMessage`).
pub(super) fn tool_result_message(
    id: MessageId,
    call: &PlannedCall,
    result: &ToolExecutionResult,
) -> Message {
    Message::Known(Box::new(KnownMessage::Tool {
        id,
        content: result.content.clone(),
        source: MessageSource::Known(KnownMessageSource::Tool {
            call_id: call.id.clone(),
            extra: RawObject::new(),
        }),
        tool_call_id: call.id.clone(),
        is_error: Some(result.is_error),
        extra: RawObject::new(),
    }))
}

/// One tool-call block view extracted from assembled assistant content.
pub(super) struct ToolCallView {
    pub(super) id: ToolCallId,
    pub(super) name: String,
    pub(super) raw_arguments: String,
}

pub(super) fn tool_call_views(message: &Message) -> Vec<ToolCallView> {
    let Message::Known(known) = message else {
        return Vec::new();
    };
    known
        .content()
        .iter()
        .filter_map(|block| match block {
            ContentBlock::Known(KnownContentBlock::ToolCall {
                id,
                name,
                arguments,
            }) => Some(ToolCallView {
                id: id.clone(),
                name: name.clone(),
                raw_arguments: arguments.clone(),
            }),
            _ => None,
        })
        .collect()
}

/// The narrow state view the instruction fold operates on.
///
/// The fold owns no driver fields: the loop engine lends only the inbox,
/// runtime-context projection, message-id source, touched-path buffer, and
/// session read face it needs.
pub(super) struct InstructionFlow<'a> {
    inbox: &'a mut LoopInbox,
    runtime_context: &'a RuntimeContextProjection,
    next_id: &'a dyn Fn() -> MessageId,
    touched_paths: &'a mut Vec<String>,
    reads: &'a mut dyn SessionReads,
}

impl<'a> InstructionFlow<'a> {
    pub(super) fn new(
        inbox: &'a mut LoopInbox,
        runtime_context: &'a RuntimeContextProjection,
        next_id: &'a dyn Fn() -> MessageId,
        touched_paths: &'a mut Vec<String>,
        reads: &'a mut dyn SessionReads,
    ) -> Self {
        Self {
            inbox,
            runtime_context,
            next_id,
            touched_paths,
            reads,
        }
    }

    /// Decodes a short-circuited `agent/pre-step` chain value (the dsh
    /// Inserts the runtime-context snapshot where dsh's innermost tail puts
    /// it when a kernel listener short-circuited the chain.
    ///
    /// The in-process `waterfall_pre_step` tail runs only on the identity
    /// continuation (`reply == bytes`). A short-circuiting dylib listener
    /// receives the batch, appends its own messages, and settles the
    /// decision; the tail never ran, so the snapshot is missing from the
    /// decision. `admit_step_inputs` would then commit it after the whole
    /// batch, which reverses dsh's order (`[...claimed, context,
    /// append...]`) because dsh's prepended listener appends to a batch
    /// whose tail already carries the snapshot.
    ///
    /// The claimed prefix is the batch the listener received; every
    /// message past it is a post-context append (a reading, a skill, an
    /// instructions fold), so the snapshot lands between them.
    pub(super) fn insert_runtime_context_after_batch(
        &self,
        decision: PreStepDecision,
        claimed: &[Message],
        joined_sections: &str,
        context_sections: &[fr_wire::message::ContextSnapshotSection],
    ) -> PreStepDecision {
        let PreStepDecision::Enter {
            mut messages,
            starts_request_series,
        } = decision
        else {
            return decision;
        };
        // The identity-continuation chain is the only other route into this
        // arm, and it already ran the tail, so an existing snapshot takes no
        // second insertion.
        if messages.iter().any(is_runtime_context_message) {
            return PreStepDecision::Enter {
                messages,
                starts_request_series,
            };
        }
        let Some(context) = self
            .runtime_context
            .project(joined_sections, context_sections, || (self.next_id)())
        else {
            return PreStepDecision::Enter {
                messages,
                starts_request_series,
            };
        };
        // A listener append follows the batch it received; a listener may
        // also prepend context before the claimed batch (the hooks
        // SessionStart carrier). Locate the claimed slice so the snapshot
        // lands after the batch in both shapes.
        let split = split_after_claimed_batch(&messages, claimed);
        messages.insert(split, context);
        PreStepDecision::Enter {
            messages,
            starts_request_series,
        }
    }
    /// The workspace-instructions pre-step fold (dsh the
    /// `agent/pre-step` listener, agent-instructions/src/index.ts:334-360):
    /// compose against the claimed batch and the pending projection, then
    /// either keep the context pending (reject or an empty first entry) or
    /// settle it — removed from the inbox, and folded right after the
    /// claimed batch so the direct prompt precedes it and the
    /// driver-appended runtime context follows it.
    pub(super) fn instructions_fold(
        &mut self,
        bridge: &mut dyn InstructionsBridge,
        claimed: &[Message],
        decision: PreStepDecision,
        step: u64,
    ) -> Result<PreStepDecision, DriverError> {
        let pending = pending_instructions(self.inbox);
        let surface: Vec<Message> = self
            .reads
            .derive_messages()
            .map_err(DriverError::Session)?
            .into_iter()
            .filter(|message| message_role(message).is_some_and(|role| role == "user"))
            .collect();
        let touched = std::mem::take(&mut *self.touched_paths);
        let desired = bridge
            .compose(self.next_id, claimed, &pending, &touched, &surface)
            .map_err(DriverError::Prompt)?;
        let keep_pending = matches!(decision, PreStepDecision::Reject)
            || (matches!(
                decision,
                PreStepDecision::Enter { ref messages, .. } if messages.is_empty()
            ) && step == 1);
        if keep_pending {
            self.sync_instructions(claimed, &surface, desired)?;
            return Ok(decision);
        }
        for message in &pending {
            // dsh removes by id without checking the result; a miss means
            // the batch mutated concurrently, which the single-threaded
            // loop never does.
            self.inbox
                .remove(instruction_id(message))
                .map_err(DriverError::Inbox)?;
        }
        let PreStepDecision::Enter {
            mut messages,
            starts_request_series,
        } = decision
        else {
            return Ok(decision);
        };
        let Some(desired) = desired else {
            return Ok(PreStepDecision::Enter {
                messages,
                starts_request_series,
            });
        };
        if messages
            .iter()
            .any(|message| same_instruction_payload(message, &desired))
        {
            return Ok(PreStepDecision::Enter {
                messages,
                starts_request_series,
            });
        }
        let claimed_ids: Vec<&MessageId> = claimed
            .iter()
            .filter_map(crate::inbox::message_id)
            .collect();
        let insert_at = messages
            .iter()
            .rposition(|message| {
                crate::inbox::message_id(message).is_some_and(|id| claimed_ids.contains(&id))
            })
            .map_or(0, |index| index + 1);
        messages.insert(insert_at, desired);
        Ok(PreStepDecision::Enter {
            messages,
            starts_request_series,
        })
    }
    /// Settles the pending instruction projection against one composed
    /// desired message (dsh `syncInbox`, agent-instructions/src/index.ts:246-271):
    /// already-supplied or no-longer-due contexts clear the pending
    /// entries, a still-due one keeps a reusable twin and otherwise
    /// replaces the first pending entry in place.
    pub(super) fn sync_instructions(
        &mut self,
        claimed: &[Message],
        surface: &[Message],
        desired: Option<Message>,
    ) -> Result<(), DriverError> {
        let pending = pending_instructions(self.inbox);
        let already_supplied = desired.as_ref().is_some_and(|desired| {
            claimed
                .iter()
                .chain(surface)
                .any(|message| same_instruction_payload(message, desired))
        });
        let Some(desired) = desired else {
            for message in &pending {
                self.inbox
                    .remove(instruction_id(message))
                    .map_err(DriverError::Inbox)?;
            }
            return Ok(());
        };
        if already_supplied {
            for message in &pending {
                self.inbox
                    .remove(instruction_id(message))
                    .map_err(DriverError::Inbox)?;
            }
            return Ok(());
        }
        let reusable = pending
            .iter()
            .find(|message| same_instruction_payload(message, &desired));
        if let Some(kept) = reusable {
            for message in &pending {
                if !std::ptr::eq(message, kept) {
                    self.inbox
                        .remove(instruction_id(message))
                        .map_err(DriverError::Inbox)?;
                }
            }
        } else {
            match pending.first() {
                None => self
                    .inbox
                    .prepend(InboxTarget::NextStep, desired)
                    .map_err(DriverError::Inbox)?,
                Some(replaced) => {
                    self.inbox
                        .replace(instruction_id(replaced), desired)
                        .map_err(DriverError::Inbox)?;
                }
            }
            for message in pending.iter().skip(1) {
                self.inbox
                    .remove(instruction_id(message))
                    .map_err(DriverError::Inbox)?;
            }
        }
        Ok(())
    }
}

/// Whether the assembled tool schemas differ from the logged request
/// header's (dsh `toolsChanged`, agent.ts:294: the canonical header
/// with the assembled tools fails `headerEquals` against the logged
/// baseline — the schema compare is the order-sensitive wire JSON).
///
/// # Errors
///
/// Returns the request-header read failure.
pub(super) fn tools_changed(baseline: Option<&EpochHeader>, tools: &[ToolSchema]) -> bool {
    let Some(baseline) = baseline else {
        return false;
    };
    !fr_session::session::header_tools_equal(baseline.tools.as_deref(), tools)
}
