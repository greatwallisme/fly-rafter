use super::{PRESENTATION_PLUGIN_NAME, PRESET_IDS, PRESET_TOOLS, ToolPlan, tool_plan};
use std::collections::BTreeMap;

use serde_json::{Value, json};

/// The five dsh preset lists as the fr presets.yml composes them
/// (the registry's readDocument payloads; the test reads the same
/// rows the production registry serves).
fn plugins_of(preset: &str) -> Value {
    let yaml = include_str!("../../../fr-config/src/bundles/web/presets.yml");
    plugins_of_yaml(yaml, preset)
}

fn plugins_of_yaml(yaml: &str, preset: &str) -> Value {
    let rows: Vec<Value> = serde_yaml_ng::from_str(yaml).expect("presets parse");
    for layer in &rows {
        let Some(entries) = layer.get("insert").and_then(Value::as_array) else {
            continue;
        };
        for entry in entries {
            let id = entry.get("config").and_then(|config| config.get("id"));
            if id.and_then(Value::as_str) == Some(preset) {
                return entry["config"]["plugins"].clone();
            }
        }
    }
    panic!("preset {preset} not found in the bundle");
}

#[test]
fn standard_allow_is_the_row_driven_31() {
    let plan = tool_plan(&plugins_of("standard"));
    let expected: Vec<String> = [
        "bash",
        "pwsh",
        "read",
        "write",
        "edit",
        "apply_patch",
        "read_image",
        "glob",
        "grep",
        "job_output",
        "job_list",
        "job_kill",
        "schedule_create",
        "schedule_list",
        "schedule_view",
        "schedule_edit",
        "get_goal",
        "create_goal",
        "update_goal",
        "exit_plan_mode",
        "subagent",
        "subagent_fork",
        "send_message",
        "list_agents",
        "wait_agent",
        "ask_user_question",
        "todo_write",
        "web_search",
        "web_fetch",
        "skill",
        "present",
        "list_subagent_models",
        "cordis_inspect",
        "workflow",
        "document_render",
        "document_convert",
        "document_recalculate",
    ]
    .iter()
    .map(ToString::to_string)
    .collect();
    // The plan sorts and dedups (the compiled-set face; the row
    // order is the dsh list's, the allow list is a set).
    let mut expected_sorted = expected;
    expected_sorted.sort();
    assert_eq!(plan.allow, expected_sorted, "the standard allow set drifts");
    assert_eq!(plan.mode, None);
    assert_eq!(plan.sample_over_cap, Some(false));
}

#[test]
fn ptc_declares_the_ptc_mode_and_same_allow_minus_workflow() {
    let plan = tool_plan(&plugins_of("ptc"));
    assert_eq!(plan.mode, Some("ptc"), "the ptc preset's whole payload");
    assert_eq!(plan.sample_over_cap, Some(false));
    // The dsh ptc preset disables workflow-ptc and tool-workflow and does
    // not declare tool-cordis, so its allow set is standard's minus the
    // workflow tool and cordis_inspect.
    let standard = tool_plan(&plugins_of("standard"));
    let mut expected = standard.allow;
    expected.retain(|name| name != "workflow" && name != "cordis_inspect");
    assert_eq!(plan.allow, expected);
    assert!(!plan.allow.contains(&"workflow".to_owned()));
    assert!(!plan.allow.contains(&"cordis_inspect".to_owned()));
}

#[test]
fn chat_allow_is_web_tools_only() {
    let plan = tool_plan(&plugins_of("chat"));
    assert_eq!(
        plan.allow,
        vec!["web_fetch".to_owned(), "web_search".to_owned()]
    );
    assert_eq!(plan.mode, Some("native"));
    assert_eq!(plan.mounts.len(), 0);
    assert_eq!(plan.sample_over_cap, None);
    assert!(!plan.allow.contains(&"bash".to_owned()));
    assert!(!plan.allow.contains(&"read".to_owned()));
}

