// Rust guideline compliant 2027-01-02
//! Real-boot pins for dougong ABI v11 descriptor `optional` (D38): an
//! entry plugin whose optional provider row is disabled still activates over
//! real cdylib artifacts, while the provider service stays absent.

use std::path::{Path, PathBuf};
use std::sync::Mutex;

use dougong::Invoker;
use fr::assembly::{BootInvocation, LiveTree, boot, shutdown_tree};
use fr_config::EnvSnapshot;

/// Serializes the process-global `FR_HOME` window for this test binary.
static HOME_GATE: Mutex<()> = Mutex::new(());

struct TempHome(PathBuf);

impl TempHome {
    fn new(label: &str) -> Self {
        let dir =
            std::env::temp_dir().join(format!("fr-p103-optional-{label}-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).expect("temp home created");
        // SAFETY: every test in this binary holds HOME_GATE for its whole
        // body before publishing the variable.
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

fn require_artifacts() {
    let mut dirs: Vec<PathBuf> = Vec::new();
    if let Ok(exe) = std::env::current_exe()
        && let Some(dir) = exe.parent()
    {
        if dir.file_name().is_some_and(|name| name == "deps") {
            if let Some(parent) = dir.parent() {
                dirs.push(parent.to_path_buf());
            }
        } else {
            dirs.push(dir.to_path_buf());
        }
    }
    for artifact in [
        "fr_sdk",
        "fr_headless",
        "fr_agent_loop",
        "fr_tools_builtin",
        "fr_web_api",
    ] {
        assert!(
            dirs.iter()
                .any(|dir| dir.join(format!("lib{artifact}.so")).exists()),
            "artifact lib{artifact}.so is missing; run `cargo build --workspace` first"
        );
    }
}

async fn boot_without_permission_presets(profile: &str, label: &str) -> (LiveTree, TempHome) {
    let home = TempHome::new(label);
    let patch = home.path().join("no-permission-presets.yml");
    std::fs::write(&patch, "- id: permission-presets\n  disabled: true\n")
        .expect("overlay patch written");
    let invocation = BootInvocation::new(profile, None, vec![patch]);
    let live = boot(&invocation, home.path(), &EnvSnapshot::neutral())
        .await
        .unwrap_or_else(|error| panic!("{profile} boots without permission-presets: {error:?}"));
    assert!(
        live.ctx.get::<Invoker>("permission-presets").is_none(),
        "the disabled provider row stays absent"
    );
    (live, home)
}

#[test]
fn sdk_profile_boots_without_the_optional_permission_presets_provider() {
    let _gate = HOME_GATE
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    require_artifacts();
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .expect("test runtime");
    runtime.block_on(async {
        let (mut live, home) = boot_without_permission_presets("sdk", "sdk").await;
        assert!(
            live.ctx.get::<Invoker>("sdk-startup").is_some(),
            "fr-sdk activates with its optional provider absent"
        );
        assert_eq!(shutdown_tree(&mut live, 0).await, 0);
        drop(live);
        drop(home);
    });
}

#[test]
fn headless_profile_boots_without_the_optional_permission_presets_provider() {
    let _gate = HOME_GATE
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    require_artifacts();
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .expect("test runtime");
    runtime.block_on(async {
        let (mut live, home) = boot_without_permission_presets("headless", "headless").await;
        assert!(
            live.ctx.get::<Invoker>("headless-startup").is_some(),
            "fr-headless activates with its optional provider absent"
        );
        assert_eq!(shutdown_tree(&mut live, 0).await, 0);
        drop(live);
        drop(home);
    });
}

#[test]
fn web_profile_boots_without_the_optional_auxiliary_model_provider() {
    let _gate = HOME_GATE
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    require_artifacts();
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .expect("test runtime");
    runtime.block_on(async {
        let home = TempHome::new("web");
        let patch = home.path().join("no-auxiliary-model.yml");
        std::fs::write(
            &patch,
            "- id: web-entry\n  config:\n    host: 127.0.0.1\n    port: 0\n- id: auxiliary-model\n  disabled: true\n",
        )
        .expect("overlay patch written");
        let invocation = BootInvocation::new("web", None, vec![patch]);
        let live = boot(&invocation, home.path(), &EnvSnapshot::neutral())
            .await
            .unwrap_or_else(|error| {
                panic!("web boots without auxiliary-model: {error:?}")
            });
        assert!(
            live.ctx.get::<Invoker>("auxiliaryModel").is_none(),
            "the disabled provider row stays absent"
        );
        assert!(
            live.ctx.get::<Invoker>("webApi").is_some(),
            "fr-web-api activates with its optional provider absent"
        );
        let mut live = live;
        assert_eq!(shutdown_tree(&mut live, 0).await, 0);
        drop(live);
        drop(home);
    });
}
