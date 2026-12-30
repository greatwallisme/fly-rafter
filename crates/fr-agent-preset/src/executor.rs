// Rust guideline compliant 2026-11-29
//! The preset executor (Phase 9d of the preset-mode slice): a preset
//! selection's observable consequences for the calling session.
//!
//! dsh mounts the preset subtree per agent and the subtree's rows decide
//! which tools, prompt sections, and presentation the agent sees. fr's
//! preset rows stay read-only metadata (PRD 19.2 条 52(e)); the executor
//! carries the dsh observable face on fr's per-session tools fabric
//! instead: the row-driven allow table compiles to one `restrict`
//! (dsh `restrict`), the ptc presentation row compiles to one
//! `presentAs` (dsh `presentAs`), and the search row's
//! `sampleOverCapGlobResults` config compiles to one session search-caps
//! write. The mapping is strictly row-driven: a tool enters the allow
//! set only through its preset row (the dsh mount's row face), so the
//! allow sets below are the four dsh lists projected onto the fr tool
//! names — not the process-wide registration set.
//!
//! The wire restriction sends the row-driven allow list together with the
//! managed builtin set: the allow axis applies only to preset-managed
//! builtins, while external/dynamic globals (MCP servers, MCP resource
//! tools, user-inserted plugin tools) stay inherited like dsh preset
//! scopes inherit root globals. A plain allow mask over every global
//! would also hide those external tools, including late MCP reconnects
//! or `tools/list_changed` additions.

use std::collections::BTreeMap;

use serde_json::{Value, json};

use crate::registry::{PresetDefinition, Registry};

/// The presentation mode a preset declares (the dsh
/// `agent-tool-presentation` row's `mode: ptc`; the fr carrier is the
/// synthetic `fr-agent-preset/presentation` plugin name).
pub const PRESENTATION_PLUGIN_NAME: &str = "fr-agent-preset/presentation";

/// The cordis inspect row's synthetic plugin name (the dsh `tool-cordis`
/// row; the fr carrier is `fr-tools-builtin/cordis`).
pub const CORDIS_PLUGIN_NAME: &str = "fr-tools-builtin/cordis";

/// The tools row name the shell/file/search/job/schedule/goal/ask/todo
/// preset rows map to (the fr merged-plugin judgment: one
/// `fr-tools-builtin` carries the seven dsh packages).
const BUILTIN_PLUGIN_NAME: &str = "fr-tools-builtin";

/// The delegation row's plugin name (the dsh `tool-subagent*` rows).
const SUBAGENT_PLUGIN_NAME: &str = "fr-subagent";

/// One dsh preset row's tool contribution, keyed by the dsh row id (the
/// fr preset lists keep the dsh ids verbatim). The `PRESET_TOOLS` table
/// is the single row→tool mapping the allow compilation reads; a new
/// preset row's tools enter here first, and the consistency test pins
/// every mapped name against the real registration set.
///
/// The shapes:
/// - plain rows map to their fr tool names;
/// - `disabled` rows contribute nothing (the dsh disabled row);
/// - `group` rows recurse into their nested `config` list.
type RowTools = &'static [&'static str];

/// The dsh preset rows whose fr carrier is a per-session scoped mount
/// rather than a global registration: the persistent-shell twins register
/// under the plain `bash`/`pwsh` names (the dsh packages never co-load
/// with the plain pair), so fr mounts them into the session's registry
/// overlay instead of the global layer. The row id is the dsh id (the fr
/// lists keep it verbatim); the value is the registered tool name.
const PRESET_MOUNTS: &[(&str, &str)] = &[("persistent-bash", "bash"), ("persistent-pwsh", "pwsh")];

