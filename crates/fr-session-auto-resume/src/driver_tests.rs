// Rust guideline compliant 2026-12-31
//! Core state-machine tests: marker observation, startup scan, decisions,
//! restoration outcomes, reports, the settle flag, watch snapshots, and
//! thread shutdown, over scripted seams that record every durable write.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use serde_json::{Value, json};

use crate::domain::{
    CONTINUATION_TEXT, Config, LatestTurn, Policy, ReportItem, ReportStatus, RunReport,
    RunningMarker, TurnState, UNFLUSHED_CODE,
};
use crate::driver::{Core, LoadedState, ResolveError, Seams};

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

#[derive(Debug, Default)]
struct Gate {
    open: Mutex<bool>,
    cv: Condvar,
}

impl Gate {
    fn wait(&self) {
        let mut guard = lock(&self.open);
        while !*guard {
            guard = self.cv.wait(guard).unwrap_or_else(PoisonError::into_inner);
        }
        drop(guard);
    }

    fn open(&self) {
        *lock(&self.open) = true;
        self.cv.notify_all();
    }
}

#[derive(Debug, Clone)]
enum FlushMode {
    Ack,
    Unacked,
    Error(String),
}

#[derive(Debug)]
struct State {
    markers: BTreeMap<String, RunningMarker>,
    runs: BTreeMap<String, RunReport>,
    settled: bool,
    settle_writes: Vec<bool>,
    fail_settled: usize,
    statuses: HashMap<String, String>,
    resolve_errors: HashMap<String, ResolveError>,
    resolve_gates: HashMap<String, Arc<Gate>>,
    resolve_calls: Vec<String>,
    turn_states: HashMap<String, TurnState>,
    titles: HashMap<String, String>,
    subagents: HashSet<String>,
    followups: Vec<(String, Value)>,
    followup_error: Option<String>,
    followup_gate: Option<Arc<Gate>>,
    flushes: Vec<String>,
    flush_mode: FlushMode,
    warns: Vec<String>,
}

#[derive(Debug)]
struct Scripted {
    state: Mutex<State>,
}

impl Default for Scripted {
    fn default() -> Self {
        Self {
            state: Mutex::new(State {
                markers: BTreeMap::new(),
                runs: BTreeMap::new(),
                settled: false,
                settle_writes: Vec::new(),
                fail_settled: 0,
                statuses: HashMap::new(),
                resolve_errors: HashMap::new(),
                resolve_gates: HashMap::new(),
                resolve_calls: Vec::new(),
                turn_states: HashMap::new(),
                titles: HashMap::new(),
                subagents: HashSet::new(),
                followups: Vec::new(),
                followup_error: None,
                followup_gate: None,
                flushes: Vec::new(),
                flush_mode: FlushMode::Ack,
                warns: Vec::new(),
            }),
        }
    }
}

impl Scripted {
    fn set_status(&self, session: &str, status: &str) {
        lock(&self.state)
            .statuses
            .insert(session.to_owned(), status.to_owned());
    }

    fn set_subagent(&self, session: &str) {
        lock(&self.state).subagents.insert(session.to_owned());
    }

    fn set_title(&self, session: &str, title: &str) {
        lock(&self.state)
            .titles
            .insert(session.to_owned(), title.to_owned());
    }

    fn set_turn_state(&self, session: &str, state: TurnState) {
        lock(&self.state)
            .turn_states
            .insert(session.to_owned(), state);
    }

    fn set_resolve_error(&self, session: &str, error: ResolveError) {
        lock(&self.state)
            .resolve_errors
            .insert(session.to_owned(), error);
    }

    fn set_resolve_gate(&self, session: &str) -> Arc<Gate> {
        let gate = Arc::new(Gate::default());
        lock(&self.state)
            .resolve_gates
            .insert(session.to_owned(), Arc::clone(&gate));
        gate
    }

    fn set_followup_gate(&self) -> Arc<Gate> {
        let gate = Arc::new(Gate::default());
        lock(&self.state).followup_gate = Some(Arc::clone(&gate));
        gate
    }

    fn set_flush_mode(&self, mode: FlushMode) {
        lock(&self.state).flush_mode = mode;
    }

    fn fail_settled_writes(&self, count: usize) {
        lock(&self.state).fail_settled = count;
    }

    fn markers(&self) -> BTreeMap<String, RunningMarker> {
        lock(&self.state).markers.clone()
    }

    fn marker(&self, session: &str) -> Option<RunningMarker> {
        lock(&self.state).markers.get(session).cloned()
    }

    fn runs(&self) -> BTreeMap<String, RunReport> {
        lock(&self.state).runs.clone()
    }

