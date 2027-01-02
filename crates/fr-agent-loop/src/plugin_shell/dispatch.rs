use super::{
    CancelRequest, EVENT_CHUNK_READY, EVENT_TOOLS_SETTLED, InboundCommand, InboxMutateAction,
    InboxMutateRequest, METHOD_CANCEL, METHOD_DESCRIBE, METHOD_FOLLOWUP, METHOD_INBOX_CLEAR,
    METHOD_INBOX_MUTATE, METHOD_INBOX_PREPEND, METHOD_INJECT, METHOD_MAINTENANCE_BEGIN,
    METHOD_MAINTENANCE_END, METHOD_MAINTENANCE_POLL, METHOD_PROMPT_VARIABLE_MODEL,
    METHOD_PROMPT_VARIABLE_PROVIDER, METHOD_SEND, METHOD_SET_OPTIONS, METHOD_STATUS, METHOD_STEER,
    MessageRequest, PLUGIN_NAME, PrependRequest, SERVICE_NAME, SendRequest, SessionMap,
    SessionRequest, SetOptionsRequest, StatusRequest, WindowRequest, session_mailbox,
};
use crate::driver::AgentOptions;
use crate::inbox::InboxTarget;
use dougong_abi::ABI_VERSION;
use serde::Deserialize;

pub(super) fn parse<T: serde::de::DeserializeOwned>(
    payload: &[u8],
    entry: &str,
) -> Result<T, String> {
    serde_json::from_slice(payload).map_err(|error| format!("{entry} payload is invalid: {error}"))
}

/// Queues one follow-up input and its admitted selection pin (the M3
/// ACP follow-up selection carrier).
pub(super) fn enqueue_followup(sessions: &SessionMap, request: &MessageRequest) {
    // The queue-turn claim (the dsh whenIdle contract, scoped to the
    // followup face — the settlement notice's delivery carrier): a
    // followup is a MUST-RUN turn, so the published status flips to
    // Running before the enqueue returns and the headless runner's
    // synchronous completion fence can never read Idle over the queued
    // turn's drain window (the acp_delegate closing-message flake).
    // Steering/inject keep their semantics; maintenance admission only
    // sees the claim from a genuinely queued user turn.
    let mailbox = session_mailbox(sessions, &request.session_id);
    if let Some(selection) = &request.selection
        && let Some(id) = crate::inbox::message_id(&request.message)
    {
        mailbox.queue_selection(
            id.as_str(),
            AgentOptions {
                provider: selection.provider.clone(),
                model: selection.model.clone(),
                reasoning_effort: selection.reasoning_effort.clone(),
                max_tokens: None,
            },
        );
    }
    mailbox.enqueue(InboundCommand::Input {
        target: InboxTarget::NextTurn,
        message: request.message.clone(),
        wakeup: true,
    });
}

/// Builds the `status` reply for one session.
///
/// The `status` word is the dsh `Agent.status` phase read: `running` only
/// while a driver owns the turn cycle (undrained inbound commands that
/// have not woken a driver yet also read as `running`, matching dsh's
/// synchronous wake). A parked inbox — input kept after a `keepInbox`
/// cancel for a later wake — does not make an idle agent run.
///
/// `scheduled` is the additive whenIdle-fence fact: an undrained command
/// or a spliced inbox item awaiting claim holds the headless completion
/// check on the settlement-notice closing-message race (the driver's
/// status flip and the query can otherwise interleave). `cancelPending`
/// is the additive read the compaction abort probe polls.
pub(super) fn status_reply(sessions: &SessionMap, payload: &[u8]) -> Result<Vec<u8>, String> {
    let request: StatusRequest = parse(payload, "status")?;
    let mailbox = session_mailbox(sessions, &request.session_id);
    let published = mailbox.status();
    // An undrained command (a followup/steer about to wake the driver)
    // matches dsh's synchronous wake status; once the driver converges
    // idle after a `keepInbox` cancel, the preserved inbox is parked and
    // the published phase word is the truth.
    let status = if mailbox.has_commands() {
        crate::phase::AgentStatus::Running
    } else {
        published
    };
    let route = mailbox.route();
    let mut reply = serde_json::json!({ "status": status });
    if mailbox.has_commands() || mailbox.pending_inbox() {
        reply["scheduled"] = serde_json::Value::Bool(true);
    }
    if mailbox.cancel_pending() {
        reply["cancelPending"] = serde_json::Value::Bool(true);
    }
    if let Some(route) = route {
        // Additive route fields (the 17f Q1 ruling): the dsh summarizer
        // reads `agent.options` as its third target fallback; `None` stays
        // absent (the dsh `undefined`).
        if let Some(provider) = route.provider {
            reply["provider"] = serde_json::Value::String(provider);
        }
        if let Some(model) = route.model {
            reply["model"] = serde_json::Value::String(model);
        }
    }
    // The configured output-token limit (dsh `agent.options.maxTokens`; the
    // subagent child-route inheritance reads it).
    if let Some(max_tokens) = mailbox.declared_options().max_tokens {
        reply["maxTokens"] = serde_json::Value::from(max_tokens);
    }
    Ok(serde_json::to_vec(&reply).unwrap_or_default())
}

