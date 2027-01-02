// Rust guideline compliant 2026-11-26
//! The roster adapter behavior pins (one contract scenario per Rule;
//! the scripted `Services` double is the session tests' shape).

use super::*;
use crate::roster::feedback::{message_feedback_dispatch, session_feedback_dispatch};
use crate::services::{DirEntryRow, FileInfo, FsTarget};
use fr_wire::services::{
    message_feedback as message_feedback_wire, session_feedback as session_feedback_wire,
};
use serde_json::json;
use std::collections::BTreeMap;
use std::sync::Mutex;

/// Unwraps a success reply's value (the tests all answer `value(...)`).
fn value_of(reply: RpcResult) -> Value {
    let RpcResult::Ok(success) = reply else {
        panic!("the call answers the value: {reply:?}");
    };
    success.value.expect("the success carries a value")
}

/// The scripted services double: one recorded call per face.
#[derive(Debug, Default)]
struct Scripted {
    calls: Mutex<Vec<(String, u32)>>,
    /// The replies by `(service, method)`.
    replies: BTreeMap<(String, u32), Value>,
    /// The fs read-text reply.
    text: Mutex<String>,
    /// The fs resolve verdict: canonical per path.
    canonical: Mutex<BTreeMap<String, String>>,
    directories: Mutex<std::collections::BTreeSet<String>>,
}

impl Scripted {
    fn with(mut self, service: &str, method: u32, reply: Value) -> Self {
        self.replies.insert((service.to_owned(), method), reply);
        self
    }

    fn with_text(self, text: &str) -> Self {
        *self.text.lock().unwrap() = text.to_owned();
        self.with(
            fs_wire::SERVICE_NAME,
            fs_wire::METHOD_READ_TEXT,
            json!({ "text": text }),
        )
    }

    fn calls_of(&self, service: &str, method: u32) -> usize {
        self.calls
            .lock()
            .unwrap()
            .iter()
            .filter(|(name, called)| name == service && *called == method)
            .count()
    }
}

impl Services for Scripted {
    fn fs_resolve(&self, path: &str) -> Result<Result<FsTarget, String>, String> {
        let canonical = self
            .canonical
            .lock()
            .unwrap()
            .get(path)
            .cloned()
            .unwrap_or_else(|| path.to_owned());
        Ok(Ok(FsTarget {
            target_key: canonical.clone(),
            display_path: canonical,
        }))
    }

    fn fs_stat(&self, target: &FsTarget) -> Result<Result<FileInfo, String>, String> {
        let directory = self
            .directories
            .lock()
            .unwrap()
            .contains(&target.target_key);
        Ok(Ok(FileInfo {
            kind: if directory { "directory" } else { "file" }.to_owned(),
            size: 100,
            display_path: target.display_path.clone(),
            version: "v1".to_owned(),
        }))
    }

    fn fs_read_bytes(
        &self,
        _target: &FsTarget,
        max_bytes: u64,
    ) -> Result<Result<Vec<u8>, String>, String> {
        Ok(Ok(vec![0_u8; max_bytes.min(5) as usize]))
    }

    fn max_file_bytes(&self) -> u64 {
        20 * 1024 * 1024
    }

    fn content_type(&self, _display_path: &str) -> String {
        "application/octet-stream".to_owned()
    }

    fn session_export_text(&self, _session_id: &str) -> Result<Option<String>, String> {
        Ok(None)
    }

    fn list_session_headers(&self) -> Result<Vec<crate::services::SessionHeaderRow>, String> {
        Ok(vec![crate::services::SessionHeaderRow {
            id: "s1".to_owned(),
            parent: None,
        }])
    }

    fn read_file_attachment(&self, _reference: &Value) -> Result<Vec<u8>, String> {
        Ok(Vec::new())
    }

    fn read_image_attachment(&self, _reference: &Value) -> Result<Vec<u8>, String> {
        Ok(Vec::new())
    }

    fn fs_list_dir(&self, target: &FsTarget) -> Result<Result<Vec<DirEntryRow>, String>, String> {
        Ok(Ok(vec![
            DirEntryRow {
                display_path: format!("{}/crates", target.display_path),
                kind: "directory".to_owned(),
            },
            DirEntryRow {
                display_path: format!("{}/README.md", target.display_path),
                kind: "file".to_owned(),
            },
        ]))
    }

    fn fs_mkdir(&self, path: &str) -> Result<(), String> {
        let mut roots = self.directories.lock().unwrap();
        if roots.contains(path) {
            return Err(format!("{path} already exists"));
        }
        roots.insert(path.to_owned());
        drop(roots);
        Ok(())
    }

    fn call(&self, service: &str, method: u32, _payload: &Value) -> Result<Value, String> {
        self.calls
            .lock()
            .unwrap()
            .push((service.to_owned(), method));
        if let Some(reply) = self.replies.get(&(service.to_owned(), method)) {
            return Ok(reply.clone());
        }
        if service == session_persistence::SERVICE_NAME
            && method == session_persistence::METHOD_PERSISTED_LIST
        {
            return Ok(json!({
                "sessions": [{ "header": { "id": "s1", "cwd": "/" } }],
            }));
        }
        Ok(Value::Null)
    }
}

// ---- Rule: domain-registry (adapter forwarder + error mapping) ----

#[test]
fn the_workspace_create_forwards_and_maps_the_invalid_path_error() {
    let services = Scripted::default().with(
        workspace_wire::SERVICE_NAME,
        workspace_wire::METHOD_CREATE,
        json!({ "error": "cannot create a Workspace at \"/tmp/file-a\": path is not a directory" }),
    );
    let result =
        workspace_dispatch(&services, "create", &json!({ "path": "/tmp/file-a" })).expect("owned");
    let RpcResult::Err(failure) = result else {
        panic!("the invalid path answers the error: {result:?}");
    };
    assert_eq!(failure.error.code, "workspace/invalid-path");
    assert_eq!(failure.error.details["path"], "/tmp/file-a");
    assert_eq!(
        services.calls_of(workspace_wire::SERVICE_NAME, workspace_wire::METHOD_CREATE),
        1
    );
}

