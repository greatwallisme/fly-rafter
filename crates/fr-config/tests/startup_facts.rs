//! Headless startup-fact scan tests (the `ctx.headlessStartup` config input).

use fr_config::{HeadlessStartupFacts, headless_startup_facts};

fn argv(words: &[&str]) -> Vec<String> {
    words.iter().map(ToString::to_string).collect()
}

#[test]
fn headless_startup_facts_scan_add_dir_values() {
    let facts = headless_startup_facts(&argv(&[
        "--permission-mode",
        "/not/a/dir",
        "--add-dir",
        "/tmp/one",
        "--add-dir=/tmp/two",
        "--session-id",
        "--add-dir",
        "--approval-policy",
        "ask",
        "--add-dir",
        "/tmp/one",
        "run",
        "the",
        "tests",
    ]));
    assert_eq!(
        facts,
        HeadlessStartupFacts {
            additional_writable_roots: Some(vec!["/tmp/one".to_owned(), "/tmp/two".to_owned()]),
        }
    );
    // The option-operand value `--add-dir` above is a session id operand,
    // not an option: the scan consumes exactly one value per value option.
}

#[test]
fn headless_startup_facts_drop_invalid_or_help_invocations() {
    for words in [
        &["--add-dir", "/tmp/ok", "--help"][..],
        &["--add-dir", "relative", "go"][..],
        &["--add-dir", "/tmp/bad\0path", "go"][..],
        &["--add-dir"][..],
        &["--add-dir", "/tmp/ok", "--unknown", "go"][..],
        &["--add-dir", "/tmp/ok", "--json=yes", "go"][..],
    ] {
        assert_eq!(
            headless_startup_facts(&argv(words)),
            HeadlessStartupFacts::default(),
            "{words:?}"
        );
    }
    // `--` ends option parsing; later `--add-dir` tokens are task words.
    assert_eq!(
        headless_startup_facts(&argv(&[
            "--add-dir",
            "/tmp/ok",
            "--",
            "--add-dir",
            "/tmp/late"
        ])),
        HeadlessStartupFacts {
            additional_writable_roots: Some(vec!["/tmp/ok".to_owned()]),
        }
    );
    // Negative-number task words are operands, not unknown options.
    assert_eq!(
        headless_startup_facts(&argv(&["--add-dir", "/tmp/ok", "-5"])),
        HeadlessStartupFacts {
            additional_writable_roots: Some(vec!["/tmp/ok".to_owned()]),
        }
    );
    // A positional task word containing `=` is not an attached flag.
    assert_eq!(
        headless_startup_facts(&argv(&["--add-dir", "/tmp/ok", "set", "FOO=bar"])),
        HeadlessStartupFacts {
            additional_writable_roots: Some(vec!["/tmp/ok".to_owned()]),
        }
    );
}
