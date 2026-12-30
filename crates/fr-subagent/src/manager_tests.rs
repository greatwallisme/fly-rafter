// Rust guideline compliant 2026-11-06
//! The continuation manager's fake-seams scenario tests: every cross-plugin
//! seam is scripted in memory; each test drives one dsh-faithful flow.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::{Arc, Mutex};

use serde_json::{Value, json};

use crate::domain::SubagentResult;
use crate::manager::{
    Capabilities, ChildCreate, Config, ExternalRun, InterruptAuthority, Manager, Observation,
    Provider, ProviderKind, Seams, StartReceipt, StartRequest,
};
use crate::wire;

/// One scripted observation: header, inherited cut, scripted event prefix.
type ScriptedObservation = (Value, u64, Vec<Value>);

/// The scripted cross-plugin seam set: observations merge the scripted prefix
/// with everything appended through the seam, mirroring the durable log read.
#[derive(Debug, Default)]
pub struct FakeSeams {
    scripted: Mutex<BTreeMap<String, ScriptedObservation>>,
    pub(crate) live: Mutex<BTreeSet<String>>,
    statuses: Mutex<BTreeMap<String, &'static str>>,
    appends: Mutex<BTreeMap<String, Vec<(String, Value)>>>,
    pub(crate) creates: Mutex<Vec<ChildCreate>>,
    pub(crate) followups: Mutex<BTreeMap<String, Vec<Value>>>,
    pub(crate) steers: Mutex<BTreeMap<String, Vec<Value>>>,
    injects: Mutex<BTreeMap<String, Vec<Value>>>,
    cancels: Mutex<Vec<(String, Value, bool)>>,
    resumed: Mutex<Vec<(String, crate::manager::ChildRoute)>>,
    request_headers: Mutex<BTreeMap<String, Value>>,
    model_selections: Mutex<BTreeMap<String, Value>>,
    max_tokens: Mutex<BTreeMap<String, u64>>,
    projections: Mutex<BTreeMap<(String, String), Value>>,
    directories: Mutex<BTreeMap<String, String>>,
    approval: Mutex<bool>,
    lifecycle: Mutex<Vec<(String, Value)>>,
    disposes: Mutex<Vec<String>>,
    registered_structured: Mutex<Vec<(String, Value)>>,
    unregistered_structured: Mutex<Vec<String>>,
    fail_structured_register: Mutex<bool>,
    fail_structured_unregister: Mutex<bool>,
    /// Scripted failure switches (rollback tests).
    pub(crate) fail_followup: Mutex<bool>,
    fail_catalog: Mutex<bool>,
    /// The cross-seam call timeline (the ordering pins read it).
    timeline: Mutex<Vec<String>>,
    /// The `observe_from` call starts per session (the incremental-read
    /// pins read it).
    pub(crate) observe_starts: Mutex<Vec<(String, u64)>>,
    /// The scripted stored-artifact revisions per session.
    revisions: Mutex<BTreeMap<String, String>>,
}

impl FakeSeams {
    /// Scripts one session's observation (header, inherited cut, events).
    pub fn script(&self, id: &str, header: Value, inherited: u64, events: Vec<Value>) {
        self.scripted
            .lock()
            .expect("scripted lock")
            .insert(id.to_owned(), (header, inherited, events));
    }

    /// Scripts one session's model-selection projection state.
    pub fn script_model_selection(&self, id: &str, state: Value) {
        self.model_selections
            .lock()
            .expect("model selections lock")
            .insert(id.to_owned(), state);
    }

    /// Scripts one session's configured output-token limit.
    pub fn script_max_tokens(&self, id: &str, max_tokens: u64) {
        self.max_tokens
            .lock()
            .expect("max tokens lock")
            .insert(id.to_owned(), max_tokens);
    }

    /// Reads the events appended to one session through the seam.
    pub fn appended(&self, id: &str) -> Vec<(String, Value)> {
        self.appends
            .lock()
            .expect("appends lock")
            .get(id)
            .cloned()
            .unwrap_or_default()
    }

    /// Reads one session's merged observation (scripted prefix + seam
    /// appends), the durable-log read twin. Appended rows are re-wrapped
    /// in their event envelopes (type + data) the way the durable log
    /// carries them.
    fn observe_merged(&self, id: &str) -> Option<Observation> {
        let (header, inherited, events) = self
            .scripted
            .lock()
            .expect("scripted lock")
            .get(id)
            .cloned()?;
        let rows = self.appends.lock().expect("appends lock").get(id).cloned();
        let mut all = events;
        if let Some(rows) = rows {
            all.extend(
                rows.iter()
                    .map(|(kind, data)| json!({ "type": kind, "data": data })),
            );
        }
        let total = u64::try_from(all.len()).expect("fixture event count fits u64");
        let revision = self
            .revisions
            .lock()
            .expect("revisions lock")
            .get(id)
            .cloned();
        Some(Observation {
            source: "live".to_owned(),
            header,
            inherited_event_count: inherited,
            total,
            revision,
            events: all,
        })
    }
}

impl Seams for FakeSeams {
    fn agent_dispose(&self, id: &str) -> Result<(), String> {
        self.disposes
            .lock()
            .expect("disposes lock")
            .push(id.to_owned());
        Ok(())
    }

    fn session_read(&self, id: &str) -> Result<Observation, String> {
        self.observe_merged(id)
            .ok_or_else(|| format!("no session {id}"))
    }

    fn request_header(&self, id: &str) -> Result<Option<Value>, String> {
        Ok(self
            .request_headers
            .lock()
            .expect("request headers lock")
            .get(id)
            .cloned())
    }

    fn model_selection(&self, id: &str) -> Result<Option<Value>, String> {
        Ok(self
            .model_selections
            .lock()
            .expect("model selections lock")
            .get(id)
            .cloned())
    }

    fn agent_max_tokens(&self, id: &str) -> Result<Option<u64>, String> {
        Ok(self
            .max_tokens
            .lock()
            .expect("max tokens lock")
            .get(id)
            .copied())
    }

    fn session_append(&self, id: &str, event_type: &str, data: &Value) -> Result<(), String> {
        if event_type == wire::CATALOG_EVENT
            && *self.fail_catalog.lock().expect("fail catalog lock")
        {
            return Err("scripted catalog append failure".to_owned());
        }
        self.appends
            .lock()
            .expect("appends lock")
            .entry(id.to_owned())
            .or_default()
            .push((event_type.to_owned(), data.clone()));
        self.timeline
            .lock()
            .expect("timeline lock")
            .push(format!("append:{id}:{event_type}"));
        Ok(())
    }

    fn agent_live(&self, id: &str) -> Result<bool, String> {
        Ok(self.live.lock().expect("live lock").contains(id))
    }

    fn agent_status(&self, id: &str) -> Result<&'static str, String> {
        Ok(*self
            .statuses
            .lock()
            .expect("statuses lock")
            .get(id)
            .unwrap_or(&"idle"))
    }

    fn agent_create(&self, create: &ChildCreate) -> Result<(), String> {
        self.creates
            .lock()
            .expect("creates lock")
            .push(create.clone());
        // The created child's durable log exists from this point: the
        // synthesized header mirrors the creation meta until a test
        // scripts its own observation.
        let header = json!({
            "parentSession": create.meta.get("parentSession").cloned().unwrap_or_default(),
            "delegationDepth": create
            .meta
            .get("delegationDepth")
            .cloned()
            .unwrap_or_else(|| json!(0)),
            "isSeeded": create.meta.get("isSeeded").cloned().unwrap_or(json!(false)),
            "cwd": create.cwd,
        });
        self.scripted
            .lock()
            .expect("scripted lock")
            .entry(create.session_id.clone())
            .or_insert((header, create.inherited_event_count, Vec::new()));
        self.live
            .lock()
            .expect("live lock")
            .insert(create.session_id.clone());
        self.statuses
            .lock()
            .expect("statuses lock")
            .entry(create.session_id.clone())
            .or_insert("idle");
        Ok(())
    }

    fn agent_resume(
        &self,
        session_id: &str,
        route: &crate::manager::ChildRoute,
        _meta_patch: Option<Value>,
    ) -> Result<(), String> {
        self.resumed
            .lock()
            .expect("resumed lock")
            .push((session_id.to_owned(), route.clone()));
        self.live
            .lock()
            .expect("live lock")
            .insert(session_id.to_owned());
        Ok(())
    }

    fn agent_followup(&self, id: &str, message: &Value) -> Result<(), String> {
        self.timeline
            .lock()
            .expect("timeline lock")
            .push(format!("followup:{id}"));
        if *self.fail_followup.lock().expect("fail followup lock") {
            return Err("scripted followup failure".to_owned());
        }
        self.followups
            .lock()
            .expect("followups lock")
            .entry(id.to_owned())
            .or_default()
            .push(message.clone());
        Ok(())
    }

    fn agent_steer(&self, id: &str, message: &Value) -> Result<(), String> {
        self.steers
            .lock()
            .expect("steers lock")
            .entry(id.to_owned())
            .or_default()
            .push(message.clone());
        Ok(())
    }

    fn agent_inject(&self, id: &str, message: &Value) -> Result<(), String> {
        self.injects
            .lock()
            .expect("injects lock")
            .entry(id.to_owned())
            .or_default()
            .push(message.clone());
        Ok(())
    }

    fn agent_cancel(&self, id: &str, cause: &Value, keep_inbox: bool) -> Result<(), String> {
        self.cancels
            .lock()
            .expect("cancels lock")
            .push((id.to_owned(), cause.clone(), keep_inbox));
        Ok(())
    }

    fn session_flush(&self, id: &str) -> Result<(), String> {
        self.timeline
            .lock()
            .expect("timeline lock")
            .push(format!("flush:{id}"));
        Ok(())
    }

    fn persisted_exists(&self, id: &str) -> Result<bool, String> {
        Ok(self
            .scripted
            .lock()
            .expect("scripted lock")
            .contains_key(id))
    }

    fn observe(&self, id: &str) -> Result<Observation, String> {
        self.observe_from(id, 0)
    }

    fn observe_from(&self, id: &str, start: u64) -> Result<Observation, String> {
        self.observe_starts
            .lock()
            .expect("observe starts lock")
            .push((id.to_owned(), start));
        let full = self
            .observe_merged(id)
            .ok_or_else(|| format!("no session {id}"))?;
        if start > full.total {
            return Err(format!(
                "session \"{id}\" range {start}..{} is outside the log (0..{})",
                full.total, full.total
            ));
        }
        let skip = usize::try_from(start).unwrap_or(usize::MAX);
        Ok(Observation {
            events: full.events.into_iter().skip(skip).collect(),
            ..full
        })
    }

    fn projection_state(&self, id: &str, key: &str) -> Result<Option<Value>, String> {
        Ok(self
            .projections
            .lock()
            .expect("projections lock")
            .get(&(id.to_owned(), key.to_owned()))
            .cloned())
    }

    fn working_directory_ensure(&self, agent: &str) -> Result<String, String> {
        self.directories
            .lock()
            .expect("directories lock")
            .get(agent)
            .cloned()
            .ok_or_else(|| format!("no directory for {agent}"))
    }

    fn working_directory_set(&self, agent: &str, path: &str) -> Result<(), String> {
        self.directories
            .lock()
            .expect("directories lock")
            .insert(agent.to_owned(), path.to_owned());
        Ok(())
    }

    fn approval_available(&self) -> Result<bool, String> {
        Ok(*self.approval.lock().expect("approval lock"))
    }

    fn register_structured_tool(&self, child_id: &str, schema: &Value) -> Result<(), String> {
        if *self
            .fail_structured_register
            .lock()
            .expect("fail structured register lock")
        {
            return Err("scripted structured tool registration failure".to_owned());
        }
        self.registered_structured
            .lock()
            .expect("registered structured lock")
            .push((child_id.to_owned(), schema.clone()));
        Ok(())
    }

    fn unregister_structured_tool(&self, child_id: &str) -> Result<(), String> {
        if *self
            .fail_structured_unregister
            .lock()
            .expect("fail structured unregister lock")
        {
            return Err("scripted structured tool unregistration failure".to_owned());
        }
        self.unregistered_structured
            .lock()
            .expect("unregistered structured lock")
            .push(child_id.to_owned());
        Ok(())
    }

    fn emit_lifecycle(&self, event: &str, payload: &Value) {
        self.timeline
            .lock()
            .expect("timeline lock")
            .push(format!("emit:{event}"));
        self.lifecycle
            .lock()
            .expect("lifecycle lock")
            .push((event.to_owned(), payload.clone()));
    }
}