/// The fr builtin global tools a preset controls.
///
/// The set is the every-entry registrations: `fr-tools-builtin`
/// (including the six terminal tools, the cordis inspect tool,
/// session-query tools, working directory, and web tools), `fr-shell`'s
/// plain shell pair, the six `fr-subagent` tools, `fr-tool-lsp`'s `lsp`
/// tool, and `fr-tool-worktree`'s `enter_worktree`/`exit_worktree` tools
/// when that deployment patch is mounted. Tools outside this set are
/// external/dynamic globals (MCP server tools, MCP resource tools,
/// user-inserted plugin tools) and are inherited as dsh presets inherit
/// root globals.
pub const PRESET_MANAGED_TOOLS: [&str; 52] = [
    "apply_patch",
    "ask_user_question",
    "bash",
    "cordis_inspect",
    "create_goal",
    "document_convert",
    "document_recalculate",
    "document_render",
    "edit",
    "enter_worktree",
    "exit_worktree",
    "exit_plan_mode",
    "get_goal",
    "glob",
    "grep",
    "job_kill",
    "job_list",
    "job_output",
    "lsp",
    "present",
    "pwsh",
    "read",
    "read_image",
    "web_fetch",
    "web_search",
    "write",
    "schedule_create",
    "schedule_edit",
    "schedule_list",
    "schedule_view",
    "session_event_read",
    "session_event_search",
    "session_event_trace",
    "session_search",
    "session_trace",
    "skill",
    "subagent",
    "terminal_close",
    "terminal_list",
    "terminal_open",
    "terminal_read",
    "terminal_send",
    "terminal_signal",
    "subagent_fork",
    "send_message",
    "interrupt_agent",
    "list_agents",
    "list_subagent_models",
    "todo_write",
    "update_goal",
    "wait_agent",
    "workflow",
];

