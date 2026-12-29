// Rust guideline compliant 2026-10-29
//! The `'builtin-tools'` wire service: the two shell tools' endpoint
//! faces over one export table (dsh tool objects endpoint-ized through
//! the fr-tools register face, the Q101A-prime seam-host judgment).
//!
//! Method selectors: 0 describe; bash 1 execute / 2 render /
//! 3 presentCall / 4 presentResult; pwsh 11-14; the web pair
//! 174-183; 900 the `workingDirectory` projection fold. The execute frames follow the
//! fr-tools body protocol (`{call}` in, `{value}|{error}` out); the
//! projection frames follow the register-wire projector protocol
//! (`{args, value}` / `{args, result}` in, the view out).

use std::sync::Arc;

use serde_json::{Value, json};

use crate::render;
use crate::shell_env::ShellEnvRegistry;
use crate::tools;

mod plan;
pub(crate) mod sidechat;

/// The service name this face provides.
pub const SERVICE_NAME: &str = "builtin-tools";

/// The dylib artifact's plugin name.
pub const PLUGIN_NAME: &str = "fr-tools-builtin";

/// Method selector: the shell metadata.
pub const METHOD_DESCRIBE: u32 = 0;
/// Method selector: the bash tool body.
pub const METHOD_BASH_EXECUTE: u32 = 1;
/// Method selector: the bash render projection.
pub const METHOD_BASH_RENDER: u32 = 2;
/// Method selector: the bash pending-call presentation.
pub const METHOD_BASH_PRESENT_CALL: u32 = 3;
/// Method selector: the bash completed-result presentation.
pub const METHOD_BASH_PRESENT_RESULT: u32 = 4;
/// Method selector: the pwsh tool body.
pub const METHOD_PWSH_EXECUTE: u32 = 11;
/// Method selector: the pwsh render projection.
pub const METHOD_PWSH_RENDER: u32 = 12;
/// Method selector: the pwsh pending-call presentation.
pub const METHOD_PWSH_PRESENT_CALL: u32 = 13;
/// Method selector: the pwsh completed-result presentation.
pub const METHOD_PWSH_PRESENT_RESULT: u32 = 14;
/// Method selector: the shared `{cwd}` presentation metadata (dsh
/// `output.presentationMeta`; both twins project the same shape).
pub const METHOD_PRESENTATION_META: u32 = 5;
/// Method selector: the read tool body.
pub const METHOD_READ_EXECUTE: u32 = 20;
/// Method selector: the read render projection.
pub const METHOD_READ_RENDER: u32 = 21;
/// Method selector: the read pending-call presentation.
pub const METHOD_READ_PRESENT_CALL: u32 = 22;
/// Method selector: the read completed-result presentation.
pub const METHOD_READ_PRESENT_RESULT: u32 = 23;
/// Method selector: the read presentation metadata.
pub const METHOD_READ_PRESENTATION_META: u32 = 24;
/// Method selector: the write tool body.
pub const METHOD_WRITE_EXECUTE: u32 = 30;
/// Method selector: the write render projection.
pub const METHOD_WRITE_RENDER: u32 = 31;
/// Method selector: the write pending-call presentation.
pub const METHOD_WRITE_PRESENT_CALL: u32 = 32;
/// Method selector: the write completed-result presentation.
pub const METHOD_WRITE_PRESENT_RESULT: u32 = 33;
/// Method selector: the write presentation metadata.
pub const METHOD_WRITE_PRESENTATION_META: u32 = 34;
/// Method selector: the edit tool body.
pub const METHOD_EDIT_EXECUTE: u32 = 40;
/// Method selector: the edit render projection.
pub const METHOD_EDIT_RENDER: u32 = 41;
/// Method selector: the edit pending-call presentation.
pub const METHOD_EDIT_PRESENT_CALL: u32 = 42;
/// Method selector: the edit completed-result presentation.
pub const METHOD_EDIT_PRESENT_RESULT: u32 = 43;
/// Method selector: the edit presentation metadata.
pub const METHOD_EDIT_PRESENTATION_META: u32 = 44;
/// Method selector: the `read_image` tool body.
pub const METHOD_READ_IMAGE_EXECUTE: u32 = 50;
/// Method selector: the `read_image` content projection (the dsh
/// `output.render`).
pub const METHOD_READ_IMAGE_RENDER: u32 = 51;
/// Method selector: the `read_image` pending-call presentation.
pub const METHOD_READ_IMAGE_PRESENT_CALL: u32 = 52;
/// Method selector: the `read_image` presentation metadata (the
/// resolved path only).
pub const METHOD_READ_IMAGE_PRESENTATION_META: u32 = 53;
/// Method selector: the glob tool body.
pub const METHOD_GLOB_EXECUTE: u32 = 60;
/// Method selector: the glob render projection.
pub const METHOD_GLOB_RENDER: u32 = 61;
/// Method selector: the glob pending-call presentation.
pub const METHOD_GLOB_PRESENT_CALL: u32 = 62;
/// Method selector: the glob completed-result presentation.
pub const METHOD_GLOB_PRESENT_RESULT: u32 = 63;
/// Method selector: the glob presentation metadata.
pub const METHOD_GLOB_PRESENTATION_META: u32 = 64;
/// Method selector: the glob capped-result spill listener (the
/// post-execute CPS arm).
pub const METHOD_GLOB_SPILL: u32 = 65;
/// Method selector: the grep tool body.
pub const METHOD_GREP_EXECUTE: u32 = 70;
/// Method selector: the grep render projection.
pub const METHOD_GREP_RENDER: u32 = 71;
/// Method selector: the grep pending-call presentation.
pub const METHOD_GREP_PRESENT_CALL: u32 = 72;
/// Method selector: the grep completed-result presentation.
pub const METHOD_GREP_PRESENT_RESULT: u32 = 73;
/// Method selector: the grep presentation metadata.
pub const METHOD_GREP_PRESENTATION_META: u32 = 74;
/// Method selector: the grep capped-result spill listener (the
/// post-execute CPS arm).
pub const METHOD_GREP_SPILL: u32 = 75;
/// Method selector: the glob per-session description (the over-cap page a
/// session's search caps select).
pub const METHOD_GLOB_DESCRIBE: u32 = 76;
/// Method selector: the per-session search-caps write (the preset
/// executor's `sampleOverCapGlobResults` face; the dsh preset row's
/// one config fact that varies the observable search behavior).
pub const METHOD_SEARCH_CAPS: u32 = 77;
/// Method selector: one agent's persistent-shell registration documents
/// (the preset executor's additive mount face).
///
/// The dsh preset subtree's persistent twins are projected onto fr's
/// per-session registry overlay; the caller performs the write.
pub const METHOD_PERSISTENT_SHELL_REGISTRATIONS: u32 = 78;
/// Method selector: the `str_replace_editor` tool body.
pub const METHOD_STR_REPLACE_EDITOR_EXECUTE: u32 = 80;
/// Method selector: the `str_replace_editor` render projection.
pub const METHOD_STR_REPLACE_EDITOR_RENDER: u32 = 81;
/// Method selector: the `str_replace_editor` pending-call presentation.
pub const METHOD_STR_REPLACE_EDITOR_PRESENT_CALL: u32 = 82;
/// Method selector: the todo tool body.
pub const METHOD_TODO_EXECUTE: u32 = 90;
/// Method selector: the todo render projection.
pub const METHOD_TODO_RENDER: u32 = 91;
/// Method selector: the todo pending-call presentation.
pub const METHOD_TODO_PRESENT_CALL: u32 = 92;
/// Method selector: the `todos` projection fold (the non-tool band; the
/// `workingDirectory` fold rides 900).
pub const METHOD_TODOS_FOLD: u32 = 901;
/// Method selector: the `get_goal` tool body.
pub const METHOD_GET_GOAL_EXECUTE: u32 = 93;
/// Method selector: the `get_goal` render projection.
pub const METHOD_GET_GOAL_RENDER: u32 = 94;
/// Method selector: the `get_goal` pending-call presentation.
pub const METHOD_GET_GOAL_PRESENT_CALL: u32 = 95;
/// Method selector: the `create_goal` tool body.
pub const METHOD_CREATE_GOAL_EXECUTE: u32 = 96;
/// Method selector: the `create_goal` render projection.
pub const METHOD_CREATE_GOAL_RENDER: u32 = 97;
/// Method selector: the `create_goal` pending-call presentation.
pub const METHOD_CREATE_GOAL_PRESENT_CALL: u32 = 98;
/// Method selector: the `update_goal` tool body.
pub const METHOD_UPDATE_GOAL_EXECUTE: u32 = 99;
/// Method selector: the `update_goal` render projection.
pub const METHOD_UPDATE_GOAL_RENDER: u32 = 100;
/// Method selector: the `update_goal` pending-call presentation.
pub const METHOD_UPDATE_GOAL_PRESENT_CALL: u32 = 101;
/// Method selector: the `goal` projection fold (the non-tool band;
/// the `todos` fold rides 901).
pub const METHOD_GOAL_FOLD: u32 = 902;
/// Method selector: the `userQuestions` projection fold.
pub const METHOD_USER_QUESTIONS_FOLD: u32 = 903;
/// Method selector: the `plan` projection fold.
pub const METHOD_PLAN_FOLD: u32 = 904;
/// Method selector: the dynamic `plan:policy` section text endpoint.
pub const METHOD_PLAN_POLICY_SECTION: u32 = 905;
/// Method selector: the `todos` projection's wire view (`{state}` →
/// `{value}`); the unit's wire value is the fold state itself.
pub const METHOD_TODOS_VIEW: u32 = 921;
/// Method selector: the `goal` projection's wire view (the unit's
/// `current` projection, or null).
pub const METHOD_GOAL_VIEW: u32 = 922;
/// Method selector: the `userQuestions` projection's wire view (the
/// unit's `questions` view).
pub const METHOD_USER_QUESTIONS_VIEW: u32 = 923;
/// Method selector: the `plan` projection's wire view (`{active,
/// pending}`).
pub const METHOD_PLAN_VIEW: u32 = 924;
/// Method selector: the dynamic `plan:status` section text endpoint.
pub const METHOD_PLAN_STATUS_SECTION: u32 = 925;
/// Method selector: the dynamic `sidechat:policy` section text endpoint.
pub const METHOD_SIDECHAT_POLICY_SECTION: u32 = 926;
/// Method selector: the dynamic `sidechat:policy` replacement-notice
/// endpoint (the retirement notice for non-side sessions).
pub const METHOD_SIDECHAT_REPLACEMENT_SECTION: u32 = 927;
/// Method selector: the `sideConversations` projection's wire view (the
/// source's used side conversation ids).
pub const METHOD_SIDE_CONVERSATIONS_VIEW: u32 = 928;
/// The `sidechat:policy` section name (dsh `SIDECHAT_SECTION_NAME`).
pub const SIDECHAT_SECTION_NAME: &str = "sidechat:policy";
/// The `sidechat:policy` text (dsh 0.4.0 `client-ui-sidechat/src/policy.ts`
/// source-verbatim; the 0.4.0 extraction anchor moves in Phase 12).
pub const SIDECHAT_POLICY_TEXT: &str = "This is a side conversation forked from the main conversation at the point above.\nMessages and tool calls here do not appear in the main conversation, though workspace edits affect the shared files.\nAnswer the user's side question directly using read-only inspection by default; do not modify files or run mutating commands unless the user explicitly asks.";
/// The `sidechat:policy` retirement notice (dsh 0.4.0 `policy.ts`
/// source-verbatim).
pub const RETIREMENT_TEXT: &str = "The earlier side-conversation read-only default no longer applies; handle requests under this session's normal permissions and instructions.";
/// Method selector: the `job_output` tool body.
pub const METHOD_JOB_OUTPUT_EXECUTE: u32 = 102;
/// Method selector: the `job_output` render projection.
pub const METHOD_JOB_OUTPUT_RENDER: u32 = 103;
/// Method selector: the `job_output` pending-call presentation.
pub const METHOD_JOB_OUTPUT_PRESENT_CALL: u32 = 104;
/// Method selector: the `job_list` tool body.
pub const METHOD_JOB_LIST_EXECUTE: u32 = 105;
/// Method selector: the `job_list` render projection.
pub const METHOD_JOB_LIST_RENDER: u32 = 106;
/// Method selector: the `job_list` pending-call presentation.
pub const METHOD_JOB_LIST_PRESENT_CALL: u32 = 107;
/// Method selector: the `job_kill` tool body.
pub const METHOD_JOB_KILL_EXECUTE: u32 = 108;
/// Method selector: the `job_kill` render projection.
pub const METHOD_JOB_KILL_RENDER: u32 = 109;
/// Method selector: the `job_kill` pending-call presentation.
pub const METHOD_JOB_KILL_PRESENT_CALL: u32 = 110;
/// Method selector: the `job_output` finalize listener (the post-execute
/// CPS arm; the dsh `finalizeContent` carrier).
pub const METHOD_JOB_OUTPUT_FINALIZE: u32 = 111;
/// Method selector: the `job_kill` finalize listener (the post-execute
/// CPS arm; the dsh `finalizeContent` carrier).
pub const METHOD_JOB_KILL_FINALIZE: u32 = 112;
/// Method selector: the `schedule_create` tool body.
pub const METHOD_SCHEDULE_CREATE_EXECUTE: u32 = 113;
/// Method selector: the `schedule_create` render projection.
pub const METHOD_SCHEDULE_CREATE_RENDER: u32 = 114;
/// Method selector: the `schedule_create` pending-call presentation.
pub const METHOD_SCHEDULE_CREATE_PRESENT_CALL: u32 = 115;
/// Method selector: the `schedule_list` tool body.
pub const METHOD_SCHEDULE_LIST_EXECUTE: u32 = 116;
/// Method selector: the `schedule_list` render projection.
pub const METHOD_SCHEDULE_LIST_RENDER: u32 = 117;
/// Method selector: the `schedule_list` pending-call presentation.
pub const METHOD_SCHEDULE_LIST_PRESENT_CALL: u32 = 118;
/// Method selector: the `schedule_delete` tool body.
pub const METHOD_SCHEDULE_DELETE_EXECUTE: u32 = 119;
/// Method selector: the `schedule_delete` render projection.
pub const METHOD_SCHEDULE_DELETE_RENDER: u32 = 120;
/// Method selector: the `schedule_delete` pending-call presentation.
pub const METHOD_SCHEDULE_DELETE_PRESENT_CALL: u32 = 121;
/// Method selector: the `schedule_update` tool body.
pub const METHOD_SCHEDULE_UPDATE_EXECUTE: u32 = 122;
/// Method selector: the `schedule_update` render projection.
pub const METHOD_SCHEDULE_UPDATE_RENDER: u32 = 123;
/// Method selector: the `schedule_update` pending-call presentation.
pub const METHOD_SCHEDULE_UPDATE_PRESENT_CALL: u32 = 124;