/// The live parent fixture's liveness and directory (the scriptable
/// half: tests set their own observation events afterwards).
fn parent_live_and_dir(seams: &FakeSeams) {
    seams
        .live
        .lock()
        .expect("live lock")
        .insert("parent-1".to_owned());
    seams
        .directories
        .lock()
        .expect("directories lock")
        .insert("parent-1".to_owned(), "/work".to_owned());
}

/// One live parent fixture: live, observed at depth zero, with its
/// directory pinned.
pub fn parent_fixture(seams: &FakeSeams) {
    parent_live_and_dir(seams);
    seams.script("parent-1", json!({ "delegationDepth": 0 }), 0, Vec::new());
}

/// The fork provider's detached contribution (the `plugin_shell` twin):
/// the parent's balanced completed-turn prefix.
fn fork_seed(
    seams: &dyn Seams,
    parent_id: &str,
    _cwd: &str,
) -> Result<Option<Vec<Value>>, crate::domain::SubagentError> {
    let observation = seams
        .observe(parent_id)
        .map_err(|detail| crate::domain::SubagentError::new("PARENT_UNAVAILABLE", detail))?;
    Ok(crate::plugin_shell::providers::fork_point(
        &observation.events,
    ))
}

/// The harness: one manager over the fake seams with the two built-in
/// in-process providers (the `plugin_shell` registration twin).
pub fn harness(config: Config) -> (Arc<FakeSeams>, Manager) {
    let seams = Arc::new(FakeSeams::default());
    let seams_dyn: Arc<dyn Seams> = Arc::<FakeSeams>::clone(&seams);
    let manager = Manager::new(seams_dyn, config);
    let spawn_seed: crate::manager::SeedFn = Arc::new(|_seams, _parent, _cwd| Ok(None));
    let fork_seams: Arc<FakeSeams> = Arc::<FakeSeams>::clone(&seams);
    let fork_seed: crate::manager::SeedFn = Arc::new(move |seams, parent_id, cwd| {
        let _ = &fork_seams;
        fork_seed(seams, parent_id, cwd)
    });
    for (name, inherits) in [("spawn", false), ("fork", true)] {
        let seed: crate::manager::SeedFn = if inherits {
            Arc::clone(&fork_seed)
        } else {
            Arc::clone(&spawn_seed)
        };
        manager
            .register_provider(Provider {
                name: name.to_owned(),
                capabilities: Capabilities {
                    agent_options: true,
                    agent_preset: !inherits,
                    output_schema: true,
                    depth_limit: true,
                },
                inherits_parent_context: inherits,
                kind: ProviderKind::Local { seed },
            })
            .expect("the built-in provider registers");
    }
    (seams, manager)
}

/// The standard spawn request over the parent fixture.
pub fn spawn_request(label: &str) -> StartRequest {
    StartRequest {
        provider: "spawn".to_owned(),
        label: label.to_owned(),
        name: None,
        child_id: None,
        parent_id: "parent-1".to_owned(),
        prompt: vec![json!({ "type": "text", "text": "the task" })],
        cwd: None,
        agent_preset: None,
        route: crate::manager::ChildRoute::default(),
        output_schema: None,
        max_depth: None,
        delivery: crate::manager::DeliveryMode::Parent,
    }
}

/// Starts one child over the fixture and returns its receipt.
pub fn start(seams: &FakeSeams, manager: &Manager, request: &StartRequest) -> StartReceipt {
    parent_fixture(seams);
    manager.start_local(request).expect("the child starts")
}

/// One live structured-output child over the fake seams (the plugin-shell
/// service tests reuse the manager fixture for an active scoped runtime).
pub fn structured_manager_fixture(schema: Value) -> (Manager, String) {
    let (seams, manager) = harness(Config {
        max_depth: 1,
        max_active: 8,
    });
    let mut request = spawn_request("structured");
    request.output_schema = Some(schema);
    let receipt = start(&seams, &manager, &request);
    (manager, receipt.child_id)
}

/// Scripts the child's own log (header included) and marks it idle so
/// settlement observes a completed epoch.
fn script_child_epoch(seams: &FakeSeams, child_id: &str, events: Vec<Value>) {
    seams.script(
        child_id,
        json!({ "delegationDepth": 1, "cwd": "/work" }),
        0,
        events,
    );
    seams
        .statuses
        .lock()
        .expect("statuses lock")
        .insert(child_id.to_owned(), "idle");
}

#[test]
fn parent_log_gains_the_catalog_chunks_and_lifecycle_edges() {
    let (seams, manager) = harness(Config {
        max_depth: 1,
        max_active: 8,
    });
    let receipt = start(&seams, &manager, &spawn_request("research"));

    // The parent's durable log carries the catalog row (the chunked
    // list payload shape) after the initial acceptance.
    let parent_rows = seams.appended("parent-1");
    let catalog = parent_rows
        .iter()
        .find(|(kind, _)| kind == wire::CATALOG_EVENT)
        .expect("one catalog row");
    assert_eq!(catalog.1["childId"], json!(receipt.child_id));
    assert_eq!(catalog.1["label"], json!("research"));
    assert_eq!(catalog.1["mode"], json!("continuable"));
    assert_eq!(catalog.1["version"], json!(crate::catalog::CATALOG_VERSION));
    // No other parent rows: the catalog is the only parent-log write
    // the manager performs.
    assert_eq!(parent_rows.len(), 1, "{parent_rows:?}");

    // The lifecycle start edge names the provider, the durable id, and
    // the delegating parent (the SDK notification's parentSessionId
    // carrier).
    let start_edge = {
        let lifecycle = seams.lifecycle.lock().expect("lifecycle lock");
        lifecycle
            .iter()
            .find(|(kind, _)| kind == wire::EVENT_START)
            .cloned()
            .expect("the start edge")
    };
    assert_eq!(start_edge.1["provider"], json!("spawn"));
    assert_eq!(start_edge.1["id"], json!(receipt.child_id));
    assert_eq!(start_edge.1["local"], json!(true));
    assert_eq!(start_edge.1["parent"], json!("parent-1"));
}