    fn settled(&self) -> bool {
        lock(&self.state).settled
    }

    fn settle_writes(&self) -> Vec<bool> {
        lock(&self.state).settle_writes.clone()
    }

    fn followups(&self) -> Vec<(String, Value)> {
        lock(&self.state).followups.clone()
    }

    fn flushes(&self) -> Vec<String> {
        lock(&self.state).flushes.clone()
    }

    fn warns(&self) -> Vec<String> {
        lock(&self.state).warns.clone()
    }

    fn resolve_calls(&self) -> Vec<String> {
        lock(&self.state).resolve_calls.clone()
    }
}

impl Seams for Scripted {
    fn put_marker(&self, session: &str, marker: &RunningMarker) -> Result<(), String> {
        lock(&self.state)
            .markers
            .insert(session.to_owned(), marker.clone());
        Ok(())
    }

    fn delete_marker(&self, session: &str) -> Result<(), String> {
        lock(&self.state).markers.remove(session);
        Ok(())
    }

    fn set_settled(&self, settled: bool) -> Result<(), String> {
        let mut state = lock(&self.state);
        if state.fail_settled > 0 {
            state.fail_settled -= 1;
            return Err("scripted storage write failure".to_owned());
        }
        state.settled = settled;
        state.settle_writes.push(settled);
        drop(state);
        Ok(())
    }

    fn put_run(&self, run_id: &str, report: &RunReport) -> Result<(), String> {
        lock(&self.state)
            .runs
            .insert(run_id.to_owned(), report.clone());
        Ok(())
    }

    fn delete_run(&self, run_id: &str) -> Result<(), String> {
        lock(&self.state).runs.remove(run_id);
        Ok(())
    }

    fn agent_status(&self, session: &str) -> Option<String> {
        lock(&self.state).statuses.get(session).cloned()
    }

    fn resolve_agent(&self, session: &str) -> Result<(), ResolveError> {
        let gate = {
            let mut state = lock(&self.state);
            state.resolve_calls.push(session.to_owned());
            state.resolve_gates.get(session).map(Arc::clone)
        };
        if let Some(gate) = gate {
            gate.wait();
        }
        let state = lock(&self.state);
        let result = state
            .resolve_errors
            .get(session)
            .map_or(Ok(()), |error| Err(error.clone()));
        drop(state);
        result
    }

    fn turn_state(&self, session: &str) -> Result<TurnState, String> {
        Ok(lock(&self.state)
            .turn_states
            .get(session)
            .cloned()
            .unwrap_or_else(TurnState::none))
    }

    fn session_title(&self, session: &str) -> Option<String> {
        lock(&self.state).titles.get(session).cloned()
    }

    fn is_subagent(&self, session: &str) -> Result<bool, String> {
        Ok(lock(&self.state).subagents.contains(session))
    }

    fn followup(&self, session: &str, message: &Value) -> Result<(), String> {
        let gate = lock(&self.state).followup_gate.clone();
        if let Some(gate) = gate {
            gate.wait();
        }
        let mut state = lock(&self.state);
        if let Some(error) = &state.followup_error {
            return Err(error.clone());
        }
        state.followups.push((session.to_owned(), message.clone()));
        drop(state);
        Ok(())
    }

    fn flush(&self, session: &str) -> Result<bool, String> {
        let mut state = lock(&self.state);
        state.flushes.push(session.to_owned());
        match state.flush_mode.clone() {
            FlushMode::Ack => Ok(true),
            FlushMode::Unacked => Ok(false),
            FlushMode::Error(error) => Err(error),
        }
    }

    fn warn(&self, message: &str) {
        lock(&self.state).warns.push(message.to_owned());
    }

    fn now_ms(&self) -> i64 {
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |duration| {
                i64::try_from(duration.as_millis()).unwrap_or(i64::MAX)
            })
    }
}

fn config(
    policy: Policy,
    unsettled_policy: Policy,
    settle_ms: u64,
    concurrency: usize,
    selection_limit: usize,
) -> Config {
    Config {
        policy,
        unsettled_policy,
        settle_ms,
        concurrency,
        selection_limit,
    }
}

fn default_config(policy: Policy) -> Config {
    config(policy, Policy::Ask, 60_000, 2, 10)
}

fn marker(title: Option<&str>, awaiting_decision: bool) -> RunningMarker {
    RunningMarker {
        title: title.map(str::to_owned),
        awaiting_decision,
    }
}

fn loaded(
    settled: bool,
    markers: &[(&str, RunningMarker)],
    runs: &[(&str, RunReport)],
) -> LoadedState {
    LoadedState {
        settled,
        markers: markers
            .iter()
            .map(|(session, marker)| ((*session).to_owned(), marker.clone()))
            .collect(),
        runs: runs
            .iter()
            .map(|(run_id, report)| ((*run_id).to_owned(), report.clone()))
            .collect(),
    }
}

