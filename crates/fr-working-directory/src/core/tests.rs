use super::*;
use test_support::{FakeInject, FakeLog, Scratch, StdLeg};

/// Assembles the domain over a fake log/inject pair and the std-fs
/// leg rooted at the scratch.
fn domain(
    log: FakeLog,
    inject: FakeInject,
    existing: &[&str],
) -> (WorkingDirectories, Arc<FakeLog>, Arc<FakeInject>, Scratch) {
    let scratch = Scratch::new("domain");
    for name in existing {
        let _ = scratch.make(name);
    }
    let log: Arc<FakeLog> = Arc::new(log);
    let inject: Arc<FakeInject> = Arc::new(inject);
    let wd = WorkingDirectories::new(
        Arc::clone(&log) as Arc<dyn SessionLog>,
        Arc::new(StdLeg),
        Arc::clone(&inject) as Arc<dyn AgentInject>,
        scratch.path("launch"),
    );
    (wd, log, inject, scratch)
}

/// The fold kernel: header init, then change events in log order.
#[test]
fn fold_inits_from_header_and_applies_changes() {
    let log = ColdLog {
        header: serde_json::json!({ "cwd": "/repo" }),
        inherited_event_count: 0,
        events: Value::Array(vec![
            serde_json::json!({ "type": "other/event", "data": { "cwd": "/x" } }),
            serde_json::json!({ "type": ROOT_CHANGE_EVENT, "data": { "cwd": "/b" } }),
            serde_json::json!({ "type": ROOT_CHANGE_EVENT, "data": { "cwd": "/c" } }),
        ]),
        total: Some(3),
    };
    assert_eq!(fold(&log), ProjectionState::At("/c".to_owned()));
    let bare = ColdLog {
        header: serde_json::json!({}),
        inherited_event_count: 0,
        events: Value::Array(Vec::new()),
        total: Some(0),
    };
    assert_eq!(fold(&bare), ProjectionState::Null);
}

#[test]
fn fold_from_seeds_and_skips_the_checkpoint_prefix() {
    let log = ColdLog {
        header: serde_json::json!({ "cwd": "/repo" }),
        inherited_event_count: 0,
        events: Value::Array(vec![
            serde_json::json!({ "type": ROOT_CHANGE_EVENT, "seq": 1, "data": { "cwd": "/a" } }),
            serde_json::json!({ "type": ROOT_CHANGE_EVENT, "seq": 2, "data": { "cwd": "/b" } }),
        ]),
        total: Some(2),
    };
    assert_eq!(
        fold_from(Some(&serde_json::json!("/seeded")), Some(1), &log),
        ProjectionState::At("/b".to_owned())
    );
    assert_eq!(
        fold_from(Some(&serde_json::json!("/seeded")), Some(2), &log),
        ProjectionState::At("/seeded".to_owned()),
        "the tail is empty, so the seed survives"
    );
    assert_eq!(
        fold_from(None, Some(2), &log),
        ProjectionState::At("/repo".to_owned()),
        "without a seed the header is the start"
    );
}

/// An existing directory returns as-is; a null projection is
/// backfilled with one change record.
#[test]
fn ensure_returns_existing_and_backfills_null_projection() {
    let (wd, log, _inject, scratch) =
        domain(FakeLog::default(), FakeInject::default(), &["launch"]);
    let got = wd.ensure("s1").expect("ensure");
    assert_eq!(got, scratch.path("launch"));
    // The null projection was backfilled exactly once.
    assert_eq!(log.change_count(), 1);
    let second = wd.ensure("s1").expect("second ensure");
    assert_eq!(second, scratch.path("launch"));
    assert_eq!(log.change_count(), 1);
}

