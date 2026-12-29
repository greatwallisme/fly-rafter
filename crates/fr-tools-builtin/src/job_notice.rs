// Rust guideline compliant 2026-12-29
//! The job completion-notice machine (dsh `tool-jobs` `apply`'s notice
//! half): the completion notice text ladder, the inline-output read and
//! pending-notice ledger, and the delivery worker.
//!
//! dsh builds the notice and takes the consuming read synchronously in the
//! `jobs.events` subscriber. The fr carrier keeps the kernel `job/settled`
//! fast path require-free (the AGENT-LOOP spec invariant), so the notice
//! worker thread takes the read and builds the notice before delivering
//! it. The pending ledger lets `job_output` withdraw a still-pending notice
//! and prepend the read it held.

use std::collections::HashMap;
use std::collections::HashSet;
use std::sync::Arc;
use std::sync::Mutex;
use std::sync::mpsc;

use serde_json::Value;
use serde_json::json;

use crate::job_tools::{
    CompletionDelivery, bound_context_summary, byte_cap, fit_completion_notice_parts, public_job,
    read_body, status_line,
};
use crate::plugin_shell::HostLink;

/// One queued delivery: the owner session and the settled job projection
/// (the on-event fast path builds the task; the worker takes the read and
/// builds the notice).
#[derive(Debug)]
pub struct NoticeTask {
    /// The owning session id (dsh `event.job.owner`).
    pub session_id: String,
    /// The settled job projection (`JobView` JSON).
    pub job: Value,
}

/// One completion notice not yet logged (dsh `PendingNotice`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PendingNotice {
    /// The owning session id.
    pub owner: String,
    /// The notice message id (matched against the logged `user/message`).
    pub message_id: String,
    /// Whether the notice carried the held read inline.
    pub inline: bool,
    /// The consuming read taken at settlement, absent when the read stayed
    /// in the registry.
    pub held: Option<String>,
}

/// The finalize listeners' pairing stash: keyed by (endpoint
/// method, token) so the two job listeners never collide on one
/// token sequence.
type FinalizeParksMap = HashMap<(u32, u64), (Value, Value)>;

/// The shared notice-machine state.
///
/// Holds the model-requested kill ledger, the per-owner wake budgets,
/// the pending-notice ledger, and the delivery queue's sender (dsh
/// `killedByModel` + `spentWakes` + `pending` + the
/// `owner.followup/inject` calls).
pub struct NoticeState {
    killed_by_model: Mutex<HashSet<String>>,
    spent_wakes: Mutex<HashMap<String, usize>>,
    pending: Mutex<HashMap<String, PendingNotice>>,
    /// The finalize listeners' CPS pairing stash (the enter leg parks
    /// the call and result; the exit leg consumes them — the spill
    /// judgment; the job listeners own a separate table so fabric token
    /// namespaces never collide).
    finalizes: Mutex<FinalizeParksMap>,
    delivery: CompletionDelivery,
    wake_budget: Option<usize>,
    inline_bytes: usize,
    /// `None` once the queue is closed (teardown): the shared-arc worker
    /// must observe closure and exit, or its own arc keeps the sender alive
    /// and `recv` parks forever against the teardown join (the 2026-11-04
    /// in-process shutdown hang).
    tasks: Mutex<Option<mpsc::Sender<NoticeTask>>>,
}

impl std::fmt::Debug for NoticeState {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("NoticeState")
            .field("delivery", &self.delivery)
            .field("wake_budget", &self.wake_budget)
            .field("inline_bytes", &self.inline_bytes)
            .finish_non_exhaustive()
    }
}

impl NoticeState {
    /// Assembles the state over the delivery queue's sender and the
    /// resolved config (the baked M1 composition passes the dsh
    /// defaults).
    #[must_use]
    pub fn new(
        tasks: mpsc::Sender<NoticeTask>,
        delivery: CompletionDelivery,
        wake_budget: Option<usize>,
        inline_bytes: usize,
    ) -> Self {
        Self {
            killed_by_model: Mutex::new(HashSet::new()),
            spent_wakes: Mutex::new(HashMap::new()),
            pending: Mutex::new(HashMap::new()),
            finalizes: Mutex::new(HashMap::new()),
            delivery,
            wake_budget,
            inline_bytes,
            tasks: Mutex::new(Some(tasks)),
        }
    }

    /// The delivery word (the wire pin arms read it).
    #[must_use]
    pub const fn delivery(&self) -> CompletionDelivery {
        self.delivery
    }

