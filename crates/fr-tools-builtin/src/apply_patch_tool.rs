// Rust guideline compliant 2026-12-29
//! The `apply_patch` tool body (dsh `tool-fs` `apply-patch.ts` + the
//! `patch/` executor + `apply-patch-output.ts` / presentation).
//!
//! The tool resolves every operation against the session working
//! directory, preflights the whole patch read-only (syntax, hunk
//! matching, guards, missing files, symlink sources), and only then
//! commits operations in order without rollback. A rejected patch
//! changes nothing; a stopped commit reports every operation outcome
//! truthfully.

use serde_json::{Value, json};

use crate::fs_domain::FsDomain;
use crate::fs_patch::{self, PatchHunk, PatchOperation};
use crate::fs_sandbox;
use crate::fs_tools::{FsToolDeps, session_cwd};
use crate::fs_types::{
    FsError, FsErrorCode, FsInfo, FsObservation, FsPathKind, FsTarget, FsWriteIntent,
};
use crate::tools::BodyError;

/// The registered model tool name.
pub const TOOL_NAME: &str = "apply_patch";

/// The bounded LF-normalized file change a completed operation records.
#[derive(Debug, Clone)]
struct FileChange {
    path: String,
    before: Option<String>,
    after: Option<String>,
}

impl FileChange {
    fn to_json(&self) -> Value {
        json!({
            "path": self.path,
            "before": self.before,
            "after": self.after,
        })
    }
}

/// One operation record (the dsh `PatchOperationRecord`).
#[derive(Debug, Clone)]
struct OperationRecord {
    index: usize,
    kind: &'static str,
    path: String,
    destination: Option<String>,
    patch_line: usize,
}

impl OperationRecord {
    fn to_json(&self) -> Value {
        let mut value = json!({
            "index": self.index,
            "kind": self.kind,
            "path": self.path,
            "patchLine": self.patch_line,
        });
        if let Some(destination) = &self.destination {
            value["destination"] = json!(destination);
        }
        value
    }
}

/// One operation failure (the dsh `PatchFailure`).
#[derive(Debug, Clone)]
struct Failure {
    code: String,
    message: String,
    hunk_line: Option<usize>,
}

/// One refused operation before any write (the dsh `PatchRefusal`).
#[derive(Debug, Clone)]
struct Refusal {
    operation: OperationRecord,
    failure: Failure,
}

/// The resolved operation kinds (the dsh `PlannedOperation`).
#[derive(Debug, Clone)]
enum PlannedKind {
    Add {
        content: String,
    },
    Update {
        hunks: Vec<PatchHunk>,
    },
    Delete,
    Move {
        destination: FsTarget,
        hunks: Vec<PatchHunk>,
    },
}

/// One resolved operation with its raw patch spelling retained.
#[derive(Debug, Clone)]
struct PlannedOperation {
    record: OperationRecord,
    target: FsTarget,
    raw_path: String,
    kind: PlannedKind,
}

/// The outcome of one committed (or stopped) operation.
#[derive(Debug, Clone)]
enum OutcomeKind {
    Completed {
        changes: Vec<FileChange>,
    },
    Failed {
        failure: Failure,
        changes: Vec<FileChange>,
    },
    Unknown {
        failure: Failure,
    },
    Skipped,
}

/// One operation's commit outcome.
#[derive(Debug, Clone)]
struct OperationOutcome {
    operation: OperationRecord,
    outcome: OutcomeKind,
}

impl OperationOutcome {
    const fn status(&self) -> &'static str {
        match self.outcome {
            OutcomeKind::Completed { .. } => "completed",
            OutcomeKind::Failed { .. } => "failed",
            OutcomeKind::Unknown { .. } => "unknown",
            OutcomeKind::Skipped => "skipped",
        }
    }

    fn to_json(&self) -> Value {
        let mut value = self.operation.to_json();
        value["status"] = json!(self.status());
        match &self.outcome {
            OutcomeKind::Completed { changes } => {
                value["changes"] =
                    json!(changes.iter().map(FileChange::to_json).collect::<Vec<_>>());
            }
            OutcomeKind::Failed { failure, changes } => {
                if let Some(code) = Some(&failure.code) {
                    value["code"] = json!(code);
                }
                value["message"] = json!(failure.message);
                if let Some(hunk_line) = failure.hunk_line {
                    value["hunkLine"] = json!(hunk_line);
                }
                value["changes"] =
                    json!(changes.iter().map(FileChange::to_json).collect::<Vec<_>>());
            }
            OutcomeKind::Unknown { failure } => {
                value["code"] = json!(failure.code);
                value["message"] = json!(failure.message);
                if let Some(hunk_line) = failure.hunk_line {
                    value["hunkLine"] = json!(hunk_line);
                }
            }
            OutcomeKind::Skipped => {}
        }
        value
    }
}

/// The executor report (the dsh `PatchExecutionReport`).
enum PatchReport {
    Syntax(Failure),
    Preflight(Vec<Refusal>),
    Commit {
        outcomes: Vec<OperationOutcome>,
        affected_paths: Vec<String>,
    },
}

