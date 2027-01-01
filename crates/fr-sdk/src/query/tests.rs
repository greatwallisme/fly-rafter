use std::sync::Arc;

use serde_json::{Value, json};

use super::{extract_text_content, query_command, query_command_images, query_content};
use crate::config::Config;
use crate::engine::{Connection, LineWriter, RecordingWriter};
use crate::link::ScriptedLink;
use crate::notify::{Job, spawn};
use crate::server::Server;

fn descriptors() -> Vec<Value> {
    vec![
        json!({ "name": "compact", "definitionId": "fr-command-compact", "description": "Compact" }),
        json!({ "name": "plan", "definitionId": "fr-command-plan", "description": "Plan", "hint": "Task" }),
        json!({ "name": "goal", "definitionId": "fr-command-goal", "description": "Goal", "hint": "Goal" }),
        json!({ "name": "permission", "definitionId": "fr-command-permission", "description": "Permission", "hint": "Preset" }),
        json!({ "name": "feedback", "definitionId": "fr-command-feedback", "description": "Feedback", "hint": "Feedback" }),
        json!({ "name": "export", "definitionId": "fr-command-export", "description": "Export" }),
    ]
}

fn recognized_table() -> Vec<(&'static str, &'static str)> {
    vec![
        ("/compact", "/compact"),
        (" \n/compact \t", "/compact"),
        ("\u{feff}/plan", "/plan"),
        ("/压缩", "/compact"),
        ("/permission workspace-write", "/permission workspace-write"),
        (" \n/权限\tread-only \t", "/permission\tread-only"),
        (
            "/permission\ncustom-deployment-preset",
            "/permission\ncustom-deployment-preset",
        ),
        ("/permission\rread-only", "/permission\rread-only"),
        ("/permission  missing extra", "/permission  missing extra"),
        ("/plan", "/plan"),
        ("/计划", "/plan"),
        (" \n/plan off\t ", "/plan off"),
        ("/计划\nDesign the change", "/plan\nDesign the change"),
        ("/plan  off extra", "/plan  off extra"),
        ("/goal", "/goal"),
        ("/目标", "/goal"),
        ("/目标\nfinish the task", "/goal\nfinish the task"),
        ("/goal edit new objective", "/goal edit new objective"),
        ("/goal pause", "/goal pause"),
        ("/goal resume", "/goal resume"),
        ("/goal clear", "/goal clear"),
        (
            "/plan\u{3000}Inspect\u{3000}the\nchange",
            "/plan Inspect\u{3000}the\nchange",
        ),
        ("/计划\u{a0}\t设计\u{a0}方案", "/plan \t设计\u{a0}方案"),
        (
            "/goal\u{2003}Finish\u{3000}the task",
            "/goal Finish\u{3000}the task",
        ),
        ("/目标\u{3000}\u{a0}完成任务", "/goal \u{a0}完成任务"),
        ("/permission\u{a0}read-only", "/permission read-only"),
        ("/权限\u{202f}\tread-only", "/permission \tread-only"),
    ]
}

#[test]
fn query_command_recognizes_desktop_forms_and_localized_aliases() {
    let commands = descriptors();
    for (text, expected) in recognized_table() {
        assert_eq!(
            query_command(text, &commands).as_deref(),
            Some(expected),
            "{text:?}"
        );
    }
    for text in [
        "ordinary text",
        "/",
        "/unknown",
        "/usr/bin",
        "/COMPACT",
        "/模型",
        "/文件",
        "/compact extra",
        "/压缩 extra",
        "/export path",
        "/model extra",
        "/file path",
        "/plans inspect",
        "/goals finish",
        "/反馈 problem",
        "/permission",
        " \n/permission \t",
        "/权限",
        "/权限\n\t",
        "/permissions read-only",
        "/导出",
        "/export",
        "/model",
        "/file",
    ] {
        assert_eq!(query_command(text, &commands), None, "{text:?}");
    }
    assert_scoped_and_renamed_replacements(&commands);
}