#[test]
fn the_creation_start_edge_precedes_the_initial_input_enqueue() {
    let (seams, manager) = harness(Config {
        max_depth: 1,
        max_active: 8,
    });
    let receipt = start(&seams, &manager, &spawn_request("research"));

    // The SDK entry derives subagent.started from the first start edge:
    // it must land on the timeline before the child's initial input is
    // enqueued, so the child's first session event can never outrun the
    // started notification (the dsh announce-then-submit order).
    let timeline = {
        let timeline = seams.timeline.lock().expect("timeline lock");
        timeline.clone()
    };
    let start_index = timeline
        .iter()
        .position(|row| row == &format!("emit:{}", wire::EVENT_START))
        .expect("the start edge on the timeline");
    let followup_index = timeline
        .iter()
        .position(|row| row == &format!("followup:{}", receipt.child_id))
        .expect("the initial followup on the timeline");
    assert!(start_index < followup_index, "timeline order: {timeline:?}");
    let flush_index = timeline
        .iter()
        .position(|row| row == &format!("flush:{}", receipt.child_id))
        .expect("the materialization flush on the timeline");
    let descriptor_index = timeline
        .iter()
        .position(|row| row == &format!("append:{}:{}", receipt.child_id, wire::DESCRIPTOR_EVENT))
        .expect("the descriptor append on the timeline");
    assert!(
        descriptor_index < flush_index && flush_index < start_index,
        "the child log flush must land after creation rows and before start: {timeline:?}"
    );
}

#[test]
fn duplicate_child_ids_refuse_with_the_dsh_code() {
    let (seams, manager) = harness(Config {
        max_depth: 1,
        max_active: 8,
    });
    let mut first = spawn_request("first");
    first.child_id = Some("dup-child".to_owned());
    start(&seams, &manager, &first);

    let mut second = spawn_request("second");
    second.child_id = Some("dup-child".to_owned());
    let error = manager
        .start_local(&second)
        .expect_err("the duplicate refuses");
    assert_eq!(error.code, "DUPLICATE_CHILD");
    assert_eq!(error.message, "subagent \"dup-child\" already exists");
}

/// The root pool table is a `WeakMap` twin: a root's pool is retained
/// exactly while a root child holds a reservation, so a top-level session
/// id leaves nothing behind once its children settle.
#[test]
fn settled_roots_release_their_retained_pool() {
    let (seams, manager) = harness(Config {
        max_depth: 1,
        max_active: 8,
    });
    let receipt = start(&seams, &manager, &spawn_request("research"));
    assert_eq!(
        retained_root_count(&manager),
        1,
        "the spawn retains its root"
    );
    script_child_epoch(
        &seams,
        &receipt.child_id,
        vec![json!({ "type": "turn/end", "data": { "reason": { "kind": "completed" } } })],
    );
    manager.settle_child(&receipt.child_id);
    assert_eq!(
        retained_root_count(&manager),
        0,
        "the settled root releases its retained pool"
    );
}

/// The root-pool table length (the reclamation probe).
fn retained_root_count(manager: &Manager) -> usize {
    manager.retained_root_count()
}

#[test]
fn settlement_notices_carry_the_verbatim_wording_family() {
    let (seams, manager) = harness(Config {
        max_depth: 1,
        max_active: 8,
    });
    let receipt = start(&seams, &manager, &spawn_request("research"));
    script_child_epoch(
        &seams,
        &receipt.child_id,
        vec![
            json!({ "type": "assistant/message", "data": { "message": { "content": [
                { "type": "text", "text": "the child result" }
            ] } } }),
            json!({ "type": "turn/end", "data": { "reason": { "kind": "completed" } } }),
        ],
    );

    manager.settle_child(&receipt.child_id);

    // The idle parent receives the settlement as a queued turn.
    let notice = {
        let followups = seams.followups.lock().expect("followups lock");
        followups
            .get("parent-1")
            .and_then(|messages| messages.first())
            .cloned()
            .expect("the settlement notice")
    };
    let texts: Vec<String> = notice["content"]
        .as_array()
        .expect("content blocks")
        .iter()
        .filter_map(|block| block["text"].as_str().map(str::to_owned))
        .collect();
    assert_eq!(
        texts,
        [
            format!(
                "Background subagent {} finished and will do no further work unless you send it more.",
                receipt.name
            ),
            "Its closing message:".to_owned(),
            "the child result".to_owned(),
        ]
    );
    // The writer always records the captured execution stop reason (dsh
    // `2026-10-27-subagent-settlement-attribution`).
    assert_eq!(
        notice["source"],
        json!({
            "kind": "subagent-settled",
            "form": "notice",
            "summary": texts[0],
            "stopReason": "completed",
            "senderSessionId": receipt.child_id,
        })
    );
}

#[test]
fn settlement_notices_cover_empty_output_and_structured_result() {
    let (seams, manager) = harness(Config {
        max_depth: 1,
        max_active: 8,
    });
    let mut request = spawn_request("structured");
    request.output_schema = Some(json!({
        "type": "object",
        "properties": { "answer": { "type": "integer" } },
        "required": ["answer"],
    }));
    let receipt = start(&seams, &manager, &request);

    // The model's structured_output call: stage, then the authoritative
    // result notification commits (the two-phase commit).
    let runtime = manager
        .structured_runtime(&receipt.child_id)
        .expect("the scoped runtime");
    runtime
        .lock()
        .expect("structured lock")
        .stage("exec-1", json!({ "answer": 42 }));
    manager.observe_tool_result(
        &receipt.child_id,
        "structured_output",
        "exec-1",
        None,
        false,
    );
    script_child_epoch(
        &seams,
        &receipt.child_id,
        vec![json!({ "type": "turn/end", "data": { "reason": { "kind": "completed" } } })],
    );

    manager.settle_child(&receipt.child_id);

    let notice = {
        let followups = seams.followups.lock().expect("followups lock");
        followups
            .get("parent-1")
            .and_then(|messages| messages.first())
            .cloned()
            .expect("the settlement notice")
    };
    let texts: Vec<String> = notice["content"]
        .as_array()
        .expect("content blocks")
        .iter()
        .filter_map(|block| block["text"].as_str().map(str::to_owned))
        .collect();
    assert_eq!(
        texts,
        [
            format!(
                "Background subagent {} finished and will do no further work unless you send it more.",
                receipt.name
            ),
            "It left no closing message.".to_owned(),
            "Structured result: {\"answer\":42}".to_owned(),
        ]
    );
}

#[test]
fn settlement_delivery_queues_for_idle_and_steers_for_running_parents() {
    let (seams, manager) = harness(Config {
        max_depth: 1,
        max_active: 8,
    });
    let first = start(&seams, &manager, &spawn_request("one"));
    let second = start(&seams, &manager, &spawn_request("two"));
    for child in [&first, &second] {
        script_child_epoch(
            &seams,
            &child.child_id,
            vec![json!({ "type": "turn/end", "data": { "reason": { "kind": "completed" } } })],
        );
    }

    // The running parent is steered at the nearest step.
    seams
        .statuses
        .lock()
        .expect("statuses lock")
        .insert("parent-1".to_owned(), "running");
    manager.settle_child(&first.child_id);
    assert!(
        seams
            .steers
            .lock()
            .expect("steers lock")
            .get("parent-1")
            .is_some_and(|messages| !messages.is_empty()),
        "the running parent receives the steer"
    );
    assert!(
        seams
            .followups
            .lock()
            .expect("followups lock")
            .get("parent-1")
            .is_none(),
        "no queued turn for the running parent"
    );

    // The idle parent receives the next queued turn.
    seams
        .statuses
        .lock()
        .expect("statuses lock")
        .insert("parent-1".to_owned(), "idle");
    manager.settle_child(&second.child_id);
    assert!(
        seams
            .followups
            .lock()
            .expect("followups lock")
            .get("parent-1")
            .is_some_and(|messages| !messages.is_empty()),
        "the idle parent receives the followup"
    );
}

#[test]
fn fork_seeds_the_completed_turn_prefix_and_stamps_depth() {
    let (seams, manager) = harness(Config {
        max_depth: 1,
        max_active: 8,
    });
    parent_live_and_dir(&seams);
    let prefix = vec![
        json!({ "type": "turn/start", "seq": 0 }),
        json!({ "type": "assistant/message", "seq": 1, "data": { "message": { "content": [
            { "type": "text", "text": "earlier work" }
        ] } } }),
        json!({ "type": "turn/end", "seq": 2, "data": { "reason": { "kind": "completed" } } }),
        json!({ "type": "user/message", "seq": 3 }),
    ];
    seams.script("parent-1", json!({ "delegationDepth": 0 }), 0, prefix);
    let request = StartRequest {
        provider: "fork".to_owned(),
        ..spawn_request("continuation")
    };
    let receipt = manager.start_local(&request).expect("the fork starts");

    let create = {
        let creates = seams.creates.lock().expect("creates lock");
        creates
            .iter()
            .find(|create| create.session_id == receipt.child_id)
            .cloned()
            .expect("the fork create")
    };
    // The 0.4 fork point inherits every event recorded at delegation
    // when no step is in progress (the trailing queued input stays in
    // the inherited log; the child's inbox is cleared after creation).
    let seed = create.seed.as_ref().expect("the fork seed");
    assert_eq!(seed.len(), 4, "{seed:?}");
    assert_eq!(
        seed.last().expect("the seed tail")["type"],
        json!("user/message")
    );
    assert_eq!(create.inherited_event_count, 4);
    assert_eq!(create.meta["parentSession"], json!("parent-1"));
    assert_eq!(create.meta["isSeeded"], json!(true));
    assert_eq!(create.meta["origin"], json!("subagent"));
    assert_eq!(create.meta["delegationDepth"], json!(1));
}

#[test]
fn fork_with_no_completed_turn_starts_empty() {
    let (seams, manager) = harness(Config {
        max_depth: 1,
        max_active: 8,
    });
    parent_live_and_dir(&seams);
    seams.script(
        "parent-1",
        json!({ "delegationDepth": 0 }),
        0,
        vec![json!({ "type": "turn/start", "seq": 0 })],
    );
    let request = StartRequest {
        provider: "fork".to_owned(),
        ..spawn_request("fresh")
    };
    let receipt = manager.start_local(&request).expect("the fork starts");

    let create = {
        let creates = seams.creates.lock().expect("creates lock");
        creates
            .iter()
            .find(|create| create.session_id == receipt.child_id)
            .cloned()
            .expect("the fork create")
    };
    // The parent is inside its first turn before any step boundary: the
    // inherited log keeps the turn/start (which locks the child's preset).
    let seed = create.seed.as_ref().expect("the open turn is inherited");
    assert_eq!(seed.len(), 1, "{seed:?}");
    assert_eq!(seed[0]["type"], json!("turn/start"));
    assert_eq!(create.inherited_event_count, 1);
    assert_eq!(create.meta["isSeeded"], json!(true));
}

