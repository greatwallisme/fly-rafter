//! Built-in command handler tests over a scripted host seam: every
//! service call the five commands make is answered from a per-method
//! queue, and every append/emit is captured for assertion.

use std::collections::VecDeque;
use std::sync::Mutex;

use fr_commands::builtins;
use fr_commands::builtins::compact;
use fr_commands::execute::Executor;
use fr_commands::registry::{Registry, duplicate_global};
use fr_commands::service;
use fr_commands::types::{CommandDefinition, CommandExecution, CommandHost, CommandResult};
use fr_wire::services::{
    agent, attachments, commands, compaction, goals, permission_presets, plan_mode,
};
use serde_json::{Value, json};

/// One scripted service reply queue keyed by `(service, method)`.
type ReplyQueue = VecDeque<((String, u32), Result<Value, String>)>;

/// One scripted service reply (or failure) consumed in requeue order per
/// `(service, method)`.
#[derive(Debug, Default)]
struct FakeHost {
    appends: Mutex<Vec<(String, String, Value)>>,
    emits: Mutex<Vec<(String, Value)>>,
    calls: Mutex<Vec<(String, u32, Value)>>,
    replies: Mutex<ReplyQueue>,
}

impl FakeHost {
    fn script(&self, service: &str, method: u32, reply: Value) {
        self.replies
            .lock()
            .expect("replies")
            .push_back(((service.to_owned(), method), Ok(reply)));
    }

    fn script_error(&self, service: &str, method: u32, error: String) {
        self.replies
            .lock()
            .expect("replies")
            .push_back(((service.to_owned(), method), Err(error)));
    }

    fn calls(&self) -> Vec<(String, u32, Value)> {
        self.calls.lock().expect("calls").clone()
    }

    fn appends_of(&self, event: &str) -> Vec<Value> {
        self.appends
            .lock()
            .expect("appends")
            .iter()
            .filter(|(_, kind, _)| kind == event)
            .map(|(_, _, data)| data.clone())
            .collect()
    }

    fn emits_of(&self, event: &str) -> Vec<Value> {
        self.emits
            .lock()
            .expect("emits")
            .iter()
            .filter(|(kind, _)| kind == event)
            .map(|(_, payload)| payload.clone())
            .collect()
    }
}

impl CommandHost for FakeHost {
    fn append(&self, session: &str, event_type: &str, data: Value) -> Result<(), String> {
        self.appends.lock().expect("appends").push((
            session.to_owned(),
            event_type.to_owned(),
            data,
        ));
        Ok(())
    }

    fn require(&self, service: &str, method: u32, payload: &[u8]) -> Result<Vec<u8>, String> {
        let value: Value = serde_json::from_slice(payload).unwrap_or(Value::Null);
        self.calls
            .lock()
            .expect("calls")
            .push((service.to_owned(), method, value));
        let scripted = {
            let mut replies = self.replies.lock().expect("replies");
            replies
                .iter()
                .position(|((name, selector), _)| name == service && *selector == method)
                .map(|index| replies.remove(index).expect("scripted reply").1)
        };
        scripted.map_or_else(
            || Ok(b"{}".to_vec()),
            |reply| {
                reply
                    .and_then(|value| serde_json::to_vec(&value).map_err(|error| error.to_string()))
            },
        )
    }

    fn emit(&self, event: &str, payload: &Value) {
        self.emits
            .lock()
            .expect("emits")
            .push((event.to_owned(), payload.clone()));
    }
}

/// Builds an executor with the five built-ins registered.
fn executor() -> Executor {
    let mut executor = Executor::new(true);
    builtins::register_builtins(executor.registry_mut()).expect("builtins register");
    executor
}

/// Executes one line and requires a matched command.
fn run(executor: &Executor, host: &FakeHost, line: &str) -> CommandExecution {
    executor
        .execute(host, "s1", line, &[])
        .expect("execution transport")
        .expect("matched command")
}

/// Executes one line expecting an admission miss.
fn run_miss(executor: &Executor, host: &FakeHost, line: &str) {
    assert!(
        executor
            .execute(host, "s1", line, &[])
            .expect("execution transport")
            .is_none(),
        "{line} must be an admission miss"
    );
}