    /// The wake budget (the pin arms read it).
    #[must_use]
    pub const fn wake_budget(&self) -> Option<usize> {
        self.wake_budget
    }

    /// The configured inline-notice byte bound (dsh `inlineOutputBytes`).
    #[must_use]
    pub const fn inline_bytes(&self) -> usize {
        self.inline_bytes
    }

    /// The finalize listeners' pairing stash.
    #[must_use]
    pub const fn finalizes(&self) -> &Mutex<FinalizeParksMap> {
        &self.finalizes
    }

    /// Records a model-requested kill BEFORE the kill require lands (the
    /// cross-plugin race correction: the queued settled event may
    /// dispatch before the `job_kill` body resumes, and the dsh
    /// single-threaded add-after-kill cannot be replicated — the
    /// observable contract, no settlement notice for a model-requested
    /// kill, holds either way).
    pub fn record_model_kill(&self, id: &str) {
        self.killed_by_model
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .insert(id.to_owned());
    }

    /// Withdraws a speculative kill record (the kill answered
    /// `already-finished` or failed; the dsh set never held the id).
    pub fn withdraw_model_kill(&self, id: &str) {
        self.killed_by_model
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .remove(id);
    }

    /// Consumes one settled event's delivery judgment (dsh
    /// `killedByModel.delete(event.job.id) || event.awaited` — the
    /// delete reports whether the model itself requested this kill).
    #[must_use]
    pub fn consumes_model_kill(&self, id: &str) -> bool {
        self.killed_by_model
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .remove(id)
    }

    /// Resets one owner's wake budget after human input (dsh
    /// `agent/inbox/claimed` with `source.kind === 'user'`; a no-op
    /// while no budget is configured — the dsh listener would not even
    /// register).
    pub fn reset_wake_budget(&self, session_id: &str) {
        if self.wake_budget.is_none() {
            return;
        }
        self.spent_wakes
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .remove(session_id);
    }

    /// Records one pending notice (dsh `pending.set(event.job.id, …)`).
    pub fn record_pending(&self, id: &str, notice: PendingNotice) {
        self.pending
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .insert(id.to_owned(), notice);
    }

    /// Takes one pending notice (`job_output`'s withdrawal).
    #[must_use]
    pub fn take_pending(&self, id: &str) -> Option<PendingNotice> {
        self.pending
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .remove(id)
    }

    /// Resolves the pending notice when its message is logged: an inline
    /// notice (or one with no held read) is dropped; a held-only notice
    /// stays for `job_output` (dsh the `session/event` listener).
    pub fn resolve_logged_notice(&self, owner: &str, message_id: &str) {
        let mut pending = self
            .pending
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        pending.retain(|_id, notice| {
            if notice.owner != owner || notice.message_id != message_id {
                return true;
            }
            !(notice.inline || notice.held.is_none())
        });
    }

    /// Enqueues one notice task; a closed queue contains (the machine's
    /// listener-throw shape: delivery is best-effort, never blocking).
    pub fn enqueue(&self, task: NoticeTask) {
        let queue = self
            .tasks
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let _ignored = queue.as_ref().map_or(Ok(()), |sender| sender.send(task));
    }

    /// Closes the queue: every shared-arc sender copy goes `None`, so the
    /// worker's `recv` returns and the teardown join converges even though
    /// the worker itself still holds an arc of this state.
    pub fn close_tasks(&self) {
        if let Ok(mut slot) = self.tasks.lock() {
            *slot = None;
        }
    }

    /// Delivers one task per the resolved config (dsh `wakeup` &&
    /// `owner.status === 'idle'` → budget-checked followup; anything
    /// else injects). The `deliver` closure is the worker's require leg.
    pub fn deliver(
        &self,
        session_id: &str,
        message: &Value,
        deliver_followup: impl FnOnce(&str, &Value) -> bool,
        deliver_inject: impl FnOnce(&str, &Value) -> bool,
    ) {
        let idle = self.delivery == CompletionDelivery::Wakeup;
        if idle {
            let within_budget = self.wake_budget.is_none_or(|budget| {
                let mut wakes = self
                    .spent_wakes
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner);
                let spent = wakes.get(session_id).copied().unwrap_or(0);
                if spent < budget {
                    wakes.insert(session_id.to_owned(), spent + 1);
                    true
                } else {
                    false
                }
            });
            if within_budget && deliver_followup(session_id, message) {
                return;
            }
        }
        let _ignored = deliver_inject(session_id, message);
    }
}