/// Validates the tool arguments (dsh `defineTool` schema: `input` is a
/// required string).
///
/// # Errors
///
/// The argument refusal text.
pub fn parse_args(arguments: &Value) -> Result<String, String> {
    arguments
        .get("input")
        .and_then(Value::as_str)
        .map(str::to_owned)
        .ok_or_else(|| "input must be a string".to_owned())
}

/// Maps one fs-domain error onto the patch failure shape (the dsh
/// `patchFailure`: denial mapping, then the guarded-mutation remedy).
fn patch_failure(error: FsError, policy: Option<&Value>, path: &str) -> Failure {
    let mapped = fs_sandbox::map_error(error, policy);
    let remediated = fs_sandbox::remediate_fs_error(mapped, path);
    Failure {
        code: remediated.code.as_str().to_owned(),
        message: remediated.message,
        hunk_line: None,
    }
}

/// The tool error carrying a patch failure (the dsh `rejection`:
/// `PatchToolError` for syntax/symlink codes, `FsError` otherwise).
fn rejection(failure: &Failure) -> BodyError {
    let name = if failure.code == "PATCH_SYNTAX" || failure.code == "PATCH_SYMLINK_SOURCE" {
        "PatchToolError"
    } else {
        "FsError"
    };
    BodyError {
        code: Some(failure.code.clone()),
        name: name.to_owned(),
        message: failure.message.clone(),
    }
}

/// The preflight refusal error text (the dsh `refusalError`).
fn refusal_error(first: &Refusal, rest: &[Refusal]) -> BodyError {
    let refusals: Vec<&Refusal> = std::iter::once(first).chain(rest.iter()).collect();
    let lines: Vec<String> = refusals
        .iter()
        .map(|refusal| {
            format!(
                "- operation {} ({} {}, patch line {}): {}",
                refusal.operation.index + 1,
                refusal.operation.kind,
                refusal.operation.path,
                refusal.operation.patch_line,
                refusal.failure.message
            )
        })
        .collect();
    rejection(&Failure {
        code: first.failure.code.clone(),
        message: format!(
            "Patch rejected before any change ({} problems):\n{}",
            refusals.len(),
            lines.join("\n")
        ),
        hunk_line: first.failure.hunk_line,
    })
}

/// Resolves every parsed operation into a planned operation, retaining
/// resolution refusals (the dsh `planPatch`).
fn plan_patch(
    deps: &FsToolDeps<'_>,
    parsed: &[PatchOperation],
    policy: Option<&Value>,
    cwd: Option<&str>,
) -> (Vec<PlannedOperation>, Vec<Refusal>) {
    let mut operations: Vec<PlannedOperation> = Vec::new();
    let mut refusals: Vec<Refusal> = Vec::new();
    let mut targets: Vec<(String, FsTarget)> = Vec::new();
    let mut resolve = |path: &str| -> Result<FsTarget, FsError> {
        let target = deps.fs.resolve(path, cwd)?;
        if let Some((_, prior)) = targets.iter().find(|(key, _)| *key == target.target_key) {
            return Ok(prior.clone());
        }
        targets.push((target.target_key.clone(), target.clone()));
        Ok(target)
    };
    for (index, operation) in parsed.iter().enumerate() {
        let move_to = match operation {
            PatchOperation::Update { move_to, .. } => move_to.clone(),
            _ => None,
        };
        let mut record = OperationRecord {
            index,
            kind: match operation {
                PatchOperation::Add { .. } => "add",
                PatchOperation::Delete { .. } => "delete",
                PatchOperation::Update { .. } => {
                    if move_to.is_some() {
                        "move"
                    } else {
                        "update"
                    }
                }
            },
            path: operation.path().to_owned(),
            destination: None,
            patch_line: operation.line_number(),
        };
        let mut failure_path = operation.path().to_owned();
        let resolved = (|| -> Result<(FsTarget, PlannedKind), FsError> {
            let target = resolve(operation.path())?;
            record.path.clone_from(&target.display_path);
            let kind = match operation {
                PatchOperation::Add { content, .. } => PlannedKind::Add {
                    content: content.clone(),
                },
                PatchOperation::Delete { .. } => PlannedKind::Delete,
                PatchOperation::Update {
                    move_to: None,
                    hunks,
                    ..
                } => PlannedKind::Update {
                    hunks: hunks.clone(),
                },
                PatchOperation::Update {
                    move_to: Some(move_to),
                    hunks,
                    ..
                } => {
                    failure_path.clone_from(move_to);
                    let destination = resolve(move_to)?;
                    record.destination = Some(destination.display_path.clone());
                    PlannedKind::Move {
                        destination,
                        hunks: hunks.clone(),
                    }
                }
            };
            Ok((target, kind))
        })();
        match resolved {
            Ok((target, kind)) => operations.push(PlannedOperation {
                record,
                target,
                raw_path: operation.path().to_owned(),
                kind,
            }),
            Err(error) => refusals.push(Refusal {
                operation: record,
                failure: patch_failure(error, policy, &failure_path),
            }),
        }
    }
    (operations, refusals)
}

/// One simulated file state during preflight.
#[derive(Debug, Clone)]
struct SimulatedFile {
    exists: bool,
    info: Option<FsInfo>,
    content: Option<String>,
    touched: bool,
}