#[test]
fn the_workspace_create_answers_the_view_and_created_flag() {
    let services = Scripted::default().with(
        workspace_wire::SERVICE_NAME,
        workspace_wire::METHOD_CREATE,
        json!({
            "workspace": {
                "workspaceId": "w1", "path": "/tmp/ws-a", "title": "ws-a",
                "sessionIds": [], "createdAt": "t", "updatedAt": "t",
            },
            "created": true,
        }),
    );
    let result =
        workspace_dispatch(&services, "create", &json!({ "path": "/tmp/ws-a" })).expect("owned");
    let reply = value_of(result);
    assert_eq!(reply["created"], true);
    assert_eq!(reply["workspace"]["workspaceId"], "w1");
}

#[test]
fn the_registry_refusals_map_onto_their_codes() {
    // name-conflict.
    let services = Scripted::default().with(
        workspace_wire::SERVICE_NAME,
        workspace_wire::METHOD_RENAME,
        json!({ "error": "Workspace name 'one' is already in use" }),
    );
    let result = workspace_dispatch(
        &services,
        "rename",
        &json!({ "workspaceId": "w2", "title": "one" }),
    )
    .expect("owned");
    let RpcResult::Err(failure) = result else {
        panic!("the conflict answers the error");
    };
    assert_eq!(failure.error.code, "workspace/name-conflict");
    assert_eq!(failure.error.details["name"], "one");
    // not-found (reorder).
    let services = Scripted::default().with(
        workspace_wire::SERVICE_NAME,
        workspace_wire::METHOD_INSERT_BEFORE,
        json!({ "error": "cannot reorder unknown workspace 'w3'" }),
    );
    let result = workspace_dispatch(
        &services,
        "insertBefore",
        &json!({ "workspaceId": "w1", "beforeWorkspaceId": "w3" }),
    )
    .expect("owned");
    let RpcResult::Err(failure) = result else {
        panic!("the reorder miss answers the error");
    };
    assert_eq!(failure.error.code, "workspace/not-found");
    assert_eq!(failure.error.details["workspaceId"], "w3");
    // session/not-found (archive).
    let services = Scripted::default().with(
        workspace_wire::SERVICE_NAME,
        workspace_wire::METHOD_ARCHIVE_SESSION,
        json!({ "error": "cannot archive session 's9': live sessions and session persistence hold no such session" }),
    );
    let result = workspace_dispatch(&services, "archiveSession", &json!({ "sessionId": "s9" }))
        .expect("owned");
    let RpcResult::Err(failure) = result else {
        panic!("the archive miss answers the error");
    };
    assert_eq!(failure.error.code, "session/not-found");
    assert_eq!(failure.error.details["sessionId"], "s9");
    // pin archived → gateway/bad-request (the dsh mapping).
    let services = Scripted::default().with(
        workspace_wire::SERVICE_NAME,
        workspace_wire::METHOD_PIN_SESSION,
        json!({ "error": "cannot pin session 's1': the session is archived" }),
    );
    let result =
        workspace_dispatch(&services, "pinSession", &json!({ "sessionId": "s1" })).expect("owned");
    let RpcResult::Err(failure) = result else {
        panic!("the archived pin answers the error");
    };
    assert_eq!(failure.error.code, fr_wire::web_rpc::CODE_BAD_REQUEST);
}

#[test]
fn the_archive_admission_rpcs_forward_and_map_active_errors() {
    // archiveSession forwards stopActivity.
    let services = Scripted::default().with(
        workspace_wire::SERVICE_NAME,
        workspace_wire::METHOD_ARCHIVE_SESSION,
        json!({ "archivedSessionIds": ["s1"] }),
    );
    let result = workspace_dispatch(
        &services,
        "archiveSession",
        &json!({ "sessionId": "s1", "stopActivity": true }),
    )
    .expect("owned");
    assert_eq!(value_of(result)["archivedSessionIds"][0], "s1");
    // The structured active refusal maps workspace/session-active with the
    // activity details.
    let services = Scripted::default().with(
        workspace_wire::SERVICE_NAME,
        workspace_wire::METHOD_ARCHIVE_SESSION,
        json!({ "error": {
            "code": "workspace/session-active",
            "message": "cannot archive session 's1': the session is active (turn)",
            "details": { "sessionId": "s1", "activity": [{ "kind": "turn" }] },
        } }),
    );
    let result = workspace_dispatch(&services, "archiveSession", &json!({ "sessionId": "s1" }))
        .expect("owned");
    let RpcResult::Err(failure) = result else {
        panic!("the active session answers the error: {result:?}");
    };
    assert_eq!(failure.error.code, "workspace/session-active");
    assert_eq!(failure.error.details["sessionId"], "s1");
    assert_eq!(failure.error.details["activity"][0]["kind"], "turn");
    // archiveAllSessions maps the unknown workspace to workspace/not-found.
    let services = Scripted::default().with(
        workspace_wire::SERVICE_NAME,
        workspace_wire::METHOD_ARCHIVE_ALL_SESSIONS,
        json!({ "workspace": null }),
    );
    let result = workspace_dispatch(
        &services,
        "archiveAllSessions",
        &json!({ "workspaceId": "w9" }),
    )
    .expect("owned");
    let RpcResult::Err(failure) = result else {
        panic!("the unknown workspace answers the error: {result:?}");
    };
    assert_eq!(failure.error.code, "workspace/not-found");
    assert_eq!(failure.error.message, "Workspace \"w9\" not found");
    // The structured sessions-active refusal maps through with its details.
    let services = Scripted::default().with(
        workspace_wire::SERVICE_NAME,
        workspace_wire::METHOD_ARCHIVE_ALL_SESSIONS,
        json!({ "error": {
            "code": "workspace/sessions-active",
            "message": "cannot archive the sessions of workspace 'w1': 1 session(s) are active (s1)",
            "details": { "workspaceId": "w1", "sessions": [{ "sessionId": "s1", "activity": [] }] },
        } }),
    );
    let result = workspace_dispatch(
        &services,
        "archiveAllSessions",
        &json!({ "workspaceId": "w1" }),
    )
    .expect("owned");
    let RpcResult::Err(failure) = result else {
        panic!("the active workspace answers the error: {result:?}");
    };
    assert_eq!(failure.error.code, "workspace/sessions-active");
    assert_eq!(failure.error.details["workspaceId"], "w1");
    assert_eq!(failure.error.details["sessions"][0]["sessionId"], "s1");
}

