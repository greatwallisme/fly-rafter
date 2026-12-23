use super::CompletionHints;
use super::CompletionReply;
use super::HostLink;
use super::LOCAL_COMMANDS;
use super::UiCore;
use super::collect_project_paths;
use super::command_completion_items;
use super::command_completion_items_with_hints;
use super::completion_hints;
use super::decorate_command_descriptions;
use super::file_completion_items;
use super::local_command_row;
use super::path_completion_items;
use super::test_support::*;
use crate::details::CommandDisposition;
use crate::details::settle_command_line;
use crate::model::CompletionKind;
use crate::model::CompletionQuery;
use crate::model::Model;
use serde_json::json;

#[test]
fn a_stale_completion_result_is_dropped_and_a_live_one_installs() {
    let mut core = UiCore::new("s1", "/work", None, None);
    let query = |text: &str| CompletionQuery {
        kind: CompletionKind::Command,
        query: text.to_owned(),
        start: 0,
        end: text.len() + 1,
    };
    core.model.input = "/co".to_owned();
    core.model.caret = core.model.input.len();
    core.model.completion_query = Some(query("co"));
    // A result for a query the operator has already left behind is
    // dropped, so a slow universe never splices stale rows.
    core.apply_completion_reply(
        CompletionReply {
            query: query("old"),
            items: vec![crate::complete::CompletionItem {
                label: "/old".to_owned(),
                description: String::new(),
            }],
            diagnostic: None,
        },
        1_000,
    );
    assert!(core.model.completion.is_none(), "a stale reply is dropped");
    // The live query's answer installs.
    core.apply_completion_reply(
        CompletionReply {
            query: query("co"),
            items: vec![
                crate::complete::CompletionItem {
                    label: "/compact".to_owned(),
                    description: "Compact".to_owned(),
                },
                crate::complete::CompletionItem {
                    label: "/config".to_owned(),
                    description: "Config".to_owned(),
                },
            ],
            diagnostic: None,
        },
        1_000,
    );
    let menu = core
        .model
        .completion
        .as_ref()
        .expect("live answer installs");
    assert_eq!(menu.items.len(), 2);
}

#[test]
fn git_branch_refreshes_when_head_changes_and_follows_worktree_gitdir() {
    let root = std::env::temp_dir().join(format!("fr-tui-git-{}", uuid::Uuid::new_v4().simple()));
    let _root_guard = TempRoot(root.clone());
    let repo = root.join("repo");
    let worktree = root.join("worktree");
    std::fs::create_dir_all(repo.join(".git")).expect("repo .git");
    std::fs::create_dir_all(&worktree).expect("worktree dir");
    std::fs::write(repo.join(".git/HEAD"), "ref: refs/heads/master\n").expect("HEAD master");
    std::fs::write(worktree.join(".git"), "gitdir: ../repo/.git\n").expect("worktree gitdir file");
    let cwd = worktree.to_string_lossy().into_owned();
    let mut core = UiCore::new("s1", &cwd, None, None);
    assert_eq!(super::read_git_branch(&cwd).as_deref(), Some("master"));
    core.model.git_branch = Some("stale".to_owned());
    assert!(core.tick(1_000), "the 500 ms tick refreshes the branch");
    assert_eq!(core.model.git_branch.as_deref(), Some("master"));
    assert!(!core.tick(1_100), "the cadence does not poll every tick");
    std::fs::write(repo.join(".git/HEAD"), "ref: refs/heads/develop\n").expect("HEAD develop");
    assert!(core.tick(1_600));
    assert_eq!(core.model.git_branch.as_deref(), Some("develop"));
    std::fs::write(repo.join(".git/HEAD"), "deadbeef\n").expect("detached HEAD");
    assert!(core.tick(2_200));
    assert_eq!(core.model.git_branch, None);
}