/// Applies one live selection to a registered session (the M3 ACP
/// `SET_OPTIONS` arm); unknown sessions refuse without minting a mailbox.
/// An empty route half refuses by name: it would otherwise ride every
/// later request's seed and trip the loop's "has no provider/model"
/// diagnostic, which names neither the empty field nor the declared route.
pub(super) fn set_options(sessions: &SessionMap, payload: &[u8]) -> Result<Vec<u8>, String> {
    let request: SetOptionsRequest = parse(payload, "set-options")?;
    for (field, half) in [
        ("provider", &request.selection.provider),
        ("model", &request.selection.model),
    ] {
        if half.as_deref() == Some("") {
            return Err(format!("set-options: {field} must not be empty"));
        }
    }
    let mailbox = {
        sessions
            .sessions
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .get(&request.session_id)
            .cloned()
    };
    let Some(mailbox) = mailbox else {
        return Err(format!(
            "agent \"{}\" is not registered",
            request.session_id
        ));
    };
    mailbox.apply_selection(&request.selection);
    Ok(serde_json::to_vec(&serde_json::json!({})).unwrap_or_default())
}

/// Serves one agent-service method invocation locally: a pure
/// (JSON-in, JSON-out) function over the session map so the shell
/// surface stays testable.
///
/// The `call` entry reaches this through the routed dispatch face, which
/// first resolves the role and realm for session-scoped methods (the
/// 18e `fiber_realm` ruling).
///
/// # Errors
///
/// Returns the failure text the host surfaces as `STATUS_FAILED`.
///
/// # Panics
///
/// Panics if the session map lock is poisoned by a concurrent panic.
pub fn dispatch(method: u32, payload: &[u8], sessions: &SessionMap) -> Result<Vec<u8>, String> {
    match method {
        METHOD_SEND => {
            let request: SendRequest = parse(payload, "send")?;
            session_mailbox(sessions, &request.session_id).enqueue(InboundCommand::Input {
                target: request.target,
                message: request.message,
                wakeup: request.wakeup,
            });
        }
        METHOD_STEER => {
            let request: MessageRequest = parse(payload, "steer")?;
            session_mailbox(sessions, &request.session_id).enqueue(InboundCommand::Input {
                target: InboxTarget::NextStep,
                message: request.message,
                wakeup: true,
            });
        }
        METHOD_INJECT => {
            let request: MessageRequest = parse(payload, "inject")?;
            session_mailbox(sessions, &request.session_id).enqueue(InboundCommand::Input {
                target: InboxTarget::NextStep,
                message: request.message,
                wakeup: false,
            });
        }
        METHOD_FOLLOWUP => {
            let request: MessageRequest = parse(payload, "followup")?;
            enqueue_followup(sessions, &request);
        }
        METHOD_CANCEL => {
            let request: CancelRequest = parse(payload, "cancel")?;
            let mailbox = session_mailbox(sessions, &request.session_id);
            mailbox.mark_cancel_pending();
            mailbox.enqueue(InboundCommand::Cancel {
                cause: request.cause,
                keep_inbox: request.keep_inbox,
            });
        }
        METHOD_DESCRIBE => {
            return Ok(serde_json::to_vec(&serde_json::json!({
                "name": PLUGIN_NAME,
                "service": SERVICE_NAME,
                "injects": [
                    "llm", "tools", "system-prompt", "session-persistence",
                    "session-projections", "session-folds", "skills", "agentPresets"
                ],
                "abiVersion": ABI_VERSION,
            }))
            .unwrap_or_default());
        }
        METHOD_SET_OPTIONS => {
            return set_options(sessions, payload);
        }
        METHOD_STATUS => {
            return status_reply(sessions, payload);
        }
        METHOD_MAINTENANCE_BEGIN => {
            let request: SessionRequest = parse(payload, "maintenance-begin")?;
            let token = session_mailbox(sessions, &request.session_id)
                .maintenance_begin(&request.session_id)?;
            return Ok(
                serde_json::to_vec(&serde_json::json!({ "token": token })).unwrap_or_default()
            );
        }
        METHOD_MAINTENANCE_POLL => {
            let request: WindowRequest = parse(payload, "maintenance-poll")?;
            let aborted =
                session_mailbox(sessions, &request.session_id).maintenance_poll(&request.token)?;
            return Ok(
                serde_json::to_vec(&serde_json::json!({ "aborted": aborted })).unwrap_or_default(),
            );
        }
        METHOD_MAINTENANCE_END => {
            let request: WindowRequest = parse(payload, "maintenance-end")?;
            let mailbox = session_mailbox(sessions, &request.session_id);
            mailbox.maintenance_end(&request.token)?;
            mailbox.enqueue(InboundCommand::MaintenanceEnd);
        }
        METHOD_INBOX_MUTATE => return inbox_mutate(sessions, payload),
        METHOD_INBOX_CLEAR => {
            let request: SessionRequest = parse(payload, "inbox-clear")?;
            session_mailbox(sessions, &request.session_id).enqueue(InboundCommand::ClearInbox);
            return Ok(
                serde_json::to_vec(&serde_json::json!({ "cleared": true })).unwrap_or_default()
            );
        }
        METHOD_INBOX_PREPEND => {
            let request: PrependRequest = parse(payload, "inbox-prepend")?;
            session_mailbox(sessions, &request.session_id).enqueue(InboundCommand::PrependInput {
                target: InboxTarget::NextStep,
                message: request.message,
                wakeup: request.wakeup,
            });
        }
        METHOD_PROMPT_VARIABLE_PROVIDER => return prompt_variable(payload, true),
        METHOD_PROMPT_VARIABLE_MODEL => return prompt_variable(payload, false),
        _ => return Err(format!("unknown agent method {method}")),
    }
    Ok(serde_json::to_vec(&serde_json::json!({ "queued": true })).unwrap_or_default())
}

