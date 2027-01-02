// Rust guideline compliant 2026-12-31
//! Unit tests for archive-triggered worktree cleanup.

use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex, mpsc};
use std::time::Duration;

use fr_wire::services::worktrees::{CreatedWorktree, METHOD_CLEANUP_OF};
use fr_wire::vtable::inert_host_exports;
use serde_json::{Value, json};

use crate::archive::{
    CleanupStatus, ObservedSession, Reclamation, ReclamationHost, WorktreeCleanup,
    WorktreeCreation, ancestor_archived, fold_creations, fold_working_directory,
};
use crate::config::Config;
use crate::outbound::Outbound;
use crate::plugin_shell::{self, ShellState};
use crate::removal::{self, FsOps, GitOps, GitOutput};
use crate::service::Worktrees;

fn worktree(path: &str) -> CreatedWorktree {
    CreatedWorktree {
        path: path.to_owned(),
        branch: "topic".to_owned(),
        base_commit: "abc123".to_owned(),
        repository_root: "/repo".to_owned(),
    }
}

fn creation(path: &str, owned: bool) -> WorktreeCreation {
    WorktreeCreation {
        worktree: worktree(path),
        owned,
    }
}

fn created_event(seq: u64, path: &str) -> Value {
    json!({
        "type": "plugin:worktree/created",
        "seq": seq,
        "data": {
            "path": path,
            "branch": "topic",
            "baseCommit": "abc123",
            "repositoryRoot": "/repo",
        },
    })
}

fn observed(id: &str, cwd: Option<&str>, events: Vec<Value>) -> ObservedSession {
    let mut header = json!({ "id": id });
    if let Some(cwd) = cwd {
        header["cwd"] = json!(cwd);
    }
    ObservedSession {
        header,
        inherited_event_count: 0,
        events,
    }
}

fn session_header(
    id: &str,
    cwd: Option<&str>,
    origin: Option<&str>,
    parent: Option<&str>,
) -> Value {
    let mut header = json!({ "id": id });
    if let Some(cwd) = cwd {
        header["cwd"] = json!(cwd);
    }
    if let Some(origin) = origin {
        header["origin"] = json!(origin);
    }
    if let Some(parent) = parent {
        header["parentSession"] = json!(parent);
    }
    header
}

/// A one-shot blocking gate for scripted removal tests.
#[derive(Default)]
struct Gate {
    entered: Mutex<bool>,
    entered_cv: Condvar,
    released: Mutex<bool>,
    released_cv: Condvar,
}

impl Gate {
    fn enter(&self) {
        *lock(&self.entered) = true;
        self.entered_cv.notify_all();
    }

    fn wait_entered(&self) {
        let mut entered = lock(&self.entered);
        while !*entered {
            entered = self
                .entered_cv
                .wait(entered)
                .unwrap_or_else(std::sync::PoisonError::into_inner);
        }
        drop(entered);
    }

    fn release(&self) {
        *lock(&self.released) = true;
        self.released_cv.notify_all();
    }

    fn wait_release(&self) {
        let mut released = lock(&self.released);
        while !*released {
            released = self
                .released_cv
                .wait(released)
                .unwrap_or_else(std::sync::PoisonError::into_inner);
        }
        drop(released);
    }
}

#[derive(Clone)]
enum RemoveBehavior {
    Immediate(bool),
    BlockBeforeAdmit(Arc<Gate>, bool),
    BlockAfterAdmit(Arc<Gate>, bool),
}

/// Scripted reclamation host.
struct FakeHost {
    retain: AtomicBool,
    headers: Mutex<Vec<Value>>,
    live: Mutex<HashMap<String, Vec<WorktreeCreation>>>,
    observations: Mutex<HashMap<String, ObservedSession>>,
    observe_counts: Mutex<HashMap<String, usize>>,
    live_calls: Mutex<HashMap<String, usize>>,
    behavior: Mutex<RemoveBehavior>,
    remove_error: Mutex<Option<String>>,
    remove_calls: Mutex<Vec<CreatedWorktree>>,
    warnings: Mutex<Vec<String>>,
    events: Mutex<Vec<(String, String, WorktreeCleanup)>>,
}

impl FakeHost {
    fn new() -> Self {
        Self {
            retain: AtomicBool::new(false),
            headers: Mutex::new(Vec::new()),
            live: Mutex::new(HashMap::new()),
            observations: Mutex::new(HashMap::new()),
            observe_counts: Mutex::new(HashMap::new()),
            live_calls: Mutex::new(HashMap::new()),
            behavior: Mutex::new(RemoveBehavior::Immediate(true)),
            remove_error: Mutex::new(None),
            remove_calls: Mutex::new(Vec::new()),
            warnings: Mutex::new(Vec::new()),
            events: Mutex::new(Vec::new()),
        }
    }

    fn add_live(&self, id: &str, creations: Vec<WorktreeCreation>) {
        lock(&self.live).insert(id.to_owned(), creations);
    }

    fn add_observation(&self, id: &str, observation: ObservedSession) {
        lock(&self.observations).insert(id.to_owned(), observation);
    }

    fn add_header(&self, header: Value) {
        lock(&self.headers).push(header);
    }