/// The read-only simulation of patch effects (the dsh `Preflight`).
struct Preflight<'a> {
    deps: &'a FsToolDeps<'a>,
    policy: Option<&'a Value>,
    cwd: Option<&'a str>,
    actor: Option<&'a str>,
    failure_path: String,
    states: Vec<(String, SimulatedFile)>,
}

impl Preflight<'_> {
    fn state(&mut self, target: &FsTarget) -> Result<SimulatedFile, FsError> {
        if let Some((_, known)) = self
            .states
            .iter()
            .find(|(key, _)| *key == target.target_key)
        {
            return Ok(known.clone());
        }
        let info = self.deps.fs.stat(target)?;
        let state = SimulatedFile {
            exists: info.is_some(),
            info,
            content: None,
            touched: false,
        };
        self.states.push((target.target_key.clone(), state.clone()));
        Ok(state)
    }

    fn regular(state: &SimulatedFile, target: &FsTarget) -> Result<(), FsError> {
        if state
            .info
            .as_ref()
            .is_some_and(|info| info.kind != crate::fs_types::FsKind::File)
        {
            return Err(FsError::new(
                FsErrorCode::NotRegularFile,
                format!(
                    "cannot modify \"{}\": not a regular file",
                    target.display_path
                ),
            ));
        }
        Ok(())
    }

    fn source(
        &self,
        state: &SimulatedFile,
        target: &FsTarget,
        kind: SourceKind,
    ) -> Result<(), FsError> {
        let intent = if state.touched {
            None
        } else {
            match kind {
                SourceKind::Delete => self.deps.gate.delete_intent(target, self.actor)?,
                SourceKind::Edit | SourceKind::Move => {
                    self.deps.gate.edit_intent(target, self.actor)?
                }
            }
        };
        if !state.exists {
            return Err(FsError::new(
                FsErrorCode::NotFound,
                format!(
                    "cannot {} \"{}\": not found",
                    kind.verb(),
                    target.display_path
                ),
            ));
        }
        Self::regular(state, target)?;
        if let Some(version) = intent
            && state
                .info
                .as_ref()
                .is_some_and(|info| info.version != version)
        {
            return Err(FsError::new(
                FsErrorCode::StaleVersion,
                format!(
                    "cannot {} \"{}\": file changed since it was read",
                    kind.verb(),
                    target.display_path
                ),
            ));
        }
        Ok(())
    }

    fn destination(&self, state: &SimulatedFile, target: &FsTarget) -> Result<(), FsError> {
        let intent = if state.touched {
            None
        } else {
            self.deps.gate.write_intent(target, self.actor)
        };
        Self::regular(state, target)?;
        match intent {
            Some(FsWriteIntent::CreateIfAbsent) if state.exists => Err(FsError::new(
                FsErrorCode::NotObserved,
                format!(
                    "cannot overwrite existing \"{}\" without reading it first",
                    target.display_path
                ),
            )),
            Some(FsWriteIntent::ReplaceIfVersion { version }) => {
                if !state.exists
                    || state
                        .info
                        .as_ref()
                        .is_none_or(|info| info.version != version)
                {
                    return Err(FsError::new(
                        FsErrorCode::StaleVersion,
                        format!(
                            "cannot write \"{}\": file changed since it was read",
                            target.display_path
                        ),
                    ));
                }
                Ok(())
            }
            _ => Ok(()),
        }
    }

    fn content(&self, state: &mut SimulatedFile, target: &FsTarget) -> Result<String, FsError> {
        if let Some(content) = &state.content {
            return Ok(content.clone());
        }
        let text = self.deps.fs.read_text(target)?;
        if text.contains('\0') {
            return Err(FsError::new(
                FsErrorCode::NotText,
                format!("cannot patch \"{}\": binary file", target.display_path),
            ));
        }
        let normalized = crate::fsio::normalize_line_endings(&text);
        state.content = Some(normalized.clone());
        Ok(normalized)
    }

    fn publish(&mut self, target: &FsTarget, content: Option<String>) {
        let state = SimulatedFile {
            exists: content.is_some(),
            info: None,
            content,
            touched: true,
        };
        if let Some((_, existing)) = self
            .states
            .iter_mut()
            .find(|(key, _)| *key == target.target_key)
        {
            *existing = state;
        } else {
            self.states.push((target.target_key.clone(), state));
        }
    }

    /// Simulates one operation; a filesystem refusal becomes the
    /// operation's failure.
    fn check(&mut self, operation: &PlannedOperation) -> Option<Failure> {
        self.failure_path.clone_from(&operation.target.display_path);
        match self.simulate(operation) {
            Ok(failure) => failure,
            Err(error) => Some(patch_failure(error, self.policy, &self.failure_path)),
        }
    }

    fn simulate(&mut self, operation: &PlannedOperation) -> Result<Option<Failure>, FsError> {
        if let PlannedKind::Move { destination, hunks } = &operation.kind {
            if operation.target.target_key == destination.target_key {
                return Err(FsError::new(
                    FsErrorCode::SameTarget,
                    format!(
                        "cannot move \"{}\" to itself",
                        operation.target.display_path
                    ),
                ));
            }
            if let Some(info) = self.deps.fs.lstat(&operation.raw_path, self.cwd)?
                && info.kind == FsPathKind::Symlink
            {
                return Ok(Some(Failure {
                    code: "PATCH_SYMLINK_SOURCE".to_owned(),
                    message: format!(
                        "cannot move \"{}\": path is a symbolic link — operate on its target path instead",
                        operation.target.display_path
                    ),
                    hunk_line: None,
                }));
            }
            let state = self.state(&operation.target)?;
            self.source(&state, &operation.target, SourceKind::Move)?;
            let destination_state = self.state(destination)?;
            self.failure_path.clone_from(&destination.display_path);
            self.destination(&destination_state, destination)?;
            self.failure_path.clone_from(&operation.target.display_path);
            let mut state = self.state(&operation.target)?;
            let before = self.content(&mut state, &operation.target)?;
            let after = match fs_patch::apply_hunks(&before, hunks) {
                Ok(after) => after,
                Err(failure) => {
                    return Ok(Some(Failure {
                        code: "FS_PATCH_MISMATCH".to_owned(),
                        message: failure.preflight_message(&operation.target.display_path),
                        hunk_line: Some(failure.hunk_line_number),
                    }));
                }
            };
            self.publish(destination, Some(after));
            self.publish(&operation.target, None);
            return Ok(None);
        }
        if matches!(&operation.kind, PlannedKind::Delete)
            && let Some(info) = self.deps.fs.lstat(&operation.raw_path, self.cwd)?
            && info.kind == FsPathKind::Symlink
        {
            return Ok(Some(Failure {
                code: "PATCH_SYMLINK_SOURCE".to_owned(),
                message: format!(
                    "cannot delete \"{}\": path is a symbolic link — operate on its target path instead",
                    operation.target.display_path
                ),
                hunk_line: None,
            }));
        }
        let state = self.state(&operation.target)?;
        match &operation.kind {
            PlannedKind::Add { content } => {
                self.destination(&state, &operation.target)?;
                self.publish(&operation.target, Some(content.clone()));
                Ok(None)
            }
            PlannedKind::Delete => {
                self.source(&state, &operation.target, SourceKind::Delete)?;
                self.publish(&operation.target, None);
                Ok(None)
            }
            PlannedKind::Update { hunks } => {
                self.source(&state, &operation.target, SourceKind::Edit)?;
                let mut state = self.state(&operation.target)?;
                let before = self.content(&mut state, &operation.target)?;
                match fs_patch::apply_hunks(&before, hunks) {
                    Ok(after) => {
                        self.publish(&operation.target, Some(after));
                        Ok(None)
                    }
                    Err(failure) => Ok(Some(Failure {
                        code: "FS_PATCH_MISMATCH".to_owned(),
                        message: failure.preflight_message(&operation.target.display_path),
                        hunk_line: Some(failure.hunk_line_number),
                    })),
                }
            }
            PlannedKind::Move { .. } => Ok(None),
        }
    }
}