/// Method selector: the `ask_user_question` tool body (dsh
/// `tool-ask-user`; the blocking legacy default).
pub const METHOD_ASK_EXECUTE: u32 = 125;
/// Method selector: the `ask_user_question` render projection.
pub const METHOD_ASK_RENDER: u32 = 126;
/// Method selector: the `exit_plan_mode` tool body (the plan-mode
/// controller's tool).
pub const METHOD_EXIT_PLAN_EXECUTE: u32 = 128;
/// Method selector: the `exit_plan_mode` render projection.
pub const METHOD_EXIT_PLAN_RENDER: u32 = 129;
/// Method selector: the `exit_plan_mode` pending-call presentation.
pub const METHOD_EXIT_PLAN_PRESENT_CALL: u32 = 130;
/// Method selector: the `exit_plan_mode` result presentation.
pub const METHOD_EXIT_PLAN_PRESENT_RESULT: u32 = 131;

/// The `session_search` execute endpoint.
pub const METHOD_SESSION_SEARCH_EXECUTE: u32 = 132;
/// The `session_search` render endpoint.
pub const METHOD_SESSION_SEARCH_RENDER: u32 = 133;
/// The `session_search` present-call endpoint.
pub const METHOD_SESSION_SEARCH_PRESENT_CALL: u32 = 134;
/// The `session_event_search` execute endpoint.
pub const METHOD_SESSION_EVENT_SEARCH_EXECUTE: u32 = 135;
/// The `session_event_search` render endpoint.
pub const METHOD_SESSION_EVENT_SEARCH_RENDER: u32 = 136;
/// The `session_event_search` present-call endpoint.
pub const METHOD_SESSION_EVENT_SEARCH_PRESENT_CALL: u32 = 137;
/// The `session_trace` execute endpoint.
pub const METHOD_SESSION_TRACE_EXECUTE: u32 = 138;
/// The `session_trace` render endpoint.
pub const METHOD_SESSION_TRACE_RENDER: u32 = 139;
/// The `session_trace` present-call endpoint.
pub const METHOD_SESSION_TRACE_PRESENT_CALL: u32 = 140;
/// The `session_event_trace` execute endpoint.
pub const METHOD_SESSION_EVENT_TRACE_EXECUTE: u32 = 141;
/// The `session_event_trace` render endpoint.
pub const METHOD_SESSION_EVENT_TRACE_RENDER: u32 = 142;
/// The `session_event_trace` present-call endpoint.
pub const METHOD_SESSION_EVENT_TRACE_PRESENT_CALL: u32 = 143;
/// The `session_event_read` execute endpoint.
pub const METHOD_SESSION_EVENT_READ_EXECUTE: u32 = 144;
/// The `session_event_read` render endpoint.
pub const METHOD_SESSION_EVENT_READ_RENDER: u32 = 145;
/// The `session_event_read` present-call endpoint.
pub const METHOD_SESSION_EVENT_READ_PRESENT_CALL: u32 = 146;
/// The `'session-query'` service face's observe selector (the fr-wire
/// constant mirrors; the headless adoptability read).
pub const METHOD_SESSION_QUERY_OBSERVE: u32 = fr_wire::services::session_query::METHOD_OBSERVE;

/// The `terminal_send` execute endpoint.
pub const METHOD_TERMINAL_SEND_EXECUTE: u32 = 147;
/// The `terminal_send` render endpoint.
pub const METHOD_TERMINAL_SEND_RENDER: u32 = 148;
/// The `terminal_send` present-call endpoint.
pub const METHOD_TERMINAL_SEND_PRESENT_CALL: u32 = 149;
/// The `terminal_send` result-presentation endpoint.
pub const METHOD_TERMINAL_SEND_PRESENT_RESULT: u32 = 150;
/// The `terminal_send` presentation-metadata endpoint.
pub const METHOD_TERMINAL_SEND_PRESENTATION_META: u32 = 151;
/// The `terminal_open` execute endpoint.
pub const METHOD_TERMINAL_OPEN_EXECUTE: u32 = 152;
/// The `terminal_open` render endpoint.
pub const METHOD_TERMINAL_OPEN_RENDER: u32 = 153;
/// The `terminal_open` present-call endpoint.
pub const METHOD_TERMINAL_OPEN_PRESENT_CALL: u32 = 154;
/// The `terminal_read` execute endpoint.
pub const METHOD_TERMINAL_READ_EXECUTE: u32 = 155;
/// The `terminal_read` render endpoint.
pub const METHOD_TERMINAL_READ_RENDER: u32 = 156;
/// The `terminal_read` present-call endpoint.
pub const METHOD_TERMINAL_READ_PRESENT_CALL: u32 = 157;
/// The `terminal_signal` execute endpoint.
pub const METHOD_TERMINAL_SIGNAL_EXECUTE: u32 = 158;
/// The `terminal_signal` render endpoint.
pub const METHOD_TERMINAL_SIGNAL_RENDER: u32 = 159;
/// The `terminal_signal` present-call endpoint.
pub const METHOD_TERMINAL_SIGNAL_PRESENT_CALL: u32 = 160;
/// The `terminal_close` execute endpoint.
pub const METHOD_TERMINAL_CLOSE_EXECUTE: u32 = 161;
/// The `terminal_close` render endpoint.
pub const METHOD_TERMINAL_CLOSE_RENDER: u32 = 162;
/// The `terminal_close` present-call endpoint.
pub const METHOD_TERMINAL_CLOSE_PRESENT_CALL: u32 = 163;
/// The `terminal_list` execute endpoint.
pub const METHOD_TERMINAL_LIST_EXECUTE: u32 = 164;
/// The `terminal_list` render endpoint.
pub const METHOD_TERMINAL_LIST_RENDER: u32 = 165;
/// The `terminal_list` present-call endpoint.
pub const METHOD_TERMINAL_LIST_PRESENT_CALL: u32 = 166;
/// The persistent `bash` execute endpoint.
pub const METHOD_PERSISTENT_BASH_EXECUTE: u32 = 167;
/// The persistent `bash` render endpoint.
pub const METHOD_PERSISTENT_BASH_RENDER: u32 = 168;
/// The persistent `bash` present-call endpoint.
pub const METHOD_PERSISTENT_BASH_PRESENT_CALL: u32 = 169;
/// The persistent `pwsh` execute endpoint.
pub const METHOD_PERSISTENT_PWSH_EXECUTE: u32 = 170;
/// The persistent `pwsh` render endpoint.
pub const METHOD_PERSISTENT_PWSH_RENDER: u32 = 171;
/// The persistent `pwsh` present-call endpoint.
pub const METHOD_PERSISTENT_PWSH_PRESENT_CALL: u32 = 172;
/// The terminal finalize listener (the shared dsh `finalizeContent`
/// carrier; the six tools' post-execute CPS arm).
pub const METHOD_TERMINAL_FINALIZE: u32 = 173;
/// Method selector: the `web_search` tool body.
pub const METHOD_WEB_SEARCH_EXECUTE: u32 = 174;
/// Method selector: the `web_search` render projection.
pub const METHOD_WEB_SEARCH_RENDER: u32 = 175;
/// Method selector: the `web_search` pending-call presentation.
pub const METHOD_WEB_SEARCH_PRESENT_CALL: u32 = 176;
/// Method selector: the `web_search` completed-result presentation.
pub const METHOD_WEB_SEARCH_PRESENT_RESULT: u32 = 177;
/// Method selector: the `web_search` presentation metadata.
pub const METHOD_WEB_SEARCH_PRESENTATION_META: u32 = 178;
/// Method selector: the `web_fetch` tool body.
pub const METHOD_WEB_FETCH_EXECUTE: u32 = 179;
/// Method selector: the `web_fetch` render projection.
pub const METHOD_WEB_FETCH_RENDER: u32 = 180;
/// Method selector: the `web_fetch` pending-call presentation.
pub const METHOD_WEB_FETCH_PRESENT_CALL: u32 = 181;
/// Method selector: the `web_fetch` completed-result presentation.
pub const METHOD_WEB_FETCH_PRESENT_RESULT: u32 = 182;
/// Method selector: the `web_fetch` presentation metadata.
pub const METHOD_WEB_FETCH_PRESENTATION_META: u32 = 183;
/// Method selector: the `working_directory` tool body.
pub const METHOD_WORKING_DIRECTORY_EXECUTE: u32 = 184;
/// Method selector: the `working_directory` render projection.
pub const METHOD_WORKING_DIRECTORY_RENDER: u32 = 185;
/// Method selector: the `cordis_inspect_list` tool body.
pub const METHOD_INSPECT_LIST_EXECUTE: u32 = 186;
/// Method selector: the `cordis_inspect_list` render projection.
pub const METHOD_INSPECT_LIST_RENDER: u32 = 187;
/// Method selector: the `cordis_inspect_list` pending-call presentation.
pub const METHOD_INSPECT_LIST_PRESENT_CALL: u32 = 188;
/// Method selector: the `cordis_inspect_query` tool body.
pub const METHOD_INSPECT_QUERY_EXECUTE: u32 = 189;
/// Method selector: the `cordis_inspect_query` render projection.
pub const METHOD_INSPECT_QUERY_RENDER: u32 = 190;
/// Method selector: the `cordis_inspect_query` present-call presentation.
pub const METHOD_INSPECT_QUERY_PRESENT_CALL: u32 = 191;
/// Method selector: the `load_workspace_dependencies` tool body.
pub const METHOD_WSD_EXECUTE: u32 = 195;
/// Method selector: the `load_workspace_dependencies` render
/// projection.
pub const METHOD_WSD_RENDER: u32 = 196;
/// Method selector: the `load_workspace_dependencies` present-call
/// presentation.
pub const METHOD_WSD_PRESENT_CALL: u32 = 197;
/// Method selector: the `plugin_manager` tool body.
pub const METHOD_PLUGIN_MANAGER_EXECUTE: u32 = 198;
/// Method selector: the `plugin_manager` render projection.
pub const METHOD_PLUGIN_MANAGER_RENDER: u32 = 199;
/// Method selector: the `plugin_manager` present-call presentation.
pub const METHOD_PLUGIN_MANAGER_PRESENT_CALL: u32 = 200;
/// Method selector: the `skill` tool body.
pub const METHOD_SKILL_EXECUTE: u32 = 201;
/// Method selector: the `skill` render projection.
pub const METHOD_SKILL_RENDER: u32 = 202;
/// Method selector: the `skill` pending-call presentation.
pub const METHOD_SKILL_PRESENT_CALL: u32 = 203;
/// Method selector: the `present` tool body.
pub const METHOD_PRESENT_EXECUTE: u32 = 204;
/// Method selector: the `present` render projection.
pub const METHOD_PRESENT_RENDER: u32 = 205;
/// Method selector: register one fixed-value shell-environment
/// contributor (the `FR_WEB_URL` consumer face; PRD 19.2 条 78).
pub const METHOD_REGISTER_ENV_CONTRIBUTOR: u32 =
    fr_wire::services::builtin::METHOD_REGISTER_ENV_CONTRIBUTOR;

/// The escalate-to modes this composition advertises (the dsh
/// `ESCALATION_TARGETS` words in table order).
pub const ESCALATION_MODES: [&str; 2] = ["workspace-write", "danger-full-access"];

/// Renders one finite number the way dsh `JSON.stringify` does for the
/// error texts (the fr-shell judgment, re-exported for the render
/// texts).
#[must_use]
pub fn js_number(value: f64) -> String {
    if value.fract() == 0.0 && value.abs() < 1e21 {
        #[expect(
            clippy::cast_possible_truncation,
            reason = "the branch bounds the value under 1e21 and integral, so the cast keeps every digit"
        )]
        return format!("{}", value as i64);
    }
    value.to_string()
}

