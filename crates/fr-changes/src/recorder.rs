// Rust guideline compliant 2026-11-26
//! Per-session turn recorder (the dsh `recorder.ts` port): snapshots,
//! captures around file-tool edits, the turn-end diff, and the records
//! kept until disposal.
//!
//! The dsh recorder serializes its work on one promise chain per
//! session and appends `workspace/changes` through the live Session
//! handle; the fr recorder serializes on a dedicated OS thread (the
//! Q42A'/Q46 worker judgment) and appends through the
//! session-persistence faces — the live append when the session is
//! live, the cold append otherwise (the dsh
//! cold-operations-never-construct-a-Session ruling carried through the
//! wire surface; the append seam decides which arm serves).

use std::collections::{BTreeMap, BTreeSet};
use std::io::Write as _;
use std::sync::mpsc::{Receiver, Sender};
use std::sync::{Arc, Mutex};

use crate::capture::{Capture, capture_file, same_capture};
use crate::compare::{self, Comparison};
use crate::git::{
    GitRunner, GitWorkspace, blob_text, diff_trees, gitlink_paths, ignored_paths,
    locate_git_workspace, snapshot_tree, tree_blob,
};
use crate::paths::{
    canonical_path, compare_display, display_path_of, durable_path_of, is_inside,
    is_temporary_path, temporary_roots,
};

/// One file changed during a turn (the dsh `WorkspaceChangedFile`).
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ChangedFile {
    /// Path relative to the session working directory, or an absolute
    /// host path outside it.
    pub path: String,
    /// Sort key and label: the relative path inside the working
    /// directory, a `../` path for repository files above it, a `~`
    /// path under the home directory, otherwise the absolute path.
    /// Always slash-separated.
    pub display: String,
    /// Lines added; zero for a binary or oversized file.
    pub added: u64,
    /// Lines deleted; zero for a binary or oversized file.
    pub deleted: u64,
    /// Present when git reported the file as binary, or when a captured
    /// side holds a NUL byte.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub binary: Option<bool>,
    /// Present when a captured side exceeded `max-file-bytes`; the file
    /// is listed without counts or comparison.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub oversized: Option<bool>,
}

/// Files changed during one top-level turn (the dsh
/// `WorkspaceChangesSummary`), kept until disposal.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ChangesSummary {
    /// The turn whose file changes this summary describes.
    pub turn: u64,
    /// The session working directory `path` values are relative to.
    pub cwd: String,
    /// Changed files in `display` order, capped at `max-files`.
    pub files: Vec<ChangedFile>,
    /// Complete changed-file count, including files omitted by the cap.
    pub total: usize,
    /// Lines added over every changed file, including files omitted by
    /// the cap.
    pub added: u64,
    /// Lines deleted over every changed file, including files omitted
    /// by the cap.
    pub deleted: u64,
    /// Git tree ids of the turn-start and turn-end snapshots; absent
    /// when no snapshot was taken.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub snapshot: Option<SnapshotPair>,
}

/// The turn-start and turn-end snapshot tree ids (the dsh
/// `snapshot` field).
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SnapshotPair {
    /// The turn-start tree id.
    pub before: String,
    /// The turn-end tree id.
    pub after: String,
}

/// One unified-diff hunk (the dsh `WorkspaceDiffHunk`); the compare
/// module's shape re-exported (one type, two read sites).
pub use crate::compare::DiffHunk;

/// The comparison of one listed file's turn-start and turn-end contents
/// (the dsh `WorkspaceFileDiff`).
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum FileDiff {
    /// Two comparable text sides.
    Text {
        /// The listed file's `path`.
        path: String,
        /// The listed file's `display`.
        display: String,
        /// Whether the file existed at turn start.
        before: bool,
        /// Whether the file existed at turn end.
        after: bool,
        /// Hunks in file order; empty when both sides hold the same
        /// lines.
        hunks: Vec<DiffHunk>,
        /// True when the line comparison degraded to whole-file
        /// replacement.
        coarse: bool,
    },
    /// A side git reported as binary or that holds a NUL byte.
    Binary {
        /// The listed file's `path`.
        path: String,
        /// The listed file's `display`.
        display: String,
    },
    /// A side larger than `max-file-bytes`.
    Oversized {
        /// The listed file's `path`.
        path: String,
        /// The listed file's `display`.
        display: String,
    },
}

/// The session append seam (the dsh `session.append` call site): the
/// plugin shell binds the wire faces here, the domain stays wire-free.
pub trait AppendChangesEvent: Send + Sync + std::fmt::Debug {
    /// Appends the `workspace/changes` event (the dsh
    /// `session.append('workspace/changes', {turn})`) and answers the
    /// committed event's sequence number.
    ///
    /// # Errors
    ///
    /// The append's own refusal family.
    fn append(&self, session_id: &str, turn: u64) -> Result<u64, String>;
}

/// Facts shared by every recorder of one plugin instance (the dsh
/// `RecorderEnvironment`).
#[derive(Clone, Debug)]
pub struct RecorderEnvironment {
    /// The resolved runner, or `None` when git is unavailable and no
    /// snapshot is taken.
    pub git: Option<GitRunner>,
    /// Directory that receives each session's temporary directory.
    pub temp_root: String,
    /// Maximum files carried by one summary.
    pub max_files: usize,
    /// Inclusive byte cap on a captured copy and on a snapshot blob
    /// read for a comparison.
    pub max_file_bytes: usize,
}

