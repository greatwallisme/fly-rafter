//! Integration tests: the 18a host assembly face over real cdylib
//! artifacts (headless spec completion-criteria scenarios).
//!
//! The artifact strategy (2026-11-04 ruling): the four-gate flow runs
//! `cargo build --workspace` first; these tests fail loud with the
//! instruction when the artifacts are missing.

use std::io::Write as _;

mod common;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

use dougong::Invoker;
use fr::assembly::{BootInvocation, boot, compile_stage, shutdown_tree};
use fr_config::EvalContext;
use serde_json::Value;

/// The verbatim dsh warning header the startup diagnostics carry.
const WARNING_HEADER: &str = "WARNING: Raw diagnostics may contain configuration or credential values from plugin errors. Review before sharing.";

/// Every service the live headless composition provides, keyed by its
/// provider crate (the descriptor truth from the closure survey).
const EXPECTED_SERVICES: &[&str] = &[
    "net",
    "attachments",
    "storage-domain",
    "llm",
    "llm-openai",
    "llm-anthropic",
    "token-meter",
    "guard-timeout",
    "guard-repeat-reminder",
    "session-persistence",
    "session-projections",
    "session-folds",
    "time-context",
    "system-prompt",
    "tools",
    "shell",
    "subprocess",
    "jobs",
    "terminals",
    "sandbox",
    "sandbox-policy",
    "permission-presets",
    "approval",
    "compaction",
    "spill-store",
    "builtin-tools",
    "fs",
    "user-questions",
    "plan-mode",
    "session-query",
    "skills",
    "agent",
    "subagents",
    "headless-startup",
];

/// Every first-party plugin crate the 18a composition resolves to a real
/// cdylib artifact.
const REQUIRED_ARTIFACTS: &[&str] = &[
    "fr-net",
    "fr-attachment",
    "fr-storage",
    "fr-llm",
    "fr-token-meter",
    "fr-guard-timeout",
    "fr-guard-repeat-reminder",
    "fr-session-store",
    "fr-session-projections",
    "fr-session-folds",
    "fr-session-projection-cache",
    "fr-system-prompt",
    "fr-tools",
    "fr-shell",
    "fr-sandbox",
    "fr-permission-presets",
    "fr-approval",
    "fr-compaction",
    "fr-tools-builtin",
    "fr-agent-loop",
    "fr-llm-deepseek",
    "fr-llm-openai",
    "fr-llm-anthropic",
    "fr-headless",
    "fr-subagent",
    "fr-ptc",
    "fr-credentials-local",
];

/// Serializes the tests that publish a process-global `FR_HOME` for the
/// whole test body: the plugin activations read the ambient environment (the
/// 2026-11-04 baked root channel), so concurrently booting tests would
/// otherwise observe each other's home — and a dropping test's deleted
/// directory. Scoped per test, not per home, because one test may hold two
/// homes (the missing-inject pair).
static FR_HOME_GATE: std::sync::Mutex<()> = std::sync::Mutex::new(());

/// Acquires the process-global home window (held for the test's lifetime).
fn home_gate() -> std::sync::MutexGuard<'static, ()> {
    // A panicked test poisons the gate; the next test must still run.
    FR_HOME_GATE
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

/// A throwaway `FR_HOME` (removed on drop) published to the process
/// environment. Callers hold [`home_gate`] for the test's lifetime.
struct TempHome(PathBuf);

