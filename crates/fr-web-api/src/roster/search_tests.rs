// Rust guideline compliant 2026-12-31
//! The `workspaceFiles.search` adapter pins: ripgrep argv construction,
//! streaming record collection, match sorting/caps, confinement, and failure
//! mapping.

use std::collections::VecDeque;
use std::fmt::Write as _;
use std::sync::Mutex;

use fr_wire::base64::encode_base64;
use fr_wire::services::fs as fs_wire;
use fr_wire::services::subprocess as subprocess_wire;
use fr_wire::services::{session_persistence, working_directory};
use fr_wire::web_rpc::{RpcError, RpcResult};
use serde_json::{Value, json};

use super::search::{SearchLimits, SearchSpec, search, search_argv, search_with_limits};
use super::workspace_files_dispatch;
use crate::services::{DirEntryRow, FileInfo, FsTarget, Services};

/// One scripted ripgrep process the fake subprocess face answers.
#[derive(Debug, Clone)]
struct ProcessPlan {
    stdout: Vec<u8>,
    visible: Vec<usize>,
    sealed: bool,
    wait_reply: Value,
    wait_error: Option<String>,
    read_stream_error: Option<String>,
    stderr: String,
}

impl Default for ProcessPlan {
    fn default() -> Self {
        Self {
            stdout: Vec::new(),
            visible: Vec::new(),
            sealed: true,
            wait_reply: json!({ "settled": true, "exit_code": 0 }),
            wait_error: None,
            read_stream_error: None,
            stderr: String::new(),
        }
    }
}

impl ProcessPlan {
    /// One sealed process printing the complete stdout in one chunk.
    fn sealed(stdout: &str, exit_code: i64) -> Self {
        Self {
            stdout: stdout.as_bytes().to_vec(),
            visible: vec![stdout.len()],
            sealed: true,
            wait_reply: json!({ "settled": true, "exit_code": exit_code }),
            ..Self::default()
        }
    }

    /// One sealed process printing raw (possibly non-UTF-8) stdout bytes.
    fn sealed_bytes(stdout: Vec<u8>, exit_code: i64) -> Self {
        let length = stdout.len();
        Self {
            stdout,
            visible: vec![length],
            sealed: true,
            wait_reply: json!({ "settled": true, "exit_code": exit_code }),
            ..Self::default()
        }
    }
}

/// The scripted services double for one search scan.
#[derive(Debug)]
struct FakeState {
    root: String,
    contains: bool,
    stat: Result<&'static str, String>,
    resolve_rg: Result<String, String>,
    spawn: Result<String, String>,
    plans: VecDeque<ProcessPlan>,
    current: Option<ProcessPlan>,
    boundary_index: usize,
    spawn_payloads: Vec<Value>,
    subprocess_calls: usize,
    wait_calls: usize,
    read_offset: usize,
    read_stream_calls: usize,
    cancel_after_reads: Option<usize>,
    cancelled: bool,
    terminate_calls: usize,
    dispose_calls: usize,
}

impl Default for FakeState {
    fn default() -> Self {
        Self {
            root: "/workspace".to_owned(),
            contains: true,
            stat: Ok("directory"),
            resolve_rg: Ok("/usr/bin/rg".to_owned()),
            spawn: Ok("h1".to_owned()),
            plans: VecDeque::new(),
            current: None,
            boundary_index: 0,
            spawn_payloads: Vec::new(),
            subprocess_calls: 0,
            wait_calls: 0,
            read_offset: 0,
            read_stream_calls: 0,
            cancel_after_reads: None,
            cancelled: false,
            terminate_calls: 0,
            dispose_calls: 0,
        }
    }
}

/// The `Services` fake: fs scope/stat plus the subprocess script.
#[derive(Debug)]
struct Fake {
    state: Mutex<FakeState>,
}

impl Fake {
    fn new(plan: ProcessPlan) -> Self {
        let fake = Self {
            state: Mutex::new(FakeState::default()),
        };
        fake.push_plan(plan);
        fake
    }

