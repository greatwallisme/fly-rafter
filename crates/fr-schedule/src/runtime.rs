// Rust guideline compliant 2026-12-29
//! The delivery runtime (dsh `runtime.ts`).
//!
//! One plugin-owned timer thread over the stored Host tasks, the
//! per-drive delivery batching, delivery-target resolution (existing
//! Session, reserved `new_once`, per-delivery `new`), and execution-slot
//! tracking.

use std::collections::HashSet;
use std::sync::Arc;

use serde_json::{Value, json};
use uuid::Uuid;

use super::domain::{
    MAX_TIMER_DELAY_MS, ScheduleError, ScheduleLogError, ScheduleRecord, canonical_instant,
    decode_instant, format_schedule_local_time,
};
use super::occurrences::{
    DeliveryReceipt, append_delivery, render_recurring_reminder_batch_framing,
    render_reminder_framing_at, resolve_recurring_occurrence,
};
use super::service::{
    ScheduleDestination, ScheduleStoredCreate, ScheduleStoredTarget, ScheduleTask, Schedules,
    WorkspaceInfo,
};

/// The recompute signal the service mutations raise and the timer
/// thread waits on (dsh `requestDrive` + `setTimeout`).
#[derive(Debug, Default)]
pub struct RuntimeSignal {
    state: std::sync::Mutex<SignalState>,
    wake: std::sync::Condvar,
}

#[derive(Debug, Default)]
struct SignalState {
    requested: bool,
    deadline_changed: bool,
    shutdown: bool,
}

impl RuntimeSignal {
    /// Requests one recompute (dsh `requestDrive`).
    pub fn request(&self) {
        let mut state = self
            .state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        state.requested = true;
        state.deadline_changed = true;
        drop(state);
        self.wake.notify_all();
    }

    /// Re-arms the wait deadline (the drive's timer leg).
    fn rearm(&self) {
        let mut state = self
            .state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        state.deadline_changed = true;
        drop(state);
        self.wake.notify_all();
    }

    /// Requests the runtime thread's exit.
    pub fn shutdown(&self) {
        let mut state = self
            .state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        state.shutdown = true;
        drop(state);
        self.wake.notify_all();
    }

    /// Waits for the next obligation: a mutation request or deadline
    /// hit drives; a re-arm loop recomputes the nearest target first.
    fn wait(&self, deadline: Option<std::time::Instant>) -> Wait {
        let mut state = self
            .state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        loop {
            let requested = state.requested;
            let changed = state.deadline_changed;
            state.requested = false;
            state.deadline_changed = false;
            if state.shutdown {
                return Wait::Shutdown;
            }
            if requested {
                return Wait::Drive;
            }
            if changed {
                return Wait::Rearm;
            }
            match deadline {
                Some(deadline) => {
                    let timeout = deadline.saturating_duration_since(std::time::Instant::now());
                    let (guard, result) = self
                        .wake
                        .wait_timeout_while(state, timeout, |state| {
                            !(state.requested || state.deadline_changed || state.shutdown)
                        })
                        .unwrap_or_else(std::sync::PoisonError::into_inner);
                    state = guard;
                    if result.timed_out() {
                        return Wait::Drive;
                    }
                }
                None => {
                    state = self
                        .wake
                        .wait(state)
                        .unwrap_or_else(std::sync::PoisonError::into_inner);
                }
            }
        }
    }
}

/// The wait outcome (drive on a request or a passed deadline; re-arm on
/// a deadline change).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Wait {
    /// A mutation requested a recompute or the deadline passed.
    Drive,
    /// The nearest target changed; recompute the wait first.
    Rearm,
    /// The runtime thread's exit request.
    Shutdown,
}