#[test]
fn the_workspace_environment_rpcs_forward_and_map_refusals() {
    // updateEnvironment forwards the environment identity + resources.
    let services = Scripted::default().with(
        workspace_wire::SERVICE_NAME,
        workspace_wire::METHOD_ENVIRONMENT_SET_RESOURCES,
        json!({
            "environment": {
                "environmentId": "env-1",
                "resources": [{ "kind": "dir", "path": "/tmp/ws-a" }],
                "createdAt": "t",
                "updatedAt": "t",
            },
        }),
    );
    let result = workspace_dispatch(
        &services,
        "updateEnvironment",
        &json!({
            "environmentId": "env-1",
            "resources": [{ "kind": "dir", "path": "/tmp/ws-a" }],
        }),
    )
    .expect("owned");
    assert_eq!(value_of(result)["environment"]["environmentId"], "env-1");
    assert_eq!(
        services.calls_of(
            workspace_wire::SERVICE_NAME,
            workspace_wire::METHOD_ENVIRONMENT_SET_RESOURCES
        ),
        1
    );
    // An unknown environment answers workspace/environment-not-found with the
    // dsh message + details.
    let services = Scripted::default().with(
        workspace_wire::SERVICE_NAME,
        workspace_wire::METHOD_ENVIRONMENT_SET_RESOURCES,
        json!({ "error": "no environment has the id 'env-x'" }),
    );
    let result = workspace_dispatch(
        &services,
        "updateEnvironment",
        &json!({
            "environmentId": "env-x",
            "resources": [{ "kind": "dir", "path": "/tmp/ws-a" }],
        }),
    )
    .expect("owned");
    let RpcResult::Err(failure) = result else {
        panic!("the unknown environment answers the error: {result:?}");
    };
    assert_eq!(failure.error.code, "workspace/environment-not-found");
    assert_eq!(failure.error.message, "environment \"env-x\" not found");
    assert_eq!(failure.error.details["environmentId"], "env-x");
    // A refused resource list answers workspace/environment-resources-invalid
    // carrying the requested resources.
    let services = Scripted::default().with(
        workspace_wire::SERVICE_NAME,
        workspace_wire::METHOD_ENVIRONMENT_SET_RESOURCES,
        json!({ "error": "environment directory '/tmp/ws-a' is listed twice" }),
    );
    let resources = json!([
        { "kind": "dir", "path": "/tmp/ws-a" },
        { "kind": "dir", "path": "/tmp/ws-a" },
    ]);
    let result = workspace_dispatch(
        &services,
        "updateEnvironment",
        &json!({ "environmentId": "env-1", "resources": resources }),
    )
    .expect("owned");
    let RpcResult::Err(failure) = result else {
        panic!("the invalid resources answer the error: {result:?}");
    };
    assert_eq!(
        failure.error.code,
        "workspace/environment-resources-invalid"
    );
    assert_eq!(failure.error.details["resources"], resources);
    // checkResources forwards the list and answers the unavailable subset.
    let services = Scripted::default().with(
        workspace_wire::SERVICE_NAME,
        workspace_wire::METHOD_ENVIRONMENT_UNAVAILABLE,
        json!({ "unavailable": [{ "kind": "dir", "path": "/tmp/missing" }] }),
    );
    let result = workspace_dispatch(
        &services,
        "checkResources",
        &json!({
            "resources": [
                { "kind": "dir", "path": "/tmp/ws-a" },
                { "kind": "dir", "path": "/tmp/missing" },
            ],
        }),
    )
    .expect("owned");
    assert_eq!(value_of(result)["unavailable"][0]["path"], "/tmp/missing");
    assert_eq!(
        services.calls_of(
            workspace_wire::SERVICE_NAME,
            workspace_wire::METHOD_ENVIRONMENT_UNAVAILABLE
        ),
        1
    );
}

// ---- Rule: workspace-files ----

#[test]
fn the_workspace_files_read_cuts_the_requested_line_window() {
    let services = Scripted::default().with_text("one\ntwo\nthree\nfour\nfive\n");
    let args = json!({
        "workspaceFileScopeId": "s1",
        "location": { "path": "/tmp/ws-a/notes.txt" },
        "range": { "offset": 2, "limit": 3 },
    });
    let result = workspace_files_dispatch(&services, "read", &args).expect("owned");
    let reply = value_of(result);
    assert_eq!(reply["offset"], 2);
    assert_eq!(reply["text"], "two\nthree\nfour");
    assert_eq!(reply["lines"], 3);
    assert_eq!(reply["eof"], false);
    assert_eq!(reply["version"], "v1");
    assert_eq!(reply["absolutePath"], "/tmp/ws-a/notes.txt");
}

#[test]
fn the_workspace_files_read_refuses_nul_pages() {
    let services = Scripted::default().with_text("a\u{0}b");
    let args = json!({
        "workspaceFileScopeId": "s1",
        "location": { "path": "/tmp/ws-a/bin.dat" },
    });
    let result = workspace_files_dispatch(&services, "read", &args).expect("owned");
    let RpcResult::Err(failure) = result else {
        panic!("the NUL page answers the error");
    };
    assert_eq!(failure.error.code, "workspace-file/not-text");
    assert_eq!(failure.error.details["path"], "/tmp/ws-a/bin.dat");
}

