// Rust guideline compliant 2026-12-29
//! The runtime timer-wait regressions and the Host-wide service basics.

use std::collections::BTreeMap;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use serde_json::{Value, json};

use crate::runtime::{RuntimeSignal, spawn};
use crate::service::{ScheduleSeams, Schedules, WorkspaceInfo, stored_target_value};

/// Scripted seams shared between the test and the service.
#[derive(Debug, Default)]
struct ScriptSeams {
    rows: Mutex<BTreeMap<String, Value>>,
    entries_calls: AtomicUsize,
    changed: AtomicUsize,
    followups: Mutex<Vec<(String, Value)>>,
    injects: Mutex<Vec<(String, Value)>>,
    flushes: Mutex<Vec<String>>,
    depths: Mutex<BTreeMap<String, Option<u32>>>,
    statuses: Mutex<BTreeMap<String, String>>,
    archived: Mutex<Vec<String>>,
    workspaces: Mutex<Vec<WorkspaceInfo>>,
    created: Mutex<Vec<(String, Value)>>,
    resumed: Mutex<Vec<String>>,
    titles: Mutex<BTreeMap<String, String>>,
    inboxes: Mutex<BTreeMap<String, Vec<Value>>>,
    removed: Mutex<Vec<(String, String)>>,
    fail_followup: bool,
    can_create: bool,
    fail_delete: Mutex<Option<String>>,
}

impl ScriptSeams {
    fn with_rows(rows: Vec<(&str, Value)>) -> Arc<Self> {
        let seams = Arc::new(Self {
            can_create: true,
            ..Self::default()
        });
        {
            let mut map = seams
                .rows
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            for (id, row) in rows {
                map.insert(id.to_owned(), row);
            }
        }
        seams
    }

    fn set_depth(&self, session: &str, depth: Option<u32>) {
        self.depths
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .insert(session.to_owned(), depth);
    }

    fn set_status(&self, session: &str, status: &str) {
        self.statuses
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .insert(session.to_owned(), status.to_owned());
    }
}

/// The alias handle sharing one scripted seam between the test and the
/// service.
struct SharedSeams(Arc<ScriptSeams>);

impl std::fmt::Debug for SharedSeams {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SharedSeams").finish_non_exhaustive()
    }
}

impl ScheduleSeams for SharedSeams {
    fn table_entries(&self) -> Result<Vec<(String, Value)>, String> {
        self.0.entries_calls.fetch_add(1, Ordering::Relaxed);
        Ok(self
            .0
            .rows
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .iter()
            .map(|(key, value)| (key.clone(), value.clone()))
            .collect())
    }

    fn put_task(&self, id: &str, task: &Value) -> Result<(), String> {
        self.0
            .rows
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .insert(id.to_owned(), task.clone());
        Ok(())
    }

    fn delete_task(&self, id: &str) -> Result<(), String> {
        let failure = self
            .0
            .fail_delete
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clone();
        if let Some(error) = failure {
            return Err(error);
        }
        self.0
            .rows
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .remove(id);
        Ok(())
    }

    fn emit_changed(&self) {
        self.0.changed.fetch_add(1, Ordering::Relaxed);
    }

    fn session_depth(&self, session: &str) -> Result<Option<u32>, String> {
        Ok(self
            .0
            .depths
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .get(session)
            .copied()
            .flatten())
    }

    fn archived_session_ids(&self) -> Vec<String> {
        self.0
            .archived
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clone()
    }

    fn workspace(&self, workspace_id: &str) -> Option<WorkspaceInfo> {
        self.0
            .workspaces
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .iter()
            .find(|workspace| workspace.workspace_id == workspace_id)
            .cloned()
    }

    fn workspace_by_main_directory(
        &self,
        directory: &str,
    ) -> Result<Option<WorkspaceInfo>, String> {
        Ok(self
            .0
            .workspaces
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .iter()
            .find(|workspace| workspace.path == directory)
            .cloned())
    }