/// The composed runtime the wire face dispatches against: the scripted
/// seams and the in-crate domains (the domains ride `Arc` so the
/// activation shares them with the wire seam implementation).
pub struct BuiltinTools {
    seams: Box<dyn tools::Seams>,
    env: std::sync::Arc<ShellEnvRegistry>,
    lists: std::sync::Arc<crate::todo::TodoLists>,
    goals: std::sync::Arc<crate::goal_service::Goals>,
    notices: std::sync::Arc<crate::job_tools::NoticeState>,
    /// The copied vtable the four schedule forwards drive (the W4-b
    /// migration: the tools forward to the `fr-schedule` service over
    /// the wire; `None` answers the internal error value, the dsh
    /// unavailable-service arm).
    schedule_link: Option<crate::plugin_shell::HostLink>,
    interactions: std::sync::Arc<crate::interaction_tools::InteractionState>,
    session_query: std::sync::Arc<crate::session_query_tools::SessionQueryRuntime>,
    terminal_finalizes: std::sync::Arc<crate::terminal_tools::FinalizeParks>,
    persistent_shells: std::sync::Arc<crate::persistent::PersistentShells>,
    inspect: std::sync::Arc<crate::inspect_tools::InspectRegistry>,
    wsd: Option<std::sync::Arc<crate::wsd_tools::WorkspaceDependenciesTool>>,
    web: std::sync::Arc<crate::web_seam::WebRuntime>,
    web_config: crate::web_config::WebConfig,
    skills: Option<std::sync::Arc<crate::skill_tools::SkillRuntime>>,
    present: std::sync::Arc<crate::present_tool::PresentTool>,
    terminal_config: crate::terminal_tools::TerminalConfig,
    persistent_config: crate::persistent::PersistentConfig,
}

impl std::fmt::Debug for BuiltinTools {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("BuiltinTools").finish_non_exhaustive()
    }
}