/// The source-operation verb class (dsh `source` kind).
#[derive(Debug, Clone, Copy)]
enum SourceKind {
    Edit,
    Delete,
    Move,
}

impl SourceKind {
    const fn verb(self) -> &'static str {
        match self {
            Self::Edit => "edit",
            Self::Delete => "delete",
            Self::Move => "move",
        }
    }
}

/// Collects every preflight refusal in patch order (the dsh
/// `preflightPatch`).
fn preflight_patch(
    deps: &FsToolDeps<'_>,
    policy: Option<&Value>,
    cwd: Option<&str>,
    actor: Option<&str>,
    operations: &[PlannedOperation],
) -> Vec<Refusal> {
    let mut preflight = Preflight {
        deps,
        policy,
        cwd,
        actor,
        failure_path: String::new(),
        states: Vec::new(),
    };
    let mut refusals: Vec<Refusal> = Vec::new();
    for operation in operations {
        if let Some(failure) = preflight.check(operation) {
            refusals.push(Refusal {
                operation: operation.record.clone(),
                failure,
            });
        }
    }
    refusals
}

/// Whether every recorded target still carries its pre-operation version
/// (the dsh `unchanged` uncertainty check).
fn unchanged(deps: &FsToolDeps<'_>, before: &[(FsTarget, Option<FsInfo>)]) -> bool {
    for (target, info) in before {
        let Ok(after) = deps.fs.stat(target) else {
            return false;
        };
        let after_version = after.as_ref().map(|info| info.version.as_str());
        let before_version = info.as_ref().map(|info| info.version.as_str());
        if after_version != before_version {
            return false;
        }
    }
    true
}

/// The targets a move or update can mutate, destination first for a
/// move (the dsh `mutationTargets`).
fn mutation_targets(operation: &PlannedOperation) -> Vec<FsTarget> {
    match &operation.kind {
        PlannedKind::Move { destination, .. } => {
            vec![destination.clone(), operation.target.clone()]
        }
        _ => vec![operation.target.clone()],
    }
}

