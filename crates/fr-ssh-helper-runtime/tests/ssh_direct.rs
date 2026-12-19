// Rust guideline compliant 2026-12-19
//! Direct-helper acceptance: spawn the real `fr-ssh-helper` executable,
//! connect through the capability-authenticated streams, and drive the
//! filesystem, sandbox and subprocess provider services end to end.

use std::os::unix::fs::PermissionsExt;
use std::path::Path;
use std::sync::Arc;
use std::time::{Duration, Instant};

use fr_fs_ssh::FsSshService;
use fr_sandbox_ssh::SshSandboxService;
use fr_ssh::connection::{Connection, StreamAddress};
use fr_ssh::protocol::RpcError;
use fr_ssh::schemas::StreamEndpoint;
use fr_ssh::{Config, HelperLaunch};
use fr_subprocess_ssh::SshProcessService;
use fr_wire::services::{fs_ssh, sandbox_ssh, subprocess_ssh};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};

type Requester = Arc<dyn Fn(&str, Value, bool) -> Result<Value, RpcError> + Send + Sync>;

fn sha256(path: &Path) -> String {
    let bytes = std::fs::read(path).expect("helper binary readable");
    let digest = Sha256::digest(&bytes);
    let mut out = String::new();
    for byte in digest {
        use std::fmt::Write as _;
        let _ = write!(out, "{byte:02x}");
    }
    out
}

fn temp_workspace(label: &str) -> std::path::PathBuf {
    let dir = std::env::temp_dir().join(format!(
        "fr-ssh-direct-{label}-{}",
        uuid::Uuid::new_v4().simple()
    ));
    std::fs::create_dir_all(&dir).expect("workspace created");
    std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o700)).expect("chmod");
    dir
}

fn connect(workspace: &Path) -> Arc<Connection> {
    let helper = env!("CARGO_BIN_EXE_fr-ssh-helper").to_owned();
    let config = Config {
        host: "local-test".to_owned(),
        launch: HelperLaunch::Executable,
        helper: helper.clone(),
        helper_hash: sha256(Path::new(&helper)),
        workspace: workspace.to_string_lossy().into_owned(),
        request_timeout_ms: 10_000,
        max_frame_bytes: 16 * 1024 * 1024,
        max_pending: 16,
        lease_ms: 60_000,
    };
    Connection::connect_direct(config).expect("direct helper connection")
}

fn requester(connection: &Arc<Connection>) -> Requester {
    let connection = Arc::clone(connection);
    Arc::new(move |method: &str, params: Value, wait: bool| {
        connection.request(method, params, wait)
    })
}

fn make_services(
    connection: &Arc<Connection>,
) -> (FsSshService, SshSandboxService, SshProcessService) {
    let request = requester(connection);
    let fs = FsSshService::new(Arc::clone(&request));
    let sandbox = SshSandboxService::new(Arc::clone(&request));
    let prepare_connection = Arc::clone(connection);
    let prepare: fr_subprocess_ssh::StreamPreparer = Arc::new(
        move |endpoint: &StreamEndpoint| -> Result<StreamAddress, RpcError> {
            prepare_connection.prepare_stream_address(endpoint)
        },
    );
    let release_connection = Arc::clone(connection);
    let release: fr_subprocess_ssh::StreamReleaser = Arc::new(move |token: &str| {
        release_connection.release_stream(token);
    });
    let subprocess = SshProcessService::new(request, prepare, release);
    (fs, sandbox, subprocess)
}

#[test]
fn direct_helper_handshake_verifies_identity_and_ptc_launch() {
    let workspace = temp_workspace("handshake");
    let connection = connect(&workspace);
    let hello = connection.hello();
    assert_eq!(hello.kind, "executable");
    assert_eq!(hello.protocol, 2);
    let canonical = std::fs::canonicalize(&workspace).expect("canonical workspace");
    assert_eq!(hello.workspace, canonical.to_string_lossy());
    let launch = connection.ptc_launch().expect("embedded PTC launch");
    assert_eq!(launch["kind"], "embedded");
    assert_eq!(launch["executable"], hello.executable);
    // Unknown operations reject with the exact unknown-operation text.
    let error = connection
        .request("no.such.operation", json!({}), false)
        .expect_err("unknown operation refuses");
    assert!(error.message.contains("Unknown SSH helper operation"));
    connection.dispose().expect("dispose");
    let _ = std::fs::remove_dir_all(&workspace);
}

