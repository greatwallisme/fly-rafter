// Rust guideline compliant 2026-12-31
//! The optional `fr-session-auto-resume` row real-boot probe: enabling the
//! shipped-disabled row through the profile patch composes the plugin, its
//! grants reach `fr-web-api`, the `sessionAutoResume/decide` unary answers
//! through the gateway, and the `sessionAutoResume/watch` stream opens and
//! polls through the `webApi` adapter tail.

use std::path::{Path, PathBuf};
use std::sync::{Mutex, MutexGuard, PoisonError};

use dougong::Invoker;
use fr::assembly::{BootInvocation, boot, shutdown_tree};

/// Serializes the tests that publish `FR_HOME` to the process environment.
static HOME_GATE: Mutex<()> = Mutex::new(());

/// Holds the `FR_HOME` gate and pins the web profile the boot runs under.
fn home_gate() -> MutexGuard<'static, ()> {
    let guard = HOME_GATE.lock().unwrap_or_else(PoisonError::into_inner);
    // SAFETY: every boot test in this binary holds the gate; FR_PROFILE pins
    // the web composition so an ambient caller profile cannot leak in.
    unsafe {
        std::env::set_var("FR_PROFILE", "web");
    }
    guard
}

/// A throwaway `FR_HOME` (removed on drop) published to the process env.
struct TempHome(PathBuf);

impl TempHome {
    fn new(label: &str) -> Self {
        let dir = std::env::temp_dir().join(format!(
            "fr-auto-resume-e2e-{label}-{}",
            uuid::Uuid::new_v4()
        ));
        std::fs::create_dir_all(&dir).expect("temp home created");
        // SAFETY: every publisher holds [`HOME_GATE`] for its test lifetime.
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

/// Fails loud with the build instruction when the plugin artifact is missing.
fn require_artifact() {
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
    assert!(
        dirs.iter()
            .any(|dir| dir.join("libfr_session_auto_resume.so").exists()),
        "missing cdylib artifact fr-session-auto-resume; run `cargo build --workspace` first"
    );
}

/// Dispatches one named RPC probe through the live gateway's `/api` seat
/// until the endpoint descriptor registers.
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
        // The descriptor registers with the Web API, which can serve before
        // the optional plugin's background `webApi` grant lands; both the
        // descriptor gap and that grant window are transient boot states.
        let pending_grant = code == Some("gateway/internal")
            && parsed["result"]["error"]["message"]
                .as_str()
                .is_some_and(|message| message.contains("undeclared_dependency"));
        if code != Some("gateway/invocation-unavailable") && !pending_grant {
            return parsed;
        }
        assert!(
            std::time::Instant::now() < deadline,
            "the {endpoint} descriptor and grant land within the window: {parsed}"
        );
        tokio::time::sleep(std::time::Duration::from_millis(20)).await;
    }
}

#[test]
fn web_assembly_serves_the_session_auto_resume_face_when_enabled() {
    let _gate = home_gate();
    require_artifact();
    let home = TempHome::new("face");
    let patch = home.path().join("session-auto-resume.patch.yml");
    std::fs::write(
        &patch,
        "- id: web-entry\n  config:\n    host: 127.0.0.1\n    port: 0\n- id: session-auto-resume\n  disabled: false\n",
    )
    .expect("the session auto-resume patch writes");
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .expect("test runtime");
    runtime.block_on(async {
        let mut live = boot(
            &BootInvocation::new("web", None, vec![patch]),
            home.path(),
            &fr_config::EnvSnapshot::neutral(),
        )
        .await
        .expect("the web composition boots with the session auto-resume row");
        let gateway = live
            .ctx
            .require::<Invoker>(fr_wire::services::typert_gateway::SERVICE_NAME)
            .expect("the gateway resolves");
        let decided = probe_until_named(
            &gateway,
            "probe-auto-resume-decide",
            "sessionAutoResume/decide",
            &serde_json::json!({
                "decision": { "resume": [], "dismiss": [] },
            }),
        )
        .await;
        assert_eq!(
            decided["result"]["ok"], true,
            "decide reaches the optional service: {decided}"
        );

        let web_api = live
            .ctx
            .require::<Invoker>(fr_wire::services::web_api::SERVICE_NAME)
            .expect("webApi resolves");
        let opened = web_api
            .call(
                fr_wire::services::web_api::METHOD_STREAM_OPEN,
                br#"{"endpoint":"sessionAutoResume/watch","args":{}}"#.to_vec(),
            )
            .await
            .expect("stream-open answers");
        let opened: serde_json::Value = serde_json::from_slice(&opened).expect("stream-open JSON");
        assert!(opened.get("error").is_none(), "no error: {opened}");
        assert_eq!(opened["frames"][0]["previousRun"], "settled");
        assert_eq!(opened["frames"][0]["selectionLimit"], 10);
        assert_eq!(opened["frames"][0]["items"], serde_json::json!([]));
        assert_eq!(opened["frames"][0]["earlierRuns"], serde_json::json!([]));
        assert_eq!(opened["tail"]["kind"], "adapter");
        let stream_id = opened["tail"]["streamId"]
            .as_str()
            .expect("the adapter stream id");
        assert!(
            stream_id.starts_with("session-auto-resume-"),
            "the watch stream id carries the prefix: {stream_id}"
        );
        let poll_payload = serde_json::to_vec(&serde_json::json!({
            "streamId": stream_id,
            "cursor": opened["tail"]["cursor"],
        }))
        .expect("poll payload");
        let polled = web_api
            .call(fr_wire::services::web_api::METHOD_STREAM_POLL, poll_payload)
            .await
            .expect("stream-poll answers");
        let polled: serde_json::Value = serde_json::from_slice(&polled).expect("poll JSON");
        assert_eq!(polled["frames"], serde_json::json!([]));
        assert_eq!(polled["closed"], false);

        let code = shutdown_tree(&mut live, 0).await;
        assert_eq!(code, 0, "SIGTERM maps to exit 0");
    });
}