fn assert_scoped_and_renamed_replacements(commands: &[Value]) {
    let replaced = vec![
        json!({ "name": "compact", "description": "Scoped command" }),
        json!({ "name": "permission", "description": "Scoped permission" }),
    ];
    assert_eq!(query_command("/compact", &replaced), None);
    assert_eq!(query_command("/压缩", &replaced), None);
    assert_eq!(query_command("/permission read-only", &replaced), None);
    assert_eq!(query_command("/权限 read-only", &replaced), None);
    assert_eq!(
        query_command(
            "/计划",
            &[json!({ "name": "plan", "description": "Scoped plan" })]
        ),
        None
    );
    assert_eq!(query_command("/feedback", commands), None);
    assert_eq!(query_command("/goal", &[]), None);
    let renamed = vec![
        json!({ "name": "prune", "definitionId": "fr-command-compact", "description": "Renamed" }),
        json!({ "name": "access", "definitionId": "fr-command-permission", "description": "Renamed" }),
        json!({ "name": "planning", "definitionId": "fr-command-plan", "description": "Renamed" }),
    ];
    assert_eq!(query_command("/压缩", &renamed).as_deref(), Some("/prune"));
    assert_eq!(
        query_command("/权限 read-only", &renamed).as_deref(),
        Some("/access read-only")
    );
    assert_eq!(
        query_command("/计划", &renamed).as_deref(),
        Some("/planning")
    );
    assert_eq!(
        query_command(
            "/目标",
            &[json!({ "name": "goal", "description": "Scoped goal" })]
        ),
        None
    );
    let mut shadowed = commands.to_vec();
    shadowed.push(json!({ "name": "权限", "description": "Another definition" }));
    assert_eq!(query_command("/权限 read-only", &shadowed), None);
}

#[test]
fn query_content_validates_blocks_and_non_blank_text() {
    assert_eq!(
        query_content(None).expect_err("missing"),
        "session/query requires a non-empty contentBlocks array"
    );
    assert_eq!(
        query_content(Some(&json!([]))).expect_err("empty"),
        "session/query requires a non-empty contentBlocks array"
    );
    assert_eq!(
        query_content(Some(&json!([7]))).expect_err("non-object"),
        "SDK content blocks require a string type"
    );
    assert_eq!(
        query_content(Some(&json!([{ "type": 5 }]))).expect_err("bad type"),
        "SDK content blocks require a string type"
    );
    assert_eq!(
        query_content(Some(&json!([{ "type": "text", "text": 1 }]))).expect_err("bad text"),
        "SDK text blocks require only type and string text"
    );
    assert_eq!(
        query_content(Some(
            &json!([{ "type": "text", "text": "a", "extra": true }])
        ))
        .expect_err("extra key"),
        "SDK text blocks require only type and string text"
    );
    assert_eq!(
        query_content(Some(
            &json!([{ "type": "image", "data": "AA", "mimeType": "image/bmp" }])
        ))
        .expect_err("bad mime"),
        "SDK encoded images require string data, a supported mimeType and an optional string name"
    );
    assert_eq!(
        query_content(Some(
            &json!([{ "type": "image", "data": "AA", "mimeType": "image/png", "extra": 1 }])
        ))
        .expect_err("extra key"),
        "SDK encoded images require string data, a supported mimeType and an optional string name"
    );
    assert_eq!(
        query_content(Some(&json!([{ "type": "image", "attachment": "nope" }])))
            .expect_err("bad attachment"),
        "SDK image blocks require encoded data or a durable attachment reference"
    );
    assert_eq!(
        query_content(Some(&json!([{ "type": "text", "text": "  \n\t " }]))).expect_err("blank"),
        "session/query requires non-blank text or non-text content"
    );
    let mixed = vec![
        json!({ "type": "text", "text": "a" }),
        json!({ "type": "image", "data": "AA", "mimeType": "image/png", "name": "x.png" }),
        json!({ "type": "image", "attachment": { "id": "r1" } }),
        json!({ "type": "custom", "value": 3 }),
    ];
    let blocks = query_content(Some(&Value::Array(mixed.clone()))).expect("valid");
    assert_eq!(blocks.len(), 4);
    assert_eq!(blocks[0], mixed[0]);
    assert_eq!(
        blocks[1],
        json!({ "type": "image", "data": "AA", "mimeType": "image/png", "name": "x.png" })
    );
    assert_eq!(blocks[2], mixed[2]);
    assert_eq!(blocks[3], mixed[3]);

    let blocks = query_content(Some(&json!([
        { "type": "text", "text": "/plan x" },
        { "type": "image", "data": "AA", "mimeType": "image/png", "name": "p.png" }
    ])))
    .expect("command blocks");
    let images = query_command_images(&blocks, 0).expect("images");
    assert_eq!(
        images,
        vec![json!({ "type": "image", "data": "AA", "mediaType": "image/png", "name": "p.png" })]
    );
    let error = query_command_images(&blocks, 1).expect_err("command requires image others");
    assert_eq!(
        error,
        "Native SDK commands require one text block and optional encoded image blocks"
    );
}