#[test]
fn completion_file_walk_is_bounded_and_skips_build_output() {
    let root = std::env::temp_dir().join(format!("fr-tui-completion-{}", uuid::Uuid::new_v4()));
    std::fs::create_dir_all(root.join("src")).expect("src dir");
    std::fs::create_dir_all(root.join("target")).expect("target dir");
    std::fs::create_dir_all(root.join(".git")).expect("git dir");
    std::fs::write(root.join("src/main.rs"), "fn main() {}").expect("src file");
    std::fs::write(root.join("README.md"), "# readme").expect("readme");
    std::fs::write(root.join("target/skip.rs"), "skip").expect("target file");
    std::fs::write(root.join(".git/skip"), "skip").expect("git file");

    let paths = collect_project_paths(&root);
    assert!(paths.contains(&"src/main.rs".to_owned()));
    assert!(paths.contains(&"README.md".to_owned()));
    assert!(paths.contains(&"src/".to_owned()));
    assert!(!paths.iter().any(|path| path.starts_with("target/")));
    assert!(!paths.iter().any(|path| path.starts_with(".git/")));
    std::fs::remove_dir_all(&root).expect("cleanup");
}

#[test]
fn a_directory_query_lists_its_direct_children() {
    // The reported `@doc/` defect shape: the directory-level route reads
    // the LIVE directory, so its files surface no matter how the
    // whole-tree index is budgeted.
    let root = std::env::temp_dir().join(format!("fr-tui-at-dir-{}", uuid::Uuid::new_v4()));
    let _root_guard = TempRoot(root.clone());
    std::fs::create_dir_all(root.join("doc/deep/nested")).expect("nested dir");
    std::fs::write(root.join("doc/prd.md"), "prd").expect("doc file");
    std::fs::write(root.join("doc/binding-audit.md"), "audit").expect("second doc file");
    std::fs::write(root.join("doc/deep/nested/inner.rs"), "x").expect("deep file");
    std::fs::write(root.join("doc/.hidden.md"), "h").expect("hidden file");

    let items = file_completion_items(&root, "doc/");
    let labels: Vec<&str> = items.iter().map(|item| item.label.as_str()).collect();
    assert!(labels.contains(&"doc/prd.md"), "{labels:?}");
    assert!(labels.contains(&"doc/binding-audit.md"), "{labels:?}");
    assert!(labels.contains(&"doc/deep/"), "{labels:?}");
    assert!(
        !labels.contains(&"doc/.hidden.md"),
        "a hidden child stays behind a dotless fragment: {labels:?}"
    );
    assert!(
        labels.iter().all(|label| label.starts_with("doc/")),
        "only direct children, never deeper rows: {labels:?}"
    );
    // The no-slash form decides the ROUTE split: `doc` rides the bare
    // BFS index, ranks the directory ahead of its file (the dsh tie
    // chain), and never lists deeper rows.
    let bare = file_completion_items(&root, "doc");
    let bare_labels: Vec<&str> = bare.iter().map(|item| item.label.as_str()).collect();
    assert_eq!(bare_labels.first(), Some(&"doc/"), "{bare_labels:?}");
    assert!(
        bare_labels.contains(&"doc/prd.md"),
        "the bare route still reaches the file: {bare_labels:?}"
    );
    assert!(
        bare_labels.last() == Some(&"doc/deep/nested/inner.rs"),
        "the deep row ranks LAST (deeper = longer = weaker tie chain): {bare_labels:?}"
    );
    // The hidden opt-in: a fragment starting with a dot sees dotfiles.
    let hidden_items = file_completion_items(&root, "doc/.h");
    assert!(
        hidden_items
            .iter()
            .any(|item| item.label == "doc/.hidden.md"),
        "{:?}",
        hidden_items
            .iter()
            .map(|item| &item.label)
            .collect::<Vec<_>>()
    );
    std::fs::remove_dir_all(&root).expect("cleanup");
}