fn open_state(title: Option<&str>) -> TurnState {
    TurnState {
        latest_turn: LatestTurn::Open,
        title: title.map(str::to_owned),
    }
}

fn ended_state() -> TurnState {
    TurnState {
        latest_turn: LatestTurn::Ended,
        title: None,
    }
}

fn report(started_at: i64, session: &str) -> RunReport {
    RunReport {
        started_at,
        items: vec![ReportItem {
            session_id: session.to_owned(),
            title: None,
            status: ReportStatus::Resumed,
            error: None,
            error_code: None,
        }],
    }
}

#[expect(
    clippy::needless_pass_by_value,
    reason = "the test builder seeds the scripted storage from the loaded state then starts the core"
)]
fn start(scripted: &Arc<Scripted>, config: Config, loaded: LoadedState) -> Arc<Core> {
    {
        let mut state = lock(&scripted.state);
        state.settled = loaded.settled;
        for (session, marker) in &loaded.markers {
            state.markers.insert(session.clone(), marker.clone());
        }
        for (run_id, report) in &loaded.runs {
            state.runs.insert(run_id.clone(), report.clone());
        }
    }
    let seams: Arc<dyn Seams> = Arc::<Scripted>::clone(scripted);
    Arc::new(Core::start(seams, config, &loaded).expect("core starts"))
}

#[expect(
    clippy::needless_pass_by_value,
    reason = "the event helper takes owned JSON values at the call sites"
)]
fn observe(core: &Core, session: &str, kind: &str, data: Value) {
    core.observe(&json!({
        "sessionId": session,
        "event": { "type": kind, "seq": 0, "time": 0, "data": data },
    }));
}

fn view(core: &Core) -> Value {
    core.watch_open().expect("watch open")["frames"][0].clone()
}

fn items(core: &Core) -> Vec<Value> {
    view(core)["items"].as_array().cloned().unwrap_or_default()
}

fn item_of(core: &Core, session: &str) -> Option<Value> {
    items(core)
        .into_iter()
        .find(|item| item["sessionId"].as_str() == Some(session))
}

fn status_of(core: &Core, session: &str) -> Option<String> {
    item_of(core, session).and_then(|item| item["status"].as_str().map(str::to_owned))
}

fn wait_until(mut condition: impl FnMut() -> bool) {
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        if condition() {
            return;
        }
        assert!(Instant::now() < deadline, "condition timed out");
        let _ = fr_timeout::WaitToken::new().wait_for(Duration::from_millis(2));
    }
}

fn decision(resume: &[&str], dismiss: &[&str], acknowledge: &[&str]) -> Value {
    if acknowledge.is_empty() {
        json!({ "resume": resume, "dismiss": dismiss })
    } else {
        json!({
            "resume": resume,
            "dismiss": dismiss,
            "acknowledge": acknowledge,
        })
    }
}

#[test]
fn markers_cover_turns_and_titles_while_skipping_subagents() {
    let scripted = Arc::new(Scripted::default());
    let core = start(
        &scripted,
        config(Policy::Off, Policy::Off, 60_000, 1, 10),
        loaded(true, &[], &[]),
    );
    scripted.set_subagent("child");
    observe(&core, "orphan", "session/title", json!({"title": "Orphan"}));
    observe(
        &core,
        "titled",
        "session/title",
        json!({"title": "Before the Turn"}),
    );
    observe(&core, "titled", "turn/start", json!({"turn": 1}));
    wait_until(|| {
        scripted
            .marker("titled")
            .and_then(|marker| marker.title)
            .as_deref()
            == Some("Before the Turn")
    });
    assert!(scripted.marker("orphan").is_none());
    observe(
        &core,
        "titled",
        "session/title",
        json!({"title": "Renamed", "messageSeqs": []}),
    );
    wait_until(|| {
        scripted
            .marker("titled")
            .and_then(|marker| marker.title)
            .as_deref()
            == Some("Renamed")
    });

    scripted.set_title("disposed", "Disposed title");
    observe(&core, "disposed", "turn/start", json!({"turn": 1}));
    observe(
        &core,
        "disposed",
        "turn/end",
        json!({"turn": 1, "reason": {"kind": "aborted", "reason": {"kind": "disposed"}}}),
    );
    wait_until(|| {
        scripted
            .marker("disposed")
            .and_then(|marker| marker.title)
            .as_deref()
            == Some("Disposed title")
    });
    observe(&core, "plain", "turn/start", json!({"turn": 1}));
    wait_until(|| scripted.marker("plain").is_some());
    observe(
        &core,
        "plain",
        "turn/end",
        json!({"turn": 1, "reason": {"kind": "completed"}}),
    );
    observe(
        &core,
        "titled",
        "session/title",
        json!({"title": "Renamed Again", "messageSeqs": []}),
    );
    wait_until(|| {
        scripted
            .marker("titled")
            .and_then(|marker| marker.title)
            .as_deref()
            == Some("Renamed Again")
    });
    assert!(scripted.marker("plain").is_none());
    assert!(scripted.marker("disposed").is_some());

    observe(&core, "child", "session/title", json!({"title": "Child"}));
    observe(&core, "child", "turn/start", json!({"turn": 1}));
    observe(
        &core,
        "titled",
        "session/title",
        json!({"title": "Renamed Third", "messageSeqs": []}),
    );
    wait_until(|| {
        scripted
            .marker("titled")
            .and_then(|marker| marker.title)
            .as_deref()
            == Some("Renamed Third")
    });
    assert!(scripted.marker("child").is_none());
    core.shutdown();
}