    fn empty() -> Self {
        Self {
            state: Mutex::new(FakeState::default()),
        }
    }

    fn push_plan(&self, plan: ProcessPlan) {
        self.state.lock().expect("fake state").plans.push_back(plan);
    }

    fn with(self, update: impl FnOnce(&mut FakeState)) -> Self {
        update(&mut self.state.lock().expect("fake state"));
        self
    }

    fn snapshot(&self) -> FakeState {
        let state = self.state.lock().expect("fake state");
        FakeState {
            root: state.root.clone(),
            contains: state.contains,
            stat: state.stat.clone(),
            resolve_rg: state.resolve_rg.clone(),
            spawn: state.spawn.clone(),
            plans: VecDeque::new(),
            current: state.current.clone(),
            boundary_index: state.boundary_index,
            spawn_payloads: state.spawn_payloads.clone(),
            subprocess_calls: state.subprocess_calls,
            wait_calls: state.wait_calls,
            read_offset: state.read_offset,
            read_stream_calls: state.read_stream_calls,
            cancel_after_reads: state.cancel_after_reads,
            cancelled: state.cancelled,
            terminate_calls: state.terminate_calls,
            dispose_calls: state.dispose_calls,
        }
    }
}

impl Services for Fake {
    fn fs_resolve(&self, path: &str) -> Result<Result<FsTarget, String>, String> {
        Ok(Ok(FsTarget {
            target_key: path.to_owned(),
            display_path: path.to_owned(),
        }))
    }

    fn fs_stat(&self, target: &FsTarget) -> Result<Result<FileInfo, String>, String> {
        let state = self.state.lock().expect("fake state");
        match &state.stat {
            Ok(kind) => Ok(Ok(FileInfo {
                kind: (*kind).to_owned(),
                size: 0,
                display_path: target.display_path.clone(),
                version: "v1".to_owned(),
            })),
            Err(code) => Ok(Err(code.clone())),
        }
    }

    fn fs_read_bytes(
        &self,
        _target: &FsTarget,
        _max_bytes: u64,
    ) -> Result<Result<Vec<u8>, String>, String> {
        Ok(Ok(Vec::new()))
    }

    fn fs_mkdir(&self, _path: &str) -> Result<(), String> {
        Ok(())
    }

    fn max_file_bytes(&self) -> u64 {
        0
    }

    fn content_type(&self, _display_path: &str) -> String {
        "application/octet-stream".to_owned()
    }

    fn session_export_text(&self, _session_id: &str) -> Result<Option<String>, String> {
        Ok(None)
    }

    fn list_session_headers(&self) -> Result<Vec<crate::services::SessionHeaderRow>, String> {
        Ok(Vec::new())
    }

    fn read_file_attachment(&self, _reference: &Value) -> Result<Vec<u8>, String> {
        Ok(Vec::new())
    }

    fn read_image_attachment(&self, _reference: &Value) -> Result<Vec<u8>, String> {
        Ok(Vec::new())
    }

    fn fs_list_dir(&self, _target: &FsTarget) -> Result<Result<Vec<DirEntryRow>, String>, String> {
        Ok(Ok(Vec::new()))
    }

    fn call_cancelled(&self) -> bool {
        let state = self.state.lock().expect("fake state");
        state.cancelled
            || state
                .cancel_after_reads
                .is_some_and(|reads| state.read_stream_calls >= reads)
    }