#[test]
fn native_registry_allow_restricts_the_compiled_allow_set() {
    let plugins = json!([
        {"id": "tool-web", "name": "fr-tools-builtin"},
        {"id": "tool-bash", "name": "fr-shell"},
        {
            "id": "tool-registry-native",
            "name": "fr-tools",
            "config": {"allow": ["web_search"]}
        }
    ]);
    let plan = tool_plan(&plugins);
    assert_eq!(plan.allow, vec!["web_search".to_owned()]);
    let empty = tool_plan(&json!([
        {"id": "tool-web", "name": "fr-tools-builtin"},
        {
            "id": "tool-registry-native",
            "name": "fr-tools",
            "config": {"allow": []}
        }
    ]));
    assert_eq!(empty.allow.len(), 0);
}

#[test]
fn minimal_allow_is_read_image_only() {
    let plan = tool_plan(&plugins_of("minimal"));
    assert_eq!(plan.allow, vec!["read_image".to_owned()]);
    assert_eq!(plan.mode, None);
    assert_eq!(plan.sample_over_cap, None, "minimal lists no search row");
}

/// The non-minimal presets mount no persistent-shell overlay and
/// mask the globally registered terminal tools and `lsp` tool (their
/// dsh preset lists carry no tool-terminal/tool-lsp rows).
#[test]
fn standard_does_not_mount_persistent_shell() {
    for preset in ["standard", "ptc", "cordis"] {
        let plan = tool_plan(&plugins_of(preset));
        assert!(
            plan.mounts.is_empty(),
            "{preset} must not mount a persistent-shell overlay: {:?}",
            plan.mounts
        );
        for name in [
            "lsp",
            "terminal_open",
            "terminal_read",
            "terminal_send",
            "terminal_signal",
            "terminal_close",
            "terminal_list",
        ] {
            assert!(
                !plan.allow.contains(&name.to_owned()),
                "{preset} must mask the global {name}"
            );
            assert!(
                super::PRESET_MANAGED_TOOLS.contains(&name),
                "{name} must stay under the preset allow mask"
            );
        }
    }
}

/// The minimal preset's shell face is the persistent twin the dsh
/// list mounts into the agent scope; fr carries it as a session-overlay
/// mount, not a global allow entry (the plain `bash` global stays
/// masked, so the session never falls back to the stateless tool).
#[cfg(unix)]
#[test]
fn minimal_mounts_the_persistent_bash() {
    let plan = tool_plan(&plugins_of("minimal"));
    assert_eq!(plan.mounts, vec!["bash"]);
    assert!(
        plan.mount_descriptions
            .get("bash")
            .is_some_and(|text| text.starts_with("Run commands in a bash shell")),
        "the minimal persistent-bash description rides the plan"
    );
}

#[test]
fn standard_rows_restore_skill_present_and_subagent_models() {
    for preset in ["standard", "ptc", "cordis"] {
        let plan = tool_plan(&plugins_of(preset));
        for name in ["skill", "present", "list_subagent_models"] {
            assert!(
                plan.allow.contains(&name.to_owned()),
                "{preset} must expose {name}: {:?}",
                plan.allow
            );
        }
    }
    let minimal = tool_plan(&plugins_of("minimal"));
    assert!(!minimal.allow.contains(&"skill".to_owned()));
    assert!(!minimal.allow.contains(&"present".to_owned()));
}

#[test]
fn standard_and_cordis_expose_workflow_and_ptc_masks_it() {
    for preset in ["standard", "cordis"] {
        let plan = tool_plan(&plugins_of(preset));
        assert!(
            plan.allow.contains(&"workflow".to_owned()),
            "{preset} must expose the workflow tool"
        );
    }
    for preset in ["ptc", "minimal"] {
        let plan = tool_plan(&plugins_of(preset));
        assert!(
            !plan.allow.contains(&"workflow".to_owned()),
            "{preset} must mask the workflow tool"
        );
    }
}

