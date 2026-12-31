// Rust guideline compliant 2026-11-26
//! The registry behavior pins (one dsh judgment per test).

use serde_json::json;

use crate::seams::WorkspaceStorage;
use crate::support::harness;

#[test]
fn create_canonicalizes_and_is_idempotent_over_one_directory() {
    let t = harness();
    // /tmp/link-a resolves to the /tmp/ws-a canon.
    t.paths.canonical_map("/tmp/link-a", "/tmp/ws-a");
    t.paths.directory("/tmp/ws-a");
    let (view, created) = t.registry.create("/tmp/link-a").expect("creates");
    assert!(created);
    assert_eq!(view.path, "/tmp/ws-a");
    assert_eq!(view.title, "ws-a");
    let (again, created_again) = t.registry.create("/tmp/ws-a").expect("resolves");
    assert!(!created_again);
    assert_eq!(again.workspace_id, view.workspace_id);
}

#[test]
fn create_refuses_a_non_directory_with_the_invalid_path_error() {
    let t = harness();
    t.paths.canonical_map("/tmp/file-a", "/tmp/file-a");
    t.paths.file("/tmp/file-a");
    let error = t
        .registry
        .create("/tmp/file-a")
        .expect_err("a plain file refuses");
    assert_eq!(
        error,
        "cannot create a Workspace at \"/tmp/file-a\": path is not a directory"
    );
    assert_eq!(
        t.storage.table_entries().expect("rows"),
        Vec::<(String, serde_json::Value)>::new()
    );
}

#[test]
fn create_refuses_an_unresolvable_path_verbatim() {
    let t = harness();
    t.paths.refuse("/tmp/gone", "not found");
    let error = t.registry.create("/tmp/gone").expect_err("refuses");
    assert_eq!(
        error,
        "cannot create a Workspace at \"/tmp/gone\": not found"
    );
}

#[test]
fn rename_conflict_refusal_lives_in_the_registry_and_the_adapter_owns_blank() {
    let t = harness();
    t.paths.directory("/tmp/one");
    t.paths.directory("/tmp/two");
    let (w1, _) = t.registry.create("/tmp/one").expect("w1");
    let (w2, _) = t.registry.create("/tmp/two").expect("w2");
    // The registry sees pre-trimmed titles (the dsh WorkspaceCommands
    // trims and refuses blanks before the registry call); a same-title
    // rename is the idempotent no-op arm.
    let same = t
        .registry
        .rename(&w2.workspace_id, "two")
        .expect("same title is a no-op");
    assert_eq!(same.title, "two");
    let _ = w1;
}

#[test]
fn rename_to_a_conflicting_title_is_refused_and_a_rename_publishes_upsert() {
    let t = harness();
    t.paths.directory("/tmp/one");
    t.paths.directory("/tmp/two");
    let (_, _) = t.registry.create("/tmp/one").expect("w1");
    let (w2, _) = t.registry.create("/tmp/two").expect("w2");
    let frames_before = t.changes.payloads.lock().expect("frames").len();
    let error = t
        .registry
        .rename(&w2.workspace_id, "one")
        .expect_err("conflict refuses");
    assert_eq!(error, "Workspace name 'one' is already in use");
    let updated = t
        .registry
        .rename(&w2.workspace_id, "beta")
        .expect("renames");
    assert_eq!(updated.title, "beta");
    let frames = t.changes.payloads.lock().expect("frames")[frames_before..].to_vec();
    assert!(
        frames
            .iter()
            .any(|frame| frame["type"] == "upsert" && frame["workspace"]["title"] == "beta"),
        "{frames:?}"
    );
    // The unchanged rename writes nothing.
    let frames_before = t.changes.payloads.lock().expect("frames").len();
    let same = t.registry.rename(&w2.workspace_id, "beta").expect("same");
    assert_eq!(same.title, "beta");
    assert_eq!(
        t.changes.payloads.lock().expect("frames").len(),
        frames_before
    );
}

#[test]
fn insert_before_refuses_an_unanchored_move_and_orders() {
    let t = harness();
    t.paths.directory("/tmp/one");
    t.paths.directory("/tmp/two");
    let (w1, _) = t.registry.create("/tmp/one").expect("w1");
    let (w2, _) = t.registry.create("/tmp/two").expect("w2");
    let error = t
        .registry
        .insert_before(&w1.workspace_id, Some("w3"))
        .expect_err("unknown anchor refuses");
    assert_eq!(error, "cannot reorder unknown workspace 'w3'");
    // create prepends, so order is [w2, w1]; move w2 before w1's anchor
    // position (itself) is a no-op; move w1 without anchor appends.
    let order = t
        .registry
        .insert_before(&w1.workspace_id, None)
        .expect("appends");
    assert_eq!(
        order,
        vec![w2.workspace_id.clone(), w1.workspace_id.clone()]
    );
    let order = t
        .registry
        .insert_before(&w2.workspace_id, Some(&w1.workspace_id))
        .expect("moves before");
    assert_eq!(order, vec![w2.workspace_id, w1.workspace_id]);
}