    fn call(&self, service: &str, method: u32, payload: &Value) -> Result<Value, String> {
        if service == session_persistence::SERVICE_NAME
            && method == session_persistence::METHOD_PERSISTED_LIST
        {
            let root = self.state.lock().expect("fake state").root.clone();
            return Ok(json!({
                "sessions": [{ "header": { "id": "s1", "cwd": root } }],
            }));
        }
        if service == working_directory::SERVICE_NAME && method == working_directory::METHOD_GET {
            let root = self.state.lock().expect("fake state").root.clone();
            return Ok(json!({ "cwd": root }));
        }
        if service == fs_wire::SERVICE_NAME && method == fs_wire::METHOD_CONTAINS {
            let contained = self.state.lock().expect("fake state").contains;
            return Ok(json!({ "contained": contained }));
        }
        if service != subprocess_wire::SERVICE_NAME {
            return Err(format!("unexpected service call {service}#{method}"));
        }
        let mut state = self.state.lock().expect("fake state");
        state.subprocess_calls += 1;
        match method {
            subprocess_wire::METHOD_RESOLVE_EXECUTABLE => match &state.resolve_rg {
                Ok(path) => Ok(json!({ "path": path })),
                Err(error) => Err(error.clone()),
            },
            subprocess_wire::METHOD_SPAWN => {
                state.spawn_payloads.push(payload.clone());
                let spawn_result = state.spawn.clone();
                match spawn_result {
                    Ok(handle) => {
                        let plan = state
                            .plans
                            .pop_front()
                            .or_else(|| state.current.clone())
                            .unwrap_or_default();
                        state.current = Some(plan);
                        state.boundary_index = 0;
                        state.read_offset = 0;
                        Ok(json!({ "handle": handle }))
                    }
                    Err(error) => Err(error),
                }
            }
            subprocess_wire::METHOD_READ_STREAM => {
                state.read_stream_calls += 1;
                let plan = state.current.clone().unwrap_or_default();
                if let Some(error) = &plan.read_stream_error {
                    return Err(error.clone());
                }
                let boundary = state.boundary_index;
                state.boundary_index += 1;
                let bytes = plan.stdout.as_slice();
                let visible = plan
                    .visible
                    .get(boundary)
                    .copied()
                    .unwrap_or(bytes.len())
                    .min(bytes.len());
                let start = state.read_offset.min(visible);
                let end = visible.max(start);
                let data = encode_base64(&bytes[start..end]);
                state.read_offset = end;
                let eof = plan.sealed && state.boundary_index >= plan.visible.len();
                Ok(json!({ "data": data, "eof": eof }))
            }
            subprocess_wire::METHOD_WAIT => {
                state.wait_calls += 1;
                let plan = state.current.clone().unwrap_or_default();
                if let Some(error) = &plan.wait_error {
                    return Err(error.clone());
                }
                Ok(plan.wait_reply)
            }
            subprocess_wire::METHOD_READ => {
                let plan = state.current.clone().unwrap_or_default();
                Ok(json!({
                    "text": plan.stderr,
                    "next_offset": plan.stderr.len(),
                    "lossy": false,
                }))
            }
            subprocess_wire::METHOD_TERMINATE => {
                state.terminate_calls += 1;
                Ok(json!({}))
            }
            subprocess_wire::METHOD_DISPOSE => {
                state.dispose_calls += 1;
                state.current = None;
                drop(state);
                Ok(json!({}))
            }
            other => Err(format!("unexpected subprocess method {other}")),
        }
    }
}

fn limits(max_results: usize, max_entries: usize, timeout_ms: u64) -> SearchLimits {
    SearchLimits {
        max_results,
        max_entries,
        timeout_ms,
        stderr_max_bytes: 65_536,
    }
}

fn args_with(query: &str, request: Value) -> Value {
    let mut request = request;
    if let Some(object) = request.as_object_mut() {
        object.insert("query".to_owned(), json!(query));
    }
    json!({
        "workspaceFileScopeId": "s1",
        "location": { "path": "/workspace" },
        "request": request,
    })
}

fn args(query: &str) -> Value {
    args_with(
        query,
        json!({
            "excludedPaths": [],
            "includeHidden": false,
            "respectGitignore": false,
        }),
    )
}

fn value_of(result: RpcResult) -> Value {
    let RpcResult::Ok(success) = result else {
        panic!("the call answers the value: {result:?}");
    };
    success.value.expect("the success carries a value")
}

fn failure_of(result: RpcResult) -> RpcError {
    let RpcResult::Err(failure) = result else {
        panic!("the call answers an error: {result:?}");
    };
    failure.error
}

