//! Cross-plugin service-face contracts.
//!
//! Every dougong service name and method selector plugins call across
//! the dynamic channel (PRD 4.4: the shared wire shapes live in this
//! pure serde library, each artifact linking its own copy).
//!
//! Batch 2a placement judgment: plugin crates' shells export one
//! `DOUGONG_PLUGIN_EXPORTS` symbol each, and a test binary linking two
//! plugin rlibs collides on it at link time — so consumers share the
//! face constants through this shell-free library instead of importing
//! them from the owning crates' modules. Every owning crate pins its
//! local selectors against this table in its own tests (the safe
//! direction: one plugin crate plus this library, never two plugin
//! crates in one link).

pub mod tui_view;

#[path = "services/agent.rs"]
mod agent_family;
pub use agent_family::{
    agent, agent_default_model, approval, builtin, commands, goals, hooks_claude_code, hooks_codex,
    lsp, lsp_stdio, plan_mode, session_persistence, session_query, skills, system_prompt, tools,
    user_questions, webhook_github, webhook_runtime, working_directory, worktrees,
};

#[path = "services/session.rs"]
mod session_family;
pub use session_family::{
    attachments, compaction, credentials, fs, jobs, llm, llm_anthropic, llm_deepseek, llm_openai,
    permission_presets, sandbox, sandbox_policy, session_auto_resume, session_data, session_folds,
    session_projections, session_search, session_stats, session_title, shell, spill_store,
    storage_domain, subprocess, terminals, terminals_browser, time_context, token_meter,
};

#[path = "services/mcp.rs"]
mod mcp_family;
pub use mcp_family::{mcp, mcp_manager, mcp_resources};

#[path = "services/ide.rs"]
mod ide_family;
pub use ide_family::ide;

#[path = "services/web.rs"]
mod web_family;
pub use web_family::{
    connection, remote_access, settings, typert_gateway, web_api, web_app, web_server, workspace,
    workspace_files,
};

#[path = "services/misc.rs"]
mod misc_family;
pub use misc_family::{
    agent_presets, auxiliary_model, document_tools, events, exec_host, exec_host_policy,
    forwarded_events, fs_ssh, message_feedback, office_kit, plugin_inventory, plugin_manager,
    ptc_runtime, sandbox_ssh, schedule, session_environment, session_feedback, skill_office, ssh,
    subagent_external, subagents, subprocess_ssh, workflow, workflow_library, workflow_tool,
    workspace_changes,
};

/// The host assembly reconcile request event name (waterfall, fr-internal).
///
/// A plugin that edited the profile patch dispatches it from a plugin-owned
/// thread; the host bridge recomposes and reconciles the live tree, answering
/// the settled chain value (`{"inserted": [...], ...}`).
pub const ASSEMBLY_RECONCILE_EVENT: &str = "fr/assembly/reconcile";

/// The `web/connection/attach` event name.
///
/// `fr-web` emits it once after every row commits, so `fr-web-connection` can
/// `grant` its endpoints to the now-committed `webServer` owner — the
/// activation-time lazy wiring the W0 descriptor pins without a static inject
/// edge.
pub const WEB_ATTACH_EVENT: &str = "web/connection/attach";

/// The `web/exit` event name: the web entry's process-exit request lane.
///
/// The `--help` path prints the web flag family and asks the host to exit 0
/// without binding a port; the host's exit watcher forwards the `{"code": N}`
/// payload to the serve loop (the `headless/exit` precedent).
pub const WEB_EXIT_EVENT: &str = "web/exit";

/// The `web/runtime/ready` event name: the connection row announces the
/// authenticated launch URL once it owns the secret, the scheme, and the
/// advertised surface.
///
/// The carrier (`fr-web`) listens and prints the URL line, runs the exposure
/// warning and `FR_WEB_URL` registration, and hands the URL to the browser.
/// Direction matters: the carrier declares zero static inject, so it can never
/// require `connection` from inside its own activation frame while that row
/// holds its attach frame (`reentrancy_cycle`, measured `44 -> 21 -> 44`).
/// Payload: `{authenticatedUrl, advertisedRoot}`.
pub const WEB_RUNTIME_READY_EVENT: &str = "web/runtime/ready";

/// The `web/api/attach` event name.
///
/// `fr-web` emits it once after every row commits (the W1-b
/// `web/connection/attach` precedent), so `fr-web-api` can register its exact
/// routes on the now-committed `webServer` owner — the activation-time lazy
/// wiring the W0 descriptor pins without a static `webServer` edge.
pub const WEB_API_ATTACH_EVENT: &str = "web/api/attach";

/// One endpoint kind of the hub's allocated tool-routing triple (the
/// `kind` label on [`mcp_resources::EVENT_TOOLS_ROUTE`]).
///
/// The hub frames one label per dispatch and every connection shell
/// classifies it: an absent or unrecognized label is refused instead of
/// falling through to a tool call, so a damaged frame — or a future fourth
/// endpoint a peer sends first — can never execute a tool.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum McpRouteKind {
    /// The tool body call (the frame's `{"call": WireExecution}`).
    Execute,
    /// The result render (`{"args", "value"}` into content blocks).
    Render,
    /// The admission projection (`{"call", "result"}`).
    ProjectContent,
}

impl McpRouteKind {
    /// The label the hub writes into the routing frame.
    #[must_use]
    pub const fn label(self) -> &'static str {
        match self {
            Self::Execute => "execute",
            Self::Render => "render",
            Self::ProjectContent => "project-content",
        }
    }

    /// Classifies one framed label; `None` for an absent or unknown one.
    #[must_use]
    pub fn from_label(label: Option<&str>) -> Option<Self> {
        match label {
            Some("execute") => Some(Self::Execute),
            Some("render") => Some(Self::Render),
            Some("project-content") => Some(Self::ProjectContent),
            _ => None,
        }
    }
}

#[cfg(test)]
mod tests;