/// Spawns the delivery runtime over the shared service and signal.
///
/// # Panics
///
/// Panics when the OS refuses the thread spawn.
pub fn spawn(schedules: Arc<Schedules>, signal: Arc<RuntimeSignal>) -> std::thread::JoinHandle<()> {
    std::thread::Builder::new()
        .name("fr-schedule".to_owned())
        .spawn(move || {
            let mut failed: HashSet<String> = HashSet::new();
            loop {
                let deadline = next_deadline(&schedules, &failed);
                match signal.wait(deadline) {
                    Wait::Shutdown => return,
                    Wait::Rearm => continue,
                    Wait::Drive => failed = drive(&schedules),
                }
                signal.rearm();
            }
        })
        .expect("the runtime thread spawns")
}

/// The nearest active target not failed in the last drive, clamped into
/// the timer range (dsh drive's timer leg).
fn next_deadline(schedules: &Schedules, failed: &HashSet<String>) -> Option<std::time::Instant> {
    let now = schedules.now_ms();
    let tasks = schedules.tasks().ok()?;
    let executing = schedules.executing_ids();
    let next = tasks
        .into_iter()
        .map(|(_, task)| task)
        .filter(|task| {
            task.status == "active"
                && !failed.contains(task.record.id())
                && !executing.iter().any(|id| id == task.record.id())
        })
        .filter_map(|task| {
            let target_ms = decode_instant(task.record.scheduled_at()).ok()?;
            let floor = schedules.next_admission_at(&task).unwrap_or(i64::MIN);
            Some(
                target_ms
                    .max(floor)
                    .saturating_sub(now)
                    .clamp(0, MAX_TIMER_DELAY_MS),
            )
        })
        .min()?;
    Some(std::time::Instant::now() + std::time::Duration::from_millis(u64::try_from(next).ok()?))
}

/// Runs one delivery pass (dsh `drive`): change notices, idle-slot
/// release, due tasks, recurring same-session batches, the acknowledged
/// splice, the durable commits, and the failed-task set.
fn drive(schedules: &Schedules) -> HashSet<String> {
    let _chain = schedules.lock_chain();
    schedules.release_idle_executions();
    schedules.process_notices();
    let mut failed: HashSet<String> = HashSet::new();
    let mut handled: HashSet<String> = HashSet::new();
    let scan_now = schedules.now_ms();
    let Ok(tasks) = schedules.tasks() else {
        return failed;
    };
    let executing = schedules.executing_ids();
    let due: Vec<ScheduleTask> = tasks
        .into_iter()
        .map(|(_, task)| task)
        .filter(|task| {
            task.status == "active"
                && !executing.iter().any(|id| id == task.record.id())
                && decode_instant(task.record.scheduled_at()).is_ok_and(|target| target <= scan_now)
        })
        .collect();
    for task in &due {
        if handled.contains(task.record.id()) {
            continue;
        }
        let batch_session = batch_session_of(task);
        let group: Vec<ScheduleTask> = batch_session.map_or_else(
            || vec![task.clone()],
            |session| {
                due.iter()
                    .filter(|candidate| batch_session_of(candidate) == Some(session))
                    .cloned()
                    .collect()
            },
        );
        for member in &group {
            handled.insert(member.record.id().to_owned());
        }
        for id in deliver_due(schedules, &group, batch_session.is_some()) {
            failed.insert(id);
        }
    }
    failed
}

/// The Session whose due recurring tasks share one message (dsh
/// `batchSessionOf`).
const fn batch_session_of(task: &ScheduleTask) -> Option<&str> {
    match &task.target {
        ScheduleStoredTarget::Session { session_id } if task.record.is_recurring() => {
            Some(session_id.as_str())
        }
        _ => None,
    }
}

/// One admitted delivery: the due task with its resolved occurrence.
struct Admitted {
    task: ScheduleTask,
    occurrence_at: String,
    next_scheduled_at: Option<String>,
}