/// A vanished committed directory restores the original with the
/// recovered commit; an also-vanished original refuses with the
/// dsh text.
#[test]
fn ensure_restores_the_original_and_refuses_when_it_is_gone_too() {
    // A committed /gone (the change log), no header cwd, default
    // launch exists: restore + recovered commit + recovered notice.
    let (wd, log, inject, scratch) = domain(
        FakeLog::with_changes(&["/gone"]),
        FakeInject::default(),
        &["launch"],
    );
    assert_eq!(wd.ensure("s1").expect("ensure"), scratch.path("launch"));
    assert_eq!(log.change_count(), 1);
    assert_eq!(inject.notices().len(), 1);
    assert!(inject.notices()[0].contains(&format!(
        "is unavailable. The working directory is now {}.",
        quote(&scratch.path("launch"))
    )));
    // A vanished header cwd is also-unavailable: the dsh recovery
    // refusal (the header's own project is the restore target; the
    // default launch dir exists but the committed state is the
    // vanished header project).
    let (wd, _log, _inject, _scratch) = domain(
        FakeLog::with_header("/nonexistent-repo"),
        FakeInject::default(),
        &["launch"],
    );
    assert_eq!(
        wd.ensure("s1").unwrap_err(),
        "working-directory: directory does not exist: \"/nonexistent-repo\""
    );
    // Neither exists: the dsh recovery refusal.
    let (wd, _log, _inject, _scratch) = domain(
        FakeLog::with_header("/nonexistent-repo-2"),
        FakeInject::default(),
        &[],
    );
    assert_eq!(
        wd.ensure("s1").unwrap_err(),
        "working-directory: directory does not exist: \"/nonexistent-repo-2\""
    );
}

/// `set` resolves against the current directory, commits once, and
/// queues the changed-variant notice.
#[test]
fn set_commits_and_notifies_the_changed_variant() {
    let (wd, log, inject, scratch) = domain(
        FakeLog::default(),
        FakeInject::default(),
        &["launch", "target"],
    );
    let got = wd.set("s1", &scratch.path("target")).expect("set");
    assert_eq!(got, scratch.path("target"));
    assert_eq!(log.change_count(), 1);
    let notices = inject.notices();
    assert_eq!(notices.len(), 1);
    assert_eq!(
        notices[0],
        format!(
            "The working directory changed from {} to {}.",
            quote(&scratch.path("launch")),
            quote(&scratch.path("target"))
        )
    );
}

struct FixedAbort(bool);

impl AbortProbe for FixedAbort {
    fn is_aborted(&self, _token: u64) -> Result<bool, String> {
        Ok(self.0)
    }
}

/// A cancelled token refuses both legs before any durable commit.
#[test]
fn token_abort_refuses_set_and_ensure_before_commit() {
    let scratch = Scratch::new("abort");
    let _ = scratch.make("target");
    let log: Arc<FakeLog> = Arc::new(FakeLog::default());
    let inject: Arc<FakeInject> = Arc::new(FakeInject::default());
    let wd = WorkingDirectories::new(
        Arc::clone(&log) as Arc<dyn SessionLog>,
        Arc::new(StdLeg),
        Arc::clone(&inject) as Arc<dyn AgentInject>,
        scratch.path("launch"),
    )
    .with_abort_probe(Arc::new(FixedAbort(true)));
    assert_eq!(
        wd.set_with_token("s1", &scratch.path("target"), Some(7))
            .unwrap_err(),
        "working-directory: operation aborted"
    );
    assert_eq!(
        wd.ensure_with_token("s1", Some(7)).unwrap_err(),
        "working-directory: operation aborted"
    );
    assert_eq!(log.change_count(), 0);
    assert_eq!(inject.notices().len(), 0);
}

/// The empty and not-a-directory refusals carry the dsh texts and
/// commit nothing.
#[test]
fn set_refuses_empty_and_nonexistent_without_committing() {
    let (wd, log, inject, _scratch) =
        domain(FakeLog::default(), FakeInject::default(), &["launch"]);
    assert_eq!(
        wd.set("s1", "").unwrap_err(),
        "working-directory: cd must not be empty"
    );
    assert_eq!(
        wd.set("s1", "/nonexistent-target-dir").unwrap_err(),
        "working-directory: directory does not exist: \"/nonexistent-target-dir\""
    );
    assert_eq!(log.change_count(), 0);
    assert_eq!(inject.notices().len(), 0);
}

/// Setting the directory that is already current short-circuits:
/// no append and no notice, still resolving the canonical form.
#[test]
fn set_same_directory_short_circuits() {
    let (wd, log, inject, scratch) = domain(
        FakeLog::default(),
        FakeInject::default(),
        &["launch", "target"],
    );
    wd.set("s1", &scratch.path("target")).expect("first set");
    wd.set("s1", &scratch.path("target")).expect("second set");
    assert_eq!(log.change_count(), 1);
    assert_eq!(inject.notices().len(), 1);
}