fn text_of(execution: &CommandExecution) -> &str {
    execution.result.text.as_deref().unwrap_or("")
}

fn goal_view(phase: &str, activation: &str) -> Value {
    let mut view = json!({
        "id": "g1",
        "revision": 3,
        "phase": phase,
        "activation": activation,
        "objective": "ship it",
        "roundsStarted": 2,
        "maxGoalRounds": 5,
    });
    if phase == "blocked" {
        view["blockedReason"] = json!({"code": "NEEDS_INPUT", "message": "waiting"});
    }
    view
}

fn missing_goal(verb: &str) -> String {
    format!(
        "No goal is currently set; /goal {verb} requires one. Usage: /goal \
         [<objective>|clear|edit <objective>|pause|resume]"
    )
}

fn manual_error(code: &str) -> String {
    json!({
        "error": json!({"manualCompactionError": {"code": code}}).to_string(),
    })
    .to_string()
}

#[test]
fn registry_layers_shadow_and_refuse_duplicates() {
    let mut registry = Registry::new();
    let mut notices = 0_usize;
    builtins::register_builtins_with(&mut registry, || notices += 1).expect("register");
    assert_eq!(notices, 5, "one change notification per built-in");

    let duplicate = registry
        .register_global(builtins::goal::definition())
        .expect_err("duplicate global");
    assert_eq!(duplicate, duplicate_global("goal"));

    registry
        .register_scoped("agent-a", builtins::goal::definition())
        .expect("scoped shadow");

    let global_names: Vec<String> = registry
        .list("agent-b")
        .into_iter()
        .map(|descriptor| descriptor.name)
        .collect();
    assert_eq!(
        global_names,
        vec!["compact", "feedback", "goal", "permission", "plan"],
        "global descriptors stay name-ascending"
    );
    let scoped_names: Vec<String> = registry
        .list("agent-a")
        .into_iter()
        .map(|descriptor| descriptor.name)
        .collect();
    assert_eq!(
        scoped_names, global_names,
        "the scoped layer shadows in place"
    );
    assert!(registry.find("agent-a", "goal").is_some());
    assert!(registry.find("agent-b", "goal").is_some());

    let mut invalid = builtins::goal::definition();
    invalid.name = "Goal".to_owned();
    assert!(
        registry
            .register_global(invalid)
            .expect_err("invalid name")
            .contains("must match")
    );
}

#[test]
fn request_change_broadcast_is_one_per_registration() {
    #[derive(Debug, Default)]
    struct RecordingHost {
        emits: Mutex<Vec<String>>,
    }

    impl CommandHost for RecordingHost {
        fn append(&self, _session: &str, _event: &str, _data: Value) -> Result<(), String> {
            Ok(())
        }

        fn require(
            &self,
            _service: &str,
            _method: u32,
            _payload: &[u8],
        ) -> Result<Vec<u8>, String> {
            Ok(b"{}".to_vec())
        }

        fn emit(&self, event: &str, _payload: &Value) {
            self.emits.lock().expect("emits").push(event.to_owned());
        }
    }

    let host = RecordingHost::default();
    let mut registry = Registry::new();
    builtins::register_builtins_with(&mut registry, || {
        host.emit(fr_wire::services::events::EVENT_COMMANDS_CHANGE, &json!({}));
    })
    .expect("register");
    let emits = host.emits.lock().expect("emits").clone();
    assert_eq!(emits.len(), 5);
    assert!(
        emits
            .iter()
            .all(|event| event == fr_wire::services::events::EVENT_COMMANDS_CHANGE),
        "the change broadcast carries no other event"
    );
}

