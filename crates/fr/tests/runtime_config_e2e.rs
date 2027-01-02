// Rust guideline compliant 2027-01-02
//! Phase 10.4 runtime configuration real-assembly probes: the host reconcile
//! bridge hot-enables and hot-disables the shipped experimental
//! `session-auto-resume` bundle row through `pluginManager.setPluginEnabled`,
//! and a settings mutation of the `mcp-manager` `servers` config applies to
//! the running fleet without a restart.

use std::path::{Path, PathBuf};
use std::sync::{Mutex, MutexGuard, PoisonError};

use dougong::Invoker;
use fr::assembly::{BootInvocation, boot, shutdown_tree};
use serde_json::{Value, json};

/// Serializes the tests that publish `FR_HOME`/`FR_PROFILE` to the process
/// environment.
static HOME_GATE: Mutex<()> = Mutex::new(());

/// Holds the environment gate and pins the web profile.
fn home_gate() -> MutexGuard<'static, ()> {
    let guard = HOME_GATE.lock().unwrap_or_else(PoisonError::into_inner);
    // SAFETY: every test in this binary holds the gate; FR_PROFILE pins the
    // web composition so an ambient caller profile cannot leak in.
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
            "fr-runtime-config-e2e-{label}-{}",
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

fn runtime() -> tokio::runtime::Runtime {
    tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .expect("test runtime")
}

#[test]
fn plugin_manager_enables_the_experimental_bundle_without_restart() {
    let _gate = home_gate();
    let home = TempHome::new("experimental-hot");
    runtime().block_on(async {
        let mut live = boot(
            &BootInvocation::new("web", None, Vec::new()),
            home.path(),
            &fr_config::EnvSnapshot::neutral(),
        )
        .await
        .expect("the web composition boots with the experimental row disabled");
        assert!(
            live.ctx.require::<Invoker>("sessionAutoResume").is_err(),
            "the shipped-disabled experimental row is not mounted"
        );
        let manager = live
            .ctx
            .require::<Invoker>(fr_wire::services::plugin_manager::SERVICE_NAME)
            .expect("the plugin manager resolves");
        let enable = serde_json::to_vec(&json!({
            "id": "session-auto-resume",
            "enabled": true,
        }))
        .expect("payload");
        let reply = manager
            .call(
                fr_wire::services::plugin_manager::METHOD_SET_PLUGIN_ENABLED,
                enable,
            )
            .await
            .expect("setPluginEnabled answers");
        let value: Value = serde_json::from_slice(&reply).expect("change result JSON");
        assert_eq!(value["changed"], json!(true), "{value}");
        assert_eq!(
            value["application"],
            json!("applied"),
            "the host reconcile applies the enablement live: {value}"
        );
        assert!(value.get("restartReason").is_none(), "{value}");
        assert!(
            live.ctx.require::<Invoker>("sessionAutoResume").is_ok(),
            "the hot-enabled plugin is mounted and its service resolves"
        );
        let disable = serde_json::to_vec(&json!({
            "id": "session-auto-resume",
            "enabled": false,
        }))
        .expect("payload");
        let reply = manager
            .call(
                fr_wire::services::plugin_manager::METHOD_SET_PLUGIN_ENABLED,
                disable,
            )
            .await
            .expect("setPluginEnabled answers");
        let value: Value = serde_json::from_slice(&reply).expect("change result JSON");
        assert_eq!(value["application"], json!("applied"), "{value}");
        assert!(
            live.ctx.require::<Invoker>("sessionAutoResume").is_err(),
            "the hot-disabled plugin is retired from the live tree"
        );
        assert_eq!(shutdown_tree(&mut live, 0).await, 0);
    });
}

#[test]
fn settings_mutation_applies_mcp_servers_live() {
    let _gate = home_gate();
    let home = TempHome::new("mcp-live");
    runtime().block_on(async {
        let mut live = boot(
            &BootInvocation::new("web", None, Vec::new()),
            home.path(),
            &fr_config::EnvSnapshot::neutral(),
        )
        .await
        .expect("the web composition boots");
        let settings = live
            .ctx
            .require::<Invoker>(fr_wire::services::settings::SERVICE_NAME)
            .expect("settings resolves");
        let payload = serde_json::to_vec(&json!({
            "ns": "mcp-manager",
            "ops": [
                {
                    "op": "set",
                    "path": ["servers", "demo"],
                    "value": { "transport": "stdio", "command": "npx", "enabled": false },
                }
            ],
        }))
        .expect("payload");
        let reply = settings
            .call(fr_wire::services::settings::METHOD_MUTATE, payload)
            .await
            .expect("mutate answers");
        let view: Value = serde_json::from_slice(&reply).expect("namespace view JSON");
        assert_eq!(
            view["value"]["servers"]["demo"]["enabled"],
            json!(false),
            "{view}"
        );
        let manager = live
            .ctx
            .require::<Invoker>(fr_wire::services::mcp_manager::SERVICE_NAME)
            .expect("mcpManager resolves");
        let deadline = tokio::time::Instant::now() + std::time::Duration::from_secs(5);
        loop {
            let reply = manager
                .call(fr_wire::services::mcp_manager::METHOD_LIST, b"{}".to_vec())
                .await
                .expect("list answers");
            let listed: Value = serde_json::from_slice(&reply).expect("list JSON");
            let servers = listed["servers"].as_array().cloned().unwrap_or_default();
            if servers.iter().any(|server| {
                server["name"] == json!("demo")
                    && server["configured"] == json!(true)
                    && server["status"]["state"] == json!("disabled")
            }) {
                break;
            }
            assert!(
                tokio::time::Instant::now() < deadline,
                "the live settings event reconciles the MCP fleet: {listed}"
            );
            tokio::time::sleep(std::time::Duration::from_millis(20)).await;
        }
        assert_eq!(shutdown_tree(&mut live, 0).await, 0);
    });
}