fn matches_of(value: &Value) -> Vec<&str> {
    value["matches"]
        .as_array()
        .expect("matches array")
        .iter()
        .map(|entry| entry["path"].as_str().expect("match path"))
        .collect()
}

#[test]
fn search_argv_builds_the_dsh_ripgrep_arguments() {
    let spec = SearchSpec {
        cwd: "/workspace".to_owned(),
        query: "q".to_owned(),
        excluded_paths: vec!["node_modules".to_owned(), "a/b".to_owned()],
        include_hidden: false,
        respect_gitignore: true,
    };
    let argv = search_argv(&spec, false);
    assert_eq!(
        argv,
        vec![
            "--files",
            "--null",
            "--path-separator=/",
            "--glob=!.git",
            "--glob=!.svn",
            "--glob=!.hg",
            "--glob=!.bzr",
            "--glob=!.jj",
            "--glob=!.sl",
            "--glob=!node_modules",
            "--glob=!/a/b",
        ]
    );
    let hidden = SearchSpec {
        excluded_paths: vec!["[x*/?".to_owned(), "{a,b}!".to_owned()],
        include_hidden: true,
        respect_gitignore: false,
        ..spec
    };
    let argv = search_argv(&hidden, true);
    let head: Vec<&str> = argv.iter().take(6).map(String::as_str).collect();
    assert_eq!(
        head,
        vec![
            "--files",
            "--sort=path",
            "--null",
            "--path-separator=/",
            "--hidden",
            "--no-ignore",
        ]
    );
    assert!(
        argv.contains(&"--glob=!/\\[x\\*/\\?".to_owned()),
        "{argv:?}"
    );
    assert!(
        argv.contains(&"--glob=!\\{a,b\\}\\!".to_owned()),
        "{argv:?}"
    );
}

#[test]
fn search_dispatch_matches_names_paths_and_sorts_shallow_first() {
    let fake = Fake::new(ProcessPlan::sealed(
        "src/deep/Button.tsx\0BUTTON.md\0notes.txt\0src/button-group/a\0src/button-group/b\0",
        0,
    ));
    let value = value_of(search_with_limits(
        &fake,
        &args("  button "),
        SearchLimits::default(),
    ));
    assert_eq!(
        value["matches"],
        json!([
            { "path": "BUTTON.md", "type": "file" },
            { "path": "src/button-group", "type": "directory" },
            { "path": "src/deep/Button.tsx", "type": "file" },
        ])
    );
    assert_eq!(value["truncated"], false);
    assert_eq!(value["incomplete"], false);
    // The `/` query matches relative paths and keeps depth-first ordering.
    let fake = Fake::new(ProcessPlan::sealed(
        "src/app/main.ts\0lib/src/app.ts\0other/main.ts\0",
        0,
    ));
    let value = value_of(search_with_limits(
        &fake,
        &args("SRC/APP"),
        SearchLimits::default(),
    ));
    assert_eq!(
        matches_of(&value),
        vec!["src/app", "lib/src/app.ts", "src/app/main.ts"]
    );
    // The spawn carries the resolved executable, --no-config, and the
    // canonical directory.
    let state = fake.snapshot();
    let spawn = &state.spawn_payloads[0];
    assert_eq!(spawn["argv"][0], "/usr/bin/rg");
    assert_eq!(spawn["argv"][1], "--no-config");
    assert_eq!(spawn["argv"][2], "--files");
    assert_eq!(spawn["cwd"], "/workspace");
    assert_eq!(spawn["stdio"]["stdout"], json!("pipe"));
    assert_eq!(spawn["grace_ms"], json!(3000.0));
    assert!(
        !spawn["argv"]
            .as_array()
            .expect("argv")
            .iter()
            .any(|value| value == "--sort=path")
    );
}