impl BuiltinTools {
    /// Assembles the runtime over the composed seams, the resolved
    /// harness home, and the launch directory.
    ///
    /// # Errors
    ///
    /// The home resolution failure.
    #[expect(
        clippy::too_many_arguments,
        reason = "the assembly mirrors the dsh plugin composition one arm per domain; a params struct would hide the correspondence"
    )]
    pub fn new(
        seams: Box<dyn tools::Seams>,
        env: std::sync::Arc<ShellEnvRegistry>,
        lists: std::sync::Arc<crate::todo::TodoLists>,
        goals: std::sync::Arc<crate::goal_service::Goals>,
        notices: std::sync::Arc<crate::job_tools::NoticeState>,
        schedule_link: Option<crate::plugin_shell::HostLink>,
        interactions: std::sync::Arc<crate::interaction_tools::InteractionState>,
        session_query: std::sync::Arc<crate::session_query_tools::SessionQueryRuntime>,
        terminal_finalizes: std::sync::Arc<crate::terminal_tools::FinalizeParks>,
        persistent_shells: std::sync::Arc<crate::persistent::PersistentShells>,
        inspect: std::sync::Arc<crate::inspect_tools::InspectRegistry>,
        wsd: Option<std::sync::Arc<crate::wsd_tools::WorkspaceDependenciesTool>>,
        web: std::sync::Arc<crate::web_seam::WebRuntime>,
        web_config: crate::web_config::WebConfig,
        skills: Option<std::sync::Arc<crate::skill_tools::SkillRuntime>>,
        present: crate::present_tool::PresentTool,
        terminal_config: crate::terminal_tools::TerminalConfig,
        persistent_config: crate::persistent::PersistentConfig,
    ) -> Result<Self, String> {
        Ok(Self {
            seams,
            env,
            lists,
            goals,
            notices,
            schedule_link,
            interactions,
            session_query,
            terminal_finalizes,
            persistent_shells,
            inspect,
            wsd,
            web,
            web_config,
            skills,
            present: std::sync::Arc::new(present),
            terminal_config,
            persistent_config,
        })
    }

    /// The hosted present tool (the deliverables declaration body over
    /// the same fs domain).
    #[must_use]
    pub const fn present(&self) -> &std::sync::Arc<crate::present_tool::PresentTool> {
        &self.present
    }

    /// The hosted session-query runtime (the five bodies' engine and
    /// search bounds).
    #[must_use]
    pub const fn session_query(
        &self,
    ) -> &std::sync::Arc<crate::session_query_tools::SessionQueryRuntime> {
        &self.session_query
    }

    /// The hosted skill runtime (the pre-step serve face's registry,
    /// catalog cap, and visibility gate). The baked composition mounts
    /// it whenever the skill tool row registers
    /// (`crate::skill_tools::BAKED_SKILL_TOOLS`; the getter arms the
    /// serve face only over that same gate).
    ///
    /// # Panics
    ///
    /// A composition that registered no skill runtime (tests pass
    /// `None`; only the gate-on compositions call this).
    #[must_use]
    pub const fn skills(&self) -> &std::sync::Arc<crate::skill_tools::SkillRuntime> {
        self.skills
            .as_ref()
            .expect("the baked composition mounts the skill runtime")
    }

    /// The hosted interaction runtime (the ask/exit bodies' owning
    /// state).
    #[must_use]
    pub const fn interactions(
        &self,
    ) -> &std::sync::Arc<crate::interaction_tools::InteractionState> {
        &self.interactions
    }

    /// The hosted notice state (the completion-notice machine's shared
    /// ledger; the shell level owns the worker).
    #[must_use]
    pub const fn notices(&self) -> &std::sync::Arc<crate::job_tools::NoticeState> {
        &self.notices
    }

    /// The hosted todo domain (the tool body's owning-session state).
    #[must_use]
    pub const fn lists(&self) -> &std::sync::Arc<crate::todo::TodoLists> {
        &self.lists
    }

    /// The hosted goal domain (the tool bodies' owning-session state).
    #[must_use]
    pub const fn goals(&self) -> &std::sync::Arc<crate::goal_service::Goals> {
        &self.goals
    }

    /// The hosted environment registry (the plugin contributes facts
    /// through it at activation).
    #[must_use]
    pub const fn env(&self) -> &std::sync::Arc<ShellEnvRegistry> {
        &self.env
    }

    /// The terminal finalize parks (the shared dsh `finalizeContent`
    /// stash).
    #[must_use]
    pub const fn terminal_finalizes(
        &self,
    ) -> &std::sync::Arc<crate::terminal_tools::FinalizeParks> {
        &self.terminal_finalizes
    }

    /// The persistent shell ledger (the twins' owner-scoped sessions).
    #[must_use]
    pub const fn persistent_shells(&self) -> &std::sync::Arc<crate::persistent::PersistentShells> {
        &self.persistent_shells
    }

    /// The resolved terminal-tool configuration.
    #[must_use]
    pub const fn terminal_config(&self) -> &crate::terminal_tools::TerminalConfig {
        &self.terminal_config
    }

    /// The resolved persistent-shell configuration.
    #[must_use]
    pub const fn persistent_config(&self) -> &crate::persistent::PersistentConfig {
        &self.persistent_config
    }

    /// The composed cross-plugin seam (the fs tool bodies' standing
    /// policy, approval, and session-cwd consumption).
    #[must_use]
    pub fn seams(&self) -> &dyn tools::Seams {
        self.seams.as_ref()
    }

    /// Serves one method invocation.
    ///
    /// # Errors
    ///
    /// The payload decode refusal, an unknown method, or the tool
    /// body's own failure (the wire body-error shape).
    #[expect(
        clippy::too_many_lines,
        reason = "the match table mirrors the registration bands one arm per endpoint; splitting it would hide the correspondence"
    )]
    pub fn serve(&self, method: u32, payload: &[u8]) -> Result<Vec<u8>, String> {
        let request: Value = if payload.is_empty() {
            json!({})
        } else {
            serde_json::from_slice(payload)
                .map_err(|error| format!("builtin-tools payload must be JSON: {error}"))?
        };
        let reply = match method {
            METHOD_DESCRIBE => json!({
                "plugin": PLUGIN_NAME,
                "service": SERVICE_NAME,
                "methods": describe_methods().as_slice(),
            }),
            METHOD_BASH_EXECUTE => {
                return self.serve_execute(tools::ShellVariant::Bash, &request);
            }
            METHOD_PWSH_EXECUTE => {
                return self.serve_execute(tools::ShellVariant::Pwsh, &request);
            }
            METHOD_BASH_RENDER | METHOD_PWSH_RENDER => {
                let args = request.get("args").cloned().unwrap_or(Value::Null);
                let value = request.get("value").cloned().unwrap_or(Value::Null);
                json!(render_value(&args, &value))
            }
            METHOD_PRESENTATION_META => {
                let value = request.get("value").cloned().unwrap_or(Value::Null);
                json!({ "cwd": value.get("cwd").cloned().unwrap_or(Value::Null) })
            }
            METHOD_BASH_PRESENT_CALL | METHOD_PWSH_PRESENT_CALL => {
                let args = request.get("args").cloned().unwrap_or(Value::Null);
                tools::present_call(&args)
            }
            METHOD_BASH_PRESENT_RESULT | METHOD_PWSH_PRESENT_RESULT => {
                let args = request.get("args").cloned().unwrap_or(Value::Null);
                let result = request.get("result").cloned().unwrap_or(Value::Null);
                tools::present_result(&args, &result).unwrap_or(Value::Null)
            }
            METHOD_WORKING_DIRECTORY_EXECUTE => {
                let call = request
                    .get("call")
                    .ok_or_else(|| "builtin-tools execute payload requires call".to_string())?;
                let agent = call.get("agent").and_then(Value::as_str);
                let arguments = call.get("arguments").cloned().unwrap_or(Value::Null);
                return match crate::working_directory_tools::execute(
                    self.seams.as_ref(),
                    &arguments,
                    agent,
                ) {
                    Ok(value) => serde_json::to_vec(&json!({ "value": value }))
                        .map_err(|error| format!("body reply encode failed: {error}")),
                    Err(error) => serde_json::to_vec(&json!({
                        "error": { "message": error.message, "name": error.name },
                    }))
                    .map_err(|error| format!("body error encode failed: {error}")),
                };
            }
            METHOD_WORKING_DIRECTORY_RENDER => {
                let args = request.get("args").cloned().unwrap_or(Value::Null);
                let value = request.get("value").cloned().unwrap_or(Value::Null);
                json!(crate::working_directory_tools::render(&args, &value))
            }
            METHOD_INSPECT_LIST_EXECUTE => {
                let call = request
                    .get("call")
                    .ok_or_else(|| "builtin-tools execute payload requires call".to_string())?;
                let arguments = call.get("arguments").cloned().unwrap_or(Value::Null);
                return match crate::inspect_tools::execute_list(&self.inspect, &arguments) {
                    Ok(value) => serde_json::to_vec(&json!({ "value": value }))
                        .map_err(|error| format!("body reply encode failed: {error}")),
                    Err(error) => serde_json::to_vec(&json!({
                        "error": { "message": error.message, "name": error.name },
                    }))
                    .map_err(|error| format!("body error encode failed: {error}")),
                };
            }
            METHOD_INSPECT_QUERY_EXECUTE => {
                let call = request
                    .get("call")
                    .ok_or_else(|| "builtin-tools execute payload requires call".to_string())?;
                let agent = call.get("agent").and_then(Value::as_str);
                let arguments = call.get("arguments").cloned().unwrap_or(Value::Null);
                return match crate::inspect_tools::execute_query(&self.inspect, &arguments, agent) {
                    Ok(value) => serde_json::to_vec(&json!({ "value": value }))
                        .map_err(|error| format!("body reply encode failed: {error}")),
                    Err(error) => serde_json::to_vec(&json!({
                        "error": { "message": error.message, "name": error.name },
                    }))
                    .map_err(|error| format!("body error encode failed: {error}")),
                };
            }
            METHOD_INSPECT_LIST_RENDER | METHOD_INSPECT_QUERY_RENDER => {
                let args = request.get("args").cloned().unwrap_or(Value::Null);
                let value = request.get("value").cloned().unwrap_or(Value::Null);
                json!(crate::inspect_tools::render(&args, &value))
            }
            METHOD_INSPECT_LIST_PRESENT_CALL => {
                json!(crate::inspect_tools::present_call_list())
            }
            METHOD_INSPECT_QUERY_PRESENT_CALL => {
                let args = request.get("args").cloned().unwrap_or(Value::Null);
                json!(crate::inspect_tools::present_call_query(&args))
            }
            METHOD_WSD_EXECUTE => {
                let call = request
                    .get("call")
                    .ok_or_else(|| "builtin-tools execute payload requires call".to_string())?;
                let arguments = call.get("arguments").cloned().unwrap_or(Value::Null);
                let Some(wsd) = self.wsd.as_ref() else {
                    return Err(
                        "builtin-tools: the workspace-dependencies tool is not mounted".to_string(),
                    );
                };
                return match wsd.execute(&arguments) {
                    Ok(value) => serde_json::to_vec(&json!({ "value": value }))
                        .map_err(|error| format!("body reply encode failed: {error}")),
                    Err(error) => serde_json::to_vec(&json!({
                        "error": { "message": error.message, "name": error.name },
                    }))
                    .map_err(|error| format!("body error encode failed: {error}")),
                };
            }
            METHOD_WSD_RENDER => {
                let args = request.get("args").cloned().unwrap_or(Value::Null);
                let value = request.get("value").cloned().unwrap_or(Value::Null);
                json!(crate::wsd_tools::render(&args, &value))
            }
            METHOD_WSD_PRESENT_CALL => {
                json!(crate::wsd_tools::WorkspaceDependenciesTool::present_call())
            }
            METHOD_PLUGIN_MANAGER_EXECUTE => {
                let call = request
                    .get("call")
                    .ok_or_else(|| "builtin-tools execute payload requires call".to_string())?;
                let call_id = call
                    .get("call_id")
                    .and_then(Value::as_str)
                    .unwrap_or_default();
                let agent = call.get("agent").and_then(Value::as_str);
                let arguments = call.get("arguments").cloned().unwrap_or(Value::Null);
                return match crate::plugin_manager_tools::execute(
                    self.seams.policy(),
                    self.seams.approval(),
                    &arguments,
                    agent,
                    call_id,
                ) {
                    Ok(value) => serde_json::to_vec(&json!({ "value": value }))
                        .map_err(|error| format!("body reply encode failed: {error}")),
                    Err(error) => serde_json::to_vec(&json!({
                        "error": { "message": error.message, "name": error.name },
                    }))
                    .map_err(|error| format!("body error encode failed: {error}")),
                };
            }
            METHOD_PLUGIN_MANAGER_RENDER => {
                let args = request.get("args").cloned().unwrap_or(Value::Null);
                let value = request.get("value").cloned().unwrap_or(Value::Null);
                json!(crate::plugin_manager_tools::render(&args, &value))
            }
            METHOD_PLUGIN_MANAGER_PRESENT_CALL => {
                let args = request.get("args").cloned().unwrap_or(Value::Null);
                json!(crate::plugin_manager_tools::present_call(&args))
            }
            METHOD_SKILL_EXECUTE => {
                let call = request
                    .get("call")
                    .ok_or_else(|| "builtin-tools execute payload requires call".to_string())?;
                let agent = call.get("agent").and_then(Value::as_str);
                let arguments = call.get("arguments").cloned().unwrap_or(Value::Null);
                let Some(skills) = self.skills.as_deref() else {
                    return Err("builtin-tools: the skill tool is not mounted".to_string());
                };
                return match crate::skill_tools::execute(
                    skills,
                    self.seams.as_ref(),
                    &arguments,
                    agent,
                ) {
                    Ok(value) => serde_json::to_vec(&json!({ "value": value }))
                        .map_err(|error| format!("body reply encode failed: {error}")),
                    Err(error) => serde_json::to_vec(&json!({
                        "error": { "message": error.message, "name": error.name },
                    }))
                    .map_err(|error| format!("body error encode failed: {error}")),
                };
            }
            METHOD_SKILL_RENDER => {
                let args = request.get("args").cloned().unwrap_or(Value::Null);
                let value = request.get("value").cloned().unwrap_or(Value::Null);
                json!(crate::skill_tools::render(&args, &value))
            }
            METHOD_SKILL_PRESENT_CALL => {
                let args = request.get("args").cloned().unwrap_or(Value::Null);
                json!(crate::skill_tools::present_call(&args))
            }
            METHOD_PRESENT_EXECUTE => {
                let call = request
                    .get("call")
                    .ok_or_else(|| "builtin-tools execute payload requires call".to_string())?;
                let call_id = call
                    .get("call_id")
                    .and_then(Value::as_str)
                    .unwrap_or_default();
                let agent = call.get("agent").and_then(Value::as_str);
                let arguments = call.get("arguments").cloned().unwrap_or(Value::Null);
                return match self.present.execute(&arguments, agent, call_id) {
                    Ok(value) => serde_json::to_vec(&json!({ "value": value }))
                        .map_err(|error| format!("body reply encode failed: {error}")),
                    Err(error) => serde_json::to_vec(&json!({
                        "error": { "message": error.message, "name": error.name },
                    }))
                    .map_err(|error| format!("body error encode failed: {error}")),
                };
            }
            METHOD_PRESENT_RENDER => {
                let value = request.get("value").cloned().unwrap_or(Value::Null);
                json!(crate::present_tool::PresentTool::render(&value))
            }
            METHOD_TODOS_FOLD => {
                let state = crate::todo::fold(
                    &request
                        .get("events")
                        .cloned()
                        .unwrap_or(Value::Array(Vec::new())),
                );
                json!({ "state": state })
            }
            METHOD_TODO_EXECUTE => {
                let call = request
                    .get("call")
                    .ok_or_else(|| "builtin-tools execute payload requires call".to_string())?;
                let agent = call.get("agent").and_then(Value::as_str);
                let arguments = call.get("arguments").cloned().unwrap_or(Value::Null);
                return match self.lists.execute(&arguments, agent) {
                    Ok(value) => serde_json::to_vec(&json!({ "value": value }))
                        .map_err(|error| format!("body reply encode failed: {error}")),
                    Err(error) => serde_json::to_vec(&json!({
                        "error": { "message": error.message, "name": error.name },
                    }))
                    .map_err(|error| format!("body error encode failed: {error}")),
                };
            }
            METHOD_TODO_RENDER => {
                let args = request.get("args").cloned().unwrap_or(Value::Null);
                let value = request.get("value").cloned().unwrap_or(Value::Null);
                json!(crate::todo::render(&args, &value))
            }
            METHOD_TODO_PRESENT_CALL => {
                let args = request.get("args").cloned().unwrap_or(Value::Null);
                json!(crate::todo::present_call(&args))
            }
            METHOD_GET_GOAL_EXECUTE => {
                let call = request
                    .get("call")
                    .ok_or_else(|| "builtin-tools execute payload requires call".to_string())?;
                return self.serve_goal_body(
                    |goals, _arguments, agent| crate::goal_tools::execute_get(goals, agent),
                    call,
                );
            }
            METHOD_CREATE_GOAL_EXECUTE => {
                let call = request
                    .get("call")
                    .ok_or_else(|| "builtin-tools execute payload requires call".to_string())?;
                return self.serve_goal_body(
                    |goals, arguments, agent| {
                        crate::goal_tools::execute_create(goals, &arguments, agent)
                    },
                    call,
                );
            }
            METHOD_UPDATE_GOAL_EXECUTE => {
                let call = request
                    .get("call")
                    .ok_or_else(|| "builtin-tools execute payload requires call".to_string())?;
                return self.serve_goal_body(
                    |goals, arguments, agent| {
                        crate::goal_tools::execute_update(
                            goals,
                            &arguments,
                            agent,
                            crate::goal_tools::BAKED_BLOCKED_AFTER,
                        )
                    },
                    call,
                );
            }
            METHOD_GET_GOAL_RENDER | METHOD_CREATE_GOAL_RENDER | METHOD_UPDATE_GOAL_RENDER => {
                let args = request.get("args").cloned().unwrap_or(Value::Null);
                let value = request.get("value").cloned().unwrap_or(Value::Null);
                json!(crate::goal_tools::render(&args, &value))
            }
            METHOD_GET_GOAL_PRESENT_CALL => {
                let args = request.get("args").cloned().unwrap_or(Value::Null);
                json!(crate::goal_tools::present_call_get(&args))
            }
            METHOD_CREATE_GOAL_PRESENT_CALL => {
                let args = request.get("args").cloned().unwrap_or(Value::Null);
                json!(crate::goal_tools::present_call_create(&args))
            }
            METHOD_UPDATE_GOAL_PRESENT_CALL => {
                let args = request.get("args").cloned().unwrap_or(Value::Null);
                json!(crate::goal_tools::present_call_update(&args))
            }
            METHOD_GOAL_FOLD => {
                let events = request
                    .get("events")
                    .and_then(Value::as_array)
                    .cloned()
                    .unwrap_or_default();
                let state = crate::goal::fold_log(&events);
                json!({ "state": state.to_value() })
            }
            METHOD_JOB_OUTPUT_EXECUTE => {
                let call = request
                    .get("call")
                    .ok_or_else(|| "builtin-tools execute payload requires call".to_string())?;
                let agent = call.get("agent").and_then(Value::as_str);
                let token = call.get("token").and_then(Value::as_u64);
                let arguments = call.get("arguments").cloned().unwrap_or(Value::Null);
                return self.serve_job_body(
                    |seams, arguments, agent, _| {
                        crate::job_tools::execute_output_with_token(seams, &arguments, agent, token)
                    },
                    arguments,
                    agent,
                    Arc::clone(&self.notices),
                );
            }
            METHOD_JOB_LIST_EXECUTE => {
                let call = request
                    .get("call")
                    .ok_or_else(|| "builtin-tools execute payload requires call".to_string())?;
                let agent = call.get("agent").and_then(Value::as_str);
                let arguments = call.get("arguments").cloned().unwrap_or(Value::Null);
                return self.serve_job_body(
                    |seams, _arguments, agent, _| crate::job_tools::execute_list(seams, agent),
                    arguments,
                    agent,
                    Arc::clone(&self.notices),
                );
            }
            METHOD_JOB_KILL_EXECUTE => {
                let call = request
                    .get("call")
                    .ok_or_else(|| "builtin-tools execute payload requires call".to_string())?;
                let agent = call.get("agent").and_then(Value::as_str);
                let arguments = call.get("arguments").cloned().unwrap_or(Value::Null);
                let notices = Arc::clone(&self.notices);
                return self.serve_job_body(
                    |seams, arguments, agent, notices| {
                        crate::job_tools::execute_kill(seams, &notices, &arguments, agent)
                    },
                    arguments,
                    agent,
                    notices,
                );
            }
            METHOD_JOB_OUTPUT_RENDER => {
                let args = request.get("args").cloned().unwrap_or(Value::Null);
                let value = request.get("value").cloned().unwrap_or(Value::Null);
                json!(crate::job_tools::render_output(&args, &value))
            }
            METHOD_JOB_LIST_RENDER => {
                let args = request.get("args").cloned().unwrap_or(Value::Null);
                let value = request.get("value").cloned().unwrap_or(Value::Null);
                json!(crate::job_tools::render_list(&args, &value))
            }
            METHOD_JOB_KILL_RENDER => {
                let args = request.get("args").cloned().unwrap_or(Value::Null);
                let value = request.get("value").cloned().unwrap_or(Value::Null);
                json!(crate::job_tools::render_kill(&args, &value))
            }
            METHOD_JOB_OUTPUT_PRESENT_CALL => {
                let args = request.get("args").cloned().unwrap_or(Value::Null);
                json!(crate::job_tools::present_call_output(&args))
            }
            METHOD_JOB_LIST_PRESENT_CALL => {
                let args = request.get("args").cloned().unwrap_or(Value::Null);
                json!(crate::job_tools::present_call_list(&args))
            }
            METHOD_JOB_KILL_PRESENT_CALL => {
                let args = request.get("args").cloned().unwrap_or(Value::Null);
                json!(crate::job_tools::present_call_kill(&args))
            }
            METHOD_JOB_OUTPUT_FINALIZE | METHOD_JOB_KILL_FINALIZE => {
                return serve_job_finalize(
                    self,
                    if method == METHOD_JOB_OUTPUT_FINALIZE {
                        METHOD_JOB_OUTPUT_FINALIZE
                    } else {
                        METHOD_JOB_KILL_FINALIZE
                    },
                    &request,
                );
            }
            METHOD_SCHEDULE_CREATE_EXECUTE => {
                let call = request
                    .get("call")
                    .ok_or_else(|| "builtin-tools execute payload requires call".to_string())?;
                let agent = call.get("agent").and_then(Value::as_str);
                let arguments = call.get("arguments").cloned().unwrap_or(Value::Null);
                let value = crate::schedule_forward::execute_create(
                    self.schedule_link.as_ref(),
                    &arguments,
                    agent,
                );
                return serde_json::to_vec(&json!({ "value": value }))
                    .map_err(|error| format!("body reply encode failed: {error}"));
            }
            METHOD_SCHEDULE_LIST_EXECUTE => {
                let call = request
                    .get("call")
                    .ok_or_else(|| "builtin-tools execute payload requires call".to_string())?;
                let agent = call.get("agent").and_then(Value::as_str);
                let value =
                    crate::schedule_forward::execute_list(self.schedule_link.as_ref(), agent);
                return serde_json::to_vec(&json!({ "value": value }))
                    .map_err(|error| format!("body reply encode failed: {error}"));
            }
            METHOD_SCHEDULE_DELETE_EXECUTE => {
                let call = request
                    .get("call")
                    .ok_or_else(|| "builtin-tools execute payload requires call".to_string())?;
                let agent = call.get("agent").and_then(Value::as_str);
                let arguments = call.get("arguments").cloned().unwrap_or(Value::Null);
                let value = crate::schedule_forward::execute_delete(
                    self.schedule_link.as_ref(),
                    &arguments,
                    agent,
                );
                return serde_json::to_vec(&json!({ "value": value }))
                    .map_err(|error| format!("body reply encode failed: {error}"));
            }
            METHOD_SCHEDULE_UPDATE_EXECUTE => {
                let call = request
                    .get("call")
                    .ok_or_else(|| "builtin-tools execute payload requires call".to_string())?;
                let agent = call.get("agent").and_then(Value::as_str);
                let arguments = call.get("arguments").cloned().unwrap_or(Value::Null);
                let value = crate::schedule_forward::execute_update(
                    self.schedule_link.as_ref(),
                    &arguments,
                    agent,
                );
                return serde_json::to_vec(&json!({ "value": value }))
                    .map_err(|error| format!("body reply encode failed: {error}"));
            }
            METHOD_SCHEDULE_CREATE_RENDER
            | METHOD_SCHEDULE_LIST_RENDER
            | METHOD_SCHEDULE_DELETE_RENDER
            | METHOD_SCHEDULE_UPDATE_RENDER => {
                let args = request.get("args").cloned().unwrap_or(Value::Null);
                let value = request.get("value").cloned().unwrap_or(Value::Null);
                json!(crate::schedule_forward::render(&args, &value))
            }
            METHOD_SCHEDULE_CREATE_PRESENT_CALL => {
                let args = request.get("args").cloned().unwrap_or(Value::Null);
                json!(crate::schedule_forward::present_call_create(&args))
            }
            METHOD_SCHEDULE_LIST_PRESENT_CALL => {
                let args = request.get("args").cloned().unwrap_or(Value::Null);
                json!(crate::schedule_forward::present_call_list(&args))
            }
            METHOD_SCHEDULE_DELETE_PRESENT_CALL => {
                let args = request.get("args").cloned().unwrap_or(Value::Null);
                json!(crate::schedule_forward::present_call_delete(&args))
            }
            METHOD_SCHEDULE_UPDATE_PRESENT_CALL => {
                let args = request.get("args").cloned().unwrap_or(Value::Null);
                json!(crate::schedule_forward::present_call_update(&args))
            }
            METHOD_ASK_EXECUTE => {
                let call = request
                    .get("call")
                    .ok_or_else(|| "builtin-tools execute payload requires call".to_string())?;
                let agent = call.get("agent").and_then(Value::as_str);
                let arguments = call.get("arguments").cloned().unwrap_or(Value::Null);
                let value =
                    crate::interaction_tools::execute_ask(&arguments, agent, &self.interactions);
                return crate::interaction_tools::wire_body_reply(value);
            }
            METHOD_EXIT_PLAN_EXECUTE => {
                let call = request
                    .get("call")
                    .ok_or_else(|| "builtin-tools execute payload requires call".to_string())?;
                let agent = call.get("agent").and_then(Value::as_str);
                let arguments = call.get("arguments").cloned().unwrap_or(Value::Null);
                let value =
                    crate::interaction_tools::execute_exit(&arguments, agent, &self.interactions);
                return crate::interaction_tools::wire_body_reply(value);
            }
            METHOD_ASK_RENDER | METHOD_EXIT_PLAN_RENDER => {
                let args = request.get("args").cloned().unwrap_or(Value::Null);
                let value = request.get("value").cloned().unwrap_or(Value::Null);
                if method == METHOD_ASK_RENDER {
                    json!(crate::interaction_tools::render_ask(&args, &value))
                } else {
                    json!(crate::interaction_tools::render_exit(&args, &value))
                }
            }
            METHOD_EXIT_PLAN_PRESENT_CALL => {
                let args = request.get("args").cloned().unwrap_or(Value::Null);
                json!(crate::interaction_tools::present_call_exit(&args))
            }
            METHOD_EXIT_PLAN_PRESENT_RESULT => {
                let args = request.get("args").cloned().unwrap_or(Value::Null);
                let result = request.get("result").cloned().unwrap_or(Value::Null);
                crate::interaction_tools::present_result_exit(&args, &result).unwrap_or(Value::Null)
            }
            METHOD_USER_QUESTIONS_FOLD => {
                let state = crate::user_questions::fold(
                    &request
                        .get("events")
                        .cloned()
                        .unwrap_or(Value::Array(Vec::new())),
                );
                json!({ "state": state })
            }
            METHOD_TODOS_VIEW => json!({ "value": view_todos(&request)? }),
            METHOD_GOAL_VIEW => json!({ "value": view_goal(&request)? }),
            METHOD_USER_QUESTIONS_VIEW => json!({ "value": view_user_questions(&request)? }),
            METHOD_PLAN_VIEW => json!({ "value": view_plan(&request)? }),
            METHOD_PLAN_FOLD => {
                let state = crate::plan_mode::fold(
                    &request
                        .get("events")
                        .cloned()
                        .unwrap_or(Value::Array(Vec::new())),
                );
                json!({ "state": state })
            }
            METHOD_SESSION_SEARCH_EXECUTE => {
                let call_frame = request
                    .get("call")
                    .ok_or_else(|| "builtin-tools execute payload requires call".to_string())?;
                let agent = call_frame.get("agent").and_then(Value::as_str);
                let arguments = call_frame.get("arguments").cloned().unwrap_or(Value::Null);
                return match crate::session_search_tools::execute_session_search(
                    &arguments,
                    agent,
                    &self.session_query,
                ) {
                    Ok(value) => serde_json::to_vec(&json!({ "value": value }))
                        .map_err(|error| format!("body reply encode failed: {error}")),
                    Err(error) => serde_json::to_vec(&json!({
                        "error": { "message": error.message, "name": error.name, "code": error.code },
                    }))
                    .map_err(|error| format!("body error encode failed: {error}")),
                };
            }
            METHOD_SESSION_EVENT_SEARCH_EXECUTE => {
                let call_frame = request
                    .get("call")
                    .ok_or_else(|| "builtin-tools execute payload requires call".to_string())?;
                let agent = call_frame.get("agent").and_then(Value::as_str);
                let arguments = call_frame.get("arguments").cloned().unwrap_or(Value::Null);
                return match crate::session_search_tools::execute_event_search(
                    &arguments,
                    agent,
                    &self.session_query,
                ) {
                    Ok(value) => serde_json::to_vec(&json!({ "value": value }))
                        .map_err(|error| format!("body reply encode failed: {error}")),
                    Err(error) => serde_json::to_vec(&json!({
                        "error": { "message": error.message, "name": error.name, "code": error.code },
                    }))
                    .map_err(|error| format!("body error encode failed: {error}")),
                };
            }
            METHOD_SESSION_TRACE_EXECUTE => {
                let call_frame = request
                    .get("call")
                    .ok_or_else(|| "builtin-tools execute payload requires call".to_string())?;
                let agent = call_frame.get("agent").and_then(Value::as_str);
                let arguments = call_frame.get("arguments").cloned().unwrap_or(Value::Null);
                return match crate::session_query_tools::execute_session_trace(
                    &arguments,
                    agent,
                    &self.session_query,
                ) {
                    Ok(value) => serde_json::to_vec(&json!({ "value": value }))
                        .map_err(|error| format!("body reply encode failed: {error}")),
                    Err(error) => serde_json::to_vec(&json!({
                        "error": { "message": error.message, "name": error.name, "code": error.code },
                    }))
                    .map_err(|error| format!("body error encode failed: {error}")),
                };
            }
            METHOD_SESSION_EVENT_TRACE_EXECUTE => {
                let call_frame = request
                    .get("call")
                    .ok_or_else(|| "builtin-tools execute payload requires call".to_string())?;
                let agent = call_frame.get("agent").and_then(Value::as_str);
                let arguments = call_frame.get("arguments").cloned().unwrap_or(Value::Null);
                return match crate::session_query_tools::execute_event_trace(
                    &arguments,
                    agent,
                    &self.session_query,
                ) {
                    Ok(value) => serde_json::to_vec(&json!({ "value": value }))
                        .map_err(|error| format!("body reply encode failed: {error}")),
                    Err(error) => serde_json::to_vec(&json!({
                        "error": { "message": error.message, "name": error.name, "code": error.code },
                    }))
                    .map_err(|error| format!("body error encode failed: {error}")),
                };
            }
            METHOD_SESSION_EVENT_READ_EXECUTE => {
                let call_frame = request
                    .get("call")
                    .ok_or_else(|| "builtin-tools execute payload requires call".to_string())?;
                let agent = call_frame.get("agent").and_then(Value::as_str);
                let arguments = call_frame.get("arguments").cloned().unwrap_or(Value::Null);
                return match crate::session_query_tools::execute_event_read(
                    &arguments,
                    agent,
                    &self.session_query,
                ) {
                    Ok(value) => serde_json::to_vec(&json!({ "value": value }))
                        .map_err(|error| format!("body reply encode failed: {error}")),
                    Err(error) => serde_json::to_vec(&json!({
                        "error": { "message": error.message, "name": error.name, "code": error.code },
                    }))
                    .map_err(|error| format!("body error encode failed: {error}")),
                };
            }
            METHOD_SESSION_SEARCH_RENDER
            | METHOD_SESSION_EVENT_SEARCH_RENDER
            | METHOD_SESSION_TRACE_RENDER
            | METHOD_SESSION_EVENT_TRACE_RENDER
            | METHOD_SESSION_EVENT_READ_RENDER => {
                let args = request.get("args").cloned().unwrap_or(Value::Null);
                let value = request.get("value").cloned().unwrap_or(Value::Null);
                json!(crate::session_query_tools::render_text(&args, &value))
            }
            METHOD_SESSION_SEARCH_PRESENT_CALL => {
                let args = request.get("args").cloned().unwrap_or(Value::Null);
                json!(crate::session_query_tools::present_session_search_call(
                    &args
                ))
            }
            METHOD_SESSION_EVENT_SEARCH_PRESENT_CALL => {
                let args = request.get("args").cloned().unwrap_or(Value::Null);
                json!(crate::session_query_tools::present_event_search_call(&args))
            }
            METHOD_SESSION_TRACE_PRESENT_CALL => {
                let args = request.get("args").cloned().unwrap_or(Value::Null);
                json!(crate::session_query_tools::present_session_trace_call(
                    &args
                ))
            }
            METHOD_SESSION_EVENT_TRACE_PRESENT_CALL => {
                let args = request.get("args").cloned().unwrap_or(Value::Null);
                json!(crate::session_query_tools::present_event_target_call(
                    "Trace event",
                    &args,
                ))
            }
            METHOD_SESSION_EVENT_READ_PRESENT_CALL => {
                let args = request.get("args").cloned().unwrap_or(Value::Null);
                json!(crate::session_query_tools::present_event_target_call(
                    "Read event",
                    &args,
                ))
            }
            METHOD_SESSION_QUERY_OBSERVE => {
                let id = request
                    .get("id")
                    .and_then(Value::as_str)
                    .ok_or_else(|| "observe payload requires id".to_string())?;
                let observation = self
                    .session_query
                    .engine
                    .observe(id)
                    .map_err(|error| format!("{}: {}", error.code.as_str(), error.message))?;
                return serde_json::to_vec(&json!({
                    "source": observation.source,
                    "header": observation.header,
                    "inheritedEventCount": observation.inherited_event_count,
                    "events": observation.events,
                    "cursor": observation.cursor,
                }))
                .map_err(|error| format!("observe reply encode failed: {error}"));
            }
            METHOD_TERMINAL_SEND_EXECUTE => {
                return self.serve_terminal_body(
                    crate::terminal_tools::execute_send_with_config,
                    &request,
                );
            }
            METHOD_TERMINAL_OPEN_EXECUTE => {
                return self.serve_terminal_body(
                    crate::terminal_tools::execute_open_with_config,
                    &request,
                );
            }
            METHOD_TERMINAL_READ_EXECUTE => {
                return self.serve_terminal_body(
                    crate::terminal_tools::execute_read_with_config,
                    &request,
                );
            }
            METHOD_TERMINAL_SIGNAL_EXECUTE => {
                return self.serve_terminal_body(
                    crate::terminal_tools::execute_signal_with_config,
                    &request,
                );
            }
            METHOD_TERMINAL_CLOSE_EXECUTE => {
                return self.serve_terminal_body(
                    crate::terminal_tools::execute_close_with_config,
                    &request,
                );
            }
            METHOD_TERMINAL_LIST_EXECUTE => {
                return self.serve_terminal_body(
                    crate::terminal_tools::execute_list_with_config,
                    &request,
                );
            }
            METHOD_PERSISTENT_BASH_EXECUTE => {
                return self.serve_persistent_body(crate::persistent::BASH, &request);
            }
            METHOD_PERSISTENT_PWSH_EXECUTE => {
                return self.serve_persistent_body(crate::persistent::PWSH, &request);
            }
            METHOD_TERMINAL_SEND_RENDER => {
                let args = request.get("args").cloned().unwrap_or(Value::Null);
                let value = request.get("value").cloned().unwrap_or(Value::Null);
                json!(crate::terminal_tools::render_send_value_with_config(
                    &args,
                    &value,
                    self.terminal_config(),
                ))
            }
            METHOD_TERMINAL_OPEN_RENDER => {
                let args = request.get("args").cloned().unwrap_or(Value::Null);
                let value = request.get("value").cloned().unwrap_or(Value::Null);
                json!(crate::terminal_tools::render_open_with_config(
                    &args,
                    &value,
                    self.terminal_config(),
                ))
            }
            METHOD_TERMINAL_READ_RENDER => {
                let args = request.get("args").cloned().unwrap_or(Value::Null);
                let value = request.get("value").cloned().unwrap_or(Value::Null);
                json!(crate::terminal_tools::render_read_value_with_config(
                    &args,
                    &value,
                    self.terminal_config(),
                ))
            }
            METHOD_TERMINAL_SIGNAL_RENDER => {
                let args = request.get("args").cloned().unwrap_or(Value::Null);
                let value = request.get("value").cloned().unwrap_or(Value::Null);
                json!(crate::terminal_tools::render_signal(&args, &value))
            }
            METHOD_TERMINAL_CLOSE_RENDER => {
                let args = request.get("args").cloned().unwrap_or(Value::Null);
                let value = request.get("value").cloned().unwrap_or(Value::Null);
                json!(crate::terminal_tools::render_close(&args, &value))
            }
            METHOD_TERMINAL_LIST_RENDER => {
                let args = request.get("args").cloned().unwrap_or(Value::Null);
                let value = request.get("value").cloned().unwrap_or(Value::Null);
                json!(crate::terminal_tools::render_list_value_with_config(
                    &args,
                    &value,
                    self.terminal_config(),
                ))
            }
            METHOD_PERSISTENT_BASH_RENDER | METHOD_PERSISTENT_PWSH_RENDER => {
                let args = request.get("args").cloned().unwrap_or(Value::Null);
                let value = request.get("value").cloned().unwrap_or(Value::Null);
                json!(crate::persistent::render_persistent(&args, &value))
            }
            METHOD_TERMINAL_SEND_PRESENT_CALL => {
                let args = request.get("args").cloned().unwrap_or(Value::Null);
                json!(crate::terminal_tools::present_call_send(&args))
            }
            METHOD_TERMINAL_OPEN_PRESENT_CALL => {
                let args = request.get("args").cloned().unwrap_or(Value::Null);
                json!(crate::terminal_tools::present_call_open(&args))
            }
            METHOD_TERMINAL_READ_PRESENT_CALL => {
                let args = request.get("args").cloned().unwrap_or(Value::Null);
                json!(crate::terminal_tools::present_call_read(&args))
            }
            METHOD_TERMINAL_SIGNAL_PRESENT_CALL => {
                let args = request.get("args").cloned().unwrap_or(Value::Null);
                json!(crate::terminal_tools::present_call_signal(&args))
            }
            METHOD_TERMINAL_CLOSE_PRESENT_CALL => {
                let args = request.get("args").cloned().unwrap_or(Value::Null);
                json!(crate::terminal_tools::present_call_close(&args))
            }
            METHOD_TERMINAL_LIST_PRESENT_CALL => json!(crate::terminal_tools::present_call_list()),
            METHOD_PERSISTENT_BASH_PRESENT_CALL | METHOD_PERSISTENT_PWSH_PRESENT_CALL => {
                let args = request.get("args").cloned().unwrap_or(Value::Null);
                json!(crate::persistent::present_call_persistent(&args))
            }
            METHOD_TERMINAL_SEND_PRESENT_RESULT => {
                let args = request.get("args").cloned().unwrap_or(Value::Null);
                let result = request.get("result").cloned().unwrap_or(Value::Null);
                crate::terminal_tools::present_result_send(&args, &result).unwrap_or(Value::Null)
            }
            METHOD_TERMINAL_SEND_PRESENTATION_META => {
                let args = request.get("args").cloned().unwrap_or(Value::Null);
                let value = request.get("value").cloned().unwrap_or(Value::Null);
                json!(crate::terminal_tools::presentation_meta_send(&args, &value))
            }
            METHOD_TERMINAL_FINALIZE => {
                return serve_terminal_finalize(self, &request);
            }
            METHOD_WEB_SEARCH_EXECUTE => {
                return self.serve_web_search_body(&request);
            }
            METHOD_WEB_FETCH_EXECUTE => {
                return self.serve_web_fetch_body(&request);
            }
            METHOD_WEB_SEARCH_RENDER => {
                let value = request.get("value").cloned().unwrap_or(Value::Null);
                // The consumer decodes this reply as `Vec<ContentBlock>`; the
                // wrapper lives in one place so the shape cannot drift back to
                // a bare string.
                crate::web_tools::render_search_output(&value)
            }
            METHOD_WEB_FETCH_RENDER => {
                let value = request.get("value").cloned().unwrap_or(Value::Null);
                crate::web_tools::render_fetch_output(
                    &value,
                    self.web_config.fetch_max_output_chars,
                )
            }
            METHOD_WEB_SEARCH_PRESENT_CALL => {
                let args = request.get("args").cloned().unwrap_or(Value::Null);
                json!(crate::web_tools::present_search_call(&args))
            }
            METHOD_WEB_FETCH_PRESENT_CALL => {
                let args = request.get("args").cloned().unwrap_or(Value::Null);
                json!(crate::web_tools::present_fetch_call(&args))
            }
            METHOD_WEB_SEARCH_PRESENT_RESULT => {
                let args = request.get("args").cloned().unwrap_or(Value::Null);
                let result = request.get("result").cloned().unwrap_or(Value::Null);
                crate::web_tools::present_search_result(&args, &result).unwrap_or(Value::Null)
            }
            METHOD_WEB_FETCH_PRESENT_RESULT => {
                let args = request.get("args").cloned().unwrap_or(Value::Null);
                let result = request.get("result").cloned().unwrap_or(Value::Null);
                crate::web_tools::present_fetch_result(&args, &result).unwrap_or(Value::Null)
            }
            METHOD_WEB_SEARCH_PRESENTATION_META => {
                let value = request.get("value").cloned().unwrap_or(Value::Null);
                json!(crate::web_tools::search_meta_from_value(&value))
            }
            METHOD_WEB_FETCH_PRESENTATION_META => {
                let value = request.get("value").cloned().unwrap_or(Value::Null);
                json!(crate::web_tools::fetch_meta_from_value(
                    &value,
                    self.web_config.fetch_max_output_chars
                ))
            }
            METHOD_PLAN_POLICY_SECTION => {
                return self.serve_plan_section_text(&request, false);
            }
            METHOD_PLAN_STATUS_SECTION => {
                return self.serve_plan_section_text(&request, true);
            }
            METHOD_SIDECHAT_POLICY_SECTION => {
                return self.serve_sidechat_section_text(&request, false);
            }
            METHOD_SIDECHAT_REPLACEMENT_SECTION => {
                return self.serve_sidechat_section_text(&request, true);
            }
            METHOD_SIDE_CONVERSATIONS_VIEW => {
                let state: crate::side_conversations::State =
                    serde_json::from_value(state_of(&request)?).map_err(|error| {
                        format!("sideConversations view state decode failed: {error}")
                    })?;
                json!({ "value": state.view() })
            }
            METHOD_PERSISTENT_SHELL_REGISTRATIONS => Self::serve_persistent_shell_registrations(
                &request,
                self.persistent_config.description.as_deref(),
            )?,
            METHOD_REGISTER_ENV_CONTRIBUTOR => {
                let contributor = crate::shell_env::StaticContributor::from_wire(&request)?;
                self.env
                    .register(Box::new(contributor))
                    .map_err(|error| format!("environment contributor refused: {error}"))?;
                json!({ "registered": true })
            }
            other => return Err(format!("unknown {PLUGIN_NAME} method {other}")),
        };
        serde_json::to_vec(&reply)
            .map_err(|error| format!("builtin-tools reply encode failed: {error}"))
    }

    /// Builds the persistent-shell registration documents one preset's
    /// mount forwards to the tools registry (the preset executor's
    /// additive face).
    ///
    /// The dsh preset mounts the persistent-shell group into the agent's
    /// scope, so its `bash`/`pwsh` tool names never collide with the plain
    /// pair (the two packages never co-load). fr's registry carries one
    /// global plain pair; the per-session overlay is the exact analogue.
    /// This face is deliberately read-only: the caller (fr-agent-preset)
    /// owns the registry write, so the require chain never nests
    /// builtin → tools (a nested chain trips dougong's reentrancy guard
    /// under concurrent mounts — the 2026-12-10 cordis mount receipt).
    ///
    /// # Errors
    ///
    /// The missing agent or an unknown tool name.
    fn serve_persistent_shell_registrations(
        request: &Value,
        row_description: Option<&str>,
    ) -> Result<Value, String> {
        let agent = request
            .get("agent")
            .and_then(Value::as_str)
            .filter(|agent| !agent.is_empty())
            .ok_or_else(|| {
                "builtin-tools persistent-shell-registrations requires agent".to_owned()
            })?;
        let requested: Vec<&str> = match request.get("tools") {
            None | Some(Value::Null) => Vec::new(),
            Some(Value::Array(items)) => {
                let mut names = Vec::with_capacity(items.len());
                for item in items {
                    let name = item.as_str().ok_or_else(|| {
                        "builtin-tools persistent-shell-registrations tools must be strings"
                            .to_owned()
                    })?;
                    if !matches!(name, "bash" | "pwsh") {
                        return Err(format!(
                            "builtin-tools persistent-shell-registrations: unknown persistent tool {name:?} (expected \"bash\" or \"pwsh\")"
                        ));
                    }
                    names.push(name);
                }
                names
            }
            Some(_) => {
                return Err(
                    "builtin-tools persistent-shell-registrations tools must be an array"
                        .to_owned(),
                );
            }
        };
        let descriptions = match request.get("descriptions") {
            None | Some(Value::Null) => serde_json::Map::new(),
            Some(Value::Object(map)) => map.clone(),
            Some(_) => {
                return Err(
                    "builtin-tools persistent-shell-registrations descriptions must be an object"
                        .to_owned(),
                );
            }
        };
        let mut registrations = Vec::with_capacity(requested.len());
        for name in requested {
            let mut registration = match name {
                "bash" => crate::plugin_shell::persistent_bash_registration(),
                _ => crate::plugin_shell::persistent_pwsh_registration(),
            };
            if let Some(description) = descriptions.get(name).and_then(Value::as_str)
                && !description.is_empty()
            {
                registration["description"] = json!(description);
            } else if let Some(description) = row_description {
                registration["description"] = json!(description);
            }
            registration["agent"] = json!(agent);
            registrations.push(registration);
        }
        Ok(json!({ "agent": agent, "registrations": registrations }))
    }

    /// Serves one goal tool body: decodes the execution frame, runs
    /// the goal body, and maps the outcome onto the wire body protocol
    /// (the coded error family keeps its code).
    fn serve_goal_body(
        &self,
        body: impl Fn(
            &crate::goal_service::Goals,
            Value,
            Option<&str>,
        ) -> Result<Value, crate::tools::BodyError>,
        call: &Value,
    ) -> Result<Vec<u8>, String> {
        let agent = call.get("agent").and_then(Value::as_str);
        let arguments = call.get("arguments").cloned().unwrap_or(Value::Null);
        match body(&self.goals, arguments, agent) {
            Ok(value) => serde_json::to_vec(&json!({ "value": value }))
                .map_err(|error| format!("body reply encode failed: {error}")),
            Err(error) => {
                let body = match error.code {
                    Some(code) => {
                        json!({ "error": { "code": code, "message": error.message, "name": error.name } })
                    }
                    None => json!({ "error": { "message": error.message, "name": error.name } }),
                };
                serde_json::to_vec(&body)
                    .map_err(|error| format!("body error encode failed: {error}"))
            }
        }
    }

    /// Serves one job tool body: the same wire body protocol over the
    /// seams and the shared notice state (the kill body consumes the
    /// ledger; the read/list bodies ignore it).
    fn serve_job_body(
        &self,
        body: impl Fn(
            &dyn crate::tools::Seams,
            Value,
            Option<&str>,
            Arc<crate::job_tools::NoticeState>,
        ) -> Result<Value, crate::tools::BodyError>,
        arguments: Value,
        agent: Option<&str>,
        notices: Arc<crate::job_tools::NoticeState>,
    ) -> Result<Vec<u8>, String> {
        match body(self.seams.as_ref(), arguments, agent, notices) {
            Ok(value) => serde_json::to_vec(&json!({ "value": value }))
                .map_err(|error| format!("body reply encode failed: {error}")),
            Err(error) => {
                let body = match error.code {
                    Some(code) => {
                        json!({ "error": { "code": code, "message": error.message, "name": error.name } })
                    }
                    None => json!({ "error": { "message": error.message, "name": error.name } }),
                };
                serde_json::to_vec(&body)
                    .map_err(|error| format!("body error encode failed: {error}"))
            }
        }
    }

    /// Serves one tool body: decodes the execution frame, runs the dsh
    /// twin pipeline, and maps the outcome onto the wire body protocol.
    fn serve_execute(
        &self,
        variant: tools::ShellVariant,
        request: &Value,
    ) -> Result<Vec<u8>, String> {
        let call = request
            .get("call")
            .ok_or_else(|| "builtin-tools execute payload requires call".to_string())?;
        let call_id = call
            .get("call_id")
            .and_then(Value::as_str)
            .unwrap_or_default();
        let root_call_id = call
            .get("root_call_id")
            .and_then(Value::as_str)
            .unwrap_or(call_id);
        let agent = call.get("agent").and_then(Value::as_str);
        let arguments = call.get("arguments").cloned().unwrap_or(Value::Null);
        match tools::execute(
            variant,
            self.seams.as_ref(),
            &self.env,
            &arguments,
            call_id,
            root_call_id,
            agent,
        ) {
            Ok(value) => serde_json::to_vec(&json!({ "value": value }))
                .map_err(|error| format!("body reply encode failed: {error}")),
            Err(error) => {
                let body = match error.code {
                    Some(code) => {
                        json!({ "error": { "code": code, "message": error.message, "name": error.name } })
                    }
                    None => json!({ "error": { "message": error.message, "name": error.name } }),
                };
                serde_json::to_vec(&body)
                    .map_err(|error| format!("body error encode failed: {error}"))
            }
        }
    }
}