#[test]
#[expect(
    clippy::too_many_lines,
    reason = "the contract scenario walks every validation arm of the location boundary in one ordered pass"
)]
fn the_workspace_files_location_validates_absolute_paths_and_hosts() {
    let services = Scripted::default().with_text("ok");
    // A relative path is refused (the dsh 0.4 absolute-path rule).
    let args = json!({
        "workspaceFileScopeId": "s1",
        "location": { "path": "notes.md" },
    });
    let result = workspace_files_dispatch(&services, "read", &args).expect("owned");
    let RpcResult::Err(failure) = result else {
        panic!("the relative path answers the error: {result:?}");
    };
    assert_eq!(failure.error.code, fr_wire::web_rpc::CODE_BAD_REQUEST);
    assert_eq!(failure.error.message, "path must be an absolute path");
    // A remote host is not authorized (fr composes no remote fs provider).
    let args = json!({
        "workspaceFileScopeId": "s1",
        "location": { "hostId": "dev-01", "path": "/tmp/ws-a/notes.md" },
    });
    let result = workspace_files_dispatch(&services, "stat", &args).expect("owned");
    let RpcResult::Err(failure) = result else {
        panic!("the remote host answers the error: {result:?}");
    };
    assert_eq!(failure.error.code, "workspace-file/host-not-authorized");
    assert_eq!(
        failure.error.message,
        "Execution host \"dev-01\" is not authorized for this Session"
    );
    assert_eq!(failure.error.details["host"], "dev-01");
    // An empty hostId is the bad-request shape.
    let args = json!({
        "workspaceFileScopeId": "s1",
        "location": { "hostId": "", "path": "/tmp/ws-a/notes.md" },
    });
    let result = workspace_files_dispatch(&services, "stat", &args).expect("owned");
    let RpcResult::Err(failure) = result else {
        panic!("the empty host answers the error: {result:?}");
    };
    assert_eq!(failure.error.code, fr_wire::web_rpc::CODE_BAD_REQUEST);
    assert_eq!(
        failure.error.message,
        "hostId must be a non-empty string when provided"
    );
    // A missing scope id is the bad-request shape.
    let args = json!({ "location": { "path": "/tmp/ws-a/notes.md" } });
    let result = workspace_files_dispatch(&services, "stat", &args).expect("owned");
    let RpcResult::Err(failure) = result else {
        panic!("the missing scope answers the error: {result:?}");
    };
    assert_eq!(failure.error.code, fr_wire::web_rpc::CODE_BAD_REQUEST);
    assert_eq!(
        failure.error.message,
        "workspaceFileScopeId must be a non-empty string"
    );
    // readBytes resolves a relative location path from the baseFile's
    // directory (dsh `relativePath`; neither side is confined).
    let services = Scripted::default().with(
        fs_wire::SERVICE_NAME,
        fs_wire::METHOD_READ_BYTES,
        json!({ "bytes": "YWJj" }),
    );
    let args = json!({
        "workspaceFileScopeId": "s1",
        "location": { "path": "./blob.bin" },
        "options": { "baseFile": "/tmp/ws-a/base.bin" },
    });
    let result = workspace_files_dispatch(&services, "readBytes", &args).expect("owned");
    assert_eq!(value_of(result)["absolutePath"], "/tmp/ws-a/blob.bin");
    // Parent traversal folds lexically from the base directory.
    let args = json!({
        "workspaceFileScopeId": "s1",
        "location": { "path": "../root.txt" },
        "options": { "baseFile": "/tmp/ws-a/nested/base.bin" },
    });
    let result = workspace_files_dispatch(&services, "readBytes", &args).expect("owned");
    assert_eq!(value_of(result)["absolutePath"], "/tmp/ws-a/root.txt");
    // A Windows base path keeps the process-path syntax and folds the
    // backslash-separated relative path.
    let args = json!({
        "workspaceFileScopeId": "s1",
        "location": { "path": "nested\\near.txt" },
        "options": { "baseFile": "C:\\external\\page.html" },
    });
    let result = workspace_files_dispatch(&services, "readBytes", &args).expect("owned");
    assert_eq!(
        value_of(result)["absolutePath"],
        "C:\\external\\nested\\near.txt"
    );
    // With baseFile, location.path must be relative (no absolute path or
    // scheme prefix).
    for path in ["/tmp/ws-a/blob.bin", "https://example.test/a.js", ""] {
        let args = json!({
            "workspaceFileScopeId": "s1",
            "location": { "path": path },
            "options": { "baseFile": "/tmp/ws-a/base.bin" },
        });
        let result = workspace_files_dispatch(&services, "readBytes", &args).expect("owned");
        let RpcResult::Err(failure) = result else {
            panic!("the non-relative path answers the error: {result:?}");
        };
        assert_eq!(failure.error.code, fr_wire::web_rpc::CODE_BAD_REQUEST);
        assert_eq!(
            failure.error.message,
            "path must be relative when baseFile is provided"
        );
    }
    // ...and a relative baseFile is refused.
    let services = Scripted::default();
    let args = json!({
        "workspaceFileScopeId": "s1",
        "location": { "path": "./blob.bin" },
        "options": { "baseFile": "base.bin" },
    });
    let result = workspace_files_dispatch(&services, "readBytes", &args).expect("owned");
    let RpcResult::Err(failure) = result else {
        panic!("the relative baseFile answers the error: {result:?}");
    };
    assert_eq!(failure.error.message, "baseFile must be an absolute path");
}

#[test]
fn the_workspace_files_list_confines_and_truncates() {
    // The outside-workspace arm: the contains check refuses.
    let services = Scripted::default().with(
        fs_wire::SERVICE_NAME,
        fs_wire::METHOD_CONTAINS,
        json!({ "contained": false }),
    );
    let args = json!({
        "workspaceFileScopeId": "s1",
        "location": { "path": "/tmp/outside" },
    });
    let result = workspace_files_dispatch(&services, "list", &args).expect("owned");
    let RpcResult::Err(failure) = result else {
        panic!("the escape answers the error");
    };
    assert_eq!(failure.error.code, "workspace-file/outside-workspace");
    assert_eq!(failure.error.details["path"], "/tmp/outside");
    // The listing arm: the entries carry basenames and kinds.
    let services = Scripted::default().with(
        fs_wire::SERVICE_NAME,
        fs_wire::METHOD_CONTAINS,
        json!({ "contained": true }),
    );
    let args = json!({
        "workspaceFileScopeId": "s1",
        "location": { "path": "/" },
    });
    let result = workspace_files_dispatch(&services, "list", &args).expect("owned");
    let reply = value_of(result);
    assert_eq!(reply["truncated"], false);
    assert_eq!(reply["path"], "");
    assert_eq!(reply["entries"][0]["name"], "crates");
    assert_eq!(reply["entries"][0]["type"], "directory");
    assert_eq!(reply["entries"][1]["name"], "README.md");
    assert_eq!(reply["entries"][1]["type"], "file");
}