/// The row id → fr tool names table (the merged-plugin projection of
/// `packages/bundle/web-app/presets/*.patch.yml` plus the fr-extended
/// rows for the tools outside the dsh presets: terminal, LSP, worktree,
/// session-query, working-directory).
const PRESET_TOOLS: &[(&str, RowTools)] = &[
    // dsh `tool-bash` / `tool-pwsh` (the fr-shell merged twins).
    ("tool-bash", &["bash"]),
    ("tool-pwsh", &["pwsh"]),
    // dsh `skill-filesystem` / `tool-skill` (fr's skills runtime is
    // merged into fr-tools-builtin; the tool row still gates the skill
    // loader into the preset allow list).
    ("skill-filesystem", &[]),
    ("tool-skill", &["skill"]),
    // dsh `tool-present` (the deliverables declaration tool).
    ("present", &["present"]),
    // dsh `tool-document` (the skill-activated Office tools).
    (
        "tool-document",
        &[
            "document_render",
            "document_convert",
            "document_recalculate",
        ],
    ),
    // dsh `tool-fs` (read/write/edit/read_image/apply_patch over one
    // fr-tools registration; the row config decides which faces a
    // preset exposes — see [`row_config_disabled_tools`]).
    (
        "tool-fs",
        &["read", "write", "edit", "read_image", "apply_patch"],
    ),
    // dsh `tool-fs-search` (glob/grep; the row config's
    // `sampleOverCapGlobResults` rides the caps face, not the names).
    ("tool-fs-search", &["glob", "grep"]),
    // dsh `tool-session-query` (`optional-tool-session-query` in the
    // session-search bundle): the five read-only history tools.
    (
        "tool-session-query",
        &[
            "session_search",
            "session_event_search",
            "session_trace",
            "session_event_trace",
            "session_event_read",
        ],
    ),
    (
        "optional-tool-session-query",
        &[
            "session_search",
            "session_event_search",
            "session_trace",
            "session_event_trace",
            "session_event_read",
        ],
    ),
    // dsh `tool-terminal`: the six persistent-terminal controls.
    (
        "tool-terminal",
        &[
            "terminal_open",
            "terminal_send",
            "terminal_read",
            "terminal_signal",
            "terminal_close",
            "terminal_list",
        ],
    ),
    // fr-tool-lsp: the four read-only LSP queries behind one model tool.
    ("tool-lsp", &["lsp"]),
    // dsh experimental `tool-worktree`: enter_worktree and exit_worktree.
    ("tool-worktree", &["enter_worktree", "exit_worktree"]),
    // dsh `tool-jobs` (the three controls; the background-job registry
    // stays host-plane per the dsh base comment).
    ("tool-jobs", &["job_output", "job_list", "job_kill"]),
    // dsh `tool-schedule` (the four reminder controls).
    (
        "tool-schedule",
        &[
            "schedule_create",
            "schedule_list",
            "schedule_view",
            "schedule_edit",
        ],
    ),
    // dsh `command-goal` (the human command; fr carries its model-facing
    // face inside the same builtin row — no separate tool).
    ("command-goal", &[]),
    // dsh `tool-goal` (the three controls).
    ("tool-goal", &["get_goal", "create_goal", "update_goal"]),
    // dsh `plan-mode` (the prompt section plus the exit tool; fr's
    // fr-ptc row carries the section, the exit tool is the builtin's).
    ("plan-mode", &["exit_plan_mode"]),
    // dsh `tool-subagent-control` (send_message, list_agents, wait_agent
    // plus the config-gated interrupt_agent; the fr merged registration).
    (
        "tool-subagent-control",
        &[
            "send_message",
            "interrupt_agent",
            "list_agents",
            "wait_agent",
        ],
    ),
    // dsh `tool-subagent` with `provider: spawn` (the delegation tool;
    // the row config names it, and `modelDiscovery: true` on the
    // standard/ptc/cordis rows exposes the advisory model list).
    ("tool-subagent", &["subagent"]),
    // dsh `tool-subagent` with `provider: fork` (the fork tool; the row
    // config names it).
    ("tool-subagent-fork", &["subagent_fork"]),
    // dsh `tool-ask-user`.
    ("tool-ask-user", &["ask_user_question"]),
    // dsh `tool-todo`.
    ("tool-todo", &["todo_write"]),
    // dsh `tool-web` (the search + fetch pair). The dsh defaults register
    // both; the dsh presets set `fetch: true` (search defaults true), so
    // standard/ptc/cordis carry both tools. fr's web tools register
    // whenever the web composition arms mount (the baked gate); this row
    // is the preset's allow entry. `search:false`/`fetch:false` gates ride
    // [`row_config_disabled_tools`].
    ("tool-web", &["web_search", "web_fetch"]),
    // dsh `tool-cordis` (the merged `cordis_inspect` tool; the gate
    // flipped on with this slice — the tool registers globally and only
    // cordis sessions see it through this row).
    ("tool-cordis", &["cordis_inspect"]),
    // dsh `tool-presentation` (legacy presentation row: no tools, the
    // mode face — handled by [`row_presentation_mode`]).
    ("tool-presentation", &[]),
    // dsh `tool-registry-native` / `tool-registry-ptc` (root registry rows;
    // no tools of their own — the root selection face).
    ("tool-registry-native", &[]),
    ("tool-registry-ptc", &[]),
    // dsh `pty` (the minimal persistent-shell group's terminal backend;
    // no model-facing tools — the pty line stays host-side).
    ("pty", &[]),
    // dsh `time-context` (the time/context prompt section; carries no
    // model tool). Listed explicitly so the leaf-row coverage test holds
    // every preset row to a table entry — an unmapped new dsh row would
    // otherwise be silently dropped by `walk_rows`.
    ("time-context", &[]),
    // dsh `terminal-bash` / `terminal-pwsh` (the minimal group's PTY
    // backends; the six global terminal tools are masked by the allow
    // list because these rows mount no model-facing tools).
    ("terminal-bash", &[]),
    ("terminal-pwsh", &[]),
    // dsh `persistent-bash` / `persistent-pwsh` (the persistent twins
    // ride `PRESET_MOUNTS` into the session overlay, not the allow
    // list).
    ("persistent-bash", &[]),
    ("persistent-pwsh", &[]),
    // dsh `compaction-basic` / `command-compact` / `tool-result-pruner`
    // (the compaction group: no model-facing tools).
    ("compaction-basic", &[]),
    ("command-compact", &[]),
    ("tool-result-pruner", &[]),
    // dsh `workflow-ptc` / `tool-workflow` (the workflow engine declaration
    // and its model-facing tool; the tool row contributes the `workflow`
    // allow name, PRD 19.2 entry 134).
    ("workflow-ptc", &[]),
    ("tool-workflow", &["workflow"]),
];

/// The fr tool names one preset row's `config` gates off (the dsh
/// `tool-fs` row's `read`/`readImage`/`write`/`edit` booleans; the
/// minimal list is the only one that sets them today).
fn row_config_disabled_tools(row: &Value) -> Vec<&'static str> {
    let mut disabled = Vec::new();
    let config = row.get("config");
    let flag = |key: &str| {
        config
            .and_then(|config| config.get(key))
            .and_then(Value::as_bool)
    };
    // A `false` gate removes the face; an absent key keeps it (the dsh
    // tool-fs defaults all four to present).
    if flag("read") == Some(false) {
        disabled.push("read");
    }
    if flag("readImage") == Some(false) {
        disabled.push("read_image");
    }
    if flag("write") == Some(false) {
        disabled.push("write");
    }
    if flag("edit") == Some(false) {
        disabled.push("edit");
    }
    // dsh `tool-fs` `applyPatch`: unset follows `edit`.
    let edit_enabled = flag("edit") != Some(false);
    let apply_patch_enabled = flag("applyPatch").unwrap_or(edit_enabled);
    if !apply_patch_enabled {
        disabled.push("apply_patch");
    }
    // dsh `tool-web`: `search:false` drops web_search, `fetch:false` drops
    // web_fetch (both default register).
    if flag("search") == Some(false) {
        disabled.push("web_search");
    }
    if flag("fetch") == Some(false) {
        disabled.push("web_fetch");
    }
    // dsh `tool-subagent-control` `interrupt: false` drops interrupt_agent
    // (the shipped base and web presets all disable it).
    if flag("interrupt") == Some(false) {
        disabled.push("interrupt_agent");
    }
    disabled
}