/// Mutates one still-pending inbox occurrence (the dsh
/// `agent.inbox.replace` / `remove` closure face): consult the folded
/// `inbox` projection to decide whether the id still pends (a stale id
/// answers `{accepted:false, found:false}` and enqueues nothing), then
/// hand the durable splice to the loop thread.
/// Serves one prompt-variable provider endpoint (dsh agent-loop init):
/// `context.modelSelection?.<field> ?? context.agent?.options.<field>`.
/// The reply is the JSON string or `null`.
fn prompt_variable(payload: &[u8], provider: bool) -> Result<Vec<u8>, String> {
    let context: serde_json::Value = parse(payload, "prompt-variable")?;
    let field = if provider { "provider" } else { "model" };
    let value = context
        .get("modelSelection")
        .and_then(|selection| selection.get(field))
        .and_then(serde_json::Value::as_str)
        .or_else(|| {
            context
                .get("agent")
                .and_then(|agent| agent.get(field))
                .and_then(serde_json::Value::as_str)
        });
    serde_json::to_vec(&value).map_err(|error| format!("prompt-variable reply encode: {error}"))
}

pub(super) fn inbox_mutate(sessions: &SessionMap, payload: &[u8]) -> Result<Vec<u8>, String> {
    let request: InboxMutateRequest = parse(payload, "inbox-mutate")?;
    let found = inbox_holds(sessions, &request.session_id, &request.item_id);
    if !found {
        return serde_json::to_vec(&serde_json::json!({ "accepted": false, "found": false }))
            .map_err(|error| format!("inbox-mutate reply encode: {error}"));
    }
    if request.action == InboxMutateAction::Steer {
        let in_next_turn =
            inbox_queue_holds(sessions, &request.session_id, &request.item_id, "next-turn");
        let running = session_mailbox(sessions, &request.session_id).status()
            == crate::phase::AgentStatus::Running;
        if !in_next_turn || !running {
            return serde_json::to_vec(&serde_json::json!({
                "accepted": false, "found": true, "steerUnavailable": true,
            }))
            .map_err(|error| format!("inbox-mutate reply encode: {error}"));
        }
    }
    let mailbox = session_mailbox(sessions, &request.session_id);
    mailbox.enqueue(InboundCommand::Mutate {
        item_id: request.item_id,
        action: request.action,
    });
    serde_json::to_vec(&serde_json::json!({ "accepted": true, "found": true }))
        .map_err(|error| format!("inbox-mutate reply encode: {error}"))
}

