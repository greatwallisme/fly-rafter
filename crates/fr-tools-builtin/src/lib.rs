// Rust guideline compliant 2026-10-29
//! The built-in model tools' domain layer: dsh `tool-bash` +
//! `tool-pwsh` + `shell-env` + `working-directory`, one crate per PRD
//! 4.5 and Q93-A.
//!
//! The crate carries the full built-in tool set and its in-crate domain
//! services. The shell-group tools consume their executor through the
//! fr-shell wire faces (`'shell'` resolve/start/result, `'jobs'`
//! wait/read/kill/remove); the dougong per-instance lock spans a whole
//! wire call, so the tool bodies never block on their own service and
//! every cross-plugin wait rides the registry's bounded faces.
//!
//! The job-backed registration is the only variant (the M1 composition
//! always has `jobs`): dsh's foreground-only switch arm is structurally
//! dead here and stays documented rather than implemented. Method
//! selectors on the `'builtin-tools'` service: 0 describe, bash
//! 1 execute / 2 render / 3 presentCall / 4 presentResult, pwsh
//! 11-14, the shared projection fold at 900. The schema constants are
//! script-extracted from the dsh docs/tool-catalog.md ([`catalog_gen`];
//! the Q95-A ruling) and frozen by the in-crate verify tests.

//! The 16b file group adds the fs domain, the observation gate, the
//! fence, the read/write/edit tool bodies, and the contextual-diff
//! engine ([`fs_types`], [`fsio`], [`fs_domain`], [`observation`],
//! [`fence`], [`fs_read_render`], [`fs_diff`], [`fs_sandbox`],
//! [`fs_tools`]), then the discovery group — the glob/grep ripgrep
//! spawns with their capped-result spill listeners ([`search_core`],
//! [`search_views`], [`search_tools`]) — and the opt-in
//! `str_replace_editor` ([`sre_tools`]).
//!
//! The domain vocabulary lands module-for-module ([`shell_env`],
//! [`render`], [`schema`], [`tools`],
//! [`service`], [`plugin_shell`], [`catalog_gen`], and the test-only
//! catalog-freeze verifier). The working-directory domain itself (the
//! projection, the ensure/set legs, the notices, and the prompt
//! context) lives in the independent `fr-working-directory` plugin
//! since 18d; this crate keeps the tool body over its service.

pub mod apply_patch_tool;
pub mod ask_config;
pub mod attribution;
pub mod catalog_gen;
pub use fr_fs_domain::{fence, fs_domain, fs_patch, fs_types, fsio};
pub mod fs_diff;
pub mod fs_read_image;
pub mod fs_read_render;
pub mod fs_sandbox;
pub mod fs_tools;
pub mod goal;
pub mod goal_service;
pub mod goal_tools;
pub mod inspect_tools;
pub mod interaction_tools;
pub mod job_finalize;
pub mod job_notice;
pub mod job_tools;
pub mod observation;
pub mod persistent;
pub mod plan_controller;
pub mod plan_mode;
pub mod plugin_manager_live;
#[cfg(test)]
mod plugin_manager_live_tests;
pub mod plugin_manager_tools;
pub mod plugin_shell;
pub mod present_tool;
pub mod render;
pub mod schedule_forward;
#[cfg(test)]
mod schedule_forward_tests;
pub mod schedule_schema;
pub mod schedule_texts;
pub mod schema;
pub mod search_core;
pub mod search_tools;
pub mod search_views;
pub mod service;
pub mod session_list_metadata;
pub mod session_query;
pub mod session_query_time;
pub mod session_query_tools;
pub mod session_search_tools;
pub mod session_search_v4;
pub mod shell_env;
pub mod side_conversations;
pub mod skill_filesystem;
mod skill_remote;
pub mod skill_runtime;
mod skill_text;
pub mod skill_tools;
pub mod sre_tools;
pub mod subagent_wait;
pub mod terminal_render;
pub mod terminal_tools;
pub mod todo;
pub mod todo_reminder;
pub mod tool_texts_v4;
pub mod tools;
pub mod user_questions;
mod user_questions_wire;
#[cfg(test)]
mod verify;
pub mod web_config;
pub mod web_deepseek_api;
pub mod web_fetch_http;
pub mod web_seam;
pub mod web_search_deepseek;
pub mod web_search_exa;
pub mod web_search_perplexity;
pub mod web_tools;
pub mod wsd_tools;

#[cfg(test)]
mod session_list_metadata_tests;
#[cfg(test)]
mod subagent_wait_tests;
