// Rust guideline compliant 2026-12-31
//! The `workspaceFiles/search` real-boot probe: the web composition boots
//! over real cdylib artifacts, a Session scopes its recorded workspace
//! directory, and the sixth workspaceFiles RPC runs real ripgrep through the
//! `subprocess` service face (fr-shell).
//!
//! Artifact strategy: the four-gate flow runs `cargo build --workspace`
//! first; this binary fails loud with the build instruction when any web
//! artifact is missing (never a silent skip).

use std::path::{Path, PathBuf};
use std::sync::{Mutex, MutexGuard, PoisonError};

use dougong::Invoker;
use fr::assembly::{BootInvocation, boot, shutdown_tree};

/// Serializes the tests that publish `FR_HOME` to the process environment.
static FR_HOME_GATE: Mutex<()> = Mutex::new(());

/// Holds the `FR_HOME` gate for the test's lifetime and pins the web profile.
fn home_gate() -> MutexGuard<'static, ()> {
    let guard = FR_HOME_GATE.lock().unwrap_or_else(PoisonError::into_inner);
    // SAFETY: every web boot test in this binary holds this gate; the
    // tests that bypass it only inspect files and never read the env.
    unsafe {
        std::env::set_var("FR_PROFILE", "web");
    }
    guard
}

/// A throwaway `FR_HOME` (removed on drop) published to the process
/// environment. Callers hold [`home_gate`] for the test's lifetime.
struct TempHome(PathBuf);