#[test]
fn search_dispatch_streams_records_caps_results_and_reports_trailing_data() {
    // Chunked reads split inside the byte stream: the collector processes
    // every complete record across waits.
    let mut plan = ProcessPlan::sealed("z1\0z2\0z3\0", 0);
    plan.visible = vec![3, 6, 9];
    let fake = Fake::new(plan);
    let value = value_of(search_with_limits(
        &fake,
        &args(" z "),
        SearchLimits::default(),
    ));
    assert_eq!(matches_of(&value), vec!["z1", "z2", "z3"]);
    assert_eq!(value["truncated"], false);
    assert_eq!(value["incomplete"], false);
    // A multibyte name split across raw slices is re-read whole from after
    // the last NUL instead of decoding replacement characters twice.
    let mut plan = ProcessPlan::sealed("z\u{e9}\0z2\0", 0);
    plan.visible = vec![2, 7];
    let fake = Fake::new(plan);
    let value = value_of(search_with_limits(
        &fake,
        &args("z"),
        SearchLimits::default(),
    ));
    assert_eq!(matches_of(&value), vec!["z2", "z\u{e9}"]);
    // The streamed reader requests bounded raw chunks until EOF.
    let state = fake.snapshot();
    assert_eq!(state.read_stream_calls, 2);
    assert!(
        state
            .spawn_payloads
            .iter()
            .any(|payload| payload["stdio"]["stdout"] == json!("pipe")),
        "stdout spawns as a raw pipe"
    );
    // A large sealed listing streams every chunk without dropping the tail.
    let mut large = String::with_capacity(600_000);
    for index in 0..80_000_u32 {
        let _ = write!(large, "z{index:05}\0");
    }
    let fake = Fake::new(ProcessPlan::sealed(&large, 0));
    let value = value_of(search_with_limits(
        &fake,
        &args("z"),
        limits(100_000, 100_000, 30_000),
    ));
    assert_eq!(value["matches"].as_array().expect("matches").len(), 80_000);
    assert_eq!(value["truncated"], false);
    assert_eq!(value["incomplete"], false);
    // A final record without a trailing NUL is still collected at seal.
    let fake = Fake::new(ProcessPlan::sealed("z1\0z2", 0));
    let value = value_of(search_with_limits(
        &fake,
        &args("z"),
        SearchLimits::default(),
    ));
    assert_eq!(matches_of(&value), vec!["z1", "z2"]);
    // More matches than the result cap sets `truncated` and cuts the list.
    let fake = Fake::new(ProcessPlan::sealed("z1\0z2\0z3\0", 0));
    let value = value_of(search_with_limits(
        &fake,
        &args("z"),
        limits(1, 100, 30_000),
    ));
    assert_eq!(matches_of(&value), vec!["z1"]);
    assert_eq!(value["truncated"], true);
}

#[test]
fn search_dispatch_rejects_a_blank_query_and_malformed_requests() {
    let fake = Fake::empty();
    let failure = failure_of(search(&fake, &args(" \t\u{feff}")));
    assert_eq!(failure.code, fr_wire::web_rpc::CODE_BAD_REQUEST);
    assert_eq!(failure.message, "query must not be blank");
    assert_eq!(fake.snapshot().subprocess_calls, 0);
    let failure = failure_of(search(
        &fake,
        &args_with("x", json!({ "excludedPaths": [], "includeHidden": false })),
    ));
    assert_eq!(failure.code, fr_wire::web_rpc::CODE_BAD_REQUEST);
    assert_eq!(
        failure.message,
        "request.respectGitignore must be a boolean"
    );
    let failure = failure_of(search(
        &fake,
        &json!({
            "workspaceFileScopeId": "s1",
            "location": { "path": "/workspace" },
            "request": { "query": 7, "excludedPaths": [], "includeHidden": false, "respectGitignore": false },
        }),
    ));
    assert_eq!(failure.code, fr_wire::web_rpc::CODE_BAD_REQUEST);
    assert_eq!(failure.message, "request.query must be a string");
    // NEL (U+0085) is Unicode whitespace but not in the ECMAScript trim set,
    // so it is a non-blank query.
    let fake = Fake::new(ProcessPlan::sealed("z\0", 0));
    let value = value_of(search(&fake, &args("\u{85}")));
    assert_eq!(matches_of(&value), Vec::<&str>::new());
}

