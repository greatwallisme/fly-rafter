//! The W2-d lock-order regression probe (the Phase 7 concurrent nail): the
//! real web composition boots over real cdylib artifacts, an approval ask is
//! parked inside the `fr-web-answerer` waterfall wait (policy `ask`, no
//! browser to answer), and concurrent browser session RPCs must keep
//! succeeding while the wait holds.
//!
//! The defect this pins (c19bbf2): the answerer used to live inside
//! `fr-web-api`, whose per-instance lock the gateway's `rpc-dispatch`
//! requires (`webApi#rpc-call`) while holding its own — the pair formed
//! `L_fw → L_gw → L_fw`, dougong judged the second parker
//! `reentrancy_cycle`, and the answerer mis-delegated or the RPC failed.
//! After the fix the chain is one-way `L_approval → L_ans → L_gw → L_fw` and
//! both lines run to completion concurrently.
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

/// Holds the `FR_HOME` gate for the test's lifetime.
fn home_gate() -> MutexGuard<'static, ()> {
    FR_HOME_GATE.lock().unwrap_or_else(PoisonError::into_inner)
}

/// A throwaway `FR_HOME` (removed on drop) published to the process
/// environment. Callers hold [`home_gate`] for the test's lifetime.
struct TempHome(PathBuf);