/// The located repository and its runner (the dsh `Repository` pair).
#[derive(Clone)]
struct Repository {
    /// The runner the repository's commands drive.
    git: GitRunner,
    /// The located workspace.
    workspace: GitWorkspace,
}

/// The turn-start snapshot of a located repository (the dsh
/// `Baseline`).
#[derive(Clone)]
struct Baseline {
    /// The located repository.
    repository: Repository,
    /// The snapshot tree id.
    tree: String,
}

/// Where one readable side of a listed file's content lives (the dsh
/// `ContentSource`).
#[derive(Clone)]
enum ContentSource {
    /// A path in a snapshot tree; absence, size, and text are read from
    /// git when asked for.
    Snapshot {
        /// The repository the tree belongs to.
        repository: Repository,
        /// The snapshot tree id.
        tree: String,
        /// The repo-relative path.
        path: String,
    },
    /// A stored content-addressed capture.
    Capture(Capture),
}

/// What a listed file's comparison is served from (the dsh
/// `FileSources`): a refusal decided when the turn was recorded, or the
/// two sides to read and compare when asked for.
#[derive(Clone)]
#[expect(
    clippy::large_enum_variant,
    reason = "the two sides are the record's whole payload and read once per diff; boxing would add one indirection to every comparison for no memory win"
)]
enum FileSources {
    /// The comparison refuses wholesale: `"binary"` or `"oversized"`.
    Refusal(&'static str),
    /// The two sides to read and compare.
    Sides {
        /// The turn-start side.
        before: ContentSource,
        /// The turn-end side.
        after: ContentSource,
    },
}

/// A listed file with the sources of its two sides (the dsh `Listed`).
struct Listed {
    file: ChangedFile,
    sources: FileSources,
}

/// One turn's accumulated facts (the dsh `TurnState`); a new turn gets
/// a new state so queued work for an older turn keeps its own.
struct TurnState {
    /// The turn ordinal.
    turn: u64,
    /// The turn-start snapshot once it exists. `None` means no
    /// repository or no git, so the turn summarizes file-tool captures
    /// only.
    baseline: Option<Baseline>,
    /// Content of each file-tool-mutated path before the turn's first
    /// mutation of it, by canonical absolute path.
    captures: BTreeMap<String, Capture>,
    /// Whether a record already landed for this turn (the dsh
    /// `recordedAfterSeq` emptiness gate: an empty record never
    /// supersedes; a re-fired record replaces by its own event).
    recorded: bool,
}

impl TurnState {
    /// Fresh per-turn state (the dsh `freshState`).
    const fn fresh(turn: u64) -> Self {
        Self {
            turn,
            baseline: None,
            captures: BTreeMap::new(),
            recorded: false,
        }
    }
}

/// Canonical paths every comparison and display uses (the dsh
/// `Paths`), resolved once per session.
struct ResolvedPaths {
    /// Canonical session working directory for repository discovery
    /// and display paths.
    cwd: String,
    /// Canonical home directory abbreviated as `~` in display paths.
    home: String,
    /// Temporary roots whose files outside the workspace never enter a
    /// summary.
    temporary_roots: Vec<String>,
}

/// A served summary with the content sources of its listed files (the
/// dsh `TurnRecord`), index-aligned with `summary.files`.
struct TurnRecord {
    summary: ChangesSummary,
    sources: Vec<FileSources>,
}

/// Commands the shell thread serves (the dsh enqueue task shapes).
enum Command {
    /// `turn/start`: fresh per-turn state plus the baseline snapshot.
    Start(u64),
    /// Capture the path's current content (the capture-before wire
    /// twin; the answer reports whether the snapshot landed).
    Capture {
        /// Canonical absolute path.
        path: String,
        /// Where the answer goes.
        reply: Sender<bool>,
    },
    /// `turn/end`: record the turn's changes.
    End(u64),
    /// Forget every record and drop the scratch directory (the dsh
    /// `dispose`).
    Dispose {
        /// Where the completion signal goes.
        reply: Sender<()>,
    },
}

/// The per-session turn recorder.
///
/// One shell thread serializes every snapshot, capture, and record for
/// one session (the dsh promise chain's OS-thread twin); the public
/// faces enqueue commands and the reads answer from the settled records.
pub struct TurnRecorder {
    /// The session the recorder serves.
    session_id: String,
    /// The byte cap the diff reads honor (the spawn environment's
    /// `max_file_bytes`).
    max_file_bytes: usize,
    /// The command sender.
    sender: Mutex<Option<Sender<Command>>>,
    /// The shell thread handle (teardown joins it).
    worker: Mutex<Option<std::thread::JoinHandle<()>>>,
    /// The settled records, by the sequence of the event that announced
    /// them (the shell thread publishes, the reads answer).
    records: Arc<Mutex<BTreeMap<u64, TurnRecord>>>,
}

impl std::fmt::Debug for TurnRecorder {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("TurnRecorder")
            .field("session_id", &self.session_id)
            .finish_non_exhaustive()
    }
}

