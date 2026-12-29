use super::*;

#[test]
fn parse_add_update_delete_and_move() {
    let patch = [
        "*** Begin Patch",
        "*** Add File: a.txt",
        "+one",
        "+two",
        "*** Update File: b.txt",
        "*** Move to: c.txt",
        "@@ anchor",
        " keep",
        "-old",
        "+new",
        "*** Delete File: d.txt",
        "*** End Patch",
    ]
    .join("\n");
    let operations = parse_patch(&patch).expect("the patch parses");
    assert_eq!(operations.len(), 3);
    assert_eq!(
        operations[0],
        PatchOperation::Add {
            path: "a.txt".into(),
            line_number: 2,
            content: "one\ntwo\n".into(),
        }
    );
    match &operations[1] {
        PatchOperation::Update {
            path,
            move_to,
            hunks,
            ..
        } => {
            assert_eq!(path, "b.txt");
            assert_eq!(move_to.as_deref(), Some("c.txt"));
            assert_eq!(hunks.len(), 1);
            assert_eq!(hunks[0].context.as_deref(), Some("anchor"));
            assert_eq!(hunks[0].old_lines, vec!["keep", "old"]);
            assert_eq!(hunks[0].new_lines, vec!["keep", "new"]);
        }
        other => panic!("expected an update, got {other:?}"),
    }
    assert_eq!(
        operations[2],
        PatchOperation::Delete {
            path: "d.txt".into(),
            line_number: 11,
        }
    );
}

#[test]
fn parse_reports_syntax_errors_with_line_numbers() {
    let error = parse_patch("nope").expect_err("missing begin marker");
    assert_eq!(error.line_number, 1);
    assert!(error.to_string().contains("Expected '*** Begin Patch'"));

    let error = parse_patch("*** Begin Patch\n*** Update File: x\n*** End Patch\n")
        .expect_err("an update requires a hunk");
    assert!(error.to_string().contains("requires at least one hunk"));

    let error = parse_patch("*** Begin Patch\n*** Add File: x\nbad\n*** End Patch\n")
        .expect_err("add bodies require + lines");
    assert!(
        error
            .to_string()
            .contains("added content must start with +")
    );
}

#[test]
fn parse_accepts_heredoc_wrapper_and_environment_rejection() {
    let wrapped = "<<EOF\n*** Begin Patch\n*** Add File: x\n+body\n*** End Patch\nEOF\n";
    let operations = parse_patch(wrapped).expect("heredoc wrapper parses");
    assert_eq!(operations.len(), 1);

    let error = parse_patch("*** Begin Patch\n*** Environment ID: abc\n*** End Patch\n")
        .expect_err("environment headers are unsupported");
    assert!(
        error
            .to_string()
            .contains("Environment ID headers are unsupported")
    );
}

#[test]
fn apply_hunks_matches_with_whitespace_and_punctuation_normalization() {
    let hunks = vec![PatchHunk {
        line_number: 2,
        context: None,
        old_lines: vec!["  hello — world  ".into()],
        new_lines: vec!["  hello - world  ".into()],
        is_end_of_file: false,
    }];
    let after = apply_hunks("alpha\n  hello - world  \nomega\n", &hunks)
        .expect("the hunk matches under punctuation normalization");
    assert_eq!(after, "alpha\n  hello - world  \nomega\n");
}

#[test]
fn apply_hunks_end_of_file_anchors_the_tail() {
    let hunks = vec![PatchHunk {
        line_number: 2,
        context: None,
        old_lines: vec!["last".into()],
        new_lines: vec!["final".into()],
        is_end_of_file: true,
    }];
    let after = apply_hunks("first\nlast\n", &hunks).expect("the tail hunk matches");
    assert_eq!(after, "first\nfinal\n");
}

#[test]
fn apply_hunks_reports_the_first_unmatched_hunk() {
    let hunks = vec![PatchHunk {
        line_number: 3,
        context: Some("missing".into()),
        old_lines: vec!["x".into()],
        new_lines: vec!["y".into()],
        is_end_of_file: false,
    }];
    let failure = apply_hunks("alpha\n", &hunks).expect_err("the anchor does not match");
    assert_eq!(failure.hunk_line_number, 3);
    assert_eq!(failure.stage, HunkFailureStage::Context);
    assert_eq!(
        failure.provider_message("/x"),
        "cannot patch \"/x\": hunk at patch line 3 (context) does not match"
    );
    assert!(
        failure
            .preflight_message("/x")
            .contains("does not match — missing")
    );
}

#[test]
fn apply_hunks_retries_without_the_trailing_empty_sentinel() {
    let hunks = vec![PatchHunk {
        line_number: 2,
        context: None,
        old_lines: vec!["alpha".into(), String::new()],
        new_lines: vec!["beta".into(), String::new()],
        is_end_of_file: false,
    }];
    let after = apply_hunks("alpha\nomega\n", &hunks).expect("the sentinel retry matches");
    assert_eq!(after, "beta\nomega\n");
}