/// Delivers one due group and commits its members (dsh `deliverDue`).
#[expect(
    clippy::too_many_lines,
    reason = "the delivery mirrors the dsh try/finally commit ordering one step per line; splitting it would hide the settle path"
)]
fn deliver_due(schedules: &Schedules, group: &[ScheduleTask], batch: bool) -> Vec<String> {
    let now = schedules.now_ms();
    let mut admitted: Vec<ScheduleTask> = Vec::new();
    for member in group {
        if schedules
            .next_admission_at(member)
            .is_some_and(|floor| floor > now)
            || recover_outstanding_execution(schedules, member)
        {
            continue;
        }
        admitted.push(member.clone());
    }
    let checked_at = schedules.now_ms();
    admitted.retain(|member| {
        decode_instant(member.record.scheduled_at()).is_ok_and(|target| target <= checked_at)
    });
    let Some(first) = admitted.first() else {
        return Vec::new();
    };
    let session_id = match resolve_delivery_target(schedules, first) {
        Ok(session) => session,
        Err(error) => {
            report_undelivered(schedules, &admitted, &HashSet::new(), &error);
            return failed_members(&admitted, &HashSet::new());
        }
    };
    let now = schedules.now_ms();
    admitted.retain(|member| {
        decode_instant(member.record.scheduled_at()).is_ok_and(|target| target <= now)
    });
    let deliveries: Option<Vec<Admitted>> = admitted
        .iter()
        .map(|task| {
            let (occurrence_at, next_scheduled_at) = if task.record.is_recurring() {
                match resolve_recurring_occurrence(&task.record, now) {
                    Ok(occurrence) => (occurrence.occurrence_at, occurrence.next_scheduled_at),
                    Err(error) => {
                        report_undelivered(
                            schedules,
                            &admitted,
                            &HashSet::new(),
                            &ScheduleError::Log(error),
                        );
                        return None;
                    }
                }
            } else {
                (task.record.scheduled_at().to_owned(), None)
            };
            Some(Admitted {
                task: task.clone(),
                occurrence_at,
                next_scheduled_at,
            })
        })
        .collect();
    let Some(deliveries) = deliveries else {
        return failed_members(&admitted, &HashSet::new());
    };
    let Some(single) = deliveries.first() else {
        return Vec::new();
    };
    let text = if batch {
        let rows: Vec<(&ScheduleRecord, &str)> = deliveries
            .iter()
            .map(|delivery| (&delivery.task.record, delivery.occurrence_at.as_str()))
            .collect();
        render_recurring_reminder_batch_framing(&rows)
    } else {
        render_reminder_framing_at(&single.task.record, &single.occurrence_at)
    };
    let held: Vec<String> = deliveries
        .iter()
        .filter(|delivery| !matches!(delivery.task.target, ScheduleStoredTarget::New { .. }))
        .map(|delivery| delivery.task.record.id().to_owned())
        .collect();
    let sent = match send(schedules, &session_id, &text, &held) {
        Ok(sent) => sent,
        Err(error) => {
            report_undelivered(schedules, &admitted, &HashSet::new(), &error);
            return failed_members(&admitted, &HashSet::new());
        }
    };
    let mut committed: HashSet<String> = HashSet::new();
    let mut failure: Option<ScheduleError> = None;
    for delivery in &deliveries {
        let receipt = DeliveryReceipt {
            scheduled_at: delivery.occurrence_at.clone(),
            delivered_at: sent.delivered_at.clone(),
            message_id: sent.message_id.clone(),
            target_session_id: session_id.clone(),
        };
        let next = advanced(
            &delivery.task,
            &delivery.occurrence_at,
            delivery.next_scheduled_at.as_deref(),
            receipt,
            schedules.retention(),
        );
        match schedules.commit_task(&next) {
            Ok(()) => {
                committed.insert(delivery.task.record.id().to_owned());
            }
            Err(error) => {
                failure = Some(error);
                break;
            }
        }
    }
    settle(schedules, &held, &committed);
    if let Some(error) = failure {
        report_undelivered(schedules, &admitted, &committed, &error);
        return failed_members(&admitted, &committed);
    }
    Vec::new()
}