#[test]
fn scan_applies_policy_and_preserves_undecided_markers() {
    // Ask policy under a settled run marks both candidates awaiting.
    let scripted = Arc::new(Scripted::default());
    scripted.set_status("live", "running");
    let core = start(
        &scripted,
        default_config(Policy::Ask),
        loaded(
            true,
            &[
                ("normal", marker(Some("A"), false)),
                ("waiting", marker(Some("W"), true)),
                ("live", marker(Some("L"), false)),
            ],
            &[],
        ),
    );
    let view = view(&core);
    let sessions: Vec<&str> = view["items"]
        .as_array()
        .expect("items")
        .iter()
        .filter_map(|item| item["sessionId"].as_str())
        .collect();
    assert_eq!(sessions, vec!["normal", "waiting"]);
    assert_eq!(
        status_of(&core, "normal").as_deref(),
        Some("awaiting-decision")
    );
    assert_eq!(
        status_of(&core, "waiting").as_deref(),
        Some("awaiting-decision")
    );
    assert_eq!(scripted.marker("normal"), Some(marker(Some("A"), true)));
    assert_eq!(scripted.marker("waiting"), Some(marker(Some("W"), true)));
    assert_eq!(scripted.marker("live"), Some(marker(Some("L"), false)));
    assert_eq!(scripted.settle_writes(), vec![false]);
    core.shutdown();

    // Off policy forgets every candidate at startup.
    let scripted = Arc::new(Scripted::default());
    let core = start(
        &scripted,
        default_config(Policy::Off),
        loaded(
            true,
            &[("a", marker(None, false)), ("b", marker(Some("B"), false))],
            &[],
        ),
    );
    assert_eq!(items(&core).len(), 0);
    assert_eq!(scripted.markers().len(), 0);
    core.shutdown();

    // An unsettled previous process selects unsettled-policy, not policy.
    let scripted = Arc::new(Scripted::default());
    let core = start(
        &scripted,
        config(Policy::Resume, Policy::Ask, 60_000, 2, 10),
        loaded(false, &[("x", marker(None, false))], &[]),
    );
    assert_eq!(status_of(&core, "x").as_deref(), Some("awaiting-decision"));
    assert_eq!(scripted.marker("x"), Some(marker(None, true)));
    core.shutdown();

    // Resume policy queues ordinary markers, re-asks undecided ones, and
    // skips a Session still running in this process.
    let scripted = Arc::new(Scripted::default());
    let gate = scripted.set_resolve_gate("normal");
    scripted.set_status("busy", "running");
    let core = start(
        &scripted,
        default_config(Policy::Resume),
        loaded(
            true,
            &[
                ("normal", marker(None, false)),
                ("waiting", marker(Some("W"), true)),
                ("busy", marker(Some("B"), false)),
            ],
            &[],
        ),
    );
    wait_until(|| status_of(&core, "normal").as_deref() == Some("resuming"));
    assert_eq!(
        status_of(&core, "waiting").as_deref(),
        Some("awaiting-decision")
    );
    assert!(item_of(&core, "busy").is_none());
    assert_eq!(scripted.marker("waiting"), Some(marker(Some("W"), true)));
    assert_eq!(scripted.marker("busy"), Some(marker(Some("B"), false)));
    gate.open();
    core.shutdown();
}