#[test]
fn search_dispatch_refuses_an_unknown_session_scope() {
    let fake = Fake::empty();
    let args = json!({
        "workspaceFileScopeId": "missing",
        "location": { "path": "/workspace" },
        "request": { "query": "z", "excludedPaths": [], "includeHidden": false, "respectGitignore": false },
    });
    let failure = failure_of(search(&fake, &args));
    assert_eq!(failure.code, "gateway/lookup-not-found");
    assert_eq!(failure.details["field"], "workspaceFileScopeId");
    assert_eq!(fake.snapshot().subprocess_calls, 0);
}

#[test]
fn search_dispatch_refuses_an_outside_directory_and_unauthorized_host_before_spawning() {
    let fake = Fake::new(ProcessPlan::sealed("z1\0", 0)).with(|state| state.contains = false);
    let failure = failure_of(search(&fake, &args("z")));
    assert_eq!(failure.code, "workspace-file/outside-workspace");
    assert_eq!(failure.message, "\"/workspace\" is outside the workspace");
    assert_eq!(failure.details["path"], "/workspace");
    assert_eq!(fake.snapshot().subprocess_calls, 0);
    let fake = Fake::empty();
    let failure = failure_of(search(
        &fake,
        &json!({
            "workspaceFileScopeId": "s1",
            "location": { "hostId": "dev-01", "path": "/workspace" },
            "request": { "query": "z", "excludedPaths": [], "includeHidden": false, "respectGitignore": false },
        }),
    ));
    assert_eq!(failure.code, "workspace-file/host-not-authorized");
    assert_eq!(failure.details["host"], "dev-01");
    assert_eq!(fake.snapshot().subprocess_calls, 0);
}

#[test]
fn search_dispatch_maps_missing_and_non_directory_targets() {
    let fake = Fake::new(ProcessPlan::sealed("z\0", 0))
        .with(|state| state.stat = Err("FS_NOT_FOUND".to_owned()));
    let failure = failure_of(search(&fake, &args("z")));
    assert_eq!(failure.code, "workspace-file/not-found");
    assert_eq!(failure.message, "no entry at \"/workspace\"");
    assert_eq!(failure.details["path"], "/workspace");
    let fake = Fake::new(ProcessPlan::sealed("z\0", 0)).with(|state| state.stat = Ok("file"));
    let failure = failure_of(search(&fake, &args("z")));
    assert_eq!(failure.code, "workspace-file/not-directory");
    assert_eq!(failure.message, "\"/workspace\" is a file");
    assert_eq!(failure.details["kind"], "file");
    assert_eq!(fake.snapshot().subprocess_calls, 0);
}

#[test]
fn search_dispatch_relists_path_sorted_after_hitting_the_entry_cap() {
    // The unsorted pass hits the two-file cap and is terminated; the
    // sorted relist ends within the cap, so the answer is complete.
    let fake = Fake::new(ProcessPlan::sealed("z/z2\0a0\0b0\0", 0));
    fake.push_plan(ProcessPlan::sealed("a0\0b0\0", 0));
    let value = value_of(search_with_limits(&fake, &args("0"), limits(10, 2, 30_000)));
    assert_eq!(matches_of(&value), vec!["a0", "b0"]);
    assert_eq!(value["truncated"], false);
    assert_eq!(value["incomplete"], false);
    let state = fake.snapshot();
    assert_eq!(state.spawn_payloads.len(), 2);
    let first: Vec<&Value> = state.spawn_payloads[0]["argv"]
        .as_array()
        .expect("argv")
        .iter()
        .collect();
    assert!(
        !first.iter().any(|value| **value == json!("--sort=path")),
        "the first listing is unsorted"
    );
    let second = state.spawn_payloads[1]["argv"]
        .as_array()
        .expect("argv")
        .iter()
        .filter_map(Value::as_str)
        .collect::<Vec<_>>();
    let files_index = second
        .iter()
        .position(|arg| *arg == "--files")
        .expect("--files");
    assert_eq!(second[files_index + 1], "--sort=path");
    assert_eq!(state.terminate_calls, 1);
    assert_eq!(state.dispose_calls, 2);
    // A sorted relist that still exceeds the cap terminates and reports
    // the search incomplete.
    let fake = Fake::new(ProcessPlan::sealed("z/z2\0a0\0b0\0", 0));
    fake.push_plan(ProcessPlan::sealed("a0\0b0\0c0\0", 0));
    let value = value_of(search_with_limits(&fake, &args("0"), limits(10, 2, 30_000)));
    assert_eq!(matches_of(&value), vec!["a0", "b0"]);
    assert_eq!(value["incomplete"], true);
    assert_eq!(fake.snapshot().terminate_calls, 2);
}