/// Members that remain due after a failure (dsh `deliverDue` catch arm).
fn failed_members(admitted: &[ScheduleTask], committed: &HashSet<String>) -> Vec<String> {
    let now = current_now();
    admitted
        .iter()
        .filter(|member| !committed.contains(member.record.id()))
        .filter(|member| {
            decode_instant(member.record.scheduled_at()).is_ok_and(|target| target <= now)
        })
        .map(|member| member.record.id().to_owned())
        .collect()
}

/// Logs one undelivered attempt (dsh `logger.warn`).
fn report_undelivered(
    schedules: &Schedules,
    admitted: &[ScheduleTask],
    committed: &HashSet<String>,
    error: &ScheduleError,
) {
    let ids: Vec<Value> = admitted
        .iter()
        .filter(|member| !committed.contains(member.record.id()))
        .map(|member| json!(member.record.id()))
        .collect();
    let _ = schedules.now_ms();
    eprintln!(
        "schedule: reminders {} were not acknowledged: {error}",
        serde_json::to_string(&ids).unwrap_or_else(|_| "[]".to_owned())
    );
}

/// The wall-clock sample (epoch milliseconds).
fn current_now() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |duration| {
            i64::try_from(duration.as_millis()).unwrap_or(i64::MAX)
        })
}

/// One enqueued reminder acknowledgment.
struct Sent {
    message_id: String,
    delivered_at: String,
}

/// Enqueues one reminder and waits for Session persistence to
/// acknowledge it (dsh `send`).
fn send(
    schedules: &Schedules,
    session_id: &str,
    text: &str,
    held: &[String],
) -> Result<Sent, ScheduleError> {
    for id in held {
        schedules.hold_execution(id);
    }
    let message = json!({
        "role": "user",
        "id": Uuid::new_v4().to_string(),
        "content": [{ "type": "text", "text": text }],
        "source": { "kind": "schedule" },
    });
    let message_id = message
        .get("id")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_owned();
    let result = (|| -> Result<(), ScheduleError> {
        schedules
            .seams()
            .followup(session_id, &message)
            .map_err(|error| ScheduleError::Log(ScheduleLogError(error)))?;
        schedules.seams().flush(session_id).map_err(|_error| {
            ScheduleError::Log(ScheduleLogError(
                "Session persistence did not acknowledge the reminder".to_owned(),
            ))
        })?;
        Ok(())
    })();
    match result {
        Ok(()) => Ok(Sent {
            message_id,
            delivered_at: canonical_instant(schedules.now_ms()),
        }),
        Err(error) => {
            for id in held {
                schedules.release_execution(id);
            }
            Err(error)
        }
    }
}

/// Releases each uncommitted held slot now (dsh `settle`).
fn settle(schedules: &Schedules, held: &[String], committed: &HashSet<String>) {
    for id in held {
        if !committed.contains(id) {
            schedules.release_execution(id);
        }
    }
}

/// Delivers one task now without consuming or moving its scheduled
/// occurrence (dsh `runNow`).
///
/// # Errors
///
/// The target, delivery, or commit refusals.
pub fn run_now(
    schedules: &Schedules,
    id: &str,
) -> Result<Option<(ScheduleTask, bool)>, ScheduleError> {
    let _chain = schedules.lock_chain();
    schedules.process_notices();
    let tasks = schedules.tasks().map_err(ScheduleError::Log)?;
    let Some((_, task)) = tasks.into_iter().find(|(key, _)| key == id) else {
        return Ok(None);
    };
    let now = schedules.now_ms();
    if schedules.is_execution_active(id)
        || schedules
            .next_admission_at(&task)
            .is_some_and(|floor| floor > now)
        || recover_outstanding_execution(schedules, &task)
    {
        return Ok(Some((task, false)));
    }
    let session_id = resolve_delivery_target(schedules, &task)?;
    let occurrence_at = canonical_instant(schedules.now_ms());
    let text = render_reminder_framing_at(&task.record, &occurrence_at);
    let held: Vec<String> = if matches!(task.target, ScheduleStoredTarget::New { .. }) {
        Vec::new()
    } else {
        vec![id.to_owned()]
    };
    let sent = send(schedules, &session_id, &text, &held)?;
    let receipt = DeliveryReceipt {
        scheduled_at: occurrence_at,
        delivered_at: sent.delivered_at,
        message_id: sent.message_id,
        target_session_id: session_id,
    };
    let delivered = delivered(&task, receipt, schedules.retention());
    let mut committed = HashSet::new();
    let result = schedules.commit_task(&delivered);
    if result.is_ok() {
        committed.insert(id.to_owned());
    }
    settle(schedules, &held, &committed);
    result?;
    Ok(Some((delivered, true)))
}