#[test]
#[expect(
    clippy::too_many_lines,
    reason = "the acceptance test walks the complete remote filesystem provider flow"
)]
fn fs_provider_guards_mutations_and_streams_remote_files() {
    let workspace = temp_workspace("fs");
    let connection = connect(&workspace);
    let (fs, _, _) = make_services(&connection);
    let root = connection.hello().workspace.clone();
    let target = fs
        .serve(
            fs_ssh::METHOD_RESOLVE,
            &json!({ "path": "sample.txt", "cwd": root }),
        )
        .expect("resolve");
    let target = target["target"].clone();
    assert_eq!(target["display_path"], format!("{root}/sample.txt"));

    let created = fs
        .serve(
            fs_ssh::METHOD_WRITE_TEXT,
            &json!({
                "target": target,
                "content": "alpha\nbeta\n",
                "policy": { "mode": "workspace-write", "workspace_root": root },
            }),
        )
        .expect("write");
    let version = created["outcome"]["version"]
        .as_str()
        .expect("write version")
        .to_owned();
    assert_eq!(created["outcome"]["operation"], "create");
    assert_eq!(created["outcome"]["after"], "alpha\nbeta\n");

    let text = fs
        .serve(fs_ssh::METHOD_READ_TEXT, &json!({ "target": target }))
        .expect("read");
    assert_eq!(text["text"], "alpha\nbeta\n");
    let range = fs
        .serve(
            fs_ssh::METHOD_READ_BYTE_RANGE,
            &json!({ "target": target, "offset": 2, "length": 4 }),
        )
        .expect("range");
    assert_eq!(range["bytes"], "cGhhCg==");

    let edited = fs
        .serve(
            fs_ssh::METHOD_EDIT_TEXT,
            &json!({
                "target": target,
                "edit": { "old_string": "alpha", "new_string": "gamma", "replace_all": false },
                "expected": { "version": version },
                "policy": { "mode": "workspace-write", "workspace_root": root },
            }),
        )
        .expect("edit");
    assert_eq!(edited["outcome"]["before"], "alpha\nbeta\n");
    assert_eq!(edited["outcome"]["after"], "gamma\nbeta\n");

    // A stale write reports the typed remote code.
    let stale = fs
        .serve(
            fs_ssh::METHOD_WRITE_TEXT,
            &json!({
                "target": target,
                "content": "stale",
                "expected": { "kind": "replace-if-version", "version": version },
                "policy": { "mode": "workspace-write", "workspace_root": root },
            }),
        )
        .expect_err("stale write refuses");
    assert_eq!(stale.code.as_deref(), Some("FS_STALE_VERSION"));

    // A read-only mutation reports the sandbox code.
    let denied = fs
        .serve(
            fs_ssh::METHOD_WRITE_TEXT,
            &json!({
                "target": target,
                "content": "denied",
                "policy": { "mode": "read-only", "workspace_root": root },
            }),
        )
        .expect_err("read-only refuses");
    assert_eq!(denied.code.as_deref(), Some("FS_SANDBOX_DENIED"));

    // Pull text streaming returns chunks and ends cleanly.
    let opened = fs
        .serve(fs_ssh::METHOD_STREAM_OPEN, &json!({ "target": target }))
        .expect("stream open");
    let id = opened["id"].as_str().expect("stream id");
    let mut streamed = String::new();
    loop {
        let next = fs
            .serve(fs_ssh::METHOD_STREAM_NEXT, &json!({ "id": id }))
            .expect("stream next");
        if next["done"].as_bool() == Some(true) {
            break;
        }
        streamed.push_str(next["value"].as_str().unwrap_or_default());
    }
    assert_eq!(streamed, "gamma\nbeta\n");

    let listed = fs
        .serve(
            fs_ssh::METHOD_LIST_DIR,
            &json!({ "target": { "target_key": root, "display_path": root } }),
        )
        .expect("list");
    assert!(
        listed["entries"]
            .as_array()
            .expect("entries array")
            .iter()
            .any(|entry| entry["name"] == "sample.txt")
    );

    // mkdir creates one non-recursive directory behind the fence.
    let made = fs
        .serve(
            fs_ssh::METHOD_MKDIR,
            &json!({
                "path": "nested",
                "cwd": root,
                "policy": { "mode": "workspace-write", "workspace_root": root },
            }),
        )
        .expect("mkdir");
    assert_eq!(made["created"], true);
    assert!(workspace.join("nested").is_dir());

    connection.dispose().expect("dispose");
    let _ = std::fs::remove_dir_all(&workspace);
}