    fn attach_session(&self, workspace_id: &str, session: &str) -> Result<(), String> {
        let mut workspaces = self
            .0
            .workspaces
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let Some(workspace) = workspaces
            .iter_mut()
            .find(|workspace| workspace.workspace_id == workspace_id)
        else {
            return Err(format!("workspace \"{workspace_id}\" not found"));
        };
        if !workspace.session_ids.iter().any(|id| id == session) {
            workspace.session_ids.push(session.to_owned());
        }
        drop(workspaces);
        Ok(())
    }

    fn can_create_session(&self) -> bool {
        self.0.can_create
    }

    fn create_session(&self, session_id: &str, create: &Value) -> Result<(), String> {
        self.0
            .created
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .push((session_id.to_owned(), create.clone()));
        self.0
            .statuses
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .insert(session_id.to_owned(), "idle".to_owned());
        Ok(())
    }

    fn resolve_agent(&self, session: &str) -> Result<(), String> {
        let live = self
            .0
            .statuses
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .contains_key(session);
        if live {
            return Ok(());
        }
        let known = self
            .0
            .depths
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .get(session)
            .copied()
            .flatten()
            .is_some();
        if known {
            self.0
                .resumed
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .push(session.to_owned());
            self.0.set_status(session, "idle");
            return Ok(());
        }
        Err(format!("session \"{session}\" not found"))
    }

    fn agent_status(&self, session: &str) -> Option<String> {
        self.0
            .statuses
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .get(session)
            .cloned()
    }

    fn inbox_messages(&self, session: &str) -> Result<Vec<Value>, String> {
        Ok(self
            .0
            .inboxes
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .get(session)
            .cloned()
            .unwrap_or_default())
    }

    fn remove_inbox_message(&self, session: &str, message_id: &str) -> Result<(), String> {
        self.0
            .removed
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .push((session.to_owned(), message_id.to_owned()));
        if let Some(messages) = self
            .0
            .inboxes
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .get_mut(session)
        {
            messages
                .retain(|message| message.get("id").and_then(Value::as_str) != Some(message_id));
        }
        Ok(())
    }

    fn followup(&self, session: &str, message: &Value) -> Result<(), String> {
        self.0
            .followups
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .push((session.to_owned(), message.clone()));
        if self.0.fail_followup {
            Err("agent is not registered".to_owned())
        } else {
            self.0.set_status(session, "running");
            Ok(())
        }
    }

    fn inject(&self, session: &str, message: &Value) -> Result<(), String> {
        self.0
            .injects
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .push((session.to_owned(), message.clone()));
        Ok(())
    }

    fn flush(&self, session: &str) -> Result<(), String> {
        self.0
            .flushes
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .push(session.to_owned());
        Ok(())
    }

    fn session_has_title(&self, session: &str) -> Result<bool, String> {
        Ok(self
            .0
            .titles
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .contains_key(session))
    }

    fn session_title_rename(&self, session: &str, title: &str) -> Result<(), String> {
        self.0
            .titles
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .insert(session.to_owned(), title.to_owned());
        Ok(())
    }
}

fn future_task_row(id: &str) -> Value {
    json!({
        "record": {
            "id": id,
            "kind": "every",
            "title": "Future",
            "prompt": "check later",
            "everySeconds": 600,
            "scheduledAt": "2099-01-01T00:00:00.000Z",
        },
        "target": { "kind": "session", "sessionId": "s1" },
        "involvedSessionIds": ["s1"],
        "status": "active",
    })
}

fn overdue_task_row(id: &str, session: &str) -> Value {
    json!({
        "record": {
            "id": id,
            "kind": "every",
            "title": "Overdue",
            "prompt": "check later",
            "everySeconds": 600,
            "scheduledAt": "2020-01-01T00:00:00.000Z",
        },
        "target": { "kind": "session", "sessionId": session },
        "involvedSessionIds": [session],
        "status": "active",
    })
}

