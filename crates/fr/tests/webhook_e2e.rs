//! Real-assembly probe for the webhook domain (PRD 19.2 entry 139): the real
//! `fr-webhook` + `fr-webhook-github` dylibs mounted into the real web profile
//! through a patch, serving the signed GitHub ingress route on the live
//! `webServer` carrier with a real `.credentials.yaml` secret.

use std::io::{Read as _, Write as _};
use std::net::TcpStream;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use dougong::Invoker;
use fr::assembly::{BootInvocation, boot, compile_stage, shutdown_tree};
use fr_config::EvalContext;

/// The artifacts this probe adds beyond the web bundle.
const WEBHOOK_ARTIFACTS: &[&str] = &["fr-webhook", "fr-webhook-github"];

/// The row ids the webhook patch inserts.
const WEBHOOK_ROW_IDS: &[&str] = &["webhook-runtime", "webhook-github"];

/// Serializes tests that publish `FR_HOME` to the process environment.
static FR_HOME_GATE: Mutex<()> = Mutex::new(());

fn home_gate() -> MutexGuard<'static, ()> {
    FR_HOME_GATE.lock().unwrap_or_else(PoisonError::into_inner)
}

struct TempHome(PathBuf);

impl TempHome {
    fn new(label: &str) -> Self {
        let dir =
            std::env::temp_dir().join(format!("fr-webhook-e2e-{label}-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).expect("temp home created");
        // SAFETY: every publisher of this variable holds [`FR_HOME_GATE`] for
        // its test's lifetime.
        unsafe { std::env::set_var("FR_HOME", &dir) };
        let credentials = dir.join(".credentials.yaml");
        std::fs::write(
            &credentials,
            "version: 1\nrefs:\n  FR_WEBHOOK_GITHUB_SECRET: fixture-secret\n",
        )
        .expect("credentials written");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;
            std::fs::set_permissions(&credentials, std::fs::Permissions::from_mode(0o600))
                .expect("owner-only credentials");
        }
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

fn require_artifacts() {
    let dirs = artifact_dirs();
    let missing: Vec<&str> = WEBHOOK_ARTIFACTS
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
        "missing cdylib artifacts {missing:?}; run `cargo build --workspace` first"
    );
}

/// Writes the webhook patch: ephemeral web port plus the two dormant rows.
fn write_patch(home: &Path) -> PathBuf {
    let patch = home.join("webhook.patch.yml");
    let yaml = "\
- id: web-entry
  config:
    host: 127.0.0.1
    port: 0
- insert:
    - id: webhook-runtime
      name: fr-webhook
    - id: webhook-github
      name: fr-webhook-github
      config:
        source: primary-github
        path: /github
        secret-env: FR_WEBHOOK_GITHUB_SECRET
        max-body-bytes: 1024
";
    std::fs::write(&patch, yaml).expect("patch written");
    patch
}

fn exchange(port: u16, request: &str) -> String {
    let mut stream = TcpStream::connect(("127.0.0.1", port)).expect("connect");
    stream
        .set_read_timeout(Some(Duration::from_secs(5)))
        .expect("read timeout");
    stream.write_all(request.as_bytes()).expect("write");
    let mut buffer = Vec::new();
    let mut chunk = [0_u8; 4096];
    loop {
        match stream.read(&mut chunk) {
            Ok(0) | Err(_) => break,
            Ok(read) => buffer.extend_from_slice(&chunk[..read]),
        }
    }
    String::from_utf8_lossy(&buffer).into_owned()
}

fn signed_post(body: &str, signature: &str) -> String {
    format!(
        "POST /github HTTP/1.1\r\nHost: 127.0.0.1\r\nContent-Type: application/json\r\nContent-Length: {}\r\nX-Hub-Signature-256: {signature}\r\nX-GitHub-Delivery: delivery-1\r\nX-GitHub-Event: pull_request\r\nConnection: close\r\n\r\n{body}",
        body.len()
    )
}

#[test]
fn webhook_route_serves_signed_requests_over_the_real_web_assembly() {
    require_artifacts();
    let _gate = home_gate();
    let home = TempHome::new("route");
    let patch = write_patch(home.path());
    let invocation = BootInvocation::new("web", None, vec![patch]);
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .expect("test runtime");
    runtime.block_on(async {
        let mut live = boot(
            &invocation,
            home.path(),
            &fr_config::EnvSnapshot::neutral(),
        )
        .await
        .expect("the web composition boots with the webhook rows");
        let web_server = live
            .ctx
            .require::<Invoker>("webServer")
            .expect("webServer resolves");
        // The route registers as the plugin commits; poll the snapshot.
        let deadline = std::time::Instant::now() + Duration::from_secs(5);
        loop {
            let reply = web_server
                .call(
                    fr_wire::services::web_server::METHOD_ROUTE_SNAPSHOT,
                    b"{}".to_vec(),
                )
                .await
                .expect("route snapshot answers");
            let snapshot: serde_json::Value =
                serde_json::from_slice(&reply).expect("snapshot JSON");
            let exact: Vec<&str> = snapshot["exact"]
                .as_array()
                .expect("exact array")
                .iter()
                .filter_map(serde_json::Value::as_str)
                .collect();
            if exact.contains(&"/github") {
                break;
            }
            assert!(
                std::time::Instant::now() < deadline,
                "the webhook exact route must land: exact={exact:?}"
            );
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        let info = web_server
            // fr-web's local info selector (METHOD_INFO = 11).
            .call(11, b"{}".to_vec())
            .await
            .expect("info answers");
        let info: serde_json::Value = serde_json::from_slice(&info).expect("info JSON");
        let port = u16::try_from(info["port"].as_u64().expect("port")).expect("port fits u16");
        let body = r#"{"action":"ready_for_review"}"#;
        let signature =
            "sha256=93bfd6d7526d3cba9a875bcb49c44874d1ee8a950f0e0c5ac8a4e57926ffb961";
        let accepted = exchange(port, &signed_post(body, signature));
        assert!(
            accepted.starts_with("HTTP/1.1 202"),
            "signed request answers 202: {accepted}"
        );
        assert!(
            accepted.ends_with("\r\n\r\n"),
            "202 has an empty body: {accepted}"
        );
        let rejected = exchange(
            port,
            &signed_post(body, "sha256=0000000000000000000000000000000000000000000000000000000000000000"),
        );
        assert!(
            rejected.starts_with("HTTP/1.1 401"),
            "bad signature answers 401: {rejected}"
        );
        assert!(rejected.contains("invalid webhook signature"), "{rejected}");
        let method = exchange(
            port,
            "GET /github HTTP/1.1\r\nHost: 127.0.0.1\r\nConnection: close\r\n\r\n",
        );
        assert!(method.starts_with("HTTP/1.1 405"), "{method}");
        assert!(method.to_ascii_lowercase().contains("allow: post"), "{method}");
        let body_oversized = "x".repeat(2000);
        let limited = exchange(
            port,
            &format!(
                "POST /github HTTP/1.1\r\nHost: 127.0.0.1\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body_oversized}",
                body_oversized.len()
            ),
        );
        assert!(limited.starts_with("HTTP/1.1 413"), "{limited}");
        assert!(limited.contains("request body is too large"), "{limited}");
        let code = shutdown_tree(&mut live, 0).await;
        assert_eq!(code, 0, "SIGTERM maps to exit 0");
    });
}

#[test]
fn webhook_rows_stay_dormant_in_the_shipped_bundles() {
    let _gate = home_gate();
    let home = TempHome::new("dormant");
    let context = EvalContext::process(true);
    let environment = fr_config::EnvSnapshot::neutral();
    for profile in ["headless", "tui", "acp", "sdk", "web"] {
        let stage = compile_stage(
            &BootInvocation::new(profile, None, Vec::new()),
            home.path(),
            &context,
            &environment,
        )
        .expect("the shipped profile compiles");
        let composed: Vec<String> = stage
            .config
            .plugins
            .iter()
            .filter_map(|spec| match &spec.source {
                dougong_loader::Source::Dylib { path } | dougong_loader::Source::Wasm { path } => {
                    Path::new(path)
                        .file_name()
                        .and_then(|name| name.to_str())
                        .map(str::to_owned)
                }
                dougong_loader::Source::Builtin { name } => Some(name.clone()),
            })
            .collect();
        for artifact in ["fr_webhook", "fr_webhook_github"] {
            assert!(
                composed.iter().all(|name| !name.contains(artifact)),
                "plugin {artifact} must stay dormant in the {profile} bundle: {composed:?}"
            );
        }
    }
    let patch = write_patch(home.path());
    let stage = compile_stage(
        &BootInvocation::new("web", None, vec![patch]),
        home.path(),
        &context,
        &environment,
    )
    .expect("the webhook patch compiles");
    for id in WEBHOOK_ROW_IDS {
        assert_eq!(
            stage
                .config
                .plugins
                .iter()
                .filter(|row| row.name == *id)
                .count(),
            1,
            "the deployment patch enables row {id} once"
        );
    }
    let config_catalog = std::fs::read_to_string(
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../../doc/catalog/config-catalog.md"),
    )
    .expect("config catalog readable");
    assert!(
        config_catalog.contains("fr-webhook") && config_catalog.contains("fr-webhook-github"),
        "the config catalog documents the dormant webhook rows"
    );
}