    fn set_behavior(&self, behavior: RemoveBehavior) {
        *lock(&self.behavior) = behavior;
    }

    fn set_remove_error(&self, error: &str) {
        *lock(&self.remove_error) = Some(error.to_owned());
    }

    fn observe_count(&self, id: &str) -> usize {
        lock(&self.observe_counts).get(id).copied().unwrap_or(0)
    }

    fn live_calls(&self, id: &str) -> usize {
        lock(&self.live_calls).get(id).copied().unwrap_or(0)
    }

    fn remove_calls(&self) -> Vec<CreatedWorktree> {
        lock(&self.remove_calls).clone()
    }

    fn warnings(&self) -> Vec<String> {
        lock(&self.warnings).clone()
    }

    fn events(&self) -> Vec<(String, String, WorktreeCleanup)> {
        lock(&self.events).clone()
    }
}

impl ReclamationHost for FakeHost {
    fn retain_on_archive(&self) -> bool {
        self.retain.load(Ordering::Acquire)
    }

    fn list_headers(&self) -> Result<Vec<Value>, String> {
        Ok(lock(&self.headers).clone())
    }

    fn live_creations(&self, session_id: &str) -> Result<Option<Vec<WorktreeCreation>>, String> {
        *lock(&self.live_calls)
            .entry(session_id.to_owned())
            .or_insert(0) += 1;
        Ok(lock(&self.live).get(session_id).cloned())
    }

    fn observe(&self, session_id: &str) -> Result<ObservedSession, String> {
        *lock(&self.observe_counts)
            .entry(session_id.to_owned())
            .or_insert(0) += 1;
        lock(&self.observations)
            .get(session_id)
            .cloned()
            .ok_or_else(|| format!("session \"{session_id}\" not found"))
    }

    fn remove_checkout(
        &self,
        request: &CreatedWorktree,
        admit: &dyn Fn() -> bool,
        _stopped: &AtomicBool,
    ) -> Result<bool, String> {
        lock(&self.remove_calls).push(request.clone());
        let remove_error = lock(&self.remove_error).clone();
        if let Some(error) = remove_error {
            return Err(error);
        }
        let behavior = lock(&self.behavior).clone();
        match behavior {
            RemoveBehavior::Immediate(ok) => Ok(admit() && ok),
            RemoveBehavior::BlockBeforeAdmit(gate, ok) => {
                gate.enter();
                gate.wait_release();
                Ok(admit() && ok)
            }
            RemoveBehavior::BlockAfterAdmit(gate, ok) => {
                let admitted = admit();
                gate.enter();
                gate.wait_release();
                Ok(admitted && ok)
            }
        }
    }

    fn warn(&self, message: &str) {
        lock(&self.warnings).push(message.to_owned());
    }

    fn emit_cleanup(&self, session_id: &str, path: &str, cleanup: &WorktreeCleanup) {
        lock(&self.events).push((session_id.to_owned(), path.to_owned(), *cleanup));
    }
}