#[test]
fn deep_files_survive_the_candidate_universe_budget() {
    // The second half of the reported defect: a bare-word query ranks
    // the BFS index, where a shallow directory flood must not starve
    // deep files, and build/VCS names are never traversed.
    let root = std::env::temp_dir().join(format!("fr-tui-at-deep-{}", uuid::Uuid::new_v4()));
    let _root_guard = TempRoot(root.clone());
    let deep = root.join("a/b/c/d/e/f");
    std::fs::create_dir_all(&deep).expect("deep tree");
    std::fs::create_dir_all(root.join("target")).expect("build dir");
    std::fs::write(deep.join("needle.rs"), "n").expect("deep file");
    std::fs::write(root.join("target/needle.rs"), "t").expect("excluded twin");
    let items = file_completion_items(&root, "needle");
    assert_eq!(
        items
            .iter()
            .map(|item| item.label.as_str())
            .collect::<Vec<_>>(),
        vec!["a/b/c/d/e/f/needle.rs"],
        "the deep file ranks through the bare-word route"
    );
    std::fs::remove_dir_all(&root).expect("cleanup");
}

#[test]
fn a_directory_query_never_escapes_the_root() {
    let root = std::env::temp_dir().join(format!("fr-tui-at-esc-{}", uuid::Uuid::new_v4()));
    let _root_guard = TempRoot(root.clone());
    std::fs::create_dir_all(root.join("doc")).expect("doc dir");
    std::fs::write(root.join("doc/inside.md"), "i").expect("inside file");
    std::fs::write(std::env::temp_dir().join("fr-tui-escape-canary"), "outside")
        .expect("outside file");
    let items = file_completion_items(&root, "../");
    assert!(
        items.is_empty(),
        "a parent escape lists nothing: {:?}",
        items.iter().map(|item| &item.label).collect::<Vec<_>>()
    );
    let inside = file_completion_items(&root, "doc/");
    assert!(inside.iter().any(|item| item.label == "doc/inside.md"));
    std::fs::remove_dir_all(&root).expect("cleanup");
    let _ = std::fs::remove_file(std::env::temp_dir().join("fr-tui-escape-canary"));
}

#[test]
fn command_completion_descriptions_carry_live_values() {
    let mut model = Model::new("s", "/work");
    model.provider = Some("deepseek-official".to_owned());
    model.model = Some("deepseek-pro".to_owned());
    model.reasoning_effort = Some("max".to_owned());
    model.show_reasoning = false;
    model.agent_preset = Some("minimal".to_owned());
    model.preset = "read-only".to_owned();
    let hints = completion_hints(&model);
    let mut items = vec![
        crate::complete::CompletionItem {
            label: "/model".to_owned(),
            description: "Pick or switch the model route".to_owned(),
        },
        crate::complete::CompletionItem {
            label: "/details".to_owned(),
            description: "Select tool-card visibility and reasoning display".to_owned(),
        },
        crate::complete::CompletionItem {
            label: "/preset".to_owned(),
            description: "Pick the Agent preset for this session".to_owned(),
        },
        crate::complete::CompletionItem {
            label: "/permission".to_owned(),
            description: String::new(),
        },
        crate::complete::CompletionItem {
            label: "/compact".to_owned(),
            description: "Compact history".to_owned(),
        },
    ];
    decorate_command_descriptions(&mut items, &hints);
    assert_eq!(
        items[0].description,
        "Pick or switch the model route — deepseek-official/deepseek-pro (max)"
    );
    assert_eq!(
        items[1].description,
        "Select tool-card visibility and reasoning display — reasoning off"
    );
    assert_eq!(
        items[2].description,
        "Pick the Agent preset for this session — minimal"
    );
    assert_eq!(items[3].description, "— read-only");
    assert_eq!(
        items[4].description, "Compact history",
        "unrelated commands keep their description"
    );
}