#[test]
fn interrupt_requests_return_without_waiting() {
    let (seams, manager) = harness(Config {
        max_depth: 1,
        max_active: 8,
    });
    let receipt = start(&seams, &manager, &spawn_request("research"));

    manager
        .interrupt(
            &receipt.child_id,
            &InterruptAuthority::Ancestor {
                agent: "parent-1".to_owned(),
            },
        )
        .expect("the interrupt accepts");

    // Fire-and-return: the cancel signal is dispatched with the inbox
    // kept, and the caller already holds the acceptance.
    let cancels = seams.cancels.lock().expect("cancels lock").clone();
    assert_eq!(cancels.len(), 1);
    assert_eq!(cancels[0].0, receipt.child_id);
    assert_eq!(cancels[0].1, json!({ "kind": "parent" }));
    assert!(cancels[0].2, "local children keep their inbox");
}

#[test]
fn interrupt_rejects_the_three_unauthorized_shapes() {
    let (seams, manager) = harness(Config {
        max_depth: 1,
        max_active: 8,
    });
    let receipt = start(&seams, &manager, &spawn_request("research"));

    // (1) The authorizing ancestor is not live.
    seams.live.lock().expect("live lock").remove("parent-1");
    let error = manager
        .interrupt(
            &receipt.child_id,
            &InterruptAuthority::Ancestor {
                agent: "parent-1".to_owned(),
            },
        )
        .expect_err("the dead ancestor refuses");
    assert_eq!(error.code, "UNAUTHORIZED");
    assert!(
        error
            .message
            .contains("requires the exact live ancestor agent"),
        "{error}"
    );

    // (2) Self-interrupt.
    seams
        .live
        .lock()
        .expect("live lock")
        .insert("parent-1".to_owned());
    let error = manager
        .interrupt(
            &receipt.child_id,
            &InterruptAuthority::Ancestor {
                agent: receipt.child_id.clone(),
            },
        )
        .expect_err("self-interrupt refuses");
    assert!(error.message.contains("cannot interrupt itself"), "{error}");

    // (3) A trusted user authority is admitted without a parent claim
    // (dsh `{ kind: 'user' }`; Remote callers authorize on the target
    // Session before reaching the service).
    manager
        .interrupt(&receipt.child_id, &InterruptAuthority::User)
        .expect("the trusted user authority interrupts");

    // (4) A live ancestor that is not in the target's lineage.
    seams
        .live
        .lock()
        .expect("live lock")
        .insert("unrelated-agent".to_owned());
    let error = manager
        .interrupt(
            &receipt.child_id,
            &InterruptAuthority::Ancestor {
                agent: "unrelated-agent".to_owned(),
            },
        )
        .expect_err("the outsider refuses");
    assert!(
        error
            .message
            .contains("is not a live descendant of agent \"unrelated-agent\""),
        "{error}"
    );
}

#[test]
fn send_message_returns_delivery_confirmation() {
    let (seams, manager) = harness(Config {
        max_depth: 1,
        max_active: 8,
    });
    let receipt = start(&seams, &manager, &spawn_request("research"));

    // The child reports to its parent; the reply is the delivery
    // confirmation (the message id), not the answer.
    let message_id = manager
        .send_message(
            &receipt.child_id,
            "parent-1",
            &[json!({ "type": "text", "text": "a finding" })],
        )
        .expect("the delivery accepts");
    assert!(!message_id.is_empty(), "a fresh message id");
}

#[test]
fn child_to_parent_messages_use_the_relay_wording() {
    let (seams, manager) = harness(Config {
        max_depth: 1,
        max_active: 8,
    });
    let receipt = start(&seams, &manager, &spawn_request("research"));

    manager
        .send_message(
            &receipt.child_id,
            "parent-1",
            &[json!({ "type": "text", "text": "a finding" })],
        )
        .expect("the delivery accepts");

    let relay = {
        let steers = seams.steers.lock().expect("steers lock");
        steers
            .get("parent-1")
            .and_then(|messages| messages.first())
            .cloned()
            .expect("the relay")
    };
    let blocks = relay["content"].as_array().expect("content blocks");
    assert_eq!(
        blocks[0],
        json!({ "type": "text", "text": format!("Agent {} sent a message: ", receipt.name) })
    );
    assert_eq!(blocks[1], json!({ "type": "text", "text": "a finding" }));
    assert_eq!(
        relay["source"],
        json!({
            "kind": "agent-message",
            "form": "relay",
            "senderSessionId": receipt.child_id,
        })
    );
}

#[test]
fn external_children_refuse_followups_and_absent_children_cold_resume() {
    let (seams, manager) = harness(Config {
        max_depth: 1,
        max_active: 8,
    });
    parent_fixture(&seams);
    let external_run = ExternalRun {
        run_id: "run-1".to_owned(),
        result: Arc::new(Mutex::new(Some(SubagentResult {
            output: Vec::new(),
            structured: None,
            stop_reason: crate::domain::StopReason::Completed,
            diagnostic: None,
        }))),
        stop: Arc::new(|_cause| {}),
    };
    let run = external_run;
    manager
        .register_provider(Provider {
            name: "acp".to_owned(),
            capabilities: Capabilities {
                agent_options: false,
                agent_preset: false,
                output_schema: false,
                depth_limit: false,
            },
            inherits_parent_context: false,
            kind: ProviderKind::External {
                start: Arc::new(move |_request| {
                    let run = run.clone();
                    Ok(run)
                }),
            },
        })
        .expect("the external provider registers");
    let external = manager
        .start_external(&StartRequest {
            provider: "acp".to_owned(),
            label: "remote".to_owned(),
            ..spawn_request("remote")
        })
        .expect("the external starts");

    // The external execution has no local session: follow-ups refuse.
    let error = manager
        .send_message(
            "parent-1",
            &external.child_id,
            &[json!({ "type": "text", "text": "more" })],
        )
        .expect_err("external children are not continuable");
    assert_eq!(error.code, "NOT_CONTINUABLE");

    // An absent direct child cold-resumes from the persisted log; with
    // no persisted log the NOT_RESUMABLE family answers.
    let error = manager
        .send_message(
            "parent-1",
            "ghost-child",
            &[json!({ "type": "text", "text": "hello?" })],
        )
        .expect_err("a ghost is not resumable");
    assert_eq!(error.code, "NOT_RESUMABLE");
    assert!(
        error
            .message
            .contains("subagent \"ghost-child\" is unavailable"),
        "{error}"
    );
}

#[test]
fn list_agents_renders_children_descendants_and_the_empty_state() {
    let (seams, manager) = harness(Config {
        max_depth: 1,
        max_active: 8,
    });

    // The empty state renders the capacity line plus the root row.
    parent_fixture(&seams);
    let rows = manager
        .list_children("parent-1")
        .expect("the catalog reads");
    assert_eq!(rows, Vec::new());
    let empty = json!({
        "running": 0,
        "limit": 8,
        "agents": [crate::control::root_entry(false)],
    });
    assert_eq!(
        crate::control::render_list_agents(&empty),
        "Subagent capacity: running=0, limit=8\nlead [inactive] — root agent"
    );

    let first = manager
        .start_local(&spawn_request("research"))
        .expect("the first child starts");
    let second = manager
        .start_local(&spawn_request("review"))
        .expect("the second child starts");
    assert_eq!(first.name, "agent-1");
    assert_eq!(second.name, "agent-2");
    let rows = manager
        .list_descendants("parent-1")
        .expect("the tree lists");
    let mut agents = vec![crate::control::root_entry(false)];
    for row in &rows {
        if let Some(entry) = crate::control::list_agents_entry(row, false) {
            agents.push(entry);
        }
    }
    let value = json!({ "running": 0, "limit": 8, "agents": agents });
    assert_eq!(
        crate::control::render_list_agents(&value),
        "Subagent capacity: running=0, limit=8\n\
         lead [inactive] — root agent\n\
         agent-1 [inactive] — research\n\
         agent-2 [inactive] — review"
    );
}