impl TurnRecorder {
    /// Spawns the recorder (the dsh constructor): one shell thread owns
    /// the per-session state, the scratch directory, and the append
    /// calls.
    ///
    /// # Panics
    ///
    /// The shell thread cannot spawn (thread-exhaustion level failure).
    #[must_use]
    pub fn spawn(
        session_id: &str,
        cwd: &str,
        env: RecorderEnvironment,
        append: Arc<dyn AppendChangesEvent>,
    ) -> Arc<Self> {
        let (sender, receiver) = std::sync::mpsc::channel();
        let records: Arc<Mutex<BTreeMap<u64, TurnRecord>>> = Arc::new(Mutex::new(BTreeMap::new()));
        let max_file_bytes = env.max_file_bytes;
        let session = session_id.to_owned();
        let working_dir = cwd.to_owned();
        let shared = Arc::clone(&records);
        let worker = std::thread::Builder::new()
            .name(format!("fr-changes-{session_id}"))
            .spawn(move || {
                shell_loop(&session, &working_dir, &receiver, &env, append, shared);
            })
            .expect("the recorder shell thread spawns");
        Arc::new(Self {
            session_id: session_id.to_owned(),
            max_file_bytes,
            sender: Mutex::new(Some(sender)),
            worker: Mutex::new(Some(worker)),
            records,
        })
    }

    /// The session the recorder serves.
    #[must_use]
    pub fn session_id(&self) -> &str {
        &self.session_id
    }

    /// Opens a turn with fresh per-turn state and queues its baseline
    /// snapshot (the dsh `start`).
    pub fn start(&self, turn: u64) {
        self.send(Command::Start(turn));
    }

    /// Captures the path's current content as the turn's before
    /// snapshot (the capture-before wire twin; the answer reports
    /// whether the capture landed — the tool body proceeds regardless).
    pub fn capture(&self, path: &str) -> bool {
        let sender = self
            .sender
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clone();
        let Some(sender) = sender else {
            return false;
        };
        let (reply, answer) = std::sync::mpsc::channel();
        if sender
            .send(Command::Capture {
                path: canonical_path(path),
                reply,
            })
            .is_err()
        {
            return false;
        }
        answer.recv().unwrap_or(false)
    }

    /// Records the turn's changes after `turn/end` (the dsh
    /// stopping+end pair's single trigger surface).
    pub fn end(&self, turn: u64) {
        self.send(Command::End(turn));
    }

    /// Forgets every record and drops the scratch directory (the dsh
    /// `dispose`).
    pub fn dispose(&self) {
        let sender = self
            .sender
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .take();
        let worker = self
            .worker
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .take();
        if let Some(sender) = sender {
            let (reply, done) = std::sync::mpsc::channel();
            if sender.send(Command::Dispose { reply }).is_ok() {
                let _ = done.recv();
            }
        }
        if let Some(worker) = worker {
            let _ = worker.join();
        }
        self.records
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clear();
    }

    /// The summary one `workspace/changes` event announced (the dsh
    /// `summary`), or `None` once disposed or never recorded.
    #[must_use]
    pub fn summary(&self, seq: u64) -> Option<ChangesSummary> {
        self.records
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .get(&seq)
            .map(|record| record.summary.clone())
    }

    /// One record's listed file and its side sources under the lock
    /// (the guard drops here, so the side reads below stay lock-free).
    fn lookup_record(
        records: &Mutex<BTreeMap<u64, TurnRecord>>,
        seq: u64,
        index: usize,
    ) -> Option<(ChangedFile, FileSources)> {
        let guard = records
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let record = guard.get(&seq)?;
        let picked = match (record.summary.files.get(index), record.sources.get(index)) {
            (Some(file), Some(sources)) => Some((file.clone(), sources.clone())),
            _ => None,
        };
        drop(guard);
        picked
    }

    /// Compares one listed file's contents at turn start and turn end
    /// (the dsh `diff`), or `None` for an unknown sequence or index.
    ///
    /// # Errors
    ///
    /// A snapshot read failure while the recorder lives.
    pub fn diff(&self, seq: u64, index: usize) -> Result<Option<FileDiff>, String> {
        let Some((file, sources)) = Self::lookup_record(&self.records, seq, index) else {
            return Ok(None);
        };
        let FileSources::Refusal(kind) = sources else {
            let FileSources::Sides { before, after } = sources else {
                return Ok(None);
            };
            let max_bytes = self.max_file_bytes;
            let before = read_side(&before, max_bytes)?;
            let after = read_side(&after, max_bytes)?;
            if matches!(before, SideText::Oversized) || matches!(after, SideText::Oversized) {
                return Ok(Some(FileDiff::Oversized {
                    path: file.path,
                    display: file.display,
                }));
            }
            let comparison = compare_sides(&before, &after);
            return Ok(Some(FileDiff::Text {
                path: file.path,
                display: file.display,
                before: !matches!(before, SideText::Absent),
                after: !matches!(after, SideText::Absent),
                hunks: comparison.hunks,
                coarse: comparison.coarse,
            }));
        };
        Ok(Some(match kind {
            "binary" => FileDiff::Binary {
                path: file.path,
                display: file.display,
            },
            _ => FileDiff::Oversized {
                path: file.path,
                display: file.display,
            },
        }))
    }
}