#[test]
fn file_completion_honors_gitignore_and_exposes_the_path_column() {
    let root = std::env::temp_dir().join(format!("fr-tui-ignore-{}", uuid::Uuid::new_v4()));
    std::fs::create_dir_all(&root).expect("temp root");
    std::fs::write(root.join(".gitignore"), "ignored.txt\n").expect("gitignore");
    std::fs::write(root.join("keep.txt"), "k").expect("keep");
    std::fs::write(root.join("ignored.txt"), "i").expect("ignored");
    let git_ok = std::process::Command::new("git")
        .arg("init")
        .arg("-q")
        .arg(&root)
        .status()
        .is_ok_and(|status| status.success());
    let items = file_completion_items(&root, "keep");
    let item = items
        .iter()
        .find(|item| item.label == "keep.txt")
        .expect("visible file is offered");
    assert_eq!(
        item.description, item.label,
        "path rows carry the full path as the description column"
    );
    if git_ok {
        let ignored = file_completion_items(&root, "ignored");
        assert!(
            ignored.iter().all(|item| item.label != "ignored.txt"),
            "a gitignored file is excluded: {:?}",
            ignored.iter().map(|item| &item.label).collect::<Vec<_>>()
        );
    }
    std::fs::remove_dir_all(&root).expect("cleanup");
}

#[test]
fn details_ranks_in_the_slash_completion() {
    let row = local_command_row(
        "details",
        "Select tool-card visibility and reasoning display",
        "det",
    )
    .expect("the local row ranks");
    assert_eq!(row.1, "/details");
    assert_eq!(row.2, "Select tool-card visibility and reasoning display");
    // An unrelated query hides the entry (the same fuzzy gate as the
    // service rows).
    assert!(
        local_command_row(
            "details",
            "Select tool-card visibility and reasoning display",
            "compact",
        )
        .is_none()
    );
}

/// The `/` menu lists user-invocable skills next to the commands, and the
/// same fuzzy gate ranks them — so `/ru` finds `rust-guidelines` instead
/// of requiring the full name.
#[test]
fn skills_rank_in_the_slash_completion_through_the_fuzzy_gate() {
    let link = FakeLink::default();
    let host = HostLink::new(host_exports(&link));
    let script_catalog = || {
        link.script(
            fr_wire::services::commands::SERVICE_NAME,
            fr_wire::services::commands::METHOD_LIST,
            json!({"commands": [
                {"name": "compact", "description": "Compact older conversation history"},
            ]}),
        );
        link.script(
            fr_wire::services::skills::SERVICE_NAME,
            fr_wire::services::skills::METHOD_LIST,
            json!({"skills": [
                {"name": "rust-guidelines", "description": "Rust discipline", "whenToUse": null},
                {"name": "rust-concurrency", "description": "Concurrency", "whenToUse": null},
                {"name": "demo", "description": "demo skill", "whenToUse": null},
            ]}),
        );
    };

    script_catalog();
    let (items, diagnostic) = command_completion_items(&host, "s1", "");
    assert!(diagnostic.is_none(), "a healthy catalog reports nothing");
    let labels: Vec<&str> = items.iter().map(|item| item.label.as_str()).collect();
    assert!(labels.contains(&"/rust-guidelines"), "{labels:?}");
    assert!(labels.contains(&"/demo"), "{labels:?}");
    assert!(labels.contains(&"/compact"), "{labels:?}");

    // A partial query must still surface the skill: this is the face the
    // operator actually types.
    script_catalog();
    let (items, _) = command_completion_items(&host, "s1", "ru");
    let labels: Vec<&str> = items.iter().map(|item| item.label.as_str()).collect();
    assert!(labels.contains(&"/rust-guidelines"), "{labels:?}");
    assert!(labels.contains(&"/rust-concurrency"), "{labels:?}");
    assert!(!labels.contains(&"/demo"), "fuzzy gate filters: {labels:?}");
}