#[test]
fn standard_and_cordis_share_cordis_inspect_without_the_office_rows() {
    let standard = tool_plan(&plugins_of("standard"));
    let cordis = tool_plan(&plugins_of("cordis"));
    // dsh 0.4 `standard` and `cordis` both declare `tool-cordis`; the two
    // presets differ only by the Office tools (`tool-document`).
    for plan in [&standard, &cordis] {
        let inspect: Vec<&String> = plan
            .allow
            .iter()
            .filter(|name| name.starts_with("cordis_inspect"))
            .collect();
        assert_eq!(
            inspect,
            vec![&"cordis_inspect".to_owned()],
            "the tool-cordis row adds cordis_inspect"
        );
    }
    assert_eq!(
        cordis.allow.len(),
        standard.allow.len() - 3,
        "cordis differs from standard by the three Office tools"
    );
    assert!(cordis.allow.iter().all(|name| {
        (standard.allow.contains(name) && !name.starts_with("document_"))
            || name == "cordis_inspect"
    }));
    assert!(
        standard
            .allow
            .iter()
            .any(|name| name.starts_with("document_")),
        "standard keeps the Office tools"
    );
}

#[test]
fn full_mode_rows_cover_every_managed_tool() {
    let plugins = json!([
        {"id": "tool-bash", "name": "fr-shell"},
        {"id": "tool-pwsh", "name": "fr-shell"},
        {"id": "persistent-bash", "name": "fr-shell"},
        {"id": "persistent-pwsh", "name": "fr-shell"},
        {"id": "tool-fs", "name": "fr-tools"},
        {"id": "tool-fs-search", "name": "fr-tools-builtin"},
        {"id": "tool-jobs", "name": "fr-tools-builtin"},
        {"id": "tool-schedule", "name": "fr-tools-builtin"},
        {"id": "skill-filesystem", "name": "fr-tools-builtin"},
        {"id": "tool-skill", "name": "fr-tools-builtin"},
        {"id": "command-goal", "name": "fr-tools-builtin"},
        {"id": "tool-goal", "name": "fr-tools-builtin"},
        {"id": "plan-mode", "name": "fr-ptc"},
        {"id": "compaction-basic", "name": "fr-compaction"},
        {"id": "command-compact", "name": "fr-commands"},
        {"id": "tool-result-pruner", "name": "fr-compaction"},
        {"id": "tool-subagent-control", "name": "fr-subagent"},
        {"id": "tool-subagent-list-agents", "name": "fr-subagent"},
        {
            "id": "tool-subagent",
            "name": "fr-subagent",
            "config": {"modelSelectionSettings": true}
        },
        {"id": "tool-subagent-fork", "name": "fr-subagent"},
        {"id": "workflow-ptc", "name": "fr-workflow-ptc"},
        {"id": "tool-workflow", "name": "fr-tool-workflow"},
        {"id": "tool-ask-user", "name": "fr-tools-builtin"},
        {"id": "tool-todo", "name": "fr-tools-builtin"},
        {"id": "tool-web", "name": "fr-tools-builtin"},
        {"id": "present", "name": "fr-tools-builtin"},
        {"id": "tool-document", "name": "fr-tool-document"},
        {"id": "tool-cordis", "name": "fr-tools-builtin/cordis"},
        {"id": "tool-terminal", "name": "fr-tools-builtin"},
        {"id": "tool-session-query", "name": "fr-tools-builtin"},
        {"id": "tool-lsp", "name": "fr-tool-lsp"},
        {"id": "tool-worktree", "name": "fr-tool-worktree"},
    ]);
    let plan = tool_plan(&plugins);
    let mut expected: Vec<String> = super::PRESET_MANAGED_TOOLS
        .iter()
        .map(ToString::to_string)
        .collect();
    expected.sort();
    assert_eq!(plan.allow, expected, "the full-mode allow set drifts");
    assert_eq!(
        plan.mounts,
        vec!["bash".to_owned(), "pwsh".to_owned()],
        "the persistent-shell twins ride the session overlay"
    );
}