#[test]
fn pin_and_archive_are_mutually_exclusive_with_dsh_texts() {
    let t = harness();
    t.paths.directory("/tmp/ws-a");
    let _ = t.registry.create("/tmp/ws-a").expect("ws");
    t.headers.push("s1", Some("/tmp/ws-a"), 100);
    // The membership index only fills through `start` or a `session_known`
    // walk; run start so the index builds.
    t.registry.start().expect("starts");
    let pinned = t.registry.pin_session("s1").expect("pins");
    assert_eq!(pinned, vec!["s1".to_owned()]);
    let archived = t.registry.archive_session("s1", false).expect("archives");
    assert_eq!(archived, vec!["s1".to_owned()]);
    let baseline = t.registry.baseline().expect("baseline");
    assert!(baseline.pinned_session_ids.is_empty(), "{baseline:?}");
    let error = t
        .registry
        .pin_session("s1")
        .expect_err("archived pin refuses");
    assert_eq!(error, "cannot pin session 's1': the session is archived");
}

#[test]
fn archive_refuses_an_unknown_session_verbatim() {
    let t = harness();
    t.registry.start().expect("starts");
    let error = t
        .registry
        .archive_session("s9", false)
        .expect_err("unknown");
    assert_eq!(
        error,
        "cannot archive session 's9': live sessions and session persistence hold no such session"
    );
}

#[test]
fn archive_activity_refuses_active_sessions_and_stop_activity_stops() {
    let t = harness();
    t.paths.directory("/tmp/ws-a");
    let _ = t.registry.create("/tmp/ws-a").expect("ws");
    t.headers.push("s1", Some("/tmp/ws-a"), 100);
    t.registry.start().expect("starts");
    t.admission
        .set_activity("s1", vec![json!({ "kind": "turn" })]);
    let error = t
        .registry
        .archive_session("s1", false)
        .expect_err("active refuses");
    let document: serde_json::Value = serde_json::from_str(&error).expect("structured error");
    assert_eq!(document["code"], "workspace/session-active");
    assert_eq!(
        document["message"],
        "cannot archive session 's1': the session is active (turn)"
    );
    assert_eq!(document["details"]["sessionId"], "s1");
    assert_eq!(document["details"]["activity"][0]["kind"], "turn");
    // Nothing was written and no stop/follow-up dispatch ran.
    assert_eq!(
        t.registry
            .baseline()
            .expect("baseline")
            .archived_session_ids,
        Vec::<String>::new()
    );
    assert_eq!(t.admission.calls(), vec!["activity:s1".to_owned()]);
    // stopActivity writes first, then stops and admits follow-up work.
    let archived = t
        .registry
        .archive_session("s1", true)
        .expect("stops and archives");
    assert_eq!(archived, vec!["s1".to_owned()]);
    assert_eq!(
        t.admission.calls(),
        vec![
            "activity:s1".to_owned(),
            "stop:s1".to_owned(),
            "archived:s1".to_owned()
        ]
    );
    assert_eq!(
        *t.admission
            .archived_snapshots
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner),
        vec![vec!["s1".to_owned()]]
    );
    // An already-archived id resolves without asking or stopping again.
    let again = t.registry.archive_session("s1", false).expect("idempotent");
    assert_eq!(again, vec!["s1".to_owned()]);
    assert_eq!(t.admission.calls().len(), 3);
}

#[test]
fn unarchiving_refusal_retains_the_archived_state() {
    let t = harness();
    t.paths.directory("/tmp/ws-a");
    let _ = t.registry.create("/tmp/ws-a").expect("ws");
    t.headers.push("s1", Some("/tmp/ws-a"), 100);
    t.registry.start().expect("starts");
    t.registry.archive_session("s1", false).expect("archives");
    *t.admission.unarchiving_error.lock().expect("error") = Some("still cleaning".to_owned());
    let error = t.registry.unarchive_session("s1").expect_err("refuses");
    assert_eq!(error, "still cleaning");
    assert_eq!(
        t.registry
            .baseline()
            .expect("baseline")
            .archived_session_ids,
        vec!["s1".to_owned()]
    );
    *t.admission.unarchiving_error.lock().expect("error") = None;
    let archived = t.registry.unarchive_session("s1").expect("unarchives");
    assert_eq!(archived, Vec::<String>::new());
    assert!(
        t.admission
            .calls()
            .iter()
            .any(|call| call == "unarchiving:s1")
    );
}

#[test]
fn archive_all_sessions_refuses_active_and_archives_candidates() {
    let t = harness();
    t.paths.directory("/tmp/ws-a");
    let (view, _) = t.registry.create("/tmp/ws-a").expect("ws");
    t.headers.push("s1", Some("/tmp/ws-a"), 100);
    t.headers.push("s2", Some("/tmp/ws-a"), 100);
    t.registry.start().expect("starts");
    t.admission
        .set_activity("s2", vec![json!({ "kind": "job", "items": [] })]);
    let error = t
        .registry
        .archive_all_sessions(&view.workspace_id)
        .expect_err("active refuses");
    let document: serde_json::Value = serde_json::from_str(&error).expect("structured error");
    assert_eq!(document["code"], "workspace/sessions-active");
    assert_eq!(document["details"]["workspaceId"], view.workspace_id);
    assert_eq!(document["details"]["sessions"][0]["sessionId"], "s2");
    assert_eq!(
        t.registry
            .baseline()
            .expect("baseline")
            .archived_session_ids,
        Vec::<String>::new()
    );
    t.admission.set_activity("s2", Vec::new());
    let newly = t
        .registry
        .archive_all_sessions(&view.workspace_id)
        .expect("archives")
        .expect("known workspace");
    assert_eq!(newly.len(), 2);
    let baseline = t.registry.baseline().expect("baseline");
    assert_eq!(baseline.archived_session_ids.len(), 2);
    assert_eq!(
        t.admission
            .archived_snapshots
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .len(),
        2
    );
    assert!(
        t.registry
            .archive_all_sessions("missing")
            .expect("unknown")
            .is_none()
    );
}