#[test]
fn decisions_resume_dismiss_and_acknowledge_by_state() {
    let scripted = Arc::new(Scripted::default());
    let gate = scripted.set_resolve_gate("a");
    let core = start(
        &scripted,
        config(Policy::Ask, Policy::Ask, 60_000, 2, 10),
        loaded(
            true,
            &[
                ("a", marker(Some("A"), true)),
                ("b", marker(Some("B"), true)),
                ("c", marker(Some("C"), true)),
                ("d", marker(Some("D"), true)),
            ],
            &[("r1", report(10, "old-1")), ("r2", report(20, "old-2"))],
        ),
    );
    let initial = view(&core);
    let earlier: Vec<&str> = initial["earlierRuns"]
        .as_array()
        .expect("earlier")
        .iter()
        .filter_map(|run| run["runId"].as_str())
        .collect();
    assert_eq!(earlier, vec!["r1", "r2"]);
    core.decide(&decision(
        &["a", "ghost"],
        &["b", "ghost"],
        &["r2", "missing"],
    ))
    .expect("decision");
    wait_until(|| {
        status_of(&core, "a").as_deref() == Some("resuming")
            && scripted
                .marker("a")
                .is_some_and(|marker| !marker.awaiting_decision)
    });
    assert!(item_of(&core, "b").is_none());
    assert!(scripted.marker("b").is_none());
    assert!(scripted.marker("ghost").is_none());
    assert!(item_of(&core, "c").is_some());
    assert!(item_of(&core, "d").is_some());
    let after = view(&core);
    let earlier: Vec<&str> = after["earlierRuns"]
        .as_array()
        .expect("earlier")
        .iter()
        .filter_map(|run| run["runId"].as_str())
        .collect();
    assert_eq!(earlier, vec!["r1"]);
    wait_until(|| scripted.runs().keys().cloned().collect::<Vec<_>>() == vec!["r1"]);
    gate.open();
    wait_until(|| item_of(&core, "a").is_none());
    wait_until(|| scripted.marker("a").is_none());

    // Dismissing a settled item removes it from the report without touching
    // its marker.
    scripted.set_turn_state("c", open_state(Some("C")));
    core.decide(&decision(&["c"], &[], &[])).expect("resume c");
    wait_until(|| status_of(&core, "c").as_deref() == Some("resumed"));
    wait_until(|| scripted.runs().len() == 2);
    let before_dismiss = scripted.runs();
    assert!(
        before_dismiss
            .values()
            .any(|report| report.items.iter().any(|item| item.session_id == "c"))
    );
    core.decide(&decision(&[], &["c"], &[])).expect("dismiss c");
    assert!(item_of(&core, "c").is_none());
    wait_until(|| scripted.runs().keys().cloned().collect::<Vec<_>>() == vec!["r1"]);
    assert!(scripted.marker("c").is_some());
    core.shutdown();
}

#[test]
fn restoration_continues_an_interrupted_session_and_saves_a_report() {
    let scripted = Arc::new(Scripted::default());
    scripted.set_turn_state("s1", open_state(Some("Draft")));
    let core = start(
        &scripted,
        default_config(Policy::Resume),
        loaded(true, &[("s1", marker(Some("Draft"), false))], &[]),
    );
    wait_until(|| scripted.runs().len() == 1);
    let reports = scripted.runs();
    let (_, report) = reports.iter().next().expect("the saved report");
    assert_eq!(report.items.len(), 1);
    let item = &report.items[0];
    assert_eq!(item.session_id, "s1");
    assert_eq!(item.title.as_deref(), Some("Draft"));
    assert_eq!(item.status, ReportStatus::Resumed);
    assert_eq!(item.error, None);
    assert_eq!(status_of(&core, "s1").as_deref(), Some("resumed"));
    let followups = scripted.followups();
    assert_eq!(followups.len(), 1);
    assert_eq!(followups[0].0, "s1");
    let message = &followups[0].1;
    assert_eq!(message["role"], "user");
    assert_eq!(message["source"], json!({"kind": "session-auto-resume"}));
    assert_eq!(
        message["content"],
        json!([{"type": "text", "text": CONTINUATION_TEXT}])
    );
    assert!(
        message["id"].as_str().is_some_and(|id| !id.is_empty()),
        "{message}"
    );
    assert_eq!(scripted.flushes(), vec!["s1".to_owned()]);
    assert!(scripted.marker("s1").is_some());
    assert_eq!(scripted.settle_writes(), vec![false]);
    assert_eq!(scripted.warns().len(), 0, "{:?}", scripted.warns());
    core.shutdown();
}

