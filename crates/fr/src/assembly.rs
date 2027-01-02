//! The host boot assembly face (装配器).
//!
//! One boot chain: fr-config `load_stack` (the same resolution path as the
//! dump arms — PRD 6.1 layer order, evaluated parse) → compose → manifest
//! merge → entry-facts injection → `compile_to_loader_doc` (fail-closed
//! per-slot exclusion; the entry row unresolvable is fatal, the reserved
//! rows and the four future crates are pending-slice warnings) → dougong
//! loader `Reconciler` over real cdylib artifacts → bounded join of the
//! whole tree → boot-window facts relay → event pump + signal serve.
//!
//! Fatal boot errors flow to the startup diagnostics face
//! (`crate::diagnostics::report`) and exit 1 (headless spec decision line;
//! dsh `bin.ts:43-47` + `startup-diagnostics.ts` twin).

use std::collections::HashMap;
use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use dougong::{Context, FiberState, Invoker, LoggerHandle};
use dougong_loader::{Config, Live, Reconciler};
use fr_config::{
    EntryKind, EvalContext, FlatRow, PathResolver, StackRequest, compile_to_loader_doc, compose,
    load_stack, schema_lookup,
};
use serde_json::{Value, json};

use crate::boot_progress::{BootProgressHandle, BootSlot, BootSnapshot, FinishOnDrop};
use crate::diagnostics::BootFatal;
use crate::exit_watcher;
use crate::manifest;
use crate::pump;
use crate::reconcile_bridge;
use crate::signals;

/// One parsed boot invocation (the fr shape of dsh's profile boot).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BootInvocation {
    /// The selected profile name.
    profile: String,
    /// Factory template replacing the profile before loading (dsh
    /// `--from-default-profile`).
    from_default_profile: Option<String>,
    /// Required `--patch` overlay files.
    patches: Vec<PathBuf>,
    /// The app argv snapshot (everything the launcher did not own).
    app_argv: Vec<String>,
}

impl BootInvocation {
    /// Builds an invocation from the launcher's parse result; the app argv
    /// starts empty and the launcher appends the verbatim rest.
    #[must_use]
    pub fn new(
        profile: impl Into<String>,
        from_default_profile: Option<String>,
        patches: Vec<PathBuf>,
    ) -> Self {
        Self {
            profile: profile.into(),
            from_default_profile,
            patches,
            app_argv: Vec::new(),
        }
    }

    /// The verbatim app argv snapshot.
    #[must_use]
    pub fn app_argv(&self) -> &[String] {
        &self.app_argv
    }

    /// Records the app argv (the launcher's shorthand expansion result).
    pub fn set_app_argv(&mut self, argv: Vec<String>) {
        self.app_argv = argv;
    }

    /// The selected profile name.
    #[must_use]
    pub fn profile(&self) -> &str {
        &self.profile
    }

    /// The selected overlay patches.
    #[must_use]
    pub fn patches(&self) -> &[PathBuf] {
        &self.patches
    }

    /// The factory template replacement (dsh `--from-default-profile`).
    #[must_use]
    pub fn from_default_profile(&self) -> Option<&str> {
        self.from_default_profile.as_deref()
    }
}

/// The profile facts the launcher publishes to every plugin process.
///
/// `fr-settings`, `fr-plugin-inventory` and the Agent-preset registry read
/// `FR_PROFILE`/`FR_PROFILE_DIR` from the process environment. The launcher
/// owns the profile (the shell environment face cannot know it), so boot
/// materializes both after the layered `.env` load and before the runtime
/// (the single-threaded point where `set_var` is sound).
#[must_use]
pub fn profile_environment(profile: &str, home: &Path) -> [(&'static str, String); 2] {
    [
        ("FR_PROFILE", profile.to_owned()),
        (
            "FR_PROFILE_DIR",
            home.join("profiles").join(profile).display().to_string(),
        ),
    ]
}

/// The boot deadline: the longest the tree join may take before the boot
/// names the parked slots and fails closed. Local activations are
/// millisecond-scale; the bound only bites a genuinely broken composition.
/// The boot convergence failsafe. The wait is event-driven (`wait_active`
/// returns the moment each fiber settles), so the bound only arms against
/// a genuinely stuck boot; concurrent boots (multi-thread fibers, parallel
/// test processes) need headroom over the sequential-era 5s.
const BOOT_JOIN_BOUND: Duration = Duration::from_secs(30);

/// The bounded shutdown grace (dsh `PROCESS_SHUTDOWN_TIMEOUT_MS` twin).
const SHUTDOWN_GRACE: Duration = Duration::from_secs(5);

/// One compiled document stage: the typed loader config plus the per-row
/// compile failures (the reserved rows and the four future crates).
#[derive(Debug)]
pub struct CompileStage {
    /// The typed loader document.
    pub config: Config,
    /// Per-row compile failures (reserved rows and boots fail closed on the
    /// entry row; the pending-slice warnings surface on stderr).
    pub failures: Vec<fr_config::CompileFailure>,
    /// The number of slots that resolved into the document.
    pub slot_count: usize,
    /// The entry kind the profile selected (Q1A).
    pub entry: EntryKind,
    /// Composition warnings surfaced on the boot path: an unmatched or
    /// name-mismatched override (a typo'd `id`) warns and skips, exactly as
    /// the dump path reports. Exposed so the boot surface can be verified
    /// without capturing stderr.
    pub compose_warnings: Vec<String>,
}

/// The headless entry row id (the entry-facts injection target).
const HEADLESS_ENTRY_ROW_ID: &str = "headless-entry";

/// The TUI entry row id (the entry-facts injection target).
const TUI_ENTRY_ROW_ID: &str = "tui-entry";

/// The ACP entry row id (the entry-facts injection target).
const ACP_ENTRY_ROW_ID: &str = "acp-entry";

/// The SDK entry row id (the entry-facts injection target).
const SDK_ENTRY_ROW_ID: &str = "sdk-entry";

/// The web entry row id inside the built-in web bundle (appendix v3 §9.1).
const WEB_ENTRY_ROW_ID: &str = "web-entry";

/// The entry row id of one entry kind.
pub(crate) const fn entry_row_id(kind: EntryKind) -> &'static str {
    match kind {
        EntryKind::Headless => HEADLESS_ENTRY_ROW_ID,
        EntryKind::Tui => TUI_ENTRY_ROW_ID,
        EntryKind::Acp => ACP_ENTRY_ROW_ID,
        EntryKind::Sdk | EntryKind::SdkPreset => SDK_ENTRY_ROW_ID,
        EntryKind::Web => WEB_ENTRY_ROW_ID,
    }
}

/// The entry plugin artifact name of one entry kind.
const fn entry_plugin_name(kind: EntryKind) -> &'static str {
    match kind {
        EntryKind::Headless => "fr-headless",
        EntryKind::Tui => "fr-tui",
        EntryKind::Acp => "fr-acp",
        EntryKind::Sdk | EntryKind::SdkPreset => "fr-sdk",
        EntryKind::Web => "fr-web",
    }
}