#[test]
fn extract_text_content_concatenates_text_blocks() {
    let content = json!([
        { "type": "text", "text": "a" },
        { "type": "image", "attachment": {} },
        { "type": "text", "text": "b" }
    ]);
    assert_eq!(extract_text_content(&content), "ab");
    assert_eq!(extract_text_content(&Value::Null), "");
}

/// Builds a server whose commands execute enqueues the scripted jobs.
fn activity_server(
    enqueue: impl Fn(&Server) + Send + Sync + 'static,
) -> (
    Arc<Server>,
    Arc<RecordingWriter>,
    std::sync::mpsc::Receiver<()>,
) {
    let slot: Arc<std::sync::Mutex<Option<Arc<Server>>>> = Arc::new(std::sync::Mutex::new(None));
    let enqueue = Arc::new(enqueue);
    let slot_link = Arc::clone(&slot);
    let link = ScriptedLink::new(move |service, method, payload| {
        if service == "llm" && method == fr_wire::services::llm::METHOD_LIST_PROVIDERS {
            return Ok(json!({ "providers": [{ "id": "deepseek-official", "name": "DeepSeek" }] }));
        }
        if service == "llm" && method == fr_wire::services::llm::METHOD_RESOLVE_MODEL_INFO {
            return Ok(json!({ "inputModalities": ["text"] }));
        }
        if service == "agent" && method == fr_wire::services::agent::METHOD_LIVE {
            return Ok(json!({ "live": true }));
        }
        if service == "agent" && method == fr_wire::services::agent::METHOD_CREATE {
            return Ok(json!({ "sessionId": payload["sessionId"] }));
        }
        if service == "time-context"
            && method == fr_wire::services::time_context::METHOD_PROCESS_ZONE
        {
            return Ok(json!({ "zone": "UTC" }));
        }
        if service == "commands" && method == fr_wire::services::commands::METHOD_LIST {
            return Ok(json!({ "commands": [
                { "name": "plan", "definitionId": "fr-command-plan", "description": "Plan" }
            ] }));
        }
        if service == "goals" && method == fr_wire::services::goals::METHOD_GET {
            return Ok(json!({ "goal": { "id": "g1", "phase": "active" } }));
        }
        if service == "commands" && method == fr_wire::services::commands::METHOD_EXECUTE {
            if let Some(server) = slot_link.lock().expect("slot lock").as_ref() {
                enqueue(server);
            }
            let args = payload["rawInput"].as_str().unwrap_or_default();
            if args == "/plan error" {
                return Ok(
                    json!({ "matched": true, "commandId": "cmd-err", "result": { "kind": "error", "text": "native result" } }),
                );
            }
            return Ok(json!({
                "matched": true,
                "commandId": "cmd-1",
                "result": { "kind": "success", "text": "mode enabled" }
            }));
        }
        Ok(json!({}))
    });
    let writer = RecordingWriter::new();
    let connection = Arc::new(Connection::new(Arc::clone(&writer) as Arc<dyn LineWriter>));
    let server = Arc::new(Server::new(link, connection, &Config::default()));
    *slot.lock().expect("slot lock") = Some(Arc::clone(&server));
    // The worker exits once the server drops its job sender; the
    // detached join handle is fine for the test's lifetime.
    drop(spawn(Arc::clone(&server)).expect("notify worker"));
    let signals = writer.receiver();
    (server, writer, signals)
}