#[test]
fn restoration_forgets_a_stale_completed_marker_without_a_message() {
    let scripted = Arc::new(Scripted::default());
    scripted.set_turn_state("s1", ended_state());
    scripted.set_turn_state("s2", ended_state());
    let core = start(
        &scripted,
        default_config(Policy::Resume),
        loaded(
            true,
            &[("s1", marker(None, false)), ("s2", marker(None, false))],
            &[],
        ),
    );
    wait_until(|| scripted.markers().is_empty() && items(&core).is_empty());
    assert_eq!(scripted.followups().len(), 0);
    assert_eq!(scripted.runs().len(), 0);
    assert_eq!(scripted.flushes().len(), 0);
    assert_eq!(scripted.warns().len(), 0, "{:?}", scripted.warns());
    core.shutdown();
}

#[test]
fn restoration_skips_superseded_or_stopping_sessions() {
    // A Turn someone else starts while the Session is resuming supersedes the
    // restoration; the marker stays and no message or report is produced.
    let scripted = Arc::new(Scripted::default());
    let gate = scripted.set_resolve_gate("s1");
    let core = start(
        &scripted,
        default_config(Policy::Resume),
        loaded(true, &[("s1", marker(None, false))], &[]),
    );
    wait_until(|| status_of(&core, "s1").as_deref() == Some("resuming"));
    observe(&core, "s1", "turn/start", json!({"turn": 1}));
    gate.open();
    wait_until(|| item_of(&core, "s1").is_none());
    assert_eq!(scripted.followups().len(), 0);
    assert_eq!(scripted.runs().len(), 0);
    assert!(scripted.marker("s1").is_some());
    core.shutdown();

    // Stopping while the Session is resuming skips it as well.
    let scripted = Arc::new(Scripted::default());
    let gate = scripted.set_resolve_gate("s2");
    let core = start(
        &scripted,
        default_config(Policy::Resume),
        loaded(true, &[("s2", marker(None, false))], &[]),
    );
    wait_until(|| status_of(&core, "s2").as_deref() == Some("resuming"));
    let stopper = Arc::clone(&core);
    let handle = std::thread::spawn(move || stopper.shutdown());
    wait_until(|| core.stopping());
    gate.open();
    handle.join().expect("shutdown thread joins");
    assert_eq!(scripted.followups().len(), 0);
    assert_eq!(scripted.runs().len(), 0);
    assert!(scripted.marker("s2").is_some());
}

#[test]
fn restoration_reports_unarmed_when_the_settle_write_fails() {
    let scripted = Arc::new(Scripted::default());
    scripted.set_turn_state("s1", open_state(Some("S")));
    let core = start(
        &scripted,
        config(Policy::Ask, Policy::Ask, 10, 1, 10),
        loaded(true, &[("s1", marker(Some("S"), false))], &[]),
    );
    wait_until(|| scripted.settled());
    assert_eq!(scripted.settle_writes(), vec![false, true]);
    scripted.fail_settled_writes(1);
    core.decide(&decision(&["s1"], &[], &[])).expect("resume");
    wait_until(|| status_of(&core, "s1").as_deref() == Some("failed"));
    let item = item_of(&core, "s1").expect("failed item");
    assert_eq!(
        item["error"].as_str(),
        Some("the restoration start could not be stored")
    );
    assert!(item.get("errorCode").is_none(), "{item}");
    assert!(scripted.marker("s1").is_some());
    assert_eq!(scripted.followups().len(), 0);
    assert_eq!(scripted.flushes().len(), 0);
    wait_until(|| scripted.runs().len() == 1);
    let reports = scripted.runs();
    let report = reports.values().next().expect("report");
    assert_eq!(report.items.len(), 1);
    assert_eq!(report.items[0].status, ReportStatus::Failed);
    assert_eq!(
        report.items[0].error.as_deref(),
        Some("the restoration start could not be stored")
    );
    assert_eq!(scripted.settle_writes(), vec![false, true]);
    core.shutdown();
}

#[test]
fn restoration_marks_an_unflushed_continuation_with_its_code() {
    for (mode, expect_flush_warn) in [
        (FlushMode::Unacked, false),
        (FlushMode::Error("disk full".to_owned()), true),
    ] {
        let scripted = Arc::new(Scripted::default());
        scripted.set_flush_mode(mode);
        scripted.set_turn_state("s1", open_state(None));
        let core = start(
            &scripted,
            default_config(Policy::Resume),
            loaded(true, &[("s1", marker(None, false))], &[]),
        );
        wait_until(|| status_of(&core, "s1").as_deref() == Some("resumed"));
        let item = item_of(&core, "s1").expect("resumed item");
        assert_eq!(item["status"], "resumed");
        assert_eq!(item["errorCode"], UNFLUSHED_CODE);
        assert!(
            item["error"]
                .as_str()
                .is_some_and(|text| text.contains("\"s1\"")),
            "{item}"
        );
        assert!(scripted.marker("s1").is_some());
        assert_eq!(scripted.followups().len(), 1);
        let warns = scripted.warns();
        assert!(
            warns
                .iter()
                .any(|line| line.contains("may be missing from the stored log")),
            "{warns:?}"
        );
        assert_eq!(
            warns
                .iter()
                .any(|line| line.contains("flushing session \"s1\" failed")),
            expect_flush_warn,
            "{warns:?}"
        );
        wait_until(|| scripted.runs().len() == 1);
        let reports = scripted.runs();
        let report = reports.values().next().expect("report");
        assert_eq!(report.items[0].error_code.as_deref(), Some(UNFLUSHED_CODE));
        core.shutdown();
    }
}