/// The wait timeout was inverted (`now - deadline`), so the timer thread
/// reran `drive` in a tight loop and saturated a CPU core whenever an
/// active reminder existed.
#[test]
fn future_deadline_parks_the_runtime_thread() {
    let seams = ScriptSeams::with_rows(vec![(
        "schedule-future",
        future_task_row("schedule-future"),
    )]);
    seams.set_status("s1", "idle");
    let schedules = Arc::new(Schedules::new(Box::new(SharedSeams(Arc::clone(&seams)))));
    let signal = Arc::new(RuntimeSignal::default());
    schedules.bind_signal(Arc::clone(&signal));
    let worker = spawn(Arc::clone(&schedules), Arc::clone(&signal));
    std::thread::sleep(Duration::from_millis(100));
    let calls_while_idle = seams.entries_calls.load(Ordering::Relaxed);
    signal.shutdown();
    let joined = worker.join();
    assert!(joined.is_ok(), "the runtime thread joins on shutdown");
    assert!(
        calls_while_idle <= 10,
        "the timer thread must park on a future deadline, scanned {calls_while_idle} times in 100ms"
    );
}

/// A failed due delivery must be excluded from the timer re-arm (dsh's
/// `failed` set), otherwise the overdue row drives the timer thread in a
/// tight loop.
#[test]
fn failed_due_delivery_parks_instead_of_spinning() {
    let seams = Arc::new(ScriptSeams {
        rows: Mutex::new(BTreeMap::from([(
            "schedule-overdue".to_owned(),
            overdue_task_row("schedule-overdue", "missing-session"),
        )])),
        fail_followup: true,
        can_create: true,
        ..ScriptSeams::default()
    });
    seams.set_depth("missing-session", Some(0));
    let schedules = Arc::new(Schedules::new(Box::new(SharedSeams(Arc::clone(&seams)))));
    let signal = Arc::new(RuntimeSignal::default());
    schedules.bind_signal(Arc::clone(&signal));
    let worker = spawn(Arc::clone(&schedules), Arc::clone(&signal));
    std::thread::park_timeout(Duration::from_millis(150));
    let entries = seams.entries_calls.load(Ordering::Relaxed);
    let followups = seams
        .followups
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .len();
    assert!(
        entries <= 10,
        "the timer thread must park after a failed delivery, scanned {entries} times in 150ms"
    );
    assert_eq!(followups, 1, "the overdue task is attempted once");
    signal.shutdown();
    assert!(
        worker.join().is_ok(),
        "the runtime thread joins on shutdown"
    );
}

/// Decodes a v1 row (legacy sessionId binding, no deliveryHistory) and
/// writes the current v3 shape on the next edit.
#[test]
fn v1_rows_decode_and_upgrade_on_edit() {
    let row = json!({
        "record": {
            "id": "schedule-legacy",
            "kind": "at",
            "title": "Legacy",
            "prompt": "do it",
            "scheduledAt": "2030-01-01T00:00:00.000Z",
        },
        "sessionId": "original",
        "status": "inactive",
        "lastDelivery": {
            "scheduledAt": "2030-01-01T00:00:00.000Z",
            "deliveredAt": "2030-01-01T00:00:01.000Z",
            "messageId": "m1",
        },
    });
    let task = crate::service::ScheduleTask::from_value(&row).expect("v1 decodes");
    assert_eq!(task.status, "ended");
    assert_eq!(task.target.session_id(), Some("original"));
    assert_eq!(
        task.last_delivery
            .as_ref()
            .map(|receipt| receipt.target_session_id.as_str()),
        Some("original")
    );
    assert!(task.delivery_history.earlier_records_unavailable);
    let written = task.to_value();
    assert!(written.get("sessionId").is_none());
    assert_eq!(
        written["target"],
        json!({ "kind": "session", "sessionId": "original" })
    );
    assert_eq!(written["status"], json!("ended"));
    assert_eq!(
        written["lastDelivery"]["targetSessionId"],
        json!("original")
    );
}