fn wait_for_line(
    writer: &RecordingWriter,
    signals: &std::sync::mpsc::Receiver<()>,
    needle: &str,
) -> Value {
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
    loop {
        for line in writer.lines() {
            if line.contains(needle) {
                return serde_json::from_str(&line).expect("frame JSON");
            }
        }
        let remaining = deadline.saturating_duration_since(std::time::Instant::now());
        assert!(
            !remaining.is_zero(),
            "missing frame {needle}: {:?}",
            writer.lines()
        );
        let _ = signals.recv_timeout(remaining.min(std::time::Duration::from_millis(50)));
    }
}

fn initialize(server: &Server) {
    server
        .handle_request(
            "initialize",
            &json!({ "cwd": "/work", "provider": "deepseek-official", "model": "deepseek-flash" }),
        )
        .expect("initialized");
}

#[test]
fn query_activity_completes_after_command_admitted_input_turn() {
    let (server, writer, signals) = activity_server(|server| {
        server.enqueue(Job::SessionEvent {
            session_id: "s".to_owned(),
            event: json!({
                "type": "agent/inbox/spliced",
                "data": { "inserted": [{ "source": { "kind": "user" } }] }
            }),
        });
        server.enqueue(Job::Status {
            session_id: "s".to_owned(),
            status: "running".to_owned(),
        });
        server.enqueue(Job::SessionEvent {
            session_id: "s".to_owned(),
            event: json!({
                "type": "assistant/message",
                "data": { "message": { "content": [{ "type": "text", "text": "the plan" }] } }
            }),
        });
        server.enqueue(Job::SessionEvent {
            session_id: "s".to_owned(),
            event: json!({ "type": "turn/end", "data": { "reason": { "kind": "completed" } } }),
        });
        server.enqueue(Job::Status {
            session_id: "s".to_owned(),
            status: "idle".to_owned(),
        });
    });
    initialize(&server);
    let reply = server
        .handle_request(
            "session/query",
            &json!({
                "sessionId": "s",
                "contentBlocks": [{ "type": "text", "text": "/plan task" }]
            }),
        )
        .expect("query");
    assert_eq!(reply["kind"], json!("command"));
    assert_eq!(reply["execution"]["commandId"], json!("cmd-1"));
    let completed = wait_for_line(&writer, &signals, "session.query.completed");
    assert_eq!(completed["method"], json!("session.query.completed"));
    assert_eq!(completed["params"]["sessionId"], json!("s"));
    assert_eq!(completed["params"]["commandId"], json!("cmd-1"));
    assert_eq!(completed["params"]["finishReason"], json!("completed"));
    assert_eq!(completed["params"]["finalResponse"], json!("the plan"));
    let lines = writer.lines();
    let completion_index = lines
        .iter()
        .position(|line| line.contains("session.query.completed"))
        .expect("completion frame");
    let idle_index = lines
        .iter()
        .position(|line| line.contains("\"status\":\"idle\""))
        .expect("idle frame");
    assert!(
        idle_index < completion_index,
        "idle status precedes completion: {lines:?}"
    );
}