impl TurnRecorder {
    /// Enqueues one command (a closed channel is the disposed shape;
    /// the enqueue stays silent).
    fn send(&self, command: Command) {
        let sender = self
            .sender
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clone();
        if let Some(sender) = sender {
            let _ = sender.send(command);
        }
    }
}

/// One side's decoded text (the dsh `readSide` result family).
enum SideText {
    /// The file did not exist.
    Absent,
    /// A snapshot side beyond the byte cap.
    Oversized,
    /// The decoded text.
    Text(String),
}

/// Reads one side (the dsh `readSide`): absent, oversized, or the
/// decoded text.
fn read_side(source: &ContentSource, max_bytes: usize) -> Result<SideText, String> {
    match source {
        ContentSource::Capture(Capture::Absent) => Ok(SideText::Absent),
        ContentSource::Capture(Capture::Oversized) => Ok(SideText::Oversized),
        ContentSource::Capture(Capture::File { file, .. }) => Ok(SideText::Text(
            fr_fs_util::read_to_string_bounded(
                file,
                fr_fs_util::TOOL_READ_LIMIT,
                "change capture read",
            )
            .map_err(|error| error.to_string())?,
        )),
        ContentSource::Snapshot {
            repository,
            tree,
            path,
        } => {
            let Some(blob) = tree_blob(&repository.git, &repository.workspace, tree, path)? else {
                return Ok(SideText::Absent);
            };
            if blob.size > max_bytes as u64 {
                return Ok(SideText::Oversized);
            }
            Ok(SideText::Text(blob_text(
                &repository.git,
                &repository.workspace,
                &blob.oid,
                max_bytes as u64,
            )?))
        }
    }
}

/// Compares two decoded sides (the dsh `compareText(before, after)`
/// call site), lifting the absent sides to the empty text.
fn compare_sides(before: &SideText, after: &SideText) -> Comparison {
    let before = match before {
        SideText::Text(text) => Some(text.as_str()),
        _ => None,
    };
    let after = match after {
        SideText::Text(text) => Some(text.as_str()),
        _ => None,
    };
    compare::compare_text(before, after)
}

/// The per-session shell state (the dsh `TurnRecorder` instance
/// fields, held by the shell thread).
struct ShellState {
    /// The open turn; before the first `turn/start` it is a fresh state
    /// of turn zero no event can match.
    state: TurnState,
    /// The announced session working directory (the summary's `cwd`,
    /// canonicalized on the first turn).
    cwd: String,
    /// Canonical paths, resolved by the first turn.
    paths: Option<ResolvedPaths>,
    /// The located repository, reused across turns once found; `None`
    /// keeps retrying each turn.
    repository: Option<Repository>,
    /// Temporary directory holding this session's snapshot objects,
    /// scratch indexes, and captured copies.
    scratch: Option<String>,
}

/// The shell loop (the dsh promise chain): one command at a time, a
/// failure logs and the next command proceeds (the dsh
/// `warnUnlessDisposed` containment).
#[expect(
    clippy::needless_pass_by_value,
    reason = "both Arcs cross into the shell thread, so the owned values are the point (a reference would not outlive spawn)"
)]
fn shell_loop(
    session_id: &str,
    cwd: &str,
    receiver: &Receiver<Command>,
    env: &RecorderEnvironment,
    append: Arc<dyn AppendChangesEvent>,
    records: Arc<Mutex<BTreeMap<u64, TurnRecord>>>,
) {
    let mut shell = ShellState {
        state: TurnState::fresh(0),
        cwd: cwd.to_owned(),
        paths: None,
        repository: None,
        scratch: None,
    };
    while let Ok(command) = receiver.recv() {
        match command {
            Command::Start(turn) => {
                if let Err(error) = handle_start(&mut shell, env, turn) {
                    shell_warn(session_id, &error);
                }
            }
            Command::Capture { path, reply } => {
                let captured = handle_capture(&mut shell, env, &path);
                let _ = reply.send(captured);
            }
            Command::End(turn) => {
                if let Err(error) = handle_end(session_id, &mut shell, env, &append, &records, turn)
                {
                    shell_warn(session_id, &error);
                }
            }
            Command::Dispose { reply } => {
                if let Some(scratch) = shell.scratch.take() {
                    let _ = std::fs::remove_dir_all(&scratch);
                }
                let _ = reply.send(());
                return;
            }
        }
    }
}

/// One warning line (the dsh `warn` sink; the kernel logger surface).
fn shell_warn(session_id: &str, message: &str) {
    let _ = writeln!(
        std::io::stderr(),
        "workspace-changes: session {session_id}: {message}"
    );
}