#[test]
fn restoration_forgets_missing_sessions_and_reports_coded_failures() {
    let scripted = Arc::new(Scripted::default());
    scripted.set_resolve_error("s-notfound", ResolveError::NotFound("gone".to_owned()));
    scripted.set_resolve_error(
        "s-busy",
        ResolveError::Coded {
            code: "session/agent-busy".to_owned(),
            message: "busy".to_owned(),
        },
    );
    scripted.set_resolve_error("s-fail", ResolveError::Uncoded("boom".to_owned()));
    scripted.set_resolve_error(
        "s-held",
        ResolveError::Coded {
            code: "session/writer-held".to_owned(),
            message: "held".to_owned(),
        },
    );
    let core = start(
        &scripted,
        default_config(Policy::Resume),
        loaded(
            true,
            &[
                ("s-notfound", marker(None, false)),
                ("s-busy", marker(None, false)),
                ("s-fail", marker(None, false)),
                ("s-held", marker(None, false)),
            ],
            &[],
        ),
    );
    wait_until(|| {
        items(&core).len() == 3
            && items(&core)
                .iter()
                .all(|item| item["status"].as_str() == Some("failed"))
            && scripted.markers().keys().cloned().collect::<Vec<_>>() == vec!["s-held"]
            && scripted.runs().len() == 1
            && scripted
                .runs()
                .values()
                .all(|report| report.items.len() == 3)
    });
    assert!(item_of(&core, "s-notfound").is_none());
    let busy = item_of(&core, "s-busy").expect("busy item");
    assert_eq!(busy["errorCode"], "session/agent-busy");
    assert_eq!(busy["error"], "busy");
    let fail = item_of(&core, "s-fail").expect("fail item");
    assert!(fail.get("errorCode").is_none(), "{fail}");
    assert_eq!(fail["error"], "boom");
    let held = item_of(&core, "s-held").expect("held item");
    assert_eq!(held["errorCode"], "session/writer-held");
    assert_eq!(held["error"], "held");
    assert_eq!(scripted.followups().len(), 0);
    let reports = scripted.runs();
    let report = reports.values().next().expect("report");
    assert_eq!(report.items.len(), 3);
    let held_report = report
        .items
        .iter()
        .find(|item| item.session_id == "s-held")
        .expect("held report");
    assert_eq!(held_report.status, ReportStatus::Failed);
    assert_eq!(
        held_report.error_code.as_deref(),
        Some("session/writer-held")
    );
    let warns = scripted.warns();
    assert!(
        warns
            .iter()
            .any(|line| line.contains("resuming session \"s-busy\" failed: busy")),
        "{warns:?}"
    );
    core.shutdown();
}

#[test]
fn restoration_respects_the_concurrency_cap_and_shutdown_drains_workers() {
    let scripted = Arc::new(Scripted::default());
    let gate_one = scripted.set_resolve_gate("s1");
    let gate_two = scripted.set_resolve_gate("s2");
    let core = start(
        &scripted,
        config(Policy::Resume, Policy::Ask, 60_000, 1, 10),
        loaded(
            true,
            &[("s1", marker(None, false)), ("s2", marker(None, false))],
            &[],
        ),
    );
    wait_until(|| status_of(&core, "s1").as_deref() == Some("resuming"));
    assert_eq!(scripted.resolve_calls(), vec!["s1"]);
    assert_eq!(status_of(&core, "s2").as_deref(), Some("queued"));
    gate_one.open();
    wait_until(|| {
        item_of(&core, "s1").is_none() && status_of(&core, "s2").as_deref() == Some("resuming")
    });
    assert_eq!(scripted.resolve_calls(), vec!["s1", "s2"]);
    let stopper = Arc::clone(&core);
    let handle = std::thread::spawn(move || stopper.shutdown());
    wait_until(|| core.stopping());
    gate_two.open();
    handle.join().expect("shutdown joins");
    assert_eq!(scripted.followups().len(), 0);
    assert_eq!(scripted.runs().len(), 0);
    assert!(scripted.marker("s1").is_none());
    assert!(scripted.marker("s2").is_some());
}