/// A task without a target or session binding reserves the stable
/// default `new_once` destination without writing.
#[test]
fn a_row_without_target_reserves_a_stable_new_once_destination() {
    let row = json!({
        "record": {
            "id": "schedule-default",
            "kind": "at",
            "title": "Default",
            "prompt": "do it",
            "scheduledAt": "2030-01-01T00:00:00.000Z",
        },
    });
    let first = crate::service::ScheduleTask::from_value(&row).expect("row decodes");
    let second = crate::service::ScheduleTask::from_value(&row).expect("row decodes");
    let reserved = crate::service::default_session_id("schedule-default");
    assert_eq!(
        first.target,
        crate::service::ScheduleStoredTarget::NewOnce {
            session_id: reserved.clone(),
            create: crate::service::ScheduleStoredCreate::Destination {
                destination: crate::service::ScheduleDestination::Default,
                agent_preset: None,
            },
        }
    );
    assert_eq!(first.target, second.target);
    assert_eq!(
        stored_target_value(&first.target)["sessionId"],
        json!(reserved)
    );
}

/// The management API creates, lists, edits, pauses, and deletes a Host
/// task, and resolves targets against the seams.
#[test]
fn management_create_list_edit_delete() {
    let seams = ScriptSeams::with_rows(Vec::new());
    seams.set_depth("s1", Some(0));
    seams.set_status("s1", "idle");
    let now = Arc::new(Mutex::new(1_789_516_800_000_i64));
    let clock = Arc::clone(&now);
    let schedules = Schedules::with_clock_and_limits(
        Box::new(SharedSeams(Arc::clone(&seams))),
        (30, 200),
        60,
        Box::new(move || {
            *clock
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
        }),
    );
    let created = schedules
        .create(
            &json!({
                "title": "Report",
                "prompt": "write it",
                "timing": { "kind": "rrule", "rrule": "DTSTART:20260916T090000Z\nRRULE:FREQ=DAILY" },
                "target": { "kind": "session", "sessionId": "s1" },
            }),
            Some("s1"),
        )
        .expect("creates");
    let id = created["id"].as_str().expect("id").to_owned();
    assert_eq!(created["kind"], json!("rrule"));
    assert_eq!(created["status"], json!("active"));
    assert_eq!(
        created["target"],
        json!({ "kind": "session", "sessionId": "s1" })
    );
    assert_eq!(created["involvedSessionIds"], json!(["s1"]));

    let listed = schedules.list(&json!({})).expect("lists");
    assert_eq!(listed["total"], json!(1));
    assert_eq!(listed["items"][0]["id"], json!(id));

    let edited = schedules
        .edit(
            &json!({
                "id": id,
                "action": "update",
                "patch": { "title": "Renamed", "active": false },
                "expectedUpdatedAt": created["updatedAt"],
            }),
            Some("s1"),
        )
        .expect("edits");
    assert_eq!(edited["title"], json!("Renamed"));
    assert_eq!(edited["status"], json!("paused"));

    let conflict = schedules
        .edit(
            &json!({
                "id": id,
                "action": "update",
                "patch": { "title": "Stale" },
                "expectedUpdatedAt": created["updatedAt"],
            }),
            None,
        )
        .expect("conflict value");
    assert_eq!(conflict["code"], json!("schedule_conflict"));

    let deleted = schedules
        .edit(&json!({ "id": id, "action": "delete" }), None)
        .expect("deletes");
    assert_eq!(deleted["deleted"], json!(true));
    assert_eq!(
        schedules.list(&json!({})).expect("lists")["total"],
        json!(0)
    );
}

/// The target validation refuses missing, archived, and subagent
/// sessions with the stable codes.
#[test]
fn target_validation_pins_the_refusals() {
    let seams = ScriptSeams::with_rows(Vec::new());
    seams.set_depth("child", Some(1));
    seams.set_depth("archived", Some(0));
    seams
        .archived
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .push("archived".to_owned());
    let schedules = Schedules::new(Box::new(SharedSeams(Arc::clone(&seams))));
    let request = |session: &str| {
        json!({
            "title": "T",
            "prompt": "p",
            "timing": { "kind": "at", "at": "2030-01-01T00:00:00Z" },
            "target": { "kind": "session", "sessionId": session },
        })
    };
    let missing = schedules
        .create(&request("missing"), None)
        .expect_err("missing session");
    assert_eq!(
        missing.to_error_value()["message"],
        json!("target Session \"missing\" does not exist.")
    );
    let child = schedules
        .create(&request("child"), None)
        .expect_err("subagent session");
    assert_eq!(child.to_error_value()["code"], json!("subagent_session"));
    let archived = schedules
        .create(&request("archived"), None)
        .expect_err("archived session");
    assert_eq!(
        archived.to_error_value()["message"],
        json!("target Session \"archived\" is archived.")
    );
}