/// The slash menu follows the active Agent preset's declared features:
/// the minimal preset does not advertise commands whose preset rows it
/// omits, while the standard preset keeps them.
#[test]
#[expect(
    clippy::too_many_lines,
    reason = "one fixture scripts both preset compositions end to end"
)]
fn the_slash_menu_follows_the_active_preset_composition() {
    let link = FakeLink::default();
    let host = HostLink::new(host_exports(&link));
    link.script(
        fr_wire::services::commands::SERVICE_NAME,
        fr_wire::services::commands::METHOD_LIST,
        json!({"commands": [
            {"name": "goal", "description": "Goal"},
            {"name": "plan", "description": "Plan"},
            {"name": "compact", "description": "Compact"},
            {"name": "feedback", "description": "Feedback"},
            {"name": "permission", "description": "Permission"},
        ]}),
    );
    link.script(
        fr_wire::services::skills::SERVICE_NAME,
        fr_wire::services::skills::METHOD_LIST,
        json!({"skills": [
            {"name": "rust-guidelines", "description": "Rust discipline", "whenToUse": null},
        ]}),
    );
    link.script(
        fr_wire::services::plugin_inventory::SERVICE_NAME,
        fr_wire::services::plugin_inventory::METHOD_LIST,
        json!({"entries": []}),
    );
    link.script(
        fr_wire::services::agent_presets::SERVICE_NAME,
        fr_wire::services::agent_presets::METHOD_COMPOSITIONS,
        json!({"agentPresets": [{"id": "minimal", "rows": [
            {"entryId": "tool-fs", "moduleName": "fr-tools", "enabled": true},
            {"entryId": "command-compact", "moduleName": "fr-commands", "enabled": true},
            {"entryId": "pty", "moduleName": "fr-shell", "enabled": true},
        ]}]}),
    );
    let minimal = CompletionHints {
        agent_preset: Some("minimal".to_owned()),
        ..CompletionHints::default()
    };
    let (items, _) = command_completion_items_with_hints(&host, "s1", "", &minimal);
    let labels: Vec<&str> = items.iter().map(|item| item.label.as_str()).collect();
    for hidden in [
        "/goal",
        "/plan",
        "/jobs",
        "/schedule",
        "/workflows",
        "/rust-guidelines",
    ] {
        assert!(
            !labels.contains(&hidden),
            "{hidden} must be hidden: {labels:?}"
        );
    }
    for shown in [
        "/compact",
        "/feedback",
        "/permission",
        "/terminal",
        "/details",
        "/model",
        "/preset",
    ] {
        assert!(labels.contains(&shown), "{shown} must stay: {labels:?}");
    }

    link.script(
        fr_wire::services::commands::SERVICE_NAME,
        fr_wire::services::commands::METHOD_LIST,
        json!({"commands": [
            {"name": "goal", "description": "Goal"},
            {"name": "plan", "description": "Plan"},
            {"name": "compact", "description": "Compact"},
            {"name": "feedback", "description": "Feedback"},
            {"name": "permission", "description": "Permission"},
        ]}),
    );
    link.script(
        fr_wire::services::skills::SERVICE_NAME,
        fr_wire::services::skills::METHOD_LIST,
        json!({"skills": [
            {"name": "rust-guidelines", "description": "Rust discipline", "whenToUse": null},
        ]}),
    );
    link.script(
        fr_wire::services::agent_presets::SERVICE_NAME,
        fr_wire::services::agent_presets::METHOD_COMPOSITIONS,
        json!({"agentPresets": [{"id": "standard", "rows": [
            {"entryId": "tool-fs", "moduleName": "fr-tools", "enabled": true},
            {"entryId": "command-compact", "moduleName": "fr-commands", "enabled": true},
            {"entryId": "command-goal", "moduleName": "fr-tools-builtin", "enabled": true},
            {"entryId": "plan-mode", "moduleName": "fr-ptc", "enabled": true},
            {"entryId": "tool-jobs", "moduleName": "fr-tools-builtin", "enabled": true},
            {"entryId": "tool-schedule", "moduleName": "fr-tools-builtin", "enabled": true},
            {"entryId": "tool-skill", "moduleName": "fr-tools-builtin", "enabled": true},
            {"entryId": "workflow-ptc", "moduleName": "fr-workflow-ptc", "enabled": true},
            {"entryId": "tool-bash", "moduleName": "fr-shell", "enabled": true},
        ]}]}),
    );
    let standard = CompletionHints {
        agent_preset: Some("standard".to_owned()),
        ..CompletionHints::default()
    };
    let (items, _) = command_completion_items_with_hints(&host, "s1", "", &standard);
    let labels: Vec<&str> = items.iter().map(|item| item.label.as_str()).collect();
    for shown in [
        "/goal",
        "/plan",
        "/compact",
        "/jobs",
        "/schedule",
        "/workflows",
        "/rust-guidelines",
    ] {
        assert!(labels.contains(&shown), "{shown} must show: {labels:?}");
    }
}