#[test]
fn goal_status_block_covers_every_phase() {
    let cases = [
        (
            "active",
            "armed",
            "/goal edit <objective>, /goal pause, /goal clear",
        ),
        (
            "active",
            "disarmed",
            "/goal edit <objective>, /goal resume, /goal clear",
        ),
        (
            "paused",
            "armed",
            "/goal edit <objective>, /goal resume, /goal clear",
        ),
        (
            "blocked",
            "armed",
            "/goal edit <objective>, /goal resume, /goal clear",
        ),
        ("complete", "armed", "/goal <objective>, /goal clear"),
    ];
    for (phase, activation, hint) in cases {
        let host = FakeHost::default();
        host.script(
            goals::SERVICE_NAME,
            goals::METHOD_GET,
            json!({"goal": goal_view(phase, activation)}),
        );
        let execution = run(&executor(), &host, "/goal");
        let blocker = if phase == "blocked" {
            "\nBlocker: NEEDS_INPUT: waiting"
        } else {
            ""
        };
        let expected = format!(
            "Goal\nStatus: {phase}{blocker}\nObjective: ship it\nRounds: 2/5\nActivation: {activation}\n\nCommands: {hint}"
        );
        assert_eq!(text_of(&execution), expected);
    }
}

#[test]
#[expect(
    clippy::too_many_lines,
    reason = "the goal syntax family pins every branch in one table"
)]
fn goal_syntax_family_maps_every_branch() {
    let executor = executor();

    let host = FakeHost::default();
    host.script(
        goals::SERVICE_NAME,
        goals::METHOD_GET,
        json!({"goal": null}),
    );
    let execution = run(&executor, &host, "/goal");
    assert_eq!(
        text_of(&execution),
        "No goal is currently set.\nUsage: /goal [<objective>|clear|edit <objective>|pause|resume]"
    );

    let host = FakeHost::default();
    host.script(
        goals::SERVICE_NAME,
        goals::METHOD_GET,
        json!({"goal": null}),
    );
    let execution = run(&executor, &host, "/goal clear");
    assert_eq!(text_of(&execution), "No goal to clear.");

    let host = FakeHost::default();
    host.script(
        goals::SERVICE_NAME,
        goals::METHOD_GET,
        json!({"goal": null}),
    );
    let execution = run(&executor, &host, "/goal edit");
    assert_eq!(
        text_of(&execution),
        "Goal editing requires a replacement objective.\nUsage: /goal \
         [<objective>|clear|edit <objective>|pause|resume]"
    );
    assert_eq!(execution.result.kind.as_str(), "error");

    let host = FakeHost::default();
    host.script(
        goals::SERVICE_NAME,
        goals::METHOD_GET,
        json!({"goal": goal_view("active", "armed")}),
    );
    let execution = run(&executor, &host, "/goal replace it");
    assert_eq!(
        text_of(&execution),
        "A goal is already active. Use /goal edit <objective> to change it or /goal clear before replacing it."
    );
    assert_eq!(execution.result.kind.as_str(), "error");

    let host = FakeHost::default();
    host.script(
        goals::SERVICE_NAME,
        goals::METHOD_GET,
        json!({"goal": goal_view("active", "armed")}),
    );
    host.script(
        goals::SERVICE_NAME,
        goals::METHOD_PAUSE,
        json!({"error": {"code": "INVALID_STATE", "message": "not now"}}),
    );
    let execution = run(&executor, &host, "/goal pause");
    assert_eq!(
        text_of(&execution),
        "The goal command is not valid for the current state. Run /goal to view available commands."
    );

    let host = FakeHost::default();
    host.script(
        goals::SERVICE_NAME,
        goals::METHOD_GET,
        json!({"goal": null}),
    );
    let execution = run(&executor, &host, "/goal pause");
    assert_eq!(text_of(&execution), missing_goal("pause"));

    let host = FakeHost::default();
    host.script(
        goals::SERVICE_NAME,
        goals::METHOD_GET,
        json!({"goal": null}),
    );
    let execution = run(&executor, &host, "/goal edit elsewhere");
    assert_eq!(text_of(&execution), missing_goal("edit"));

    let host = FakeHost::default();
    host.script(
        goals::SERVICE_NAME,
        goals::METHOD_GET,
        json!({"goal": null}),
    );
    host.script(
        goals::SERVICE_NAME,
        goals::METHOD_CREATE,
        json!({"goal": goal_view("active", "armed")}),
    );
    let execution = run(&executor, &host, "/goal ship it");
    assert_eq!(
        text_of(&execution),
        "Goal created\nStatus: active\nObjective: ship it\nRounds: 2/5\nActivation: armed\n\nCommands: /goal edit <objective>, /goal pause, /goal clear"
    );
    let creates = host
        .calls()
        .into_iter()
        .filter(|(service, method, _)| {
            service == goals::SERVICE_NAME && *method == goals::METHOD_CREATE
        })
        .collect::<Vec<_>>();
    assert_eq!(creates.len(), 1);
    assert_eq!(creates[0].2["objective"], json!("ship it"));
}

