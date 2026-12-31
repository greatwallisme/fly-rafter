// Rust guideline compliant 2026-12-31
//! Archive admission tests for the job family.

use std::sync::{Arc, Mutex};

use serde_json::{Value, json};

use crate::jobs_archive::{activity_for, prepend_activity, stop_sessions};
use crate::jobs_local::{JobHooks, LocalJobRegistry, SessionLogAppend, SettlementAnnounce};
use crate::jobs_types::{JobOutcome, JobStatus};

struct NoLog;

impl SessionLogAppend for NoLog {
    fn append(&self, _session: &str, _event_type: &str, _data: &Value) -> Result<(), String> {
        Ok(())
    }
}

struct NoAnnounce;

impl SettlementAnnounce for NoAnnounce {
    fn settled(&self, _payload: &Value) {}
}

fn registry() -> Arc<LocalJobRegistry> {
    LocalJobRegistry::new(Arc::new(NoLog), Arc::new(NoAnnounce))
}

struct CancelState {
    calls: Mutex<Vec<String>>,
    refusing: Mutex<Option<String>>,
}

impl CancelState {
    fn new() -> Arc<Self> {
        Arc::new(Self {
            calls: Mutex::new(Vec::new()),
            refusing: Mutex::new(None),
        })
    }

    fn calls(&self) -> Vec<String> {
        self.calls.lock().expect("cancel calls").clone()
    }
}

fn start_named(
    registry: &Arc<LocalJobRegistry>,
    label: &str,
    owner: Option<&str>,
    state: &Arc<CancelState>,
    job_name: &str,
) -> String {
    let name = job_name.to_owned();
    let state = Arc::clone(state);
    registry
        .start(crate::jobs_local::JobSpec {
            kind: "bash".to_owned(),
            label: label.to_owned(),
            owner: owner.map(str::to_owned),
            tool_call: None,
            output_limit_bytes: None,
            output: Vec::new(),
            run: Box::new(move |_handle| {
                let name_for_cancel = name.clone();
                let state_for_cancel = Arc::clone(&state);
                Ok(JobHooks {
                    cancel: Box::new(move |reason: Option<&str>| {
                        if state_for_cancel
                            .refusing
                            .lock()
                            .expect("refusing")
                            .as_deref()
                            == Some(name_for_cancel.as_str())
                        {
                            return Err("producer refuses cancel".to_owned());
                        }
                        state_for_cancel
                            .calls
                            .lock()
                            .expect("cancel calls")
                            .push(format!("{name_for_cancel}:{}", reason.unwrap_or_default()));
                        Ok(())
                    }),
                    done: Box::new(|| JobOutcome {
                        status: JobStatus::Completed,
                        detail: None,
                        result: None,
                    }),
                })
            }),
        })
        .expect("job starts")
}

#[test]
fn jobs_archive_activity_lists_only_owned_live_jobs() {
    let registry = registry();
    let _controller = registry.attach_controller();
    let state = CancelState::new();

    let running = start_named(
        &registry,
        "pnpm run build",
        Some("owner"),
        &state,
        "running",
    );
    let stopping = start_named(&registry, "pnpm test", Some("owner"), &state, "stopping");
    registry.kill(&stopping, Some("owner"), None).expect("kill");
    let completed = start_named(&registry, "done", Some("owner"), &state, "completed");
    registry.external_settle(
        &completed,
        JobOutcome {
            status: JobStatus::Completed,
            detail: None,
            result: None,
        },
    );
    let _foreign = start_named(&registry, "theirs", Some("other"), &state, "foreign");
    let _unowned = start_named(&registry, "unowned", None, &state, "unowned");

    let own = activity_for(&registry, "owner");
    assert_eq!(own.len(), 1);
    assert_eq!(own[0]["kind"], json!("job"));
    let mut items = own[0]["items"].as_array().cloned().expect("items");
    items.sort_by(|left, right| left["label"].as_str().cmp(&right["label"].as_str()));
    assert_eq!(
        items,
        vec![
            json!({ "id": running, "label": "pnpm run build" }),
            json!({ "id": stopping, "label": "pnpm test" }),
        ]
    );
    assert_eq!(activity_for(&registry, "nobody"), Vec::<Value>::new());

    let chain = serde_json::to_vec(&json!([{ "kind": "turn" }])).expect("chain");
    let merged: Value = serde_json::from_slice(&prepend_activity(&own, &chain)).expect("merged");
    let entries = merged.as_array().cloned().expect("entries");
    assert_eq!(entries.len(), 2);
    assert_eq!(entries[0]["kind"], json!("job"));
    assert_eq!(entries[1], json!({ "kind": "turn" }));
}

#[test]
fn jobs_archive_stop_kills_owned_live_jobs_and_continues_past_refusal() {
    let registry = registry();
    let _controller = registry.attach_controller();
    let state = CancelState::new();
    state
        .refusing
        .lock()
        .expect("refusing")
        .replace("stubborn".to_owned());

    let stubborn = start_named(&registry, "stubborn", Some("owner"), &state, "stubborn");
    let quiet = start_named(&registry, "quiet", Some("owner"), &state, "quiet");
    let foreign = start_named(&registry, "theirs", Some("other"), &state, "foreign");

    stop_sessions(&registry, &["owner".to_owned()]);
    assert_eq!(state.calls(), vec!["quiet:session stopped".to_owned()]);
    assert_eq!(
        registry
            .get(&quiet, Some("owner"))
            .expect("quiet job")
            .status,
        JobStatus::Stopping
    );
    assert_eq!(
        registry
            .get(&stubborn, Some("owner"))
            .expect("stubborn job")
            .status,
        JobStatus::Running,
        "a refused cancel leaves the job unchanged"
    );
    assert_eq!(
        registry
            .get(&foreign, Some("other"))
            .expect("foreign job")
            .status,
        JobStatus::Running
    );

    // A second stop retries the still-running job and the stopping survivor.
    stop_sessions(&registry, &["owner".to_owned()]);
    assert_eq!(
        state.calls(),
        vec![
            "quiet:session stopped".to_owned(),
            "quiet:session stopped".to_owned()
        ]
    );
}