/// The `sampleOverCapGlobResults` fact one row's config carries (the dsh
/// `tool-fs-search` row; the executor's caps face).
#[must_use]
fn row_sample_over_cap(row: &Value) -> Option<bool> {
    row.get("config")?
        .get("sampleOverCapGlobResults")
        .and_then(Value::as_bool)
}

/// One preset's per-session behavior plan: the allow list over the
/// inherited global layer, the persistent-shell mounts, the presentation
/// mode override, and the search caps overlay.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ToolPlan {
    /// The global tool names the session keeps (the intersection face;
    /// every other inherited global is masked).
    pub allow: Vec<String>,
    /// The tool names the preset mounts into this session's registry
    /// overlay (the persistent-shell twins; the scoped layer shadows the
    /// same-named global for this agent only).
    pub mounts: Vec<&'static str>,
    /// dsh preset row `config.description` overrides keyed by mounted
    /// tool name (the minimal preset's persistent-shell texts).
    pub mount_descriptions: BTreeMap<String, String>,
    /// The presentation mode the preset declares (`None` keeps the
    /// deployment default).
    pub mode: Option<&'static str>,
    /// The `sampleOverCapGlobResults` fact the search row carries
    /// (`None` keeps the baked caps).
    pub sample_over_cap: Option<bool>,
}

/// Evaluates the dsh `!!js` platform conditions the raw bundle may still
/// carry (boot composition already resolves them to literal booleans).
/// A host-mismatched persistent-shell row must not mount its overlay.
fn mount_platform_disabled(entry: &serde_json::Map<String, Value>) -> bool {
    let Some(expression) = entry.get("disabled").and_then(Value::as_str) else {
        return entry.get("disabled").and_then(Value::as_bool) == Some(true);
    };
    match expression.trim() {
        "platform === 'windows'" => cfg!(windows),
        "platform === 'windows' ? false : true" => !cfg!(windows),
        _ => false,
    }
}

/// Compiles one preset's plugins list into the session plan.
///
/// Walk the rows (groups recurse), skip `disabled` rows, union the
/// mapped tool names minus the row-config gates, collect the scoped
/// mounts, take the last presentation row, and take the search row's caps
/// fact.
#[must_use]
pub fn tool_plan(plugins: &Value) -> ToolPlan {
    let mut plan = ToolPlan {
        allow: Vec::new(),
        mounts: Vec::new(),
        mount_descriptions: BTreeMap::new(),
        mode: None,
        sample_over_cap: None,
    };
    walk_rows(plugins, &mut plan);
    plan.allow.sort();
    plan.allow.dedup();
    plan.mounts.sort_unstable();
    plan.mounts.dedup();
    plan
}