/// Whether a still-running or previously delivered task holds its slot
/// (dsh `recoverOutstandingExecution`): a stored last delivery whose
/// message still pends in the target Session's inbox is restored and
/// requeued (an idle Agent is woken with the same message identity), so
/// a Host restart neither drops the reminder nor creates a second one.
pub(crate) fn recover_outstanding_execution(schedules: &Schedules, task: &ScheduleTask) -> bool {
    if schedules.is_execution_active(task.record.id()) {
        return true;
    }
    let Some(receipt) = &task.last_delivery else {
        return false;
    };
    let seams = schedules.seams();
    if seams
        .archived_session_ids()
        .iter()
        .any(|archived| archived == &receipt.target_session_id)
    {
        return false;
    }
    if let Err(error) = seams.resolve_agent(&receipt.target_session_id) {
        eprintln!(
            "schedule: could not restore the last delivery's Session for task \"{}\": {error}",
            task.record.id()
        );
        return false;
    }
    let messages = match seams.inbox_messages(&receipt.target_session_id) {
        Ok(messages) => messages,
        Err(error) => {
            eprintln!(
                "schedule: could not read the inbox of task \"{}\"'s target Session: {error}",
                task.record.id()
            );
            return false;
        }
    };
    let Some(message) = messages
        .iter()
        .find(|message| {
            message.get("id").and_then(Value::as_str) == Some(receipt.message_id.as_str())
        })
        .cloned()
    else {
        return false;
    };
    let Ok(tasks) = schedules.tasks() else {
        eprintln!(
            "schedule: could not list tasks while recovering task \"{}\": the store was unreadable",
            task.record.id()
        );
        return false;
    };
    let held: Vec<String> = tasks
        .into_iter()
        .filter(|(_, candidate)| {
            !matches!(candidate.target, ScheduleStoredTarget::New { .. })
                && candidate.last_delivery.as_ref().is_some_and(|delivery| {
                    delivery.message_id == receipt.message_id
                        && delivery.target_session_id == receipt.target_session_id
                })
        })
        .map(|(id, _)| id)
        .collect();
    for id in &held {
        schedules.hold_execution(id);
    }
    if seams.agent_status(&receipt.target_session_id).as_deref() == Some("idle") {
        let recovered = seams
            .remove_inbox_message(&receipt.target_session_id, &receipt.message_id)
            .and_then(|()| seams.followup(&receipt.target_session_id, &message))
            .and_then(|()| seams.flush(&receipt.target_session_id));
        if let Err(error) = recovered {
            for id in &held {
                schedules.release_execution(id);
            }
            eprintln!(
                "schedule: recovered reminder for task \"{}\" was not acknowledged: {error}",
                task.record.id()
            );
            return false;
        }
    }
    held.iter().any(|id| id == task.record.id())
}