#[test]
fn the_workspace_files_read_bytes_serves_window_and_full_file_arms() {
    // The window arm: the byte range reply rides the fs face script.
    let services = Scripted::default().with(
        fs_wire::SERVICE_NAME,
        fs_wire::METHOD_READ_BYTE_RANGE,
        json!({ "bytes": "YWJjZGU=" }),
    );
    let args = json!({
        "workspaceFileScopeId": "s1",
        "location": { "path": "/tmp/ws-a/blob.bin" },
        "options": { "range": { "offset": 10, "length": 5 } },
    });
    let result = workspace_files_dispatch(&services, "readBytes", &args).expect("owned");
    let reply = value_of(result);
    assert_eq!(reply["offset"], 10);
    assert!(reply["data"].is_string());
    // The full-file arm answers under the folded cap (the fs bytes
    // face rides the same script).
    let services = services.with(
        fs_wire::SERVICE_NAME,
        fs_wire::METHOD_READ_BYTES,
        json!({ "bytes": "YWJjZGU=" }),
    );
    let args = json!({
        "workspaceFileScopeId": "s1",
        "location": { "path": "/tmp/ws-a/small.bin" },
    });
    let result = workspace_files_dispatch(&services, "readBytes", &args).expect("owned");
    let reply = value_of(result);
    assert_eq!(reply["offset"], 0);
    assert_eq!(reply["eof"], true);
}

// ---- Rule: changes-real-arm ----

#[test]
fn the_changes_stream_refuses_with_watch_unsupported() {
    let services = Scripted::default().with(
        fs_wire::SERVICE_NAME,
        fs_wire::METHOD_CONTAINS,
        json!({ "contained": true }),
    );
    let args = json!({
        "workspaceFileScopeId": "s1",
        "location": { "path": "/tmp/ws-a/notes.md" },
    });
    let result =
        workspace_stream_dispatch(&services, "workspaceFiles/changes", &args).expect("owned");
    let Err(error) = result else {
        panic!("the watch refusal answers the error frame");
    };
    assert_eq!(error.code, "workspace-file/watch-unsupported");
    assert_eq!(error.details["path"], "/tmp/ws-a/notes.md");
}

#[test]
fn the_changes_stream_refuses_an_outside_directory_before_the_watch() {
    let services = Scripted::default().with(
        fs_wire::SERVICE_NAME,
        fs_wire::METHOD_CONTAINS,
        json!({ "contained": false }),
    );
    let args = json!({
        "workspaceFileScopeId": "s1",
        "location": { "path": "/tmp/outside" },
    });
    let result =
        workspace_stream_dispatch(&services, "workspaceFiles/changes", &args).expect("owned");
    let Err(error) = result else {
        panic!("the escape answers the error frame");
    };
    assert_eq!(error.code, "workspace-file/outside-workspace");
    // The watch face was never reached.
    assert_eq!(
        services.calls_of(fs_wire::SERVICE_NAME, fs_wire::METHOD_WATCH),
        0
    );
}

// ---- Rule: follow-stream (adapter tail) ----

#[test]
fn the_workspace_follow_answers_the_baseline_and_the_adapter_tail() {
    let services = Scripted::default()
        .with(
            workspace_wire::SERVICE_NAME,
            workspace_wire::METHOD_BASELINE,
            json!({
                "items": [{ "workspaceId": "w1", "path": "/tmp/ws-a", "title": "ws-a",
                    "sessionIds": [], "createdAt": "t", "updatedAt": "t" }],
                "archivedSessionIds": [],
                "pinnedSessionIds": [],
            }),
        )
        .with(
            workspace_wire::SERVICE_NAME,
            workspace_wire::METHOD_FOLLOW_WATERMARK,
            json!({ "watermark": 7 }),
        );
    let result =
        workspace_stream_dispatch(&services, "workspace/follow", &json!({})).expect("owned");
    let Ok(open) = result else {
        panic!("the follow answers the open");
    };
    // The opening frames carry exactly the baseline: the queue is NOT
    // drained at open (a new generation must never steal another live
    // stream's pending frames — the dsh per-generation feed semantics).
    assert_eq!(open.frames.len(), 1);
    assert_eq!(open.frames[0]["type"], "baseline");
    assert_eq!(open.tail["kind"], "adapter");
    assert_eq!(open.tail["cursor"], 7);
    assert!(open.tail["streamId"].as_str().is_some());
}

// ---- The descriptor table pins ----

#[test]
fn the_descriptor_table_covers_the_w4a_roster_rows() {
    let documents = crate::descriptors::descriptors();
    let find = |namespace: &str, method: &str| -> Option<Value> {
        documents
            .iter()
            .find(|document| document["namespace"] == namespace && document["method"] == method)
            .cloned()
    };
    // The workspace rows are unary and global.
    let create = find("workspace", "create").expect("create descriptor");
    assert_eq!(create["mode"], "unary");
    assert!(create.get("resources").is_none(), "workspace is global");
    // The 0.4 environment rows carry their request fields.
    let update = find("workspace", "updateEnvironment").expect("updateEnvironment descriptor");
    assert_eq!(update["mode"], "unary");
    let update_fields: Vec<&str> = update["parameters"]
        .as_array()
        .expect("parameters")
        .iter()
        .filter_map(|parameter| parameter["wire"].as_str())
        .collect();
    assert_eq!(update_fields, vec!["environmentId", "resources"]);
    let check = find("workspace", "checkResources").expect("checkResources descriptor");
    assert_eq!(check["mode"], "unary");
    assert_eq!(check["parameters"][0]["wire"], "resources");
    // The 0.4 archive admission rows.
    let archive = find("workspace", "archiveSession").expect("archiveSession descriptor");
    let archive_fields: Vec<&str> = archive["parameters"]
        .as_array()
        .expect("parameters")
        .iter()
        .filter_map(|parameter| parameter["wire"].as_str())
        .collect();
    assert_eq!(archive_fields, vec!["sessionId", "stopActivity"]);
    let archive_all =
        find("workspace", "archiveAllSessions").expect("archiveAllSessions descriptor");
    assert_eq!(archive_all["parameters"][0]["wire"], "workspaceId");
    // The workspaceFiles rows are session-scoped (the scope lookup
    // contributes the session resource) and carry the 0.4 wire shape.
    let read = find("workspaceFiles", "read").expect("read descriptor");
    assert_eq!(read["mode"], "unary");
    assert_eq!(read["resources"]["method"], 8);
    let read_fields: Vec<&str> = read["parameters"]
        .as_array()
        .expect("parameters")
        .iter()
        .filter_map(|parameter| parameter["wire"].as_str())
        .collect();
    assert_eq!(
        read_fields,
        vec!["workspaceFileScopeId", "location", "range"]
    );
    // The two stream rows carry mode "stream" + cancellation (the
    // adapter-poll tail; the W4-a ruling).
    let follow = find("workspace", "follow").expect("follow descriptor");
    assert_eq!(follow["mode"], "stream");
    assert_eq!(follow["cancellation"], json!(true));
    let changes = find("workspaceFiles", "changes").expect("changes descriptor");
    assert_eq!(changes["mode"], "stream");
    assert_eq!(changes["resources"]["method"], 8);
    let change_fields: Vec<&str> = changes["parameters"]
        .as_array()
        .expect("parameters")
        .iter()
        .filter_map(|parameter| parameter["wire"].as_str())
        .collect();
    assert_eq!(change_fields, vec!["workspaceFileScopeId", "location"]);
}