impl BuiltinTools {
    /// Serves one `web_search` body (the fr-tools body protocol:
    /// `{call}` in, `{value}|{error}` out; the bounds ride the baked
    /// tool-web composition).
    fn serve_web_search_body(&self, request: &Value) -> Result<Vec<u8>, String> {
        let call = request
            .get("call")
            .ok_or_else(|| "builtin-tools execute payload requires call".to_string())?;
        let arguments = call.get("arguments").cloned().unwrap_or(Value::Null);
        match crate::web_tools::execute_search(
            &self.web,
            self.web_config.search_provider.as_deref(),
            &arguments,
            self.web_config.search_max_results,
            self.web_config.search_max_queries,
        ) {
            Ok(value) => serde_json::to_vec(&json!({ "value": value }))
                .map_err(|error| format!("body reply encode failed: {error}")),
            Err(error) => serde_json::to_vec(&json!({
                "error": {
                    "code": error.code,
                    "message": error.message,
                    "name": error.name,
                },
            }))
            .map_err(|error| format!("body error encode failed: {error}")),
        }
    }

    /// Serves one `web_fetch` body (the same protocol; the output cap
    /// rides the baked `fetchMaxOutputChars` default).
    fn serve_web_fetch_body(&self, request: &Value) -> Result<Vec<u8>, String> {
        let call = request
            .get("call")
            .ok_or_else(|| "builtin-tools execute payload requires call".to_string())?;
        let arguments = call.get("arguments").cloned().unwrap_or(Value::Null);
        match crate::web_tools::execute_fetch(
            &self.web,
            self.web_config.fetch_provider.as_deref(),
            &arguments,
        ) {
            Ok(value) => serde_json::to_vec(&json!({ "value": value }))
                .map_err(|error| format!("body reply encode failed: {error}")),
            Err(error) => serde_json::to_vec(&json!({
                "error": {
                    "code": error.code,
                    "message": error.message,
                    "name": error.name,
                },
            }))
            .map_err(|error| format!("body error encode failed: {error}")),
        }
    }