#[test]
fn search_dispatch_classifies_exit_codes_and_launch_failures() {
    // Exit 2 reports partial discovery as incomplete with matches kept.
    let fake = Fake::new(ProcessPlan::sealed("z1\0", 2));
    let value = value_of(search(&fake, &args("z")));
    assert_eq!(matches_of(&value), vec!["z1"]);
    assert_eq!(value["incomplete"], true);
    // An unexpected exit code fails with the dsh message and stderr tail.
    let mut plan = ProcessPlan::sealed("z1\0", 3);
    plan.stderr = "boom\n".to_owned();
    let fake = Fake::new(plan);
    let failure = failure_of(search(&fake, &args("z")));
    assert_eq!(failure.code, "workspace-file/search-failed");
    assert_eq!(
        failure.message,
        "Workspace file search exited with code 3 and signal null; check the subprocess provider: boom"
    );
    // A signal death names the signal and a null exit code.
    let mut plan = ProcessPlan::sealed("", 0);
    plan.wait_reply = json!({ "settled": true, "signal": "SIGKILL" });
    let fake = Fake::new(plan);
    let failure = failure_of(search(&fake, &args("z")));
    assert_eq!(
        failure.message,
        "Workspace file search exited with code null and signal SIGKILL; check the subprocess provider"
    );
    // A spawn failure carries the launch text with the cause.
    let fake = Fake::new(ProcessPlan::sealed("z1\0", 0))
        .with(|state| state.spawn = Err("no rg".to_owned()));
    let failure = failure_of(search(&fake, &args("z")));
    assert_eq!(failure.code, "workspace-file/search-failed");
    assert_eq!(
        failure.message,
        "Could not launch or read workspace file search: no rg; the subprocess provider must be able to execute the packaged ripgrep binary"
    );
    // An absent optional subprocess provider answers the dsh missing-provider
    // text instead of the launch/read diagnosis.
    let fake = Fake::new(ProcessPlan::sealed("z1\0", 0)).with(|state| {
        state.resolve_rg = Err(
            "require subprocess.10 failed with host status -4: {\"class\":\"logic\",\"code\":\"inactive_dependency\",\"message\":\"cannot get required service \\\"subprocess\\\" in inactive context\"}"
                .to_owned(),
        );
    });
    let failure = failure_of(search(&fake, &args("z")));
    assert_eq!(failure.code, "workspace-file/search-failed");
    assert_eq!(
        failure.message,
        "Workspace file search requires a subprocess provider"
    );
    // A read/wait fault keeps the same launch/read text.
    let fake = Fake::new(ProcessPlan {
        read_stream_error: Some("pipe broke".to_owned()),
        ..ProcessPlan::sealed("z1\0", 0)
    });
    let failure = failure_of(search(&fake, &args("z")));
    assert!(
        failure.message.contains("pipe broke"),
        "{}",
        failure.message
    );
    assert!(
        failure
            .message
            .starts_with("Could not launch or read workspace file search: ")
    );
    assert_eq!(fake.snapshot().terminate_calls, 1);
}