#[test]
fn goal_attachments_ride_exactly_one_followup() {
    let host = FakeHost::default();
    host.script(
        goals::SERVICE_NAME,
        goals::METHOD_GET,
        json!({"goal": null}),
    );
    host.script(
        goals::SERVICE_NAME,
        goals::METHOD_CREATE,
        json!({"goal": goal_view("active", "armed")}),
    );
    let executor = executor();
    let durable =
        json!({ "type": "image", "attachment": { "id": "r0", "mediaType": "image/png" } });
    host.script(
        attachments::SERVICE_NAME,
        attachments::METHOD_SAVE_IMAGES,
        json!({ "refs": [durable["attachment"].clone()] }),
    );
    let attachment = json!({"type": "image", "data": "AA", "mediaType": "image/png"});
    executor
        .execute(
            &host,
            "s1",
            "/goal ship it",
            std::slice::from_ref(&attachment),
        )
        .expect("execute")
        .expect("matched");

    let followups = host
        .calls()
        .into_iter()
        .filter(|(service, method, _)| {
            service == agent::SERVICE_NAME && *method == agent::METHOD_FOLLOWUP
        })
        .collect::<Vec<_>>();
    assert_eq!(followups.len(), 1, "one reference followup");
    let content = followups[0].2.pointer("/message/content").expect("content");
    assert_eq!(content[0], durable);
    assert_eq!(
        content[1]["text"],
        json!("Reference attachments for the goal objective.")
    );
    assert_eq!(
        followups[0].2.pointer("/message/source"),
        Some(&json!({"kind": "user"}))
    );

    let host = FakeHost::default();
    host.script(
        attachments::SERVICE_NAME,
        attachments::METHOD_SAVE_IMAGES,
        json!({ "refs": [durable["attachment"].clone()] }),
    );
    let execution = executor
        .execute(
            &host,
            "s1",
            "/goal clear",
            std::slice::from_ref(&attachment),
        )
        .expect("execute")
        .expect("matched");
    assert_eq!(
        text_of(&execution),
        "Attachments only accompany a goal objective: /goal <objective> or /goal edit <objective>."
    );
    assert!(
        host.calls()
            .iter()
            .all(|(service, _, _)| service == attachments::SERVICE_NAME),
        "the refusal precedes any goal service call"
    );

    let mut storeless = Executor::new(false);
    builtins::register_builtins(storeless.registry_mut()).expect("register");
    let host = FakeHost::default();
    let execution = storeless
        .execute(&host, "s1", "/goal ship it", &[attachment])
        .expect("execute")
        .expect("matched");
    assert_eq!(
        text_of(&execution),
        "/goal: attachments are unavailable because no attachment store is composed"
    );
}

#[test]
fn compact_branches_map_to_the_fixed_texts() {
    let executor = executor();

    let host = FakeHost::default();
    host.script(
        compaction::SERVICE_NAME,
        compaction::METHOD_COMPACT_NOW,
        json!({"result": null}),
    );
    let execution = run(&executor, &host, "/compact");
    assert_eq!(text_of(&execution), compact::NO_COMPACTABLE);

    let host = FakeHost::default();
    host.script(
        compaction::SERVICE_NAME,
        compaction::METHOD_COMPACT_NOW,
        json!({"result": {"shadowedSeqs": [1, 2, 3, 4], "shadowedTokenCount": 240_000, "summarySeq": 9}}),
    );
    let execution = run(&executor, &host, "/compact");
    assert_eq!(
        text_of(&execution),
        "Compacted 4 history items (~240000 tokens)."
    );
    assert_eq!(execution.result.source_event_seq, Some(9));
    let done = host.appends_of("command/done");
    assert_eq!(done[0]["sourceEventSeq"], json!(9));

    let host = FakeHost::default();
    let execution = run(&executor, &host, "/compact now");
    assert_eq!(text_of(&execution), compact::USAGE);
    assert_eq!(host.calls(), Vec::new());

    for (code, expected) in [
        ("busy", compact::BUSY),
        ("cancelled", compact::CANCELLED),
        ("changed", compact::CHANGED),
        ("summary", compact::SUMMARY),
        ("commit", compact::COMMIT),
        ("persistence", compact::PERSISTENCE),
    ] {
        let host = FakeHost::default();
        host.script_error(
            compaction::SERVICE_NAME,
            compaction::METHOD_COMPACT_NOW,
            manual_error(code),
        );
        let execution = run(&executor, &host, "/compact");
        assert_eq!(text_of(&execution), expected, "code {code}");
        assert_eq!(execution.result.kind.as_str(), "error");
    }
}