/// Recurses one plugins list into the plan (the dsh `group` rows carry
/// their children under `config`).
fn walk_rows(plugins: &Value, plan: &mut ToolPlan) {
    let Some(rows) = plugins.as_array() else {
        return;
    };
    for row in rows {
        let Some(entry) = row.as_object() else {
            continue;
        };
        if entry.get("disabled").and_then(Value::as_bool) == Some(true) {
            continue;
        }
        let name = entry
            .get("name")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_owned();
        let id = entry
            .get("id")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_owned();
        // Group rows recurse into their nested list (the dsh
        // `cordis:group` shape).
        if entry.get("group").and_then(Value::as_bool) == Some(true) {
            if let Some(config) = entry.get("config") {
                walk_rows(config, plan);
            }
            continue;
        }
        // The persistent-shell rows mount into the session overlay (the
        // dsh preset subtree's additive face); they are not global names,
        // so the allow table above stays empty for them.
        if let Some((_, tool)) = PRESET_MOUNTS
            .iter()
            .find(|(row_id, _)| *row_id == id.as_str())
        {
            if mount_platform_disabled(entry) {
                continue;
            }
            plan.mounts.push(*tool);
            if let Some(description) = row
                .get("config")
                .and_then(|config| config.get("description"))
                .and_then(Value::as_str)
                .filter(|description| !description.is_empty())
            {
                plan.mount_descriptions
                    .insert((*tool).to_owned(), description.to_owned());
            }
            continue;
        }
        // Root-registry rows (dsh `tool-registry-native` / `tool-registry-ptc`)
        // and the legacy synthetic presentation row.
        if id == "tool-registry-ptc" || name == "fr-agent-preset/registry-ptc" {
            plan.mode = Some("ptc");
            continue;
        }
        if id == "tool-registry-native" || name == "fr-agent-preset/registry-native" {
            plan.mode = Some("native");
            continue;
        }
        if name == PRESENTATION_PLUGIN_NAME || id == "tool-presentation" {
            if let Some(mode) = row.get("config").and_then(|config| config.get("mode")) {
                plan.mode = match mode.as_str() {
                    Some("ptc") => Some("ptc"),
                    Some("native") => Some("native"),
                    _ => plan.mode,
                };
            }
            continue;
        }
        // The search row's caps fact rides the fr-tools-builtin rows
        // (either the plain name or the id).
        if name == BUILTIN_PLUGIN_NAME && id == "tool-fs-search" {
            plan.sample_over_cap = row_sample_over_cap(row);
        }
        // The delegation rows' tool follows the row config (`toolName`):
        // the row id carries the fork mapping (tool-subagent-fork →
        // subagent_fork via the table), and a customized `toolName`
        // config names the delegation tool — an unmapped custom name
        // would make the whole restriction refuse, so read it.
        if name == SUBAGENT_PLUGIN_NAME
            && id != "tool-subagent-fork"
            && let Some(tool_name) = row
                .get("config")
                .and_then(|config| config.get("toolName"))
                .and_then(Value::as_str)
        {
            plan.allow.push(tool_name.to_owned());
            if row_model_discovery(row) {
                plan.allow.push("list_subagent_models".to_owned());
            }
            continue;
        }
        // The mapped tool names: the table lookup keys on the dsh row id
        // first (the fr lists keep the dsh ids), falling back to the
        // synthetic plugin names the restored rows carry. A row with no
        // mapping contributes nothing (the compaction/session rows).
        let mapped: RowTools = PRESET_TOOLS
            .iter()
            .find(|(row_id, _)| *row_id == id.as_str())
            .map(|(_, tools)| *tools)
            .or_else(|| match name.as_str() {
                CORDIS_PLUGIN_NAME => Some(&["cordis_inspect"][..]),
                _ => None,
            })
            .unwrap_or(&[]);
        let disabled: Vec<&str> = row_config_disabled_tools(row);
        for tool in mapped {
            if !disabled.contains(tool) {
                plan.allow.push((*tool).to_owned());
            }
        }
        if mapped.contains(&"subagent") && row_model_discovery(row) {
            plan.allow.push("list_subagent_models".to_owned());
        }
    }
}

/// Whether a dsh `tool-subagent` row registers `list_subagent_models`
/// (`modelDiscovery: true`; the retired `modelSelectionSettings` is
/// tolerated for pre-0.4 custom presets).
fn row_model_discovery(row: &Value) -> bool {
    let config = row.get("config");
    config
        .and_then(|config| config.get("modelDiscovery"))
        .and_then(Value::as_bool)
        == Some(true)
        || config
            .and_then(|config| config.get("modelSelectionSettings"))
            .and_then(Value::as_bool)
            == Some(true)
}

