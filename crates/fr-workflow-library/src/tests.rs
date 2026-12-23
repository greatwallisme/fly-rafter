// Rust guideline compliant 2026-12-23
//! Workflow library unit tests over a scripted outbound host seam.

use std::collections::HashMap;
use std::sync::Mutex;

use serde_json::{Value, json};

use crate::library::{LibraryHost, WorkflowLibrary, split_saved_script};

#[derive(Debug, Default)]
struct FakeHost {
    calls: Mutex<Vec<(String, u32, Value)>>,
    files: Mutex<HashMap<String, String>>,
    dirs: Mutex<HashMap<String, Vec<Value>>>,
    workflow_reply: Mutex<Option<Value>>,
}

impl FakeHost {
    fn set_script(&self, path: &str, content: &str) {
        self.files
            .lock()
            .expect("files")
            .insert(path.to_owned(), content.to_owned());
    }

    fn calls(&self) -> Vec<(String, u32, Value)> {
        self.calls.lock().expect("calls").clone()
    }
}

impl LibraryHost for FakeHost {
    fn require(&self, service: &str, method: u32, payload: &[u8]) -> Result<Vec<u8>, String> {
        let payload: Value = serde_json::from_slice(payload).map_err(|error| error.to_string())?;
        self.calls
            .lock()
            .expect("calls")
            .push((service.to_owned(), method, payload.clone()));
        let reply = match (service, method) {
            ("working-directory", 1 | 3) => json!({ "cwd": "/ws" }),
            ("fs", 1001) => {
                let path = payload["path"].as_str().unwrap_or("");
                json!({ "target": { "target_key": path, "display_path": path } })
            }
            ("fs", 1006) => json!({ "info": { "kind": "directory" } }),
            ("fs", 1012) => {
                let target = payload["target"]["target_key"].as_str().unwrap_or("");
                json!({ "entries": self.dirs.lock().expect("dirs").get(target).cloned().unwrap_or_default() })
            }
            ("fs", 1008) => {
                let target = payload["target"]["target_key"].as_str().unwrap_or("");
                match self.files.lock().expect("files").get(target) {
                    Some(text) => json!({ "text": text }),
                    None => return Err("fs not found".to_owned()),
                }
            }
            ("fs", 1016) => json!({ "created": true }),
            ("fs", 1013) => json!({ "operation": "create", "version": 1 }),
            ("workflowEngine", 1) => self
                .workflow_reply
                .lock()
                .expect("workflow_reply")
                .clone()
                .unwrap_or_else(|| json!({ "runId": "wf-1", "jobId": "job-1" })),
            ("commands", 3) => {
                let calls = self.calls.lock().expect("calls").len();
                json!({ "token": calls as u64 })
            }
            other => return Err(format!("unexpected call {other:?}")),
        };
        serde_json::to_vec(&reply).map_err(|error| error.to_string())
    }
}

fn library(host: &FakeHost) -> WorkflowLibrary<&FakeHost> {
    WorkflowLibrary::new(host)
}

fn saved_script() -> String {
    let meta = json!({"name": "audit", "description": "audit flow", "phases": [{"title": "Scan"}]});
    format!(
        "export const meta = {};\nreturn 1;\n",
        serde_json::to_string_pretty(&meta).expect("meta")
    )
}

fn publish_project_script(host: &FakeHost) {
    host.set_script("/ws/.fly-rafter/workflows/audit.js", &saved_script());
    host.dirs.lock().expect("dirs").insert(
        "/ws/.fly-rafter/workflows".to_owned(),
        vec![json!({
            "name": "audit.js",
            "kind": "File",
            "target": {
                "target_key": "/ws/.fly-rafter/workflows/audit.js",
                "display_path": "/ws/.fly-rafter/workflows/audit.js",
            }
        })],
    );
}

#[expect(
    clippy::needless_pass_by_value,
    reason = "tests build inline json! payloads for each readability row"
)]
fn call(
    library: &WorkflowLibrary<&FakeHost>,
    method: u32,
    payload: Value,
) -> Result<Value, String> {
    let bytes = library.serve(method, &serde_json::to_vec(&payload).expect("payload"))?;
    serde_json::from_slice(&bytes).map_err(|error| error.to_string())
}

#[test]
fn saved_script_split_round_trips_meta_and_body() {
    let (meta, body) = split_saved_script(&saved_script()).expect("parse");
    assert_eq!(meta["name"], json!("audit"));
    assert_eq!(body, "return 1;\n");
    let _ = split_saved_script("return 1").expect_err("missing header refused");
}