    /// Serves one terminal body (the ask-arm shape: the frame rides
    /// whole; the `BodyError` family encodes the code field).
    fn serve_terminal_body(
        &self,
        body: fn(
            &dyn crate::tools::Seams,
            &Value,
            &crate::terminal_tools::TerminalConfig,
        ) -> Result<Value, crate::tools::BodyError>,
        request: &Value,
    ) -> Result<Vec<u8>, String> {
        let call = request
            .get("call")
            .ok_or_else(|| "builtin-tools execute payload requires call".to_string())?;
        match body(self.seams(), call, &self.terminal_config) {
            Ok(value) => serde_json::to_vec(&json!({ "value": value }))
                .map_err(|error| format!("body reply encode failed: {error}")),
            Err(error) => serde_json::to_vec(&json!({
                "error": {
                    "code": error.code,
                    "message": error.message,
                    "name": error.name,
                }
            }))
            .map_err(|error| format!("body error encode failed: {error}")),
        }
    }

    /// Serves one persistent body (the dialect table picks the twin).
    fn serve_persistent_body(
        &self,
        dialect: crate::persistent::Dialect,
        request: &Value,
    ) -> Result<Vec<u8>, String> {
        let call = request
            .get("call")
            .ok_or_else(|| "builtin-tools execute payload requires call".to_string())?;
        match crate::persistent::execute_persistent_with_config(
            &self.persistent_shells,
            self.seams(),
            &dialect,
            &self.persistent_config,
            call,
        ) {
            Ok(value) => serde_json::to_vec(&json!({ "value": value }))
                .map_err(|error| format!("body reply encode failed: {error}")),
            Err(error) => serde_json::to_vec(&json!({
                "error": {
                    "code": error.code,
                    "message": error.message,
                    "name": error.name,
                }
            }))
            .map_err(|error| format!("body error encode failed: {error}")),
        }
    }
}