fn lock<T>(mutex: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    mutex
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

fn reclamation(host: &Arc<FakeHost>) -> Arc<Reclamation> {
    Arc::new(Reclamation::new(
        Arc::clone(host) as Arc<dyn ReclamationHost>
    ))
}

fn settle(reclamation: &Reclamation, session_id: &str) -> Option<WorktreeCleanup> {
    let first = reclamation.cleanup_of(session_id, None)?;
    reclamation.cleanup_of(session_id, Some(first.revision))
}

fn statuses(events: &[(String, String, WorktreeCleanup)]) -> Vec<CleanupStatus> {
    events
        .iter()
        .map(|(_, _, cleanup)| cleanup.status)
        .collect()
}

#[test]
fn archive_removes_clean_worktree_and_emits_scheduled_and_removed() {
    let host = Arc::new(FakeHost::new());
    host.add_live("s1", vec![creation("/repo/.agents/worktrees/topic", true)]);
    let reclaim = reclamation(&host);
    reclaim.on_archived("s1", Some(&["s1".to_owned()]));
    let settled = settle(&reclaim, "s1").expect("settled attempt");
    assert_eq!(settled.status, CleanupStatus::Removed);
    let events = host.events();
    assert_eq!(
        statuses(&events),
        vec![CleanupStatus::Scheduled, CleanupStatus::Removed]
    );
    assert_eq!(events[0].1, "/repo/.agents/worktrees/topic");
    assert_eq!(
        reclaim.cleanup_of("s1", None).map(|cleanup| cleanup.status),
        Some(CleanupStatus::Removed)
    );
    assert_eq!(host.remove_calls().len(), 1);
}

#[test]
fn archive_retain_switch_and_non_owned_creations_register_nothing() {
    let host = Arc::new(FakeHost::new());
    host.retain.store(true, Ordering::Release);
    host.add_live("s1", vec![creation("/repo/.agents/worktrees/topic", true)]);
    let reclaim = reclamation(&host);
    reclaim.on_archived("s1", Some(&["s1".to_owned()]));
    assert!(reclaim.cleanup_of("s1", None).is_none());
    assert_eq!(host.events(), Vec::new());
    assert_eq!(reclaim.archived_ids(), vec!["s1".to_owned()]);
    reclaim.on_unarchiving("s1");
    assert_eq!(reclaim.archived_ids(), Vec::<String>::new());
    host.add_live(
        "inherited",
        vec![creation("/repo/.agents/worktrees/x", false)],
    );
    reclaim.on_archived("inherited", None);
    assert!(reclaim.cleanup_of("inherited", None).is_none());
    assert_eq!(host.events(), Vec::new());
    host.retain.store(false, Ordering::Release);
    reclaim.on_archived("s1", Some(&["s1".to_owned()]));
    assert_eq!(
        settle(&reclaim, "s1").map(|cleanup| cleanup.status),
        Some(CleanupStatus::Removed)
    );
}

#[test]
fn archive_retains_while_unarchived_fork_or_borrower_refers_and_skips_archived_ancestors() {
    let path = "/repo/.agents/worktrees/topic";
    // A fork still carries the creation in its inherited prefix.
    let host = Arc::new(FakeHost::new());
    host.add_live("owner", vec![creation(path, true)]);
    host.add_header(session_header("owner", Some("/repo"), None, None));
    host.add_header(session_header("fork", Some("/repo"), None, None));
    host.add_observation(
        "fork",
        ObservedSession {
            header: session_header("fork", Some("/repo"), None, None),
            inherited_event_count: 5,
            events: vec![created_event(1, path)],
        },
    );
    let reclaim = reclamation(&host);
    reclaim.on_archived("owner", Some(&["owner".to_owned()]));
    assert_eq!(
        settle(&reclaim, "owner").map(|cleanup| cleanup.status),
        Some(CleanupStatus::Retained)
    );
    assert_eq!(host.remove_calls(), Vec::new());

    // A directory borrower retains the checkout.
    let host = Arc::new(FakeHost::new());
    host.add_live("owner", vec![creation(path, true)]);
    host.add_header(session_header("owner", Some("/repo"), None, None));
    host.add_header(session_header("borrower", Some(path), None, None));
    host.add_observation("borrower", observed("borrower", Some(path), Vec::new()));
    let reclaim = reclamation(&host);
    reclaim.on_archived("owner", Some(&["owner".to_owned()]));
    assert_eq!(
        settle(&reclaim, "owner").map(|cleanup| cleanup.status),
        Some(CleanupStatus::Retained)
    );

    // Subagent descendants of the archived Session count as archived.
    let host = Arc::new(FakeHost::new());
    host.add_live("owner", vec![creation(path, true)]);
    host.add_header(session_header("owner", Some("/repo"), None, None));
    host.add_header(session_header(
        "child",
        Some(path),
        Some("subagent"),
        Some("owner"),
    ));
    host.add_header(session_header(
        "grandchild",
        Some(path),
        Some("subagent"),
        Some("child"),
    ));
    let reclaim = reclamation(&host);
    reclaim.on_archived("owner", Some(&["owner".to_owned()]));
    assert_eq!(
        settle(&reclaim, "owner").map(|cleanup| cleanup.status),
        Some(CleanupStatus::Removed)
    );
    assert_eq!(host.observe_count("child"), 0);
    assert_eq!(host.observe_count("grandchild"), 0);

    // A subagent whose parent is unknown to the corpus is unarchived.
    let host = Arc::new(FakeHost::new());
    host.add_live("owner", vec![creation(path, true)]);
    host.add_header(session_header("owner", Some("/repo"), None, None));
    host.add_header(session_header(
        "orphan",
        Some(path),
        Some("subagent"),
        Some("ghost"),
    ));
    host.add_observation("orphan", observed("orphan", Some(path), Vec::new()));
    let reclaim = reclamation(&host);
    reclaim.on_archived("owner", Some(&["owner".to_owned()]));
    assert_eq!(
        settle(&reclaim, "owner").map(|cleanup| cleanup.status),
        Some(CleanupStatus::Retained)
    );
}

#[test]
fn archive_cold_creator_is_observed_once_and_cold_empty_settles_to_none() {
    let path = "/repo/.agents/worktrees/cold";
    let host = Arc::new(FakeHost::new());
    host.add_observation(
        "cold-owner",
        ObservedSession {
            header: session_header("cold-owner", Some("/repo"), None, None),
            inherited_event_count: 0,
            events: vec![created_event(0, path)],
        },
    );
    host.add_header(session_header("cold-owner", Some("/repo"), None, None));
    let reclaim = reclamation(&host);
    reclaim.on_archived("cold-owner", Some(&["cold-owner".to_owned()]));
    assert_eq!(
        settle(&reclaim, "cold-owner").map(|cleanup| cleanup.status),
        Some(CleanupStatus::Removed)
    );
    assert_eq!(host.live_calls("cold-owner"), 1);
    assert_eq!(host.observe_count("cold-owner"), 1);
    assert!(lock(&host.live).get("cold-owner").is_none());

    let host = Arc::new(FakeHost::new());
    host.add_observation(
        "cold-empty",
        observed("cold-empty", Some("/repo"), Vec::new()),
    );
    host.add_header(session_header("cold-empty", Some("/repo"), None, None));
    let reclaim = reclamation(&host);
    reclaim.on_archived("cold-empty", Some(&["cold-empty".to_owned()]));
    let first = reclaim.cleanup_of("cold-empty", None);
    if let Some(first) = first {
        assert!(
            reclaim
                .cleanup_of("cold-empty", Some(first.revision))
                .is_none()
        );
    }
    assert!(reclaim.cleanup_of("cold-empty", None).is_none());
    assert_eq!(host.observe_count("cold-empty"), 1);
    assert_eq!(host.events(), Vec::new());
}

#[test]
fn unarchiving_cancels_unadmitted_removal_and_waits_for_admitted_removal() {
    let path = "/repo/.agents/worktrees/topic";
    // Unadmitted removal: blocked before admit, cancelled while blocked.
    let host = Arc::new(FakeHost::new());
    let gate = Arc::new(Gate::default());
    host.add_live("s1", vec![creation(path, true)]);
    host.set_behavior(RemoveBehavior::BlockBeforeAdmit(Arc::clone(&gate), true));
    let reclaim = reclamation(&host);
    reclaim.on_archived("s1", Some(&["s1".to_owned()]));
    gate.wait_entered();
    let (done_tx, done_rx) = mpsc::channel();
    let unarchive_reclaim = Arc::clone(&reclaim);
    let unarchive = std::thread::spawn(move || {
        unarchive_reclaim.on_unarchiving("s1");
        let _ = done_tx.send(());
    });
    assert!(done_rx.recv_timeout(Duration::from_millis(50)).is_err());
    gate.release();
    unarchive.join().expect("unarchive thread");
    done_rx
        .recv_timeout(Duration::from_millis(50))
        .expect("done signal");
    assert!(reclaim.cleanup_of("s1", None).is_none());
    assert_eq!(host.remove_calls().len(), 1);

    // Admitted removal: unarchiving waits until the admitted removal ends.
    let host = Arc::new(FakeHost::new());
    let gate = Arc::new(Gate::default());
    host.add_live("s2", vec![creation(path, true)]);
    host.set_behavior(RemoveBehavior::BlockAfterAdmit(Arc::clone(&gate), true));
    let reclaim = reclamation(&host);
    reclaim.on_archived("s2", Some(&["s2".to_owned()]));
    gate.wait_entered();
    let (done_tx, done_rx) = mpsc::channel();
    let unarchive_reclaim = Arc::clone(&reclaim);
    let unarchive = std::thread::spawn(move || {
        unarchive_reclaim.on_unarchiving("s2");
        let _ = done_tx.send(());
    });
    assert!(done_rx.recv_timeout(Duration::from_millis(50)).is_err());
    gate.release();
    unarchive.join().expect("unarchive thread");
    done_rx
        .recv_timeout(Duration::from_millis(50))
        .expect("done signal");
    assert!(reclaim.cleanup_of("s2", None).is_none());
}

#[test]
fn archive_snapshot_replaces_local_archive_set_and_falls_back_to_session_id() {
    let host = Arc::new(FakeHost::new());
    host.retain.store(true, Ordering::Release);
    let reclaim = reclamation(&host);
    reclaim.on_archived("a", Some(&["a".to_owned(), "b".to_owned()]));
    assert_eq!(reclaim.archived_ids(), vec!["a".to_owned(), "b".to_owned()]);
    reclaim.on_archived("c", Some(&["c".to_owned(), "b".to_owned()]));
    assert_eq!(reclaim.archived_ids(), vec!["b".to_owned(), "c".to_owned()]);
    reclaim.on_archived("d", None);
    assert_eq!(
        reclaim.archived_ids(),
        vec!["b".to_owned(), "c".to_owned(), "d".to_owned()]
    );
    reclaim.on_unarchiving("b");
    assert_eq!(reclaim.archived_ids(), vec!["c".to_owned(), "d".to_owned()]);
}

#[test]
fn failed_removal_settles_failed_and_logs_warning() {
    let path = "/repo/.agents/worktrees/topic";
    let host = Arc::new(FakeHost::new());
    host.add_live("s1", vec![creation(path, true)]);
    host.set_remove_error("checkout removal denied");
    let reclaim = reclamation(&host);
    reclaim.on_archived("s1", Some(&["s1".to_owned()]));
    assert_eq!(
        settle(&reclaim, "s1").map(|cleanup| cleanup.status),
        Some(CleanupStatus::Failed)
    );
    assert_eq!(
        statuses(&host.events()),
        vec![CleanupStatus::Scheduled, CleanupStatus::Failed]
    );
    let warnings = host.warnings();
    assert_eq!(warnings.len(), 1);
    assert!(warnings[0].contains("Session s1 archived"));
    assert!(warnings[0].contains(path));
    assert!(warnings[0].contains("branch was retained"));
    assert!(warnings[0].contains("checkout removal denied"));
    reclaim.on_unarchiving("s1");
    assert!(reclaim.cleanup_of("s1", None).is_none());
}

#[test]
fn created_records_with_invalid_payloads_are_skipped_and_inherited_are_unowned() {
    let events = vec![
        created_event(1, "/wt/inherited"),
        created_event(6, "/wt/own"),
        json!({
            "type": "plugin:worktree/created",
            "seq": 7,
            "data": { "path": "", "branch": "b", "baseCommit": "c", "repositoryRoot": "r" },
        }),
        json!({
            "type": "plugin:worktree/created",
            "seq": 8,
            "data": { "path": "/wt/missing", "branch": "b", "baseCommit": "c" },
        }),
        json!({
            "type": "plugin:worktree/created",
            "seq": 9,
            "data": { "path": "/wt/extra", "branch": "b", "baseCommit": "c", "repositoryRoot": "r", "extra": true },
        }),
        json!({ "type": "workspace-root/change", "seq": 10, "data": { "cwd": "/moved" } }),
        json!({ "type": "working-directory/change", "seq": 11, "data": { "cwd": "/retired" } }),
    ];
    let creations = fold_creations(&events, 5);
    assert_eq!(creations.len(), 2);
    assert!(!creations[0].owned);
    assert_eq!(creations[0].worktree.path, "/wt/inherited");
    assert!(creations[1].owned);
    assert_eq!(creations[1].worktree.path, "/wt/own");
    let header = json!({ "id": "s1", "cwd": "/initial" });
    assert_eq!(
        fold_working_directory(&header, &events).as_deref(),
        Some("/moved")
    );
    assert_eq!(
        fold_working_directory(&json!({ "id": "s2" }), &[]).as_deref(),
        None
    );
    let headers: HashMap<String, Value> = HashMap::from([
        (
            "a".to_owned(),
            session_header("a", None, Some("subagent"), Some("b")),
        ),
        (
            "b".to_owned(),
            session_header("b", None, Some("subagent"), Some("a")),
        ),
    ]);
    let archived: std::collections::HashSet<String> = std::iter::once("b".to_owned()).collect();
    assert!(ancestor_archived(&headers["a"], &headers, &archived));
    let empty = std::collections::HashSet::new();
    assert!(!ancestor_archived(&headers["a"], &headers, &empty));
}

#[derive(Default)]
struct FakeFs {
    resolved: HashMap<(String, Option<String>), String>,
    lstat: HashMap<String, Value>,
}

impl FakeFs {
    fn resolve_to(&mut self, path: &str, cwd: Option<&str>, canonical: &str) {
        self.resolved.insert(
            (path.to_owned(), cwd.map(str::to_owned)),
            canonical.to_owned(),
        );
    }
}

impl FsOps for FakeFs {
    fn resolve(&self, path: &str, cwd: Option<&str>) -> Result<Value, String> {
        let canonical = self
            .resolved
            .get(&(path.to_owned(), cwd.map(str::to_owned)))
            .cloned()
            .unwrap_or_else(|| path.to_owned());
        Ok(json!({ "target_key": canonical, "display_path": canonical }))
    }

    fn process_path(&self, target: &Value) -> Result<String, String> {
        target
            .get("target_key")
            .and_then(Value::as_str)
            .map(str::to_owned)
            .ok_or_else(|| "target has no key".to_owned())
    }

    fn contains(&self, parent: &Value, child: &Value) -> Result<bool, String> {
        let parent = parent
            .get("target_key")
            .and_then(Value::as_str)
            .unwrap_or_default();
        let child = child
            .get("target_key")
            .and_then(Value::as_str)
            .unwrap_or_default();
        Ok(crate::service::path_within(parent, child))
    }

    fn lstat(&self, path: &str, _cwd: Option<&str>) -> Result<Option<Value>, String> {
        Ok(self.lstat.get(path).cloned())
    }
}

#[derive(Default)]
struct FakeGit {
    outputs: HashMap<String, GitOutput>,
    errors: HashMap<String, String>,
    calls: Mutex<Vec<(String, String)>>,
}

impl FakeGit {
    fn key(directory: &str, args: &[&str]) -> String {
        format!("{directory}\n{}", args.join(" "))
    }

    fn set(&mut self, directory: &str, args: &[&str], stdout: &str) {
        self.outputs.insert(
            Self::key(directory, args),
            GitOutput {
                stdout: stdout.to_owned(),
                exit_code: 0,
                lossy: false,
            },
        );
    }

    fn set_lossy(&mut self, directory: &str, args: &[&str]) {
        self.outputs.insert(
            Self::key(directory, args),
            GitOutput {
                stdout: String::new(),
                exit_code: 0,
                lossy: true,
            },
        );
    }

    fn set_error(&mut self, directory: &str, args: &[&str], error: &str) {
        self.errors
            .insert(Self::key(directory, args), error.to_owned());
    }
}

impl GitOps for FakeGit {
    fn run(&self, directory: &str, args: &[&str]) -> Result<GitOutput, String> {
        let key = Self::key(directory, args);
        lock(&self.calls).push((directory.to_owned(), args.join(" ")));
        if let Some(error) = self.errors.get(&key) {
            return Err(error.clone());
        }
        Ok(self.outputs.get(&key).cloned().unwrap_or(GitOutput {
            stdout: String::new(),
            exit_code: 0,
            lossy: false,
        }))
    }
}

fn clean_removal_fixture() -> (FakeFs, FakeGit, CreatedWorktree) {
    let root = "/repo";
    let path = "/repo/.agents/worktrees/topic";
    let directory = ".agents/worktrees";
    let request = worktree(path);
    let mut fs = FakeFs::default();
    fs.resolve_to(root, None, root);
    fs.resolve_to(directory, Some(root), "/repo/.agents/worktrees");
    fs.resolve_to(path, Some(root), path);
    fs.lstat.insert(
        path.to_owned(),
        json!({ "version": "v1", "kind": "Directory" }),
    );
    let mut git = FakeGit::default();
    git.set(root, &["rev-parse", "--show-toplevel"], "/repo\n");
    git.set(
        root,
        &["worktree", "list", "--porcelain", "-z"],
        &format!(
            "worktree /repo\0HEAD abc\0branch refs/heads/main\0\0worktree {path}\0HEAD def\0branch refs/heads/topic\0\0"
        ),
    );
    git.set(path, &["symbolic-ref", "HEAD"], "refs/heads/topic\n");
    git.set(
        path,
        &[
            "status",
            "--porcelain=v1",
            "-z",
            "--untracked-files=all",
            "--ignore-submodules=none",
        ],
        "",
    );
    git.set(
        path,
        &["rev-parse", "--git-path", "modules"],
        "/repo/.git/worktrees/topic/modules\n",
    );
    (fs, git, request)
}

#[test]
fn removal_inspection_retains_dirty_detached_locked_mismatched_and_outside_pool() {
    let (fs, git, request) = clean_removal_fixture();
    assert!(removal::inspect_removal(&fs, &git, ".agents/worktrees", &request).expect("inspect"));
    assert!(
        removal::remove_checkout(&fs, &git, ".agents/worktrees", &request, &|| true)
            .expect("remove")
    );
    assert!(lock(&git.calls).iter().any(|(directory, args)| {
        directory == "/repo" && args == "worktree remove -- /repo/.agents/worktrees/topic"
    }));
    assert!(
        !removal::remove_checkout(&fs, &git, ".agents/worktrees", &request, &|| false)
            .expect("admission refusal")
    );

    // Dirty status retains.
    let (fs, mut git, request) = clean_removal_fixture();
    git.set(
        "/repo/.agents/worktrees/topic",
        &[
            "status",
            "--porcelain=v1",
            "-z",
            "--untracked-files=all",
            "--ignore-submodules=none",
        ],
        "?? keep.txt\0",
    );
    assert!(!removal::inspect_removal(&fs, &git, ".agents/worktrees", &request).expect("dirty"));

    // Lossy status counts as changed.
    let (fs, mut git, request) = clean_removal_fixture();
    git.set_lossy(
        "/repo/.agents/worktrees/topic",
        &[
            "status",
            "--porcelain=v1",
            "-z",
            "--untracked-files=all",
            "--ignore-submodules=none",
        ],
    );
    assert!(!removal::inspect_removal(&fs, &git, ".agents/worktrees", &request).expect("lossy"));

    // Detached registration retains.
    let (fs, mut git, request) = clean_removal_fixture();
    git.set(
        "/repo",
        &["worktree", "list", "--porcelain", "-z"],
        "worktree /repo/.agents/worktrees/topic\0HEAD def\0detached\0\0",
    );
    assert!(!removal::inspect_removal(&fs, &git, ".agents/worktrees", &request).expect("detached"));

    // Locked registration retains.
    let (fs, mut git, request) = clean_removal_fixture();
    git.set(
        "/repo",
        &["worktree", "list", "--porcelain", "-z"],
        "worktree /repo/.agents/worktrees/topic\0HEAD def\0branch refs/heads/topic\0locked reason\0\0",
    );
    assert!(!removal::inspect_removal(&fs, &git, ".agents/worktrees", &request).expect("locked"));

    // Branch mismatch retains.
    let (fs, mut git, request) = clean_removal_fixture();
    git.set(
        "/repo/.agents/worktrees/topic",
        &["symbolic-ref", "HEAD"],
        "refs/heads/other\n",
    );
    assert!(!removal::inspect_removal(&fs, &git, ".agents/worktrees", &request).expect("branch"));

    // Outside the configured pool retains.
    let (mut fs, git, mut request) = clean_removal_fixture();
    request.path = "/repo/elsewhere".to_owned();
    fs.resolve_to("/repo/elsewhere", Some("/repo"), "/repo/elsewhere");
    assert!(!removal::inspect_removal(&fs, &git, ".agents/worktrees", &request).expect("outside"));

    // An initialized submodule repository retains.
    let (mut fs, git, request) = clean_removal_fixture();
    fs.lstat.insert(
        "/repo/.git/worktrees/topic/modules".to_owned(),
        json!({ "version": "v1", "kind": "Directory" }),
    );
    assert!(
        !removal::inspect_removal(&fs, &git, ".agents/worktrees", &request).expect("submodule")
    );

    // Non-directory target retains.
    let (mut fs, git, request) = clean_removal_fixture();
    fs.lstat.insert(
        "/repo/.agents/worktrees/topic".to_owned(),
        json!({ "version": "v1", "kind": "File" }),
    );
    assert!(!removal::inspect_removal(&fs, &git, ".agents/worktrees", &request).expect("file"));

    // A failing removal command propagates as an error.
    let (fs, mut git, request) = clean_removal_fixture();
    git.set_error(
        "/repo",
        &["worktree", "remove", "--", "/repo/.agents/worktrees/topic"],
        "checkout removal denied",
    );
    let error = removal::remove_checkout(&fs, &git, ".agents/worktrees", &request, &|| true)
        .expect_err("failure");
    assert!(error.contains("checkout removal denied"));
}

#[test]
fn config_retain_on_archive_defaults_false_and_rejects_non_boolean() {
    assert!(
        !Config::parse(&json!({}))
            .expect("defaults")
            .retain_on_archive
    );
    assert!(
        Config::parse(&json!({ "retain-on-archive": true }))
            .expect("true")
            .retain_on_archive
    );
    for invalid in [json!("yes"), json!(1), json!([])] {
        let error =
            Config::parse(&json!({ "retain-on-archive": invalid })).expect_err("non-boolean");
        assert!(error.contains("retain-on-archive must be a boolean"));
        assert!(
            fr_schema::validate_plugin_config(
                "fr-worktree",
                &json!({ "retain-on-archive": invalid })
            )
            .is_err()
        );
    }
    fr_schema::validate_plugin_config("fr-worktree", &json!({ "retain-on-archive": true }))
        .expect("schema accepts retain-on-archive");
}

#[test]
fn shell_serves_cleanup_of_and_pins_archive_listeners() {
    let state = ShellState::with_service(Worktrees::new(
        Outbound::new(inert_host_exports()),
        Config::default(),
    ));
    let reply: Value = serde_json::from_slice(
        &state
            .serve(METHOD_CLEANUP_OF, br#"{"sessionId":"unknown"}"#)
            .expect("cleanupOf"),
    )
    .expect("json");
    assert_eq!(reply, json!({ "cleanup": null }));
    let mut buffer = vec![0_u8; 4096];
    let mut len = 0_usize;
    // SAFETY: the descriptor export follows the buffer contract.
    let status =
        unsafe { plugin_shell::descriptor(buffer.as_mut_ptr(), buffer.len(), &raw mut len) };
    assert_eq!(status, dougong_abi::STATUS_OK);
    let descriptor: Value = serde_json::from_slice(&buffer[..len]).expect("descriptor");
    let listen = descriptor["listen"].as_object().expect("listen object");
    assert_eq!(listen["workspace/session-archived"], json!(1));
    assert_eq!(listen["workspace/session-unarchiving"], json!(2));
    assert_eq!(listen["settings/applied"], json!(3));
    assert_eq!(listen.len(), 3);
}

#[test]
fn a_settings_applied_event_flips_retain_on_archive_live() {
    let state = Box::new(ShellState::with_service(Worktrees::new(
        Outbound::new(inert_host_exports()),
        Config::default(),
    )));
    let handle = Box::into_raw(state).cast::<std::ffi::c_void>();
    let retained = {
        // SAFETY: handle is the live shell state until the teardown below.
        let live = unsafe { &*handle.cast::<ShellState>() };
        live.service_for_test().retain_on_archive()
    };
    assert!(!retained);
    let payload = json!({
        "ns": "worktree",
        "name": "fr-worktree",
        "value": { "retain-on-archive": true },
    })
    .to_string();
    let mut out = vec![0_u8; 4096];
    let mut out_len = 0_usize;
    // SAFETY: handle is the live shell state; the payload and out buffer are
    // caller-owned for the call.
    let status = unsafe {
        plugin_shell::on_event(
            handle,
            plugin_shell::EV_APPLIED,
            0,
            payload.as_ptr(),
            payload.len(),
            0,
            out.as_mut_ptr(),
            out.len(),
            &raw mut out_len,
        )
    };
    assert_eq!(status, dougong_abi::STATUS_OK);
    let retained = {
        // SAFETY: handle is the live shell state until the teardown below.
        let live = unsafe { &*handle.cast::<ShellState>() };
        live.service_for_test().retain_on_archive()
    };
    assert!(retained);
    // Another plugin's namespace update never touches this switch.
    let other = json!({
        "ns": "mcp-manager",
        "name": "fr-mcp-manager",
        "value": { "servers": {} },
    })
    .to_string();
    let mut out_len = 0_usize;
    // SAFETY: handle is the live shell state; the payload and out buffer are
    // caller-owned for the call.
    let status = unsafe {
        plugin_shell::on_event(
            handle,
            plugin_shell::EV_APPLIED,
            0,
            other.as_ptr(),
            other.len(),
            0,
            out.as_mut_ptr(),
            out.len(),
            &raw mut out_len,
        )
    };
    assert_eq!(status, dougong_abi::STATUS_OK);
    let retained = {
        // SAFETY: handle is the live shell state until the teardown below.
        let live = unsafe { &*handle.cast::<ShellState>() };
        live.service_for_test().retain_on_archive()
    };
    assert!(retained);
    // SAFETY: the shell state is torn down exactly once here.
    unsafe { plugin_shell::teardown(handle) };
}

/// The production archive Git runner streams stdout through the raw pipe
/// (`readStream`) until EOF instead of a fixed retention cap: multi-byte
/// output split across chunks decodes whole, the spawn spec asks for the
/// `pipe` disposition, and the command result is complete.
#[test]
fn unconfined_git_streams_stdout_until_eof_across_chunks() {
    use fr_wire::services::subprocess as subprocess_wire;
    use fr_wire::vtable::inert_host_exports;
    use std::collections::VecDeque;
    use std::sync::Mutex;

    static CALLS: Mutex<Vec<u32>> = Mutex::new(Vec::new());
    static SPAWNED: Mutex<Option<Value>> = Mutex::new(None);
    static CHUNKS: Mutex<VecDeque<Value>> = Mutex::new(VecDeque::new());

    extern "C" fn require(
        _host: *mut std::os::raw::c_void,
        service: *const u8,
        service_len: usize,
        method: u32,
        in_data: *const u8,
        in_len: usize,
        out: *mut u8,
        cap: usize,
        out_len: *mut usize,
    ) -> i32 {
        // SAFETY: the host passes valid buffers for their lengths.
        let service = unsafe {
            std::str::from_utf8_unchecked(fr_host_link::read_host_slice(service, service_len))
        };
        assert_eq!(service, "subprocess");
        let payload: Value = if in_len == 0 || in_data.is_null() {
            Value::Null
        } else {
            // SAFETY: nonzero length with a valid pointer.
            serde_json::from_slice(unsafe { fr_host_link::read_host_slice(in_data, in_len) })
                .unwrap_or(Value::Null)
        };
        CALLS.lock().expect("lock").push(method);
        if method == subprocess_wire::METHOD_SPAWN {
            *SPAWNED.lock().expect("lock") = Some(payload);
        }
        let reply = match method {
            subprocess_wire::METHOD_RESOLVE_EXECUTABLE => json!({ "path": "/usr/bin/git" }),
            subprocess_wire::METHOD_SPAWN => json!({ "handle": "h1" }),
            subprocess_wire::METHOD_READ_STREAM => CHUNKS
                .lock()
                .expect("lock")
                .pop_front()
                .unwrap_or_else(|| json!({ "data": "", "eof": true })),
            subprocess_wire::METHOD_WAIT => {
                json!({ "settled": true, "exit_code": 0, "signal": null })
            }
            subprocess_wire::METHOD_READ => json!({ "text": "", "lossy": false }),
            subprocess_wire::METHOD_TERMINATE | subprocess_wire::METHOD_DISPOSE => json!({}),
            other => json!({ "error": format!("unscripted method {other}") }),
        };
        let bytes = reply.to_string();
        if bytes.len() > cap {
            return 1;
        }
        // SAFETY: capacity was checked; the lengths are the host contract.
        unsafe {
            std::ptr::copy_nonoverlapping(bytes.as_ptr(), out, bytes.len());
            *out_len = bytes.len();
        }
        0
    }

    CALLS.lock().expect("lock").clear();
    *SPAWNED.lock().expect("lock") = None;
    {
        let mut chunks = CHUNKS.lock().expect("lock");
        chunks.clear();
        chunks.push_back(json!({
            "data": fr_wire::base64::encode_base64(b"line1\n\xc3"),
            "eof": false,
        }));
        chunks.push_back(json!({
            "data": fr_wire::base64::encode_base64(b"\xbcber\n"),
            "eof": false,
        }));
        chunks.push_back(json!({ "data": "", "eof": true }));
        drop(chunks);
    }
    let host = dougong_abi::HostExports {
        host_handle: std::ptr::null_mut(),
        require,
        ..inert_host_exports()
    };
    let config = Config::default();
    let stopped = AtomicBool::new(false);
    let git = crate::archive_host::UnconfinedGit {
        outbound: Outbound::new(host),
        config: &config,
        stopped: &stopped,
    };
    let output = GitOps::run(&git, "/tmp", &["status", "--porcelain"]).expect("git run");
    assert_eq!(output.stdout, "line1\nüber\n");
    assert!(!output.lossy);
    let spawned = SPAWNED.lock().expect("lock").clone().expect("spawned");
    assert_eq!(spawned["stdio"]["stdout"], json!("pipe"));
    let calls = CALLS.lock().expect("lock").clone();
    assert_eq!(
        calls
            .iter()
            .filter(|method| **method == subprocess_wire::METHOD_READ_STREAM)
            .count(),
        3,
        "{calls:?}"
    );
}

/// A disposed worktree service refuses archive Git commands before any spawn.
#[test]
fn unconfined_git_refuses_when_the_service_is_disposed() {
    let config = Config::default();
    let stopped = AtomicBool::new(true);
    let host = inert_host_exports();
    let git = crate::archive_host::UnconfinedGit {
        outbound: Outbound::new(host),
        config: &config,
        stopped: &stopped,
    };
    let error = GitOps::run(&git, "/tmp", &["status"]).expect_err("disposed refuses");
    assert!(error.contains("disposed"), "{error}");
}