// ---- The schedule adapter pins ----

#[test]
fn schedule_dispatch_forwards_list_and_answers_records() {
    let page = json!({ "items": [
        { "id": "schedule-1", "kind": "rrule", "title": "T", "prompt": "p",
          "rrule": "DTSTART:20260916T090000Z\nRRULE:FREQ=DAILY",
          "scheduledAt": "2030-01-01T00:00:00.000Z" },
    ], "shown": 1, "total": 1, "limit": 100, "offset": 0 });
    let services = Scripted::default().with(
        schedule_wire::SERVICE_NAME,
        schedule_wire::METHOD_LIST,
        page,
    );
    let result = schedule_dispatch(&services, "list", &json!({ "active": true })).expect("owned");
    assert_eq!(value_of(result)["items"][0]["id"], json!("schedule-1"));
    assert_eq!(
        services.calls_of(schedule_wire::SERVICE_NAME, schedule_wire::METHOD_LIST),
        1
    );
}

#[test]
fn schedule_dispatch_refuses_unknown_methods_truthfully() {
    let services = Scripted::default();
    let result = schedule_dispatch(&services, "pause", &json!({}));
    assert!(result.is_none(), "the unknown schedule method is unowned");
    let removed = schedule_dispatch(&services, "update", &json!({}));
    assert!(removed.is_none(), "the 0.2.1 update method is retired");
    let delete = schedule_dispatch(&services, "delete", &json!({ "id": "schedule-1" }));
    assert!(
        delete.is_none(),
        "the pre-0.4 delete shim is retired; edit action delete replaces it"
    );
}

#[test]
fn schedule_dispatch_passes_edit_fields_verbatim() {
    let services = Scripted::default().with(
        schedule_wire::SERVICE_NAME,
        schedule_wire::METHOD_EDIT,
        json!({ "id": "schedule-1", "code": "schedule_conflict" }),
    );
    let args = json!({
        "id": "schedule-1",
        "action": "update",
        "patch": { "title": "Renamed", "active": false },
        "expectedUpdatedAt": "2026-09-16T00:00:00.000Z",
    });
    let result = schedule_dispatch(&services, "edit", &args).expect("owned");
    assert_eq!(value_of(result)["code"], json!("schedule_conflict"));
    assert_eq!(
        services.calls_of(schedule_wire::SERVICE_NAME, schedule_wire::METHOD_EDIT),
        1
    );
}

#[test]
fn schedule_dispatch_forwards_history_with_the_optional_cursor() {
    let page = json!({
        "id": "schedule-1", "records": [], "earlierRecordsUnavailable": false,
        "earlierRecordsPruned": false, "retention": { "days": 30, "records": 200 },
    });
    let services = Scripted::default().with(
        schedule_wire::SERVICE_NAME,
        schedule_wire::METHOD_HISTORY,
        page,
    );
    let args = json!({ "id": "schedule-1", "limit": 100, "before": "m4" });
    let result = schedule_dispatch(&services, "history", &args).expect("owned");
    assert_eq!(value_of(result)["retention"]["days"], json!(30));
    assert_eq!(
        services.calls_of(schedule_wire::SERVICE_NAME, schedule_wire::METHOD_HISTORY),
        1
    );
}

#[test]
fn schedule_dispatch_answers_the_bare_catalog_array() {
    let services = Scripted::default().with(
        schedule_wire::SERVICE_NAME,
        schedule_wire::METHOD_CATALOG,
        json!({ "entries": [{
            "id": "schedule-1", "kind": "rrule", "title": "T", "prompt": "p",
            "rrule": "DTSTART:20260916T090000Z\nRRULE:FREQ=DAILY",
            "scheduledAt": "2030-01-01T00:00:00.000Z",
        }] }),
    );
    let result = schedule_dispatch(&services, "catalog", &json!({})).expect("owned");
    let value = value_of(result);
    let entries = value.as_array().expect("the bare entry array");
    assert_eq!(entries[0]["id"], json!("schedule-1"));
    assert_eq!(
        services.calls_of(schedule_wire::SERVICE_NAME, schedule_wire::METHOD_CATALOG),
        1
    );
}

#[test]
fn schedule_dispatch_maps_input_errors_to_schedule_input_invalid() {
    let services = Scripted::default().with(
        schedule_wire::SERVICE_NAME,
        schedule_wire::METHOD_CREATE,
        json!({ "code": "invalid_rule", "message": "bad timing" }),
    );
    let result = schedule_dispatch(
        &services,
        "create",
        &json!({
            "title": "T", "prompt": "p",
            "timing": { "kind": "rrule", "rrule": "bad" },
        }),
    )
    .expect("owned");
    let fr_wire::web_rpc::RpcResult::Err(failure) = result else {
        panic!("input errors are Remote failures");
    };
    assert_eq!(failure.error.code, "schedule/input-invalid");
    assert_eq!(failure.error.details["code"], json!("invalid_rule"));
}