/// Opens a turn (the dsh `start` task): fresh state plus the baseline
/// snapshot.
fn handle_start(
    shell: &mut ShellState,
    env: &RecorderEnvironment,
    turn: u64,
) -> Result<(), String> {
    shell.state = TurnState::fresh(turn);
    if shell.paths.is_none() {
        shell.paths = Some(ResolvedPaths {
            cwd: canonical_path(&shell.cwd),
            home: canonical_path(&home_dir()),
            temporary_roots: temporary_roots(),
        });
    }
    let Some(git) = env.git.clone() else {
        return Ok(());
    };
    let cwd = shell
        .paths
        .as_ref()
        .map(|paths| paths.cwd.clone())
        .unwrap_or_default();
    if shell.repository.is_none() {
        let scratch = scratch_dir(&mut shell.scratch, &env.temp_root)?;
        let Some(workspace) = locate_git_workspace(&git, &cwd, &scratch)? else {
            return Ok(());
        };
        shell.repository = Some(Repository {
            git: git.clone(),
            workspace,
        });
    }
    let Some(repository) = shell.repository.clone() else {
        return Ok(());
    };
    let tree = snapshot_tree(&repository.git, &repository.workspace)?;
    shell.state.baseline = Some(Baseline {
        repository: Repository {
            git,
            workspace: repository.workspace,
        },
        tree,
    });
    Ok(())
}

/// The home directory (the dsh `homedir()`).
fn home_dir() -> String {
    fr_config::process::var("HOME").unwrap_or_default()
}

/// The session's temporary directory, created on first use (the dsh
/// `scratchDir`).
fn scratch_dir(scratch: &mut Option<String>, temp_root: &str) -> Result<String, String> {
    if let Some(existing) = scratch {
        return Ok(existing.clone());
    }
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|value| value.as_nanos())
        .unwrap_or_default();
    let created = std::path::Path::new(temp_root)
        .join(format!(
            "fr-workspace-changes-{nanos:x}-{}",
            std::process::id()
        ))
        .to_string_lossy()
        .into_owned();
    std::fs::create_dir_all(&created).map_err(|error| error.to_string())?;
    *scratch = Some(created.clone());
    Ok(created)
}

/// Captures one path before the tool mutates it (the dsh `capture`
/// task): only the turn's first mutation of a path captures it.
fn handle_capture(shell: &mut ShellState, env: &RecorderEnvironment, path: &str) -> bool {
    if shell.paths.is_none() {
        // Before the first turn there is no session state to attach a
        // capture to (the dsh `paths === undefined` early return).
        return false;
    }
    let absolute = canonical_path(path);
    if shell.state.captures.contains_key(&absolute) {
        return true;
    }
    let Ok(scratch) = scratch_dir(&mut shell.scratch, &env.temp_root) else {
        return false;
    };
    let captures_dir = std::path::Path::new(&scratch)
        .join("captures")
        .to_string_lossy()
        .into_owned();
    match capture_file(&absolute, &captures_dir, env.max_file_bytes) {
        Ok(Some(capture)) => {
            shell.state.captures.insert(absolute, capture);
            true
        }
        Ok(None) | Err(_) => false,
    }
}