/// The built-in TUI preset layer carries the `full` preset, and that
/// preset compiles to the complete managed tool surface on the host
/// platform (the row-driven allow set plus the persistent-shell mount).
#[test]
fn built_in_tui_full_preset_covers_every_managed_tool() {
    let home = std::env::temp_dir().join(format!(
        "fr-agent-preset-built-in-full-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .expect("clock")
            .as_nanos()
    ));
    std::fs::create_dir_all(&home).expect("temp home");
    let registry =
        crate::registry::Registry::load(&home, Some("tui"), &fr_config::EvalContext::neutral())
            .expect("the tui registry loads");
    let full = registry.resolve(Some("full")).expect("full resolves");
    assert!(full.broken.is_none(), "the built-in full preset is valid");
    let plan = tool_plan(&full.plugins);
    let mut expected: Vec<String> = super::PRESET_MANAGED_TOOLS
        .iter()
        .filter(|name| {
            // The platform-gated shell rows are disabled at boot for the
            // other OS, so the corresponding tool stays masked.
            if **name == "interrupt_agent" {
                // The shipped control row sets interrupt: false
                // (dsh `subagent-interrupt-default`).
                return false;
            }
            if **name == "interrupt_agent" {
                // The shipped control row sets interrupt: false
                // (dsh `subagent-interrupt-default`).
                return false;
            }
            if cfg!(unix) {
                **name != "pwsh"
            } else if cfg!(windows) {
                **name != "bash"
            } else {
                true
            }
        })
        .map(ToString::to_string)
        .collect();
    expected.sort();
    assert_eq!(plan.allow, expected, "the built-in full allow set drifts");
    assert_eq!(
        plan.mounts,
        if cfg!(unix) {
            vec!["bash".to_owned()]
        } else if cfg!(windows) {
            vec!["pwsh".to_owned()]
        } else {
            vec!["bash".to_owned(), "pwsh".to_owned()]
        },
        "the persistent-shell overlay mounts the host shell twin"
    );
    assert_eq!(plan.mode, None, "full keeps native presentation");
    assert_eq!(plan.sample_over_cap, Some(false));
    let _ = std::fs::remove_dir_all(&home);
}

/// The shipped example patch (`example/patch/fr.patch.tui-full.example.yml`)
/// must select the built-in `full` preset as the default and resolve to the
/// entire managed tool surface on the host platform.
#[test]
fn example_full_patch_registers_a_complete_default_preset() {
    let home = std::env::temp_dir().join(format!(
        "fr-agent-preset-full-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .expect("clock")
            .as_nanos()
    ));
    std::fs::create_dir_all(&home).expect("temp home");
    let patch = include_str!("../../../../example/patch/fr.patch.tui-full.example.yml");
    std::fs::write(home.join("fr.patch.yml"), patch).expect("example patch written");
    let registry =
        crate::registry::Registry::load(&home, Some("tui"), &fr_config::EvalContext::neutral())
            .expect("example patch composes and loads");
    let default = registry.resolve(None).expect("default resolves");
    assert_eq!(
        default.id, "full",
        "the example patch selects full by default"
    );
    let plan = tool_plan(&default.plugins);
    let mut expected: Vec<String> = super::PRESET_MANAGED_TOOLS
        .iter()
        .filter(|name| {
            // The platform-gated shell row on the other OS is disabled at
            // boot (`!!js platform === ...`), so its tool is masked too.
            if **name == "interrupt_agent" {
                // The shipped control row sets interrupt: false
                // (dsh `subagent-interrupt-default`).
                return false;
            }
            if **name == "interrupt_agent" {
                // The shipped control row sets interrupt: false
                // (dsh `subagent-interrupt-default`).
                return false;
            }
            if cfg!(unix) {
                **name != "pwsh"
            } else if cfg!(windows) {
                **name != "bash"
            } else {
                true
            }
        })
        .map(ToString::to_string)
        .collect();
    expected.sort();
    assert_eq!(
        plan.allow, expected,
        "the example full preset allow set drifts"
    );
    assert_eq!(
        plan.mounts,
        if cfg!(unix) {
            vec!["bash".to_owned()]
        } else if cfg!(windows) {
            vec!["pwsh".to_owned()]
        } else {
            vec!["bash".to_owned(), "pwsh".to_owned()]
        },
        "the persistent-shell overlay mounts the host shell twin"
    );
    let _ = std::fs::remove_dir_all(&home);
}