#[test]
fn the_descriptor_table_covers_the_schedule_rows() {
    let documents = crate::descriptors::descriptors();
    let find = |method: &str| -> Value {
        documents
            .iter()
            .find(|document| document["namespace"] == "schedule" && document["method"] == method)
            .cloned()
            .unwrap_or_else(|| panic!("missing schedule descriptor {method}"))
    };
    for method in [
        "create",
        "list",
        "catalog",
        "view",
        "history",
        "edit",
        "deleteInactive",
        "run",
        "deliveryLimits",
    ] {
        let document = find(method);
        assert_eq!(document["mode"], "unary", "{method}");
        assert!(document.get("resources").is_none(), "{method} is global");
        assert_eq!(document["cancellation"], json!(false), "{method}");
    }
    assert!(
        documents.iter().all(
            |document| !(document["namespace"] == "schedule" && document["method"] == "delete")
        ),
        "the pre-0.4 schedule/delete row is retired"
    );
    let wires = |method: &str| -> Vec<String> {
        find(method)["parameters"]
            .as_array()
            .expect("parameters")
            .iter()
            .map(|parameter| parameter["wire"].as_str().expect("wire").to_owned())
            .collect()
    };
    assert_eq!(wires("create"), vec!["title", "prompt", "timing", "target"]);
    assert_eq!(wires("list"), vec!["active", "limit", "offset"]);
    assert_eq!(wires("view"), vec!["id"]);
    assert_eq!(wires("history"), vec!["id", "limit", "before"]);
    assert_eq!(
        wires("edit"),
        vec!["id", "action", "patch", "expectedUpdatedAt"]
    );
    assert_eq!(wires("catalog"), Vec::<String>::new());
    assert_eq!(wires("deleteInactive"), Vec::<String>::new());
    assert_eq!(wires("deliveryLimits"), Vec::<String>::new());
}

// ---- The W5 feedback adapter pins ----

#[test]
fn message_feedback_list_forwards_and_answers_the_envelope() {
    let items = json!({ "ok": true, "value": { "items": [
        { "messageId": "m1", "rating": "positive", "version": "v-1",
          "createdAt": 1000, "updatedAt": 1000 },
    ]}});
    let services = Scripted::default().with(
        message_feedback_wire::SERVICE_NAME,
        message_feedback_wire::METHOD_LIST,
        items.clone(),
    );
    let result =
        message_feedback_dispatch(&services, "list", &json!({ "sessionId": "s1" })).expect("owned");
    assert_eq!(value_of(result), items);
    assert_eq!(
        services.calls_of(
            message_feedback_wire::SERVICE_NAME,
            message_feedback_wire::METHOD_LIST
        ),
        1
    );
}

#[test]
fn message_feedback_put_refuses_missing_fields_and_unknown_methods() {
    let services = Scripted::default();
    let missing = message_feedback_dispatch(
        &services,
        "put",
        &json!({ "sessionId": "s1", "messageId": "m1" }),
    )
    .expect("owned");
    let RpcResult::Err(failure) = missing else {
        panic!("the missing-field refusal is a failure");
    };
    assert_eq!(failure.error.code, fr_wire::web_rpc::CODE_BAD_REQUEST);
    assert!(
        failure.error.message.contains("rating"),
        "{}",
        failure.error.message
    );
    // An unowned method answers None (the dispatcher's
    // invocation-unavailable arm owns the namespace refusal).
    assert!(message_feedback_dispatch(&services, "undo", &json!({})).is_none());
}

/// The put's `ifVersion` is the dsh `MessageFeedbackVersion | null`: the
/// first rating passes an explicit `null`, a later one passes the observed
/// token, and a missing key or an illegal value is refused. Regression for
/// the cold-write arm, which the string-only gate used to reject.
#[test]
fn message_feedback_put_accepts_an_explicit_null_version_and_refuses_the_illegal_arm() {
    let services = Scripted::default().with(
        message_feedback_wire::SERVICE_NAME,
        message_feedback_wire::METHOD_PUT,
        json!({ "ok": true, "value": { "messageId": "m1", "rating": "positive", "version": "v-2" } }),
    );
    // The cold write: `null` says "no item may exist yet".
    let cold = message_feedback_dispatch(
        &services,
        "put",
        &json!({
            "sessionId": "s1", "messageId": "m1", "rating": "positive", "ifVersion": null
        }),
    )
    .expect("owned");
    assert_eq!(value_of(cold)["value"]["version"], json!("v-2"));
    // The versioned update after a read.
    let versioned = message_feedback_dispatch(
        &services,
        "put",
        &json!({
            "sessionId": "s1", "messageId": "m1", "rating": "positive", "ifVersion": "v-1"
        }),
    )
    .expect("owned");
    assert_eq!(value_of(versioned)["value"]["version"], json!("v-2"));
    assert_eq!(
        services.calls_of(
            message_feedback_wire::SERVICE_NAME,
            message_feedback_wire::METHOD_PUT
        ),
        2
    );
    // A missing key is a refusal (the field is required), and a present
    // non-null, non-string value is the illegal arm.
    for illegal in [
        json!({ "sessionId": "s1", "messageId": "m1", "rating": "positive" }),
        json!({ "sessionId": "s1", "messageId": "m1", "rating": "positive", "ifVersion": 7 }),
        json!({ "sessionId": "s1", "messageId": "m1", "rating": "positive", "ifVersion": "" }),
    ] {
        let RpcResult::Err(failure) =
            message_feedback_dispatch(&services, "put", &illegal).expect("owned")
        else {
            panic!("an illegal ifVersion is refused: {illegal}");
        };
        assert_eq!(failure.error.code, fr_wire::web_rpc::CODE_BAD_REQUEST);
        assert!(
            failure.error.message.contains("ifVersion"),
            "{}",
            failure.error.message
        );
    }
    // The refused calls never reach the domain face.
    assert_eq!(
        services.calls_of(
            message_feedback_wire::SERVICE_NAME,
            message_feedback_wire::METHOD_PUT
        ),
        2
    );
}

#[test]
fn message_feedback_delete_forwards_verbatim() {
    let absent = json!({ "ok": true, "value": { "absent": true } });
    let services = Scripted::default().with(
        message_feedback_wire::SERVICE_NAME,
        message_feedback_wire::METHOD_DELETE,
        absent,
    );
    let result = message_feedback_dispatch(
        &services,
        "delete",
        &json!({ "sessionId": "s1", "messageId": "m1", "ifVersion": "v-1" }),
    )
    .expect("owned");
    assert_eq!(value_of(result)["value"]["absent"], json!(true));
}