/// Commits one planned operation (the dsh `commitPatch` loop body).
fn commit_operation(
    deps: &FsToolDeps<'_>,
    policy: Option<&Value>,
    actor: Option<&str>,
    operation: &PlannedOperation,
    started: &mut bool,
    before: &mut Vec<(FsTarget, Option<FsInfo>)>,
    failure_path: &mut String,
) -> Result<OutcomeKind, FsError> {
    let target = &operation.target;
    *before = mutation_targets(operation)
        .into_iter()
        .map(|target| {
            let info = deps.fs.stat(&target)?;
            Ok((target, info))
        })
        .collect::<Result<Vec<_>, FsError>>()?;
    match &operation.kind {
        PlannedKind::Add { content } => {
            let intent = deps.gate.write_intent(target, actor);
            let _ = deps.seams.capture_before(actor, &target.target_key);
            *started = true;
            let result = deps
                .fs
                .write_text(target, content, intent.as_ref(), policy)?;
            deps.gate.observe(
                target,
                FsObservation::Present {
                    version: result.version,
                },
                actor,
            );
            Ok(OutcomeKind::Completed {
                changes: vec![FileChange {
                    path: FsDomain::process_path(target),
                    before: result.before,
                    after: Some(result.after),
                }],
            })
        }
        PlannedKind::Update { hunks } => {
            let intent = deps.gate.edit_intent(target, actor)?;
            let _ = deps.seams.capture_before(actor, &target.target_key);
            *started = true;
            let result = deps
                .fs
                .patch_text(target, hunks, intent.as_deref(), policy)?;
            deps.gate.observe(
                target,
                FsObservation::Present {
                    version: result.version,
                },
                actor,
            );
            Ok(OutcomeKind::Completed {
                changes: vec![FileChange {
                    path: FsDomain::process_path(target),
                    before: Some(result.before),
                    after: Some(result.after),
                }],
            })
        }
        PlannedKind::Delete => {
            let intent = deps.gate.delete_intent(target, actor)?;
            let _ = deps.seams.capture_before(actor, &target.target_key);
            *started = true;
            let result = deps.fs.delete_file(target, intent.as_deref(), policy)?;
            deps.gate.observe(target, FsObservation::Absent, actor);
            Ok(OutcomeKind::Completed {
                changes: vec![FileChange {
                    path: FsDomain::process_path(target),
                    before: result.before,
                    after: None,
                }],
            })
        }
        PlannedKind::Move { destination, hunks } => commit_move(
            deps,
            policy,
            actor,
            target,
            destination,
            hunks,
            started,
            failure_path,
        ),
    }
}

/// The move arm of [`commit_operation`]: publish the patched destination,
/// then remove the source and report a partial failure truthfully.
#[expect(
    clippy::too_many_arguments,
    reason = "the commit loop context is threaded explicitly to keep the guard and outcome order visible"
)]
fn commit_move(
    deps: &FsToolDeps<'_>,
    policy: Option<&Value>,
    actor: Option<&str>,
    target: &FsTarget,
    destination: &FsTarget,
    hunks: &[PatchHunk],
    started: &mut bool,
    failure_path: &mut String,
) -> Result<OutcomeKind, FsError> {
    let expected_source = deps.gate.edit_intent(target, actor)?;
    failure_path.clone_from(&destination.display_path);
    let expected_destination = deps.gate.write_intent(destination, actor);
    let _ = deps.seams.capture_before(actor, &destination.target_key);
    let _ = deps.seams.capture_before(actor, &target.target_key);
    *started = true;
    let options = crate::fs_types::FsMoveOptions {
        hunks: Some(hunks.to_vec()),
        expected_source,
        expected_destination,
    };
    let result = deps.fs.move_file(target, destination, &options, policy)?;
    let destination_change = FileChange {
        path: FsDomain::process_path(destination),
        before: result.destination.before.clone(),
        after: Some(result.destination.after.clone()),
    };
    deps.gate.observe(
        destination,
        FsObservation::Present {
            version: result.destination.version,
        },
        actor,
    );
    if result.source_deleted {
        deps.gate.observe(target, FsObservation::Absent, actor);
        Ok(OutcomeKind::Completed {
            changes: vec![
                destination_change,
                FileChange {
                    path: FsDomain::process_path(target),
                    before: result.source_before,
                    after: None,
                },
            ],
        })
    } else {
        let failure = result.source_failure.map_or_else(
            || Failure {
                code: "FS_IO_ERROR".to_owned(),
                message: format!(
                    "cannot delete \"{}\": source removal failed",
                    target.display_path
                ),
                hunk_line: None,
            },
            |error| patch_failure(error, policy, &target.display_path),
        );
        Ok(OutcomeKind::Failed {
            failure,
            changes: vec![destination_change],
        })
    }
}