/// History pages newest first with an exclusive message cursor and the
/// retention bounds.
#[test]
fn history_pages_newest_first_with_cursor() {
    let mut row = future_task_row("schedule-h");
    let records: Vec<Value> = (1..=5)
        .map(|index| {
            json!({
                "scheduledAt": format!("2099-01-01T00:0{index}:00.000Z"),
                "deliveredAt": format!("2099-01-01T00:0{index}:01.000Z"),
                "messageId": format!("m{index}"),
                "targetSessionId": "s1",
                "prompt": "p",
            })
        })
        .collect();
    row["deliveryHistory"] = json!({
        "records": records,
        "earlierRecordsUnavailable": false,
        "earlierRecordsPruned": false,
    });
    row["lastDelivery"] = json!({
        "scheduledAt": "2099-01-01T00:05:00.000Z",
        "deliveredAt": "2099-01-01T00:05:01.000Z",
        "messageId": "m5",
        "targetSessionId": "s1",
    });
    let seams = ScriptSeams::with_rows(vec![("schedule-h", row)]);
    let schedules = Schedules::new(Box::new(SharedSeams(Arc::clone(&seams))));
    let page = schedules
        .history(&json!({ "id": "schedule-h", "limit": 2 }))
        .expect("history");
    let records = page["records"].as_array().expect("records");
    assert_eq!(records.len(), 2);
    assert_eq!(records[0]["messageId"], json!("m5"));
    assert_eq!(records[1]["messageId"], json!("m4"));
    assert_eq!(page["nextBefore"], json!("m4"));
    let next = schedules
        .history(&json!({ "id": "schedule-h", "limit": 2, "before": "m4" }))
        .expect("next page");
    assert_eq!(next["records"][0]["messageId"], json!("m3"));
    assert_eq!(next["records"][1]["messageId"], json!("m2"));
    let ghost = schedules
        .history(&json!({ "id": "schedule-h", "limit": 2, "before": "ghost" }))
        .expect("miss");
    assert_eq!(ghost["code"], json!("delivery_cursor_not_found"));
    let bad = schedules
        .history(&json!({ "id": "schedule-h", "limit": 0 }))
        .expect_err("limit refuses");
    assert_eq!(
        bad.to_error_value()["message"],
        json!("Delivery history limit must be a safe integer from 1 through 100.")
    );
}

/// `deleteInactive` removes only ended tasks and reports the count.
#[test]
fn delete_inactive_removes_only_ended_tasks() {
    let mut ended = future_task_row("schedule-ended");
    ended["status"] = json!("ended");
    let mut paused = future_task_row("schedule-paused");
    paused["status"] = json!("paused");
    let seams = ScriptSeams::with_rows(vec![
        ("schedule-ended", ended),
        ("schedule-paused", paused),
        ("schedule-active", future_task_row("schedule-active")),
    ]);
    let schedules = Schedules::new(Box::new(SharedSeams(Arc::clone(&seams))));
    let result = schedules.delete_inactive().expect("deletes");
    assert_eq!(result["deleted"], json!(1));
    let remaining = schedules.list(&json!({})).expect("lists");
    assert_eq!(remaining["total"], json!(2));
    let empty = schedules.delete_inactive().expect("second pass");
    assert_eq!(empty["deleted"], json!(0));
}

/// View answers the entry or the not-found value.
#[test]
fn view_answers_the_entry_or_not_found() {
    let seams = ScriptSeams::with_rows(vec![("schedule-v", future_task_row("schedule-v"))]);
    let schedules = Schedules::new(Box::new(SharedSeams(Arc::clone(&seams))));
    let entry = schedules.view("schedule-v").expect("view");
    assert_eq!(entry["id"], json!("schedule-v"));
    assert!(entry.get("scheduledAtLocal").is_some());
    let missing = schedules.view("missing").expect("miss");
    assert_eq!(missing["code"], json!("schedule_not_found"));
}