#[test]
fn delete_is_idempotent_and_pending_mutation_recovers() {
    let t = harness();
    t.paths.directory("/tmp/one");
    let (w1, _) = t.registry.create("/tmp/one").expect("w1");
    assert!(t.registry.delete(&w1.workspace_id).expect("deletes"));
    assert!(!t.registry.delete(&w1.workspace_id).expect("idempotent"));
    // The recovery arm: a delete marker over an id absent from the
    // order deletes the row and clears the marker at start.
    let t2 = harness();
    t2.storage.set_global_raw(json!({
        "initialized": true,
        "workspaceIds": [],
        "archivedSessionIds": [],
        "pinnedSessionIds": [],
        "pendingMutation": { "operation": "delete", "workspaceId": "w9" },
    }));
    t2.storage.set_row(
        "w9",
        json!({
            "path": "/tmp/x", "title": "x", "sessionIds": [],
            "createdAt": "", "updatedAt": "",
        }),
    );
    t2.registry.start().expect("recovers");
    assert!(t2.row_of("w9").is_none(), "the marked row was deleted");
    assert!(
        t2.global().get("pendingMutation").is_none(),
        "{}",
        t2.global()
    );
}

#[test]
fn the_membership_view_filters_candidates_by_canonical_cwd() {
    let t = harness();
    t.paths.directory("/tmp/ws-a");
    t.registry.create("/tmp/ws-a").expect("ws");
    t.headers.push("s1", Some("/tmp/ws-a"), 100);
    t.headers.push("s2", Some("/tmp/other"), 200);
    t.registry.start().expect("starts");
    let workspace_id = t.registry.baseline().expect("baseline").items[0]
        .workspace_id
        .clone();
    // The dsh attach face: s1's header cwd resolves to the workspace
    // path, so it joins the account; s2 never attaches.
    t.registry
        .attach_session(&workspace_id, "s1")
        .expect("attaches");
    let baseline = t.registry.baseline().expect("baseline");
    assert_eq!(baseline.items.len(), 1);
    assert_eq!(baseline.items[0].session_ids, vec!["s1".to_owned()]);
    // The mismatched cwd refuses the attach without writing (the dsh
    // attach validation chain; /tmp/other is a directory, so the chain
    // reaches the canonical-equality gate).
    t.paths.directory("/tmp/other");
    let error = t
        .registry
        .attach_session(&workspace_id, "s2")
        .expect_err("a mismatched cwd refuses");
    assert!(error.contains("its cwd resolves to"), "{error}");
    // The stored account carries exactly the attached session.
    let rows = t.storage.table_entries().expect("rows");
    assert_eq!(rows.len(), 1);
    assert_eq!(
        rows[0].1["sessionIds"],
        json!(["s1"]),
        "the stored account carries exactly the attached session"
    );
}

#[test]
fn bootstrap_groups_stored_headers_by_canonical_cwd() {
    let t = harness();
    t.paths.canonical_map("/tmp/ws-a", "/tmp/ws-a");
    t.paths.canonical_map("/tmp/ws-b", "/tmp/ws-b");
    t.paths.directory("/tmp/ws-a");
    t.paths.directory("/tmp/ws-b");
    t.headers.push("s1", Some("/tmp/ws-a"), 100);
    t.headers.push("s2", Some("/tmp/ws-a"), 200);
    t.headers.push("s3", Some("/tmp/ws-b"), 300);
    t.registry.start().expect("bootstraps");
    let baseline = t.registry.baseline().expect("baseline");
    assert_eq!(baseline.items.len(), 2, "{baseline:?}");
    // Newest group first (ws-b at t=300, ws-a at t=200).
    assert_eq!(baseline.items[0].path, "/tmp/ws-b");
    assert_eq!(baseline.items[0].session_ids, vec!["s3".to_owned()]);
    assert_eq!(baseline.items[1].path, "/tmp/ws-a");
    // Group order is newest-first within the group (s2 t=200 before s1 t=100).
    assert_eq!(
        baseline.items[1].session_ids,
        vec!["s2".to_owned(), "s1".to_owned()]
    );
    assert_eq!(t.global()["initialized"], true);
}