#[test]
fn list_agents_emits_diagnostic_rows_and_live_status() {
    let (seams, manager) = harness(Config {
        max_depth: 1,
        max_active: 8,
    });
    // The parent catalog names a running continuable child (with a
    // grandchild whose catalog cannot be read) and an unknown mode.
    parent_live_and_dir(&seams);
    seams.script("parent-1", json!({ "delegationDepth": 0 }), 0, Vec::new());
    seams
        .appends
        .lock()
        .expect("appends lock")
        .entry("parent-1".to_owned())
        .or_default()
        .push((
            wire::CATALOG_EVENT.to_owned(),
            crate::catalog::local_row("running-child", 1, "live work", "agent-1"),
        ));
    seams
        .appends
        .lock()
        .expect("appends lock")
        .entry("parent-1".to_owned())
        .or_default()
        .push((
            wire::CATALOG_EVENT.to_owned(),
            json!({
                "version": 1, "childId": "odd-child", "childCreatedAt": 2,
                "mode": "unknown", "label": "legacy",
            }),
        ));
    seams
        .live
        .lock()
        .expect("live lock")
        .insert("running-child".to_owned());
    seams
        .statuses
        .lock()
        .expect("statuses lock")
        .insert("running-child".to_owned(), "running");
    // The running child's own catalog names a grandchild with no
    // observable log: the branch reports unavailable.
    seams.script(
        "running-child",
        json!({ "delegationDepth": 1 }),
        0,
        Vec::new(),
    );
    seams
        .appends
        .lock()
        .expect("appends lock")
        .entry("running-child".to_owned())
        .or_default()
        .push((
            wire::CATALOG_EVENT.to_owned(),
            crate::catalog::local_row("grand-child", 3, "deep work", "agent-2"),
        ));
    // The unknown-mode child's catalog IS readable: the traversal emits
    // the unsupported diagnostic and still descends (dsh list-children).
    seams.script("odd-child", json!({ "delegationDepth": 1 }), 0, Vec::new());

    let rows = manager
        .list_descendants("parent-1")
        .expect("the tree lists");
    let mut agents = vec![crate::control::root_entry(false)];
    for row in &rows {
        let running = match row {
            crate::control::Row::Child(child) => manager.is_running(&child.id),
            crate::control::Row::Diagnostic(_) => false,
        };
        if let Some(entry) = crate::control::list_agents_entry(row, running) {
            agents.push(entry);
        }
    }
    let value = json!({ "running": 1, "limit": 8, "agents": agents });
    let rendered = crate::control::render_list_agents(&value);
    assert!(
        rendered.contains("agent-1 [running] — live work"),
        "{rendered}"
    );
    assert!(
        rendered.contains("agent-1/agent-2 [unavailable]"),
        "{rendered}"
    );
    assert!(rendered.contains("odd-child [unsupported]"), "{rendered}");
}

#[test]
fn the_activation_pool_enforces_the_active_child_limit() {
    let (seams, manager) = harness(Config {
        max_depth: 1,
        max_active: 1,
    });
    start(&seams, &manager, &spawn_request("one"));
    let error = manager
        .start_local(&spawn_request("two"))
        .expect_err("the pool is full");
    assert_eq!(error.code, "ACTIVATION_LIMIT_REACHED");
    assert_eq!(
        error.message,
        "subagent limit reached (active child limit: 1); wait for an existing child to finish or complete this work with the current agents"
    );
}

#[test]
fn depth_caps_refuse_with_the_dsh_wording_and_context() {
    let (seams, manager) = harness(Config {
        max_depth: 1,
        max_active: 8,
    });
    parent_fixture(&seams);
    let mut request = spawn_request("deep");
    request.max_depth = Some(0);
    let error = manager
        .start_local(&request)
        .expect_err("depth zero forbids");
    assert_eq!(error.code, "DEPTH_LIMIT");
    assert_eq!(error.message, "subagent depth 1 exceeds maxDepth 0");
}

#[test]
fn numeric_maxdepth_requires_the_depthlimit_capability() {
    let (seams, manager) = harness(Config {
        max_depth: 1,
        max_active: 8,
    });
    parent_fixture(&seams);
    let seed: crate::manager::SeedFn = Arc::new(|_seams, _parent, _cwd| Ok(None));
    manager
        .register_provider(Provider {
            name: "no-depth".to_owned(),
            capabilities: Capabilities {
                agent_options: false,
                agent_preset: false,
                output_schema: false,
                depth_limit: false,
            },
            inherits_parent_context: false,
            kind: ProviderKind::Local { seed },
        })
        .expect("the limited provider registers");
    let mut request = spawn_request("bounded");
    request.provider = "no-depth".to_owned();
    request.max_depth = Some(2);
    let error = manager.start_local(&request).expect_err("no depthLimit");
    assert_eq!(error.code, "UNSUPPORTED_CAPABILITY");
    assert!(
        error
            .message
            .contains("does not support the \"depthLimit\" capability"),
        "{error}"
    );
}

#[test]
fn preset_selection_gates_on_provider_capability() {
    let (seams, manager) = harness(Config {
        max_depth: 1,
        max_active: 8,
    });
    parent_live_and_dir(&seams);
    seams.script(
        "parent-1",
        json!({ "delegationDepth": 0 }),
        0,
        vec![json!({ "type": "turn/start", "seq": 0 })],
    );

    // The fork inherits the parent context, so an independent selection
    // refuses even though the spawn twin accepts it.
    let mut fork_request = StartRequest {
        provider: "fork".to_owned(),
        ..spawn_request("inherit")
    };
    fork_request.agent_preset = Some("auto".to_owned());
    let error = manager
        .start_local(&fork_request)
        .expect_err("the fork refuses independent presets");
    assert_eq!(error.code, "UNSUPPORTED_CAPABILITY");
    assert!(
        error
            .message
            .contains("does not support independent agent preset selection"),
        "{error}"
    );

    // The spawn twin accepts the selection and records the durable
    // preset event before the descriptor.
    let mut independent = spawn_request("independent");
    independent.agent_preset = Some("auto".to_owned());
    let receipt = manager
        .start_local(&independent)
        .expect("the spawn accepts the preset");
    let child_rows = seams.appended(&receipt.child_id);
    let kinds: Vec<&str> = child_rows.iter().map(|(kind, _)| kind.as_str()).collect();
    assert_eq!(
        kinds,
        [wire::PRESET_SELECTED_EVENT, wire::DESCRIPTOR_EVENT],
        "{child_rows:?}"
    );
    assert_eq!(child_rows[0].1, json!({ "agentPreset": "auto" }));
}

#[test]
fn cold_resume_requires_the_preset_projection() {
    let (seams, manager) = harness(Config {
        max_depth: 1,
        max_active: 8,
    });
    // A persisted child whose own log shows an independent preset
    // selection ahead of its descriptor (the materialization order).
    let descriptor = crate::descriptor::snapshot(&crate::descriptor::ContinuableDescriptor {
        provider: "spawn".to_owned(),
        label: "earlier".to_owned(),
        agent_provider: None,
        agent_model: None,
        agent_reasoning_effort: None,
        persona: None,
        tool_filter: None,
    });
    seams.script(
        "persisted-child",
        json!({ "parentSession": "parent-1", "delegationDepth": 1 }),
        0,
        vec![
            json!({ "type": wire::PRESET_SELECTED_EVENT, "seq": 0, "data": { "agentPreset": "auto" } }),
            json!({ "type": wire::DESCRIPTOR_EVENT, "seq": 1, "data": descriptor }),
        ],
    );
    parent_fixture(&seams);

    // The independently-selected preset without its projection refuses
    // the NOT_RESUMABLE family wording.
    let error = manager
        .send_message(
            "parent-1",
            "persisted-child",
            &[json!({ "type": "text", "text": "continue" })],
        )
        .expect_err("the projection is required");
    assert_eq!(error.code, "NOT_RESUMABLE");
    assert!(
        error
            .message
            .contains("has no agent preset projection for restoration"),
        "{error}"
    );

    // With the projection state present the cold resume adopts the log
    // and delivers the waiting turn.
    seams.projections.lock().expect("projections lock").insert(
        ("persisted-child".to_owned(), "agentPreset".to_owned()),
        json!("auto"),
    );
    manager
        .send_message(
            "parent-1",
            "persisted-child",
            &[json!({ "type": "text", "text": "continue" })],
        )
        .expect("the projection restores the resume");
    let resumed = seams.resumed.lock().expect("resumed lock");
    assert_eq!(resumed.len(), 1);
    assert_eq!(resumed[0].0, "persisted-child");
}

#[test]
fn delegated_children_pin_never_approval_and_record_delegation() {
    let (seams, manager) = harness(Config {
        max_depth: 1,
        max_active: 8,
    });
    // The parent's log carries the current preset and an explicit
    // sandbox override; the approval capability is composed.
    parent_live_and_dir(&seams);
    seams.script(
        "parent-1",
        json!({ "delegationDepth": 0 }),
        0,
        vec![
            json!({ "type": "sandbox/mode", "seq": 0, "data": { "mode": "workspace-write" } }),
            json!({ "type": "permission/preset", "seq": 1, "data": { "preset": "auto" } }),
        ],
    );
    *seams.approval.lock().expect("approval lock") = true;
    let receipt = manager
        .start_local(&spawn_request("research"))
        .expect("the child starts");

    // The child's creation window records the delegation verbatim, in
    // the dsh event order: sandbox mode, pinned never approval, preset.
    let child_rows = seams.appended(&receipt.child_id);
    let delegated: Vec<(&str, Value)> = child_rows
        .iter()
        .filter(|(kind, _)| {
            [
                wire::SANDBOX_MODE_EVENT,
                wire::APPROVAL_POLICY_EVENT,
                wire::PERMISSION_PRESET_EVENT,
            ]
            .contains(&kind.as_str())
        })
        .map(|(kind, data)| (kind.as_str(), data.clone()))
        .collect();
    assert_eq!(
        delegated,
        [
            (
                wire::SANDBOX_MODE_EVENT,
                json!({ "mode": "workspace-write", "source": "delegation" })
            ),
            (
                wire::APPROVAL_POLICY_EVENT,
                json!({ "policy": "never", "source": "delegation" })
            ),
            (wire::PERMISSION_PRESET_EVENT, json!({ "preset": "auto" })),
        ]
    );
}