#[test]
fn sandbox_provider_returns_facts_or_fails_closed() {
    let workspace = temp_workspace("sandbox");
    let connection = connect(&workspace);
    let (_, sandbox, _) = make_services(&connection);
    let root = connection.hello().workspace.clone();
    let again = sandbox
        .serve(
            sandbox_ssh::METHOD_CONFINE,
            &json!({
                "argv": ["/bin/true"],
                "policy": { "mode": "danger-full-access", "workspace_root": root },
            }),
        )
        .expect_err("danger-full-access does not need a wrapper");
    assert!(again.message.contains("does not need"));
    match sandbox.serve(
        sandbox_ssh::METHOD_CONFINE,
        &json!({
            "argv": ["/bin/true"],
            "policy": { "mode": "read-only", "workspace_root": root },
        }),
    ) {
        Ok(facts) => {
            assert!(
                facts["argv"]
                    .as_array()
                    .is_some_and(|argv| !argv.is_empty())
            );
            assert!(matches!(
                facts["enforcement"].as_str(),
                Some("full" | "partial")
            ));
            assert!(facts["runner_failure_rules"].is_array());
        }
        Err(error) => {
            assert!(
                error.message.to_lowercase().contains("sandbox")
                    || error.message.to_lowercase().contains("runner"),
                "the unavailable arm names confinement: {}",
                error.message
            );
        }
    }
    connection.dispose().expect("dispose");
    let _ = std::fs::remove_dir_all(&workspace);
}

fn wait_settled(service: &SshProcessService, handle: &str) -> Value {
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        let reply = service
            .serve(
                subprocess_ssh::METHOD_WAIT,
                &json!({ "handle": handle, "timeout_ms": 100.0 }),
            )
            .expect("wait");
        if reply["settled"].as_bool() == Some(true) {
            return reply;
        }
        assert!(Instant::now() < deadline, "process did not settle");
    }
}

#[test]
#[expect(
    clippy::too_many_lines,
    reason = "the acceptance test walks spawn, collect, stdin, resolve and cancel in one remote helper session"
)]
fn subprocess_provider_collects_streams_stdin_and_cancel() {
    let workspace = temp_workspace("subprocess");
    let connection = connect(&workspace);
    let (_, _, subprocess) = make_services(&connection);
    let root = connection.hello().workspace.clone();

    let spawned = subprocess
        .serve(
            subprocess_ssh::METHOD_SPAWN,
            &json!({
                "argv": ["/bin/sh", "-c", "printf ordinary; printf diagnostic >&2"],
                "cwd": root,
                "stdio": {
                    "stdin": "ignore",
                    "stdout": { "max_bytes": 4096 },
                    "stderr": { "max_bytes": 4096 },
                },
                "grace_ms": 1000.0,
            }),
        )
        .expect("spawn");
    let handle = spawned["handle"].as_str().expect("handle").to_owned();
    let settled = wait_settled(&subprocess, &handle);
    assert_eq!(settled["exit_code"], 0);
    let stdout = subprocess
        .serve(
            subprocess_ssh::METHOD_READ,
            &json!({ "handle": handle, "stream": "stdout", "from": 0 }),
        )
        .expect("read stdout");
    assert_eq!(stdout["text"], "ordinary");
    let stderr = subprocess
        .serve(
            subprocess_ssh::METHOD_READ,
            &json!({ "handle": handle, "stream": "stderr", "from": 0 }),
        )
        .expect("read stderr");
    assert_eq!(stderr["text"], "diagnostic");
    subprocess
        .serve(subprocess_ssh::METHOD_DISPOSE, &json!({ "handle": handle }))
        .expect("dispose handle");

    // Streamed stdin round-trips through the remote pipe.
    let streamed = subprocess
        .serve(
            subprocess_ssh::METHOD_SPAWN,
            &json!({
                "argv": ["/bin/cat"],
                "cwd": root,
                "stdio": {
                    "stdin": { "stream": true },
                    "stdout": { "max_bytes": 4096 },
                    "stderr": { "max_bytes": 4096 },
                },
                "grace_ms": 1000.0,
            }),
        )
        .expect("spawn cat");
    let cat_handle = streamed["handle"].as_str().expect("handle").to_owned();
    subprocess
        .serve(
            subprocess_ssh::METHOD_WRITE,
            &json!({ "handle": cat_handle, "data": "hello-remote\n" }),
        )
        .expect("write stdin");
    subprocess
        .serve(
            subprocess_ssh::METHOD_CLOSE_STDIN,
            &json!({ "handle": cat_handle }),
        )
        .expect("close stdin");
    let _ = wait_settled(&subprocess, &cat_handle);
    let echoed = subprocess
        .serve(
            subprocess_ssh::METHOD_READ,
            &json!({ "handle": cat_handle, "stream": "stdout", "from": 0 }),
        )
        .expect("read cat");
    assert_eq!(echoed["text"], "hello-remote\n");
    subprocess
        .serve(
            subprocess_ssh::METHOD_DISPOSE,
            &json!({ "handle": cat_handle }),
        )
        .expect("dispose cat");

    // Resolution reports remote executables.
    let sh = subprocess
        .serve(
            subprocess_ssh::METHOD_RESOLVE_EXECUTABLE,
            &json!({ "command": "sh" }),
        )
        .expect("resolve sh");
    assert!(
        sh["path"]
            .as_str()
            .is_some_and(|path| path.ends_with("/sh"))
    );
    let missing = subprocess
        .serve(
            subprocess_ssh::METHOD_RESOLVE_EXECUTABLE,
            &json!({ "command": "fr-no-such-executable-xyz" }),
        )
        .expect_err("missing executable refuses");
    assert_eq!(
        missing.code.as_deref(),
        Some("SUBPROCESS_EXECUTABLE_NOT_FOUND")
    );

    // Termination stops a long-running remote process.
    let long = subprocess
        .serve(
            subprocess_ssh::METHOD_SPAWN,
            &json!({
                "argv": ["/bin/sleep", "30"],
                "cwd": root,
                "stdio": {
                    "stdin": "ignore",
                    "stdout": { "max_bytes": 4096 },
                    "stderr": { "max_bytes": 4096 },
                },
                "grace_ms": 500.0,
            }),
        )
        .expect("spawn sleep");
    let sleep_handle = long["handle"].as_str().expect("handle").to_owned();
    subprocess
        .serve(
            subprocess_ssh::METHOD_TERMINATE,
            &json!({ "handle": sleep_handle }),
        )
        .expect("terminate sleep");
    let _ = wait_settled(&subprocess, &sleep_handle);
    subprocess
        .serve(
            subprocess_ssh::METHOD_DISPOSE,
            &json!({ "handle": sleep_handle }),
        )
        .expect("dispose sleep");

    connection.dispose().expect("dispose");
    let _ = std::fs::remove_dir_all(&workspace);
}