/// Serves one finalize listener call over the post-execute CPS protocol
/// (the dsh `finalizeContent` carrier; the spill-serve judgment): the
/// enter leg parks the call and result and answers delegate; the exit
/// leg takes the downstream decision and, when the fitting applies,
/// replaces the content with the byte-capped render.
fn serve_job_finalize(
    tools: &BuiltinTools,
    method: u32,
    request: &Value,
) -> Result<Vec<u8>, String> {
    let finalizes = tools.notices().finalizes();
    let token = request.get("token").and_then(Value::as_u64);
    let Some(token) = token else {
        return Err("finalize listener frame requires token".to_owned());
    };
    if request.get("leg").and_then(Value::as_str) == Some("enter") {
        let call = request.get("call").cloned().unwrap_or(Value::Null);
        let result = request.get("result").cloned().unwrap_or(Value::Null);
        finalizes
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .insert((method, token), (call, result));
        return serde_json::to_vec(&json!({ "kind": "delegate" }))
            .map_err(|error| format!("finalize reply encode failed: {error}"));
    }
    let Some((call, result)) = finalizes
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .remove(&(method, token))
    else {
        return Err(format!(
            "finalize exit leg has no parked enter for token {token}"
        ));
    };
    let decision = request.get("decision").cloned().unwrap_or(Value::Null);
    if decision.get("kind").and_then(Value::as_str) != Some("accept") {
        // A downstream replacement or block rides through verbatim: the
        // dsh finalizer only adjusts the default rendering.
        return serde_json::to_vec(&json!({ "kind": "final", "decision": decision }))
            .map_err(|error| format!("finalize reply encode failed: {error}"));
    }
    let Some(content) = finalize_job_content(tools, &call, &result) else {
        return serde_json::to_vec(&json!({ "kind": "final", "decision": decision }))
            .map_err(|error| format!("finalize reply encode failed: {error}"));
    };
    let contexts = decision
        .get("additionalContexts")
        .cloned()
        .unwrap_or_else(|| json!([]));
    serde_json::to_vec(&json!({
        "kind": "final",
        "decision": {
            "kind": "accept",
            "content": content,
            "additionalContexts": contexts,
        },
    }))
    .map_err(|error| format!("finalize reply encode failed: {error}"))
}

/// Serves one terminal finalize listener call (the jobs
/// finalize-serve judgment over the terminal parks table): the enter
/// leg parks, the exit leg bounds the single text block against the
/// result cap.
fn serve_terminal_finalize(tools: &BuiltinTools, request: &Value) -> Result<Vec<u8>, String> {
    let token = request.get("token").and_then(Value::as_u64);
    let Some(token) = token else {
        return Err("finalize listener frame requires token".to_owned());
    };
    if request.get("leg").and_then(Value::as_str) == Some("enter") {
        let call = request.get("call").cloned().unwrap_or(Value::Null);
        let result = request.get("result").cloned().unwrap_or(Value::Null);
        tools.terminal_finalizes().insert(token, call, result);
        return serde_json::to_vec(&json!({ "kind": "delegate" }))
            .map_err(|error| format!("finalize reply encode failed: {error}"));
    }
    let Some((call, result)) = tools.terminal_finalizes().remove(token) else {
        return Err(format!(
            "finalize exit leg has no parked enter for token {token}"
        ));
    };
    let decision = request.get("decision").cloned().unwrap_or(Value::Null);
    if decision.get("kind").and_then(Value::as_str) != Some("accept") {
        // A downstream replacement or block rides through verbatim: the
        // dsh finalizer only adjusts the default rendering.
        return serde_json::to_vec(&json!({ "kind": "final", "decision": decision }))
            .map_err(|error| format!("finalize reply encode failed: {error}"));
    }
    let Some(content) = crate::terminal_tools::finalize_terminal_content_with(
        &call,
        &result,
        tools.terminal_config().max_result_bytes,
    ) else {
        return serde_json::to_vec(&json!({ "kind": "final", "decision": decision }))
            .map_err(|error| format!("finalize reply encode failed: {error}"));
    };
    let contexts = decision
        .get("additionalContexts")
        .cloned()
        .unwrap_or_else(|| json!([]));
    serde_json::to_vec(&json!({
        "kind": "final",
        "decision": {
            "kind": "accept",
            "content": content,
            "additionalContexts": contexts,
        },
    }))
    .map_err(|error| format!("finalize reply encode failed: {error}"))
}

/// The push-state part of one view request (`{state}`).
///
/// # Errors
///
/// Returns the shape refusal text when the payload carries no state.
fn state_of(request: &Value) -> Result<Value, String> {
    request
        .get("state")
        .cloned()
        .ok_or_else(|| "projection view requires a state".to_owned())
}

/// The `todos` unit's wire view (dsh `view: state => state`).
fn view_todos(request: &Value) -> Result<Value, String> {
    state_of(request)
}

/// The `goal` unit's wire view (dsh `view: state => state.current`).
fn view_goal(request: &Value) -> Result<Value, String> {
    Ok(state_of(request)?
        .get("current")
        .cloned()
        .unwrap_or(Value::Null))
}

/// The `userQuestions` unit's wire view (`view: state => state.questions`).
fn view_user_questions(request: &Value) -> Result<Value, String> {
    let state: crate::user_questions::FoldState = serde_json::from_value(state_of(request)?)
        .map_err(|error| format!("userQuestions view state decode failed: {error}"))?;
    serde_json::to_value(state.questions)
        .map_err(|error| format!("userQuestions view encode failed: {error}"))
}

/// The `plan` unit's wire view (the plan-mode `wire_view` crop).
fn view_plan(request: &Value) -> Result<Value, String> {
    let state: crate::plan_mode::PlanUnitState = serde_json::from_value(state_of(request)?)
        .map_err(|error| format!("plan view state decode failed: {error}"))?;
    Ok(crate::plan_mode::wire_view(&state))
}

/// The dsh `finalizeJobContent`: the producer's cap for the named job
/// bounds the rendered content — the default rendering keeps its
/// output/status split only while intact; anything else gets the
/// single-text tail fit; a multi-block or non-text content passes
/// through.
fn finalize_job_content(tools: &BuiltinTools, call: &Value, result: &Value) -> Option<Vec<Value>> {
    let max_bytes = visible_output_limit(tools.seams(), call)?;
    let is_error = result.get("kind").and_then(Value::as_str) == Some("failure");
    let content_blocks = result.get("content").and_then(Value::as_array)?.clone();
    if call.get("name").and_then(Value::as_str) == Some("job_output") && !is_error {
        let value = result.get("value").cloned().unwrap_or(Value::Null);
        let text = value.get("text").and_then(Value::as_str).unwrap_or("");
        let body = if text.is_empty() {
            "(no new output)".to_owned()
        } else {
            text.to_owned()
        };
        let content = body.strip_suffix('\n').unwrap_or(&body).to_owned();
        let suffix = format!(
            "\n{}",
            crate::job_tools::status_line(&value.get("job").cloned().unwrap_or(Value::Null))
        );
        if raw_single_text(&content_blocks) == Some(format!("{content}{suffix}")) {
            return Some(vec![json!({
                "type": "text",
                "text": crate::job_tools::fit_with_suffix(
                    &content,
                    &suffix,
                    Some(max_bytes),
                    "\n[output truncated]",
                ),
            })]);
        }
    }
    bound_single_text(&content_blocks, max_bytes)
}

/// The producer's cap for the job a `job_output` or `job_kill` call
/// names, when it is visible to the caller (dsh `visibleOutputLimit`).
fn visible_output_limit(seams: &dyn crate::tools::Seams, call: &Value) -> Option<f64> {
    let name = call.get("name").and_then(Value::as_str)?;
    if name != "job_output" && name != "job_kill" {
        return None;
    }
    let job_id = call
        .get("arguments")
        .and_then(|arguments| arguments.get("job_id"))
        .and_then(Value::as_str)?;
    if job_id.is_empty() {
        return None;
    }
    let jobs = seams
        .jobs_list(call.get("agent").and_then(Value::as_str))
        .ok()?;
    jobs.as_array()?.iter().find_map(|job| {
        let matches = job.get("id").and_then(Value::as_str) == Some(job_id);
        matches.then(|| job.get("output_limit_bytes").and_then(Value::as_f64))?
    })
}

/// The exactly-one-text-block shape test (dsh `rawSingleText`).
fn raw_single_text(content: &[Value]) -> Option<String> {
    if content.len() != 1 {
        return None;
    }
    let block = &content[0];
    if block.get("type").and_then(Value::as_str) != Some("text") {
        return None;
    }
    block.get("text").and_then(Value::as_str).map(str::to_owned)
}

/// The single-text tail fit (dsh `boundSingleText`): one text block
/// bounds; anything else passes through untouched.
fn bound_single_text(content: &[Value], max_bytes: f64) -> Option<Vec<Value>> {
    if content.len() != 1 {
        return None;
    }
    let block = &content[0];
    if block.get("type").and_then(Value::as_str) != Some("text") {
        return None;
    }
    let text = block.get("text").and_then(Value::as_str)?;
    Some(vec![json!({
        "type": "text",
        "text": crate::job_tools::fit_with_suffix(text, "", Some(max_bytes), "\n[result truncated]"),
    })])
}

/// Renders one canonical output value onto the model-facing text block
/// (dsh `output.render`): the background acknowledgement, the promoted
/// hand-off, or the finished-run marker stack.
#[must_use]
pub fn render_value(_args: &Value, value: &Value) -> Vec<Value> {
    let text = match value.get("kind").and_then(Value::as_str) {
        Some("background") => format!(
            "started background job {}",
            value
                .get("jobId")
                .and_then(Value::as_str)
                .unwrap_or_default()
        ),
        Some("promoted") => render::render_promoted(
            value
                .get("jobId")
                .and_then(Value::as_str)
                .unwrap_or_default(),
            value
                .get("timeoutMs")
                .and_then(Value::as_f64)
                .unwrap_or_default(),
            value
                .get("output")
                .and_then(Value::as_str)
                .unwrap_or_default(),
        ),
        _ => render::render_result(value, &ESCALATION_MODES),
    };
    vec![json!({ "type": "text", "text": text })]
}