#[test]
fn query_activity_settles_error_results_and_disposal_immediately() {
    let (server, writer, signals) = activity_server(|_server| {});
    initialize(&server);
    let reply = server
        .handle_request(
            "session/query",
            &json!({
                "sessionId": "s",
                "contentBlocks": [{ "type": "text", "text": "/plan error" }]
            }),
        )
        .expect("query error result");
    assert_eq!(reply["kind"], json!("command"));
    let completed = wait_for_line(&writer, &signals, "session.query.completed");
    assert_eq!(completed["params"]["finishReason"], json!("error"));
    assert_eq!(completed["params"]["finalResponse"], json!("native result"));

    // A state-only success completes with its own text.
    let reply = server
        .handle_request(
            "session/query",
            &json!({
                "sessionId": "s",
                "contentBlocks": [{ "type": "text", "text": "/plan" }]
            }),
        )
        .expect("query success");
    assert_eq!(reply["kind"], json!("command"));
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
    let completed_line = loop {
        let found = writer
            .lines()
            .into_iter()
            .filter(|line| line.contains("session.query.completed"))
            .find(|line| {
                serde_json::from_str::<Value>(line)
                    .is_ok_and(|frame| frame["params"]["commandId"] == json!("cmd-1"))
            });
        if let Some(line) = found {
            break serde_json::from_str::<Value>(&line).expect("frame JSON");
        }
        let remaining = deadline.saturating_duration_since(std::time::Instant::now());
        assert!(!remaining.is_zero(), "missing success completion");
        let _ = signals.recv_timeout(remaining.min(std::time::Duration::from_millis(50)));
    };
    assert_eq!(completed_line["params"]["finishReason"], json!("completed"));
    assert_eq!(
        completed_line["params"]["finalResponse"],
        json!("mode enabled")
    );
}

#[test]
fn query_activity_settles_an_active_goal_when_the_goal_provider_unloads() {
    let (server, writer, signals) = activity_server(|server| {
        server.enqueue(Job::SessionEvent {
            session_id: "s".to_owned(),
            event: json!({
                "type": "goal/change",
                "data": { "operation": "create", "goal": { "id": "g1", "phase": "active" } }
            }),
        });
    });
    initialize(&server);
    server
        .handle_request(
            "session/query",
            &json!({
                "sessionId": "s",
                "contentBlocks": [{ "type": "text", "text": "/plan" }]
            }),
        )
        .expect("query");
    server.enqueue(Job::GoalsUnavailable);
    let completed = wait_for_line(&writer, &signals, "session.query.completed");
    assert_eq!(completed["params"]["finishReason"], json!("error"));
    assert_eq!(
        completed["params"]["finalResponse"],
        json!("The goal service was unloaded before the goal finished.")
    );
}

#[test]
fn query_activity_settles_a_disarmed_active_goal_as_stopped() {
    let (server, writer, signals) = activity_server(|server| {
        server.enqueue(Job::SessionEvent {
            session_id: "s".to_owned(),
            event: json!({
                "type": "goal/change",
                "data": { "operation": "create", "goal": { "id": "g1", "phase": "active" } }
            }),
        });
        server.enqueue(Job::Status {
            session_id: "s".to_owned(),
            status: "idle".to_owned(),
        });
    });
    initialize(&server);
    server
        .handle_request(
            "session/query",
            &json!({
                "sessionId": "s",
                "contentBlocks": [{ "type": "text", "text": "/plan" }]
            }),
        )
        .expect("query");
    server.observe_goal_activation(&json!({
        "sessionId": "s",
        "goal": { "id": "g1", "activation": "disarmed" }
    }));
    let completed = wait_for_line(&writer, &signals, "session.query.completed");
    assert_eq!(completed["params"]["finishReason"], json!("error"));
    assert_eq!(
        completed["params"]["finalResponse"],
        json!("Goal execution stopped before reaching a terminal state.")
    );
}