/// The provider settle event writes the external run's result cell and
/// settles the activation (the M3 ACP bridge's return leg).
#[test]
fn external_settlement_records_the_result_and_ends_the_probe() {
    let (seams, manager) = harness(Config {
        max_depth: 1,
        max_active: 8,
    });
    parent_fixture(&seams);
    let cell: Arc<Mutex<Option<SubagentResult>>> = Arc::new(Mutex::new(None));
    let start_cell = Arc::clone(&cell);
    manager
        .register_provider(Provider::external(
            "acp",
            Capabilities {
                agent_options: false,
                agent_preset: false,
                output_schema: false,
                depth_limit: false,
            },
            false,
            Arc::new(move |_request| {
                Ok(ExternalRun {
                    run_id: "run-7".to_owned(),
                    result: Arc::clone(&start_cell),
                    stop: Arc::new(|_cause| {}),
                })
            }),
        ))
        .expect("the external provider registers");
    let external = manager
        .start_external(&StartRequest {
            provider: "acp".to_owned(),
            label: "remote".to_owned(),
            ..spawn_request("remote")
        })
        .expect("the external starts");
    assert!(manager.descendants_progressing("parent-1"));
    let settled = manager.external_settled(
        "run-7",
        SubagentResult {
            output: vec![json!({ "type": "text", "text": "done" })],
            structured: None,
            stop_reason: crate::domain::StopReason::Completed,
            diagnostic: None,
        },
    );
    assert!(settled, "the live run settles");
    assert!(
        cell.lock().expect("cell lock").is_some(),
        "the result cell is written"
    );
    assert!(
        !manager.descendants_progressing("parent-1"),
        "a settled external run stops progressing"
    );
    let _ = external;
}

/// The close drain disposes every descendant child-first: local children
/// cancel then dispose their scope, external children are stopped.
#[test]
fn drain_descendants_disposes_local_and_stops_external_children() {
    let (seams, manager) = harness(Config {
        max_depth: 2,
        max_active: 8,
    });
    parent_fixture(&seams);
    let first = manager
        .start_local(&spawn_request("research"))
        .expect("the first child starts");
    let second = manager
        .start_local(&spawn_request("review"))
        .expect("the second child starts");
    manager
        .drain_descendants(&["parent-1".to_owned()])
        .expect("the drain succeeds");
    let disposed = seams.disposes.lock().expect("disposes lock").clone();
    assert_eq!(disposed.len(), 2, "every child is disposed: {disposed:?}");
    assert!(disposed.contains(&first.child_id));
    assert!(disposed.contains(&second.child_id));
    let cancels = seams.cancels.lock().expect("cancels lock").clone();
    assert_eq!(cancels.len(), 2, "each local child is cancelled first");
    assert!(!manager.descendants_progressing("parent-1"));
}

/// The external provider gate: a provider with no start-time
/// capabilities refuses agentOptions, an independent preset, an output
/// schema, and a numeric depth; the provider-managed depth passes.
#[test]
fn external_start_gates_every_unsupported_capability() {
    let (seams, manager) = harness(Config {
        max_depth: 1,
        max_active: 8,
    });
    parent_fixture(&seams);
    manager
        .register_provider(Provider::external(
            "acp".to_owned(),
            Capabilities {
                agent_options: false,
                agent_preset: false,
                output_schema: false,
                depth_limit: false,
            },
            false,
            Arc::new(|_request| {
                Ok(ExternalRun {
                    run_id: "run-cap".to_owned(),
                    result: Arc::new(Mutex::new(None)),
                    stop: Arc::new(|_cause| {}),
                })
            }),
        ))
        .expect("the external provider registers");
    let base = StartRequest {
        provider: "acp".to_owned(),
        ..spawn_request("remote")
    };
    let mut options = base.clone();
    options.route.provider = Some("alpha".to_owned());
    let error = manager.start_external(&options).expect_err("agentOptions");
    assert_eq!(error.code, "UNSUPPORTED_CAPABILITY");
    assert!(
        error.message.contains("\"agentOptions\""),
        "{}",
        error.message
    );
    let mut preset = base.clone();
    preset.agent_preset = Some("research".to_owned());
    let error = manager.start_external(&preset).expect_err("preset");
    assert!(
        error.message.contains("independent agent preset selection"),
        "{}",
        error.message
    );
    let mut structured = base.clone();
    structured.output_schema = Some(json!({ "type": "object" }));
    let error = manager
        .start_external(&structured)
        .expect_err("outputSchema");
    assert!(
        error.message.contains("\"outputSchema\""),
        "{}",
        error.message
    );
    let mut numeric = base.clone();
    numeric.max_depth = Some(1);
    let error = manager.start_external(&numeric).expect_err("depthLimit");
    assert!(
        error.message.contains("\"depthLimit\""),
        "{}",
        error.message
    );
    manager
        .start_external(&base)
        .expect("the provider-managed depth passes");
}

/// A targeted interrupt stops exactly one external run: the settled
/// sibling is untouched.
#[test]
fn interrupting_one_external_child_leaves_the_other_running() {
    let (seams, manager) = harness(Config {
        max_depth: 2,
        max_active: 8,
    });
    parent_fixture(&seams);
    let counter = Arc::new(std::sync::atomic::AtomicU64::new(0));
    let stops: Arc<Mutex<Vec<String>>> = Arc::new(Mutex::new(Vec::new()));
    let provider_counter = Arc::clone(&counter);
    let provider_stops = Arc::clone(&stops);
    manager
        .register_provider(Provider::external(
            "acp".to_owned(),
            Capabilities {
                agent_options: false,
                agent_preset: false,
                output_schema: false,
                depth_limit: false,
            },
            false,
            Arc::new(move |_request| {
                let number =
                    provider_counter.fetch_add(1, std::sync::atomic::Ordering::Relaxed) + 1;
                let run_id = format!("run-{number}");
                let stop_id = run_id.clone();
                let stops = Arc::clone(&provider_stops);
                Ok(ExternalRun {
                    run_id,
                    result: Arc::new(Mutex::new(None)),
                    stop: Arc::new(move |_cause| {
                        stops.lock().expect("stops lock").push(stop_id.clone());
                    }),
                })
            }),
        ))
        .expect("the external provider registers");
    let first = manager
        .start_external(&StartRequest {
            provider: "acp".to_owned(),
            ..spawn_request("one")
        })
        .expect("the first external starts");
    let second = manager
        .start_external(&StartRequest {
            provider: "acp".to_owned(),
            ..spawn_request("two")
        })
        .expect("the second external starts");
    assert!(manager.descendants_progressing("parent-1"));
    let settled = manager.external_settled(
        "run-1",
        SubagentResult {
            output: vec![json!({ "type": "text", "text": "done" })],
            structured: None,
            stop_reason: crate::domain::StopReason::Completed,
            diagnostic: None,
        },
    );
    assert!(settled, "the first external settles");
    manager
        .interrupt(
            &second.child_id,
            &InterruptAuthority::Ancestor {
                agent: "parent-1".to_owned(),
            },
        )
        .expect("the second external interrupts");
    assert_eq!(*stops.lock().expect("stops lock"), vec!["run-2".to_owned()]);
    let _ = first;
}

/// A settlement that reaches the manager before its activation exists is
/// parked and applied on registration (the bridge worker can settle
/// before the START reply is consumed).
#[test]
fn an_early_external_settlement_is_applied_on_registration() {
    let (seams, manager) = harness(Config {
        max_depth: 2,
        max_active: 8,
    });
    parent_fixture(&seams);
    let run_id = "run-early";
    let accepted = manager.external_settled(
        run_id,
        SubagentResult {
            output: vec![json!({ "type": "text", "text": "early" })],
            structured: None,
            stop_reason: crate::domain::StopReason::Completed,
            diagnostic: None,
        },
    );
    assert!(accepted, "an early settlement is accepted, not dropped");
    let cell: Arc<Mutex<Option<SubagentResult>>> = Arc::new(Mutex::new(None));
    let start_cell = Arc::clone(&cell);
    manager
        .register_provider(Provider::external(
            "acp".to_owned(),
            Capabilities {
                agent_options: false,
                agent_preset: false,
                output_schema: false,
                depth_limit: false,
            },
            false,
            Arc::new(move |_request| {
                Ok(ExternalRun {
                    run_id: run_id.to_owned(),
                    result: Arc::clone(&start_cell),
                    stop: Arc::new(|_cause| {}),
                })
            }),
        ))
        .expect("the external provider registers");
    let receipt = manager
        .start_external(&StartRequest {
            provider: "acp".to_owned(),
            ..spawn_request("early")
        })
        .expect("the early run starts");
    assert!(
        cell.lock().expect("cell lock").is_some(),
        "the parked settlement writes the result cell"
    );
    assert!(
        !manager.descendants_progressing("parent-1"),
        "the settled run stops progressing"
    );
    let delivered = seams
        .followups
        .lock()
        .expect("followups lock")
        .get("parent-1")
        .is_some_and(|messages| !messages.is_empty());
    assert!(delivered, "the settlement notice reaches the idle parent");
    let ended = seams
        .lifecycle
        .lock()
        .expect("lifecycle lock")
        .iter()
        .any(|(event, payload)| event == wire::EVENT_END && payload["provider"] == json!("acp"));
    assert!(ended, "the end edge follows the early settlement");
    let _ = receipt;
}
/// A cold-resumed child keeps its delegated identity: dsh registers the
/// `subagent:delegation` statement on the child realm's creation context,
/// so the persisted `origin: "subagent"` header — not resident membership
/// — is what the filter must read. A resident-only filter drops the
/// statement the moment the activation settles, and a resumed child then
/// runs as a top-level agent without the fixed-scope instruction.
#[test]
fn a_cold_resumed_child_keeps_its_delegated_identity() {
    let (seams, manager) = harness(Config {
        max_depth: 1,
        max_active: 8,
    });
    parent_fixture(&seams);
    // A child that settled before this process existed: it is in neither
    // the resident map nor any activation pool, and only the persisted
    // header records its delegation origin.
    seams.script(
        "child-cold",
        json!({ "delegationDepth": 1, "origin": "subagent", "parentSession": "parent-1" }),
        0,
        Vec::new(),
    );
    assert!(
        manager.is_delegated_child("child-cold"),
        "the persisted origin marks the delegation, not residency"
    );

    // A top-level session's header carries no origin and it is not
    // resident: the statement must stay empty.
    seams.script("plain", json!({ "delegationDepth": 0 }), 0, Vec::new());
    assert!(
        !manager.is_delegated_child("plain"),
        "a top-level session is not a delegated child"
    );

    // An unreadable session knows nothing and answers false (never
    // fabricate the delegation statement from a refused read).
    assert!(
        !manager.is_delegated_child("ghost"),
        "a refused observation answers false"
    );
}