#[test]
fn session_feedback_record_forwards_and_maps_transport() {
    // The transport refusal (the require failed) maps onto
    // gateway/internal.
    struct Broken;
    impl Services for Broken {
        fn fs_resolve(&self, _path: &str) -> Result<Result<FsTarget, String>, String> {
            Err("unused arm".to_owned())
        }
        fn fs_stat(&self, _target: &FsTarget) -> Result<Result<FileInfo, String>, String> {
            Err("unused arm".to_owned())
        }
        fn fs_read_bytes(
            &self,
            _target: &FsTarget,
            _max_bytes: u64,
        ) -> Result<Result<Vec<u8>, String>, String> {
            Err("unused arm".to_owned())
        }
        fn max_file_bytes(&self) -> u64 {
            0
        }
        fn content_type(&self, _display_path: &str) -> String {
            String::new()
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
        fn fs_list_dir(
            &self,
            _target: &FsTarget,
        ) -> Result<Result<Vec<DirEntryRow>, String>, String> {
            Ok(Ok(Vec::new()))
        }
        fn fs_mkdir(&self, _path: &str) -> Result<(), String> {
            Err("unused arm".to_owned())
        }

        fn call(&self, _service: &str, _method: u32, _payload: &Value) -> Result<Value, String> {
            Err("the require refused".to_owned())
        }
    }

    let recorded = json!({ "ok": true, "value": { "recorded": true } });
    let services = Scripted::default().with(
        session_feedback_wire::SERVICE_NAME,
        session_feedback_wire::METHOD_RECORD,
        recorded,
    );
    let result = session_feedback_dispatch(
        &services,
        "record",
        &json!({ "sessionId": "s1", "text": "nice" }),
    )
    .expect("owned");
    assert_eq!(value_of(result)["value"]["recorded"], json!(true));

    let failed =
        session_feedback_dispatch(&Broken, "record", &json!({ "sessionId": "s1" })).expect("owned");
    let RpcResult::Err(failure) = failed else {
        panic!("the transport refusal is a failure");
    };
    assert_eq!(failure.error.code, fr_wire::web_rpc::CODE_INTERNAL);
    assert!(failure.error.message.contains("the require refused"));
}

#[test]
fn session_feedback_record_refuses_missing_session() {
    let services = Scripted::default();
    let missing = session_feedback_dispatch(&services, "record", &json!({})).expect("owned");
    let RpcResult::Err(failure) = missing else {
        panic!("the missing-field refusal is a failure");
    };
    assert_eq!(failure.error.code, fr_wire::web_rpc::CODE_BAD_REQUEST);
}

#[test]
fn coded_live_failure_extracts_the_dsh_codes() {
    use crate::roster::feedback::coded_live_failure;
    assert_eq!(
        coded_live_failure(
            "require messageFeedback.1 failed with host status 1: {\"error\":\"session/not-found: session \\\"s1\\\" not found\"}"
        ),
        Some(("session/not-found", "session \"s1\" not found".to_owned()))
    );
    assert_eq!(
        coded_live_failure("{\"error\":\"session/agent-busy: owned\"}"),
        Some(("session/agent-busy", "owned".to_owned()))
    );
    assert_eq!(coded_live_failure("the require refused"), None);
}

/// The terminal hand-back adapter forwards the outcome and projects the
/// value-shaped unavailable refusal onto the RPC error face.
#[test]
fn terminal_hand_back_forwards_the_outcome_and_projects_refusals() {
    use crate::roster::terminal_jobs::terminal_dispatch;
    use fr_wire::services::terminals_browser as terminals_wire;
    let services = Scripted::default().with(
        terminals_wire::SERVICE_NAME,
        terminals_wire::METHOD_HAND_BACK,
        json!({ "outcome": "needs-confirmation" }),
    );
    let result = terminal_dispatch(
        &services,
        "handBack",
        &json!({ "agentId": "s1", "id": "t1", "confirmed": false }),
    )
    .expect("owned");
    assert_eq!(value_of(result)["outcome"], json!("needs-confirmation"));
    assert_eq!(
        services.calls_of(
            terminals_wire::SERVICE_NAME,
            terminals_wire::METHOD_HAND_BACK
        ),
        1
    );
    let services = Scripted::default().with(
        terminals_wire::SERVICE_NAME,
        terminals_wire::METHOD_HAND_BACK,
        json!({
            "error": {
                "code": "terminal/unavailable",
                "message": "Terminal no longer exists in this Session",
                "details": {},
            }
        }),
    );
    let result = terminal_dispatch(
        &services,
        "handBack",
        &json!({ "agentId": "s1", "id": "ghost", "confirmed": true }),
    )
    .expect("owned");
    let RpcResult::Err(failure) = result else {
        panic!("the unavailable refusal maps onto the error face: {result:?}");
    };
    assert_eq!(failure.error.code, "terminal/unavailable");
    assert_eq!(
        failure.error.message,
        "Terminal no longer exists in this Session"
    );
}

/// The terminal watch adapter forwards the opening roster as the open
/// frame and names the adapter-poll tail under the domain stream id.
#[test]
fn terminal_watch_open_answers_the_roster_and_the_adapter_tail() {
    use crate::roster::terminal_jobs::terminal_job_stream_dispatch;
    use fr_wire::services::terminals_browser as terminals_wire;
    let roster = json!([{ "id": "t1", "origin": "agent", "control": "agent", "state": "running" }]);
    let services = Scripted::default().with(
        terminals_wire::SERVICE_NAME,
        terminals_wire::METHOD_WATCH_OPEN,
        json!({
            "stream": { "streamId": "term-watch-abc", "open": roster },
        }),
    );
    let opened =
        terminal_job_stream_dispatch(&services, "terminal/watch", &json!({ "sessionId": "s1" }))
            .expect("owned")
            .expect("watch opens");
    assert_eq!(opened.frames, vec![roster]);
    assert_eq!(opened.tail["kind"], json!("adapter"));
    assert_eq!(opened.tail["streamId"], json!("term-watch-abc"));
    assert_eq!(opened.tail["cursor"], json!(0));
    assert_eq!(
        services.calls_of(
            terminals_wire::SERVICE_NAME,
            terminals_wire::METHOD_WATCH_OPEN
        ),
        1
    );
}