/// The job's notice detail line (dsh `noticeDetail`).
///
/// The first non-empty label line, bounded like every notice summary.
#[must_use]
pub fn notice_detail(job: &Value) -> String {
    let text = job
        .get("label")
        .and_then(Value::as_str)
        .unwrap_or("")
        .trim_start();
    let label = text.find('\n').map_or_else(
        || text.to_owned(),
        |index| format!("{}\u{2026}", &text[..index]),
    );
    let label = bound_context_summary(&label);
    format!(
        " ({}: {}) finished {}",
        job.get("kind").and_then(Value::as_str).unwrap_or(""),
        label,
        status_line(&public_job(job))
    )
}

/// The one-line account of a settled job for the `notice` form's
/// collapsed row (dsh `completionSummary`), bounded like every notice
/// summary.
#[must_use]
pub fn completion_summary(job: &Value) -> String {
    let line = format!(
        "{} {} {}",
        job.get("kind").and_then(Value::as_str).unwrap_or(""),
        job.get("label").and_then(Value::as_str).unwrap_or(""),
        status_line(&public_job(job))
    );
    bound_context_summary(&line)
}

/// Builds the settlement notice text through the truncation ladder (dsh
/// `fitCompletionNotice`).
///
/// The rungs: the complete line, the truncated-fixed form, the compact
/// prefix, the listing pointer, then the retained head of `job_list`.
#[must_use]
pub fn fit_completion_notice(job: &Value) -> String {
    fit_completion_notice_parts(job, &notice_detail(job))
}

/// The notice that carries the job's output and final result, when the
/// complete text fits both `max_bytes` and the producer's cap (dsh
/// `inlineCompletionNotice`).
#[must_use]
pub fn inline_completion_notice(job: &Value, output: &str, max_bytes: usize) -> Option<String> {
    let id = job.get("id").and_then(Value::as_str).unwrap_or("");
    let head = format!("background job {id}{}", notice_detail(job));
    let text = if output.is_empty() {
        format!("{head}. No new output.")
    } else {
        let trimmed = output.strip_suffix('\n').unwrap_or(output);
        format!("{head}. Output:\n{trimmed}")
    };
    let bytes = text.len();
    let limit = job
        .get("output_limit_bytes")
        .and_then(Value::as_f64)
        .map(byte_cap);
    (bytes <= max_bytes && limit.is_none_or(|limit| bytes <= limit)).then_some(text)
}

/// Builds one notice message over its text (the dsh `createUserMessage`
/// shape: one text block, the `tool-jobs` source with the `notice` form
/// and the bounded summary, and a fresh UUID v4 identity).
#[must_use]
pub fn notice_message_with_text(job: &Value, text: &str) -> Value {
    json!({
        "role": "user",
        "id": uuid::Uuid::new_v4().to_string(),
        "content": [{ "type": "text", "text": text }],
        "source": {
            "kind": "tool-jobs",
            "form": "notice",
            "summary": completion_summary(job),
        },
    })
}

/// Builds the settlement notice message (the non-inline default).
#[must_use]
pub fn notice_message(job: &Value) -> Value {
    notice_message_with_text(job, &fit_completion_notice(job))
}

/// Reads the job's consuming read at settlement (the dsh `jobs.read` leg
/// of `deliverSettlement`).
fn read_job_body(link: &HostLink, id: &str, caller: &str) -> Option<String> {
    let payload = serde_json::to_vec(&json!({ "id": id, "caller": caller })).ok()?;
    let reply = link
        .require(
            fr_wire::services::jobs::SERVICE_NAME,
            fr_wire::services::jobs::METHOD_READ,
            &payload,
        )
        .ok()?;
    let read: Value = serde_json::from_slice(&reply).ok()?;
    Some(read_body(&read).0)
}