#[test]
fn every_mapped_name_is_a_real_registration() {
    // The consistency pin (the design doc's Phase C 钉测): every
    // allow name a preset compiles to must be a real registration
    // (a new tool registered but unmapped silently starves every
    // preset session; a mapped name that never registers would make
    // the restriction refuse at mount).
    for id in PRESET_IDS {
        let plan = tool_plan(&plugins_of(id));
        assert!(!plan.allow.is_empty(), "{id} compiles to an empty allow");
        for name in &plan.allow {
            assert!(
                super::PRESET_MANAGED_TOOLS.contains(&name.as_str()),
                "{id} allows {name}, which the fr-tools-builtin registration set does not carry"
            );
        }
    }
}

#[test]
fn restriction_scopes_allow_to_managed_builtins() {
    let plan = tool_plan(&plugins_of("minimal"));
    let restriction = super::preset_restriction("session-x", &plan);
    assert_eq!(restriction["agent"], "session-x");
    assert_eq!(
        restriction["allow"],
        json!(["read_image"]),
        "the row-driven allow list stays the plan's set: {restriction}"
    );
    let managed: Vec<&str> = restriction["managed"]
        .as_array()
        .expect("managed is an array")
        .iter()
        .map(|name| name.as_str().expect("managed name"))
        .collect();
    assert_eq!(managed, super::PRESET_MANAGED_TOOLS.to_vec());
    for external in [
        "mcp__webmcp__click",
        "mcp__webmcp__navigate_page",
        "list_mcp_resources",
        "read_mcp_resource",
        "list_mcp_resource_templates",
        "custom_plugin_tool",
    ] {
        assert!(
            !managed.contains(&external),
            "external/dynamic tool {external} must stay outside the preset allow mask"
        );
    }
    for builtin in ["bash", "web_search", "apply_patch", "pwsh"] {
        assert!(
            managed.contains(&builtin),
            "builtin {builtin} stays under the preset allow mask"
        );
    }
}

/// The reverse of `every_mapped_name_is_a_real_registration`: every
/// leaf row the five preset lists carry MUST have a `PRESET_TOOLS`
/// entry (a no-tool entry maps to `&[]`). `walk_rows` silently drops
/// an unmapped row (`unwrap_or(&[])`), so a new dsh tool row added to
/// `presets.yml` without a matching table entry would starve every
/// preset session with no test turn red. This walks the real bundle
/// and fails on any leaf id absent from the table (the 2026-11-30
/// static-consistency closure).
#[test]
fn every_preset_leaf_row_has_a_table_entry() {
    let mut leaf_ids: Vec<String> = Vec::new();
    for yaml in [
        include_str!("../../../fr-config/src/bundles/web/presets.yml"),
        include_str!("../../../fr-config/src/bundles/tui/presets.yml"),
    ] {
        let layers: Vec<Value> = serde_yaml_ng::from_str(yaml).expect("presets parse");
        for layer in &layers {
            let Some(entries) = layer.get("insert").and_then(Value::as_array) else {
                continue;
            };
            for entry in entries {
                if let Some(plugins) = entry.get("config").and_then(|config| config.get("plugins"))
                {
                    collect_leaf_ids(plugins, &mut leaf_ids);
                }
            }
        }
    }
    assert!(!leaf_ids.is_empty(), "the bundles carry preset rows");
    let table: Vec<&str> = PRESET_TOOLS.iter().map(|(id, _)| *id).collect();
    let mut missing: Vec<&String> = leaf_ids
        .iter()
        .filter(|id| !table.contains(&id.as_str()))
        // The synthetic presentation / cordis rows are matched by
        // plugin name in `walk_rows`, not by table id.
        .filter(|id| id.as_str() != "tool-presentation")
        .collect();
    missing.sort();
    missing.dedup();
    assert!(
        missing.is_empty(),
        "these preset leaf rows have no PRESET_TOOLS entry and are silently dropped: {missing:?}"
    );
}