#[test]
fn list_finds_project_scripts_and_omits_invalid_entries_from_commands() {
    let host = FakeHost::default();
    publish_project_script(&host);
    let library = library(&host);
    let listed = call(&library, 1, json!({ "cwd": "/ws" })).expect("list");
    assert_eq!(listed["scripts"][0]["name"], json!("audit"));
    assert_eq!(listed["scripts"][0]["scope"], json!("project"));
    let calls = host.calls();
    assert!(calls.iter().any(|(service, method, payload)| {
        service == "commands" && *method == 3 && payload["name"] == json!("audit")
    }));
    let register = calls
        .iter()
        .find(|(service, method, _)| service == "commands" && *method == 3)
        .expect("register call");
    assert_eq!(register.2["endpoint"]["service"], json!("workflowLibrary"));
    assert_eq!(register.2["endpoint"]["method"], json!(5));
}

#[test]
fn save_writes_the_export_header_through_fs_and_registers_the_command() {
    let host = FakeHost::default();
    let library = library(&host);
    let result = call(
        &library,
        2,
        json!({
            "cwd": "/ws",
            "scope": "project",
            "meta": {"name": "audit", "description": "audit flow"},
            "script": "return 7;",
        }),
    )
    .expect("save");
    assert_eq!(result["path"], json!("/ws/.fly-rafter/workflows/audit.js"));
    assert_eq!(result["command"], json!("/audit"));
    let calls = host.calls();
    let write = calls
        .iter()
        .find(|(service, method, _)| service == "fs" && *method == 1013)
        .expect("write call");
    let content = write.2["content"].as_str().expect("content");
    assert!(content.starts_with("export const meta = {"));
    assert!(content.contains("return 7;"));
    assert_eq!(write.2["expected"], json!({ "kind": "create-if-absent" }));
    assert!(calls.iter().any(|(service, method, payload)| {
        service == "commands" && *method == 3 && payload["name"] == json!("audit")
    }));
}

#[test]
fn save_rejects_meta_statement_and_invalid_scope_before_writing() {
    let host = FakeHost::default();
    let library = library(&host);
    let error = call(
        &library,
        2,
        json!({
            "cwd": "/ws",
            "scope": "bogus",
            "meta": {"name": "audit", "description": "d"},
            "script": "return 1;",
        }),
    )
    .expect_err("scope refused");
    assert_eq!(error, "unknown workflow library scope bogus");
    let error = call(
        &library,
        2,
        json!({
            "cwd": "/ws",
            "scope": "project",
            "meta": {"name": "audit", "description": "d"},
            "script": "export const meta = {}; return 1;",
        }),
    )
    .expect_err("meta statement refused");
    assert!(error.contains("must not carry its own meta statement"));
    assert!(
        !host
            .calls()
            .iter()
            .any(|(service, method, _)| service == "fs" && *method == 1013)
    );
}

#[test]
fn command_endpoint_resolves_the_agent_cwd_and_starts_a_background_run() {
    let host = FakeHost::default();
    publish_project_script(&host);
    let library = library(&host);
    let reply = call(
        &library,
        5,
        json!({
            "agent": "s1",
            "name": "audit",
            "rawInput": " {\"items\": [1, 2]} ",
        }),
    )
    .expect("command");
    assert_eq!(reply["kind"], json!("success"));
    assert_eq!(reply["text"], json!("Started workflow audit (run wf-1)."));
    let calls = host.calls();
    let start = calls
        .iter()
        .find(|(service, method, _)| service == "workflowEngine" && *method == 1)
        .expect("start call");
    assert_eq!(start.2["parent"], json!("s1"));
    assert_eq!(start.2["meta"]["name"], json!("audit"));
    assert_eq!(start.2["script"], json!("return 1;\n"));
    assert_eq!(start.2["args"], json!({"items": [1, 2]}));
    assert_eq!(start.2["record"], json!(true));
    assert_eq!(start.2["background"]["maxResultChars"], json!(50_000));
}

#[test]
fn run_and_read_resolve_saved_scripts_and_missing_names_are_explicit() {
    let host = FakeHost::default();
    publish_project_script(&host);
    let library = library(&host);
    let read = call(&library, 3, json!({ "cwd": "/ws", "name": "audit" })).expect("read");
    assert_eq!(read["script"]["name"], json!("audit"));
    let missing = call(&library, 3, json!({ "cwd": "/ws", "name": "nope" })).expect("read");
    assert_eq!(missing, json!({}));
    let command = call(
        &library,
        5,
        json!({ "agent": "s1", "name": "nope", "rawInput": "" }),
    )
    .expect("command");
    assert_eq!(command["kind"], json!("error"));
    assert!(
        command["text"]
            .as_str()
            .expect("text")
            .contains("not found")
    );
    let run = call(
        &library,
        4,
        json!({ "agent": "s1", "cwd": "/ws", "name": "audit", "args": {"x": 1} }),
    )
    .expect("run");
    assert_eq!(run["runId"], json!("wf-1"));
}