/// A stored last delivery whose message still pends in the target inbox
/// is restored and requeued with the same message identity (dsh
/// `recoverOutstandingExecution`).
#[test]
fn a_pending_last_delivery_is_recovered_and_requeued_once() {
    let mut row = overdue_task_row("schedule-recover", "s1");
    row["lastDelivery"] = json!({
        "scheduledAt": "2020-01-01T00:00:00.000Z",
        "deliveredAt": "2020-01-01T00:00:01.000Z",
        "messageId": "m-recovered",
        "targetSessionId": "s1",
    });
    row["deliveryHistory"] = json!({
        "records": [{
        "scheduledAt": "2020-01-01T00:00:00.000Z",
        "deliveredAt": "2020-01-01T00:00:01.000Z",
        "messageId": "m-recovered",
        "targetSessionId": "s1",
    }],
        "earlierRecordsUnavailable": false,
        "earlierRecordsPruned": false,
    });
    let seams = ScriptSeams::with_rows(vec![("schedule-recover", row)]);
    seams.set_status("s1", "idle");
    seams
        .inboxes
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .insert(
            "s1".to_owned(),
            vec![json!({
                "id": "m-recovered",
                "role": "user",
                "content": [{ "type": "text", "text": "check later" }],
                "source": { "kind": "schedule" },
            })],
        );
    let schedules = Schedules::new(Box::new(SharedSeams(Arc::clone(&seams))));
    let task = schedules
        .tasks()
        .expect("tasks")
        .into_iter()
        .find(|(id, _)| id == "schedule-recover")
        .map(|(_, task)| task)
        .expect("task");
    assert!(crate::runtime::recover_outstanding_execution(
        &schedules, &task
    ));
    assert!(
        schedules.is_execution_active("schedule-recover"),
        "the recovered task holds its slot"
    );
    let removed = seams
        .removed
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .clone();
    assert_eq!(
        removed,
        vec![("s1".to_owned(), "m-recovered".to_owned())],
        "the pending occurrence is removed before requeueing"
    );
    let followups = seams
        .followups
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .clone();
    assert_eq!(followups.len(), 1);
    assert_eq!(followups[0].0, "s1");
    assert_eq!(followups[0].1["id"], json!("m-recovered"));
    assert_eq!(
        seams
            .flushes
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .as_slice(),
        ["s1"],
        "the requeued reminder is flushed"
    );
}

/// A last delivery whose message is no longer pending holds no slot and
/// is not requeued.
#[test]
fn a_consumed_last_delivery_is_not_recovered() {
    let mut row = overdue_task_row("schedule-consumed", "s1");
    row["lastDelivery"] = json!({
        "scheduledAt": "2020-01-01T00:00:00.000Z",
        "deliveredAt": "2020-01-01T00:00:01.000Z",
        "messageId": "m-consumed",
        "targetSessionId": "s1",
    });
    row["deliveryHistory"] = json!({
        "records": [{
        "scheduledAt": "2020-01-01T00:00:00.000Z",
        "deliveredAt": "2020-01-01T00:00:01.000Z",
        "messageId": "m-consumed",
        "targetSessionId": "s1",
    }],
        "earlierRecordsUnavailable": false,
        "earlierRecordsPruned": false,
    });
    let seams = ScriptSeams::with_rows(vec![("schedule-consumed", row)]);
    seams.set_status("s1", "idle");
    let schedules = Schedules::new(Box::new(SharedSeams(Arc::clone(&seams))));
    let task = schedules
        .tasks()
        .expect("tasks")
        .into_iter()
        .find(|(id, _)| id == "schedule-consumed")
        .map(|(_, task)| task)
        .expect("task");
    assert!(!crate::runtime::recover_outstanding_execution(
        &schedules, &task
    ));
    assert!(!schedules.is_execution_active("schedule-consumed"));
    assert!(
        seams
            .followups
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .is_empty(),
        "no duplicate delivery is enqueued"
    );
}