#[test]
fn feedback_and_permission_map_the_service_replies() {
    let executor = executor();

    let host = FakeHost::default();
    let execution = run(&executor, &host, "/feedback");
    assert_eq!(
        text_of(&execution),
        "Feedback text is required. Usage: /feedback <text>"
    );

    let host = FakeHost::default();
    let execution = run(&executor, &host, "/feedback the flow is great");
    assert_eq!(text_of(&execution), "Feedback recorded for session s1.");
    assert!(!text_of(&execution).contains("Anonymous"));
    let records = host.appends_of("feedback/record");
    assert_eq!(records.len(), 1);
    assert_eq!(records[0]["text"], json!("the flow is great"));
    let runs = host.appends_of("command/run");
    assert_eq!(runs.len(), 1);
    assert!(
        runs[0].get("args").is_none(),
        "recordInput:false omits args from the run payload"
    );
    assert_eq!(runs[0]["source"], json!({"kind": "user"}));

    let host = FakeHost::default();
    host.script(
        permission_presets::SERVICE_NAME,
        permission_presets::METHOD_COMMAND,
        json!({"kind": "success", "text": "Current preset: workspace-write\nAvailable: read-only, workspace-write, danger-full-access"}),
    );
    let execution = run(&executor, &host, "/permission");
    assert!(text_of(&execution).starts_with("Current preset: workspace-write"));
    let calls = host.calls();
    assert_eq!(calls[0].2["rawInput"], json!(""));

    let host = FakeHost::default();
    host.script(
        permission_presets::SERVICE_NAME,
        permission_presets::METHOD_COMMAND,
        json!({"kind": "error", "text": "unknown preset \"bogus\" (available: read-only, workspace-write, danger-full-access)"}),
    );
    let execution = run(&executor, &host, "/permission bogus");
    assert_eq!(execution.result.kind.as_str(), "error");
    assert!(text_of(&execution).starts_with("unknown preset \"bogus\""));

    let host = FakeHost::default();
    host.script(
        permission_presets::SERVICE_NAME,
        permission_presets::METHOD_COMMAND,
        json!({"kind": "success", "text": "preset read-only"}),
    );
    let execution = run(&executor, &host, "/permission read-only");
    assert_eq!(text_of(&execution), "preset read-only");
    assert_eq!(host.calls()[0].2["rawInput"], json!(" read-only"));
}