/// Commits a fully admitted plan; the first failure stops later
/// operations without rollback (the dsh `commitPatch`).
fn commit_patch(
    deps: &FsToolDeps<'_>,
    policy: Option<&Value>,
    actor: Option<&str>,
    operations: &[PlannedOperation],
) -> (Vec<OperationOutcome>, Vec<String>) {
    let mut outcomes: Vec<OperationOutcome> = operations
        .iter()
        .map(|operation| OperationOutcome {
            operation: operation.record.clone(),
            outcome: OutcomeKind::Skipped,
        })
        .collect();
    for (index, operation) in operations.iter().enumerate() {
        let mut started = false;
        let mut before: Vec<(FsTarget, Option<FsInfo>)> = Vec::new();
        let mut failure_path = operation.target.display_path.clone();
        let kind = match commit_operation(
            deps,
            policy,
            actor,
            operation,
            &mut started,
            &mut before,
            &mut failure_path,
        ) {
            Ok(kind) => kind,
            Err(error) => {
                let failure = patch_failure(error.clone(), policy, &failure_path);
                let uncertain = started
                    && (error.code == FsErrorCode::Aborted
                        || (error.code == FsErrorCode::IoError && !unchanged(deps, &before)));
                if uncertain {
                    OutcomeKind::Unknown {
                        failure: Failure {
                            message: format!(
                                "{} — re-read the affected files before retrying",
                                failure.message
                            ),
                            ..failure
                        },
                    }
                } else {
                    OutcomeKind::Failed {
                        failure,
                        changes: Vec::new(),
                    }
                }
            }
        };
        let outcome = OperationOutcome {
            operation: operation.record.clone(),
            outcome: kind,
        };
        let stop = !matches!(outcome.outcome, OutcomeKind::Completed { .. });
        outcomes[index] = outcome;
        if stop {
            break;
        }
    }
    let mut affected_paths: Vec<String> = Vec::new();
    for outcome in &outcomes {
        if let OutcomeKind::Completed { changes } | OutcomeKind::Failed { changes, .. } =
            &outcome.outcome
        {
            for change in changes {
                if !affected_paths.contains(&change.path) {
                    affected_paths.push(change.path.clone());
                }
            }
        }
    }
    (outcomes, affected_paths)
}

/// Executes one patch (the dsh `executePatch`).
fn execute_patch(
    deps: &FsToolDeps<'_>,
    patch: &str,
    policy: Option<&Value>,
    cwd: Option<&str>,
    actor: Option<&str>,
) -> PatchReport {
    let parsed = match fs_patch::parse_patch(patch) {
        Ok(parsed) => parsed,
        Err(error) => {
            return PatchReport::Syntax(Failure {
                code: "PATCH_SYNTAX".to_owned(),
                message: error.to_string(),
                hunk_line: None,
            });
        }
    };
    let (operations, mut refusals) = plan_patch(deps, &parsed, policy, cwd);
    let mut all: Vec<Refusal> = Vec::new();
    all.append(&mut refusals);
    all.extend(preflight_patch(deps, policy, cwd, actor, &operations));
    all.sort_by_key(|refusal| refusal.operation.index);
    if !all.is_empty() {
        return PatchReport::Preflight(all);
    }
    let (outcomes, affected_paths) = commit_patch(deps, policy, actor, &operations);
    PatchReport::Commit {
        outcomes,
        affected_paths,
    }
}

/// Converts a report into the canonical commit value, or rejects while
/// no disk change exists (the dsh `patchToolValue`).
fn patch_tool_value(report: PatchReport) -> Result<Value, BodyError> {
    match report {
        PatchReport::Syntax(failure) => Err(rejection(&failure)),
        PatchReport::Preflight(refusals) => {
            let (first, rest) = refusals
                .split_first()
                .ok_or_else(|| BodyError::plain("patch preflight produced no refusal"))?;
            Err(refusal_error(first, rest))
        }
        PatchReport::Commit {
            outcomes,
            affected_paths,
        } => {
            if let Some(first) = outcomes.first()
                && let OutcomeKind::Failed { failure, changes } = &first.outcome
                && changes.is_empty()
                && outcomes[1..]
                    .iter()
                    .all(|outcome| matches!(outcome.outcome, OutcomeKind::Skipped))
            {
                let refusal = Refusal {
                    operation: first.operation.clone(),
                    failure: failure.clone(),
                };
                return Err(refusal_error(&refusal, &[]));
            }
            Ok(json!({
                "phase": "commit",
                "cancelled": false,
                "operations": outcomes.iter().map(OperationOutcome::to_json).collect::<Vec<_>>(),
                "affectedPaths": affected_paths,
            }))
        }
    }
}

/// Executes one `apply_patch` call (dsh `applyApplyPatchTool.execute`).
///
/// # Errors
///
/// The argument refusal, the escalation refusal, or the patch
/// syntax/preflight/first-operation refusal.
pub fn execute(
    deps: &FsToolDeps<'_>,
    arguments: &Value,
    call_id: &str,
    agent: Option<&str>,
) -> Result<Value, BodyError> {
    let input = parse_args(arguments).map_err(BodyError::plain)?;
    let policy = fs_sandbox::resolve_policy(
        deps.seams,
        arguments,
        agent,
        call_id,
        TOOL_NAME,
        deps.advertised,
    )?;
    let cwd = session_cwd(deps.seams, agent)?;
    let report = execute_patch(deps, &input, policy.as_ref(), cwd.as_deref(), agent);
    patch_tool_value(report)
}

/// Whether the patch did not finish every operation (the dsh
/// `patchStopped`).
fn patch_stopped(value: &Value) -> bool {
    value.get("cancelled").and_then(Value::as_bool) == Some(true)
        || value
            .get("operations")
            .and_then(Value::as_array)
            .is_some_and(|operations| {
                operations.iter().any(|operation| {
                    operation.get("status").and_then(Value::as_str) != Some("completed")
                })
            })
}