/// Records the turn's changes (the dsh `record` task, fired after
/// `turn/end`).
#[expect(
    clippy::too_many_lines,
    reason = "the record task mirrors the dsh record body one stage per paragraph; splitting it would hide the correspondence"
)]
fn handle_end(
    session_id: &str,
    shell: &mut ShellState,
    env: &RecorderEnvironment,
    append: &Arc<dyn AppendChangesEvent>,
    records: &Arc<Mutex<BTreeMap<u64, TurnRecord>>>,
    turn: u64,
) -> Result<(), String> {
    if turn != shell.state.turn || shell.state.recorded {
        return Ok(());
    }
    let Some(paths) = shell.paths.as_ref() else {
        return Ok(());
    };
    let canonical_cwd = paths.cwd.clone();
    let mut listed: BTreeMap<String, Listed> = BTreeMap::new();
    let mut snapshot: Option<SnapshotPair> = None;
    if let Some(baseline) = shell.state.baseline.clone() {
        let after = snapshot_tree(&baseline.repository.git, &baseline.repository.workspace)?;
        snapshot = Some(SnapshotPair {
            before: baseline.tree.clone(),
            after: after.clone(),
        });
        for entry in diff_trees(
            &baseline.repository.git,
            &baseline.repository.workspace,
            &baseline.tree,
            &after,
        )? {
            let absolute =
                crate::paths::resolve_lexical(&baseline.repository.workspace.root, &entry.path);
            let sources = if entry.binary {
                FileSources::Refusal("binary")
            } else {
                FileSources::Sides {
                    before: ContentSource::Snapshot {
                        repository: baseline.repository.clone(),
                        tree: baseline.tree.clone(),
                        path: entry.old_path.clone().unwrap_or_else(|| entry.path.clone()),
                    },
                    after: ContentSource::Snapshot {
                        repository: baseline.repository.clone(),
                        tree: after.clone(),
                        path: entry.path.clone(),
                    },
                }
            };
            listed.insert(
                absolute.clone(),
                Listed {
                    file: changed_file(
                        &canonical_cwd,
                        &baseline.repository.workspace.root,
                        &paths.home,
                        &absolute,
                        entry.added,
                        entry.deleted,
                        entry.binary,
                        false,
                    ),
                    sources,
                },
            );
        }
    }
    // Captured paths the snapshots do not cover are compared from their
    // copies.
    let root = shell.state.baseline.as_ref().map_or_else(
        || canonical_cwd.clone(),
        |baseline| baseline.repository.workspace.root.clone(),
    );
    let captured: Vec<String> = shell
        .state
        .captures
        .keys()
        .filter(|absolute| !listed.contains_key(*absolute))
        .cloned()
        .collect();
    let in_workspace: Vec<String> = captured
        .iter()
        .filter(|absolute| is_inside(&root, absolute))
        .cloned()
        .collect();
    let mut uncovered_in_workspace: BTreeSet<String> = if shell.state.baseline.is_none() {
        // Without a snapshot the working directory itself bounds the
        // workspace: every file-tool edit counts.
        in_workspace
            .iter()
            .map(|absolute| work_tree_path(&root, absolute))
            .collect()
    } else {
        let Some(baseline) = shell.state.baseline.as_ref() else {
            return Err("the baseline vanished mid-record".to_owned());
        };
        if in_workspace.is_empty() {
            BTreeSet::new()
        } else {
            // Nested repositories and submodules are gitlinks: their
            // contents never enter the summary.
            let gitlinks = gitlink_paths(&baseline.repository.git, &baseline.repository.workspace)?;
            let candidates: Vec<String> = in_workspace
                .iter()
                .filter(|absolute| {
                    !gitlinks.iter().any(|link| {
                        let link_root = crate::paths::resolve_lexical(&root, link);
                        is_inside(&link_root, absolute)
                    })
                })
                .map(|absolute| work_tree_path(&root, absolute))
                .collect();
            ignored_paths(
                &baseline.repository.git,
                &baseline.repository.workspace,
                &candidates,
            )?
        }
    };
    let captures_dir = {
        let scratch = scratch_dir(&mut shell.scratch, &env.temp_root)?;
        std::path::Path::new(&scratch)
            .join("captures")
            .to_string_lossy()
            .into_owned()
    };
    for absolute in &captured {
        let uncovered = if is_inside(&root, absolute) {
            let relative = work_tree_path(&root, absolute);
            uncovered_in_workspace.remove(&relative)
        } else {
            // Outside the workspace, scratch files under a temporary
            // root stay out.
            !is_temporary_path(absolute, &paths.temporary_roots)
        };
        if !uncovered {
            continue;
        }
        let Some(before) = shell.state.captures.get(absolute).cloned() else {
            continue;
        };
        let Ok(Some(after)) = capture_file(absolute, &captures_dir, env.max_file_bytes) else {
            continue;
        };
        if same_capture(&before, &after) {
            continue;
        }
        let (added, deleted, binary, oversized, sources) = classify_pair(&before, &after);
        listed.insert(
            absolute.clone(),
            Listed {
                file: changed_file(
                    &canonical_cwd,
                    &root,
                    &paths.home,
                    absolute,
                    added,
                    deleted,
                    binary,
                    oversized,
                ),
                sources,
            },
        );
    }
    let mut sorted: Vec<Listed> = listed.into_values().collect();
    // An empty list records nothing (and no event supersedes one that
    // never fired).
    if sorted.is_empty() {
        return Ok(());
    }
    sorted.sort_by(|a, b| compare_display(&a.file.display, &b.file.display));
    let total = sorted.len();
    let added: u64 = sorted.iter().map(|entry| entry.file.added).sum();
    let deleted: u64 = sorted.iter().map(|entry| entry.file.deleted).sum();
    let kept: Vec<Listed> = sorted.into_iter().take(env.max_files).collect();
    let files: Vec<ChangedFile> = kept.iter().map(|entry| entry.file.clone()).collect();
    let sources: Vec<FileSources> = kept.into_iter().map(|entry| entry.sources).collect();
    let seq = append.append(session_id, turn)?;
    shell.state.recorded = true;
    records
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .insert(
            seq,
            TurnRecord {
                summary: ChangesSummary {
                    turn,
                    cwd: shell.cwd.clone(),
                    files,
                    total,
                    added,
                    deleted,
                    snapshot,
                },
                sources,
            },
        );
    Ok(())
}

/// Classifies one captured pair (the dsh `compared`): an oversized side
/// lists the file without counts and refuses its comparison, a binary
/// side likewise, and two text sides carry the counts of their line
/// comparison.
fn classify_pair(before: &Capture, after: &Capture) -> (u64, u64, bool, bool, FileSources) {
    if matches!(before, Capture::Oversized) || matches!(after, Capture::Oversized) {
        return (0, 0, false, true, FileSources::Refusal("oversized"));
    }
    let binary = |capture: &Capture| matches!(capture, Capture::File { binary: true, .. });
    if binary(before) || binary(after) {
        return (0, 0, true, false, FileSources::Refusal("binary"));
    }
    let text = |capture: &Capture| match capture {
        Capture::File { file, .. } => fr_fs_util::read_to_string_bounded(
            file,
            fr_fs_util::TOOL_READ_LIMIT,
            "change capture read",
        )
        .ok(),
        _ => None,
    };
    let comparison = compare::compare_text(text(before).as_deref(), text(after).as_deref());
    (
        comparison.added as u64,
        comparison.deleted as u64,
        false,
        false,
        FileSources::Sides {
            before: ContentSource::Capture(before.clone()),
            after: ContentSource::Capture(after.clone()),
        },
    )
}