/// Caller delivery suppresses the parent settlement notice, exposes the
/// activation result cell, and disposes the residency exactly once.
#[test]
fn caller_delivery_collects_the_result_without_a_parent_notice() {
    let (seams, manager) = harness(Config {
        max_depth: 1,
        max_active: 8,
    });
    parent_fixture(&seams);
    let mut request = spawn_request("caller-child");
    request.delivery = crate::manager::DeliveryMode::Caller;
    let receipt = manager
        .start_local(&request)
        .expect("the caller child starts");
    // The result-delivery guidance is suppressed for caller children; the
    // task still carries the agent-message prefix and relay source.
    let followup = seams
        .followups
        .lock()
        .expect("followups lock")
        .get(&receipt.child_id)
        .and_then(|messages| messages.first())
        .cloned()
        .expect("initial prompt delivered");
    let texts: Vec<String> = followup["content"]
        .as_array()
        .expect("content blocks")
        .iter()
        .filter_map(|block| block["text"].as_str().map(str::to_owned))
        .collect();
    assert_eq!(texts, vec!["Agent lead sent a message: ", "the task"]);
    assert_eq!(
        followup["source"],
        json!({
            "kind": "agent-message",
            "form": "relay",
            "senderSessionId": "parent-1",
        })
    );
    assert!(
        manager
            .activation_result(&receipt.child_id)
            .expect("pending result")
            .is_none()
    );
    script_child_epoch(
        &seams,
        &receipt.child_id,
        vec![
            json!({ "type": "assistant/message", "data": { "message": { "content": [
                { "type": "text", "text": "caller result" }
            ] } } }),
            json!({ "type": "turn/end", "data": { "reason": { "kind": "completed" } } }),
        ],
    );
    manager.settle_child(&receipt.child_id);
    assert!(
        seams
            .followups
            .lock()
            .expect("followups lock")
            .get("parent-1")
            .is_none(),
        "caller delivery must not notify the parent"
    );
    assert!(
        seams
            .steers
            .lock()
            .expect("steers lock")
            .get("parent-1")
            .is_none(),
        "caller delivery must not steer the parent"
    );
    let result = manager
        .activation_result(&receipt.child_id)
        .expect("result cell")
        .expect("settled result");
    assert_eq!(result.stop_reason, crate::domain::StopReason::Completed);
    assert_eq!(result.output[0]["text"], json!("caller result"));
    manager
        .dispose_activation(&receipt.child_id)
        .expect("dispose");
    let disposed = seams.disposes.lock().expect("disposes lock").clone();
    assert!(
        disposed.contains(&receipt.child_id),
        "caller dispose must dispose the settled local handle: {disposed:?}"
    );
    let _ = manager.activation_result(&receipt.child_id).unwrap_err();
    assert!(manager.provider_exists("spawn"));
    assert!(!manager.provider_exists("missing"));
}

/// Forced disposal of a running child closes the lifecycle pair with one
/// `subagent/end` edge carrying the aborted result.
#[test]
fn forced_dispose_emits_the_terminal_edge() {
    let (seams, manager) = harness(Config {
        max_depth: 1,
        max_active: 8,
    });
    parent_fixture(&seams);
    let mut request = spawn_request("forced-dispose-child");
    request.delivery = crate::manager::DeliveryMode::Caller;
    let receipt = manager.start_local(&request).expect("the child starts");
    manager
        .dispose_activation(&receipt.child_id)
        .expect("dispose");
    let lifecycle = seams.lifecycle.lock().expect("lifecycle lock").clone();
    let ends: Vec<Value> = lifecycle
        .iter()
        .filter(|(event, _)| event == wire::EVENT_END)
        .map(|(_, payload)| payload.clone())
        .collect();
    assert_eq!(ends.len(), 1, "one terminal edge per activation");
    assert_eq!(ends[0]["id"], json!(receipt.child_id));
    assert_eq!(ends[0]["stopReason"], json!("aborted"));
}

/// A failed initial submission rolls the activation back: the pool slot,
/// residency, and caller-result cell are released and the child disposed.
#[test]
fn failed_initial_submission_rolls_back_the_activation() {
    let (seams, manager) = harness(Config {
        max_depth: 1,
        max_active: 1,
    });
    parent_fixture(&seams);
    *seams.fail_followup.lock().expect("fail followup lock") = true;
    let mut request = spawn_request("followup-failure");
    request.child_id = Some("followup-failure".to_owned());
    request.delivery = crate::manager::DeliveryMode::Caller;
    let error = manager
        .start_local(&request)
        .expect_err("the followup failure refuses the start");
    assert_eq!(error.code, "PARENT_UNAVAILABLE");
    assert!(
        seams
            .disposes
            .lock()
            .expect("disposes lock")
            .contains(&"followup-failure".to_owned()),
        "the unpublished child handle is disposed"
    );
    assert_eq!(
        manager
            .activation_result("followup-failure")
            .expect_err("the caller result cell is dropped")
            .code,
        "UNKNOWN_ACTIVATION"
    );
    *seams.fail_followup.lock().expect("fail followup lock") = false;
    let mut next = spawn_request("after-followup-failure");
    next.child_id = Some("after-followup-failure".to_owned());
    assert!(
        manager.start_local(&next).is_ok(),
        "the failed start returns its max_active=1 pool slot"
    );
}

/// A catalog-append failure after initial acceptance also rolls back the
/// activation, cancelling and disposing the already-accepted child.
#[test]
fn failed_catalog_append_rolls_back_the_activation() {
    let (seams, manager) = harness(Config {
        max_depth: 1,
        max_active: 1,
    });
    parent_fixture(&seams);
    *seams.fail_catalog.lock().expect("fail catalog lock") = true;
    let mut request = spawn_request("catalog-failure");
    request.child_id = Some("catalog-failure".to_owned());
    request.delivery = crate::manager::DeliveryMode::Caller;
    let error = manager
        .start_local(&request)
        .expect_err("the catalog failure refuses the start");
    assert_eq!(error.code, "CATALOG_UNAVAILABLE");
    assert!(
        seams
            .cancels
            .lock()
            .expect("cancels lock")
            .iter()
            .any(|(id, _, _)| id == "catalog-failure"),
        "the already-accepted child is cancelled"
    );
    assert!(
        seams
            .disposes
            .lock()
            .expect("disposes lock")
            .contains(&"catalog-failure".to_owned()),
        "the already-accepted child is disposed"
    );
    assert_eq!(
        manager
            .activation_result("catalog-failure")
            .expect_err("the caller result cell is dropped")
            .code,
        "UNKNOWN_ACTIVATION"
    );
    *seams.fail_catalog.lock().expect("fail catalog lock") = false;
    let mut next = spawn_request("after-catalog-failure");
    next.child_id = Some("after-catalog-failure".to_owned());
    assert!(
        manager.start_local(&next).is_ok(),
        "the failed start returns its max_active=1 pool slot"
    );
}

#[test]
fn structured_child_mounts_and_disposes_the_scoped_tool() {
    let (seams, manager) = harness(Config {
        max_depth: 1,
        max_active: 8,
    });
    let schema = json!({
        "type": "object",
        "properties": { "answer": { "type": "integer" } },
        "required": ["answer"],
        "additionalProperties": false,
    });
    let mut request = spawn_request("structured");
    request.output_schema = Some(schema.clone());
    request.delivery = crate::manager::DeliveryMode::Caller;
    let receipt = start(&seams, &manager, &request);
    assert_eq!(
        seams
            .registered_structured
            .lock()
            .expect("registered structured lock")
            .as_slice(),
        &[(receipt.child_id.clone(), schema)],
        "the child starts with its own structured_output tool mounted"
    );
    manager
        .dispose_activation(&receipt.child_id)
        .expect("the caller activation disposes");
    assert!(
        seams
            .unregistered_structured
            .lock()
            .expect("unregistered structured lock")
            .contains(&receipt.child_id),
        "disposing the activation withdraws the scoped tool"
    );
}

#[test]
fn failed_structured_tool_registration_rolls_back_the_child() {
    let (seams, manager) = harness(Config {
        max_depth: 1,
        max_active: 8,
    });
    parent_fixture(&seams);
    *seams
        .fail_structured_register
        .lock()
        .expect("fail structured register lock") = true;
    let mut request = spawn_request("structured-failure");
    request.child_id = Some("structured-failure".to_owned());
    request.output_schema = Some(json!({ "type": "object" }));
    request.delivery = crate::manager::DeliveryMode::Caller;
    let error = manager
        .start_local(&request)
        .expect_err("the registration refusal fails the start");
    assert_eq!(error.code, "TOOLS_UNAVAILABLE");
    assert!(
        seams
            .disposes
            .lock()
            .expect("disposes lock")
            .contains(&"structured-failure".to_owned()),
        "the materialized child is disposed on rollback"
    );
    assert!(
        manager.structured_runtime("structured-failure").is_none(),
        "no structured runtime remains resident"
    );
    assert_eq!(
        manager
            .activation_result("structured-failure")
            .expect_err("the caller result cell is dropped")
            .code,
        "UNKNOWN_ACTIVATION"
    );
}