/// Applies one preset's plan over the wire faces (the executor's write
/// chain).
///
/// The faces: the persistent-shell mount, the restriction, the
/// presentation mode, and the search caps. Each face is a fire-and-forget
/// require whose failure is a stderr-visible diagnostic, never a
/// selection blocker — the durable selection record already committed, so
/// a tools-fabric hiccup must not orphan it (the dsh mount's audit-throw
/// face lands here as the session's preset being partially applied, which
/// the next mount repairs idempotently).
///
/// The payload shapes are the fr-tools/builtin service faces; `link` is
/// the executor's copied host vtable.
#[must_use]
pub fn apply_plan(
    link: &crate::plugin_shell::HostLink,
    agent: &str,
    plan: &ToolPlan,
) -> Vec<String> {
    let mut failures = Vec::new();
    // The additive face: sync the session overlay to the preset's
    // persistent-shell rows (dsh mounts the group into the agent scope;
    // an empty list clears a prior selection's overlay). Mounting first
    // keeps the restriction's global view untouched — the scoped name is
    // the session's own layer, exempt from the inherited-global filter.
    if let Err(error) = sync_persistent_shell(link, agent, &plan.mounts, &plan.mount_descriptions) {
        failures.push(format!("persistentShell: {error}"));
    }
    // The restriction: hide only the managed builtin globals this preset
    // did not select. The `managed` set scopes the allow axis; external
    // globals (MCP tools, MCP resource tools, user-inserted plugin tools)
    // pass it and stay visible like dsh's inherited root tools, including
    // late MCP reconnect/`tools/list_changed` registrations.
    let restrict = preset_restriction(agent, plan);
    if let Err(error) = require_tools(link, fr_wire::services::tools::METHOD_RESTRICT, &restrict) {
        failures.push(format!("restrict: {error}"));
    }
    // The root registry selection: every preset re-selects its root
    // (the native root when no root row is declared), replacing a prior
    // preset's selection.
    let kind = plan.mode.unwrap_or("native");
    let root = json!({ "agent": agent, "kind": kind, "replace": true });
    if let Err(error) = require_tools(link, fr_wire::services::tools::METHOD_SET_ROOT, &root) {
        failures.push(format!("setRoot: {error}"));
    }
    // The search caps (only when the preset row carries the fact).
    if let Some(sample) = plan.sample_over_cap {
        let caps = json!({
            "agent": agent,
            "sampleOverCapGlobResults": sample,
        });
        if let Err(error) = link.require(
            fr_wire::services::builtin::SERVICE_NAME,
            fr_wire::services::builtin::METHOD_SEARCH_CAPS,
            serde_json::to_vec(&caps).unwrap_or_default().as_slice(),
        ) {
            failures.push(format!("searchCaps: {error}"));
        }
    }
    failures
}

/// Builds the preset's restriction payload: the row-driven allow list
/// scoped to the preset-managed builtin set. External/dynamic globals are
/// outside `managed`, so MCP tools, MCP resource tools, and user-inserted
/// plugin tools stay inherited like dsh's root globals; late dynamic
/// registrations are admitted by the same rule without re-listing.
fn preset_restriction(agent: &str, plan: &ToolPlan) -> Value {
    json!({
        "agent": agent,
        "allow": plan.allow,
        "managed": PRESET_MANAGED_TOOLS.as_slice(),
    })
}

/// One tools-fabric require over the copied vtable (the JSON encode +
/// fire-and-forget shape; the reply is informational).
fn require_tools(
    link: &crate::plugin_shell::HostLink,
    method: u32,
    payload: &Value,
) -> Result<(), String> {
    let bytes = serde_json::to_vec(payload).map_err(|error| error.to_string())?;
    link.require(fr_wire::services::tools::SERVICE_NAME, method, &bytes)
        .map(|_| ())
}

/// One builtin-tools require over the copied vtable (the executor's
/// domain-service face: the persistent-shell registration documents).
fn require_builtin(
    link: &crate::plugin_shell::HostLink,
    method: u32,
    payload: &Value,
) -> Result<Value, String> {
    let bytes = serde_json::to_vec(payload).map_err(|error| error.to_string())?;
    let reply = link.require(fr_wire::services::builtin::SERVICE_NAME, method, &bytes)?;
    serde_json::from_slice(&reply).map_err(|error| format!("builtin-tools reply: {error}"))
}

/// Clears the session overlay's persistent-shell registrations (the
/// preset-switch and session-disposed arm). Unknown ids are the tools
/// face's `removed: false` no-op, so the clear is idempotent.
pub(crate) fn clear_persistent_shell(
    link: &crate::plugin_shell::HostLink,
    agent: &str,
) -> Result<(), String> {
    for name in ["bash", "pwsh"] {
        clear_one(link, agent, name)
            .map_err(|error| format!("scoped {name} unregister failed: {error}"))?;
    }
    Ok(())
}

