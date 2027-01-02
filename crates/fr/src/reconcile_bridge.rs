// Rust guideline compliant 2027-01-02
//! The host assembly reconcile bridge (Phase 10.4 runtime configuration).
//!
//! A plugin that edits the profile patch (the plugin manager faces) dispatches
//! the waterfall [`fr_wire::services::ASSEMBLY_RECONCILE_EVENT`] from a
//! plugin-owned thread. This in-process bridge listener recomposes the
//! assembly from the patch files and drives the shared dougong reconciler
//! toward the new document: added rows activate, retired rows tear down,
//! changed rows hot-update with the new config. The plugin manager returns
//! `application: "applied"` only when this answer succeeds.

use std::path::PathBuf;
use std::sync::Arc;

use dougong::{Context, Error, FiberHandle, Next, Result};
use dougong_loader::Reconciler;
use serde_json::{Value, json};
use tokio::sync::Mutex as AsyncMutex;

use crate::assembly::{
    BootInvocation, boot_eval_context, compile_stage, entry_row_id, is_required_row, warn_startup,
};
use crate::diagnostics::BootFatal;

/// The bounded activation wait for rows this reconcile inserted or updated.
const RECONCILE_JOIN_BOUND: std::time::Duration = std::time::Duration::from_secs(10);

/// The inputs one live recompile reads (the same boot facts the initial
/// compile used).
#[derive(Debug, Clone)]
pub struct ReloadInputs {
    /// The parsed boot invocation (profile, overlays, argv snapshot).
    pub invocation: BootInvocation,
    /// The fr home root.
    pub home: PathBuf,
    /// The frozen launch environment.
    pub environment: fr_config::EnvSnapshot,
}

/// Spawns the in-process bridge plugin over the shared reconciler.
///
/// # Errors
///
/// Returns the kernel refusal when the bridge fiber cannot start.
pub fn spawn(
    ctx: &Context,
    reconciler: Arc<AsyncMutex<Reconciler>>,
    inputs: ReloadInputs,
) -> Result<FiberHandle> {
    let plugin = dougong::plugin("fr-reconcile-bridge", Vec::new(), move |ctx, _config| {
        let reconciler = Arc::clone(&reconciler);
        let inputs = inputs.clone();
        Box::pin(async move {
            let listener: Arc<
                dyn Fn(Context, Value, Next) -> dougong::BoxFuture<Result<Value>> + Send + Sync,
            > = Arc::new(move |listener_ctx: Context, _payload: Value, _next: Next| {
                let reconciler = Arc::clone(&reconciler);
                let inputs = inputs.clone();
                Box::pin(async move {
                    reconcile_assembly(&reconciler, &listener_ctx, &inputs)
                        .await
                        .map_err(Error::msg)
                })
            });
            ctx.on(fr_wire::services::ASSEMBLY_RECONCILE_EVENT, listener)
                .await?;
            Ok(())
        })
    });
    ctx.plugin(plugin, None)
}

/// Recompiles the assembly from disk and reconciles the live tree.
async fn reconcile_assembly(
    reconciler: &Arc<AsyncMutex<Reconciler>>,
    ctx: &Context,
    inputs: &ReloadInputs,
) -> std::result::Result<Value, String> {
    let config = compile_live_config(&inputs.invocation, &inputs.home, &inputs.environment)?;
    let mut guard = reconciler.lock().await;
    guard.replace(config);
    let report = guard.apply(ctx).await;
    let deadline = tokio::time::Instant::now() + RECONCILE_JOIN_BOUND;
    let mut deferred: Vec<String> = Vec::new();
    for name in report.inserted.iter().chain(report.updated.iter()) {
        if let Some(entry) = guard.live().get(name) {
            let state = entry.handle.wait_active(deadline).await;
            if state != dougong::FiberState::Active {
                deferred.push(format!("{name}: {state:?}"));
            }
        }
    }
    let failures: Vec<String> = report
        .failures
        .iter()
        .map(|(name, error)| format!("{name}: {error}"))
        .collect();
    drop(guard);
    for failure in &failures {
        eprintln!("fr: reconcile slot failed: {failure}");
    }
    if !failures.is_empty() || !deferred.is_empty() {
        let mut parts = failures;
        parts.extend(deferred);
        return Err(format!("assembly reconcile failed: {}", parts.join("; ")));
    }
    Ok(json!({
        "inserted": report.inserted,
        "updated": report.updated,
        "retired": report.retired,
        "unchanged": report.unchanged,
    }))
}