#[test]
fn drain_descendants_unregisters_structured_children() {
    let (seams, manager) = harness(Config {
        max_depth: 1,
        max_active: 8,
    });
    parent_fixture(&seams);
    let mut request = spawn_request("structured-drain");
    request.output_schema = Some(json!({ "type": "object" }));
    let receipt = manager
        .start_local(&request)
        .expect("the structured child starts");
    manager
        .drain_descendants(&["parent-1".to_owned()])
        .expect("the drain completes");
    assert!(
        seams
            .unregistered_structured
            .lock()
            .expect("unregistered structured lock")
            .contains(&receipt.child_id),
        "the close drain withdraws the structured child's scoped tool"
    );
}

#[test]
fn dispose_activation_reports_a_structured_tool_unregister_failure() {
    let (seams, manager) = harness(Config {
        max_depth: 1,
        max_active: 8,
    });
    parent_fixture(&seams);
    let mut request = spawn_request("structured-unregister-failure");
    request.output_schema = Some(json!({ "type": "object" }));
    let receipt = manager
        .start_local(&request)
        .expect("the structured child starts");
    *seams
        .fail_structured_unregister
        .lock()
        .expect("fail structured unregister lock") = true;
    let error = manager
        .dispose_activation(&receipt.child_id)
        .expect_err("the cleanup refusal surfaces");
    assert_eq!(error.code, "DRAIN_FAILED");
    assert!(
        error.message.contains(&receipt.child_id)
            && error.message.contains("structured tool unregister"),
        "the failure names the child and the failed cleanup: {}",
        error.message
    );
}

#[test]
fn list_children_advances_the_catalog_fold_from_the_cached_tail() {
    let (seams, manager) = harness(Config {
        max_depth: 1,
        max_active: 8,
    });
    parent_fixture(&seams);
    seams
        .appends
        .lock()
        .expect("appends lock")
        .entry("parent-1".to_owned())
        .or_default()
        .push((
            wire::CATALOG_EVENT.to_owned(),
            crate::catalog::local_row("child-a", 1, "first", "agent-3"),
        ));
    let rows = manager
        .list_children("parent-1")
        .expect("the first catalog read succeeds");
    assert_eq!(
        rows.iter().map(|row| row.id.as_str()).collect::<Vec<_>>(),
        vec!["child-a"]
    );

    seams
        .appends
        .lock()
        .expect("appends lock")
        .entry("parent-1".to_owned())
        .or_default()
        .push((
            wire::CATALOG_EVENT.to_owned(),
            crate::catalog::local_row("child-b", 2, "second", "agent-4"),
        ));
    let rows = manager
        .list_children("parent-1")
        .expect("the incremental catalog read succeeds");
    assert_eq!(
        rows.iter().map(|row| row.id.as_str()).collect::<Vec<_>>(),
        vec!["child-a", "child-b"]
    );
    let starts: Vec<(String, u64)> = seams
        .observe_starts
        .lock()
        .expect("observe starts lock")
        .iter()
        .filter(|(id, _)| id == "parent-1")
        .cloned()
        .collect();
    assert_eq!(
        starts,
        vec![("parent-1".to_owned(), 0), ("parent-1".to_owned(), 1)],
        "the second listing observes only the appended tail"
    );
}

#[test]
fn list_children_resets_when_the_observed_log_is_rewritten() {
    let (seams, manager) = harness(Config {
        max_depth: 1,
        max_active: 8,
    });
    parent_live_and_dir(&seams);
    seams.script(
        "parent-1",
        json!({ "delegationDepth": 0 }),
        0,
        vec![
            json!({
                "type": wire::CATALOG_EVENT,
                "seq": 0,
                "data": crate::catalog::local_row("old-a", 1, "old a", "agent-5"),
            }),
            json!({
                "type": wire::CATALOG_EVENT,
                "seq": 1,
                "data": crate::catalog::local_row("old-b", 2, "old b", "agent-6"),
            }),
        ],
    );
    let rows = manager
        .list_children("parent-1")
        .expect("the first catalog read succeeds");
    assert_eq!(rows.len(), 2);

    // A rewritten log with a lower total replaces the cached fold.
    seams.script(
        "parent-1",
        json!({ "delegationDepth": 0 }),
        0,
        vec![json!({
            "type": wire::CATALOG_EVENT,
            "seq": 0,
            "data": crate::catalog::local_row("fresh", 3, "fresh", "agent-7"),
        })],
    );
    let rows = manager
        .list_children("parent-1")
        .expect("the reset catalog read succeeds");
    assert_eq!(
        rows.iter().map(|row| row.id.as_str()).collect::<Vec<_>>(),
        vec!["fresh"]
    );
    let starts: Vec<u64> = seams
        .observe_starts
        .lock()
        .expect("observe starts lock")
        .iter()
        .filter(|(id, _)| id == "parent-1")
        .map(|(_, start)| *start)
        .collect();
    assert_eq!(
        starts,
        vec![0, 2, 0],
        "the stale tail probe is followed by a fresh read from zero"
    );
}

#[test]
fn list_children_resets_when_the_header_changes_at_the_same_total() {
    let (seams, manager) = harness(Config {
        max_depth: 1,
        max_active: 8,
    });
    seams.script(
        "parent-1",
        json!({ "delegationDepth": 1 }),
        0,
        vec![json!({
            "type": wire::CATALOG_EVENT,
            "seq": 0,
            "data": crate::catalog::local_row("child-a", 1, "child", "agent-8"),
        })],
    );
    manager
        .list_children("parent-1")
        .expect("the first catalog read succeeds");
    seams.script(
        "parent-1",
        json!({ "delegationDepth": 2 }),
        0,
        vec![json!({
            "type": wire::CATALOG_EVENT,
            "seq": 0,
            "data": crate::catalog::local_row("child-a", 1, "child", "agent-9"),
        })],
    );
    manager
        .list_children("parent-1")
        .expect("the header-changed catalog resets");

    let starts: Vec<u64> = seams
        .observe_starts
        .lock()
        .expect("observe starts lock")
        .iter()
        .filter(|(id, _)| id == "parent-1")
        .map(|(_, start)| *start)
        .collect();
    assert_eq!(starts, vec![0, 1, 0]);
}

#[test]
fn list_children_resets_when_the_stored_revision_changes() {
    let (seams, manager) = harness(Config {
        max_depth: 1,
        max_active: 8,
    });
    seams.script(
        "parent-1",
        json!({ "delegationDepth": 0 }),
        0,
        vec![json!({
            "type": wire::CATALOG_EVENT,
            "seq": 0,
            "data": crate::catalog::local_row("child-a", 1, "child", "agent-10"),
        })],
    );
    seams
        .revisions
        .lock()
        .expect("revisions lock")
        .insert("parent-1".to_owned(), "rev-1".to_owned());
    manager
        .list_children("parent-1")
        .expect("the first catalog read succeeds");
    seams
        .revisions
        .lock()
        .expect("revisions lock")
        .insert("parent-1".to_owned(), "rev-2".to_owned());
    manager
        .list_children("parent-1")
        .expect("the revision-changed catalog resets");

    let starts: Vec<u64> = seams
        .observe_starts
        .lock()
        .expect("observe starts lock")
        .iter()
        .filter(|(id, _)| id == "parent-1")
        .map(|(_, start)| *start)
        .collect();
    assert_eq!(starts, vec![0, 1, 0]);
}

#[test]
fn list_children_preserves_the_tail_error_when_the_snapshot_fails() {
    let (seams, manager) = harness(Config {
        max_depth: 1,
        max_active: 8,
    });
    seams.script(
        "parent-1",
        json!({ "delegationDepth": 0 }),
        0,
        vec![json!({
            "type": wire::CATALOG_EVENT,
            "seq": 0,
            "data": crate::catalog::local_row("child-a", 1, "child", "agent-11"),
        })],
    );
    manager
        .list_children("parent-1")
        .expect("the initial catalog read succeeds");
    seams
        .scripted
        .lock()
        .expect("scripted lock")
        .remove("parent-1");

    let error = manager
        .list_children("parent-1")
        .expect_err("both the tail and snapshot reads fail");
    assert_eq!(error.code, "SUBAGENT_CONTROL_QUERY_UNAVAILABLE");
    assert!(
        error.message.contains("tail observation failed"),
        "{error:?}"
    );
    assert!(error.message.contains("no session parent-1"), "{error:?}");
}

#[test]
fn the_fork_point_excludes_the_step_in_progress() {
    let events = vec![
        json!({ "type": "turn/start", "seq": 0 }),
        json!({ "type": "assistant/message", "seq": 1 }),
        json!({ "type": "step/start", "seq": 2 }),
        json!({ "type": "tool/call", "seq": 3 }),
        json!({ "type": "step/end", "seq": 4 }),
        json!({ "type": "assistant/message", "seq": 5 }),
        json!({ "type": "step/start", "seq": 6 }),
        json!({ "type": "assistant/message", "seq": 7 }),
    ];
    let seed = crate::plugin_shell::providers::fork_point(&events).expect("the open step prefix");
    assert_eq!(seed.len(), 6, "{seed:?}");
    assert_eq!(seed.last().expect("tail")["seq"], json!(5));
    // A closed turn and a completed last step inherit the whole log.
    let closed = vec![
        json!({ "type": "turn/start", "seq": 0 }),
        json!({ "type": "step/start", "seq": 1 }),
        json!({ "type": "step/end", "seq": 2 }),
    ];
    assert_eq!(
        crate::plugin_shell::providers::fork_point(&closed)
            .expect("the whole closed log")
            .len(),
        3
    );
    assert!(crate::plugin_shell::providers::fork_point(&[]).is_none());
}