/// The entry service name the host relays facts through.
const fn entry_service_name(kind: EntryKind) -> &'static str {
    match kind {
        EntryKind::Headless => "headless-startup",
        EntryKind::Tui => "tui-startup",
        EntryKind::Acp => "acp-startup",
        EntryKind::Sdk | EntryKind::SdkPreset => "sdk-startup",
        EntryKind::Web => "web-startup",
    }
}

/// Whether one row id belongs to the bootstrap-required set (agent-loop
/// plus the current entry plugin). Every other row is tolerated: an
/// activation failure warns, a pending fiber stays pending.
pub(crate) fn is_required_row(kind: EntryKind, id: &str) -> bool {
    if id == "agent-loop" || id == entry_row_id(kind) {
        return true;
    }
    kind == EntryKind::Web && matches!(id, "web-api" | "web-gateway" | "web-answerer")
}

/// The startup warning sink: one stderr line per tolerated slot failure
/// (the non-required arm of the required-id audit).
pub(crate) fn warn_startup(message: &str) {
    let _ = writeln!(std::io::stderr(), "{message}");
}

/// The launch-environment injection (the 36f ruling; the dsh
/// `launchEnvironmentOf` carrier): the frozen boot snapshot lands in the
/// credentials-local row's config, so the credential fallback chain reads
/// the layered environment without a service round trip.
fn inject_launch_environment(rows: &mut [FlatRow], environment: &fr_config::EnvSnapshot) {
    if let Some(row) = rows
        .iter_mut()
        .find(|row| row.name == "fr-credentials-local" && !row.disabled)
    {
        let layers = environment.layers();
        let mut config = row.config.as_object().cloned().unwrap_or_default();
        config.insert(
            "launch-environment".to_owned(),
            json!({
                "process": layers.process,
                "project": layers.project.unwrap_or_default(),
                "user": layers.user.unwrap_or_default(),
            }),
        );
        row.config = serde_json::Value::Object(config);
    }
}

/// Compiles the composition into the loader document: fr-config layer
/// stack → compose → manifest merge → entry-facts injection →
/// `compile_to_loader_doc` → typed loader config.
///
/// # Errors
///
/// Fatal fr-config errors (bad profile, unreadable patch files) and a
/// fatal entry row (unresolved artifact or the row dropped from the
/// composition) return [`BootFatal`]; the reserved rows and the four
/// future crates surface as per-row compile failures on the stage.
///
/// # Panics
///
/// Panics only if `serde_json` cannot serialize a bundle name (never for
/// string slices).
pub fn compile_stage(
    invocation: &BootInvocation,
    home: &std::path::Path,
    ctx: &EvalContext,
    environment: &fr_config::EnvSnapshot,
) -> Result<CompileStage, BootFatal> {
    let fatal = |summary: String| BootFatal {
        detail: summary.clone(),
        summary,
    };
    let entry = EntryKind::for_profile(invocation.profile());
    let outcome = load_stack(
        "fr",
        home,
        StackRequest {
            entry,
            profile: Some(invocation.profile()),
            overlays: invocation.patches(),
            from_default_profile: invocation.from_default_profile(),
        },
        &|message| warn_startup(message),
        ctx,
    )
    .map_err(|error| fatal(format!("fr: cannot assemble the profile: {error}")))?;
    for bundle in &outcome.skipped_bundles {
        warn_startup(&format!(
            "fr: skipping profile bundle {}: {}",
            serde_json::to_string(bundle.name.as_str())
                .expect("serde_json cannot fail to serialize a string"),
            bundle.reason
        ));
    }
    let composed = compose(&outcome.layers);
    // A typo'd override id (`- id: llm-primry`) otherwise falls through
    // silently and the boot keeps the unpatched defaults. The dump path
    // already collects these warnings; the boot path must surface them too.
    warn_composition(&composed.warnings);
    let mut rows = composed.rows;
    // Manifest merge: bundle/profile rows win; the manifest appends only
    // names the composition lacks (dependencies first, order-insensitive
    // beyond that — the kernel park-and-converges).
    let named: std::collections::HashSet<String> =
        rows.iter().map(|row| row.name.clone()).collect();
    for row in manifest::manifest_rows() {
        if !named.contains(row.name) {
            rows.push(FlatRow {
                id: row.id.to_owned(),
                name: row.name.to_owned(),
                config: row.config.clone(),
                disabled: false,
            });
        }
    }
    for row in manifest::reserved_rows() {
        rows.push(FlatRow {
            id: row.id.to_owned(),
            name: row.name.to_owned(),
            config: row.config.clone(),
            disabled: false,
        });
    }
    inject_launch_environment(&mut rows, environment);
    // Entry facts: bake the app argv snapshot into the entry row config
    // (headless spec decision line; the service relay is the reading rail —
    // dougong dylib activations receive no slot config). The model selection
    // is NOT baked here: it lives on the `agent-default-model` row and every
    // entry reads it through that service (the dsh `agentDefaultModel`).
    let entry_row = rows
        .iter()
        .find(|row| row.id == entry_row_id(entry) && !row.disabled)
        .ok_or_else(|| {
            fatal(format!(
                "fr: the {} entry row is missing from the composition",
                entry.bundle_name()
            ))
        })?;
    // The declared row config (validated against the plugin's schema by
    // the compile below) survives under `entryConfig` in the baked facts
    // document; headless ignores the key, TUI reads it for the
    // `show-reasoning` gate (the spec MUST "初值 = TUI 行 config 键
    // show-reasoning"), fr-acp/fr-sdk likewise (config.rs `row_section`).
    let declared = entry_row.config.clone();
    let declared = if declared.is_null() {
        json!({})
    } else {
        declared
    };
    let compiled = compile_to_loader_doc(
        &rows,
        &resolver(home)?,
        &manifest::is_first_party,
        &schema_lookup,
    );
    let compiled = match compiled {
        Ok(compiled) => compiled,
        Err(error) => {
            return Err(fatal(format!("fr: cannot compile the assembly: {error}")));
        }
    };
    for failure in &compiled.failures {
        // The entry row's own failure is fatal; every other unresolved row
        // is a pending-slice warning (decision 16: builtin never; fail-closed
        // per-slot exclusion otherwise).
        if failure.name == entry_plugin_name(entry) {
            return Err(fatal(format!(
                "fr: the {} entry plugin did not resolve: {}",
                entry.bundle_name(),
                failure.reason
            )));
        }
    }
    warn_pending(&compiled.failures);
    // Entry facts bake after compilation (see [`bake_entry_facts`]).
    let config = loader_config(&compiled.doc, entry, invocation, &declared).map_err(fatal)?;
    let slot_count = config.plugins.len();
    Ok(CompileStage {
        config,
        failures: compiled.failures,
        slot_count,
        entry,
        compose_warnings: composed.warnings,
    })
}

/// Warns one stderr line per composition warning (an unmatched or
/// name-mismatched override, the dump path's diagnostic on the boot path).
fn warn_composition(warnings: &[String]) {
    for warning in warnings {
        warn_startup(&format!("fr: {warning}"));
    }
}