#[test]
fn backfill_merges_matching_workspaces_and_creates_stray_rows() {
    // WEB-02 + the user-requested auto-create follow-up: `create` stamps
    // initialized=true with an empty account, so a registry that predates
    // its sessions never bootstraps them. The activation backfill merges
    // headers whose canonical cwd matches an existing row, and the
    // one-time auto-create backfill gives every remaining unaccounted cwd
    // its own row (so TUI/CLI sessions no longer sit under Ungrouped).
    let t = harness();
    t.paths.directory("/tmp/ws-a");
    t.paths.directory("/tmp/other");
    let (ws, _) = t.registry.create("/tmp/ws-a").expect("ws");
    t.headers.push("s1", Some("/tmp/ws-a"), 100);
    t.headers.push("s2", Some("/tmp/ws-a"), 200);
    t.headers.push("s3", Some("/tmp/other"), 300);
    let frames_after_create = t.changes.payloads.lock().expect("frames").len();
    t.registry.start().expect("starts");
    let baseline = t.registry.baseline().expect("baseline");
    assert_eq!(baseline.items.len(), 2, "{baseline:?}");
    let ws_a = baseline
        .items
        .iter()
        .find(|item| item.path == "/tmp/ws-a")
        .expect("the existing row");
    assert_eq!(
        ws_a.session_ids,
        vec!["s2".to_owned(), "s1".to_owned()],
        "the dsh bootstrap merge arm order: historical newest-first"
    );
    let other = baseline
        .items
        .iter()
        .find(|item| item.path == "/tmp/other")
        .expect("the stray cwd gets its own row");
    assert_eq!(other.session_ids, vec!["s3".to_owned()]);
    assert_eq!(t.storage.table_entries().expect("rows").len(), 2);
    // The merge rewrote the stored row; the auto-create wrote the stray
    // row; the order frame follows the newest header time.
    assert_eq!(
        t.row_of(&ws.workspace_id).expect("row")["sessionIds"],
        json!(["s2", "s1"])
    );
    let frames = t.changes.payloads.lock().expect("frames")[frames_after_create..].to_vec();
    assert!(
        frames.iter().any(|frame| frame["type"] == "upsert"
            && frame["workspace"]["sessionIds"] == json!(["s2", "s1"])),
        "{frames:?}"
    );
    assert!(
        frames.iter().any(|frame| frame["type"] == "upsert"
            && frame["workspace"]["path"] == "/tmp/other"
            && frame["workspace"]["sessionIds"] == json!(["s3"])),
        "{frames:?}"
    );
    assert!(
        frames.iter().any(|frame| frame["type"] == "order"),
        "{frames:?}"
    );
    assert_eq!(
        t.global()["workspaceIds"],
        json!([other.workspace_id, ws.workspace_id]),
        "the registry order follows the newest header time"
    );
    // The durable upgrade flags land with the one-time passes.
    assert_eq!(t.global()["historyBackfillDone"], true);
    assert_eq!(t.global()["historyAutoCreateDone"], true);
}

#[test]
fn backfill_preserves_stored_members_and_stays_idle_when_nothing_changed() {
    // The stored members keep their relative order behind the merged
    // historical block (the dsh [...historical, ...current] expression),
    // and a second activation that merges nothing writes no row and
    // emits no frame (the dsh unchanged-sentinel judgment).
    let t = harness();
    t.paths.directory("/tmp/ws-a");
    t.storage.set_row(
        "w1",
        json!({
            "path": "/tmp/ws-a", "title": "ws-a", "sessionIds": ["s9"],
            "createdAt": "t", "updatedAt": "t",
        }),
    );
    t.storage.set_global_raw(json!({
        "initialized": true,
        "workspaceIds": ["w1"],
        "archivedSessionIds": [],
        "pinnedSessionIds": [],
    }));
    t.headers.push("s1", Some("/tmp/ws-a"), 100);
    t.headers.push("s9", Some("/tmp/ws-a"), 50);
    t.registry.start().expect("first start backfills");
    let baseline = t.registry.baseline().expect("baseline");
    assert_eq!(
        baseline.items[0].session_ids,
        vec!["s1".to_owned(), "s9".to_owned()],
        "historical sits ahead; the stored member keeps its slot"
    );
    let frames = t.changes.payloads.lock().expect("frames").len();
    t.registry.start().expect("second start");
    assert_eq!(
        t.changes.payloads.lock().expect("frames").len(),
        frames,
        "an idle backfill writes no frame"
    );
    assert_eq!(
        t.row_of("w1").expect("row")["sessionIds"],
        json!(["s1", "s9"]),
        "the stored row keeps the merged account"
    );
}

#[test]
fn backfill_runs_once_so_a_detached_member_stays_detached() {
    // The one-time gate is the point of the upgrade: dsh's bootstrap
    // merge runs exactly once, so an explicit detach (the fr-webhook
    // rollback face) and any later prune stay stable across restarts —
    // an every-boot merge would resurrect them at the account head.
    let t = harness();
    t.paths.directory("/tmp/ws-a");
    t.storage.set_row(
        "w1",
        json!({
            "path": "/tmp/ws-a", "title": "ws-a", "sessionIds": [],
            "createdAt": "t", "updatedAt": "t",
        }),
    );
    t.storage.set_global_raw(json!({
        "initialized": true,
        "workspaceIds": ["w1"],
        "archivedSessionIds": [],
        "pinnedSessionIds": [],
    }));
    t.headers.push("s1", Some("/tmp/ws-a"), 100);
    t.registry.start().expect("first start backfills");
    let baseline = t.registry.baseline().expect("baseline");
    assert_eq!(baseline.items[0].session_ids, vec!["s1".to_owned()]);
    t.registry.detach_session("w1", "s1").expect("detaches");
    // A late header created after the upgrade must not re-run the merge.
    t.headers.push("s2", Some("/tmp/ws-a"), 200);
    let frames = t.changes.payloads.lock().expect("frames").len();
    t.registry.start().expect("second start skips the merge");
    let baseline = t.registry.baseline().expect("baseline");
    assert_eq!(
        baseline.items[0].session_ids,
        Vec::<String>::new(),
        "the detached member stays detached; the late header stays unaccounted"
    );
    assert_eq!(
        t.changes.payloads.lock().expect("frames").len(),
        frames,
        "the gated start writes no frame"
    );
    assert_eq!(t.global()["historyBackfillDone"], true);
}