fn completed_lines(operations: &[Value]) -> Vec<String> {
    let mut lines = Vec::new();
    for kind in ["add", "update", "delete"] {
        for operation in operations {
            if operation.get("status").and_then(Value::as_str) != Some("completed") {
                continue;
            }
            let actual = operation
                .get("kind")
                .and_then(Value::as_str)
                .unwrap_or_default();
            let grouped = if actual == "move" { "update" } else { actual };
            if grouped != kind {
                continue;
            }
            let marker = match kind {
                "add" => "A",
                "delete" => "D",
                _ => "M",
            };
            let path = operation
                .get("destination")
                .and_then(Value::as_str)
                .or_else(|| operation.get("path").and_then(Value::as_str))
                .unwrap_or_default();
            lines.push(format!("{marker} {path}"));
        }
    }
    lines
}

/// Renders the patch result text (the dsh `renderPatch`).
///
/// # Errors
///
/// The value shape refusal.
pub fn render(_arguments: &Value, value: &Value) -> Result<Vec<Value>, String> {
    let operations = value
        .get("operations")
        .and_then(Value::as_array)
        .ok_or_else(|| "apply_patch render requires operations".to_owned())?;
    if !patch_stopped(value) {
        let text = if operations.is_empty() {
            "Success. No operations in patch.".to_owned()
        } else {
            let mut lines = vec!["Success. Updated the following files:".to_owned()];
            lines.extend(completed_lines(operations));
            lines.join("\n")
        };
        return Ok(vec![json!({ "type": "text", "text": text })]);
    }
    let completed = operations
        .iter()
        .filter(|operation| operation.get("status").and_then(Value::as_str) == Some("completed"))
        .count();
    let mut lines = vec![format!(
        "Patch stopped after {completed} of {} operations.",
        operations.len()
    )];
    if completed > 0 {
        lines.push("Completed:".to_owned());
        lines.extend(completed_lines(operations));
    }
    for (status, title) in [
        ("failed", "Failed:"),
        ("unknown", "Outcome unknown:"),
        ("skipped", "Not executed:"),
    ] {
        let matching: Vec<&Value> = operations
            .iter()
            .filter(|operation| operation.get("status").and_then(Value::as_str) == Some(status))
            .collect();
        if matching.is_empty() {
            continue;
        }
        lines.push(title.to_owned());
        for operation in matching {
            let index = operation
                .get("index")
                .and_then(Value::as_u64)
                .unwrap_or_default();
            let kind = operation
                .get("kind")
                .and_then(Value::as_str)
                .unwrap_or_default();
            let path = operation
                .get("path")
                .and_then(Value::as_str)
                .unwrap_or_default();
            let label = format!("- operation {} ({kind} {path}", index + 1);
            if status == "skipped" {
                lines.push(format!("{label})"));
                continue;
            }
            let destination = operation
                .get("destination")
                .and_then(Value::as_str)
                .map_or_else(String::new, |destination| format!(" -> {destination}"));
            let patch_line = operation
                .get("patchLine")
                .and_then(Value::as_u64)
                .unwrap_or_default();
            let message = operation
                .get("message")
                .and_then(Value::as_str)
                .unwrap_or_default();
            lines.push(format!(
                "{label}{destination}, patch line {patch_line}): {message}"
            ));
            if status == "failed"
                && kind == "move"
                && operation
                    .get("changes")
                    .and_then(Value::as_array)
                    .is_some_and(|changes| !changes.is_empty())
            {
                let destination = operation
                    .get("destination")
                    .and_then(Value::as_str)
                    .unwrap_or_default();
                lines.push(format!(
                    "  destination {destination} was written; source {path} remains"
                ));
            }
        }
    }
    Ok(vec![json!({ "type": "text", "text": lines.join("\n") })])
}

/// Derives hunks only from known completed effects, including a partial
/// move destination (the dsh `patchPresentationMeta`).
///
/// # Errors
///
/// The value shape refusal.
pub fn presentation_meta(_arguments: &Value, value: &Value) -> Result<Value, String> {
    let operations = value
        .get("operations")
        .and_then(Value::as_array)
        .ok_or_else(|| "apply_patch meta requires operations".to_owned())?;
    let mut diffs: Vec<Value> = Vec::new();
    for operation in operations {
        let status = operation
            .get("status")
            .and_then(Value::as_str)
            .unwrap_or_default();
        if status != "completed" && status != "failed" {
            continue;
        }
        let Some(changes) = operation.get("changes").and_then(Value::as_array) else {
            continue;
        };
        for change in changes {
            let path = change
                .get("path")
                .and_then(Value::as_str)
                .unwrap_or_default();
            let before = change.get("before").and_then(Value::as_str);
            let after = change.get("after").and_then(Value::as_str);
            let Some(before) = before else {
                continue;
            };
            match after {
                None => diffs.push(json!({ "path": path, "oldText": before, "newText": "" })),
                Some(after) => {
                    for hunk in crate::fs_diff::compute_hunk_diffs(path, before, after) {
                        diffs.push(json!({
                            "path": hunk.path,
                            "oldText": hunk.old_text,
                            "newText": hunk.new_text,
                        }));
                    }
                }
            }
        }
    }
    Ok(json!({
        "diffs": diffs,
        "stopped": patch_stopped(value),
    }))
}