#[test]
fn settle_flag_starts_unsettled_and_rearms_on_each_restoration() {
    let scripted = Arc::new(Scripted::default());
    let gate = scripted.set_followup_gate();
    scripted.set_turn_state("s1", open_state(None));
    let core = start(
        &scripted,
        config(Policy::Ask, Policy::Ask, 30, 1, 10),
        loaded(true, &[("s1", marker(None, false))], &[]),
    );
    assert_eq!(scripted.settle_writes(), vec![false]);
    wait_until(|| scripted.settle_writes() == vec![false, true]);
    core.decide(&decision(&["s1"], &[], &[])).expect("resume");
    wait_until(|| scripted.settle_writes() == vec![false, true, false]);
    assert_eq!(status_of(&core, "s1").as_deref(), Some("resuming"));
    gate.open();
    wait_until(|| {
        scripted.settle_writes() == vec![false, true, false, true]
            && status_of(&core, "s1").as_deref() == Some("resumed")
    });
    core.shutdown();
}

#[test]
fn earlier_reports_persist_sort_and_acknowledge() {
    let scripted = Arc::new(Scripted::default());
    let core = start(
        &scripted,
        default_config(Policy::Off),
        loaded(
            true,
            &[],
            &[
                ("r-b", report(20, "b")),
                ("r-a", report(10, "a")),
                ("r-c", report(20, "c")),
            ],
        ),
    );
    let initial = view(&core);
    let earlier: Vec<&str> = initial["earlierRuns"]
        .as_array()
        .expect("earlier")
        .iter()
        .filter_map(|run| run["runId"].as_str())
        .collect();
    assert_eq!(earlier, vec!["r-a", "r-b", "r-c"]);
    core.decide(&decision(&[], &[], &["r-a", "unknown"]))
        .expect("acknowledge");
    let after = view(&core);
    let earlier: Vec<&str> = after["earlierRuns"]
        .as_array()
        .expect("earlier")
        .iter()
        .filter_map(|run| run["runId"].as_str())
        .collect();
    assert_eq!(earlier, vec!["r-b", "r-c"]);
    wait_until(|| scripted.runs().keys().cloned().collect::<Vec<_>>() == vec!["r-b", "r-c"]);
    core.shutdown();

    // A finished report row is deleted once its last settled item leaves.
    let scripted = Arc::new(Scripted::default());
    scripted.set_turn_state("s1", open_state(None));
    let core = start(
        &scripted,
        default_config(Policy::Resume),
        loaded(true, &[("s1", marker(None, false))], &[]),
    );
    wait_until(|| scripted.runs().len() == 1);
    wait_until(|| status_of(&core, "s1").as_deref() == Some("resumed"));
    core.decide(&decision(&[], &["s1"], &[])).expect("dismiss");
    assert!(item_of(&core, "s1").is_none());
    wait_until(|| scripted.runs().is_empty());
    assert!(scripted.marker("s1").is_some());
    core.shutdown();
}

#[test]
fn watch_snapshot_coalesces_changes_and_closes_on_stop() {
    let scripted = Arc::new(Scripted::default());
    let core = start(
        &scripted,
        default_config(Policy::Ask),
        loaded(
            true,
            &[("a", marker(None, true)), ("b", marker(None, true))],
            &[],
        ),
    );
    let opened = core.watch_open().expect("open");
    assert_eq!(opened["frames"].as_array().map(Vec::len), Some(1));
    assert_eq!(
        opened["frames"][0]["items"].as_array().map(Vec::len),
        Some(2)
    );
    let cursor = opened["cursor"].as_u64().expect("cursor");
    observe(&core, "a", "turn/start", json!({"turn": 1}));
    observe(&core, "b", "turn/start", json!({"turn": 1}));
    let polled = core.watch_poll(cursor);
    assert_eq!(polled["frames"].as_array().map(Vec::len), Some(1));
    assert_eq!(polled["frames"][0]["items"], json!([]));
    assert_eq!(polled["closed"], false);
    let next_cursor = polled["cursor"].as_u64().expect("cursor");
    assert!(next_cursor > cursor);
    let empty = core.watch_poll(next_cursor);
    assert_eq!(empty["frames"], json!([]));
    assert_eq!(empty["closed"], false);
    core.shutdown();
    let _ = core
        .watch_open()
        .expect_err("closed service refuses watch-open");
    let closed = core.watch_poll(next_cursor);
    assert_eq!(closed["frames"], json!([]));
    assert_eq!(closed["closed"], true);
}