#[test]
fn search_dispatch_fails_on_timeout_and_collects_invalid_utf8_records() {
    let fake = Fake::new(ProcessPlan {
        sealed: false,
        ..ProcessPlan::default()
    });
    let failure = failure_of(search_with_limits(&fake, &args("z"), limits(10, 100, 1)));
    assert_eq!(failure.code, "workspace-file/search-failed");
    assert_eq!(
        failure.message,
        "Workspace file search timed out; narrow the workspace or increase search.timeoutMs"
    );
    let state = fake.snapshot();
    assert_eq!(state.terminate_calls, 1);
    assert_eq!(state.dispose_calls, 1);
    // Raw pipe bytes that are not valid UTF-8 decode lossily per record (the
    // dsh streaming decoder shape) instead of failing or truncating the scan.
    let fake = Fake::new(ProcessPlan::sealed_bytes(b"z\xff\0z2\0".to_vec(), 0));
    let value = value_of(search(&fake, &args("z")));
    assert_eq!(matches_of(&value), vec!["z2", "z\u{fffd}"]);
    // When cleanup cannot confirm settlement the handle row stays tracked
    // instead of being disposed while the managed range may still be alive.
    let fake = Fake::new(ProcessPlan {
        sealed: false,
        wait_error: Some("wait broke".to_owned()),
        ..ProcessPlan::default()
    });
    let failure = failure_of(search_with_limits(&fake, &args("z"), limits(10, 100, 1)));
    assert!(failure.message.contains("timed out"), "{}", failure.message);
    let state = fake.snapshot();
    assert_eq!(state.terminate_calls, 1);
    assert_eq!(state.dispose_calls, 0);
}

#[test]
fn search_dispatch_stops_and_reports_gateway_cancelled_when_the_call_is_aborted() {
    // A cancel recorded before the scan starts never spawns ripgrep.
    let fake = Fake::empty().with(|state| state.cancelled = true);
    let failure = failure_of(search(&fake, &args("z")));
    assert_eq!(failure.code, "gateway/cancelled");
    assert_eq!(
        failure.message,
        "Remote invocation \"workspaceFiles/search\" was aborted"
    );
    assert_eq!(fake.snapshot().spawn_payloads.len(), 0);
    // A cancel arriving during the streamed scan terminates the running
    // search process and answers the same cancelled failure.
    let mut plan = ProcessPlan::sealed("z1\0z2\0z3\0", 0);
    plan.visible = vec![2, 4, 6, 8];
    let fake = Fake::new(plan).with(|state| state.cancel_after_reads = Some(1));
    let failure = failure_of(search(&fake, &args("z")));
    assert_eq!(failure.code, "gateway/cancelled");
    let state = fake.snapshot();
    assert_eq!(state.read_stream_calls, 1);
    assert_eq!(state.terminate_calls, 1);
    assert_eq!(state.dispose_calls, 1);
    // A cancel recorded after stdout closed but before the process settles is
    // observed by the settlement wait and still answers cancelled.
    let fake = Fake::new(ProcessPlan::sealed("z1\0z2\0", 0))
        .with(|state| state.cancel_after_reads = Some(1));
    let failure = failure_of(search(&fake, &args("z")));
    assert_eq!(failure.code, "gateway/cancelled");
    let state = fake.snapshot();
    assert_eq!(state.read_stream_calls, 1);
    assert_eq!(state.terminate_calls, 1);
    assert_eq!(state.dispose_calls, 1);
}

#[test]
fn search_descriptor_registers_the_sixth_rpc_as_session_scoped() {
    let documents = crate::descriptors::descriptors();
    let document = documents
        .iter()
        .find(|document| {
            document["namespace"] == "workspaceFiles" && document["method"] == "search"
        })
        .expect("workspaceFiles/search descriptor");
    assert_eq!(document["mode"], "unary");
    assert_eq!(document["resources"]["method"], 8);
    let fields: Vec<&str> = document["parameters"]
        .as_array()
        .expect("parameters")
        .iter()
        .filter_map(|parameter| parameter["wire"].as_str())
        .collect();
    assert_eq!(fields, vec!["workspaceFileScopeId", "location", "request"]);
    let fake = Fake::new(ProcessPlan::sealed("z1\0", 0));
    let result = workspace_files_dispatch(&fake, "search", &args("z"));
    assert!(
        result.is_some(),
        "the search method is owned by the namespace"
    );
}