/// Previews the requested operations without resolving paths or
/// reading the filesystem (the dsh `presentPatchCall`).
#[must_use]
pub fn present_call(arguments: &Value) -> Value {
    let Ok(patch) = parse_args(arguments) else {
        return Value::Null;
    };
    let Ok(operations) = fs_patch::parse_patch(&patch) else {
        return Value::Null;
    };
    let mut diffs: Vec<Value> = Vec::new();
    let mut paths: Vec<String> = Vec::new();
    for operation in &operations {
        match operation {
            PatchOperation::Add { path, content, .. } => {
                diffs.push(json!({ "path": path, "oldText": Value::Null, "newText": content }));
                if !paths.contains(path) {
                    paths.push(path.clone());
                }
            }
            PatchOperation::Delete { path, .. } => {
                if !paths.contains(path) {
                    paths.push(path.clone());
                }
            }
            PatchOperation::Update {
                path,
                move_to,
                hunks,
                ..
            } => {
                let old_text: String = hunks
                    .iter()
                    .flat_map(|hunk| hunk.old_lines.iter().cloned())
                    .collect::<Vec<_>>()
                    .join("\n");
                let new_text: String = hunks
                    .iter()
                    .flat_map(|hunk| hunk.new_lines.iter().cloned())
                    .collect::<Vec<_>>()
                    .join("\n");
                diffs.push(json!({
                    "path": path,
                    "oldText": if old_text.is_empty() { Value::Null } else { json!(old_text) },
                    "newText": new_text,
                }));
                if !paths.contains(path) {
                    paths.push(path.clone());
                }
                if let Some(move_to) = move_to
                    && !paths.contains(move_to)
                {
                    paths.push(move_to.clone());
                }
            }
        }
    }
    let count = paths.len();
    json!({
        "card": "diff",
        "title": format!("Apply patch ({count} {})", if count == 1 { "file" } else { "files" }),
        "diffs": diffs,
        "locations": paths.iter().map(|path| json!({ "path": path })).collect::<Vec<_>>(),
    })
}

/// Presents applied metadata; failed or missing metadata uses generic
/// result rendering (the dsh `presentPatchResult`).
#[must_use]
pub fn present_result(_arguments: &Value, result: &Value) -> Option<Value> {
    if result.get("isError").and_then(Value::as_bool) == Some(true) {
        return None;
    }
    let meta = result.get("meta").filter(|meta| !meta.is_null());
    let diffs = crate::fs_diff::diffs_from_meta(meta)?;
    let stopped = meta
        .and_then(|meta| meta.get("stopped"))
        .and_then(Value::as_bool)
        == Some(true);
    Some(json!({
        "card": "diff",
        "title": if stopped { "Apply patch (stopped)" } else { "Apply patch" },
        "diffs": diffs
            .iter()
            .map(|hunk| json!({
                "path": hunk.path,
                "oldText": hunk.old_text,
                "newText": hunk.new_text,
            }))
            .collect::<Vec<_>>(),
    }))
}

/// Serves one `apply_patch` method invocation (the tool-row faces).
///
/// # Errors
///
/// The payload decode refusal, an unknown method, or the body reply
/// encode refusal.
pub fn serve(deps: &FsToolDeps<'_>, method: u32, request: &Value) -> Result<Vec<u8>, String> {
    let reply = match method {
        crate::service::METHOD_APPLY_PATCH_EXECUTE => {
            return serve_execute(deps, request);
        }
        crate::service::METHOD_APPLY_PATCH_RENDER => {
            json!(render(&request["args"], &request["value"])?)
        }
        crate::service::METHOD_APPLY_PATCH_PRESENTATION_META => {
            json!(presentation_meta(&request["args"], &request["value"])?)
        }
        crate::service::METHOD_APPLY_PATCH_PRESENT_CALL => present_call(&request["args"]),
        crate::service::METHOD_APPLY_PATCH_PRESENT_RESULT => {
            present_result(&request["args"], &request["result"]).unwrap_or(Value::Null)
        }
        other => return Err(format!("unknown apply_patch method {other}")),
    };
    serde_json::to_vec(&reply).map_err(|error| format!("apply_patch reply encode failed: {error}"))
}

/// Serves one `apply_patch` execute frame (the tool-row body protocol).
///
/// # Errors
///
/// The frame decode or body reply encode refusal.
pub fn serve_execute(deps: &FsToolDeps<'_>, request: &Value) -> Result<Vec<u8>, String> {
    let call = request
        .get("call")
        .ok_or_else(|| "builtin-tools execute payload requires call".to_string())?;
    let call_id = call
        .get("call_id")
        .and_then(Value::as_str)
        .unwrap_or_default();
    let agent = call.get("agent").and_then(Value::as_str);
    let arguments = call.get("arguments").cloned().unwrap_or(Value::Null);
    match execute(deps, &arguments, call_id, agent) {
        Ok(value) => serde_json::to_vec(&json!({ "value": value }))
            .map_err(|error| format!("body reply encode failed: {error}")),
        Err(error) => {
            let body = match error.code {
                Some(code) => {
                    json!({ "error": { "code": code, "message": error.message, "name": error.name } })
                }
                None => json!({ "error": { "message": error.message, "name": error.name } }),
            };
            serde_json::to_vec(&body).map_err(|error| format!("body error encode failed: {error}"))
        }
    }
}

#[cfg(test)]
mod tests;