/// A boot-snapshotted disabled-module set filters the menu without
/// re-reading the on-disk patch view on every completion.
#[test]
fn supplied_disabled_modules_hide_commands_without_relisting_inventory() {
    let link = FakeLink::default();
    let host = HostLink::new(host_exports(&link));
    link.script(
        fr_wire::services::agent_presets::SERVICE_NAME,
        fr_wire::services::agent_presets::METHOD_COMPOSITIONS,
        json!({"agentPresets": [{"id": "standard", "rows": [
            {"entryId": "workflow-ptc", "moduleName": "fr-workflow-ptc", "enabled": true},
            {"entryId": "tool-workflow", "moduleName": "fr-tool-workflow", "enabled": true},
        ]}]}),
    );
    let hints = CompletionHints {
        agent_preset: Some("standard".to_owned()),
        disabled_modules: Some(std::sync::Arc::new(std::collections::BTreeSet::from([
            "fr-workflow-ptc".to_owned(),
        ]))),
        ..CompletionHints::default()
    };
    let (items, _) = command_completion_items_with_hints(&host, "s1", "workflows", &hints);
    let labels: Vec<&str> = items.iter().map(|item| item.label.as_str()).collect();
    assert!(!labels.contains(&"/workflows"), "{labels:?}");
    let calls = link.calls();
    assert!(
        !calls.iter().any(|(service, _, _)| {
            service == fr_wire::services::plugin_inventory::SERVICE_NAME
        }),
        "the snapshotted module set must bypass pluginInventory: {calls:?}"
    );
}

/// A refusing skills selector is reported instead of silently shrinking
/// the menu: the same wire break that hid every skill had no diagnostic.
#[test]
fn a_refused_skill_catalog_is_reported_not_swallowed() {
    let link = FakeLink::default();
    let host = HostLink::new(host_exports(&link));
    link.script(
        fr_wire::services::commands::SERVICE_NAME,
        fr_wire::services::commands::METHOD_LIST,
        json!({"commands": [{"name": "compact", "description": "Compact"}]}),
    );
    link.failures.lock().expect("failures").push((
        fr_wire::services::skills::SERVICE_NAME.to_owned(),
        fr_wire::services::skills::METHOD_LIST,
    ));

    let (items, diagnostic) = command_completion_items(&host, "s1", "");
    let diagnostic = diagnostic.expect("the refusal is reported");
    assert!(diagnostic.contains("skill catalog"), "{diagnostic}");
    // The command rows survive the skills refusal: one broken selector
    // must not empty the whole menu.
    let labels: Vec<&str> = items.iter().map(|item| item.label.as_str()).collect();
    assert!(labels.contains(&"/compact"), "{labels:?}");
}