#[test]
fn plan_command_maps_outcomes_and_steers_messages() {
    let executor = executor();

    for (outcome, expected) in [
        ("committed", "Plan mode off."),
        ("queued", "Leaving plan mode (applies from the next step)."),
        ("cancelled", "Plan mode entry cancelled."),
    ] {
        let host = FakeHost::default();
        host.script(
            plan_mode::SERVICE_NAME,
            plan_mode::METHOD_SET,
            json!({"outcome": outcome}),
        );
        let execution = run(&executor, &host, "/plan off");
        assert_eq!(text_of(&execution), expected, "outcome {outcome}");
    }

    let host = FakeHost::default();
    host.script(
        plan_mode::SERVICE_NAME,
        plan_mode::METHOD_SET,
        json!({"outcome": "noop"}),
    );
    host.script(
        plan_mode::SERVICE_NAME,
        plan_mode::METHOD_GET,
        json!({"active": true}),
    );
    let execution = run(&executor, &host, "/plan off");
    assert_eq!(
        text_of(&execution),
        "Leaving plan mode (applies from the next step)."
    );

    let host = FakeHost::default();
    host.script(
        plan_mode::SERVICE_NAME,
        plan_mode::METHOD_SET,
        json!({"outcome": "noop"}),
    );
    host.script(
        plan_mode::SERVICE_NAME,
        plan_mode::METHOD_GET,
        json!({"active": false}),
    );
    let execution = run(&executor, &host, "/plan off");
    assert_eq!(text_of(&execution), "Plan mode is already inactive.");

    let host = FakeHost::default();
    host.script(
        plan_mode::SERVICE_NAME,
        plan_mode::METHOD_SET,
        json!({"outcome": "committed"}),
    );
    let execution = run(&executor, &host, "/plan think first");
    assert_eq!(text_of(&execution), "Plan mode on. Use /plan off to leave.");
    let steers = host
        .calls()
        .into_iter()
        .filter(|(service, method, _)| {
            service == agent::SERVICE_NAME && *method == agent::METHOD_STEER
        })
        .collect::<Vec<_>>();
    assert_eq!(steers.len(), 1);
    assert_eq!(
        steers[0].2.pointer("/message/content/0/text"),
        Some(&json!("think first"))
    );

    let host = FakeHost::default();
    host.script(
        plan_mode::SERVICE_NAME,
        plan_mode::METHOD_SET,
        json!({"outcome": "queued"}),
    );
    let execution = run(&executor, &host, "/plan");
    assert_eq!(
        text_of(&execution),
        "Entering plan mode (applies from the next step). Use /plan off to leave."
    );

    let host = FakeHost::default();
    host.script(
        plan_mode::SERVICE_NAME,
        plan_mode::METHOD_SET,
        json!({"outcome": "unknown"}),
    );
    let error = executor
        .execute(&host, "s1", "/plan off", &[])
        .expect_err("unknown outcome propagates");
    assert!(error.contains("unknown outcome"));
}

#[test]
fn plan_off_attachments_are_admitted_then_refused_by_the_handler() {
    let executor = executor();
    let host = FakeHost::default();
    host.script(
        attachments::SERVICE_NAME,
        attachments::METHOD_SAVE_IMAGES,
        json!({ "refs": [{ "id": "r0", "mediaType": "image/png" }] }),
    );
    let execution = executor
        .execute(
            &host,
            "s1",
            "/plan off",
            &[json!({ "type": "image", "data": "AA", "mediaType": "image/png" })],
        )
        .expect("execute")
        .expect("matched");
    assert_eq!(
        text_of(&execution),
        "Attachments cannot accompany /plan off."
    );
    assert!(
        host.calls()
            .iter()
            .all(|(service, _, _)| service == attachments::SERVICE_NAME),
        "the refusal precedes any plan-mode service call"
    );
}

#[test]
fn help_is_not_registered_and_non_command_lines_never_execute() {
    let executor = executor();
    let host = FakeHost::default();
    run_miss(&executor, &host, "/help");
    run_miss(&executor, &host, "please /compact the logs");
    run_miss(&executor, &host, " /goal");
    run_miss(&executor, &host, "/1bad");
    run_miss(&executor, &host, "/");
    assert_eq!(host.appends.lock().expect("appends").len(), 0);
    assert_eq!(host.calls(), Vec::new());
    let names: Vec<String> = executor
        .registry()
        .list("s1")
        .into_iter()
        .map(|descriptor| descriptor.name)
        .collect();
    assert_eq!(
        names,
        vec!["compact", "feedback", "goal", "permission", "plan"]
    );
}

#[test]
fn service_list_returns_sorted_descriptors_without_handlers() {
    let executor = executor();
    let host = FakeHost::default();
    let reply = service::serve(&executor, &host, commands::METHOD_LIST, b"{}").expect("list");
    let value: Value = serde_json::from_slice(&reply).expect("json");
    let rows = value["commands"].as_array().expect("commands array");
    let names: Vec<&str> = rows
        .iter()
        .map(|row| row["name"].as_str().expect("name"))
        .collect();
    assert_eq!(
        names,
        vec!["compact", "feedback", "goal", "permission", "plan"]
    );
    for row in rows {
        assert!(row.get("description").is_some());
        assert!(row.get("handler").is_none());
        assert!(row.get("recordInput").is_none());
    }
    let reply = service::serve(
        &executor,
        &host,
        commands::METHOD_EXECUTE,
        br#"{"agent":"s1","rawInput":"/unknown"}"#,
    )
    .expect("execute");
    let value: Value = serde_json::from_slice(&reply).expect("json");
    assert_eq!(value, json!({"matched": false}));
    assert_eq!(host.appends.lock().expect("appends").len(), 0);
}