#[test]
fn terminal_provider_runs_remote_pty_and_environment() {
    let workspace = temp_workspace("terminal");
    let connection = connect(&workspace);
    let (_, _, subprocess) = make_services(&connection);
    let root = connection.hello().workspace.clone();

    let environment = subprocess
        .serve(subprocess_ssh::METHOD_TERMINAL_ENVIRONMENT, &json!({}))
        .expect("terminal environment");
    assert_eq!(environment["platform"], "posix");

    let spawned = match subprocess.serve(
        subprocess_ssh::METHOD_TERMINAL_SPAWN,
        &json!({
            "argv": ["/bin/sh"],
            "cwd": root,
            "terminal_type": "xterm-256color",
            "rows": 24,
            "cols": 80,
            "grace_ms": 1000.0,
        }),
    ) {
        Ok(spawned) => spawned,
        Err(error)
            if error.message.contains("Permission denied") || error.message.contains("openpty") =>
        {
            // Sandboxed CI hosts without /dev/ptmx access cannot allocate a
            // PTY; the terminal environment fact above is still verified.
            connection.dispose().expect("dispose");
            let _ = std::fs::remove_dir_all(&workspace);
            return;
        }
        Err(error) => panic!("terminal spawn failed: {error}"),
    };
    let handle = spawned["handle"].as_str().expect("handle").to_owned();
    assert!(spawned["pid"].as_u64().is_some_and(|pid| pid > 0));
    subprocess
        .serve(
            subprocess_ssh::METHOD_TERMINAL_RESIZE,
            &json!({ "handle": handle, "cols": 100, "rows": 35 }),
        )
        .expect("terminal resize");
    subprocess
        .serve(
            subprocess_ssh::METHOD_TERMINAL_WRITE,
            &json!({ "handle": handle, "data": "printf 'pty-result:%s\\n' 42; exit\n" }),
        )
        .expect("terminal write");
    let done = subprocess
        .serve(
            subprocess_ssh::METHOD_TERMINAL_DONE,
            &json!({ "handle": handle, "timeout_ms": 5000.0 }),
        )
        .expect("terminal done");
    assert_eq!(done["settled"], true);
    assert_eq!(done["exit_code"], 0);
    let read = subprocess
        .serve(
            subprocess_ssh::METHOD_TERMINAL_READ,
            &json!({ "handle": handle, "from": 0 }),
        )
        .expect("terminal read");
    assert!(
        read["text"]
            .as_str()
            .is_some_and(|text| text.contains("pty-result:42")),
        "terminal output: {read}"
    );
    connection.dispose().expect("dispose");
    let _ = std::fs::remove_dir_all(&workspace);
}