#[test]
fn the_local_command_table_covers_clear_and_exit() {
    // The menu must advertise every local command, or an operator cannot
    // discover it; the settle face is the authority on what is local, so
    // each table row must be consumed by it.
    for (name, description) in LOCAL_COMMANDS {
        // `/attach` needs its path argument; every other advertised
        // command settles a bare invocation locally.
        let line = if *name == "attach" {
            "/attach /tmp/example".to_owned()
        } else {
            format!("/{name}")
        };
        let mut model = Model::new("s", "/tmp");
        let mut forwarded = 0;
        let (disposition, _) = settle_command_line(&mut model, &line, |_| forwarded += 1);
        assert_eq!(
            disposition,
            CommandDisposition::Consumed,
            "/{name} is advertised but not local"
        );
        assert_eq!(forwarded, 0, "/{name} must not reach the commands service");
        assert_ne!(*description, "");
    }
}

#[test]
fn tree_is_advertised_in_the_slash_menu() {
    let (_, description) = LOCAL_COMMANDS
        .iter()
        .find(|(name, _)| *name == "tree")
        .expect("tree is a local command");
    assert!(
        description.contains("lineage tree"),
        "tree description names the tree view: {description}"
    );
    let row = local_command_row("tree", description, "tr").expect("tree ranks for /tr");
    assert_eq!(row.1, "/tree");
    assert_eq!(row.2, *description);
}

#[test]
fn clear_and_exit_appear_in_the_slash_menu() {
    for query in ["cl", "cle", "ex", "exi"] {
        assert!(
            LOCAL_COMMANDS
                .iter()
                .any(|(name, _)| local_command_row(name, "", query).is_some()),
            "no local row ranks for {query:?}"
        );
    }
    let clear = local_command_row("clear", "Start a new conversation", "cl").expect("clear ranks");
    assert_eq!(clear.1, "/clear");
    let exit = local_command_row("exit", "Exit Fly Rafter", "ex").expect("exit ranks");
    assert_eq!(exit.1, "/exit");
}

#[test]
fn path_completion_lists_dot_relative_directories() {
    let root = std::env::temp_dir().join(format!("fr-tui-path-{}", uuid::Uuid::new_v4()));
    std::fs::create_dir_all(root.join("src")).expect("mkdir");
    std::fs::write(root.join("src/lib.rs"), b"x").expect("write");
    std::fs::write(root.join("readme.md"), b"x").expect("write");
    let dirs = path_completion_items(&root, "./sr");
    assert_eq!(dirs.len(), 1);
    assert_eq!(dirs[0].label, "./src/");
    let files = path_completion_items(&root, "./src/");
    assert_eq!(files.len(), 1);
    assert_eq!(files[0].label, "./src/lib.rs");
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn working_directory_change_drives_file_completion_from_new_cwd() {
    let root = std::env::temp_dir().join(format!(
        "fr-tui-cwd-completion-{}",
        uuid::Uuid::new_v4().simple()
    ));
    let old = root.join("old");
    let new = root.join("new");
    std::fs::create_dir_all(&old).expect("old dir");
    std::fs::create_dir_all(&new).expect("new dir");
    std::fs::write(old.join("fresh-old.txt"), b"old").expect("old file");
    std::fs::write(new.join("fresh-new.txt"), b"new").expect("new file");
    let mut model = Model::new("s1", &old.to_string_lossy());
    model.apply_event(&unknown_event(
        1,
        "working-directory/change",
        &json!({"cwd": new.to_string_lossy()}),
    ));
    assert_eq!(model.cwd, new.to_string_lossy());
    let items = file_completion_items(std::path::Path::new(&model.cwd), "fresh");
    assert!(
        items
            .iter()
            .any(|item| item.label.contains("fresh-new.txt")),
        "the new cwd completion items: {items:?}"
    );
    assert!(
        items
            .iter()
            .all(|item| !item.label.contains("fresh-old.txt")),
        "the old cwd must not leak into completion: {items:?}"
    );
    let _ = std::fs::remove_dir_all(&root);
}