/// Resolves the delivery target and its live Agent (dsh
/// `resolveTarget`), returning the target Session id.
fn resolve_delivery_target(
    schedules: &Schedules,
    task: &ScheduleTask,
) -> Result<String, ScheduleError> {
    let reserved = match &task.target {
        ScheduleStoredTarget::New { .. } => task.pending_delivery.clone(),
        other => other.session_id().map(str::to_owned),
    };
    if let Some(reserved) = &reserved
        && schedules
            .seams()
            .archived_session_ids()
            .iter()
            .any(|archived| archived == reserved)
    {
        return Err(ScheduleError::Target {
            code: "schedule/target-archived",
            message: format!("Session {reserved} is archived"),
            details: json!({ "sessionId": reserved }),
        });
    }
    match &task.target {
        ScheduleStoredTarget::Session { session_id } => {
            schedules
                .seams()
                .resolve_agent(session_id)
                .map_err(|error| ScheduleError::Log(ScheduleLogError(error)))?;
            Ok(session_id.clone())
        }
        ScheduleStoredTarget::NewOnce { session_id, create } => {
            let workspace = target_workspace(schedules, create)?;
            if schedules.seams().agent_status(session_id).is_none()
                && schedules.seams().resolve_agent(session_id).is_err()
            {
                create_agent(schedules, session_id, create)?;
            }
            finish_target(schedules, task, session_id, create, workspace.as_ref())?;
            Ok(session_id.clone())
        }
        ScheduleStoredTarget::New { create } => {
            let workspace = target_workspace(schedules, create)?;
            let session_id = if let Some(session_id) = &task.pending_delivery {
                session_id.clone()
            } else {
                let session_id = format!("session-{}", Uuid::new_v4());
                let mut pending = task.clone();
                pending.pending_delivery = Some(session_id.clone());
                schedules.commit_task(&pending)?;
                session_id
            };
            if schedules.seams().agent_status(&session_id).is_none()
                && schedules.seams().resolve_agent(&session_id).is_err()
            {
                create_agent(schedules, &session_id, create)?;
            }
            finish_target(schedules, task, &session_id, create, workspace.as_ref())?;
            Ok(session_id)
        }
    }
}

/// The Workspace a creation target names, or `None` when it names none
/// (dsh `targetWorkspace`).
fn target_workspace(
    schedules: &Schedules,
    create: &ScheduleStoredCreate,
) -> Result<Option<WorkspaceInfo>, ScheduleError> {
    match create.destination() {
        ScheduleDestination::Workspace { workspace_id } => schedules
            .seams()
            .workspace(&workspace_id)
            .map(Some)
            .ok_or_else(|| ScheduleError::Target {
                code: "workspace/not-found",
                message: format!("workspace \"{workspace_id}\" not found"),
                details: json!({ "workspaceId": workspace_id }),
            }),
        _ => Ok(None),
    }
}

/// Creates a reserved Session and resolves its live Agent.
fn create_agent(
    schedules: &Schedules,
    session_id: &str,
    create: &ScheduleStoredCreate,
) -> Result<(), ScheduleError> {
    schedules
        .seams()
        .create_session(session_id, &create.public_spec())
        .map_err(|error| ScheduleError::Log(ScheduleLogError(error)))?;
    schedules
        .seams()
        .resolve_agent(session_id)
        .map_err(|error| ScheduleError::Log(ScheduleLogError(error)))?;
    Ok(())
}

/// Enforces Workspace membership for a target that names a Workspace
/// (dsh `requireMembership`) and joins a legacy directory's Workspace
/// (dsh `joinWorkspace`), then names the created Session.
fn finish_target(
    schedules: &Schedules,
    task: &ScheduleTask,
    session_id: &str,
    create: &ScheduleStoredCreate,
    workspace: Option<&WorkspaceInfo>,
) -> Result<(), ScheduleError> {
    if let Some(workspace) = workspace {
        if !workspace.session_ids.iter().any(|id| id == session_id) {
            schedules
                .seams()
                .attach_session(&workspace.workspace_id, session_id)
                .map_err(|error| ScheduleError::Target {
                    code: "session/workspace-attach-failed",
                    message: format!(
                        "session \"{session_id}\" could not attach to workspace \"{}\": {error}",
                        workspace.workspace_id
                    ),
                    details: json!({
                        "sessionId": session_id,
                        "workspaceId": workspace.workspace_id,
                    }),
                })?;
        }
    } else if let Some(directory) = create.legacy_directory() {
        match schedules.seams().workspace_by_main_directory(directory) {
            Ok(Some(workspace)) => {
                if !workspace.session_ids.iter().any(|id| id == session_id)
                    && let Err(error) = schedules
                        .seams()
                        .attach_session(&workspace.workspace_id, session_id)
                {
                    eprintln!(
                        "schedule: Session {session_id} did not join the Workspace {}: {error}",
                        workspace.workspace_id
                    );
                }
            }
            Ok(None) => {}
            Err(error) => {
                eprintln!(
                    "schedule: Session {session_id} joins no Workspace, because the directory {directory:?} could not be inspected: {error}"
                );
            }
        }
    }
    name_session(schedules, task, session_id);
    Ok(())
}