#[test]
fn run_and_done_pair_on_success_and_throw() {
    let mut executor = Executor::new(true);
    let definition =
        |name: &str, handler: fn() -> Result<CommandResult, String>| CommandDefinition {
            definition_id: None,
            name: name.to_owned(),
            description: "test command".to_owned(),
            hint: None,
            attachments: false,
            record_input: true,
            handler: std::sync::Arc::new(
                move |_invocation: &fr_commands::types::Invocation<'_>| handler(),
            ),
        };
    executor
        .registry_mut()
        .register_global(definition("alpha", || Ok(CommandResult::success("done"))))
        .expect("alpha");
    executor
        .registry_mut()
        .register_global(definition("beta", || Err("boom".to_owned())))
        .expect("beta");

    let host = FakeHost::default();
    run(&executor, &host, "/alpha");
    let error = executor
        .execute(&host, "s1", "/beta", &[])
        .expect_err("the thrown handler propagates");
    assert_eq!(error, "boom");

    let runs = host.appends_of("command/run");
    let dones = host.appends_of("command/done");
    assert_eq!(runs.len(), 2, "both commands logged a run");
    assert_eq!(dones.len(), 2, "both commands logged a done");
    for pair in runs.iter().zip(&dones) {
        assert_eq!(pair.0["commandId"], pair.1["commandId"]);
        assert!(
            pair.0["commandId"]
                .as_str()
                .is_some_and(|id| id.starts_with("cmd-") && id.len() >= 8),
            "commandId carries the cmd-<8 hex>-<seq> shape"
        );
    }
    assert_eq!(dones[0]["kind"], json!("success"));
    assert_eq!(dones[1]["kind"], json!("error"));
    assert_eq!(dones[1]["text"], json!("boom"));
    assert!(
        host.appends_of("turn/start").is_empty(),
        "the lifecycle pair never opens a turn"
    );
}

#[test]
fn executed_ack_matches_the_done_settlement() {
    let mut executor = Executor::new(true);
    let definition = |name: &str, handler: fn() -> CommandResult| CommandDefinition {
        definition_id: None,
        name: name.to_owned(),
        description: "test command".to_owned(),
        hint: None,
        attachments: false,
        record_input: true,
        handler: std::sync::Arc::new(move |_invocation: &fr_commands::types::Invocation<'_>| {
            Ok(handler())
        }),
    };
    executor
        .registry_mut()
        .register_global(definition("alpha", || CommandResult::success("done")))
        .expect("alpha");
    executor
        .registry_mut()
        .register_global(definition("beta", || CommandResult::error("bad")))
        .expect("beta");

    let host = FakeHost::default();
    run(&executor, &host, "/alpha now");
    run(&executor, &host, "/beta");
    let acks = host.emits_of("command/executed");
    assert_eq!(acks.len(), 2);
    assert_eq!(acks[0]["result"]["kind"], json!("success"));
    assert_eq!(acks[0]["result"]["text"], json!("done"));
    assert_eq!(acks[1]["result"]["kind"], json!("error"));
    assert_eq!(acks[1]["result"]["text"], json!("bad"));
    let done = host.appends_of("command/done");
    assert_eq!(done.len(), 2);
    assert_eq!(done[1]["kind"], acks[1]["result"]["kind"]);
    assert_eq!(done[1]["text"], acks[1]["result"]["text"]);
    for run_row in host.appends_of("command/run") {
        assert_eq!(run_row["source"], json!({"kind": "user"}));
        assert!(
            run_row["commandId"]
                .as_str()
                .is_some_and(|id| id.starts_with("cmd-"))
        );
    }
}