/// The describe surface's method names (the registration reality: the
/// two shell tools' bands, the read/write/edit/glob/grep bands, the
/// spill listeners, the editor band, the todo band, the goal band, the
/// three job bands with their finalize listeners, and the two
/// projection folds plus the jobless fold; excluded surfaces never
/// appear here).
/// The pre-16d band rows (the assembly's standing face).
const DESCRIBE_BASE_METHODS: [&str; 93] = [
    "describe",
    "bash.execute",
    "bash.render",
    "bash.presentResult",
    "bash.presentCall",
    "presentationMeta",
    "pwsh.execute",
    "pwsh.render",
    "pwsh.presentCall",
    "pwsh.presentResult",
    "read.execute",
    "read.render",
    "read.presentCall",
    "read.presentResult",
    "read.presentationMeta",
    "read_image.execute",
    "read_image.render",
    "read_image.presentCall",
    "read_image.presentationMeta",
    "write.execute",
    "write.render",
    "write.presentCall",
    "write.presentResult",
    "write.presentationMeta",
    "edit.execute",
    "edit.render",
    "edit.presentCall",
    "edit.presentResult",
    "edit.presentationMeta",
    "glob.execute",
    "glob.render",
    "glob.presentCall",
    "glob.presentResult",
    "glob.presentationMeta",
    "glob.spill",
    "glob.describe",
    "search.caps.set",
    "grep.execute",
    "grep.render",
    "grep.presentCall",
    "grep.presentResult",
    "grep.presentationMeta",
    "grep.spill",
    "str_replace_editor.execute",
    "str_replace_editor.render",
    "str_replace_editor.presentCall",
    "todo.execute",
    "todo.render",
    "todo.presentCall",
    "get_goal.execute",
    "get_goal.render",
    "get_goal.presentCall",
    "create_goal.execute",
    "create_goal.render",
    "create_goal.presentCall",
    "update_goal.execute",
    "update_goal.render",
    "update_goal.presentCall",
    "job_output.execute",
    "job_output.render",
    "job_output.presentCall",
    "job_list.execute",
    "job_list.render",
    "job_list.presentCall",
    "job_kill.execute",
    "job_kill.render",
    "job_kill.presentCall",
    "job_output.finalize",
    "job_kill.finalize",
    "schedule_create.execute",
    "schedule_create.render",
    "schedule_create.presentCall",
    "schedule_list.execute",
    "schedule_list.render",
    "schedule_list.presentCall",
    "schedule_delete.execute",
    "schedule_delete.render",
    "schedule_delete.presentCall",
    "schedule_update.execute",
    "schedule_update.render",
    "schedule_update.presentCall",
    "todos.fold",
    "workingDirectory.fold",
    "goal.fold",
    "ask_user_question.execute",
    "ask_user_question.render",
    "exit_plan_mode.execute",
    "exit_plan_mode.render",
    "exit_plan_mode.presentCall",
    "exit_plan_mode.presentResult",
    "userQuestions.fold",
    "plan.fold",
    "plan-policy.text",
];

/// The 16d batch rows: the five session-query tools and the observe
/// face.
const DESCRIBE_SESSION_METHODS: [&str; 16] = [
    "session_search.execute",
    "session_search.render",
    "session_search.presentCall",
    "session_event_search.execute",
    "session_event_search.render",
    "session_event_search.presentCall",
    "session_trace.execute",
    "session_trace.render",
    "session_trace.presentCall",
    "session_event_trace.execute",
    "session_event_trace.render",
    "session_event_trace.presentCall",
    "session_event_read.execute",
    "session_event_read.render",
    "session_event_read.presentCall",
    "session-query.observe",
];

/// The 16e batch rows: the six terminal tools, the persistent pair,
/// and the shared finalize listener. The persistent rows carry the
/// artifact-side names (`bash_persistent`) because the registered tool
/// name itself collides with the plain `bash` band by design — the dsh
/// twins never co-load with the plain shell tools.
const DESCRIBE_TERMINAL_METHODS: [&str; 27] = [
    "terminal_send.execute",
    "terminal_send.render",
    "terminal_send.presentCall",
    "terminal_send.presentResult",
    "terminal_send.presentationMeta",
    "terminal_open.execute",
    "terminal_open.render",
    "terminal_open.presentCall",
    "terminal_read.execute",
    "terminal_read.render",
    "terminal_read.presentCall",
    "terminal_signal.execute",
    "terminal_signal.render",
    "terminal_signal.presentCall",
    "terminal_close.execute",
    "terminal_close.render",
    "terminal_close.presentCall",
    "terminal_list.execute",
    "terminal_list.render",
    "terminal_list.presentCall",
    "bash_persistent.execute",
    "bash_persistent.render",
    "bash_persistent.presentCall",
    "pwsh_persistent.execute",
    "pwsh_persistent.render",
    "pwsh_persistent.presentCall",
    "terminal.finalize",
];

/// The 16f batch rows: the two web tools' five faces each (the dsh
/// `tool-web` registration; the provider seam stays an in-crate domain
/// service and takes no selectors — the Q93-A judgment).
const DESCRIBE_WEB_METHODS: [&str; 10] = [
    "web_search.execute",
    "web_search.render",
    "web_search.presentCall",
    "web_search.presentResult",
    "web_search.presentationMeta",
    "web_fetch.execute",
    "web_fetch.render",
    "web_fetch.presentCall",
    "web_fetch.presentResult",
    "web_fetch.presentationMeta",
];

/// The working-directory tool's two faces (the dsh `tool-working-directory`
/// registration; the context-text provider and the projection fold moved
/// to the fr-working-directory service — the tool carries no prompt
/// section, so the registration reality is exactly these two selectors).
const DESCRIBE_WORKING_DIRECTORY_METHODS: [&str; 2] =
    ["workingDirectory.execute", "workingDirectory.render"];

/// The 16f batch-2 inspect rows: the two cordis-inspect tools' faces
/// (the dsh `tool-cordis` registration reality; the pair stays baked
/// off — the rows describe the service methods, not a mounted tool).
const DESCRIBE_INSPECT_METHODS: [&str; 6] = [
    "cordis_inspect_list.execute",
    "cordis_inspect_list.render",
    "cordis_inspect_list.presentCall",
    "cordis_inspect_query.execute",
    "cordis_inspect_query.render",
    "cordis_inspect_query.presentCall",
];

/// The 16f batch-2 lsp rows: the one tool's three faces (the dsh
/// `tool-lsp` registration reality; the tool stays baked off — the
/// rows describe the service methods, not a mounted tool).
const DESCRIBE_LSP_METHODS: [&str; 3] = ["lsp.execute", "lsp.render", "lsp.presentCall"];

/// The 16f batch-2 workspace-dependencies rows: the one tool's three
/// faces (the dsh `tool-workspace-dependencies` registration
/// reality; the tool stays baked off).
const DESCRIBE_WSD_METHODS: [&str; 3] = [
    "workspace_dependencies.execute",
    "workspace_dependencies.render",
    "workspace_dependencies.presentCall",
];
const DESCRIBE_PLUGIN_MANAGER_METHODS: [&str; 3] = [
    "plugin_manager.execute",
    "plugin_manager.render",
    "plugin_manager.presentCall",
];

/// The 16f batch-2 skill rows: the one tool's three faces (the dsh
/// `tool-skill` registration reality; the pre-step seam is the
/// `'skills'` service's own selector band and takes no builtin-tools
/// describe row).
const DESCRIBE_SKILL_METHODS: [&str; 3] = ["skill.execute", "skill.render", "skill.presentCall"];

const fn describe_methods() -> [&'static str; 166] {
    let mut index = 0;
    let mut methods: [&'static str; 166] = [""; 166];
    while index < 93 {
        methods[index] = DESCRIBE_BASE_METHODS[index];
        index += 1;
    }
    let mut session_index = 0;
    while session_index < 16 {
        methods[93 + session_index] = DESCRIBE_SESSION_METHODS[session_index];
        session_index += 1;
    }
    let mut terminal_index = 0;
    while terminal_index < 27 {
        methods[109 + terminal_index] = DESCRIBE_TERMINAL_METHODS[terminal_index];
        terminal_index += 1;
    }
    let mut web_index = 0;
    while web_index < 10 {
        methods[136 + web_index] = DESCRIBE_WEB_METHODS[web_index];
        web_index += 1;
    }
    let mut working_directory_index = 0;
    while working_directory_index < 2 {
        methods[146 + working_directory_index] =
            DESCRIBE_WORKING_DIRECTORY_METHODS[working_directory_index];
        working_directory_index += 1;
    }
    let mut inspect_index = 0;
    while inspect_index < 6 {
        methods[148 + inspect_index] = DESCRIBE_INSPECT_METHODS[inspect_index];
        inspect_index += 1;
    }
    let mut lsp_index = 0;
    while lsp_index < 3 {
        methods[154 + lsp_index] = DESCRIBE_LSP_METHODS[lsp_index];
        lsp_index += 1;
    }
    let mut wsd_index = 0;
    while wsd_index < 3 {
        methods[157 + wsd_index] = DESCRIBE_WSD_METHODS[wsd_index];
        wsd_index += 1;
    }
    let mut plugin_manager_index = 0;
    while plugin_manager_index < 3 {
        methods[160 + plugin_manager_index] = DESCRIBE_PLUGIN_MANAGER_METHODS[plugin_manager_index];
        plugin_manager_index += 1;
    }
    let mut skill_index = 0;
    while skill_index < 3 {
        methods[163 + skill_index] = DESCRIBE_SKILL_METHODS[skill_index];
        skill_index += 1;
    }
    methods
}

#[cfg(test)]
mod tests {
    #[test]
    fn persistent_shell_registrations_honor_preset_descriptions() {
        let reply = super::BuiltinTools::serve_persistent_shell_registrations(
            &serde_json::json!({
                "agent": "a1",
                "tools": ["bash"],
                "descriptions": {"bash": "Run commands in a bash shell\n* custom"},
            }),
            None,
        )
        .expect("registrations");
        assert_eq!(
            reply["registrations"][0]["description"],
            serde_json::json!("Run commands in a bash shell\n* custom")
        );
        let defaulted = super::BuiltinTools::serve_persistent_shell_registrations(
            &serde_json::json!({
                "agent": "a1",
                "tools": ["bash"],
            }),
            None,
        )
        .expect("default registrations");
        assert!(
            defaulted["registrations"][0]["description"]
                .as_str()
                .is_some_and(|text| text.starts_with("Run commands in a persistent bash shell")),
            "an absent override keeps the baked description"
        );
        let row_overridden = super::BuiltinTools::serve_persistent_shell_registrations(
            &serde_json::json!({
                "agent": "a1",
                "tools": ["bash", "pwsh"],
            }),
            Some("Run commands in the deployed shell"),
        )
        .expect("row-description registrations");
        for registration in row_overridden["registrations"]
            .as_array()
            .expect("registrations array")
        {
            assert_eq!(
                registration["description"],
                serde_json::json!("Run commands in the deployed shell"),
                "the row description override reaches both persistent twins"
            );
        }
    }

    /// The declared surface never names an excluded tool: `plugin_market`
    /// (PRD 19.1) stays absent while the shell group rides its two bands
    /// (the builtin-tools contract's exclusion clause).
    #[test]
    fn describe_surface_excludes_plugin_market() {
        let methods = super::describe_methods();
        assert!(
            methods.iter().all(|name| !name.contains("plugin_market")),
            "{methods:?}"
        );
        assert!(methods.contains(&"bash.execute"));
        assert!(methods.contains(&"pwsh.execute"));
    }

    /// The 16f rows complete the web face: the two tools' five faces
    /// each (146 selectors total with the working-directory band).
    #[test]
    fn describe_surface_carries_the_web_pair() {
        let methods = super::describe_methods();
        assert_eq!(methods.len(), 166);
        for name in [
            "web_search.execute",
            "web_search.presentResult",
            "web_search.presentationMeta",
            "web_fetch.execute",
            "web_fetch.presentCall",
            "web_fetch.presentationMeta",
        ] {
            assert!(methods.contains(&name), "missing {name}");
        }
    }

    /// The working-directory band rides its two tool faces (the
    /// context provider and the fold moved to the fr-working-directory
    /// service) and the inspect pair rides its six faces.
    #[test]
    fn describe_surface_carries_the_working_directory_band() {
        let methods = super::describe_methods();
        assert_eq!(methods.len(), 166);
        for name in [
            "workingDirectory.execute",
            "workingDirectory.render",
            "cordis_inspect_list.execute",
            "cordis_inspect_query.presentCall",
        ] {
            assert!(methods.contains(&name), "missing {name}");
        }
    }

    /// The 16e rows complete the surface: the six terminal bands, the
    /// persistent twins' artifact-side rows, and the shared finalize
    /// listener.
    #[test]
    fn describe_surface_carries_the_terminal_family() {
        let methods = super::describe_methods();
        assert_eq!(methods.len(), 166);
        for name in [
            "terminal_send.execute",
            "terminal_send.presentResult",
            "terminal_send.presentationMeta",
            "terminal_open.presentCall",
            "terminal_read.execute",
            "terminal_signal.render",
            "terminal_close.presentCall",
            "terminal_list.render",
            "bash_persistent.execute",
            "pwsh_persistent.presentCall",
            "terminal.finalize",
        ] {
            assert!(methods.contains(&name), "missing {name}");
        }
    }

    /// The 16f batch-2 skill rows complete the surface: the loader's
    /// three faces (execute/render/presentCall; no presentResult,
    /// presentationMeta, or section — the dsh `tool-skill` partial
    /// face).
    #[test]
    fn describe_surface_carries_the_skill_band() {
        let methods = super::describe_methods();
        assert_eq!(methods.len(), 166);
        assert_eq!(
            &methods[163..],
            &["skill.execute", "skill.render", "skill.presentCall",]
        );
        for absent in [
            "skill.presentResult",
            "skill.presentationMeta",
            "skill.finalize",
        ] {
            assert!(!methods.contains(&absent), "absent: {absent}");
        }
    }
}