/// Installs one preset's persistent-shell rows into the session overlay
/// (the dsh preset subtree's additive face), replacing any prior mount.
///
/// The builtin face only builds the registration documents; this executor
/// performs the clear/register writes itself. Keeping the require chain
/// flat (preset → builtin, preset → tools) is deliberate: a nested
/// builtin → tools require trips dougong's cross-instance reentrancy
/// guard when driver mounts run concurrently (the 2026-12-10 cordis
/// mount receipt).
fn sync_persistent_shell(
    link: &crate::plugin_shell::HostLink,
    agent: &str,
    tools: &[&'static str],
    descriptions: &BTreeMap<String, String>,
) -> Result<(), String> {
    clear_persistent_shell(link, agent)?;
    if tools.is_empty() {
        return Ok(());
    }
    let reply = require_builtin(
        link,
        fr_wire::services::builtin::METHOD_PERSISTENT_SHELL_REGISTRATIONS,
        &json!({
            "agent": agent,
            "tools": tools,
            "descriptions": descriptions,
        }),
    )?;
    let registrations = reply
        .get("registrations")
        .and_then(Value::as_array)
        .ok_or_else(|| "persistent-shell reply carried no registrations".to_owned())?;
    let mut registered: Vec<String> = Vec::new();
    for registration in registrations {
        let name = registration
            .get("name")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_owned();
        if let Err(error) = require_tools(
            link,
            fr_wire::services::tools::METHOD_REGISTER,
            registration,
        ) {
            for prior in &registered {
                let _ = clear_one(link, agent, prior);
            }
            return Err(format!("persistent {name} registration failed: {error}"));
        }
        registered.push(name);
    }
    Ok(())
}

/// Detaches one scoped registration by name (the rollback arm).
fn clear_one(link: &crate::plugin_shell::HostLink, agent: &str, name: &str) -> Result<(), String> {
    let payload = json!({ "id": format!("{agent}\u{0}{name}") });
    require_tools(link, fr_wire::services::tools::METHOD_UNREGISTER, &payload)
}

/// The driver-mount face (the dsh `composeAgent` setup's
/// `presets.mount`).
///
/// Resolves the session's selected preset from the `agentPreset`
/// projection and applies its plan idempotently. Called at every
/// session-driver creation, so a resumed session re-mounts after a
/// process restart (the dsh per-instantiation mount face). Absent
/// projections and unknown ids degrade to the plain native session —
/// every legacy session (no preset recorded) must boot unchanged.
///
/// Returns the diagnostics (empty on success; each entry is a
/// stderr-visible line the operator reads).
pub fn mount_for_session(
    link: &crate::plugin_shell::HostLink,
    agent: &str,
    registry: &Registry,
) -> Vec<String> {
    // The projection read rides the executor's own seams.
    let Some(selected) = read_agent_preset(link, agent) else {
        return Vec::new();
    };
    let Ok(definition) = registry.resolve(Some(selected.as_str())) else {
        return vec![format!(
            "agent-preset: session \"{agent}\" names unknown preset \"{selected}\"; mounting skipped"
        )];
    };
    // The broken guard rides the select face; the mount enforces the
    // same judgment. A broken definition (failed entry audit, duplicate
    // id) compiles to a degenerate plan — an empty allow list would
    // strip every global tool from the session, so refuse the mount the
    // way select refuses the selection.
    if let Some(broken) = &definition.broken {
        return vec![format!(
            "agent-preset: session \"{agent}\" names broken preset \"{selected}\" ({broken}); mounting skipped"
        )];
    }
    let plan = tool_plan(&definition.plugins);
    apply_plan(link, agent, &plan)
}

/// The mount reply's projection read (the public wrapper; the reply
/// names the preset so the driver logs what a session runs under).
#[must_use]
pub fn read_agent_preset_public(
    link: &crate::plugin_shell::HostLink,
    agent: &str,
) -> Option<String> {
    read_agent_preset(link, agent)
}

/// Reads one session's `agentPreset`: the projection's selected state, or —
/// when the projection has no cell for a freshly-created live session that
/// has not materialized to disk yet — the session header's `agentPreset`
/// (the projection's own documented `header-init` semantics: `init: header
/// => header.agentPreset ?? null`). A web create is live-and-unmaterialized
/// at driver-mount time, so the projection's cold read misses it; without
/// the header fallback the mount would skip the preset and the session would
/// run plain native while its header and the create reply both claim the
/// preset (the 2026-11-29 9i same-process e2e surfaced this).
fn read_agent_preset(link: &crate::plugin_shell::HostLink, agent: &str) -> Option<String> {
    let payload = json!({ "id": agent, "key": crate::plugin_shell::AGENT_PRESET_KEY });
    let bytes = serde_json::to_vec(&payload).ok()?;
    if let Ok(reply) = link.require(
        fr_wire::services::session_projections::SERVICE_NAME,
        fr_wire::services::session_projections::METHOD_STATE_OF,
        &bytes,
    ) && let Ok(parsed) = serde_json::from_slice::<Value>(&reply)
        && let Some(state) = parsed
            .get("state")
            .and_then(Value::as_str)
            .filter(|state| !state.is_empty())
    {
        return Some(state.to_owned());
    }
    read_agent_preset_from_header(link, agent)
}

/// The header fallback for [`read_agent_preset`]: the live session read's
/// `header.agentPreset` (the create-carried preset the projection's fold
/// seeds from). The live read (method 9) serves both materialized and
/// created-but-unmaterialized sessions, so it covers the mount-time window.
fn read_agent_preset_from_header(
    link: &crate::plugin_shell::HostLink,
    agent: &str,
) -> Option<String> {
    let payload = json!({ "id": agent, "from": 0, "to": 0 });
    let bytes = serde_json::to_vec(&payload).ok()?;
    let reply = link
        .require(
            fr_wire::services::session_persistence::SERVICE_NAME,
            fr_wire::services::session_persistence::METHOD_SESSION_READ,
            &bytes,
        )
        .ok()?;
    let parsed: Value = serde_json::from_slice(&reply).ok()?;
    parsed
        .get("header")
        .and_then(|header| header.get("agentPreset"))
        .and_then(Value::as_str)
        .filter(|preset| !preset.is_empty())
        .map(str::to_owned)
}

/// The four preset ids the executor's consistency tests walk (the dsh
/// web-app roster).
pub const PRESET_IDS: [&str; 4] = ["standard", "ptc", "minimal", "cordis"];

/// The consistency pin's raw material: one definition's plan (tests read
/// through the registry's `set_for_test` shell).
#[must_use]
pub fn plan_of(definition: &PresetDefinition) -> ToolPlan {
    tool_plan(&definition.plugins)
}

#[cfg(test)]
mod tests {
    use super::{PRESENTATION_PLUGIN_NAME, PRESET_IDS, PRESET_TOOLS, ToolPlan, tool_plan};
    use std::collections::BTreeMap;

    use serde_json::{Value, json};

    /// The four dsh preset lists as the fr presets.yml composes them
    /// (the registry's readDocument payloads; the test reads the same
    /// rows the production registry serves).
    fn plugins_of(preset: &str) -> Value {
        let yaml = include_str!("../../fr-config/src/bundles/web/presets.yml");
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
        // The dsh ptc preset disables workflow-ptc and tool-workflow, so
        // its allow set is standard's minus the workflow tool.
        let standard = tool_plan(&plugins_of("standard"));
        let mut expected = standard.allow;
        expected.retain(|name| name != "workflow");
        assert_eq!(plan.allow, expected);
        assert!(!plan.allow.contains(&"workflow".to_owned()));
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
    fn cordis_adds_the_inspect_pair() {
        let plan = tool_plan(&plugins_of("cordis"));
        let standard = tool_plan(&plugins_of("standard"));
        // The dsh Creator preset carries no `tool-document` row: its allow
        // set is standard minus the three Office tools plus cordis_inspect.
        assert_eq!(
            plan.allow.len(),
            standard.allow.len() - 3 + 1,
            "cordis differs from standard by the Office tools and cordis_inspect"
        );
        assert!(plan.allow.iter().all(|name| {
            (standard.allow.contains(name) && !name.starts_with("document_"))
                || name == "cordis_inspect"
        }));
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
        let patch = include_str!("../../../example/patch/fr.patch.tui-full.example.yml");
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
    /// leaf row the four preset lists carry MUST have a `PRESET_TOOLS`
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
            include_str!("../../fr-config/src/bundles/web/presets.yml"),
            include_str!("../../fr-config/src/bundles/tui/presets.yml"),
        ] {
            let layers: Vec<Value> = serde_yaml_ng::from_str(yaml).expect("presets parse");
            for layer in &layers {
                let Some(entries) = layer.get("insert").and_then(Value::as_array) else {
                    continue;
                };
                for entry in entries {
                    if let Some(plugins) =
                        entry.get("config").and_then(|config| config.get("plugins"))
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
}