/// The slash-separated work-tree-relative path of one absolute path.
fn work_tree_path(root: &str, absolute: &str) -> String {
    crate::paths::to_posix(
        std::path::Path::new(absolute)
            .strip_prefix(std::path::Path::new(root))
            .unwrap_or_else(|_| std::path::Path::new(absolute))
            .to_string_lossy()
            .as_ref(),
    )
}

/// Builds one listed file row (the dsh `changedFile`).
#[expect(
    clippy::too_many_arguments,
    reason = "the row mirrors the dsh Counts spread; one argument per field keeps the mapping legible"
)]
fn changed_file(
    cwd: &str,
    root: &str,
    home: &str,
    absolute: &str,
    added: u64,
    deleted: u64,
    binary: bool,
    oversized: bool,
) -> ChangedFile {
    ChangedFile {
        path: durable_path_of(absolute, cwd),
        display: display_path_of(absolute, cwd, root, home),
        added,
        deleted,
        binary: binary.then_some(true),
        oversized: oversized.then_some(true),
    }
}

impl Drop for TurnRecorder {
    fn drop(&mut self) {
        self.dispose();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicU64, Ordering};

    /// One scripted append seam: every append answers a fresh seq and
    /// records the (session, turn) pair for the pins.
    #[derive(Debug, Default)]
    struct ScriptedAppend {
        seq: AtomicU64,
        calls: Mutex<Vec<(String, u64)>>,
    }

    impl AppendChangesEvent for ScriptedAppend {
        fn append(&self, session_id: &str, turn: u64) -> Result<u64, String> {
            self.calls
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .push((session_id.to_owned(), turn));
            Ok(self.seq.fetch_add(1, Ordering::SeqCst))
        }
    }

    struct Scratch(std::path::PathBuf);

    impl Scratch {
        fn new(tag: &str) -> Self {
            let dir = std::env::temp_dir().join(format!(
                "fr-changes-recorder-{tag}-{}-{}",
                std::process::id(),
                std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .map(|value| value.as_nanos())
                    .unwrap_or_default()
            ));
            std::fs::create_dir_all(&dir).expect("scratch dir creates");
            Self(dir)
        }

        fn path(&self, name: &str) -> std::path::PathBuf {
            self.0.join(name)
        }

        fn text(&self) -> String {
            self.0.to_string_lossy().into_owned()
        }
    }

    impl Drop for Scratch {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    /// One committed git repository under the scratch directory.
    fn git_repo(scratch: &Scratch) -> String {
        let root = scratch.path("repo");
        std::fs::create_dir_all(&root).expect("repo dir creates");
        let root_text = root.to_string_lossy().into_owned();
        let runner = GitRunner::locate().expect("git resolves");
        let env = [
            ("GIT_AUTHOR_NAME", "t"),
            ("GIT_AUTHOR_EMAIL", "t@t"),
            ("GIT_COMMITTER_NAME", "t"),
            ("GIT_COMMITTER_EMAIL", "t@t"),
        ];
        let run = |args: &[&str]| {
            runner
                .run(
                    args,
                    &crate::git::GitRunOptions {
                        cwd: &root_text,
                        env: &env,
                        stdin: None,
                        max_bytes: None,
                    },
                )
                .expect("git runs")
        };
        assert_eq!(run(&["init", "-q"]).exit_code, Some(0));
        std::fs::write(root.join("tracked.txt"), "one\n").expect("tracked writes");
        assert_eq!(run(&["add", "."]).exit_code, Some(0));
        assert_eq!(run(&["commit", "-q", "-m", "init"]).exit_code, Some(0));
        root_text
    }