impl TempHome {
    fn new(label: &str) -> Self {
        let dir = std::env::temp_dir().join(format!("fr-18a-{label}-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).expect("temp home created");
        // SAFETY: every publisher of this variable holds [`FR_HOME_GATE`]
        // for its test's lifetime; FR_HOME is the deployment channel the
        // plugin activations read their baked roots from — without it they
        // resolve the real home (2026-11-04 finding).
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

/// A scratch directory removed on drop — panic paths included (temp-dir
/// hygiene is the test's own duty; nothing outlives the run).
struct Scratch(PathBuf);

impl Scratch {
    fn new(prefix: &str) -> Self {
        let dir = std::env::temp_dir().join(format!("{prefix}{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).expect("scratch dir created");
        Self(dir)
    }
}

impl std::ops::Deref for Scratch {
    type Target = PathBuf;

    fn deref(&self) -> &PathBuf {
        &self.0
    }
}

impl AsRef<std::path::Path> for Scratch {
    fn as_ref(&self) -> &std::path::Path {
        &self.0
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// Retires the raw reconciler tree before its temp home drops: plugin
/// worker threads write under `FR_HOME` asynchronously, so dropping the
/// home without retiring races `remove_dir_all` and leaves residue.
async fn retire_before_drop(reconciler: &mut dougong_loader::Reconciler, ctx: &dougong::Context) {
    reconciler.replace(dougong_loader::Config {
        plugins: Vec::new(),
    });
    let _ = reconciler.apply(ctx).await;
}

/// The artifact search dirs (the assembly resolver twin).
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

/// Fails loud with the build instruction when any cdylib artifact is
/// missing from every search dir (never a silent skip).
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
        "the first-party cdylib artifacts are missing ({missing:?}); \
         run `cargo build --workspace` before `cargo test` (2026-11-04 artifact ruling)"
    );
}

/// The test boot invocation: the headless profile, no overlays, the app
/// argv the caller passes.
fn invocation(app: &[&str]) -> BootInvocation {
    let mut invocation = BootInvocation::new("headless", None, Vec::new());
    invocation.set_app_argv(app.iter().map(|arg| (*arg).to_owned()).collect());
    invocation
}

/// 18a scenario: the headless composition boots over real cdylib
/// artifacts, every provided service resolves from the host context, and
/// the host-owned retire shuts the tree down with the SIGTERM-mapped code.
#[test]
fn headless_assembly_boots_real_dylibs() {
    let _gate = home_gate();
    require_artifacts();
    let home = TempHome::new("boot");
    // The multi-thread runtime is the dougong fail-closed contract's
    // sanctioned host shape: kernel fibers must not run on a
    // current-thread runtime's only thread (the runtime_starvation
    // refusal fires there by design).
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .expect("test runtime");
    runtime.block_on(async {
        let mut live = boot(
            &invocation(&[]),
            home.path(),
            &fr_config::EnvSnapshot::neutral(),
        )
        .await
        .expect("the headless composition boots over real dylibs");
        for service in EXPECTED_SERVICES {
            let resolved = live.ctx.require::<Invoker>(service);
            assert!(
                resolved.is_ok(),
                "service {service} must resolve after boot: {resolved:?}"
            );
        }
        let code = shutdown_tree(&mut live, 0).await;
        assert_eq!(code, 0, "SIGTERM maps to exit 0");
    });
}

/// 18a scenario: every slot of the compiled headless composition is a
/// dylib source (decision 16 red line) and the only unresolved rows are
/// the future crates with their own slices.
#[test]
fn assembly_manifest_has_no_builtin_sources() {
    let _gate = home_gate();
    require_artifacts();
    let home = TempHome::new("manifest");
    let ctx = EvalContext::process(true);
    let stage = compile_stage(
        &invocation(&[]),
        home.path(),
        &ctx,
        &fr_config::EnvSnapshot::neutral(),
    )
    .expect("the headless composition compiles");
    assert_eq!(
        stage.config.plugins.len(),
        stage.slot_count,
        "every slot in the document is a resolved row"
    );
    for spec in &stage.config.plugins {
        assert!(
            matches!(spec.source, dougong_loader::Source::Dylib { .. }),
            "slot {} must be a dylib source, got {:?}",
            spec.name,
            spec.source
        );
        assert!(
            spec.isolate.is_none(),
            "18a pins the isolate declaration face as the ambient (null) shape"
        );
    }
    let pending: Vec<&str> = stage
        .failures
        .iter()
        .map(|failure| failure.name.as_str())
        .collect();
    assert!(
        pending.is_empty(),
        // fr-llm-retry and fr-working-directory resolved when the 18c/18d
        // slices built their crates, fr-subagent when Phase 19 did, and
        // fr-ptc when Phase 21 did: every manifest row resolves now.
        "every manifest row resolves: {pending:?}"
    );
}

/// 18a scenario: the app argv snapshot lands in the entry slot config and
/// reads back through the entry plugin's own service (the sanctioned
/// reading rail).
#[test]
fn entry_facts_injected_through_document_rows() {
    let _gate = home_gate();
    require_artifacts();
    let home = TempHome::new("facts");
    let app = ["--json", "run the tests"];
    let ctx = EvalContext::process(true);
    let stage = compile_stage(
        &invocation(&app),
        home.path(),
        &ctx,
        &fr_config::EnvSnapshot::neutral(),
    )
    .expect("the composition compiles");
    let entry = stage
        .config
        .plugins
        .iter()
        .find(|spec| spec.name == "headless-entry")
        .expect("the entry slot is in the document");
    assert_eq!(
        entry.config.get("app").and_then(|app| app.get("argv")),
        Some(&serde_json::json!(app)),
        "the app argv snapshot is baked into the entry slot config"
    );
    // The multi-thread runtime is the dougong fail-closed contract's
    // sanctioned host shape: kernel fibers must not run on a
    // current-thread runtime's only thread (the runtime_starvation
    // refusal fires there by design).
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .expect("test runtime");
    runtime.block_on(async {
        let mut live = boot(
            &invocation(&app),
            home.path(),
            &fr_config::EnvSnapshot::neutral(),
        )
        .await
        .expect("the composition boots");
        let invoker = live
            .ctx
            .require::<Invoker>("headless-startup")
            .expect("the entry service resolves");
        let reply = invoker
            .call(3, b"{}".to_vec())
            .await
            .expect("the facts read back");
        let facts: Value = serde_json::from_slice(&reply).expect("json facts");
        assert_eq!(
            facts,
            serde_json::json!({ "app": { "argv": app } }),
            "the relayed snapshot reads back verbatim (the argv snapshot only: the \
             model selection is no longer baked into the entry facts — it lives \
             on the agent-default-model row every entry reads through that service)"
        );
        // The whenIdle contract before disposal (the 退出守望 lane): the
        // argv snapshot doubles as the runner's task, and an in-flight
        // CREATE at retire time parks the realm spawn's child settle
        // behind the teardown join — the run must converge first, exactly
        // as the production serve loop awaits the exit request (the
        // 2026-11-06 18e realm-spawn finding).
        let exit = tokio::time::timeout(std::time::Duration::from_secs(30), live.exit.recv())
            .await
            .expect("the run converges within the grace bound")
            .expect("the exit lane stays open");
        assert_eq!(
            exit, 1,
            "the in-process run fails closed without a provider key"
        );
        let code = shutdown_tree(&mut live, 0).await;
        assert_eq!(code, 0);
    });
}

/// 18a scenario: a boot-time fatal error (unparsable `FR_PERMISSION_MODE`
/// declines the fr-sandbox activation) prints the stderr summary, saves
/// the full report under `$FR_HOME/logs/` with the verbatim warning
/// header, and exits 1.
#[test]
fn startup_failure_writes_diagnostic_log() {
    let _gate = home_gate();
    require_artifacts();
    let home = TempHome::new("diag");
    let output = Command::new(env!("CARGO_BIN_EXE_fr"))
        .arg("headless")
        .env("FR_HOME", home.path())
        .env("FR_PERMISSION_MODE", "not-a-mode")
        .output()
        .expect("the fr binary runs");
    assert_eq!(output.status.code(), Some(1), "fatal boot exits 1");
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        stderr.contains("required slots failed") && stderr.contains("agent-loop"),
        "the stderr summary names the required failures: {stderr}"
    );
    assert!(
        stderr.contains("Full diagnostics:"),
        "the stderr names the saved report: {stderr}"
    );
    let logs = std::fs::read_dir(home.path().join("logs")).expect("logs dir exists");
    let names: Vec<String> = logs
        .filter_map(std::result::Result::ok)
        .map(|entry| entry.file_name().to_string_lossy().into_owned())
        .collect();
    assert_eq!(names.len(), 1, "one startup report saved: {names:?}");
    assert!(names[0].starts_with("startup-"), "report named {names:?}");
    let body =
        std::fs::read_to_string(home.path().join("logs").join(&names[0])).expect("report readable");
    assert!(
        body.starts_with(WARNING_HEADER),
        "the report carries the verbatim warning header"
    );
}

/// Records the observer calls of one boot.
#[derive(Default)]
struct FinishCounter(AtomicUsize);

impl fr::boot_progress::BootProgress for FinishCounter {
    fn report(&self, _snapshot: &fr::boot_progress::BootSnapshot) {}

    fn finish(&self) {
        self.0.fetch_add(1, Ordering::SeqCst);
    }
}

/// A boot cancelled mid-join — the shape `race_boot` gives a Ctrl-C: the
/// boot future is dropped when the signal wins — must still `finish` its
/// observer exactly once, or the TUI's status line outlives the process
/// on the user's terminal (the 2026-12-27 review).
#[test]
fn a_signal_cancelled_boot_finishes_its_observer_once() {
    let _gate = home_gate();
    require_artifacts();
    let home = TempHome::new("cancel");
    let counter = Arc::new(FinishCounter::default());
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .expect("test runtime");
    runtime.block_on(async {
        let invocation = invocation(&[]);
        let environment = fr_config::EnvSnapshot::neutral();
        {
            let boot = fr::assembly::boot_observed(
                &invocation,
                home.path(),
                &environment,
                Some(Arc::clone(&counter) as fr::boot_progress::BootProgressHandle),
            );
            tokio::pin!(boot);
            tokio::select! {
                biased;
                output = &mut boot => panic!("the headless boot finished before the cancellation: {output:?}"),
                () = tokio::time::sleep(Duration::from_millis(50)) => {}
            }
            // Leaving the block drops the pinned future — exactly what
            // `race_any`'s select does to the losing boot branch; the
            // half-built tree drops with it.
        }
        // Plugin worker threads may still be winding down under the temp
        // home, so let them settle before the home goes away.
        tokio::time::sleep(Duration::from_millis(300)).await;
    });
    assert_eq!(
        counter.0.load(Ordering::SeqCst),
        1,
        "the cancelled boot finished its observer exactly once"
    );
}

/// A boot that fails closed before the join (a required row dropped from
/// the composition by a patch) still `finish`es its observer exactly
/// once: the guard covers the stage failures the join's runner never
/// reaches.
#[test]
fn a_pre_join_fatal_boot_finishes_its_observer_once() {
    let _gate = home_gate();
    require_artifacts();
    let home = TempHome::new("fatal");
    let patch = home.path().join("overlay.yml");
    std::fs::write(&patch, "- id: agent-loop\n  disabled: true\n").expect("overlay patch written");
    let counter = Arc::new(FinishCounter::default());
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .expect("test runtime");
    let outcome = runtime.block_on(fr::assembly::boot_observed(
        &BootInvocation::new("headless", None, vec![patch]),
        home.path(),
        &fr_config::EnvSnapshot::neutral(),
        Some(Arc::clone(&counter) as fr::boot_progress::BootProgressHandle),
    ));
    let error = outcome.expect_err("a composition without agent-loop fails the boot");
    assert!(
        error.summary.contains("agent-loop") && !error.summary.contains("slot did not activate"),
        "the fatal is the pre-join required-row check, not a join-time activation failure: {}",
        error.summary
    );
    assert_eq!(
        counter.0.load(Ordering::SeqCst),
        1,
        "the fatal boot finished its observer exactly once"
    );
}

/// 18a scenario: SIGINT maps to exit 130, SIGTERM maps to exit 0, and the
/// host broadcasts (retires the whole tree) before the mapped exit.
#[test]
fn signals_map_to_dsh_exit_codes() {
    let _gate = home_gate();
    assert_signal_exit("SIGTERM", 0);
    assert_signal_exit("SIGINT", 130);
}

/// Boots the real `fr` binary as a child, signals it, and asserts the
/// mapped exit code (signals own teardown throughout the startup window,
/// so the delivery phase does not change the code).
fn assert_signal_exit(signal: &str, expected: i32) {
    require_artifacts();
    // The runner drives a live generation against a dripping SSE hold
    // (the stream stays open), so the child serves until the signal: the
    // operator override lands inside the serve window deterministically
    // (a self-exiting usage-error run would finish before any signal).
    let hold = std::net::TcpListener::bind("127.0.0.1:0").expect("the hold binds");
    let hold_port = hold.local_addr().expect("hold addr").port();
    let _hold_thread = std::thread::spawn(move || {
        // The auxiliary title request errors so it never consumes the one
        // dripping connection (the default assembly carries the title
        // face; the main request must be the one that holds).
        loop {
            let Ok((mut stream, _)) = hold.accept() else {
                return;
            };
            let request = common::read_http_request(&mut stream);
            if common::is_title_request(&request) {
                common::answer_title_rejection(&mut stream);
                continue;
            }
            if common::is_model_listing_request(&request) {
                common::answer_model_listing(&mut stream);
                continue;
            }
            let head = "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nConnection: close\r\n\r\n: ping\n\n";
            let _ = stream.write_all(head.as_bytes());
            loop {
                std::thread::sleep(Duration::from_millis(50));
                if stream.write_all(b": ping\n\n").is_err() {
                    return;
                }
            }
        }
    });
    let home = TempHome::new("signals");
    let mut child = Command::new(env!("CARGO_BIN_EXE_fr"))
        .arg("headless")
        .arg("--json")
        .arg("say hi")
        .env("FR_HOME", home.path())
        .env("DEEPSEEK_API_KEY", "test-key")
        .env("DEEPSEEK_BASE_URL", format!("http://127.0.0.1:{hold_port}"))
        .spawn()
        .expect("the fr binary spawns");
    // The serve window: the boot settles and the generation holds on the
    // dripping stream; the signal lands inside it.
    std::thread::sleep(Duration::from_millis(1500));
    let delivery = Command::new("kill")
        .arg("-s")
        .arg(signal)
        .arg(child.id().to_string())
        .status()
        .expect("kill runs");
    assert!(delivery.success(), "kill {signal} delivered");
    let status = child.wait().expect("child exits after the signal");
    assert_eq!(
        status.code(),
        Some(expected),
        "{signal} must map to exit {expected}"
    );
}

/// Waits until the presets listener has seeded `permission/preset` into
/// the session's log (the pump-relay wait shared by the event and relay
/// scenarios).
async fn wait_for_preset_seed(persistence: &Invoker, session: &str) {
    wait_for_events(persistence, session, &["permission/preset"]).await;
}

/// Waits until the durable session log carries every wanted event type. The
/// pump relay and the per-listener seeding settle asynchronously, so a
/// single-type wait can resolve before the other listeners have appended
/// (the 2026-11-14 36h `event_pump` load finding): the wait condition must be
/// the full asserted set.
async fn wait_for_events(persistence: &Invoker, session: &str, wanted: &[&str]) {
    let mut seen = String::new();
    let wait = tokio::time::timeout(Duration::from_secs(5), async {
        loop {
            let request = serde_json::json!({ "id": session })
                .to_string()
                .into_bytes();
            let Ok(reply) = persistence.call(9, request).await else {
                tokio::time::sleep(Duration::from_millis(20)).await;
                continue;
            };
            let Ok(log) = serde_json::from_slice::<Value>(&reply) else {
                tokio::time::sleep(Duration::from_millis(20)).await;
                continue;
            };
            seen = log.to_string();
            if wanted.iter().all(|event| seen.contains(event)) {
                break;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await;
    assert!(
        wait.is_ok(),
        "the pump relay must reach every listener within the bound: {wanted:?} (log: {seen})"
    );
}

/// 18a scenario: a published event reaches a subscribed dylib plugin's
/// `on_event` verbatim. The real emitter→listener pair: the host pump
/// relays the fr-session outbound lane onto the kernel bus
/// (`session/created`, payload `{"sessionId"}`) and the
/// fr-permission-presets dylib listens `session/created`, seeding the
/// initial preset into the durable session log — observable through the
/// session read face.
#[test]
fn event_pump_delivers_listened_events() {
    let _gate = home_gate();
    require_artifacts();
    let home = TempHome::new("pump");
    // The multi-thread runtime is the dougong fail-closed contract's
    // sanctioned host shape: kernel fibers must not run on a
    // current-thread runtime's only thread (the runtime_starvation
    // refusal fires there by design).
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .expect("test runtime");
    runtime.block_on(async {
        let mut live = boot(
            &invocation(&[]),
            home.path(),
            &fr_config::EnvSnapshot::neutral(),
        )
        .await
        .expect("the composition boots (pump included)");
        let persistence = live
            .ctx
            .require::<Invoker>("session-persistence")
            .expect("the session service resolves");
        let created = persistence
            .call(2, b"{}".to_vec())
            .await
            .expect("session create");
        let created: Value = serde_json::from_slice(&created).expect("json create reply");
        let session = created
            .get("sessionId")
            .and_then(Value::as_str)
            .expect("create replies with the session id")
            .to_owned();
        let persistence = live
            .ctx
            .require::<Invoker>("session-persistence")
            .expect("the session service resolves");
        wait_for_events(
            &persistence,
            &session,
            &["permission/preset", "sandbox/mode", "approval/policy"],
        )
        .await;
        let reply = persistence
            .call(
                9,
                serde_json::json!({ "id": session })
                    .to_string()
                    .into_bytes(),
            )
            .await
            .expect("final read");
        let log: Value = serde_json::from_slice(&reply).expect("json log");
        let events = log
            .get("events")
            .and_then(Value::as_array)
            .expect("the log carries events");
        let types: Vec<&str> = events
            .iter()
            .filter_map(|event| event.get("type").and_then(Value::as_str))
            .collect();
        assert!(
            types.contains(&"permission/preset"),
            "seeded events present: {types:?}"
        );
        assert!(
            types.contains(&"sandbox/mode"),
            "sandbox/mode seeded: {types:?}"
        );
        assert!(
            types.contains(&"approval/policy"),
            "approval/policy seeded: {types:?}"
        );
        let code = shutdown_tree(&mut live, 0).await;
        assert_eq!(code, 0);
    });
}

/// Decision-51 split scenario over real artifacts: the projections relay
/// activation serves `session-projections`, a fold-unit registration
/// relays a stored session's log to the registrant's fold endpoint under
/// the runtime grant, and the persistence artifact refuses the retired
/// 1000+ band (the registry no longer rides fr-session's export table).
#[test]
fn projections_relay_resolves_over_real_dylibs() {
    let _gate = home_gate();
    require_artifacts();
    let home = TempHome::new("projections");
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .expect("test runtime");
    runtime.block_on(async {
        let mut live = boot(
            &invocation(&[]),
            home.path(),
            &fr_config::EnvSnapshot::neutral(),
        )
        .await
        .expect("the composition boots");
        let persistence = live
            .ctx
            .require::<Invoker>("session-persistence")
            .expect("the session service resolves");
        let created = persistence
            .call(2, b"{}".to_vec())
            .await
            .expect("session create");
        let created: Value = serde_json::from_slice(&created).expect("json create reply");
        let session = created
            .get("sessionId")
            .and_then(Value::as_str)
            .expect("create replies with the session id")
            .to_owned();
        // The presets listener seeds the durable permission/preset events
        // the fold will fold (the pump-relay wait, as in the pump test).
        wait_for_preset_seed(&persistence, &session).await;
        // The relay's cold read rides the persisted face (the published
        // file), so the batched writes must be flushed to a generation
        // file before the relay can see the session.
        persistence
            .call(
                4,
                serde_json::json!({ "id": session })
                    .to_string()
                    .into_bytes(),
            )
            .await
            .expect("session flush");

        // The relay registration: the fold endpoint constants pin the
        // presets service face (fr-permission-presets PROJECTION_KEY/
        // PROJECTION_STATE_VERSION, fr-wire permission_presets::METHOD_FOLD).
        let projections = live
            .ctx
            .require::<Invoker>("session-projections")
            .expect("the projections relay resolves from its own artifact");
        // The owner plugin already registered `permissions` (stateVersion 2
        // with its fold AND view endpoints); re-registering it here would
        // either duplicate or contradict that declaration, so this probe
        // only reads the live unit through the relay. The registration
        // document below is the one the retired-band assertion reuses.
        let registration = serde_json::json!({
            "key": "permissions",
            "stateVersion": 2,
            "fold": { "service": "permission-presets", "method": 2 },
        });

        let reply = projections
            .call(
                1001,
                serde_json::json!({ "id": session, "key": "permissions" })
                    .to_string()
                    .into_bytes(),
            )
            .await
            .expect("state-of relay");
        let state: Value = serde_json::from_slice(&reply).expect("json state reply");
        let state = state
            .get("state")
            .expect("the fold relay answered with a state (the grant reached the new activation)");
        assert!(
            state.to_string().contains("workspace-write") || state.to_string().contains("preset"),
            "the presets fold state came through the relay: {state}"
        );

        // The agent-loop fold route rides the pure session-folds
        // activation (registration + grant over real artifacts): a
        // state-of for turnBoundary reaches the fold endpoint without
        // touching the stateful agent activation's lifecycle lock.
        let reply = projections
            .call(
                1001,
                serde_json::json!({ "id": session, "key": "turnBoundary" })
                    .to_string()
                    .into_bytes(),
            )
            .await
            .expect("turnBoundary state-of relay");
        let boundary: Value = serde_json::from_slice(&reply).expect("json boundary reply");
        let boundary = boundary
            .get("state")
            .expect("turnBoundary fold answered through the pure folds activation");
        assert!(
            boundary.get("openTurnStartSeq").is_some(),
            "the turnBoundary fold state came through session-folds: {boundary}"
        );
        live.ctx
            .require::<Invoker>("session-folds")
            .expect("the pure session-folds activation resolves");

        // The retired band: the persistence artifact no longer serves the
        // 1000+ projections selectors.
        let error = persistence
            .call(1000, registration.to_string().into_bytes())
            .await
            .expect_err("the retired band refuses");
        assert!(
            error
                .message
                .contains("unknown session-persistence method 1000"),
            "the persistence artifact refuses the projections selector: {}",
            error.message
        );
        let code = shutdown_tree(&mut live, 0).await;
        assert_eq!(code, 0);
    });
}

/// The required-id audit: a failed required row (agent-loop) fails the
/// boot with its name in the diagnostic, while a non-required row only
/// warns and the boot continues far enough to report (PRD 6.3).
#[test]
fn required_slot_failure_fails_startup_while_non_required_warns() {
    let _gate = home_gate();
    require_artifacts();
    let home = TempHome::new("required-id");
    let patch = home.path().join("overlay.yml");
    std::fs::write(
        &patch,
        "- id: agent-loop\n  disabled: true\n- id: subagent\n  config:\n    provider: 7\n",
    )
    .expect("overlay patch written");
    let output = Command::new(env!("CARGO_BIN_EXE_fr"))
        .args([
            "--profile",
            "headless",
            "--patch",
            patch.to_str().expect("patch path"),
        ])
        .env("FR_HOME", home.path())
        .output()
        .expect("the fr binary runs");
    assert_eq!(output.status.code(), Some(1), "a required failure exits 1");
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        stderr.contains("agent-loop"),
        "the required failure names agent-loop: {stderr}"
    );
    assert!(
        stderr.contains("non-required"),
        "the invalid subagent row only warns: {stderr}"
    );
}

/// The missing-inject policy: a non-required plugin whose inject never
/// commits stays pending (tolerated); the same shape on a required plugin
/// is fatal (PRD 6.3).
#[test]
fn missing_inject_pends_non_required_and_fails_required() {
    let _gate = home_gate();
    require_artifacts();
    let tolerated_home = TempHome::new("pending-inject");
    // The multi-thread runtime is the dougong fail-closed contract's
    // sanctioned host shape: kernel fibers must not run on a
    // current-thread runtime's only thread (the runtime_starvation
    // refusal fires there by design).
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .expect("test runtime");

    // Disabling the token-meter provider parks the non-required
    // compaction plugin; the boot must tolerate it.
    let tolerated = tolerated_home.path().join("no-token-meter.yml");
    // The manifest rows are appended after the patch layers, so a direct
    // id override cannot reach them; a disabled insert naming the same
    // plugin suppresses the manifest row (the name-dedup arm).
    std::fs::write(
        &tolerated,
        "- insert:\n    - id: token-meter-off\n      name: fr-token-meter\n      disabled: true\n",
    )
    .expect("overlay written");
    runtime.block_on(async {
        let invocation = BootInvocation::new("headless", None, vec![tolerated.clone()]);
        let mut live = boot(
            &invocation,
            tolerated_home.path(),
            &fr_config::EnvSnapshot::neutral(),
        )
        .await
        .expect("a non-required parked slot is tolerated");
        assert_eq!(
            live.reconciler.lock().await.live()["compaction"]
                .handle
                .state(),
            dougong::FiberState::Pending,
            "the compaction slot stays parked"
        );
        let code = shutdown_tree(&mut live, 0).await;
        assert_eq!(code, 0, "the tolerated tree shuts down cleanly");
    });

    // Disabling the tools provider parks the required agent-loop; the
    // boot must fail and name it. A fresh home isolates the persisted
    // session vocabulary from the first boot.
    let fatal_home = TempHome::new("pending-inject-fatal");
    let fatal = fatal_home.path().join("no-tools.yml");
    std::fs::write(&fatal, "- id: tools\n  disabled: true\n").expect("overlay written");
    runtime.block_on(async {
        let invocation = BootInvocation::new("headless", None, vec![fatal.clone()]);
        let error = boot(
            &invocation,
            fatal_home.path(),
            &fr_config::EnvSnapshot::neutral(),
        )
        .await
        .expect_err("a required parked slot is fatal");
        assert!(
            error.summary.contains("agent-loop"),
            "the failure names agent-loop: {}",
            error.summary
        );
    });
}

/// Repeated convergence is idempotent: the second apply of the same
/// document reports only unchanged slots (PRD 6.2 / REQ-FR-CONFIG-10).
#[test]
fn repeated_convergence_reports_only_unchanged() {
    let _gate = home_gate();
    require_artifacts();
    let home = TempHome::new("unchanged");
    let ctx = EvalContext::process(true);
    let stage = compile_stage(
        &invocation(&[]),
        home.path(),
        &ctx,
        &fr_config::EnvSnapshot::neutral(),
    )
    .expect("the composition compiles");
    // The multi-thread runtime is the dougong fail-closed contract's
    // sanctioned host shape: kernel fibers must not run on a
    // current-thread runtime's only thread (the runtime_starvation
    // refusal fires there by design).
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .expect("test runtime");
    runtime.block_on(async {
        let kernel_ctx = dougong::Context::new();
        let mut reconciler =
            dougong_loader::Reconciler::new(std::collections::HashMap::new(), None);
        reconciler.replace(stage.config);
        let first = reconciler.apply(&kernel_ctx).await;
        assert!(first.failures.is_empty(), "{:?}", first.failures);
        assert!(!first.inserted.is_empty(), "the first pass inserts");
        let second = reconciler.apply(&kernel_ctx).await;
        assert!(
            second.inserted.is_empty()
                && second.updated.is_empty()
                && second.retired.is_empty()
                && second.failures.is_empty(),
            "the second pass changes nothing: {second:?}"
        );
        assert_eq!(
            second.unchanged.len(),
            first.inserted.len(),
            "every live slot reports unchanged"
        );
        retire_before_drop(&mut reconciler, &kernel_ctx).await;
    });
}

/// Resolves one first-party cdylib artifact from the search dirs.
fn artifact_path(name: &str) -> PathBuf {
    let file = format!("lib{}.so", name.replace('-', "_"));
    let found = artifact_dirs()
        .iter()
        .map(|dir| dir.join(&file))
        .find(|path| path.exists());
    assert!(
        found.is_some(),
        "the artifact {file} is missing; run `cargo build --workspace` before `cargo test`"
    );
    // The assertion above pins presence; this lookup cannot fail.
    found.expect("artifact presence asserted above")
}

/// The dylib image residency face (REQ-FR-CONFIG-8 / dougong R1): code
/// images are process-lifetime, teardown-only — retiring a slot never
/// unmaps its image, so an artifact swapped at the same path is ignored
/// until a process restart. The re-inserted probe slot must keep serving
/// the resident v1 image (fr-net), not the overwritten bytes (fr-attachment).
#[test]
fn dylib_images_are_never_unloaded() {
    let _gate = home_gate();
    require_artifacts();
    let home = TempHome::new("image-residency");
    let net = artifact_path("fr-net");
    let attachment = artifact_path("fr-attachment");
    let probe_dir = Scratch::new("fr-image-residency-");
    let probe = probe_dir.join("libprobe.so");
    std::fs::copy(&net, &probe).expect("probe v1 copied");
    // The probe enters through the third-party literal-path row face
    // (REQ-FR-CONFIG-2): an absolute path name resolves as a dylib source.
    let overlay = home.path().join("probe-row.yml");
    std::fs::write(
        &overlay,
        format!(
            "- insert:\n    - id: probe\n      name: {}\n",
            probe.display()
        ),
    )
    .expect("overlay written");
    let ctx = EvalContext::process(true);
    let mut probe_invocation = BootInvocation::new("headless", None, vec![overlay]);
    probe_invocation.set_app_argv(Vec::new());
    let stage = compile_stage(
        &probe_invocation,
        home.path(),
        &ctx,
        &fr_config::EnvSnapshot::neutral(),
    )
    .expect("the composition compiles");
    // The multi-thread runtime is the dougong fail-closed contract's
    // sanctioned host shape: kernel fibers must not run on a
    // current-thread runtime's only thread (the runtime_starvation
    // refusal fires there by design).
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .expect("test runtime");
    runtime.block_on(async {
        let kernel_ctx = dougong::Context::new();
        let mut reconciler =
            dougong_loader::Reconciler::new(std::collections::HashMap::new(), None);
        reconciler.replace(stage.config.clone());
        let first = reconciler.apply(&kernel_ctx).await;
        assert!(first.failures.is_empty(), "{:?}", first.failures);
        assert!(
            first.inserted.contains(&"probe".to_owned()),
            "the probe row inserts: {:?}",
            first.inserted
        );
        assert_eq!(
            reconciler.live()["probe"].plugin.name(),
            "fr-net",
            "the probe serves the v1 image"
        );
        // Swap the artifact bytes at the same path (a version upgrade on
        // disk), retire the row, then re-insert it. The swap goes through a
        // fresh inode (stage + rename): rewriting a mapped image in place
        // poisons it (lazy faults read the new bytes), which would test
        // glibc's mapped-file hazards instead of the residency face.
        let staged = probe_dir.join("libprobe-staged.so");
        std::fs::copy(&attachment, &staged).expect("probe v2 staged");
        std::fs::rename(&staged, &probe).expect("probe v2 swapped");
        let without = dougong_loader::Config {
            plugins: stage
                .config
                .plugins
                .iter()
                .filter(|spec| spec.name != "probe")
                .cloned()
                .collect(),
        };
        reconciler.replace(without);
        let second = reconciler.apply(&kernel_ctx).await;
        assert_eq!(
            second.retired,
            vec!["probe".to_owned()],
            "dropping the row retires it: {:?}",
            second.retired
        );
        reconciler.replace(stage.config.clone());
        let third = reconciler.apply(&kernel_ctx).await;
        assert!(third.failures.is_empty(), "{:?}", third.failures);
        assert!(
            third.inserted.contains(&"probe".to_owned()),
            "the row re-inserts: {:?}",
            third.inserted
        );
        assert_eq!(
            reconciler.live()["probe"].plugin.name(),
            "fr-net",
            "the re-inserted slot still serves the resident v1 image; \
             the swapped bytes need a process restart"
        );
        retire_before_drop(&mut reconciler, &kernel_ctx).await;
    });
}

/// The isolate-scope change face (REQ-FR-CONFIG-2): changing a row's
/// isolate column retires and re-inserts exactly that row while every
/// other row reports unchanged.
#[test]
fn isolate_change_retires_and_reinserts() {
    let _gate = home_gate();
    require_artifacts();
    let home = TempHome::new("isolate-swap");
    let ctx = EvalContext::process(true);
    let stage = compile_stage(
        &invocation(&[]),
        home.path(),
        &ctx,
        &fr_config::EnvSnapshot::neutral(),
    )
    .expect("the composition compiles");
    let total = stage.config.plugins.len();
    let mut changed = stage.config.clone();
    for spec in &mut changed.plugins {
        if spec.name == "net" {
            spec.isolate = Some("probe-scope".to_owned());
        }
    }
    assert!(
        changed.plugins.iter().any(|spec| spec.isolate.is_some()),
        "the net row exists in the composition"
    );
    // The multi-thread runtime is the dougong fail-closed contract's
    // sanctioned host shape: kernel fibers must not run on a
    // current-thread runtime's only thread (the runtime_starvation
    // refusal fires there by design).
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .expect("test runtime");
    runtime.block_on(async {
        let kernel_ctx = dougong::Context::new();
        let mut reconciler =
            dougong_loader::Reconciler::new(std::collections::HashMap::new(), None);
        reconciler.replace(stage.config);
        let first = reconciler.apply(&kernel_ctx).await;
        assert!(first.failures.is_empty(), "{:?}", first.failures);
        reconciler.replace(changed);
        let second = reconciler.apply(&kernel_ctx).await;
        assert!(second.failures.is_empty(), "{:?}", second.failures);
        assert!(
            second.inserted.contains(&"net".to_owned()),
            "the isolate-changed row re-inserts: {:?}",
            second.inserted
        );
        assert_eq!(
            second.unchanged.len(),
            total - 1,
            "every other row is untouched: {second:?}"
        );
        assert!(
            second.updated.is_empty() && second.retired.is_empty(),
            "no other transition fires: {second:?}"
        );
        assert_eq!(
            reconciler.live()["net"].isolate.as_deref(),
            Some("probe-scope"),
            "the re-inserted slot runs in its new scope"
        );
        retire_before_drop(&mut reconciler, &kernel_ctx).await;
    });
}