/// Names a created Session that has no title yet (dsh `nameSession`).
fn name_session(schedules: &Schedules, task: &ScheduleTask, session_id: &str) {
    match schedules.seams().session_has_title(session_id) {
        Ok(true) | Err(_) => return,
        Ok(false) => {}
    }
    let title = if matches!(task.target, ScheduleStoredTarget::New { .. }) {
        let local =
            format_schedule_local_time(&task.record, &canonical_instant(schedules.now_ms()));
        let minute: String = local.chars().take(16).collect();
        format!("{} · {}", task.record.title(), minute.replace('T', " "))
    } else {
        task.record.title().to_owned()
    };
    if let Err(error) = schedules.seams().session_title_rename(session_id, &title) {
        eprintln!("schedule: Session {session_id} was not named: {error}");
    }
}

/// Applies one receipt to the target, involved Sessions, and history
/// while keeping the scheduled occurrence (dsh `delivered`).
fn delivered(task: &ScheduleTask, receipt: DeliveryReceipt, retention: (i64, i64)) -> ScheduleTask {
    let mut next = task.clone();
    if let ScheduleStoredTarget::NewOnce { session_id, .. } = &task.target {
        next.target = ScheduleStoredTarget::Session {
            session_id: session_id.clone(),
        };
    }
    if !matches!(task.target, ScheduleStoredTarget::New { .. })
        && !next
            .involved_session_ids
            .iter()
            .any(|id| id == &receipt.target_session_id)
    {
        next.involved_session_ids
            .push(receipt.target_session_id.clone());
    }
    let delivered_ms = decode_instant(&receipt.delivered_at).unwrap_or_default();
    let updated_ms = task
        .updated_at
        .as_deref()
        .and_then(|text| decode_instant(text).ok())
        .map_or(delivered_ms, |stored| {
            delivered_ms.max(stored.saturating_add(1))
        });
    next.updated_at = Some(canonical_instant(updated_ms));
    next.pending_delivery = None;
    let (last, history) = append_delivery(
        task.record.prompt(),
        &task.delivery_history,
        receipt,
        retention,
    );
    next.last_delivery = Some(last);
    next.delivery_history = history;
    next
}

/// Applies one timed receipt and advances the rule that owns dispatch to
/// its next target (dsh `advanced`).
fn advanced(
    task: &ScheduleTask,
    occurrence_at: &str,
    next_scheduled_at: Option<&str>,
    receipt: DeliveryReceipt,
    retention: (i64, i64),
) -> ScheduleTask {
    let mut next = delivered(task, receipt, retention);
    let target = next_scheduled_at.unwrap_or(occurrence_at);
    set_scheduled_at(&mut next.record, target);
    next.status = if next_scheduled_at.is_some() {
        "active".to_owned()
    } else {
        "ended".to_owned()
    };
    next
}

/// Rewrites the committed target of one record copy.
fn set_scheduled_at(record: &mut ScheduleRecord, target: &str) {
    match record {
        ScheduleRecord::After { scheduled_at, .. }
        | ScheduleRecord::At { scheduled_at, .. }
        | ScheduleRecord::Every { scheduled_at, .. }
        | ScheduleRecord::Daily { scheduled_at, .. }
        | ScheduleRecord::Weekly { scheduled_at, .. }
        | ScheduleRecord::Cron { scheduled_at, .. }
        | ScheduleRecord::Rrule { scheduled_at, .. } => {
            target.clone_into(scheduled_at);
        }
    }
}