/// Recurses a plugins list collecting every non-group leaf row id
/// (group rows carry their children under `config`).
fn collect_leaf_ids(plugins: &Value, out: &mut Vec<String>) {
    let Some(rows) = plugins.as_array() else {
        return;
    };
    for row in rows {
        if row.get("group").and_then(Value::as_bool) == Some(true) {
            if let Some(config) = row.get("config") {
                collect_leaf_ids(config, out);
            }
            continue;
        }
        if let Some(id) = row.get("id").and_then(Value::as_str) {
            out.push(id.to_owned());
        }
    }
}

#[test]
fn a_disabled_row_contributes_nothing() {
    let plugins = json!([
        {"id": "tool-fs", "name": "fr-tools", "disabled": true},
        {"id": "tool-bash", "name": "fr-shell"},
    ]);
    let plan = tool_plan(&plugins);
    assert_eq!(plan.allow, vec!["bash".to_owned()]);
}

#[test]
fn a_group_rows_children_recurse() {
    let plugins = json!([
        {
            "id": "compaction",
            "name": "cordis:group",
            "group": true,
            "isolate": {"compaction": true},
            "config": [
                {"id": "compaction-basic", "name": "fr-compaction"},
            ],
        },
        {"id": "tool-todo", "name": "fr-tools-builtin"},
    ]);
    let plan = tool_plan(&plugins);
    assert_eq!(plan.allow, vec!["todo_write".to_owned()]);
}

#[test]
fn the_fs_row_config_gates_the_four_faces() {
    let plugins = json!([
        {
            "id": "tool-fs",
            "name": "fr-tools",
            "config": {"read": false, "readImage": true, "write": false, "edit": false},
        },
    ]);
    let plan = tool_plan(&plugins);
    assert_eq!(plan.allow, vec!["read_image".to_owned()]);
}

#[test]
fn the_fs_row_apply_patch_follows_edit_unless_explicit() {
    let follows = json!([
        {"id": "tool-fs", "name": "fr-tools", "config": {"edit": false}},
    ]);
    assert_eq!(
        tool_plan(&follows).allow,
        vec!["read", "read_image", "write"]
    );
    let explicit = json!([
        {"id": "tool-fs", "name": "fr-tools", "config": {"edit": false, "applyPatch": true}},
    ]);
    let allow = tool_plan(&explicit).allow;
    assert!(allow.contains(&"apply_patch".to_owned()));
    assert!(!allow.contains(&"edit".to_owned()));
    let refused = json!([
        {"id": "tool-fs", "name": "fr-tools", "config": {"applyPatch": false}},
    ]);
    let allow = tool_plan(&refused).allow;
    assert!(!allow.contains(&"apply_patch".to_owned()));
    assert!(allow.contains(&"edit".to_owned()));
}

#[test]
fn the_presentation_row_is_the_mode_face_not_a_tool() {
    let plugins = json!([
        {"id": "tool-presentation", "name": PRESENTATION_PLUGIN_NAME, "config": {"mode": "ptc"}},
        {"id": "tool-todo", "name": "fr-tools-builtin"},
    ]);
    let plan = tool_plan(&plugins);
    assert_eq!(plan.mode, Some("ptc"));
    assert_eq!(plan.allow, vec!["todo_write".to_owned()]);
}

#[test]
fn a_broken_list_compiles_to_an_empty_plan() {
    let plan = tool_plan(&Value::Null);
    assert_eq!(
        plan,
        ToolPlan {
            allow: Vec::new(),
            mounts: Vec::new(),
            mount_descriptions: BTreeMap::new(),
            mode: None,
            sample_over_cap: None
        }
    );
}