/// Builds one settlement notice and records its pending ledger entry.
fn build_notice(state: &NoticeState, link: &HostLink, task: &NoticeTask) -> Value {
    let job = &task.job;
    let id = job.get("id").and_then(Value::as_str).unwrap_or("");
    let owner = job
        .get("owner")
        .and_then(Value::as_str)
        .unwrap_or(task.session_id.as_str());
    let total = job
        .pointer("/output/total")
        .and_then(Value::as_u64)
        .unwrap_or(0);
    let inline_limit = u64::try_from(state.inline_bytes).unwrap_or(u64::MAX);
    let held = (state.inline_bytes > 0 && total <= inline_limit)
        .then(|| read_job_body(link, id, owner))
        .flatten();
    let inline = held
        .as_deref()
        .and_then(|output| inline_completion_notice(job, output, state.inline_bytes));
    let text = inline.clone().unwrap_or_else(|| fit_completion_notice(job));
    let message = notice_message_with_text(job, &text);
    let message_id = message
        .get("id")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_owned();
    state.record_pending(
        id,
        PendingNotice {
            owner: owner.to_owned(),
            message_id,
            inline: inline.is_some(),
            held,
        },
    );
    message
}

/// Spawns the notice worker over one receiver (the plugin-owned
/// thread: an empty require stack, joined before teardown — the
/// fr-shell pump discipline).
///
/// Every require failure contains: a grant-less composition or a dead
/// session skips the delivery fail-closed (the 16a watcher judgment; no
/// logger seam exists in M1).
pub fn spawn_notice_worker(
    state: Arc<NoticeState>,
    tasks: mpsc::Receiver<NoticeTask>,
    link: HostLink,
) -> std::thread::JoinHandle<()> {
    std::thread::spawn(move || {
        while let Ok(task) = tasks.recv() {
            deliver_task(&state, &link, &task);
        }
    })
}

/// Delivers one task: build the notice (taking the consuming read when it
/// fits), then query the owner status and deliver per the config.
fn deliver_task(state: &NoticeState, link: &HostLink, task: &NoticeTask) {
    let message = build_notice(state, link, task);
    let status = read_agent_status(link, &task.session_id);
    state.deliver(
        &task.session_id,
        &message,
        // The followup leg: only reached on the wakeup arm.
        |session, message| {
            status.as_deref() == Some("idle")
                && send_agent_message(
                    link,
                    fr_wire::services::agent::METHOD_FOLLOWUP,
                    session,
                    message,
                )
        },
        // The inject leg: busy owners, quiet delivery, and exhausted
        // budgets.
        |session, message| {
            send_agent_message(
                link,
                fr_wire::services::agent::METHOD_INJECT,
                session,
                message,
            )
        },
    );
}

/// Queries one session's loop status (the `'agent'` 6 selector); `None`
/// contains the transport failure or the dead-session shape.
fn read_agent_status(link: &HostLink, session_id: &str) -> Option<String> {
    let payload = serde_json::to_vec(&json!({ "sessionId": session_id })).ok()?;
    let reply = link
        .require(
            fr_wire::services::agent::SERVICE_NAME,
            fr_wire::services::agent::METHOD_STATUS,
            &payload,
        )
        .ok()?;
    let parsed: Value = serde_json::from_slice(&reply).ok()?;
    parsed
        .get("status")
        .and_then(Value::as_str)
        .map(str::to_owned)
}

/// Sends one message through the `'agent'` service (2 inject / 3
/// followup); `false` contains the failure.
fn send_agent_message(link: &HostLink, method: u32, session_id: &str, message: &Value) -> bool {
    let Ok(payload) = serde_json::to_vec(&json!({
        "sessionId": session_id,
        "message": message,
    })) else {
        return false;
    };
    link.require(fr_wire::services::agent::SERVICE_NAME, method, &payload)
        .is_ok()
}

/// Withdraws a pending notice for `job_id` and prepends its held read to
/// the `job_output` result body (dsh the `job_output` execute tail).
pub fn consume_pending_notice(
    notices: &NoticeState,
    link: Option<&HostLink>,
    arguments: &Value,
    value: &mut Value,
) {
    let Some(id) = arguments.get("job_id").and_then(Value::as_str) else {
        return;
    };
    let Some(notice) = notices.take_pending(id) else {
        return;
    };
    if let Some(link) = link {
        let payload = json!({
            "sessionId": notice.owner,
            "itemId": notice.message_id,
            "action": { "kind": "remove" },
        });
        if let Ok(bytes) = serde_json::to_vec(&payload) {
            let _ignored = link.require(
                fr_wire::services::agent::SERVICE_NAME,
                fr_wire::services::agent::METHOD_INBOX_MUTATE,
                &bytes,
            );
        }
    }
    if let Some(held) = notice.held {
        let text = value.get("text").and_then(Value::as_str).unwrap_or("");
        value["text"] = json!(format!("{held}{text}"));
    }
}

#[cfg(test)]
mod tests;