impl TempHome {
    fn new(label: &str) -> Self {
        let dir =
            std::env::temp_dir().join(format!("fr-web-search-{label}-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).expect("temp home created");
        // SAFETY: every publisher of this variable holds [`FR_HOME_GATE`]
        // for its test's lifetime.
        unsafe { std::env::set_var("FR_HOME", &dir) };
        Self(dir)
    }

    fn path(&self) -> &Path {
        &self.0
    }
}

impl Drop for TempHome {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// The web rows whose artifacts the real boot requires (the `web_entry` list).
#[rustfmt::skip]
const REQUIRED_ARTIFACTS: &[&str] = &[
    "fr-web", "fr-auxiliary-model", "fr-auxiliary-model-slot", "fr-deliverable-file-references",
    "fr-mcp-manager",
    "fr-web-connection", "fr-web-gateway", "fr-web-api", "fr-remote-access", "fr-settings",
    "fr-workspace", "fr-schedule", "fr-agent-preset", "fr-feedback", "fr-office-kit", "fr-tool-document", "fr-skill-office",
    "fr-plugin-inventory", "fr-shell",
];

/// The artifact search dirs (the `web_entry` precedent).
fn artifact_dirs() -> Vec<PathBuf> {
    let mut dirs: Vec<PathBuf> = Vec::new();
    if let Some(paths) = std::env::var_os("FR_PLUGIN_PATH") {
        dirs.extend(std::env::split_paths(&paths));
    }
    if let Ok(exe) = std::env::current_exe()
        && let Some(dir) = exe.parent()
    {
        if dir.file_name().is_some_and(|name| name == "deps") {
            if let Some(parent) = dir.parent() {
                dirs.push(parent.to_path_buf());
                if let Some(grandparent) = parent.parent() {
                    dirs.push(grandparent.to_path_buf());
                }
            }
        } else {
            dirs.push(dir.to_path_buf());
            if let Some(parent) = dir.parent() {
                dirs.push(parent.to_path_buf());
            }
        }
    }
    dirs
}

/// Fails loud with the build instruction when any web artifact is missing.
fn require_artifacts() {
    let dirs = artifact_dirs();
    let missing: Vec<&str> = REQUIRED_ARTIFACTS
        .iter()
        .filter(|name| {
            let slug = name.replace('-', "_");
            !dirs
                .iter()
                .any(|dir| dir.join(format!("lib{slug}.so")).exists())
        })
        .copied()
        .collect();
    assert!(
        missing.is_empty(),
        "the web cdylib artifacts are missing ({missing:?}); run `cargo build --workspace` before `cargo test`"
    );
}

/// A web invocation whose listener binds port 0 (OS-assigned), so boot
/// probes never contend for the default 3080.
fn ephemeral_port_invocation(home: &Path) -> BootInvocation {
    let patch = home.join("ephemeral-port.patch.yml");
    std::fs::write(
        &patch,
        "- id: web-entry\n  config:\n    host: 127.0.0.1\n    port: 0\n",
    )
    .expect("the port patch writes");
    BootInvocation::new("web", None, vec![patch])
}

/// The named probe (one dispatch attempt after the descriptors registered).
async fn probe_until_named(
    gateway: &Invoker,
    rpc_id: &str,
    endpoint: &str,
    args: &serde_json::Value,
) -> serde_json::Value {
    let envelope = serde_json::json!({
        "type": "client-request",
        "rpcId": rpc_id,
        "method": endpoint,
        "payload": { "args": args }
    })
    .to_string();
    let request = fr_wire::web::RouteRequest {
        method: "POST".to_owned(),
        path: format!("/api/{endpoint}"),
        query: String::new(),
        headers: vec![("content-type".to_owned(), "application/json".to_owned())],
        body: fr_wire::base64::encode_base64(envelope.as_bytes()),
        peer: Some(
            serde_json::json!({ "id": "probe", "principal": "owner", "interactions": "answer" }),
        ),
    };
    let payload = serde_json::to_vec(&request).expect("request JSON");
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
    loop {
        let reply = gateway
            .call(
                fr_wire::services::typert_gateway::METHOD_RPC_DISPATCH,
                payload.clone(),
            )
            .await
            .expect("rpc-dispatch answers");
        let reply: fr_wire::web::RouteReply =
            serde_json::from_slice(&reply).expect("route reply JSON");
        let body = fr_wire::base64::decode_base64(&reply.body).expect("body base64");
        let parsed: serde_json::Value = serde_json::from_slice(&body).expect("body JSON");
        let code = parsed["result"]["error"]["code"].as_str();
        if code != Some("gateway/invocation-unavailable") {
            return parsed;
        }
        assert!(
            std::time::Instant::now() < deadline,
            "the {endpoint} descriptor registers within the window: {parsed}"
        );
        tokio::time::sleep(std::time::Duration::from_millis(20)).await;
    }
}

/// Writes a file under `root`, creating its parent directories.
fn write_file(root: &Path, relative: &str) {
    let path = root.join(relative);
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).expect("parent directories created");
    }
    std::fs::write(&path, "").expect("probe file written");
}

#[test]
#[expect(
    clippy::too_many_lines,
    reason = "one real-boot probe drives the whole workspaceFiles/search chain: create, match, exclusions/hidden, blank refusal, and confinement"
)]
fn web_assembly_serves_workspace_files_search_over_real_ripgrep() {
    let _gate = home_gate();
    require_artifacts();
    let home = TempHome::new("workspace-search");
    let workspace = home.path().join("ws-search");
    std::fs::create_dir_all(&workspace).expect("workspace directory created");
    for relative in [
        "src/Button.tsx",
        "src/button-group/a.ts",
        "src/app/main.ts",
        "notes.txt",
        ".config/index.ts",
        "node_modules/pkg/index.ts",
    ] {
        write_file(&workspace, relative);
    }
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .expect("test runtime");
    runtime.block_on(async {
        let mut live = boot(
            &ephemeral_port_invocation(home.path()),
            home.path(),
            &fr_config::EnvSnapshot::neutral(),
        )
        .await
        .expect("the web composition boots over real dylibs");
        let gateway = live
            .ctx
            .require::<Invoker>(fr_wire::services::typert_gateway::SERVICE_NAME)
            .expect("the gateway resolves");
        let workspace_text = workspace.display().to_string();
        let created = probe_until_named(
            &gateway,
            "probe-search-create",
            "session/create",
            &serde_json::json!({ "cwd": workspace_text }),
        )
        .await;
        assert_eq!(created["result"]["ok"], true, "{created}");
        let session_id = created["result"]["value"]["sessionId"]
            .as_str()
            .expect("the created session id")
            .to_owned();
        // Name and path matching with the inferred ancestor directory, sorted
        // shallow-first with the UTF-16 path order (uppercase before lowercase).
        let searched = probe_until_named(
            &gateway,
            "probe-search-names",
            "workspaceFiles/search",
            &serde_json::json!({
                "workspaceFileScopeId": session_id,
                "location": { "path": workspace_text },
                "request": {
                    "query": "button",
                    "excludedPaths": [],
                    "includeHidden": false,
                    "respectGitignore": false,
                },
            }),
        )
        .await;
        assert_eq!(searched["result"]["ok"], true, "{searched}");
        assert_eq!(
            searched["result"]["value"]["matches"],
            serde_json::json!([
                { "path": "src/Button.tsx", "type": "file" },
                { "path": "src/button-group", "type": "directory" },
            ]),
            "{searched}"
        );
        assert_eq!(searched["result"]["value"]["truncated"], false);
        assert_eq!(searched["result"]["value"]["incomplete"], false);
        // Hidden entries participate when requested and the literal
        // exclusion removes node_modules at every depth.
        let hidden = probe_until_named(
            &gateway,
            "probe-search-hidden",
            "workspaceFiles/search",
            &serde_json::json!({
                "workspaceFileScopeId": session_id,
                "location": { "path": workspace_text },
                "request": {
                    "query": "index",
                    "excludedPaths": ["node_modules"],
                    "includeHidden": true,
                    "respectGitignore": false,
                },
            }),
        )
        .await;
        assert_eq!(hidden["result"]["ok"], true, "{hidden}");
        assert_eq!(
            hidden["result"]["value"]["matches"],
            serde_json::json!([{ "path": ".config/index.ts", "type": "file" }]),
            "{hidden}"
        );
        // The blank-query refusal travels through the real gateway and adapter.
        let blank = probe_until_named(
            &gateway,
            "probe-search-blank",
            "workspaceFiles/search",
            &serde_json::json!({
                "workspaceFileScopeId": session_id,
                "location": { "path": workspace_text },
                "request": {
                    "query": "  ",
                    "excludedPaths": [],
                    "includeHidden": false,
                    "respectGitignore": false,
                },
            }),
        )
        .await;
        assert_eq!(blank["result"]["ok"], false, "{blank}");
        assert_eq!(
            blank["result"]["error"]["code"], "gateway/bad-request",
            "{blank}"
        );
        assert_eq!(
            blank["result"]["error"]["message"], "query must not be blank",
            "{blank}"
        );
        // An unknown Session scope refuses the lookup instead of falling back
        // to the default directory.
        let unknown = probe_until_named(
            &gateway,
            "probe-search-unknown-scope",
            "workspaceFiles/search",
            &serde_json::json!({
                "workspaceFileScopeId": "missing-session",
                "location": { "path": workspace_text },
                "request": {
                    "query": "button",
                    "excludedPaths": [],
                    "includeHidden": false,
                    "respectGitignore": false,
                },
            }),
        )
        .await;
        assert_eq!(unknown["result"]["ok"], false, "{unknown}");
        assert_eq!(
            unknown["result"]["error"]["code"], "gateway/lookup-not-found",
            "{unknown}"
        );
        assert_eq!(
            unknown["result"]["error"]["details"]["field"], "workspaceFileScopeId",
            "{unknown}"
        );
        // A directory outside the Session's scope is refused before any spawn.
        let outside = home.path().display().to_string();
        let escaped = probe_until_named(
            &gateway,
            "probe-search-outside",
            "workspaceFiles/search",
            &serde_json::json!({
                "workspaceFileScopeId": session_id,
                "location": { "path": outside },
                "request": {
                    "query": "x",
                    "excludedPaths": [],
                    "includeHidden": false,
                    "respectGitignore": false,
                },
            }),
        )
        .await;
        assert_eq!(escaped["result"]["ok"], false, "{escaped}");
        assert_eq!(
            escaped["result"]["error"]["code"], "workspace-file/outside-workspace",
            "{escaped}"
        );
        let code = shutdown_tree(&mut live, 0).await;
        assert_eq!(code, 0, "SIGTERM maps to exit 0");
    });
}