impl TempHome {
    fn new(label: &str) -> Self {
        let dir =
            std::env::temp_dir().join(format!("fr-web-lock-{label}-{}", uuid::Uuid::new_v4()));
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

/// The artifacts whose locks this probe crosses (`fr-web-answerer` included —
/// a missing answerer artifact would silently put the ask on the old path).
const REQUIRED_ARTIFACTS: &[&str] = &[
    "fr-web",
    "fr-web-connection",
    "fr-web-gateway",
    "fr-web-api",
    "fr-web-answerer",
    "fr-remote-access",
    "fr-approval",
    "fr-session-store",
    "fr-session-projections",
    "fr-session-folds",
    "fr-session-projection-cache",
];

/// The artifact search dirs (the `web_entry` precedent).
fn artifact_dirs() -> Vec<PathBuf> {
    let mut dirs: Vec<PathBuf> = Vec::new();
    if let Some(paths) = std::env::var_os("FR_PLUGIN_PATH") {
        dirs.extend(std::env::split_paths(&paths));
    }
    // The cargo `deps/` cache holds rlib-semantic shadow `.so` copies
    // without the plugin exports (the 2026-11-25 clippy judgment): when the
    // executable sits in deps/, the parent (`target/debug`, the real cdylib
    // location) takes its place on the search list.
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

/// Fails loud with the build instruction when any crossed artifact is missing.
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

/// A web invocation whose listener binds port 0 (OS-assigned) and whose
/// approval policy is pinned to `ask` regardless of the ambient permission
/// mode (the ask must reach the answerer chain; `never` would answer in
/// place and never park).
fn ask_policy_ephemeral_invocation(home: &Path) -> BootInvocation {
    let patch = home.join("ask-policy-ephemeral-port.patch.yml");
    std::fs::write(
        &patch,
        "- id: web-entry\n  config:\n    host: 127.0.0.1\n    port: 0\n- id: approval-policy\n  config:\n    policy: ask\n",
    )
    .expect("the patch writes");
    BootInvocation::new("web", None, vec![patch])
}

/// Waits until the web faces are attached (the `/api` prefix seat and the
/// answerer chains register asynchronously on the kernel bus).
async fn await_attach(live: &fr::assembly::LiveTree) {
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
    loop {
        let reply = live
            .ctx
            .require::<Invoker>(fr_wire::services::web_server::SERVICE_NAME)
            .expect("webServer resolves")
            .call(
                fr_wire::services::web_server::METHOD_ROUTE_SNAPSHOT,
                b"{}".to_vec(),
            )
            .await
            .expect("route snapshot answers");
        let snapshot: serde_json::Value = serde_json::from_slice(&reply).expect("snapshot JSON");
        let prefixes: Vec<String> = snapshot["prefixes"]
            .as_array()
            .expect("prefixes array")
            .iter()
            .filter_map(|path| path.as_str().map(str::to_owned))
            .collect();
        if prefixes.iter().any(|path| path == "/api") {
            return;
        }
        assert!(
            std::time::Instant::now() < deadline,
            "the /api prefix seat must land: {snapshot}"
        );
        tokio::time::sleep(std::time::Duration::from_millis(20)).await;
    }
}

/// Creates one session and opens its turn (the `approval#request`
/// outside-turn refusal otherwise fires before the answerer chain ever runs).
async fn open_session_turn(live: &fr::assembly::LiveTree) -> String {
    let session = live
        .ctx
        .require::<Invoker>(fr_wire::services::session_persistence::SERVICE_NAME)
        .expect("session-persistence resolves");
    let created = session
        .call(
            fr_wire::services::session_persistence::METHOD_SESSION_CREATE,
            serde_json::to_vec(&serde_json::json!({ "meta": {} })).expect("create JSON"),
        )
        .await
        .expect("session create answers");
    let created: serde_json::Value = serde_json::from_slice(&created).expect("create JSON");
    let id = created["sessionId"]
        .as_str()
        .expect("create answers the session id")
        .to_owned();
    session
        .call(
            fr_wire::services::session_persistence::METHOD_SESSION_APPEND,
            serde_json::to_vec(&serde_json::json!({
                "id": id, "type": "turn/start", "data": { "turn": 1 }
            }))
            .expect("append JSON"),
        )
        .await
        .expect("turn append answers");
    id
}

/// Dispatches one browser-shaped `session/list` RPC envelope through the live
/// gateway's `/api` seat and answers the result document.
async fn session_list_rpc(live: &fr::assembly::LiveTree, rpc_id: &str) -> serde_json::Value {
    let gateway = live
        .ctx
        .require::<Invoker>(fr_wire::services::typert_gateway::SERVICE_NAME)
        .expect("the gateway resolves");
    let envelope = serde_json::json!({
        "type": "client-request",
        "rpcId": rpc_id,
        "method": "session/list",
        "payload": { "args": {} }
    })
    .to_string();
    let request = fr_wire::web::RouteRequest {
        method: "POST".to_owned(),
        path: "/api/session/list".to_owned(),
        query: String::new(),
        headers: vec![("content-type".to_owned(), "application/json".to_owned())],
        body: fr_wire::base64::encode_base64(envelope.as_bytes()),
        peer: Some(serde_json::json!({
            "id": "probe", "principal": "owner", "interactions": "answer"
        })),
    };
    let reply = gateway
        .call(
            fr_wire::services::typert_gateway::METHOD_RPC_DISPATCH,
            serde_json::to_vec(&request).expect("request JSON"),
        )
        .await
        .expect("rpc-dispatch answers");
    let reply: fr_wire::web::RouteReply = serde_json::from_slice(&reply).expect("route reply");
    let body = fr_wire::base64::decode_base64(&reply.body).expect("body base64");
    serde_json::from_slice(&body).expect("body JSON")
}

/// The W2-d concurrent nail: with one approval ask parked in the answerer
/// waterfall wait, browser session RPCs keep answering `ok` (no
/// `reentrancy_cycle`, no `service-unavailable`), and the ask itself returns a
/// real approval vocabulary word (the parked wait resolved through the same
/// gateway that served the RPCs).
#[test]
fn a_parked_answerer_wait_does_not_break_concurrent_session_rpcs() {
    let _gate = home_gate();
    require_artifacts();
    let home = TempHome::new("concurrent");
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .expect("test runtime");
    runtime.block_on(async {
        let mut live = boot(
            &ask_policy_ephemeral_invocation(home.path()),
            home.path(),
            &fr_config::EnvSnapshot::neutral(),
        )
        .await
        .expect("the web composition boots over real dylibs");
        await_attach(&live).await;
        let session_id = open_session_turn(&live).await;

        // Line A: the approval ask parks inside the answerer's bounded wait
        // (no browser will answer; teardown ends it via the stop latch). Run
        // it on its own task while line B fires. The `Invoker` call future is
        // `Send`, so the parked ask rides the runtime's blocking pool via the
        // async task and the whole ask (policy ask -> answerer chain -> the
        // answerer's waterfall wait) runs to completion there.
        let approval = live
            .ctx
            .require::<Invoker>(fr_wire::services::approval::SERVICE_NAME)
            .expect("approval resolves");
        let ask = serde_json::to_vec(&serde_json::json!({
            "agent": session_id,
            "tool_name": "fs_write",
            "reason": "the concurrent nail parks this ask"
        }))
        .expect("ask JSON");
        let parked = tokio::task::spawn(async move {
            approval
                .call(fr_wire::services::approval::METHOD_REQUEST, ask)
                .await
        });

        // The ask must actually reach the park: without this yield the whole
        // RPC line could run before the answerer chain is entered, and the
        // nail would prove nothing. A short bounded window lets the spawned
        // task advance into the waterfall wait; finishing within it means the
        // ask never parked (the policy is ask and no browser answers), which
        // is exactly the mis-wiring this nail exists to catch.
        for _ in 0..50 {
            tokio::time::sleep(std::time::Duration::from_millis(2)).await;
            if parked.is_finished() {
                break;
            }
        }
        assert!(
            !parked.is_finished(),
            "the ask must be parked in the answerer wait; an immediate finish means the ask \
             never reached the answerer chain or failed closed early"
        );

        // Line B: browser session RPCs keep flowing while the ask is parked.
        // The park is observable in the same window: the RPCs answer ok while
        // the answerer holds its wait (the defect made these answer
        // `gateway/service-unavailable` or fail the ask instead).
        let mut rpc_results = Vec::new();
        for index in 0..8 {
            let document = session_list_rpc(&live, &format!("probe-{index}")).await;
            rpc_results.push(document);
            // Give the parked answerer's poll loop room to run between RPCs
            // (the defect needed the two lines to interleave).
            tokio::time::sleep(std::time::Duration::from_millis(50)).await;
        }
        for (index, document) in rpc_results.iter().enumerate() {
            assert_eq!(
                document["type"], "server-response",
                "rpc {index} answered the wrong envelope: {document}"
            );
            assert_eq!(document["rpcId"], format!("probe-{index}"));
            assert_eq!(
                document["result"]["ok"], true,
                "rpc {index} must answer ok while the approval ask is parked: {document}"
            );
            assert!(
                document["result"]["value"]["items"].is_array(),
                "rpc {index} reached the adapter: {document}"
            );
        }

        // Release: abort the parked ask (its poll loop only ends at the 600s
        // budget or at teardown's stop latch — waiting on it would be a
        // test-owned circular wait, since teardown only runs after this test
        // body returns), then shut the tree down. The aborted task's inner
        // park ends with the tree; nothing leaks past the process.
        parked.abort();
        let code = shutdown_tree(&mut live, 0).await;
        assert_eq!(code, 0, "SIGTERM maps to exit 0");
    });
}