/// dsh `WorkingDirectoryService.commit`: a real move appends one
/// user/message notice attributed to the `working-directory` source;
/// an unchanged directory appends nothing.
#[test]
fn a_real_move_appends_the_working_directory_user_notice() {
    let (wd, log, inject, scratch) = domain(
        FakeLog::default(),
        FakeInject::default(),
        &["launch", "target"],
    );
    wd.set("s1", &scratch.path("target")).expect("move");
    let messages = inject.messages();
    assert_eq!(messages.len(), 1);
    assert_eq!(messages[0]["role"], serde_json::json!("user"));
    assert_eq!(
        messages[0]["source"]["kind"],
        serde_json::json!("working-directory")
    );
    assert_eq!(log.change_count(), 1);
    drop(messages);
    wd.set("s1", &scratch.path("target"))
        .expect("same directory");
    assert_eq!(
        inject.messages().len(),
        1,
        "no notice for an unchanged directory"
    );
    assert_eq!(log.change_count(), 1);
}

/// A notice refusal is contained: the commit stands (the dsh
/// warn-not-rollback judgment).
#[test]
fn set_commits_when_the_notice_refuses() {
    let (wd, log, _inject, scratch) = domain(
        FakeLog::default(),
        FakeInject::refusing(),
        &["launch", "target"],
    );
    let got = wd.set("s1", &scratch.path("target")).expect("set");
    assert_eq!(got, scratch.path("target"));
    assert_eq!(log.change_count(), 1);
}

/// The context text is empty without an agent and reflects the
/// ensured directory with one (the PROMPT contract's
/// working-directory context clause).
#[test]
fn context_tracks_the_working_directory() {
    let (wd, _log, _inject, scratch) = domain(
        FakeLog::default(),
        FakeInject::default(),
        &["launch", "target"],
    );
    assert_eq!(wd.context_text(None).expect("empty context"), "");
    let first = wd.context_text(Some("s1")).expect("context");
    assert_eq!(
        first,
        format!(
            "Current working directory: {}.",
            quote(&scratch.path("launch"))
        )
    );
    wd.set("s1", &scratch.path("target")).expect("set");
    let second = wd.context_text(Some("s1")).expect("context");
    assert_eq!(
        second,
        format!(
            "Current working directory: {}.",
            quote(&scratch.path("target"))
        )
    );
}

/// The set leg never moves the process directory or the session
/// origin (the dsh shell/process isolation and origin-permanence
/// clauses): the launch world and the header stay untouched.
#[test]
fn set_leaves_the_process_and_origin_untouched() {
    let before_process = std::env::current_dir().expect("process cwd");
    let (wd, log, _inject, scratch) = domain(
        FakeLog::with_header("/origin-repo"),
        FakeInject::default(),
        &["launch", "target"],
    );
    wd.set("s1", &scratch.path("target")).expect("set");
    assert_eq!(
        std::env::current_dir().expect("process cwd"),
        before_process
    );
    // The origin metadata rides the immutable header: no header
    // write face exists, and the log holds only the one change
    // record.
    assert_eq!(log.change_count(), 1);
}

/// The committed read folds once and then asks only for the tail:
/// the second and third reads start at the watermark, so a long log
/// is not re-serialized on every filesystem tool call (session.md
/// item 5). The relay fallback would be a fold-unit `stateOf`, which
/// re-enters this activation on the same thread.
#[test]
fn committed_read_walks_the_tail_only() {
    let (wd, log, _inject, _scratch) = domain(
        FakeLog::with_changes(&["/a", "/b"]),
        FakeInject::default(),
        &[],
    );
    assert_eq!(wd.get("s1").expect("first get"), "/b");
    assert_eq!(log.reads(), vec![0], "the first read folds from the start");
    assert_eq!(wd.get("s1").expect("second get"), "/b");
    assert_eq!(
        log.reads(),
        vec![0, 2],
        "the second read starts past the two folded events"
    );
    // A forward change is folded from its own single-event tail.
    wd.log.append("s1", "/c").expect("append");
    assert_eq!(wd.get("s1").expect("third get"), "/c");
    assert_eq!(log.reads(), vec![0, 2, 2]);
}

/// The session-disposed edge drops the entry (gate and watermark):
/// a detached session starts from a fresh fold, and the table does
/// not keep one entry per session ever seen (session.md items 5/7).
#[test]
fn forget_session_drops_the_entry() {
    let (wd, log, _inject, _scratch) = domain(
        FakeLog::with_changes(&["/a", "/b"]),
        FakeInject::default(),
        &[],
    );
    assert_eq!(wd.get("s1").expect("get"), "/b");
    assert_eq!(log.reads(), vec![0]);
    wd.forget_session("s1");
    assert_eq!(wd.get("s1").expect("after forget"), "/b");
    assert_eq!(
        log.reads(),
        vec![0, 0],
        "a forgotten session folds from the start again"
    );
}