fn archive_row(id: &str, title: &str, target: &Value, status: &str) -> Value {
    json!({
        "record": {
            "id": id,
            "kind": "every",
            "title": title,
            "prompt": "check later",
            "everySeconds": 600,
            "scheduledAt": "2099-01-01T00:00:00.000Z",
        },
        "target": target,
        "involvedSessionIds": ["s1"],
        "status": status,
    })
}

fn archive_fixture_rows() -> Vec<(&'static str, Value)> {
    vec![
        (
            "session-active",
            archive_row(
                "session-active",
                "Check the build",
                &json!({ "kind": "session", "sessionId": "s1" }),
                "active",
            ),
        ),
        (
            "new-once-active",
            archive_row(
                "new-once-active",
                "Once",
                &json!({ "kind": "new_once", "sessionId": "s1", "create": {} }),
                "active",
            ),
        ),
        (
            "session-paused",
            archive_row(
                "session-paused",
                "Paused",
                &json!({ "kind": "session", "sessionId": "s1" }),
                "paused",
            ),
        ),
        (
            "session-ended",
            archive_row(
                "session-ended",
                "Ended",
                &json!({ "kind": "session", "sessionId": "s1" }),
                "ended",
            ),
        ),
        (
            "session-other",
            archive_row(
                "session-other",
                "Other",
                &json!({ "kind": "session", "sessionId": "s2" }),
                "active",
            ),
        ),
        (
            "new-active",
            archive_row(
                "new-active",
                "Fresh",
                &json!({ "kind": "new", "create": {} }),
                "active",
            ),
        ),
    ]
}

#[test]
fn archive_activity_lists_active_session_tasks_and_stop_deletes_them() {
    let seams = ScriptSeams::with_rows(archive_fixture_rows());
    let schedules = Schedules::new(Box::new(SharedSeams(Arc::clone(&seams))));
    assert_eq!(
        schedules.archive_activity("s1").expect("activity"),
        vec![json!({
            "kind": "schedule",
            "items": [
                { "id": "new-once-active", "label": "Once" },
                { "id": "session-active", "label": "Check the build" },
            ],
        })]
    );
    assert_eq!(
        schedules.archive_activity("nobody").expect("activity"),
        Vec::<Value>::new()
    );

    let changed_before = seams.changed.load(Ordering::Relaxed);
    schedules
        .stop_session_archive_tasks(&["s1".to_owned()])
        .expect("stop");
    assert_eq!(seams.changed.load(Ordering::Relaxed), changed_before + 1);
    assert_eq!(
        schedules.archive_activity("s1").expect("activity"),
        Vec::<Value>::new()
    );
    let rows = schedules.tasks().expect("tasks");
    let remaining: Vec<String> = rows.into_iter().map(|(id, _)| id).collect();
    assert_eq!(
        remaining,
        vec![
            "new-active",
            "session-ended",
            "session-other",
            "session-paused"
        ],
        "paused, ended, foreign and new-target rows stay"
    );

    let changed_after = seams.changed.load(Ordering::Relaxed);
    schedules
        .stop_session_archive_tasks(&["nobody".to_owned()])
        .expect("no-op stop");
    assert_eq!(seams.changed.load(Ordering::Relaxed), changed_after);
}

#[test]
fn archive_stop_failure_announces_change_and_reports_error() {
    let seams = ScriptSeams::with_rows(vec![(
        "session-active",
        archive_row(
            "session-active",
            "Check the build",
            &json!({ "kind": "session", "sessionId": "s1" }),
            "active",
        ),
    )]);
    seams
        .fail_delete
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .replace("injected delete failure".to_owned());
    let schedules = Schedules::new(Box::new(SharedSeams(Arc::clone(&seams))));
    let error = schedules
        .stop_session_archive_tasks(&["s1".to_owned()])
        .expect_err("delete failure propagates");
    assert!(error.contains("schedule stop failed"), "{error}");
    assert_eq!(seams.changed.load(Ordering::Relaxed), 1);
    assert_eq!(
        schedules
            .tasks()
            .expect("tasks")
            .into_iter()
            .map(|(id, _)| id)
            .collect::<Vec<_>>(),
        vec!["session-active"],
        "the failed stop keeps the task row"
    );
}