#[test]
fn backfill_frames_project_the_view_not_the_raw_account() {
    // The upsert frame rides the dsh entity's filtered sessionIds getter
    // (the changedWorkspaceView shape), so the frame never disagrees
    // with the baseline a follower reads next: a stored member whose
    // header stopped resolving stays in the row but leaves the wire.
    let t = harness();
    t.paths.directory("/tmp/ws-a");
    t.storage.set_row(
        "w1",
        json!({
            "path": "/tmp/ws-a", "title": "ws-a", "sessionIds": ["ghost"],
            "createdAt": "t", "updatedAt": "t",
        }),
    );
    t.storage.set_global_raw(json!({
        "initialized": true,
        "workspaceIds": ["w1"],
        "archivedSessionIds": [],
        "pinnedSessionIds": [],
    }));
    t.headers.push("s1", Some("/tmp/ws-a"), 100);
    let frames_after_seed = t.changes.payloads.lock().expect("frames").len();
    t.registry.start().expect("starts");
    // The stored row keeps the merged raw account (the dsh bootstrap
    // writes the merge verbatim)…
    assert_eq!(
        t.row_of("w1").expect("row")["sessionIds"],
        json!(["s1", "ghost"])
    );
    // …while the frame and the baseline project the filtered view.
    let frames = t.changes.payloads.lock().expect("frames")[frames_after_seed..].to_vec();
    assert_eq!(frames.len(), 1, "{frames:?}");
    assert_eq!(frames[0]["workspace"]["sessionIds"], json!(["s1"]));
    let baseline = t.registry.baseline().expect("baseline");
    assert_eq!(baseline.items[0].session_ids, vec!["s1".to_owned()]);
}

#[test]
fn auto_create_backfill_creates_rows_for_unaccounted_cwds_once() {
    // The user-requested follow-up to PRD 19.2 条 155: an initialized
    // registry whose sessions live in directories with no workspace row
    // gets one row per unaccounted canonical cwd, newest-first members,
    // and the registry order follows the newest header time. The durable
    // flag keeps a later delete from resurrecting the row.
    let t = harness();
    t.paths.directory("/tmp/ws-a");
    t.paths.directory("/tmp/ws-b");
    t.paths.directory("/tmp/ws-c");
    t.storage.set_row(
        "w1",
        json!({
            "path": "/tmp/ws-a", "title": "ws-a", "sessionIds": ["s1", "s2"],
            "createdAt": "t", "updatedAt": "t",
        }),
    );
    t.storage.set_global_raw(json!({
        "initialized": true,
        "workspaceIds": ["w1"],
        "archivedSessionIds": [],
        "pinnedSessionIds": [],
        "historyBackfillDone": true,
    }));
    t.headers.push("s1", Some("/tmp/ws-a"), 100);
    t.headers.push("s2", Some("/tmp/ws-a"), 200);
    t.headers.push("s3", Some("/tmp/ws-b"), 300);
    t.headers.push("s4", Some("/tmp/ws-b"), 400);
    t.headers.push("s5", Some("/tmp/ws-c"), 500);
    t.registry.start().expect("starts");
    let baseline = t.registry.baseline().expect("baseline");
    assert_eq!(baseline.items.len(), 3, "{baseline:?}");
    assert_eq!(baseline.items[0].path, "/tmp/ws-c");
    assert_eq!(baseline.items[0].session_ids, vec!["s5".to_owned()]);
    assert_eq!(baseline.items[1].path, "/tmp/ws-b");
    assert_eq!(
        baseline.items[1].session_ids,
        vec!["s4".to_owned(), "s3".to_owned()]
    );
    assert_eq!(baseline.items[2].path, "/tmp/ws-a");
    assert_eq!(
        baseline.items[2].session_ids,
        vec!["s1".to_owned(), "s2".to_owned()]
    );
    assert_eq!(t.global()["historyAutoCreateDone"], true);
    // A later delete stays deleted across the next activation.
    let ws_b = baseline.items[1].workspace_id.clone();
    t.registry.delete(&ws_b).expect("deletes");
    t.registry.start().expect("second start");
    let baseline = t.registry.baseline().expect("baseline");
    assert_eq!(baseline.items.len(), 2, "{baseline:?}");
    assert!(baseline.items.iter().all(|item| item.path != "/tmp/ws-b"));
}

#[test]
fn session_created_auto_attach_joins_matching_and_creates_missing_rows() {
    let t = harness();
    t.paths.directory("/tmp/ws-a");
    t.paths.directory("/tmp/ws-b");
    let (ws_a, _) = t.registry.create("/tmp/ws-a").expect("ws-a");
    t.headers.push("s1", Some("/tmp/ws-a"), 100);
    t.headers.push("s2", Some("/tmp/ws-b"), 200);
    t.registry
        .attach_or_create_for_session("s1")
        .expect("attaches to the existing row");
    let baseline = t.registry.baseline().expect("baseline");
    let row_a = baseline
        .items
        .iter()
        .find(|item| item.workspace_id == ws_a.workspace_id)
        .expect("ws-a");
    assert_eq!(row_a.session_ids, vec!["s1".to_owned()]);
    t.registry
        .attach_or_create_for_session("s2")
        .expect("creates the missing row");
    let baseline = t.registry.baseline().expect("baseline");
    assert_eq!(baseline.items.len(), 2, "{baseline:?}");
    let row_b = baseline
        .items
        .iter()
        .find(|item| item.path == "/tmp/ws-b")
        .expect("ws-b");
    assert_eq!(row_b.session_ids, vec!["s2".to_owned()]);
    // Idempotent: a second event for the same session writes nothing.
    let frames = t.changes.payloads.lock().expect("frames").len();
    t.registry
        .attach_or_create_for_session("s2")
        .expect("idempotent");
    assert_eq!(t.changes.payloads.lock().expect("frames").len(), frames);
}