/// A separator is platform-specific: on POSIX a backslash is an
/// ordinary name byte, so the production leg resolves a directory
/// named `a\\b` to itself instead of a two-level path (session.md
/// item 6; the probe-verified divergence from Node `path`). The
/// test drives the production leg, not the std-fs stand-in — the
/// stand-in never ran the lexical algebra the defect lived in.
#[cfg(unix)]
#[test]
fn a_backslash_is_an_ordinary_name_byte_on_unix() {
    let scratch = Scratch::new("backslash");
    let real = scratch.make("a\\b");
    let leg = LocalDirectoryLeg;
    let resolved = leg
        .resolve(&real, Some("/"))
        .expect("the production leg resolves");
    assert_eq!(
        resolved, real,
        "a backslash name byte must not be split into path segments"
    );
    assert_eq!(leg.stat_is_directory(&resolved).expect("stat"), Some(true));
}

/// A header cwd that vanished restores through the captured origin:
/// the origin rides the first read, so the recovery never needs a
/// second whole-log read.
#[test]
fn recovery_target_survives_the_tail_only_reads() {
    let (wd, log, _inject, _scratch) = domain(
        FakeLog::with_header("/nonexistent-origin-dir"),
        FakeInject::default(),
        &["launch"],
    );
    assert_eq!(
        wd.ensure("s1").unwrap_err(),
        "working-directory: directory does not exist: \"/nonexistent-origin-dir\"",
        "the refusal names the header origin, not the launch directory"
    );
    assert_eq!(log.reads(), vec![0], "the origin came from the first read");
    assert_eq!(log.change_count(), 0);
    // The projection state stays the header cwd (the dsh
    // `init: header.cwd ?? null` fold); the launch directory is the
    // fallback only where no header cwd exists.
    assert_eq!(
        wd.get("s1").expect("get"),
        "/nonexistent-origin-dir",
        "the failed recovery does not silently commit the launch fallback"
    );
}

/// A source that reports only the requested window (no stored count)
/// advances the watermark by that window: assuming a total there would
/// rewind it and re-fold the prefix forever.
#[test]
fn a_window_only_source_advances_by_the_window() {
    /// A log that answers with at most a two-event window and reports
    /// no stored count (the shape whose watermark must come from the
    /// window length).
    struct WindowedLog {
        events: Vec<&'static str>,
    }

    impl SessionLog for WindowedLog {
        fn read_from(&self, _id: &str, from: u64) -> Result<ColdLog, String> {
            let skip = usize::try_from(from).unwrap_or(usize::MAX);
            Ok(ColdLog {
                header: serde_json::json!({}),
                inherited_event_count: 0,
                events: Value::Array(
                    self.events
                        .iter()
                        .skip(skip)
                        .take(2)
                        .map(|cwd| {
                            serde_json::json!({ "type": ROOT_CHANGE_EVENT, "data": { "cwd": cwd } })
                        })
                        .collect(),
                ),
                total: None,
            })
        }

        fn append(&self, _id: &str, _cwd: &str) -> Result<(), String> {
            Ok(())
        }
    }

    let wd = WorkingDirectories::new(
        Arc::new(WindowedLog {
            events: vec!["/a", "/b", "/c"],
        }),
        Arc::new(LocalDirectoryLeg),
        Arc::new(FakeInject::default()),
        "/launch".to_owned(),
    );
    assert_eq!(wd.get("s1").expect("first"), "/b", "the first window");
    assert_eq!(
        wd.get("s1").expect("second"),
        "/c",
        "the watermark advanced by the window, so the third event arrives"
    );
    assert_eq!(wd.get("s1").expect("third"), "/c");
}