/// Warns one stderr line per tolerated row failure (the pending-slice arm
/// of the required-id audit).
fn warn_pending(failures: &[fr_config::CompileFailure]) {
    for failure in failures {
        warn_startup(&format!(
            "fr: pending plugin row {}: {}",
            failure.name, failure.reason
        ));
    }
}

/// Bakes the entry facts into the compiled loader document and parses
/// the loader config.
///
/// The declared row config was schema-validated by the compile; the
/// host-owned facts document (argv snapshot, model selection, declared
/// config under `entryConfig`) replaces the entry slot's config
/// afterwards (headless spec decision line; the service relay is the
/// reading rail).
///
/// # Errors
///
/// Returns the bake or loader-parse refusal text.
fn loader_config(
    compiled_doc: &str,
    entry: EntryKind,
    invocation: &BootInvocation,
    declared: &serde_json::Value,
) -> Result<Config, String> {
    let facts = entry_facts(invocation, declared);
    let doc = bake_entry_facts(compiled_doc, entry_row_id(entry), &facts)
        .map_err(|error| format!("fr: cannot bake the entry facts: {error}"))?;
    Config::parse(&doc).map_err(|error| format!("fr: loader document rejected: {error}"))
}

/// The host-owned facts document the entry slot's config becomes: the argv
/// snapshot and the DECLARED row config preserved under `entryConfig` (the
/// key every entry shell reads its declared settings from; entries.md
/// "撤回-2").
fn entry_facts(invocation: &BootInvocation, declared: &serde_json::Value) -> serde_json::Value {
    json!({
        "app": { "argv": invocation.app_argv() },
        "entryConfig": declared,
    })
}

/// Bakes the entry facts document into the compiled loader document's
/// entry slot (the slot name is the row id).
///
/// # Errors
///
/// Returns the decode/encode failure or the missing-entry-slot refusal.
fn bake_entry_facts(
    doc: &str,
    entry_slot: &str,
    facts: &serde_json::Value,
) -> Result<String, String> {
    let mut document: serde_json::Value = serde_json::from_str(doc)
        .map_err(|error| format!("loader document decode failed: {error}"))?;
    let plugins = document
        .get_mut("plugins")
        .and_then(serde_json::Value::as_array_mut)
        .ok_or_else(|| "the loader document carries no plugins".to_owned())?;
    let slot = plugins
        .iter_mut()
        .find(|slot| slot.get("name").and_then(serde_json::Value::as_str) == Some(entry_slot))
        .ok_or_else(|| format!("the entry slot {entry_slot} is absent"))?;
    // Entry-facts bake (headless spec decision line): the host-owned facts
    // document (argv snapshot, model selection, the DECLARED row config under
    // `entryConfig`) replaces the entry slot's config wholesale. Entry shells
    // that read a declared key must therefore read it from
    // `config.entryConfig` — the top-level key is intentionally absent
    // (entries.md "撤回-2": the TUI show-reasoning gate read the top level and
    // always answered its default).
    slot["config"] = facts.clone();
    serde_json::to_string(&document)
        .map_err(|error| format!("loader document encode failed: {error}"))
}

/// The artifact search dirs: `FR_PLUGIN_PATH` entries first, then the
/// executable's directory and its parent (the installed `lib/` layout
/// resolves; a dev/test executable under cargo's `deps/` cache is skipped —
/// that cache holds rlib-semantic shadow `.so` copies without the plugin
/// exports, so the search lands on `target/debug` instead).
fn resolver(home: &std::path::Path) -> Result<PathResolver, BootFatal> {
    let _ = home;
    let dirs = search_dirs_from(
        std::env::var_os("FR_PLUGIN_PATH").as_deref(),
        std::env::current_exe().ok().as_deref(),
    );
    if dirs.is_empty() {
        return Err(BootFatal {
            summary: "fr: cannot locate plugin artifacts".to_owned(),
            detail:
                "fr: cannot locate plugin artifacts (no FR_PLUGIN_PATH, no executable directory)"
                    .to_owned(),
        });
    }
    Ok(PathResolver::new(dirs))
}