#[test]
fn auto_create_backfill_skips_subagent_sessions() {
    let t = harness();
    t.paths.directory("/tmp/ws-a");
    t.paths.directory("/tmp/ws-child");
    t.storage.set_row(
        "w1",
        json!({
            "path": "/tmp/ws-a", "title": "ws-a", "sessionIds": ["s1"],
            "createdAt": "t", "updatedAt": "t",
        }),
    );
    t.storage.set_global_raw(json!({
        "initialized": true,
        "workspaceIds": ["w1"],
        "archivedSessionIds": [],
        "pinnedSessionIds": [],
        "historyBackfillDone": true,
    }));
    t.headers.push("s1", Some("/tmp/ws-a"), 100);
    t.headers
        .push_origin("c1", Some("/tmp/ws-child"), 200, Some("subagent"));
    t.registry.start().expect("starts");
    let baseline = t.registry.baseline().expect("baseline");
    assert_eq!(baseline.items.len(), 1, "{baseline:?}");
    assert_eq!(baseline.items[0].path, "/tmp/ws-a");
}

#[test]
fn auto_create_backfill_is_idle_when_every_cwd_has_a_row() {
    let t = harness();
    t.paths.directory("/tmp/ws-a");
    t.storage.set_row(
        "w1",
        json!({
            "path": "/tmp/ws-a", "title": "ws-a", "sessionIds": ["s1"],
            "createdAt": "t", "updatedAt": "t",
        }),
    );
    t.storage.set_global_raw(json!({
        "initialized": true,
        "workspaceIds": ["w1"],
        "archivedSessionIds": [],
        "pinnedSessionIds": [],
        "historyBackfillDone": true,
    }));
    t.headers.push("s1", Some("/tmp/ws-a"), 100);
    let frames_before = t.changes.payloads.lock().expect("frames").len();
    t.registry.start().expect("starts");
    assert_eq!(t.global()["historyAutoCreateDone"], true);
    assert_eq!(
        t.changes.payloads.lock().expect("frames").len(),
        frames_before,
        "no row is created and no frame is published"
    );
}

#[test]
fn reconcile_attaches_pre_listener_sessions_once() {
    // The `session/created` auto-attach listener landed after the auto-create
    // upgrade: an ordinary session created before it (the TUI/CLI path) is
    // still unaccounted even though its cwd matches an existing row. The
    // one-time reconcile attaches it; a later explicit detach stays detached.
    let t = harness();
    t.paths.directory("/tmp/ws-a");
    t.storage.set_row(
        "w1",
        json!({
            "path": "/tmp/ws-a", "title": "ws-a", "sessionIds": ["s1"],
            "createdAt": "t", "updatedAt": "t",
        }),
    );
    t.storage.set_global_raw(json!({
        "initialized": true,
        "workspaceIds": ["w1"],
        "archivedSessionIds": [],
        "pinnedSessionIds": [],
        "historyBackfillDone": true,
        "historyAutoCreateDone": true,
    }));
    t.headers.push("s1", Some("/tmp/ws-a"), 100);
    t.headers.push("s2", Some("/tmp/ws-a"), 200);
    t.registry.start().expect("reconciles");
    let baseline = t.registry.baseline().expect("baseline");
    assert_eq!(
        baseline.items[0].session_ids,
        vec!["s2".to_owned(), "s1".to_owned()],
        "the pre-listener session joins its existing row"
    );
    assert_eq!(t.global()["historyReconcileDone"], true);
    t.registry.detach_session("w1", "s2").expect("detaches");
    t.registry.start().expect("second start skips reconcile");
    let baseline = t.registry.baseline().expect("baseline");
    assert_eq!(
        baseline.items[0].session_ids,
        vec!["s1".to_owned()],
        "the explicit detach stays detached"
    );
}

#[test]
fn the_follow_produces_baseline_then_order_frames() {
    let t = harness();
    t.paths.directory("/tmp/one");
    t.paths.directory("/tmp/two");
    let (w1, _) = t.registry.create("/tmp/one").expect("w1");
    let (w2, _) = t.registry.create("/tmp/two").expect("w2");
    let baseline = t.registry.baseline().expect("baseline");
    assert_eq!(baseline.items.len(), 2);
    // The order write publishes the order frame.
    t.registry
        .insert_before(&w2.workspace_id, Some(&w1.workspace_id))
        .expect("moves");
    let frames = t.changes.payloads.lock().expect("frames").clone();
    assert!(
        frames.iter().any(|frame| frame["type"] == "order"
            && frame["workspaceIds"] == json!([w2.workspace_id, w1.workspace_id])),
        "{frames:?}"
    );
    // A remove frame rides the delete.
    let before = t.changes.payloads.lock().expect("frames").len();
    t.registry.delete(&w1.workspace_id).expect("deletes");
    let frames = t.changes.payloads.lock().expect("frames")[before..].to_vec();
    assert!(
        frames
            .iter()
            .any(|frame| frame["type"] == "remove" && frame["workspaceId"] == w1.workspace_id),
        "{frames:?}"
    );
}