/// A session re-created under the same id starts a different log even
/// when it is exactly as long as the one folded here: the previous
/// incarnation's watermark must not be continued, or the new log's
/// prefix would never be folded (the length-only check could not see
/// this case).
#[test]
fn a_reincarnated_log_resets_the_fold_at_equal_length() {
    let (wd, log, _inject, _scratch) = domain(
        FakeLog::with_changes(&["/a", "/b"]),
        FakeInject::default(),
        &[],
    );
    assert_eq!(wd.get("s1").expect("first get"), "/b");
    // A different incarnation, same id, same length, different
    // content: the tail read past the old watermark would come back
    // empty and quietly keep "/b".
    log.reset_to(&["/x", "/y"]);
    assert_eq!(
        wd.get("s1").expect("after re-creation"),
        "/y",
        "the new incarnation's own events win over the old fold"
    );
}

/// A re-created session stores a different header `cwd` (the immutable
/// header carries the original project). The recovery target must follow
/// the NEW incarnation's header: a stale origin from the log that went
/// away would refuse a recovery the new incarnation could complete.
#[test]
fn a_reincarnation_recovers_from_its_own_header_origin() {
    let (wd, log, _inject, scratch) = domain(FakeLog::default(), FakeInject::default(), &["here"]);
    // The first incarnation: header cwd is missing, and its log moved to
    // another missing directory, so the recovery target (the header
    // origin) is the only candidate and it is missing too -> refuse.
    log.set_header_cwd("/gone-one");
    log.reset_to(&["/gone-two"]);
    assert_eq!(
        wd.ensure("s1").unwrap_err(),
        "working-directory: directory does not exist: \"/gone-one\"",
        "the first incarnation refuses through its own origin"
    );
    // A re-created session under the same id: a NEW header cwd that
    // exists, and a fresh log whose latest value does not.
    log.set_header_cwd(&scratch.path("here"));
    log.reset_to(&["/gone-three"]);
    let ensured = wd
        .ensure("s1")
        .expect("the new incarnation's origin exists");
    assert_eq!(
        ensured,
        std::fs::canonicalize(scratch.path("here")).map_or_else(
            |_| scratch.path("here"),
            |path| path.to_string_lossy().into_owned()
        ),
        "the recovery follows the new incarnation's header origin, not the stale one"
    );
}

/// A resumed session over a fresh, shorter log restarts the fold
/// instead of trusting the stale watermark: without the restart the
/// owner would fold a tail that no longer lines up with its prefix.
#[test]
fn a_shorter_log_restarts_the_fold() {
    let (wd, log, _inject, _scratch) = domain(
        FakeLog::with_changes(&["/a", "/b"]),
        FakeInject::default(),
        &[],
    );
    assert_eq!(wd.get("s1").expect("first get"), "/b");
    assert_eq!(log.reads(), vec![0]);
    // The resume publishes a fresh one-event log under the same id.
    log.reset_to(&["/fresh"]);
    assert_eq!(
        wd.get("s1").expect("after resume"),
        "/fresh",
        "the fresh log's own state wins over the stale watermark"
    );
    assert_eq!(
        log.reads(),
        vec![0, 2, 0],
        "the reader detects the short log and re-reads from the start"
    );
}

#[derive(Default)]
struct RecordingAccess {
    requests: Mutex<Vec<Value>>,
    refuse: Mutex<Option<String>>,
}

impl AccessSeam for RecordingAccess {
    fn check(&self, request: &Value) -> Result<(), String> {
        self.requests
            .lock()
            .expect("requests")
            .push(request.clone());
        self.refuse
            .lock()
            .expect("refuse")
            .clone()
            .map_or(Ok(()), Err)
    }
}

#[test]
fn set_host_records_the_selection_without_moving_the_directory() {
    let scratch = Scratch::new("host");
    let here = scratch.make("here");
    let log = Arc::new(FakeLog::with_header(&here));
    let inject = Arc::new(FakeInject::default());
    let access = Arc::new(RecordingAccess::default());
    let wd = WorkingDirectories::new(
        Arc::clone(&log) as Arc<dyn SessionLog>,
        Arc::new(StdLeg),
        Arc::clone(&inject) as Arc<dyn AgentInject>,
        scratch.path("launch"),
    )
    .with_access(Arc::clone(&access) as Arc<dyn AccessSeam>);
    let host = ExecutionHost {
        id: "build".to_owned(),
        cwd: "/srv/project".to_owned(),
    };
    wd.set_host("s1", Some(host.clone()), None)
        .expect("selects host");
    assert_eq!(wd.host("s1").expect("host"), Some(host.clone()));
    assert_eq!(wd.get("s1").expect("cwd"), here);
    assert_eq!(
        inject.notices().len(),
        0,
        "a host selection queues no notice"
    );
    assert_eq!(
        access.requests.lock().expect("requests")[0],
        serde_json::json!({
            "agent": "s1",
            "path": null,
            "host": { "id": "build", "cwd": "/srv/project" },
        })
    );
    // Selecting the same host records nothing; local clears it.
    let count = log.change_count();
    wd.set_host("s1", Some(host), None).expect("same host");
    assert_eq!(log.change_count(), count);
    wd.set_host("s1", None, None).expect("local");
    assert_eq!(wd.host("s1").expect("host"), None);
    assert_eq!(log.change_count(), count + 1);
    assert_eq!(
        access.requests.lock().expect("requests")[2]["host"],
        Value::Null
    );
}