/// Recompiles the assembly from the patch files for a live reconcile: the
/// same compile stage the boot runs, with the required-row audit (a disabled
/// required row refuses the reconcile and leaves the live tree untouched).
fn compile_live_config(
    invocation: &BootInvocation,
    home: &std::path::Path,
    environment: &fr_config::EnvSnapshot,
) -> std::result::Result<dougong_loader::Config, String> {
    let ctx = boot_eval_context(invocation);
    let stage =
        compile_stage(invocation, home, &ctx, environment).map_err(|fatal| fatal.summary)?;
    let mut required_failures: Vec<String> = Vec::new();
    for failure in &stage.failures {
        if is_required_row(stage.entry, &failure.id) {
            required_failures.push(format!("{}: {}", failure.id, failure.reason));
        } else {
            warn_startup(&format!(
                "fr: slot {} did not resolve: {} (non-required; continuing)",
                failure.id, failure.reason
            ));
        }
    }
    if !required_failures.is_empty() {
        return Err(format!(
            "fr: required slots failed: {}",
            required_failures.join("; ")
        ));
    }
    let required_ids = ["agent-loop", entry_row_id(stage.entry)];
    let missing: Vec<&str> = required_ids
        .iter()
        .copied()
        .filter(|id| !stage.config.plugins.iter().any(|plugin| plugin.name == *id))
        .collect();
    if !missing.is_empty() {
        return Err(format!(
            "fr: required slots missing from the composition: {}",
            missing.join(", ")
        ));
    }
    Ok(stage.config)
}

/// Wraps the boot reconciler in the shared lock and installs the in-process
/// reconcile bridge listener (Phase 10.4 runtime assembly reconciliation).
///
/// # Errors
///
/// Returns the bridge fiber start refusal.
pub(crate) async fn install(
    ctx: &Context,
    reconciler: Reconciler,
    invocation: &BootInvocation,
    home: &std::path::Path,
    environment: &fr_config::EnvSnapshot,
) -> std::result::Result<(Arc<AsyncMutex<Reconciler>>, FiberHandle), String> {
    let reconciler = Arc::new(AsyncMutex::new(reconciler));
    let bridge = spawn(
        ctx,
        Arc::clone(&reconciler),
        ReloadInputs {
            invocation: invocation.clone(),
            home: home.to_path_buf(),
            environment: environment.clone(),
        },
    )
    .map_err(|error| error.to_string())?;
    // The listener must be registered before boot returns: a plugin manager
    // call arriving before the bridge fiber activates would otherwise
    // dispatch into an empty chain and read as a settled reconcile.
    bridge.join().await.map_err(|error| error.to_string())?;
    Ok((reconciler, bridge))
}

/// Audits the compile-stage failures: a required row that failed to resolve
/// is fatal; every other row warns (PRD 6.3).
///
/// # Errors
///
/// Returns the [`BootFatal`] summary when a required row failed to resolve.
pub(crate) fn audit_compile_failures(
    entry: fr_config::EntryKind,
    failures: &[fr_config::CompileFailure],
) -> std::result::Result<(), BootFatal> {
    let mut required_failures: Vec<String> = Vec::new();
    for failure in failures {
        if is_required_row(entry, &failure.id) {
            required_failures.push(format!("{}: {}", failure.id, failure.reason));
        } else {
            warn_startup(&format!(
                "fr: slot {} did not resolve: {} (non-required; continuing)",
                failure.id, failure.reason
            ));
        }
    }
    if !required_failures.is_empty() {
        let summary = format!(
            "fr: required slots failed: {}",
            required_failures.join("; ")
        );
        return Err(BootFatal {
            detail: summary.clone(),
            summary,
        });
    }
    Ok(())
}