/// The pure directory-list builder behind [`resolver`]: the `FR_PLUGIN_PATH`
/// entries first, then the executable's directory and its parent — with one
/// hygiene rule: a candidate directory named `deps` never enters the list.
/// Cargo's `deps/` cache holds rlib-semantic shadow `.so` copies without the
/// plugin exports (the 2026-11-25 clippy judgment), so the dev/test search
/// lands on `target/debug` where the real cdylibs live; the install layout
/// (artifacts beside the executable) is untouched.
fn search_dirs_from(
    plugin_path: Option<&std::ffi::OsStr>,
    exe: Option<&std::path::Path>,
) -> Vec<PathBuf> {
    let mut dirs: Vec<PathBuf> = Vec::new();
    if let Some(paths) = plugin_path {
        dirs.extend(std::env::split_paths(paths));
    }
    if let Some(exe) = exe
        && let Some(dir) = exe.parent()
    {
        // A dev/test executable lives in cargo's `deps/` cache, which holds
        // rlib-semantic shadow `.so` copies without the plugin exports (the
        // 2026-11-25 clippy judgment): `deps/` itself never enters the list,
        // its parent (`target/debug`, where the real cdylibs land) takes its
        // place, and the grandparent keeps its trailing slot. The install
        // layout (artifacts beside the executable) is untouched.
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

/// The relay method on the entry plugin's own service (the boot-window
/// facts delivery rail, headless spec decision line).
const METHOD_ADOPT_FACTS: u32 = 2;

/// The `webServer` API-attach selector (owner-side choice; eq-pinned to the
/// fr-wire table in `tests` — `fr-wire` is only a dev-dependency of the host, so
/// the library body cannot reference it directly).
const METHOD_API_ATTACH: u32 = 21;
/// The `webServer` held-runtime-ready publication selector.
const METHOD_PUBLISH_READY: u32 = 22;
/// The `webApi` describe selector (the descriptor table read).
const METHOD_WEB_API_DESCRIBE: u32 = 0;
/// The `typertGateway` endpoint-descriptor registration selector.
const METHOD_GATEWAY_REGISTER_ENDPOINT: u32 = 2;
/// The `typertGateway` forwarded-event source registration selector.
const METHOD_GATEWAY_REGISTER_EVENTS: u32 = 3;

/// The boot-time config evaluation context: the process environment plus,
/// for the headless profile, the conservative app-argv scan the
/// `ctx.headlessStartup.additionalWritableRoots` expression reads (dsh's
/// `headlessStartup` service feeds the same sandbox-policy row).
pub(crate) fn boot_eval_context(invocation: &BootInvocation) -> EvalContext {
    let ctx = EvalContext::process(true);
    if EntryKind::for_profile(invocation.profile()) == EntryKind::Headless {
        ctx.with_headless_startup(fr_config::headless_startup_facts(invocation.app_argv()))
    } else {
        ctx
    }
}

/// Boots the composition and serves it: compile → kernel → join → facts
/// relay → pump + signals. Runs inside a tokio current-thread runtime.
///
/// # Errors
///
/// Returns [`BootFatal`] when any boot stage fails closed; the caller
/// routes it to the startup diagnostics face and exit 1.
/// Boots and serves until shutdown.
///
/// Kernel fibers run as runtime tasks on the host's multi-thread runtime:
/// a blocking drive on one worker is serviced by the others (the dougong
/// fail-closed contract's sanctioned host shape). The pump relay keeps its
/// dedicated lane thread so its periodic ticks never occupy a worker.
///
/// # Errors
///
/// Returns [`BootFatal`] when any boot stage fails closed.
pub async fn boot_and_serve(
    invocation: &BootInvocation,
    home: &std::path::Path,
    environment: &fr_config::EnvSnapshot,
) -> Result<RunningBoot, BootFatal> {
    boot_and_serve_observed(invocation, home, environment, None).await
}

/// [`boot_and_serve`] with a join observer: the TUI's single-line boot
/// status rides this face while the join waits; every other entry stays
/// silent (`None`).
///
/// # Errors
///
/// Returns [`BootFatal`] when any boot stage fails closed.
pub async fn boot_and_serve_observed(
    invocation: &BootInvocation,
    home: &std::path::Path,
    environment: &fr_config::EnvSnapshot,
    progress: Option<BootProgressHandle>,
) -> Result<RunningBoot, BootFatal> {
    // Register the handlers before the boot chain: a supervisor's SIGTERM
    // during startup must map to 0, not the kernel's default 143
    // (dsh registers at `profile-boot.ts:296-308`, before the composition
    // runs). Registration alone only buffers a signal, so the boot stage
    // is raced against the wait below — an earlier signal then acts
    // instead of being swallowed for up to the join bound.
    let mut signals = signals::ShutdownSignals::register()?;
    let mut live = match signals
        .race_boot(boot_observed(invocation, home, environment, progress))
        .await
    {
        signals::BootRace::Ready(booted) => booted?,
        signals::BootRace::Signalled(reason) => {
            // The stop request arrived mid-boot: exit immediately with the
            // mapped code. There is no live tree to retire (boot never
            // completed), and dsh's `interrupt` arms a force-exit for
            // exactly this case (it does not wait for a disposal that has
            // nothing to dispose).
            return Ok(RunningBoot::from_exit_code(reason.exit_code()));
        }
    };
    let code = serve_until_shutdown(&mut live, &mut signals).await;
    Ok(code)
}

/// The live boot tree: the kernel context, the reconciler owning the
/// fibers, the running pump task, and the exit-watcher channel.
#[derive(Debug)]
pub struct LiveTree {
    /// The kernel root context.
    pub ctx: Context,
    /// The reconciler holding every live slot (shared with the reconcile
    /// bridge listener, so `fr/assembly/reconcile` can hot-apply patch edits).
    pub reconciler: Arc<tokio::sync::Mutex<Reconciler>>,
    /// The in-process reconcile bridge fiber (disposed before shutdown retire).
    pub bridge: dougong::FiberHandle,
    /// The host pump lane thread and its stop flag.
    pub pump: (std::thread::JoinHandle<()>, crate::pump::PumpStop),
    /// The headless exit request lane (the 退出守望): the receiver side of
    /// the in-process watcher plugin's channel.
    pub exit: exit_watcher::ExitRequest,
}

/// Boots the composition without serving: compile → kernel → join →
/// facts relay.
///
/// # Errors
///
/// Returns [`BootFatal`] when any boot stage fails closed.
pub async fn boot(
    invocation: &BootInvocation,
    home: &std::path::Path,
    environment: &fr_config::EnvSnapshot,
) -> Result<LiveTree, BootFatal> {
    boot_observed(invocation, home, environment, None).await
}

/// [`boot`] with a join observer (see [`boot_and_serve_observed`]).
///
/// # Errors
///
/// Returns [`BootFatal`] when any boot stage fails closed. The observer
/// is `finish`ed exactly once on every exit — the join's runner finishes
/// it when the join ends, and the [`FinishOnDrop`] guard covers the stage
/// failures before the join and a shutdown signal dropping this future
/// mid-join — so its surface never outlives the fatal report or a Ctrl-C.
pub async fn boot_observed(
    invocation: &BootInvocation,
    home: &std::path::Path,
    environment: &fr_config::EnvSnapshot,
    progress: Option<BootProgressHandle>,
) -> Result<LiveTree, BootFatal> {
    let mut finish = progress.as_ref().map(FinishOnDrop::arm);
    let fatal = |summary: String| BootFatal {
        detail: summary.clone(),
        summary,
    };
    let ctx = boot_eval_context(invocation);
    let stage = compile_stage(invocation, home, &ctx, environment)?;
    let entry = stage.entry;
    let _ = stage.slot_count;
    // The required-id audit over the compile stage: a required row that
    // failed to resolve is fatal; every other row warns (PRD 6.3).
    reconcile_bridge::audit_compile_failures(entry, &stage.failures)?;
    let kernel_ctx = Context::new();
    // The kernel's default sink writes every record; the CLI keeps warnings
    // and errors on stderr unless FR_LOG raises the level explicitly.
    let log_level = crate::logging::level_from_env().map_err(fatal)?;
    kernel_ctx
        .set(
            "logger",
            LoggerHandle::new(Arc::new(crate::logging::FilteredLogger::stderr(log_level))),
        )
        .map_err(|error| fatal(format!("fr: cannot install the log filter: {error}")))?;
    let mut reconciler = Reconciler::new(HashMap::new(), None);
    reconciler.replace(stage.config);
    let report = reconciler.apply(&kernel_ctx).await;
    let mut loader_failures: Vec<String> = Vec::new();
    for (name, error) in &report.failures {
        if is_required_row(entry, name) {
            loader_failures.push(format!("{name}: {error}"));
        } else {
            warn_startup(&format!(
                "fr: slot {name} failed to load: {error} (non-required; continuing)"
            ));
        }
    }
    if !loader_failures.is_empty() {
        return Err(fatal(format!(
            "fr: required slots failed: {}",
            loader_failures.join("; ")
        )));
    }
    // Every required row must be present in the live tree; a disabled or
    // dropped required row fails the boot.
    let required_rows = ["agent-loop", entry_row_id(entry)];
    let missing: Vec<&str> = required_rows
        .iter()
        .copied()
        .filter(|id| !reconciler.live().contains_key(*id))
        .collect();
    if !missing.is_empty() {
        return Err(fatal(format!(
            "fr: required slots missing from the composition: {}",
            missing.join(", ")
        )));
    }
    let deadline = tokio::time::Instant::now() + BOOT_JOIN_BOUND;
    let joined_at = std::time::Instant::now();
    let join = async {
        join_tree(reconciler.live(), entry, deadline).await?;
        rearm_parked(&reconciler, entry, deadline).await
    };
    let joined = match progress.as_ref() {
        Some(progress) => {
            observed_join(
                join,
                || boot_snapshot(reconciler.live(), entry, joined_at.elapsed()),
                progress,
            )
            .await
        }
        None => join.await,
    };
    // The join's runner finished the observer itself (success or fatal
    // alike); only the exits around the join finish it through the guard.
    if let Some(finish) = finish.as_mut() {
        finish.disarm();
    }
    joined?;
    let exit = exit_watcher::spawn_watcher(&kernel_ctx, deadline).await?;
    relay_facts(&kernel_ctx, invocation, entry).await?;
    if entry == EntryKind::Web {
        attach_web_api(&kernel_ctx).await?;
    }
    let (reconciler, bridge) =
        reconcile_bridge::install(&kernel_ctx, reconciler, invocation, home, environment)
            .await
            .map_err(|error| fatal(format!("fr: cannot install the reconcile bridge: {error}")))?;
    let pump = pump::spawn(tokio::runtime::Handle::current(), kernel_ctx.clone());
    Ok(LiveTree {
        ctx: kernel_ctx,
        reconciler,
        bridge,
        pump,
        exit,
    })
}

/// The bounded activation window a non-required row gets before the
/// tolerance arm applies (the 2026-11-25 W3-c boot-order finding). One
/// absolute end shared by every non-required row of a boot, not a per-row
/// slice (the 2026-12-27 startup finding).
const NON_REQUIRED_WINDOW: Duration = Duration::from_secs(2);

/// How often the join reports a [`BootSnapshot`] to its observer.
const BOOT_PROGRESS_INTERVAL: Duration = Duration::from_millis(500);

/// Bounded join of the whole live tree, in two phases over absolute
/// window ends (the 2026-12-27 startup finding): any timeout or
/// activation failure of a required row fails the boot closed.
///
/// Phase A joins the required rows first, each to the one boot deadline.
/// The previous loop walked the live map in hash order and handed every
/// non-required row it met first up to [`NON_REQUIRED_WINDOW`] of the same
/// budget, so a starved boot could spend the whole deadline on tolerated
/// rows before `agent-loop` got its turn (four 2026-12-27 boots died that
/// way under a 391 MB test link on a swapped machine).
///
/// Phase B then waits on every other row until one shared end
/// (`min(deadline, phase start + window)`): an already-Active row answers
/// at once, a parked row parks until that end, and every row after it
/// inherits the same (already elapsed) end — the join therefore costs at
/// most one window in total however many rows are still converging,
/// which is exactly what a concurrent join would observe.
///
/// # Errors
///
/// Returns [`BootFatal`] when a required row is not `Active` by the
/// deadline; parked rows are left to [`rearm_parked`].
async fn join_tree(
    live: &HashMap<String, Live>,
    kind: EntryKind,
    deadline: tokio::time::Instant,
) -> Result<(), BootFatal> {
    let mut failed: Vec<String> = Vec::new();
    // Phase A: the required rows, each to the boot deadline.
    for (name, entry) in live {
        if !is_required_row(kind, name) {
            continue;
        }
        let state = entry.handle.wait_active(deadline).await;
        if state != FiberState::Active {
            failed.push(format!("{name}: slot did not activate: {state:?}"));
        }
    }
    if !failed.is_empty() {
        failed.sort();
        let summary = format!("fr: required slots failed: {}", failed.join("; "));
        return Err(BootFatal {
            detail: summary.clone(),
            summary,
        });
    }
    // Phase B: every other row to one shared window end. The late-provider
    // window still applies (the 2026-11-25 W3-c boot-order finding): a
    // non-required row spawned before its provider commits parks Pending,
    // and the provide notification that arrives microseconds later
    // converges it inside the window; a row whose providers genuinely never
    // land stays Pending and the tolerance arm (PRD 6.3 missing-inject)
    // still applies.
    let shared_end = deadline.min(tokio::time::Instant::now() + NON_REQUIRED_WINDOW);
    for (_name, entry) in live.iter().filter(|(name, _)| !is_required_row(kind, name)) {
        // Tolerated whatever the state: Active at once, otherwise parked
        // until the shared end (the drive task has settled its first
        // epoch and the park is a composition judgment, not a wake race).
        let _state = entry.handle.wait_active(shared_end).await;
    }
    Ok(())
}

/// Builds one join-time snapshot of the live tree (sorted by row id).
fn boot_snapshot(live: &HashMap<String, Live>, kind: EntryKind, elapsed: Duration) -> BootSnapshot {
    let mut slots: Vec<BootSlot> = live
        .iter()
        .map(|(name, entry)| BootSlot {
            name: name.clone(),
            state: entry.handle.state(),
            required: is_required_row(kind, name),
        })
        .collect();
    slots.sort_by(|a, b| a.name.cmp(&b.name));
    BootSnapshot { elapsed, slots }
}

/// Runs the join under its observer: reports a snapshot every
/// [`BOOT_PROGRESS_INTERVAL`] while the join waits and `finish`es the
/// observer on every exit path (the fatal one included, so the status
/// line never outlives the fatal report).
async fn observed_join<F>(
    join: F,
    mut snapshot: impl FnMut() -> BootSnapshot,
    progress: &BootProgressHandle,
) -> Result<(), BootFatal>
where
    F: Future<Output = Result<(), BootFatal>>,
{
    tokio::pin!(join);
    let mut ticker = tokio::time::interval(BOOT_PROGRESS_INTERVAL);
    ticker.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    // `interval`'s first tick completes at once: consume it so the first
    // report lands one cadence in rather than at the join's start.
    ticker.tick().await;
    let outcome = loop {
        tokio::select! {
            outcome = &mut join => break outcome,
            _ = ticker.tick() => progress.report(&snapshot()),
        }
    };
    progress.finish();
    outcome
}

/// One deterministic re-arm sweep: a parked slot whose provider has since
/// committed may have missed the commit wake; `restart` re-runs the
/// inject checks against the current committed view. Only the first
/// sweep retries — a slot still parked afterwards is a real composition
/// gap, not a wake race (2026-11-04 first-co-load finding).
///
/// # Errors
///
/// Returns [`BootFatal`] when a required slot still does not activate.
async fn rearm_parked(
    reconciler: &Reconciler,
    kind: EntryKind,
    deadline: tokio::time::Instant,
) -> Result<(), BootFatal> {
    let parked: Vec<String> = reconciler
        .live()
        .iter()
        .filter(|(_, entry)| entry.handle.state() != dougong::FiberState::Active)
        .map(|(name, _)| name.clone())
        .collect();
    let mut stuck: Vec<String> = Vec::new();
    for name in parked {
        let entry = &reconciler.live()[&name];
        // The 2026-11-22 owner-grant arm: a slot that already FAILED its
        // first setup (a D31 grant whose target was not yet committed —
        // fr-attachment grants `attachments` to `llm` and can lose the
        // ordering race) never re-arms by itself: it declares nothing, so
        // no provide notification will ever touch it, and a Failed fiber
        // keeps its error until `restart` clears it. This restart is safe
        // by construction: the refusal fired before the slot handed out
        // any grant or registration that others could have bound to, so
        // there are no stale bindings to invalidate (the 2026-11-11
        // delegate-run hazard only covers slots that ACTIVATED once).
        // `restart` clears the error, gets a fresh retry budget, and
        // re-runs setup against the now-committed tree; the deadline
        // still bounds it. REQUIRED slots only: a non-required row's
        // refusal is often a deterministic configuration judgment (the
        // subagent-acp mount-time depth gate) whose restart would fail
        // identically and turn a tolerated decline into a boot fatal —
        // those stay on the parked arm below.
        if is_required_row(kind, &name)
            && entry.handle.state() == dougong::FiberState::Failed
            && let Err(error) = entry.handle.restart().await
        {
            stuck.push(format!("{name}: restart failed: {error}"));
            continue;
        }
        // Non-required parked slots are tolerated immediately (the PRD 6.3
        // missing-inject policy): waiting would burn the whole failsafe
        // budget on a slot that legitimately never activates.
        if !is_required_row(kind, &name) {
            warn_startup(&format!(
                "fr: slot {name} stays parked (non-required; pending tolerated)"
            ));
            continue;
        }
        let remaining = deadline.saturating_duration_since(tokio::time::Instant::now());
        let wait_until = deadline.min(tokio::time::Instant::now() + remaining);
        let state = entry.handle.wait_active(wait_until).await;
        if state != dougong::FiberState::Active {
            stuck.push(format!("{name}: {state:?}"));
        }
    }
    if stuck.is_empty() {
        return Ok(());
    }
    let summary = format!(
        "fr: required slots failed: {} (pending after the convergence wait)",
        stuck.join(", ")
    );
    Err(BootFatal {
        detail: summary.clone(),
        summary,
    })
}

/// Delivers the app argv snapshot through the entry plugin's own service
/// (the sanctioned reading rail: dougong dylib activations receive no
/// slot config; headless spec decision line, 2026-11-04 amendment).
///
/// # Errors
///
/// Fails closed when the entry service is missing or refuses the facts.
async fn relay_facts(
    ctx: &Context,
    invocation: &BootInvocation,
    entry: EntryKind,
) -> Result<(), BootFatal> {
    let fatal = |summary: String| BootFatal {
        detail: summary.clone(),
        summary,
    };
    let facts = json!({
        "app": { "argv": invocation.app_argv() },
    });
    let bytes = serde_json::to_vec(&facts)
        .map_err(|error| fatal(format!("fr: cannot serialize the entry facts: {error}")))?;
    let invoker = ctx
        .require::<Invoker>(entry_service_name(entry))
        .map_err(|error| fatal(format!("fr: entry facts relay failed: {error}")))?;
    invoker
        .call(METHOD_ADOPT_FACTS, bytes)
        .await
        .map_err(|error| fatal(format!("fr: entry facts relay failed: {error}")))?;
    Ok(())
}

async fn attach_web_api(ctx: &Context) -> Result<(), BootFatal> {
    let fatal = |summary: String| BootFatal {
        detail: summary.clone(),
        summary,
    };
    // `webServer#attach` performs the owner grants after the entry has
    // committed, then emits web/api/attach. Only after that succeeds do we
    // forward gateway registration payloads. This avoids a mutual inject loop
    // between webApi and typertGateway while preserving the exact wire shapes.
    ctx.require::<Invoker>("webServer")
        .map_err(|error| fatal(error.to_string()))?
        .call(METHOD_API_ATTACH, b"{}".to_vec())
        .await
        .map_err(|error| fatal(format!("fr: web-api owner authorization failed: {error}")))?;
    let description = ctx
        .require::<Invoker>("webApi")
        .map_err(|error| fatal(error.to_string()))?
        .call(METHOD_WEB_API_DESCRIBE, b"{}".to_vec())
        .await
        .map_err(|error| fatal(format!("fr: cannot read web-api descriptors: {error}")))?;
    let document: Value = serde_json::from_slice(&description)
        .map_err(|error| fatal(format!("fr: web-api descriptor decode failed: {error}")))?;
    let descriptors = document
        .get("descriptors")
        .and_then(Value::as_array)
        .ok_or_else(|| fatal("fr: web-api describe carries no descriptor table".to_owned()))?;
    for descriptor in descriptors {
        let bytes = serde_json::to_vec(descriptor)
            .map_err(|error| fatal(format!("fr: descriptor encode failed: {error}")))?;
        ctx.require::<Invoker>("typertGateway")
            .map_err(|error| fatal(error.to_string()))?
            .call(METHOD_GATEWAY_REGISTER_ENDPOINT, bytes)
            .await
            .map_err(|error| {
                fatal(format!(
                    "fr: gateway descriptor registration failed: {error}"
                ))
            })?;
    }
    let home = std::env::var("HOME").unwrap_or_default();
    let events = serde_json::to_vec(&json!({ "home": home }))
        .map_err(|error| fatal(format!("fr: events source encode failed: {error}")))?;
    ctx.require::<Invoker>("typertGateway")
        .map_err(|error| fatal(error.to_string()))?
        .call(METHOD_GATEWAY_REGISTER_EVENTS, events)
        .await
        .map_err(|error| {
            fatal(format!(
                "fr: gateway event source registration failed: {error}"
            ))
        })?;
    ctx.require::<Invoker>("webServer")
        .map_err(|error| fatal(error.to_string()))?
        .call(METHOD_PUBLISH_READY, b"{}".to_vec())
        .await
        .map_err(|error| fatal(format!("fr: runtime-ready publication failed: {error}")))?;
    Ok(())
}

/// The serve loop outcome: the shutdown exit code (dsh profile-boot.ts:307-308
/// twin: SIGINT 130, SIGTERM 0).
#[derive(Debug)]
pub struct RunningBoot {
    /// The process exit code the launcher maps to `ExitCode`.
    exit_code: u32,
}

impl RunningBoot {
    /// The shutdown exit code (SIGINT 130, SIGTERM 0).
    #[must_use]
    pub const fn exit_code(&self) -> u32 {
        self.exit_code
    }

    /// Wraps a bare exit code (the boot-window signal path: no tree ever
    /// came up, so there is nothing to retire).
    #[must_use]
    const fn from_exit_code(code: u32) -> Self {
        Self { exit_code: code }
    }
}

/// Serves until shutdown, then hands back the mapped exit code.
///
/// The process face wraps [`shutdown_tree`] with the dsh force-exit
/// watchdog (`setTimeout(forceExitOnce)` twin): a teardown join blocking
/// the single runtime thread cannot stop the OS timer.
///
/// # Panics
///
/// Panics only if the watchdog thread cannot spawn (thread-exhaustion
/// level failure; nothing the boot can recover).
pub async fn serve_until_shutdown(
    live: &mut LiveTree,
    signals: &mut signals::ShutdownSignals,
) -> RunningBoot {
    // The exit lane comes out of the tree before the race so the select
    // arm cannot resolve immediately through a dropped receiver.
    let mut exit = std::mem::replace(&mut live.exit, exit_watcher::ExitRequest::dead());
    // Biased, signals first: the operator override is deterministic (the
    // 18b 退出轨 ruling — SIGINT 130 / SIGTERM 0 win over a racing exit
    // request whenever both are ready).
    let code = tokio::select! {
        biased;
        reason = signals.wait() => reason.exit_code(),
        code = exit.recv() => code.unwrap_or(1),
    };
    let _watchdog = std::thread::Builder::new()
        .name("fr-shutdown-watchdog".to_owned())
        .spawn(move || {
            let _outcome = fr_timeout::WaitToken::new().wait_for(SHUTDOWN_GRACE);
            std::process::exit(code.cast_signed());
        })
        .expect("the shutdown watchdog spawns");
    let _ = shutdown_tree(live, code).await;
    // The graceful dispose converged: exit immediately (the dsh twin's
    // explicit process.exit — a pending force-exit timer never blocks
    // it). The watchdog stays armed only as the failsafe for a teardown
    // that outlives the grace; joining it would hold every exit for the
    // full grace even on success.
    std::process::exit(code.cast_signed());
}

/// The host-owned shutdown: quiesce the pump, then broadcast (retire the
/// whole tree) under the dsh grace. Returns the mapped exit code without
/// exiting the process (the caller decides).
///
/// The kernel disposes in reverse registration order and joins every
/// plugin-owned thread. The retire runs as a detached task: a converge
/// stall (dispose deferrals) cannot pin the caller past the grace, and
/// the leaked task dies with the process.
///
/// # Panics
///
/// Never in practice; the retire task spawn panics only without a
/// runtime.
pub async fn shutdown_tree(live: &mut LiveTree, code: u32) -> u32 {
    // Quiesce the host pump first: its 50ms drain requires race the
    // retire's dispose chain on the target plugins' instance locks, and a
    // tick landing mid-dispose can stall the retire (2026-11-04
    // shutdown-hang finding). The kernel's teardown quiescence fails a
    // queued require with `provider_gone` instead of parking, so the join
    // converges. The join also has to finish before the final drain: the
    // mirror lane is single-consumer, so a tail tick racing the drain
    // would consume the last records out of the shutdown path's reach.
    live.pump.1.stop();
    let pump_thread = std::mem::replace(&mut live.pump.0, std::thread::spawn(|| {}));
    let _ = pump_thread.join();
    // Drain the mirror lane one last time and dispatch every remaining
    // record to completion, so the final turn/end or disposed edge reaches
    // its listeners. This runs *before* the checkpoint flush: the
    // projection cache's durable checkpoint is one of those listeners, and
    // flushing first would checkpoint a fold that never saw the edge
    // (REQ-FR-SESSION-23).
    pump::final_drain(&live.ctx).await;
    // Flush every observed session's projection checkpoint while the
    // tree is still active: the fold endpoints a checkpoint materializes
    // (token-meter/subagents/etc.) are unavailable once retirement starts
    // (REQ-FR-SESSION-23).
    if let Ok(invoker) = live.ctx.require::<Invoker>("session-projection-cache") {
        let _ = invoker.call(6, b"{}".to_vec()).await;
    }
    // Remove the reconcile listener first so no live reconcile can re-mount
    // slots while the tree retires.
    live.bridge.dispose().await;
    let ctx = live.ctx.clone();
    let mut reconciler = {
        let mut guard = live.reconciler.lock().await;
        std::mem::replace(
            &mut *guard,
            Reconciler::new(std::collections::HashMap::new(), None),
        )
    };
    reconciler.replace(Config {
        plugins: Vec::new(),
    });
    // The retire runs as a detached task: a converge stall (dispose
    // deferrals) cannot pin the caller past the grace, and the leaked task
    // dies with the process. On the multi-thread runtime the other workers
    // keep the driver alive while one worker blocks inside the retire.
    let retire = tokio::spawn(async move {
        let _retired = reconciler.apply(&ctx).await;
    });
    let _ = tokio::time::timeout(SHUTDOWN_GRACE, retire).await;
    code
}

#[cfg(test)]
mod tests {
    use super::{Live, bake_entry_facts, join_tree, profile_environment};
    use serde_json::json;
    use std::collections::HashMap;
    use std::sync::Arc;
    use std::time::Duration;

    #[test]
    fn profile_environment_publishes_both_launcher_facts() {
        let home = std::path::Path::new("/tmp/fr-home");
        assert_eq!(
            profile_environment("tui", home),
            [
                ("FR_PROFILE", "tui".to_owned()),
                ("FR_PROFILE_DIR", "/tmp/fr-home/profiles/tui".to_owned()),
            ]
        );
    }

    /// The `deps/` shadow skip: a dev/test executable under cargo's cache
    /// directory must not put `deps/` on the search list (the 2026-11-25
    /// clippy judgment — the cache holds rlib-semantic shadow `.so` copies
    /// without the plugin exports). The parent (`target/debug`, where the
    /// real cdylibs live) stays on the list, in order.
    #[test]
    fn resolver_skips_the_deps_shadow_artifact() {
        let exe = std::path::Path::new("/work/target/debug/deps/fr-1a2b");
        let dirs = super::search_dirs_from(None, Some(exe));
        assert!(
            !dirs.iter().any(|dir| dir.ends_with("deps")),
            "the deps/ cache never enters the search list: {dirs:?}"
        );
        assert_eq!(
            dirs,
            vec![
                std::path::PathBuf::from("/work/target/debug"),
                std::path::PathBuf::from("/work/target"),
            ],
            "the parent dirs keep their order"
        );
        // The install layout is untouched: an executable beside its
        // artifacts still contributes both levels.
        let dirs = super::search_dirs_from(None, Some(std::path::Path::new("/opt/fr/bin/fr")));
        assert_eq!(
            dirs,
            vec![
                std::path::PathBuf::from("/opt/fr/bin"),
                std::path::PathBuf::from("/opt/fr"),
            ]
        );
    }

    /// `FR_PLUGIN_PATH` entries keep their priority (ahead of the
    /// executable's dirs) and the no-source case yields the empty list the
    /// caller turns into `BootFatal`.
    #[test]
    fn resolver_keeps_plugin_path_and_install_dirs() {
        let dirs = super::search_dirs_from(
            Some(std::ffi::OsStr::new("/opt/fr/lib:/usr/local/lib/fr")),
            Some(std::path::Path::new("/work/target/debug/fr")),
        );
        assert_eq!(
            dirs.first(),
            Some(&std::path::PathBuf::from("/opt/fr/lib")),
            "FR_PLUGIN_PATH leads"
        );
        assert_eq!(
            dirs.get(1),
            Some(&std::path::PathBuf::from("/usr/local/lib/fr"))
        );
        assert_eq!(
            &dirs[2..],
            [
                std::path::PathBuf::from("/work/target/debug"),
                std::path::PathBuf::from("/work/target")
            ],
            "the executable dirs trail in order"
        );
        // No sources at all: the empty list (the caller's BootFatal).
        assert_eq!(
            super::search_dirs_from(None, None),
            Vec::<std::path::PathBuf>::new(),
            "no sources yield the empty list"
        );
    }

    /// The baked facts document replaces the entry slot's config wholesale
    /// and preserves the DECLARED row config under `entryConfig` — the shape
    /// the TUI shell reads its `show-reasoning` gate from (entries.md
    /// "撤回-2": reading the top-level key alone always answered the
    /// default `true`, so a user patch never took effect).
    #[test]
    fn the_baked_facts_keep_the_declared_row_config_under_entry_config() {
        let doc = json!({
            "plugins": [{ "name": "fr-tui", "config": { "show-reasoning": true } }]
        })
        .to_string();
        let declared = json!({ "show-reasoning": false });
        // The facts come from the production builder, so deleting the
        // `entryConfig` leg there fails this test too.
        let facts = super::entry_facts(
            &super::BootInvocation::new("tui", None, Vec::new()),
            &declared,
        );
        let baked = bake_entry_facts(&doc, "fr-tui", &facts).expect("the entry slot bakes");
        let document: serde_json::Value = serde_json::from_str(&baked).expect("document JSON");
        let slot = &document["plugins"][0]["config"];
        assert_eq!(slot, &facts, "the whole slot config is the facts document");
        assert_eq!(
            slot["entryConfig"], declared,
            "the production facts builder keeps the declared row config"
        );
        assert_eq!(
            slot["entryConfig"]["show-reasoning"], false,
            "the declared row config survives under entryConfig"
        );
        assert!(
            slot.get("show-reasoning").is_none(),
            "the top-level key does not survive the bake"
        );
    }

    // ---- The boot join (the 2026-12-27 startup finding) ----

    /// One in-process fiber of the join fixture: a plugin without injects
    /// activates at once; one injecting a never-provided service parks
    /// Pending for good (the PRD 6.3 missing-inject shape).
    fn join_fixture_fiber(ctx: &dougong::Context, name: &'static str, parked: bool) -> Live {
        let inject = if parked {
            vec![dougong::Injection::new("join-fixture-never-provided")]
        } else {
            Vec::new()
        };
        let plugin = dougong::plugin(name, inject, |_, _| Box::pin(async { Ok(()) }));
        let handle = ctx
            .plugin(Arc::clone(&plugin), None)
            .expect("the fixture fiber spawns");
        Live {
            plugin,
            handle,
            fingerprint: String::new(),
            isolate: None,
        }
    }

    async fn dispose_fixture(live: &HashMap<String, Live>) {
        for entry in live.values() {
            let () = entry.handle.dispose().await;
        }
    }

    /// Three parked non-required rows cost the join one shared window,
    /// not one window each: the hash-order loop spent 3 × 2 s here before
    /// `agent-loop` (randomly placed) even got its turn.
    #[tokio::test]
    async fn parked_non_required_rows_share_one_join_window() {
        let ctx = dougong::Context::new();
        let mut live: HashMap<String, Live> = HashMap::new();
        live.insert(
            "agent-loop".to_owned(),
            join_fixture_fiber(&ctx, "agent-loop", false),
        );
        live.insert(
            "headless-entry".to_owned(),
            join_fixture_fiber(&ctx, "headless-entry", false),
        );
        for name in ["parked-a", "parked-b", "parked-c"] {
            live.insert(name.to_owned(), join_fixture_fiber(&ctx, name, true));
        }
        let started = std::time::Instant::now();
        let deadline = tokio::time::Instant::now() + Duration::from_secs(30);
        join_tree(&live, fr_config::EntryKind::Headless, deadline)
            .await
            .expect("parked non-required rows are tolerated");
        let elapsed = started.elapsed();
        dispose_fixture(&live).await;
        assert!(
            elapsed >= super::NON_REQUIRED_WINDOW.saturating_sub(Duration::from_millis(500)),
            "the late-provider window still applies to the parked rows: {elapsed:?}"
        );
        assert!(
            elapsed < Duration::from_secs(4),
            "three parked rows share one window (the hash-order loop spent 6 s here): {elapsed:?}"
        );
    }

    /// A parked required row still fails the join closed, by name, after
    /// its whole deadline: the required window is never shortened.
    #[tokio::test]
    async fn a_parked_required_row_fails_the_join_by_name() {
        let ctx = dougong::Context::new();
        let mut live: HashMap<String, Live> = HashMap::new();
        live.insert(
            "agent-loop".to_owned(),
            join_fixture_fiber(&ctx, "agent-loop", true),
        );
        live.insert(
            "parked-a".to_owned(),
            join_fixture_fiber(&ctx, "parked-a", true),
        );
        let started = std::time::Instant::now();
        let deadline = tokio::time::Instant::now() + Duration::from_millis(300);
        let error = join_tree(&live, fr_config::EntryKind::Headless, deadline)
            .await
            .expect_err("a parked required row is fatal");
        let elapsed = started.elapsed();
        dispose_fixture(&live).await;
        assert!(
            error
                .summary
                .contains("agent-loop: slot did not activate: Pending"),
            "the failure names the row and its state: {}",
            error.summary
        );
        assert!(
            elapsed >= Duration::from_millis(250) && elapsed < Duration::from_secs(2),
            "the required row keeps its deadline and the join stops there: {elapsed:?}"
        );
    }

    /// Records the observer calls of one join.
    #[derive(Default)]
    struct Recorder {
        reports: std::sync::atomic::AtomicUsize,
        finishes: std::sync::atomic::AtomicUsize,
    }

    impl crate::boot_progress::BootProgress for Recorder {
        fn report(&self, _snapshot: &crate::boot_progress::BootSnapshot) {
            self.reports
                .fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        }

        fn finish(&self) {
            self.finishes
                .fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        }
    }

    /// The observer reports on the fixed cadence while the join waits and
    /// is finished exactly once, on the success and the fatal path alike;
    /// a join shorter than one cadence reports nothing (fast boots stay
    /// silent).
    #[tokio::test]
    async fn the_join_observer_reports_on_cadence_and_finishes_once() {
        use crate::boot_progress::{BootProgressHandle, BootSnapshot};

        let recorder = Arc::new(Recorder::default());
        let progress = Arc::clone(&recorder) as BootProgressHandle;
        let empty = || BootSnapshot {
            elapsed: Duration::ZERO,
            slots: Vec::new(),
        };
        let outcome = super::observed_join(
            async {
                tokio::time::sleep(Duration::from_millis(1200)).await;
                Ok(())
            },
            empty,
            &progress,
        )
        .await;
        assert!(
            outcome.is_ok(),
            "the success arm passes the outcome through"
        );
        let reports = recorder.reports.load(std::sync::atomic::Ordering::SeqCst);
        assert!(
            (1..=3).contains(&reports),
            "a 1.2 s join reports on the 500 ms cadence: {reports}"
        );
        assert_eq!(
            recorder.finishes.load(std::sync::atomic::Ordering::SeqCst),
            1,
            "finished once on success"
        );
        let error = super::observed_join(
            async {
                Err::<(), _>(crate::diagnostics::BootFatal {
                    summary: "x".to_owned(),
                    detail: "x".to_owned(),
                })
            },
            empty,
            &progress,
        )
        .await;
        assert!(error.is_err(), "the fatal arm passes the error through");
        assert_eq!(
            recorder.finishes.load(std::sync::atomic::Ordering::SeqCst),
            2,
            "finished on the fatal path too"
        );
        assert_eq!(
            recorder.reports.load(std::sync::atomic::Ordering::SeqCst),
            reports,
            "a join shorter than one cadence reports nothing"
        );
    }
}
