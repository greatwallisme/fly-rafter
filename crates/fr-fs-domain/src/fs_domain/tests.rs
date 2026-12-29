use super::*;

/// One unique scratch directory per test (cleaned by the caller).
struct Scratch(std::path::PathBuf);

impl Scratch {
    fn new(tag: &str) -> Self {
        let dir = std::env::temp_dir().join(format!(
            "fr-fs-{tag}-{}-{}",
            std::process::id(),
            uuid::Uuid::new_v4().simple()
        ));
        std::fs::create_dir_all(&dir).expect("scratch dir creates");
        Self(dir)
    }

    fn path(&self, name: &str) -> String {
        self.0.join(name).to_string_lossy().into_owned()
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// The standing policy over one fixed value (the test seam).
struct FixedPolicy(Value);

impl StandingPolicy for FixedPolicy {
    fn resolve(&self, _session: Option<&str>) -> Result<Value, String> {
        Ok(self.0.clone())
    }
}

fn make(root: &str, mode: &str) -> FsDomain {
    let config = FsDomainConfig {
        cwd: root.to_owned(),
        diff_basis_max_bytes: fsio::DEFAULT_DIFF_BASIS_MAX_BYTES,
    };
    FsDomain::new(
        config,
        Box::new(FixedPolicy(json!({ "mode": mode, "workspace_root": root }))),
        Some(mode.to_owned()),
    )
}

fn target_of(domain: &FsDomain, path: &str) -> FsTarget {
    domain.resolve(path, None).expect("target resolves")
}

#[test]
fn contains_accepts_children_of_the_filesystem_root() {
    let target = |key: &str| FsTarget {
        target_key: key.to_owned(),
        display_path: key.to_owned(),
    };
    let root = target("/");
    assert!(FsDomain::contains(&root, &root));
    assert!(FsDomain::contains(&root, &target("/.agents/worktrees")));
    assert!(FsDomain::contains(&target("/repo"), &target("/repo/pool")));
    assert!(!FsDomain::contains(
        &target("/repo"),
        &target("/repo2/pool")
    ));
    assert!(!FsDomain::contains(&root, &target("relative")));
}

#[test]
fn resolve_realpaths_existing_files() {
    let scratch = Scratch::new("resolve");
    std::fs::write(scratch.path("a.txt"), "x").expect("seed");
    let domain = make(&scratch.path(""), "danger-full-access");
    let target = domain.resolve("a.txt", None).expect("resolves");
    let expected = std::fs::canonicalize(scratch.path("a.txt"))
        .expect("canonicalize")
        .to_string_lossy()
        .into_owned();
    assert_eq!(target.target_key, expected);
    assert_eq!(target.display_path, scratch.path("a.txt"));
}

#[test]
fn resolve_missing_file_uses_ancestor_suffix_key() {
    let scratch = Scratch::new("resolve-missing");
    let domain = make(&scratch.path(""), "danger-full-access");
    let target = domain
        .resolve("missing/deep/file.txt", None)
        .expect("missing path resolves");
    assert!(
        target.target_key.ends_with("missing/deep/file.txt"),
        "the key appends the missing suffix: {}",
        target.target_key
    );
}

#[test]
fn resolve_file_parent_segment_refuses() {
    let scratch = Scratch::new("resolve-notdir");
    std::fs::write(scratch.path("afile"), "x").expect("seed");
    let domain = make(&scratch.path(""), "danger-full-access");
    let error = domain
        .resolve("afile/child.txt", None)
        .expect_err("the file parent refuses");
    assert_eq!(error.code, FsErrorCode::NotFound);
    assert!(
        error
            .message
            .ends_with("a parent path segment is not a directory")
    );
}

#[test]
fn read_rejects_binary_and_invalid_utf8() {
    let scratch = Scratch::new("read-text");
    let domain = make(&scratch.path(""), "danger-full-access");
    std::fs::write(scratch.path("bin.bin"), [0_u8, 1, 2]).expect("seed binary");
    std::fs::write(scratch.path("bad.txt"), [0xff, 0xfe]).expect("seed invalid");
    let error = domain
        .read_text(&target_of(&domain, "bin.bin"))
        .expect_err("binary refuses");
    assert_eq!(error.code, FsErrorCode::NotText);
    assert!(error.message.ends_with("binary file"));
    let error = domain
        .read_text(&target_of(&domain, "bad.txt"))
        .expect_err("invalid UTF-8 refuses");
    assert_eq!(error.code, FsErrorCode::NotText);
    assert!(error.message.ends_with("invalid UTF-8 text"));
}

#[test]
fn write_creates_updates_and_guards_versions() {
    let scratch = Scratch::new("write-guards");
    let domain = make(&scratch.path(""), "danger-full-access");
    let target = target_of(&domain, "a.txt");

    let outcome = domain
        .write_text(&target, "hello\n", None, None)
        .expect("create succeeds");
    assert_eq!(outcome.operation, WriteOperation::Create);
    assert!(outcome.before.is_none());
    assert_eq!(
        std::fs::read_to_string(scratch.path("a.txt")).expect("written"),
        "hello\n"
    );

    // Guarded replace at the observed version succeeds.
    let intent = FsWriteIntent::ReplaceIfVersion {
        version: outcome.version,
    };
    let outcome = domain
        .write_text(&target, "hello\nworld\n", Some(&intent), None)
        .expect("guarded update succeeds");
    assert_eq!(outcome.operation, WriteOperation::Update);
    assert_eq!(outcome.before.as_deref(), Some("hello\n"));

    // A stale basis refuses with the two verbatim refusals.
    let stale = FsWriteIntent::ReplaceIfVersion {
        version: "bogus".into(),
    };
    let error = domain
        .write_text(&target, "x", Some(&stale), None)
        .expect_err("stale version refuses");
    assert_eq!(error.code, FsErrorCode::StaleVersion);
    assert_eq!(
        error.message,
        format!(
            "cannot write \"{}\": file changed since it was read",
            target.display_path
        )
    );

    // createIfAbsent over an existing file requires a read first.
    let error = domain
        .write_text(&target, "x", Some(&FsWriteIntent::CreateIfAbsent), None)
        .expect_err("unobserved overwrite refuses");
    assert_eq!(error.code, FsErrorCode::NotObserved);
    assert_eq!(
        error.message,
        format!(
            "cannot overwrite existing \"{}\" without reading it first",
            target.display_path
        )
    );
}

#[test]
fn write_crlf_normalizes_the_diff_basis() {
    let scratch = Scratch::new("write-crlf");
    let domain = make(&scratch.path(""), "danger-full-access");
    let target = target_of(&domain, "a.txt");
    std::fs::write(scratch.path("a.txt"), "l1\r\nl2\r\n").expect("seed");
    let observed = domain.stat(&target).expect("stat").expect("present");
    let intent = FsWriteIntent::ReplaceIfVersion {
        version: observed.version,
    };
    let outcome = domain
        .write_text(&target, "l1\r\nl2\r\nl3\r\n", Some(&intent), None)
        .expect("update succeeds");
    assert_eq!(outcome.before.as_deref(), Some("l1\nl2\n"));
    assert_eq!(outcome.after, "l1\nl2\nl3\n");
    assert_eq!(
        std::fs::read_to_string(scratch.path("a.txt")).expect("raw"),
        "l1\r\nl2\r\nl3\r\n"
    );
}

#[test]
fn edit_replaces_literals_and_reports_ambiguity() {
    let scratch = Scratch::new("edit-literals");
    let domain = make(&scratch.path(""), "danger-full-access");
    let target = target_of(&domain, "a.txt");
    std::fs::write(scratch.path("a.txt"), "aa bb aa\n").expect("seed");
    let observed = domain.stat(&target).expect("stat").expect("present");
    let version = observed.version;

    let edit = FsEditRequest {
        old_string: "bb".into(),
        new_string: "cc".into(),
        replace_all: false,
    };
    let outcome = domain
        .edit_text(&target, &edit, Some(&version), None)
        .expect("edit succeeds");
    assert_eq!(outcome.after, "aa cc aa\n");
    assert_eq!(outcome.before, "aa bb aa\n");

    let error = domain
        .edit_text(
            &target,
            &FsEditRequest {
                old_string: "aa".into(),
                new_string: "zz".into(),
                replace_all: false,
            },
            None,
            None,
        )
        .expect_err("ambiguous match refuses");
    assert_eq!(error.code, FsErrorCode::AmbiguousEdit);
    assert_eq!(
        error.message,
        format!(
            "old_string matched 2 times in \"{}\"; provide a more specific old_string \
             or set replace_all to true",
            target.display_path
        )
    );

    let error = domain
        .edit_text(
            &target,
            &FsEditRequest {
                old_string: "nope".into(),
                new_string: "zz".into(),
                replace_all: false,
            },
            None,
            None,
        )
        .expect_err("missing match refuses");
    assert_eq!(error.code, FsErrorCode::EditNotFound);
    assert_eq!(
        error.message,
        format!("old_string was not found in \"{}\"", target.display_path)
    );
}

#[test]
fn edit_missing_file_reports_stale() {
    let scratch = Scratch::new("edit-missing");
    let domain = make(&scratch.path(""), "danger-full-access");
    let target = target_of(&domain, "gone.txt");
    let error = domain
        .edit_text(
            &target,
            &FsEditRequest {
                old_string: "a".into(),
                new_string: "b".into(),
                replace_all: false,
            },
            None,
            None,
        )
        .expect_err("missing file refuses");
    assert_eq!(error.code, FsErrorCode::StaleVersion);
    assert_eq!(
        error.message,
        format!(
            "cannot edit \"{}\": file changed since it was read",
            target.display_path
        )
    );
}

#[test]
fn edit_restores_crlf_write_back() {
    let scratch = Scratch::new("edit-crlf");
    let domain = make(&scratch.path(""), "danger-full-access");
    let target = target_of(&domain, "a.txt");
    std::fs::write(scratch.path("a.txt"), "l1\r\nl2\r\n").expect("seed");
    let edit = FsEditRequest {
        old_string: "l2".into(),
        new_string: "L2".into(),
        replace_all: false,
    };
    domain
        .edit_text(&target, &edit, None, None)
        .expect("edit succeeds");
    assert_eq!(
        std::fs::read_to_string(scratch.path("a.txt")).expect("raw"),
        "l1\r\nL2\r\n"
    );
}

#[test]
fn fence_denies_read_only_and_out_of_workspace_writes() {
    let scratch = Scratch::new("fence");
    let domain = make(&scratch.path(""), "read-only");
    let target = target_of(&domain, "a.txt");
    let error = domain
        .write_text(&target, "x", None, None)
        .expect_err("read-only refuses");
    assert_eq!(error.code, FsErrorCode::SandboxDenied);
    assert_eq!(
        error.message,
        format!(
            "cannot write \"{}\": file access denied under read-only mode",
            target.display_path
        )
    );

    // Outside every writable root under workspace-write (the
    // platform temp area IS a writable root, so the outside probe
    // targets a spelling beneath no root at all).
    let writer = make(&scratch.path(""), "workspace-write");
    let outside_target = writer
        .resolve("/outside-fr-fs-fence/b.txt", None)
        .expect("resolves");
    let error = writer
        .write_text(&outside_target, "x", None, None)
        .expect_err("outside root refuses");
    assert_eq!(error.code, FsErrorCode::SandboxDenied);
    assert!(
        error
            .message
            .ends_with("file access denied under workspace-write mode")
    );

    // danger-full-access passes the caller's target unfenced.
    let free = make(&scratch.path(""), "danger-full-access");
    let t = target_of(&free, "a.txt");
    free.write_text(&t, "x", None, None)
        .expect("unfenced write succeeds");
}

#[test]
fn fence_allows_tmp_under_workspace_write() {
    let scratch = Scratch::new("fence-tmp");
    let domain = make(&scratch.path(""), "workspace-write");
    let temp_file =
        std::env::temp_dir().join(format!("fr-fs-fence-{}.txt", uuid::Uuid::new_v4().simple()));
    let temp_path = temp_file.to_string_lossy().into_owned();
    let target = domain.resolve(&temp_path, None).expect("resolves");
    domain
        .write_text(&target, "x", None, None)
        .expect("the platform temp area stays writable");
    let _ = std::fs::remove_file(&temp_path);
}

#[test]
fn list_dir_sorts_names_and_reports_kinds() {
    let scratch = Scratch::new("list");
    std::fs::write(scratch.path("b.txt"), "x").expect("seed");
    std::fs::create_dir(scratch.path("a-dir")).expect("seed");
    let domain = make(&scratch.path(""), "danger-full-access");
    let entries = domain.list_dir(&target_of(&domain, ".")).expect("lists");
    let names: Vec<&str> = entries.iter().map(|entry| entry.name.as_str()).collect();
    assert_eq!(names, ["a-dir", "b.txt"]);
    assert_eq!(entries[0].kind, FsKind::Directory);
    assert_eq!(entries[1].kind, FsKind::File);
    assert_eq!(entries[1].size, Some(1));
}

#[test]
fn serve_face_round_trips_the_wire_shapes() {
    use fr_wire::services::fs as face;
    let scratch = Scratch::new("serve");
    let domain = make(&scratch.path(""), "danger-full-access");

    let describe = domain
        .serve("fr-tools-builtin", face::METHOD_DESCRIBE, b"{}")
        .expect("describe");
    let describe: Value = serde_json::from_slice(&describe).expect("json");
    assert_eq!(describe["service"], "fs");

    let host_path_payload = serde_json::to_vec(&json!({
        "hostPath": "/host/some/note.txt",
    }))
    .expect("encode");
    let mapped = domain
        .serve(
            "fr-tools-builtin",
            face::METHOD_PROCESS_PATH_FROM_HOST_PATH,
            &host_path_payload,
        )
        .expect("maps");
    let mapped: Value = serde_json::from_slice(&mapped).expect("json");
    assert_eq!(
        mapped["path"], "/host/some/note.txt",
        "the camelCase wire key (the dsh processPathFromHostPath payload; \
         every consumer sends hostPath) resolves absolute spellings"
    );

    let payload = serde_json::to_vec(&json!({ "path": "a.txt" })).expect("encode");
    let resolved = domain
        .serve("fr-tools-builtin", face::METHOD_RESOLVE, &payload)
        .expect("resolve");
    let resolved: Value = serde_json::from_slice(&resolved).expect("json");
    let target = resolved["target"].clone();

    let write_payload = serde_json::to_vec(&json!({
        "target": target,
        "content": "hello\n",
    }))
    .expect("encode");
    let written = domain
        .serve("fr-tools-builtin", face::METHOD_WRITE_TEXT, &write_payload)
        .expect("write");
    let written: Value = serde_json::from_slice(&written).expect("json");
    assert_eq!(written["outcome"]["operation"], "create");

    let read_payload = serde_json::to_vec(&json!({ "target": target })).expect("encode");
    let read = domain
        .serve("fr-tools-builtin", face::METHOD_READ_TEXT, &read_payload)
        .expect("read");
    let read: Value = serde_json::from_slice(&read).expect("json");
    assert_eq!(read["text"], "hello\n");

    // A domain refusal rides the body-error shape on a successful
    // wire reply.
    let stale = serde_json::to_vec(&json!({
        "target": target,
        "content": "next\n",
        "expected": { "kind": "replace-if-version", "version": "bogus" },
    }))
    .expect("encode");
    let refused = domain
        .serve("fr-tools-builtin", face::METHOD_WRITE_TEXT, &stale)
        .expect("the refusal still succeeds on the wire");
    let refused: Value = serde_json::from_slice(&refused).expect("json");
    assert_eq!(refused["error"]["code"], "FS_STALE_VERSION");
    assert_eq!(refused["error"]["name"], "FsError");

    // An unknown method fails the wire call itself.
    let _ = domain
        .serve("fr-tools-builtin", 9_999, b"{}")
        .expect_err("an unknown method fails the wire call");
}

fn replace_hunk(old: &str, new: &str) -> PatchHunk {
    PatchHunk {
        line_number: 2,
        context: None,
        old_lines: vec![old.to_owned()],
        new_lines: vec![new.to_owned()],
        is_end_of_file: false,
    }
}

#[test]
fn patch_text_applies_hunks_behind_the_version_guard() {
    let scratch = Scratch::new("patch");
    let domain = make(&scratch.path(""), "danger-full-access");
    let target = target_of(&domain, "a.txt");
    std::fs::write(scratch.path("a.txt"), "alpha\nbeta\n").expect("seed");
    let version = domain
        .stat(&target)
        .expect("stat")
        .expect("present")
        .version;

    let hunks = vec![replace_hunk("beta", "gamma")];
    let outcome = domain
        .patch_text(&target, &hunks, Some(&version), None)
        .expect("patch succeeds");
    assert_eq!(outcome.before, "alpha\nbeta\n");
    assert_eq!(outcome.after, "alpha\ngamma\n");
    assert_eq!(
        std::fs::read_to_string(scratch.path("a.txt")).expect("read"),
        "alpha\ngamma\n"
    );

    let error = domain
        .patch_text(&target, &[replace_hunk("missing", "x")], None, None)
        .expect_err("an unmatched hunk refuses");
    assert_eq!(error.code, FsErrorCode::PatchMismatch);
    assert_eq!(
        error.message,
        format!(
            "cannot patch \"{}\": hunk at patch line 2 (oldLines) does not match",
            target.display_path
        )
    );

    let error = domain
        .patch_text(&target, &hunks, Some("stale"), None)
        .expect_err("a stale version refuses");
    assert_eq!(error.code, FsErrorCode::StaleVersion);
}

#[test]
fn delete_file_removes_a_guarded_file_and_reports_the_basis() {
    let scratch = Scratch::new("delete");
    let domain = make(&scratch.path(""), "danger-full-access");
    let target = target_of(&domain, "a.txt");
    std::fs::write(scratch.path("a.txt"), "gone\n").expect("seed");
    let version = domain
        .stat(&target)
        .expect("stat")
        .expect("present")
        .version;

    let error = domain
        .delete_file(&target, Some("stale"), None)
        .expect_err("a stale version refuses");
    assert_eq!(error.code, FsErrorCode::StaleVersion);

    let outcome = domain
        .delete_file(&target, Some(&version), None)
        .expect("delete succeeds");
    assert_eq!(outcome.before.as_deref(), Some("gone\n"));
    assert!(!std::path::Path::new(&scratch.path("a.txt")).exists());

    let error = domain
        .delete_file(&target, None, None)
        .expect_err("a missing target reports stale");
    assert_eq!(error.code, FsErrorCode::StaleVersion);
}

#[test]
fn move_file_publishes_patched_destination_and_removes_the_source() {
    let scratch = Scratch::new("move");
    let domain = make(&scratch.path(""), "danger-full-access");
    let source = target_of(&domain, "a.txt");
    let destination = target_of(&domain, "b.txt");
    std::fs::write(scratch.path("a.txt"), "one\ntwo\n").expect("seed");
    let source_version = domain
        .stat(&source)
        .expect("stat")
        .expect("present")
        .version;

    let error = domain
        .move_file(&source, &source, &FsMoveOptions::default(), None)
        .expect_err("a self move refuses");
    assert_eq!(error.code, FsErrorCode::SameTarget);

    std::fs::write(scratch.path("b.txt"), "existing\n").expect("seed destination");
    let error = domain
        .move_file(
            &source,
            &destination,
            &FsMoveOptions {
                hunks: None,
                expected_source: None,
                expected_destination: Some(FsWriteIntent::CreateIfAbsent),
            },
            None,
        )
        .expect_err("a guarded create refuses an existing destination");
    assert_eq!(error.code, FsErrorCode::NotObserved);

    let options = FsMoveOptions {
        hunks: Some(vec![replace_hunk("two", "three")]),
        expected_source: Some(source_version),
        expected_destination: None,
    };
    let outcome = domain
        .move_file(&source, &destination, &options, None)
        .expect("move succeeds");
    assert!(outcome.source_deleted);
    assert!(outcome.source_failure.is_none());
    assert_eq!(outcome.source_before.as_deref(), Some("one\ntwo\n"));
    assert_eq!(outcome.destination.operation, WriteOperation::Update);
    assert_eq!(outcome.destination.after, "one\nthree\n");
    assert_eq!(
        std::fs::read_to_string(scratch.path("b.txt")).expect("read"),
        "one\nthree\n"
    );
    assert!(!std::path::Path::new(&scratch.path("a.txt")).exists());
}