pub(super) fn inbox_queue_holds(
    sessions: &SessionMap,
    session_id: &str,
    item_id: &fr_wire::ids::MessageId,
    queue: &str,
) -> bool {
    let Ok(bytes) = serde_json::to_vec(&serde_json::json!({
        "id": session_id,
        "key": crate::inbox::PROJECTION_KEY,
    })) else {
        return false;
    };
    let Ok(reply) = sessions.outbound.require(
        fr_wire::services::session_projections::SERVICE_NAME,
        fr_wire::services::session_projections::METHOD_STATE_OF,
        &bytes,
    ) else {
        return false;
    };
    let Ok(document) = serde_json::from_slice::<serde_json::Value>(&reply) else {
        return false;
    };
    document
        .get("state")
        .and_then(|state| state.get(queue))
        .and_then(serde_json::Value::as_array)
        .is_some_and(|messages| {
            messages.iter().any(|message| {
                message.get("id").and_then(serde_json::Value::as_str) == Some(item_id.as_str())
            })
        })
}

/// Whether one message id still pends in the folded `inbox` projection.
///
/// The projection is the durable truth (it folds every committed splice),
/// so a mutation the caller retried after the occurrence was claimed or
/// removed answers `found:false` instead of enqueuing a no-op splice. A
/// projection read failure is treated as "not pending" (the caller's
/// `session/queue-item-not-found` is the safer answer than a silent
/// enqueue).
pub(super) fn inbox_holds(
    sessions: &SessionMap,
    session_id: &str,
    item_id: &fr_wire::ids::MessageId,
) -> bool {
    ["next-turn", "next-step"]
        .iter()
        .any(|queue| inbox_queue_holds(sessions, session_id, item_id, queue))
}

/// Handles one `llm/chunk-ready` notification (the on-event fast path:
/// no `require`, no blocking — PRD decision 46).
///
/// Raises the session's one-bit pending wake; the generation id
/// validates the wire shape but is never consumed — the loop pulls real
/// chunks from the provider's buffer.
///
/// # Errors
///
/// Returns the failure text for a malformed notification payload.
pub fn handle_chunk_ready(payload: &[u8], sessions: &SessionMap) -> Result<(), String> {
    #[derive(Deserialize)]
    #[serde(rename_all = "camelCase")]
    struct Notification {
        session_id: String,
        /// Pinned for wire-shape validation only (Q84-B2: the wake is a
        /// one-bit signal; the id is never consumed).
        #[expect(
            dead_code,
            reason = "wire-shape pin: the id validates the payload but is never consumed"
        )]
        generation_id: String,
    }
    let notification: Notification = serde_json::from_slice(payload)
        .map_err(|error| format!("{EVENT_CHUNK_READY} payload is invalid: {error}"))?;
    let Notification { session_id, .. } = notification;
    session_mailbox(sessions, &session_id).notify_chunks();
    Ok(())
}

/// Handles one `tools/settled` notification (the on-event fast path: no
/// `require`, no blocking — PRD decision 46).
///
/// Fans the one-bit pending wake out to every session mailbox: the
/// payload carries only the settling call's token — no session routing
/// — so each parked driver receives the wake and re-polls its own
/// settlement queue; a driver without pending settlements absorbs it
/// with one empty poll (Q84-B2: duplication and loss are harmless for a
/// one-bit wake).
///
/// # Errors
///
/// Returns the failure text for a malformed notification payload.
pub fn handle_tools_settled(payload: &[u8], sessions: &SessionMap) -> Result<(), String> {
    #[derive(Deserialize)]
    struct Notification {
        /// Pinned for wire-shape validation only (Q84-B2: the wake is a
        /// one-bit signal; the token routes nothing).
        #[expect(
            dead_code,
            reason = "wire-shape pin: the token validates the payload but routes nothing"
        )]
        token: u64,
    }
    let _notification: Notification = serde_json::from_slice(payload)
        .map_err(|error| format!("{EVENT_TOOLS_SETTLED} payload is invalid: {error}"))?;
    sessions.notify_tool_settled();
    Ok(())
}