#[test]
fn the_follow_poll_drains_by_watermark_cursor() {
    let t = harness();
    t.paths.directory("/tmp/one");
    t.registry.create("/tmp/one").expect("ws");
    // Drain from cursor 0: the create produced the environment introduction,
    // the upsert, and the order frame (the dsh follow order).
    let (frames, cursor) = t.registry.follow_poll(0).expect("drains");
    assert_eq!(frames.len(), 3, "{frames:?}");
    assert_eq!(frames[0]["type"], "environment");
    assert_eq!(frames[1]["type"], "upsert");
    assert_eq!(frames[2]["type"], "order");
    assert!(cursor > 0);
    // A later poll from the same cursor returns nothing (already drained).
    let (empty, same) = t.registry.follow_poll(0).expect("drains again");
    assert_eq!(empty, Vec::<serde_json::Value>::new());
    assert_eq!(same, 0);
    // A poll from the new cursor is also empty.
    let (none, _) = t.registry.follow_poll(cursor).expect("drains");
    assert_eq!(none, Vec::<serde_json::Value>::new());
    // A new write lands a fresh frame the cursor has not seen.
    t.registry
        .rename(
            &t.registry.baseline().expect("b").items[0].workspace_id,
            "beta",
        )
        .expect("renames");
    let (fresh, _) = t.registry.follow_poll(cursor).expect("drains fresh");
    assert_eq!(fresh.len(), 1);
    assert_eq!(fresh[0]["type"], "upsert");
}

#[test]
fn initialize_default_is_ineligible_with_history() {
    let t = harness();
    t.paths.directory("/tmp/doc");
    t.headers.push("s1", Some("/tmp/doc"), 100);
    let ineligible = t
        .registry
        .initialize_default(
            Some("/tmp/doc"),
            "/home/u",
            "fly-rafter",
            "default-workspace",
        )
        .expect("answers");
    assert!(ineligible.is_none());
}

#[test]
fn initialize_default_creates_the_product_leaf_with_the_first_use_identity() {
    let t = harness();
    // The override names the Documents directory; the product leaf is
    // joined under it. The path resolver maps the joined spelling back
    // to itself and the double treats every mapped path as a directory
    // after create_dir_all — the scripted fs mirrors that.
    let joined = "/tmp/docu/fly-rafter/default-workspace";
    t.paths.canonical_map(joined, joined);
    let created = t
        .registry
        .initialize_default(
            Some("/tmp/docu"),
            "/home/u",
            "fly-rafter",
            "default-workspace",
        )
        .expect("creates")
        .expect("eligible");
    assert_eq!(created.path, joined);
    assert_eq!(created.title, "default-workspace");
    assert_eq!(
        t.global()["defaultWorkspaceId"],
        json!(created.workspace_id)
    );
    // A second request reuses the durable identity.
    let again = t
        .registry
        .initialize_default(
            Some("/tmp/docu"),
            "/home/u",
            "fly-rafter",
            "default-workspace",
        )
        .expect("answers")
        .expect("reuses");
    assert_eq!(again.workspace_id, created.workspace_id);
}

#[test]
fn start_refuses_an_order_that_repeats_a_workspace() {
    let t = harness();
    t.storage.set_global_raw(json!({
        "initialized": true,
        "workspaceIds": ["w1", "w1"],
        "archivedSessionIds": [],
        "pinnedSessionIds": [],
    }));
    let error = t.registry.start().expect_err("repeats refuse");
    assert!(error.contains("repeats workspace 'w1'"), "{error}");
}

#[test]
fn start_refuses_an_order_missing_a_row() {
    let t = harness();
    t.storage.set_global_raw(json!({
        "initialized": true,
        "workspaceIds": ["w1"],
        "archivedSessionIds": [],
        "pinnedSessionIds": [],
    }));
    let error = t.registry.start().expect_err("missing row refuses");
    assert!(
        error.contains("registry order references missing workspace 'w1'"),
        "{error}"
    );
}

#[test]
fn start_refuses_two_workspaces_claiming_one_path() {
    let t = harness();
    let row = |path: &str| {
        json!({
            "path": path, "title": "t", "sessionIds": [],
            "createdAt": "2026-11-26T00:00:00.000Z",
            "updatedAt": "2026-11-26T00:00:00.000Z",
        })
    };
    t.storage.set_row("w1", row("/tmp/dup"));
    t.storage.set_row("w2", row("/tmp/dup"));
    t.storage.set_global_raw(json!({
        "initialized": true,
        "workspaceIds": ["w1", "w2"],
        "archivedSessionIds": [],
        "pinnedSessionIds": [],
    }));
    let error = t.registry.start().expect_err("duplicate path refuses");
    assert!(error.contains("is claimed by both workspace"), "{error}");
}