    /// Polls the records map until the append fired (the shell thread is
    /// asynchronous; a bounded poll keeps the test honest and fast).
    fn wait_for_record(recorder: &TurnRecorder, seq: u64) -> ChangesSummary {
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
        loop {
            if let Some(summary) = recorder.summary(seq) {
                return summary;
            }
            assert!(
                std::time::Instant::now() < deadline,
                "the record did not land in time"
            );
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
    }

    #[test]
    fn a_git_turn_records_the_tracked_change_and_serves_its_diff() {
        let scratch = Scratch::new("git-turn");
        let cwd = git_repo(&scratch);
        let append: Arc<dyn AppendChangesEvent> = Arc::new(ScriptedAppend::default());
        let recorder = TurnRecorder::spawn(
            "session-git",
            &cwd,
            RecorderEnvironment {
                git: Some(GitRunner::locate().expect("git resolves")),
                temp_root: scratch.text(),
                max_files: 500,
                max_file_bytes: 2 * 1024 * 1024,
            },
            Arc::clone(&append),
        );
        recorder.start(1);
        // Let the baseline snapshot settle before the mutation (the
        // dsh waterfall waits the same way).
        std::thread::sleep(std::time::Duration::from_millis(300));
        std::fs::write(std::path::Path::new(&cwd).join("tracked.txt"), "one\ntwo\n")
            .expect("tracked rewrites");
        recorder.end(1);
        let summary = wait_for_record(&recorder, 0);
        assert_eq!(summary.turn, 1);
        assert_eq!(summary.total, 1);
        assert_eq!(summary.files[0].path, "tracked.txt");
        assert_eq!(summary.files[0].display, "tracked.txt");
        assert_eq!(summary.files[0].added, 1);
        assert_eq!(summary.files[0].deleted, 0);
        assert!(summary.snapshot.is_some());
        let diff = recorder
            .diff(0, 0)
            .expect("the diff reads")
            .expect("the listed file compares");
        match diff {
            FileDiff::Text {
                hunks,
                coarse,
                before,
                after,
                ..
            } => {
                assert!(before);
                assert!(after);
                assert!(!coarse);
                assert!(
                    hunks
                        .iter()
                        .any(|hunk| hunk.lines.contains(&"+two".to_owned()))
                );
            }
            other => panic!("a text file compares as text: {other:?}"),
        }
        recorder.dispose();
        assert!(recorder.summary(0).is_none(), "dispose clears the records");
    }

    #[test]
    fn captures_cover_a_git_ignored_file_before_the_first_mutation() {
        let scratch = Scratch::new("ignored");
        let cwd = git_repo(&scratch);
        std::fs::write(
            std::path::Path::new(&cwd).join(".gitignore"),
            "scratch.log\n",
        )
        .expect("gitignore writes");
        std::fs::write(std::path::Path::new(&cwd).join("scratch.log"), "first\n")
            .expect("ignored writes");
        let append: Arc<dyn AppendChangesEvent> = Arc::new(ScriptedAppend::default());
        let recorder = TurnRecorder::spawn(
            "session-ignored",
            &cwd,
            RecorderEnvironment {
                git: Some(GitRunner::locate().expect("git resolves")),
                temp_root: scratch.text(),
                max_files: 500,
                max_file_bytes: 2 * 1024 * 1024,
            },
            Arc::clone(&append),
        );
        recorder.start(2);
        std::thread::sleep(std::time::Duration::from_millis(300));
        let ignored = std::path::Path::new(&cwd).join("scratch.log");
        assert!(
            recorder.capture(&ignored.to_string_lossy()),
            "the capture lands"
        );
        std::fs::write(&ignored, "first\nsecond\n").expect("ignored rewrites");
        recorder.end(2);
        let summary = wait_for_record(&recorder, 0);
        assert_eq!(summary.total, 1, "the ignored file lists via its capture");
        assert_eq!(summary.files[0].display, "scratch.log");
        assert_eq!(summary.files[0].added, 1);
        let diff = recorder
            .diff(0, 0)
            .expect("diff reads")
            .expect("file compares");
        assert!(matches!(diff, FileDiff::Text { .. }));
        recorder.dispose();
    }

    #[test]
    fn without_git_the_summary_lists_file_tool_captures_only() {
        let scratch = Scratch::new("nogit");
        let cwd = scratch.path("plain");
        std::fs::create_dir_all(&cwd).expect("plain dir creates");
        std::fs::write(cwd.join("note.txt"), "before\n").expect("note writes");
        let append: Arc<dyn AppendChangesEvent> = Arc::new(ScriptedAppend::default());
        let recorder = TurnRecorder::spawn(
            "session-plain",
            &cwd.to_string_lossy(),
            RecorderEnvironment {
                git: None,
                temp_root: scratch.text(),
                max_files: 500,
                max_file_bytes: 2 * 1024 * 1024,
            },
            Arc::clone(&append),
        );
        recorder.start(3);
        std::thread::sleep(std::time::Duration::from_millis(100));
        let note = cwd.join("note.txt");
        assert!(recorder.capture(&note.to_string_lossy()));
        std::fs::write(&note, "before\nafter\n").expect("note rewrites");
        recorder.end(3);
        let summary = wait_for_record(&recorder, 0);
        assert_eq!(summary.total, 1);
        assert_eq!(summary.files[0].display, "note.txt");
        assert_eq!(summary.files[0].added, 1);
        assert!(summary.snapshot.is_none(), "no git means no snapshot pair");
        recorder.dispose();
    }

    #[test]
    fn an_unchanged_capture_records_nothing_and_a_repeat_capture_short_circuits() {
        let scratch = Scratch::new("nochange");
        let cwd = scratch.path("plain");
        std::fs::create_dir_all(&cwd).expect("plain dir creates");
        std::fs::write(cwd.join("same.txt"), "same\n").expect("same writes");
        let concrete = Arc::new(ScriptedAppend::default());
        let append: Arc<dyn AppendChangesEvent> = Arc::<ScriptedAppend>::clone(&concrete);
        let recorder = TurnRecorder::spawn(
            "session-same",
            &cwd.to_string_lossy(),
            RecorderEnvironment {
                git: None,
                temp_root: scratch.text(),
                max_files: 500,
                max_file_bytes: 2 * 1024 * 1024,
            },
            Arc::clone(&append),
        );
        recorder.start(4);
        std::thread::sleep(std::time::Duration::from_millis(100));
        let same = cwd.join("same.txt");
        assert!(recorder.capture(&same.to_string_lossy()));
        // The second capture of the same path is a no-op (the turn's
        // first mutation owns the before side).
        assert!(recorder.capture(&same.to_string_lossy()));
        recorder.end(4);
        std::thread::sleep(std::time::Duration::from_millis(300));
        assert!(
            concrete.calls.lock().unwrap().is_empty(),
            "an unchanged file records nothing"
        );
        assert!(recorder.summary(0).is_none());
        recorder.dispose();
    }
}