#[test]
fn access_refusal_blocks_set_ensure_and_set_host() {
    let scratch = Scratch::new("access");
    let here = scratch.make("here");
    let elsewhere = scratch.make("elsewhere");
    let log = Arc::new(FakeLog::with_header(&here));
    let access = Arc::new(RecordingAccess::default());
    *access.refuse.lock().expect("refuse") = Some("WORKTREE_HOST_UNSUPPORTED".to_owned());
    let wd = WorkingDirectories::new(
        Arc::clone(&log) as Arc<dyn SessionLog>,
        Arc::new(StdLeg),
        Arc::new(FakeInject::default()),
        scratch.path("launch"),
    )
    .with_access(Arc::clone(&access) as Arc<dyn AccessSeam>);
    assert_eq!(
        wd.set("s1", &elsewhere).expect_err("set refused"),
        "WORKTREE_HOST_UNSUPPORTED"
    );
    assert_eq!(
        wd.ensure("s1").expect_err("ensure refused"),
        "WORKTREE_HOST_UNSUPPORTED"
    );
    assert_eq!(
        wd.set_host("s1", None, None).expect_err("host refused"),
        "WORKTREE_HOST_UNSUPPORTED"
    );
    assert_eq!(log.change_count(), 0);
    assert_eq!(access.requests.lock().expect("requests").len(), 3);
    assert_eq!(
        access.requests.lock().expect("requests")[0],
        serde_json::json!({ "agent": "s1", "path": elsewhere })
    );
    assert_eq!(
        access.requests.lock().expect("requests")[1],
        serde_json::json!({ "agent": "s1", "path": null })
    );
}

#[test]
fn host_folds_from_workspace_root_change_and_set_clears_it() {
    let scratch = Scratch::new("fold-host");
    let here = scratch.make("here");
    let elsewhere = scratch.make("elsewhere");
    let log = Arc::new(FakeLog::with_changes(&[&here]));
    let wd = WorkingDirectories::new(
        Arc::clone(&log) as Arc<dyn SessionLog>,
        Arc::new(StdLeg),
        Arc::new(FakeInject::default()),
        scratch.path("launch"),
    );
    assert_eq!(wd.host("s1").expect("initial host"), None);
    wd.set_host(
        "s1",
        Some(ExecutionHost {
            id: "build".to_owned(),
            cwd: "/srv".to_owned(),
        }),
        None,
    )
    .expect("host");
    assert_eq!(
        wd.host("s1").expect("host").map(|host| host.id),
        Some("build".to_owned())
    );
    wd.set("s1", &elsewhere).expect("local move");
    assert_eq!(wd.host("s1").expect("cleared"), None);
    assert_eq!(log.change_count(), 2, "host event plus local move event");
}

#[test]
fn set_to_the_current_directory_keeps_the_execution_host() {
    let scratch = Scratch::new("same-dir-host");
    let here = scratch.make("here");
    let log = Arc::new(FakeLog::with_header(&here));
    let wd = WorkingDirectories::new(
        Arc::clone(&log) as Arc<dyn SessionLog>,
        Arc::new(StdLeg),
        Arc::new(FakeInject::default()),
        scratch.path("launch"),
    );
    wd.set_host(
        "s1",
        Some(ExecutionHost {
            id: "build".to_owned(),
            cwd: "/srv".to_owned(),
        }),
        None,
    )
    .expect("host");
    let count = log.change_count();
    let returned = wd.set("s1", &here).expect("same dir");
    assert_eq!(returned, here);
    assert_eq!(
        log.change_count(),
        count,
        "a same-directory set records nothing"
    );
    assert_eq!(
        wd.host("s1").expect("host").map(|host| host.id),
        Some("build".to_owned()),
        "the host selection survives a set that does not move"
    );
}