#[test]
fn environments_v3_create_set_resources_and_resolve_by_session() {
    let t = harness();
    t.paths.directory("/tmp/ws-a");
    t.paths.directory("/tmp/extra");
    let (view, _) = t.registry.create("/tmp/ws-a").expect("creates");
    assert_ne!(view.default_environment_id, "");
    assert_eq!(view.path, "/tmp/ws-a");
    let environment = t
        .registry
        .environment_get(&view.default_environment_id)
        .expect("environment get")
        .expect("environment exists");
    assert_eq!(environment.resources[0].path, "/tmp/ws-a");
    let updated = t
        .registry
        .environment_set_resources(
            &view.default_environment_id,
            vec![
                crate::domain::EnvironmentResource::directory("/tmp/ws-a"),
                crate::domain::EnvironmentResource::directory("/tmp/extra"),
            ],
        )
        .expect("set resources");
    assert_eq!(updated.resources.len(), 2);
    assert_eq!(updated.resources[1].path, "/tmp/extra");
    let unavailable = t
        .registry
        .environment_unavailable(&[
            crate::domain::EnvironmentResource::directory("/tmp/ws-a"),
            crate::domain::EnvironmentResource::directory("/tmp/missing"),
        ])
        .expect("unavailable");
    assert_eq!(unavailable.len(), 1);
    assert_eq!(unavailable[0].path, "/tmp/missing");
    let error = t
        .registry
        .environment_set_resources(
            &view.default_environment_id,
            vec![
                crate::domain::EnvironmentResource::directory("/tmp/ws-a"),
                crate::domain::EnvironmentResource::directory("/tmp/ws-a"),
            ],
        )
        .expect_err("duplicate");
    assert!(error.contains("is listed twice"), "{error}");
    let error = t
        .registry
        .environment_set_resources(
            "missing-env",
            vec![crate::domain::EnvironmentResource::directory("/tmp/ws-a")],
        )
        .expect_err("unknown environment");
    assert_eq!(error, "no environment has the id 'missing-env'");

    t.headers.push("s1", Some("/tmp/ws-a"), 100);
    let attached = t
        .registry
        .attach_session(&view.workspace_id, "s1")
        .expect("attaches");
    assert_eq!(attached.session_ids, vec!["s1".to_owned()]);
    let resolved = t
        .registry
        .resolve_by_session("s1")
        .expect("resolve")
        .expect("workspace");
    assert_eq!(resolved.workspace_id, view.workspace_id);
    assert_eq!(resolved.default_environment_id, view.default_environment_id);
}

#[test]
fn environment_changes_publish_frames_and_the_baseline_carries_environments() {
    let t = harness();
    t.paths.directory("/tmp/ws-a");
    t.paths.directory("/tmp/extra");
    let (view, _) = t.registry.create("/tmp/ws-a").expect("creates");
    // The create publishes the default environment frame before the first
    // upsert (the dsh follow introduction order).
    let frames = t.changes.payloads.lock().expect("frames").clone();
    assert_eq!(frames[0]["type"], "environment", "{frames:?}");
    assert_eq!(
        frames[0]["environment"]["environmentId"],
        json!(view.default_environment_id)
    );
    assert_eq!(frames[1]["type"], "upsert", "{frames:?}");
    let before = t.changes.payloads.lock().expect("frames").len();
    t.registry
        .environment_set_resources(
            &view.default_environment_id,
            vec![
                crate::domain::EnvironmentResource::directory("/tmp/ws-a"),
                crate::domain::EnvironmentResource::directory("/tmp/extra"),
            ],
        )
        .expect("set resources");
    // The environment put publishes the environment increment, then one
    // upsert for the Workspace naming it.
    let frames = t.changes.payloads.lock().expect("frames")[before..].to_vec();
    assert_eq!(frames[0]["type"], "environment", "{frames:?}");
    assert_eq!(
        frames[0]["environment"]["resources"]
            .as_array()
            .map(Vec::len),
        Some(2)
    );
    assert_eq!(frames[1]["type"], "upsert", "{frames:?}");
    assert_eq!(
        frames[1]["workspace"]["defaultEnvironmentId"],
        json!(view.default_environment_id)
    );
    let baseline = t.registry.baseline().expect("baseline");
    assert_eq!(baseline.environments.len(), 1);
    assert_eq!(
        baseline.environments[0].environment_id,
        view.default_environment_id
    );
    assert_eq!(baseline.environments[0].resources.len(), 2);
    // Deleting the Workspace publishes its environment removal (the id alone).
    let before = t.changes.payloads.lock().expect("frames").len();
    assert!(t.registry.delete(&view.workspace_id).expect("deletes"));
    let frames = t.changes.payloads.lock().expect("frames")[before..].to_vec();
    assert!(
        frames
            .iter()
            .any(|frame| frame["type"] == "environmentRemoved"
                && frame["environmentId"] == json!(view.default_environment_id)),
        "{frames:?}"
    );
}

#[test]
fn version_two_records_rewrite_to_environments_on_start() {
    let t = harness();
    t.paths.directory("/tmp/ws-a");
    t.storage.set_row(
        "w1",
        json!({
            "path": "/tmp/ws-a",
            "title": "ws-a",
            "sessionIds": [],
            "createdAt": "2026-11-26T00:00:00.000Z",
            "updatedAt": "2026-11-26T00:00:00.000Z",
        }),
    );
    t.storage.set_global_raw(json!({
        "initialized": true,
        "workspaceIds": ["w1"],
        "archivedSessionIds": [],
        "pinnedSessionIds": [],
        "historyBackfillDone": true,
        "historyAutoCreateDone": true,
        "historyReconcileDone": true,
    }));
    t.registry.start().expect("starts and rewrites");
    let row = t.row_of("w1").expect("row");
    assert!(row.get("path").is_none());
    let environment_id = row
        .get("defaultEnvironmentId")
        .and_then(serde_json::Value::as_str)
        .expect("defaultEnvironmentId");
    let environment = t
        .registry
        .environment_get(environment_id)
        .expect("get")
        .expect("environment");
    assert_eq!(environment.resources[0].path, "/tmp/ws-a");
    let baseline = t.registry.baseline().expect("baseline");
    assert_eq!(baseline.items[0].path, "/tmp/ws-a");
    assert_eq!(baseline.items[0].default_environment_id, environment_id);
    // The environment row is the only stored environment after the rewrite.
    assert_eq!(
        t.storage.environment_entries().expect("environments").len(),
        1
    );
}
