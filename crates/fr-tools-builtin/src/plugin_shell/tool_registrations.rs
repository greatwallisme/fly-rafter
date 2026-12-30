use super::{
    HostLink, RegistrationRow, WebSection, register_finalize_listeners, register_spill_listeners,
    session_event_read_registration, session_event_search_registration,
    session_event_trace_registration, session_search_registration, session_trace_registration,
    step,
};
use serde_json::Value;
use serde_json::json;

impl WebSection {
    pub(super) const fn from_flags(search: bool, fetch: bool) -> Self {
        match (search, fetch) {
            (true, true) => Self::Both,
            (true, false) => Self::SearchOnly,
            (false, true) => Self::FetchOnly,
            (false, false) => Self::None,
        }
    }
}

/// Registers the tools (the fr-tools register face; the endpoints point
/// back at this artifact's own service). The read tool opts into sibling
/// overlap (`isConcurrencySafe`); the exclusives stay absent. The
/// glob/grep declarations carry the cooperative timeout budget; the
/// opt-in editor registers only when the composition bakes the knob on
/// (the M1 bundle leaves it off).
#[expect(
    clippy::too_many_lines,
    reason = "the tuple table mirrors the dsh registrations one arm per tool; splitting it would hide the correspondence"
)]
pub(super) fn register_tools(
    link: &HostLink,
    advertise_escalation: bool,
    attachments_mounted: bool,
    web_config: &crate::web_config::WebConfig,
    terminal_config: &crate::terminal_tools::TerminalConfig,
    ask_config: &crate::ask_config::AskConfig,
) -> Option<()> {
    let tools: Vec<RegistrationRow> = vec![
        (
            "bash",
            crate::schema::bash_description(),
            crate::schema::bash_parameters(
                terminal_config.enable_run_in_background,
                advertise_escalation,
                true,
            ),
            crate::schema::shell_output_schema(),
            false,
            crate::service::METHOD_BASH_EXECUTE,
            crate::service::METHOD_BASH_RENDER,
            crate::service::METHOD_BASH_PRESENT_CALL,
            crate::service::METHOD_BASH_PRESENT_RESULT,
            crate::service::METHOD_PRESENTATION_META,
            None,
            None,
        ),
        (
            "pwsh",
            crate::schema::pwsh_description(advertise_escalation),
            crate::schema::pwsh_parameters(
                terminal_config.enable_run_in_background,
                advertise_escalation,
                true,
            ),
            crate::schema::shell_output_schema(),
            false,
            crate::service::METHOD_PWSH_EXECUTE,
            crate::service::METHOD_PWSH_RENDER,
            crate::service::METHOD_PWSH_PRESENT_CALL,
            crate::service::METHOD_PWSH_PRESENT_RESULT,
            crate::service::METHOD_PRESENTATION_META,
            None,
            None,
        ),
        (
            "read",
            crate::catalog_gen::READ_DESCRIPTION.to_owned(),
            crate::schema::read_parameters(),
            crate::schema::read_output_schema(),
            true,
            crate::service::METHOD_READ_EXECUTE,
            crate::service::METHOD_READ_RENDER,
            crate::service::METHOD_READ_PRESENT_CALL,
            crate::service::METHOD_READ_PRESENT_RESULT,
            crate::service::METHOD_READ_PRESENTATION_META,
            None,
            None,
        ),
        (
            "write",
            crate::catalog_gen::WRITE_DESCRIPTION.to_owned(),
            crate::schema::write_parameters(advertise_escalation),
            crate::schema::write_output_schema(),
            false,
            crate::service::METHOD_WRITE_EXECUTE,
            crate::service::METHOD_WRITE_RENDER,
            crate::service::METHOD_WRITE_PRESENT_CALL,
            crate::service::METHOD_WRITE_PRESENT_RESULT,
            crate::service::METHOD_WRITE_PRESENTATION_META,
            None,
            None,
        ),
        (
            "edit",
            crate::catalog_gen::EDIT_DESCRIPTION.to_owned(),
            crate::schema::edit_parameters(advertise_escalation),
            crate::schema::edit_output_schema(),
            false,
            crate::service::METHOD_EDIT_EXECUTE,
            crate::service::METHOD_EDIT_RENDER,
            crate::service::METHOD_EDIT_PRESENT_CALL,
            crate::service::METHOD_EDIT_PRESENT_RESULT,
            crate::service::METHOD_EDIT_PRESENTATION_META,
            None,
            None,
        ),
        (
            "glob",
            crate::schema::glob_description(
                crate::search_core::baked_caps().sample_over_cap_glob_results,
            ),
            crate::schema::glob_parameters(),
            crate::schema::glob_output_schema(),
            false,
            crate::service::METHOD_GLOB_EXECUTE,
            crate::service::METHOD_GLOB_RENDER,
            crate::service::METHOD_GLOB_PRESENT_CALL,
            crate::service::METHOD_GLOB_PRESENT_RESULT,
            crate::service::METHOD_GLOB_PRESENTATION_META,
            Some(crate::search_core::baked_caps().timeout_ms),
            Some(crate::service::METHOD_GLOB_DESCRIBE),
        ),
        (
            "grep",
            crate::schema::grep_description(),
            crate::schema::grep_parameters(),
            crate::schema::grep_output_schema(),
            false,
            crate::service::METHOD_GREP_EXECUTE,
            crate::service::METHOD_GREP_RENDER,
            crate::service::METHOD_GREP_PRESENT_CALL,
            crate::service::METHOD_GREP_PRESENT_RESULT,
            crate::service::METHOD_GREP_PRESENTATION_META,
            Some(crate::search_core::baked_caps().timeout_ms),
            None,
        ),
    ];
    for (
        name,
        description,
        parameters,
        output_schema,
        concurrency_safe,
        execute,
        render_m,
        present_call,
        present_result,
        presentation_meta,
        timeout_ms,
        describe,
    ) in tools
    {
        let mut registration = json!({
            "name": name,
            "description": description,
            "parameters": parameters,
            "output": {
                "schema": output_schema,
                "render": {
                    "service": crate::service::SERVICE_NAME,
                    "method": render_m,
                },
                "presentationMeta": {
                    "service": crate::service::SERVICE_NAME,
                    "method": presentation_meta,
                },
            },
            "execute": { "service": crate::service::SERVICE_NAME, "method": execute },
            "presentCall": { "service": crate::service::SERVICE_NAME, "method": present_call },
            "presentResult": { "service": crate::service::SERVICE_NAME, "method": present_result },
        });
        if let Some(describe) = describe {
            registration["describe"] = serde_json::json!({
                "service": crate::service::SERVICE_NAME,
                "method": describe,
            });
        }
        if concurrency_safe {
            registration["isConcurrencySafe"] = serde_json::Value::Bool(true);
        }
        if let Some(timeout_ms) = timeout_ms {
            registration["timeoutMs"] = json!(timeout_ms);
        }
        if let Some(guidance) = guidance_for(name) {
            registration["guidance"] = guidance;
        }
        step(
            link,
            fr_wire::services::tools::SERVICE_NAME,
            fr_wire::services::tools::METHOD_REGISTER,
            serde_json::to_vec(&registration).ok()?.as_slice(),
        )?;
    }
    step(
        link,
        fr_wire::services::tools::SERVICE_NAME,
        fr_wire::services::tools::METHOD_REGISTER,
        serde_json::to_vec(&apply_patch_registration(advertise_escalation))
            .ok()?
            .as_slice(),
    )?;
    // The composition-conditional image tool rides the read family:
    // content-addressed attachment writes are idempotent, so concurrent
    // reads of the same file cannot conflict (the dsh
    // `isConcurrencySafe` judgment).
    if attachments_mounted {
        let registration = json!({
            "name": "read_image",
            "description": crate::catalog_gen::READ_IMAGE_DESCRIPTION.to_owned(),
            "parameters": crate::schema::read_image_parameters(),
            "output": {
                "schema": crate::schema::read_image_output_schema(),
                "render": {
                    "service": crate::service::SERVICE_NAME,
                    "method": crate::service::METHOD_READ_IMAGE_RENDER,
                },
                "presentationMeta": {
                    "service": crate::service::SERVICE_NAME,
                    "method": crate::service::METHOD_READ_IMAGE_PRESENTATION_META,
                },
            },
            "execute": {
                "service": crate::service::SERVICE_NAME,
                "method": crate::service::METHOD_READ_IMAGE_EXECUTE,
            },
            "presentCall": {
                "service": crate::service::SERVICE_NAME,
                "method": crate::service::METHOD_READ_IMAGE_PRESENT_CALL,
            },
            "isConcurrencySafe": true,
        });
        step(
            link,
            fr_wire::services::tools::SERVICE_NAME,
            fr_wire::services::tools::METHOD_REGISTER,
            serde_json::to_vec(&registration).ok()?.as_slice(),
        )?;
    }
    if crate::sre_tools::str_replace_editor_registered() {
        let registration = json!({
            "name": "str_replace_editor",
            "description": crate::schema::str_replace_editor_description(),
            "parameters": crate::schema::str_replace_editor_parameters(),
            "output": {
                "schema": crate::schema::str_replace_editor_output_schema(),
                "render": {
                    "service": crate::service::SERVICE_NAME,
                    "method": crate::service::METHOD_STR_REPLACE_EDITOR_RENDER,
                },
            },
            "execute": {
                "service": crate::service::SERVICE_NAME,
                "method": crate::service::METHOD_STR_REPLACE_EDITOR_EXECUTE,
            },
            "presentCall": {
                "service": crate::service::SERVICE_NAME,
                "method": crate::service::METHOD_STR_REPLACE_EDITOR_PRESENT_CALL,
            },
        });
        step(
            link,
            fr_wire::services::tools::SERVICE_NAME,
            fr_wire::services::tools::METHOD_REGISTER,
            serde_json::to_vec(&registration).ok()?.as_slice(),
        )?;
    }
    // The whole-list snapshot tool (dsh `tool-todo`; no opt-in gate, no
    // presentResult/presentationMeta endpoints — the partial-face
    // precedent). The baked `allow-parallel-in-progress` judgment mirrors
    // the headless bundle row (`true`).
    step(
        link,
        fr_wire::services::tools::SERVICE_NAME,
        fr_wire::services::tools::METHOD_REGISTER,
        serde_json::to_vec(&todo_write_registration())
            .ok()?
            .as_slice(),
    )?;
    // The deliverables declaration tool (dsh `tool-present`, the M5 web
    // face; PRD 19.2 entry 60). The partial-face precedent: exclusive
    // scheduling, no presentResult/presentationMeta — the dsh source
    // declares neither, only an `output.render`.
    step(
        link,
        fr_wire::services::tools::SERVICE_NAME,
        fr_wire::services::tools::METHOD_REGISTER,
        serde_json::to_vec(&present_registration()).ok()?.as_slice(),
    )?;
    // The three goal controls (dsh `tool-goal`; the same partial-face
    // shape: exclusive scheduling, no presentResult/presentationMeta,
    // the shared oneOf output contract).
    for registration in [
        get_goal_registration(),
        create_goal_registration(),
        update_goal_registration(),
    ] {
        step(
            link,
            fr_wire::services::tools::SERVICE_NAME,
            fr_wire::services::tools::METHOD_REGISTER,
            serde_json::to_vec(&registration).ok()?.as_slice(),
        )?;
    }
    // The three job controls (dsh `tool-jobs`; the same partial-face
    // shape: exclusive scheduling, no presentResult/presentationMeta;
    // the finalize listeners register separately below — the dsh
    // finalizeContent hook rides the post-execute CPS face).
    for registration in [
        job_output_registration(),
        job_list_registration(),
        job_kill_registration(),
    ] {
        step(
            link,
            fr_wire::services::tools::SERVICE_NAME,
            fr_wire::services::tools::METHOD_REGISTER,
            serde_json::to_vec(&registration).ok()?.as_slice(),
        )?;
    }
    // The four reminder controls (dsh `tool-schedule`; the same
    // partial-face shape: exclusive scheduling, no
    // presentResult/presentationMeta, the shared oneOf view/error
    // contract).
    for registration in [
        schedule_create_registration(),
        schedule_list_registration(),
        schedule_view_registration(),
        schedule_edit_registration(),
    ] {
        step(
            link,
            fr_wire::services::tools::SERVICE_NAME,
            fr_wire::services::tools::METHOD_REGISTER,
            serde_json::to_vec(&registration).ok()?.as_slice(),
        )?;
    }
    // The two interaction tools (dsh `tool-ask-user` legacy default +
    // the plan-mode exit tool; the Q16d-1A unconditional registration).
    // The five session-query tools ride the same unconditional
    // registration (Q16d-1A; the two search bodies carry the resolved
    // deadline, the three read bodies the concurrency-safe fact).
    for registration in [
        ask_user_question_registration(ask_config),
        exit_plan_mode_registration(),
        session_search_registration(),
        session_event_search_registration(),
        session_trace_registration(),
        session_event_trace_registration(),
        session_event_read_registration(),
    ] {
        step(
            link,
            fr_wire::services::tools::SERVICE_NAME,
            fr_wire::services::tools::METHOD_REGISTER,
            serde_json::to_vec(&registration).ok()?.as_slice(),
        )?;
    }
    // The two web tools (dsh `tool-web`: the `search`/`fetch` gates and
    // the per-tool timeout budgets come from the row config). An enabled
    // tool stays visible while its provider is unavailable — the
    // execution-time structured error is the dsh judgment.
    if web_config.search {
        step(
            link,
            fr_wire::services::tools::SERVICE_NAME,
            fr_wire::services::tools::METHOD_REGISTER,
            serde_json::to_vec(&web_search_registration(
                web_config.search_timeout_ms,
                web_config.search_max_queries,
            ))
            .ok()?
            .as_slice(),
        )?;
    }
    if web_config.fetch {
        step(
            link,
            fr_wire::services::tools::SERVICE_NAME,
            fr_wire::services::tools::METHOD_REGISTER,
            serde_json::to_vec(&web_fetch_registration(web_config.fetch_timeout_ms))
                .ok()?
                .as_slice(),
        )?;
    }
    // The skill loader (dsh `tool-skill`; the dsh base bundle mounts
    // the row unconditionally — the `BAKED_SKILL_TOOLS` toggle carries
    // the same judgment, and the toolVisible gate flips right after
    // the row lands: dsh `ctx.tools.get('skill', agent) === skillTool`).
    if crate::skill_tools::BAKED_SKILL_TOOLS {
        step(
            link,
            fr_wire::services::tools::SERVICE_NAME,
            fr_wire::services::tools::METHOD_REGISTER,
            serde_json::to_vec(&skill_registration()).ok()?.as_slice(),
        )?;
    }
    // The cordis-inspect pair (dsh `tool-cordis`; the dsh base bundle
    // mounts neither tool — web-app/desktop compositions only — so the
    // baked gate stays off; the Q16f-B ruling).
    if crate::inspect_tools::BAKED_CORDIS_INSPECT {
        step(
            link,
            fr_wire::services::tools::SERVICE_NAME,
            fr_wire::services::tools::METHOD_REGISTER,
            serde_json::to_vec(&cordis_inspect_registration())
                .ok()?
                .as_slice(),
        )?;
    }
    // The workspace-dependencies tool (dsh `tool-workspace-
    // dependencies`; the Q16f-E ruling — the baked composition mounts
    // no row and ships no payload; the tool mounts only over a
    // deployment config with a required payload source).
    if crate::wsd_tools::BAKED_WORKSPACE_DEPENDENCIES {
        step(
            link,
            fr_wire::services::tools::SERVICE_NAME,
            fr_wire::services::tools::METHOD_REGISTER,
            serde_json::to_vec(&load_workspace_dependencies_registration())
                .ok()?
                .as_slice(),
        )?;
    }
    // The plugin-management tool (dsh `tool-plugin-manager`; the dsh
    // base bundle mounts the row `disabled: true` — the Q16f-A opt-in
    // gate — so the baked gate stays off and the profile patch face
    // stays opt-in).
    if crate::plugin_manager_tools::BAKED_PLUGIN_MANAGER {
        step(
            link,
            fr_wire::services::tools::SERVICE_NAME,
            fr_wire::services::tools::METHOD_REGISTER,
            serde_json::to_vec(&plugin_manager_registration())
                .ok()?
                .as_slice(),
        )?;
    }
    // The six terminal tools (dsh `tool-terminal`; the merged
    // `fr-tools-builtin` row carries its config at the top level and
    // registers the family in every shipped bundle). The persistent
    // twins are never registered globally: their `bash`/`pwsh` names
    // collide with the plain pair by design, so a preset mounts them
    // into the session overlay through METHOD_PERSISTENT_SHELL_REGISTRATIONS.
    for registration in [
        terminal_open_registration(),
        terminal_send_registration_with(terminal_config.enable_run_in_background),
        terminal_read_registration(),
        terminal_signal_registration(),
        terminal_close_registration(),
        terminal_list_registration(),
    ] {
        step(
            link,
            fr_wire::services::tools::SERVICE_NAME,
            fr_wire::services::tools::METHOD_REGISTER,
            serde_json::to_vec(&registration).ok()?.as_slice(),
        )?;
    }
    // The model-facing schema provider: the prompt assembly consults this
    // endpoint for every tool schema. Without it the assembly's tool list
    // is empty, the provider request carries no `tools`, and the model
    // emits provider-native tool markup (DeepSeek DSML) as plain text
    // instead of structured tool calls. The tools fabric's wire-schema
    // projection (method 10) returns exactly the `ToolProviderResult`
    // shape; the tools activation's `system-prompt` grant authorizes the
    // assembly's own require.
    let schema_provider = serde_json::to_vec(&json!({
        "provider": {
            "service": fr_wire::services::tools::SERVICE_NAME,
            "method": fr_wire::services::tools::METHOD_WIRE_SCHEMAS,
        },
    }))
    .ok()?;
    step(
        link,
        fr_wire::services::system_prompt::SERVICE_NAME,
        fr_wire::services::system_prompt::METHOD_REGISTER_TOOLS,
        &schema_provider,
    )?;
    register_spill_listeners(link);
    register_finalize_listeners(link);
    Some(())
}

/// The `web_search` registration row (dsh `ctx.tools.register`,
/// call-for-call; the full face with the configured search budget and
/// the concurrency-safe provider read).
#[must_use]
pub fn web_search_registration(timeout_ms: f64, max_queries: usize) -> Value {
    json!({
        "name": "web_search",
        "description": crate::catalog_gen::WEB_SEARCH_DESCRIPTION,
        "parameters": crate::schema::web_search_parameters(max_queries),
        "output": {
            "schema": crate::schema::web_search_output_schema(),
            "render": {
                "service": crate::service::SERVICE_NAME,
                "method": crate::service::METHOD_WEB_SEARCH_RENDER,
            },
            "presentationMeta": {
                "service": crate::service::SERVICE_NAME,
                "method": crate::service::METHOD_WEB_SEARCH_PRESENTATION_META,
            },
        },
        "execute": {
            "service": crate::service::SERVICE_NAME,
            "method": crate::service::METHOD_WEB_SEARCH_EXECUTE,
        },
        "presentCall": {
            "service": crate::service::SERVICE_NAME,
            "method": crate::service::METHOD_WEB_SEARCH_PRESENT_CALL,
        },
        "presentResult": {
            "service": crate::service::SERVICE_NAME,
            "method": crate::service::METHOD_WEB_SEARCH_PRESENT_RESULT,
        },
        "isConcurrencySafe": true,
        "timeoutMs": timeout_ms,
    })
}

/// The `web_fetch` registration row (dsh `ctx.tools.register`,
/// call-for-call; the full face with the configured fetch budget and
/// the concurrency-safe provider read).
#[must_use]
pub fn web_fetch_registration(timeout_ms: f64) -> Value {
    json!({
        "name": "web_fetch",
        "description": crate::catalog_gen::WEB_FETCH_DESCRIPTION,
        "parameters": crate::schema::web_fetch_parameters(),
        "output": {
            "schema": crate::schema::web_fetch_output_schema(),
            "render": {
                "service": crate::service::SERVICE_NAME,
                "method": crate::service::METHOD_WEB_FETCH_RENDER,
            },
            "presentationMeta": {
                "service": crate::service::SERVICE_NAME,
                "method": crate::service::METHOD_WEB_FETCH_PRESENTATION_META,
            },
        },
        "execute": {
            "service": crate::service::SERVICE_NAME,
            "method": crate::service::METHOD_WEB_FETCH_EXECUTE,
        },
        "presentCall": {
            "service": crate::service::SERVICE_NAME,
            "method": crate::service::METHOD_WEB_FETCH_PRESENT_CALL,
        },
        "presentResult": {
            "service": crate::service::SERVICE_NAME,
            "method": crate::service::METHOD_WEB_FETCH_PRESENT_RESULT,
        },
        "isConcurrencySafe": true,
        "timeoutMs": timeout_ms,
    })
}

/// The `apply_patch` registration row (dsh `tool-fs`
/// `applyApplyPatchTool`): the five faces, the escalation-gated
/// parameters, and the 0.4 guidance text.
#[must_use]
pub fn apply_patch_registration(advertise_escalation: bool) -> Value {
    json!({
        "name": crate::apply_patch_tool::TOOL_NAME,
        "description": crate::tool_texts_v4::APPLY_PATCH_DESCRIPTION,
        "parameters": crate::schema::apply_patch_parameters(advertise_escalation),
        "output": {
            "schema": crate::schema::apply_patch_output_schema(),
            "render": {
                "service": crate::service::SERVICE_NAME,
                "method": crate::service::METHOD_APPLY_PATCH_RENDER,
            },
            "presentationMeta": {
                "service": crate::service::SERVICE_NAME,
                "method": crate::service::METHOD_APPLY_PATCH_PRESENTATION_META,
            },
        },
        "execute": {
            "service": crate::service::SERVICE_NAME,
            "method": crate::service::METHOD_APPLY_PATCH_EXECUTE,
        },
        "presentCall": {
            "service": crate::service::SERVICE_NAME,
            "method": crate::service::METHOD_APPLY_PATCH_PRESENT_CALL,
        },
        "presentResult": {
            "service": crate::service::SERVICE_NAME,
            "method": crate::service::METHOD_APPLY_PATCH_PRESENT_RESULT,
        },
        "guidance": guidance_for(crate::apply_patch_tool::TOOL_NAME),
    })
}

/// The `skill` registration row (dsh `ctx.tools.register(skillTool)`, 1:1).
///
/// The catalog-verbatim description, the single `name` parameter, the
/// output schema with the render projection, and the three endpoints
/// (the fr service's own selector band; tool-skill/src/index.ts:106-165).
#[must_use]
pub fn skill_registration() -> Value {
    json!({
        "name": "skill",
        "description": crate::catalog_gen::SKILL_DESCRIPTION,
        "parameters": crate::schema::skill_parameters(),
        "output": {
            "schema": crate::schema::skill_output_schema(),
            "render": {
                "service": crate::service::SERVICE_NAME,
                "method": crate::service::METHOD_SKILL_RENDER,
            },
        },
        "execute": {
            "service": crate::service::SERVICE_NAME,
            "method": crate::service::METHOD_SKILL_EXECUTE,
        },
        "presentCall": {
            "service": crate::service::SERVICE_NAME,
            "method": crate::service::METHOD_SKILL_PRESENT_CALL,
        },
    })
}

/// The `cordis_inspect` registration row (dsh `tool-cordis`
/// `cordis_inspect`; the gate is on per the preset-mode slice).
#[must_use]
pub fn cordis_inspect_registration() -> Value {
    json!({
        "name": "cordis_inspect",
        "description": crate::inspect_tools::CORDIS_INSPECT_DESCRIPTION,
        "parameters": crate::schema::cordis_inspect_parameters(),
        "output": {
            "schema": crate::schema::inspect_output_schema(),
            "render": {
                "service": crate::service::SERVICE_NAME,
                "method": crate::service::METHOD_INSPECT_RENDER,
            },
        },
        "execute": {
            "service": crate::service::SERVICE_NAME,
            "method": crate::service::METHOD_INSPECT_EXECUTE,
        },
        "presentCall": {
            "service": crate::service::SERVICE_NAME,
            "method": crate::service::METHOD_INSPECT_PRESENT_CALL,
        },
        "isConcurrencySafe": true,
    })
}

/// The `load_workspace_dependencies` registration row (dsh
/// `ctx.tools.register`; the baked gate stays off per the Q16f-E
/// ruling — the row serves opt-in deployments carrying a payload).
#[must_use]
pub fn load_workspace_dependencies_registration() -> Value {
    json!({
        "name": "load_workspace_dependencies",
        "description": crate::catalog_gen::LOAD_WORKSPACE_DEPENDENCIES_DESCRIPTION,
        "parameters": crate::schema::load_workspace_dependencies_parameters(),
        "output": {
            "schema": crate::schema::load_workspace_dependencies_output_schema(),
            "render": {
                "service": crate::service::SERVICE_NAME,
                "method": crate::service::METHOD_WSD_RENDER,
            },
        },
        "execute": {
            "service": crate::service::SERVICE_NAME,
            "method": crate::service::METHOD_WSD_EXECUTE,
        },
        "presentCall": {
            "service": crate::service::SERVICE_NAME,
            "method": crate::service::METHOD_WSD_PRESENT_CALL,
        },
    })
}

/// The `plugin_manager` registration row (dsh `ctx.tools.register`,
/// call-for-call; the partial face kept out of the baked composition
/// by the Q16f-A opt-in gate).
///
/// The face omits the presentResult and presentationMeta keys, rides
/// exclusive scheduling, and carries no timeout.
#[must_use]
pub fn plugin_manager_registration() -> Value {
    json!({
        "name": "plugin_manager",
        "description": crate::catalog_gen::PLUGIN_MANAGER_DESCRIPTION.to_owned(),
        "parameters": crate::schema::plugin_manager_parameters(),
        "output": {
            "schema": crate::schema::plugin_manager_output_schema(),
            "render": {
                "service": crate::service::SERVICE_NAME,
                "method": crate::service::METHOD_PLUGIN_MANAGER_RENDER,
            },
        },
        "execute": {
            "service": crate::service::SERVICE_NAME,
            "method": crate::service::METHOD_PLUGIN_MANAGER_EXECUTE,
        },
        "presentCall": {
            "service": crate::service::SERVICE_NAME,
            "method": crate::service::METHOD_PLUGIN_MANAGER_PRESENT_CALL,
        },
    })
}

/// The `terminal_open` registration row (dsh `ctx.tools.register`,
/// call-for-call; the partial face carries presentCall only).
#[must_use]
pub fn terminal_open_registration() -> Value {
    json!({
        "name": "terminal_open",
        "description": crate::catalog_gen::TERMINAL_OPEN_DESCRIPTION,
        "parameters": crate::schema::terminal_open_parameters(),
        "output": {
            "schema": crate::schema::terminal_open_output_schema(),
            "render": {
                "service": crate::service::SERVICE_NAME,
                "method": crate::service::METHOD_TERMINAL_OPEN_RENDER,
            },
        },
        "execute": {
            "service": crate::service::SERVICE_NAME,
            "method": crate::service::METHOD_TERMINAL_OPEN_EXECUTE,
        },
        "presentCall": {
            "service": crate::service::SERVICE_NAME,
            "method": crate::service::METHOD_TERMINAL_OPEN_PRESENT_CALL,
        },
    })
}

/// The `terminal_send` registration row over the default background flag.
#[must_use]
pub fn terminal_send_registration() -> Value {
    terminal_send_registration_with(crate::terminal_tools::BAKED_ENABLE_RUN_IN_BACKGROUND)
}

/// The `terminal_send` registration row (dsh `ctx.tools.register`;
/// the full face: presentResult and presentationMeta ride). The
/// `run_in_background` parameter and description follow the row config.
#[must_use]
pub fn terminal_send_registration_with(enable_run_in_background: bool) -> Value {
    json!({
        "name": "terminal_send",
        "description": crate::schema::terminal_send_description(enable_run_in_background),
        "parameters": crate::schema::terminal_send_parameters(enable_run_in_background),
        "output": {
            "schema": crate::schema::terminal_send_output_schema(),
            "render": {
                "service": crate::service::SERVICE_NAME,
                "method": crate::service::METHOD_TERMINAL_SEND_RENDER,
            },
            "presentationMeta": {
                "service": crate::service::SERVICE_NAME,
                "method": crate::service::METHOD_TERMINAL_SEND_PRESENTATION_META,
            },
        },
        "execute": {
            "service": crate::service::SERVICE_NAME,
            "method": crate::service::METHOD_TERMINAL_SEND_EXECUTE,
        },
        "presentCall": {
            "service": crate::service::SERVICE_NAME,
            "method": crate::service::METHOD_TERMINAL_SEND_PRESENT_CALL,
        },
        "presentResult": {
            "service": crate::service::SERVICE_NAME,
            "method": crate::service::METHOD_TERMINAL_SEND_PRESENT_RESULT,
        },
    })
}

/// The `terminal_read` registration row (dsh `ctx.tools.register`,
/// call-for-call).
#[must_use]
pub fn terminal_read_registration() -> Value {
    json!({
        "name": "terminal_read",
        "description": crate::catalog_gen::TERMINAL_READ_DESCRIPTION,
        "parameters": crate::schema::terminal_read_parameters(),
        "output": {
            "schema": crate::schema::terminal_read_output_schema(),
            "render": {
                "service": crate::service::SERVICE_NAME,
                "method": crate::service::METHOD_TERMINAL_READ_RENDER,
            },
        },
        "execute": {
            "service": crate::service::SERVICE_NAME,
            "method": crate::service::METHOD_TERMINAL_READ_EXECUTE,
        },
        "presentCall": {
            "service": crate::service::SERVICE_NAME,
            "method": crate::service::METHOD_TERMINAL_READ_PRESENT_CALL,
        },
    })
}

/// The `terminal_signal` registration row (dsh `ctx.tools.register`,
/// call-for-call).
#[must_use]
pub fn terminal_signal_registration() -> Value {
    json!({
        "name": "terminal_signal",
        "description": crate::catalog_gen::TERMINAL_SIGNAL_DESCRIPTION,
        "parameters": crate::schema::terminal_signal_parameters(),
        "output": {
            "schema": crate::schema::terminal_signal_output_schema(),
            "render": {
                "service": crate::service::SERVICE_NAME,
                "method": crate::service::METHOD_TERMINAL_SIGNAL_RENDER,
            },
        },
        "execute": {
            "service": crate::service::SERVICE_NAME,
            "method": crate::service::METHOD_TERMINAL_SIGNAL_EXECUTE,
        },
        "presentCall": {
            "service": crate::service::SERVICE_NAME,
            "method": crate::service::METHOD_TERMINAL_SIGNAL_PRESENT_CALL,
        },
    })
}

/// The `terminal_close` registration row (dsh `ctx.tools.register`,
/// call-for-call).
#[must_use]
pub fn terminal_close_registration() -> Value {
    json!({
        "name": "terminal_close",
        "description": crate::catalog_gen::TERMINAL_CLOSE_DESCRIPTION,
        "parameters": crate::schema::terminal_close_parameters(),
        "output": {
            "schema": crate::schema::terminal_close_output_schema(),
            "render": {
                "service": crate::service::SERVICE_NAME,
                "method": crate::service::METHOD_TERMINAL_CLOSE_RENDER,
            },
        },
        "execute": {
            "service": crate::service::SERVICE_NAME,
            "method": crate::service::METHOD_TERMINAL_CLOSE_EXECUTE,
        },
        "presentCall": {
            "service": crate::service::SERVICE_NAME,
            "method": crate::service::METHOD_TERMINAL_CLOSE_PRESENT_CALL,
        },
    })
}

/// The `terminal_list` registration row (dsh `ctx.tools.register`,
/// call-for-call).
#[must_use]
pub fn terminal_list_registration() -> Value {
    json!({
        "name": "terminal_list",
        "description": crate::catalog_gen::TERMINAL_LIST_DESCRIPTION,
        "parameters": crate::schema::terminal_list_parameters(),
        "output": {
            "schema": crate::schema::terminal_list_output_schema(),
            "render": {
                "service": crate::service::SERVICE_NAME,
                "method": crate::service::METHOD_TERMINAL_LIST_RENDER,
            },
        },
        "execute": {
            "service": crate::service::SERVICE_NAME,
            "method": crate::service::METHOD_TERMINAL_LIST_EXECUTE,
        },
        "presentCall": {
            "service": crate::service::SERVICE_NAME,
            "method": crate::service::METHOD_TERMINAL_LIST_PRESENT_CALL,
        },
    })
}

/// The persistent `bash` registration row (dsh
/// `tool-bash-persistent`: the plain-string output contract, the
/// terminal present-call card, no finalizeContent).
#[must_use]
pub fn persistent_bash_registration() -> Value {
    json!({
        "name": "bash",
        "description": crate::catalog_gen::BASH_PERSISTENT_DESCRIPTION,
        "parameters": crate::schema::persistent_bash_parameters(),
        "output": {
            "schema": crate::schema::persistent_output_schema(),
            "render": {
                "service": crate::service::SERVICE_NAME,
                "method": crate::service::METHOD_PERSISTENT_BASH_RENDER,
            },
        },
        "execute": {
            "service": crate::service::SERVICE_NAME,
            "method": crate::service::METHOD_PERSISTENT_BASH_EXECUTE,
        },
        "presentCall": {
            "service": crate::service::SERVICE_NAME,
            "method": crate::service::METHOD_PERSISTENT_BASH_PRESENT_CALL,
        },
    })
}

/// The persistent `pwsh` registration row (the bash twin over the
/// PowerShell texts).
#[must_use]
pub fn persistent_pwsh_registration() -> Value {
    json!({
        "name": "pwsh",
        "description": crate::catalog_gen::PWSH_PERSISTENT_DESCRIPTION,
        "parameters": crate::schema::persistent_pwsh_parameters(),
        "output": {
            "schema": crate::schema::persistent_output_schema(),
            "render": {
                "service": crate::service::SERVICE_NAME,
                "method": crate::service::METHOD_PERSISTENT_PWSH_RENDER,
            },
        },
        "execute": {
            "service": crate::service::SERVICE_NAME,
            "method": crate::service::METHOD_PERSISTENT_PWSH_EXECUTE,
        },
        "presentCall": {
            "service": crate::service::SERVICE_NAME,
            "method": crate::service::METHOD_PERSISTENT_PWSH_PRESENT_CALL,
        },
    })
}

/// The `job_output` registration row (dsh `ctx.tools.register`,
/// call-for-call).
#[must_use]
pub fn job_output_registration() -> Value {
    json!({
        "name": "job_output",
        "description": crate::catalog_gen::JOB_OUTPUT_DESCRIPTION,
        "parameters": crate::schema::job_output_parameters(),
        "output": {
            "schema": crate::schema::job_output_schema(),
            "render": {
                "service": crate::service::SERVICE_NAME,
                "method": crate::service::METHOD_JOB_OUTPUT_RENDER,
            },
        },
        "execute": {
            "service": crate::service::SERVICE_NAME,
            "method": crate::service::METHOD_JOB_OUTPUT_EXECUTE,
        },
        "presentCall": {
            "service": crate::service::SERVICE_NAME,
            "method": crate::service::METHOD_JOB_OUTPUT_PRESENT_CALL,
        },
    })
}

/// The `job_list` registration row (dsh `ctx.tools.register`,
/// call-for-call).
#[must_use]
pub fn job_list_registration() -> Value {
    json!({
        "name": "job_list",
        "description": crate::catalog_gen::JOB_LIST_DESCRIPTION,
        "parameters": crate::schema::job_list_parameters(),
        "output": {
            "schema": crate::schema::job_list_schema(),
            "render": {
                "service": crate::service::SERVICE_NAME,
                "method": crate::service::METHOD_JOB_LIST_RENDER,
            },
        },
        "execute": {
            "service": crate::service::SERVICE_NAME,
            "method": crate::service::METHOD_JOB_LIST_EXECUTE,
        },
        "presentCall": {
            "service": crate::service::SERVICE_NAME,
            "method": crate::service::METHOD_JOB_LIST_PRESENT_CALL,
        },
    })
}

/// The `job_kill` registration row (dsh `ctx.tools.register`,
/// call-for-call).
#[must_use]
pub fn job_kill_registration() -> Value {
    json!({
        "name": "job_kill",
        "description": crate::catalog_gen::JOB_KILL_DESCRIPTION,
        "parameters": crate::schema::job_kill_parameters(),
        "output": {
            "schema": crate::schema::job_kill_schema(),
            "render": {
                "service": crate::service::SERVICE_NAME,
                "method": crate::service::METHOD_JOB_KILL_RENDER,
            },
        },
        "execute": {
            "service": crate::service::SERVICE_NAME,
            "method": crate::service::METHOD_JOB_KILL_EXECUTE,
        },
        "presentCall": {
            "service": crate::service::SERVICE_NAME,
            "method": crate::service::METHOD_JOB_KILL_PRESENT_CALL,
        },
    })
}

/// The `schedule_create` registration row (dsh `ctx.tools.register`,
/// call-for-call) for the default `new`-target spacing.
#[must_use]
pub fn schedule_create_registration() -> Value {
    schedule_create_registration_with(60)
}

/// The `schedule_create` registration row for a configured `new`-target
/// spacing (dsh reads `deliveryLimits()` at registration).
#[must_use]
pub fn schedule_create_registration_with(new_session_interval_seconds: i64) -> Value {
    json!({
        "name": "schedule_create",
        "description": crate::schedule_texts::CREATE_DESCRIPTION,
        "parameters": crate::schema::schedule_create_parameters_with(new_session_interval_seconds),
        "output": {
            "schema": crate::schema::schedule_create_output_schema(),
            "render": {
                "service": crate::service::SERVICE_NAME,
                "method": crate::service::METHOD_SCHEDULE_CREATE_RENDER,
            },
        },
        "execute": {
            "service": crate::service::SERVICE_NAME,
            "method": crate::service::METHOD_SCHEDULE_CREATE_EXECUTE,
        },
        "presentCall": {
            "service": crate::service::SERVICE_NAME,
            "method": crate::service::METHOD_SCHEDULE_CREATE_PRESENT_CALL,
        },
        "guidance": guidance_for("schedule_create"),
    })
}

/// The `schedule_list` registration row (dsh `ctx.tools.register`,
/// call-for-call).
#[must_use]
pub fn schedule_list_registration() -> Value {
    json!({
        "name": "schedule_list",
        "description": crate::schedule_texts::LIST_DESCRIPTION,
        "parameters": crate::schema::schedule_list_parameters(),
        "output": {
            "schema": crate::schema::schedule_list_output_schema(),
            "render": {
                "service": crate::service::SERVICE_NAME,
                "method": crate::service::METHOD_SCHEDULE_LIST_RENDER,
            },
        },
        "execute": {
            "service": crate::service::SERVICE_NAME,
            "method": crate::service::METHOD_SCHEDULE_LIST_EXECUTE,
        },
        "presentCall": {
            "service": crate::service::SERVICE_NAME,
            "method": crate::service::METHOD_SCHEDULE_LIST_PRESENT_CALL,
        },
    })
}

/// The `schedule_view` registration row (dsh `ctx.tools.register`,
/// call-for-call).
#[must_use]
pub fn schedule_view_registration() -> Value {
    json!({
        "name": "schedule_view",
        "description": crate::schedule_texts::VIEW_DESCRIPTION,
        "parameters": crate::schema::schedule_view_parameters(),
        "output": {
            "schema": crate::schema::schedule_view_output_schema(),
            "render": {
                "service": crate::service::SERVICE_NAME,
                "method": crate::service::METHOD_SCHEDULE_VIEW_RENDER,
            },
        },
        "execute": {
            "service": crate::service::SERVICE_NAME,
            "method": crate::service::METHOD_SCHEDULE_VIEW_EXECUTE,
        },
        "presentCall": {
            "service": crate::service::SERVICE_NAME,
            "method": crate::service::METHOD_SCHEDULE_VIEW_PRESENT_CALL,
        },
    })
}

/// The `ask_user_question` registration row (dsh `ctx.tools.register`,
/// the blocking legacy default: no presentCall, no presentationMeta,
/// and the timed schema variant stays the Q16d-3A pure arm).
#[must_use]
pub fn ask_user_question_registration(config: &crate::ask_config::AskConfig) -> Value {
    let (description, parameters, output_schema) = if config.timed {
        (
            crate::tool_texts_v4::ASK_USER_QUESTION_TIMED_DESCRIPTION,
            crate::schema::timed_ask_user_question_parameters(config.timeout_seconds),
            crate::schema::timed_ask_user_question_output_schema(),
        )
    } else {
        (
            crate::tool_texts_v4::ASK_USER_QUESTION_LEGACY_DESCRIPTION,
            crate::schema::ask_user_question_parameters(),
            crate::schema::ask_user_question_output_schema(),
        )
    };
    json!({
        "name": "ask_user_question",
        "description": description,
        "parameters": parameters,
        "output": {
            "schema": output_schema,
            "render": {
                "service": crate::service::SERVICE_NAME,
                "method": crate::service::METHOD_ASK_RENDER,
            },
        },
        "execute": {
            "service": crate::service::SERVICE_NAME,
            "method": crate::service::METHOD_ASK_EXECUTE,
        },
    })
}

/// The system prompt guidance a tool registration carries (dsh
/// `ToolDefinition.guidance`): the section renders only while the viewing
/// scope's registrations resolve the tool.
fn guidance_for(name: &str) -> Option<Value> {
    if name == "apply_patch" {
        return Some(json!({
            "order": 1350.0,
            "text": crate::tool_texts_v4::APPLY_PATCH_GUIDANCE,
        }));
    }
    if matches!(name, "schedule_create" | "schedule_edit") {
        return Some(json!({
            "order": 2500.0,
            "text": crate::schedule_texts::MANAGEMENT_AUTHORIZATION,
        }));
    }
    let (order, text, retirement) = match name {
        "read" => (
            1100.0,
            crate::tool_texts_v4::READ_GUIDANCE.to_owned(),
            "The read tool is no longer available. Its guidance no longer applies.",
        ),
        "write" => (
            1200.0,
            crate::tool_texts_v4::write_guidance(true),
            "The write tool is no longer available. Its guidance no longer applies.",
        ),
        "edit" => (
            1300.0,
            crate::tool_texts_v4::EDIT_GUIDANCE.to_owned(),
            "The edit tool is no longer available. Its guidance no longer applies.",
        ),
        "glob" => (
            1400.0,
            crate::catalog_gen::GLOB_SECTION_TEXT.to_owned(),
            "The glob tool is no longer available. Its guidance no longer applies.",
        ),
        "grep" => (
            1500.0,
            crate::search_tools::grep_section_text(true),
            "The grep tool is no longer available. Its guidance no longer applies.",
        ),
        _ => return None,
    };
    Some(json!({
        "order": order,
        "text": text,
        "retirement": retirement,
    }))
}

/// The `exit_plan_mode` registration row (dsh plan-mode
/// `ctx.tools.register`).
///
/// The catalog-stable schema stays mounted while plan mode is inactive;
/// it is declared to an Agent only after its plan mode is selected or
/// entered.
#[must_use]
pub fn exit_plan_mode_registration() -> Value {
    json!({
        "name": "exit_plan_mode",
        "description": crate::catalog_gen::EXIT_PLAN_MODE_DESCRIPTION,
        "parameters": crate::schema::exit_plan_mode_parameters(),
        "output": {
            "schema": crate::schema::exit_plan_mode_output_schema(),
            "render": {
                "service": crate::service::SERVICE_NAME,
                "method": crate::service::METHOD_EXIT_PLAN_RENDER,
            },
        },
        "execute": {
            "service": crate::service::SERVICE_NAME,
            "method": crate::service::METHOD_EXIT_PLAN_EXECUTE,
        },
        "presentCall": {
            "service": crate::service::SERVICE_NAME,
            "method": crate::service::METHOD_EXIT_PLAN_PRESENT_CALL,
        },
        "presentResult": {
            "service": crate::service::SERVICE_NAME,
            "method": crate::service::METHOD_EXIT_PLAN_PRESENT_RESULT,
        },
        "conditional": true,
    })
}

/// The `schedule_edit` registration row (dsh `ctx.tools.register`,
/// call-for-call).
#[must_use]
pub fn schedule_edit_registration() -> Value {
    json!({
        "name": "schedule_edit",
        "description": crate::schedule_texts::EDIT_DESCRIPTION,
        "parameters": crate::schema::schedule_edit_parameters(),
        "output": {
            "schema": crate::schema::schedule_edit_output_schema(),
            "render": {
                "service": crate::service::SERVICE_NAME,
                "method": crate::service::METHOD_SCHEDULE_EDIT_RENDER,
            },
        },
        "execute": {
            "service": crate::service::SERVICE_NAME,
            "method": crate::service::METHOD_SCHEDULE_EDIT_EXECUTE,
        },
        "presentCall": {
            "service": crate::service::SERVICE_NAME,
            "method": crate::service::METHOD_SCHEDULE_EDIT_PRESENT_CALL,
        },
        "guidance": guidance_for("schedule_edit"),
    })
}

/// The `get_goal` registration row (dsh `ctx.tools.register`,
/// call-for-call).
#[must_use]
pub fn get_goal_registration() -> Value {
    json!({
        "name": "get_goal",
        "description": crate::catalog_gen::GET_GOAL_DESCRIPTION,
        "parameters": crate::schema::get_goal_parameters(),
        "output": {
            "schema": crate::schema::goal_output_schema(),
            "render": {
                "service": crate::service::SERVICE_NAME,
                "method": crate::service::METHOD_GET_GOAL_RENDER,
            },
        },
        "execute": {
            "service": crate::service::SERVICE_NAME,
            "method": crate::service::METHOD_GET_GOAL_EXECUTE,
        },
        "presentCall": {
            "service": crate::service::SERVICE_NAME,
            "method": crate::service::METHOD_GET_GOAL_PRESENT_CALL,
        },
    })
}

/// The `create_goal` registration row (dsh `ctx.tools.register`,
/// call-for-call).
#[must_use]
pub fn create_goal_registration() -> Value {
    json!({
        "name": "create_goal",
        "description": crate::catalog_gen::CREATE_GOAL_DESCRIPTION,
        "parameters": crate::schema::create_goal_parameters(),
        "output": {
            "schema": crate::schema::goal_output_schema(),
            "render": {
                "service": crate::service::SERVICE_NAME,
                "method": crate::service::METHOD_CREATE_GOAL_RENDER,
            },
        },
        "execute": {
            "service": crate::service::SERVICE_NAME,
            "method": crate::service::METHOD_CREATE_GOAL_EXECUTE,
        },
        "presentCall": {
            "service": crate::service::SERVICE_NAME,
            "method": crate::service::METHOD_CREATE_GOAL_PRESENT_CALL,
        },
    })
}

/// The `update_goal` registration row (dsh `ctx.tools.register`,
/// call-for-call).
#[must_use]
pub fn update_goal_registration() -> Value {
    json!({
        "name": "update_goal",
        "description": crate::catalog_gen::UPDATE_GOAL_DESCRIPTION,
        "parameters": crate::schema::update_goal_parameters(),
        "output": {
            "schema": crate::schema::goal_output_schema(),
            "render": {
                "service": crate::service::SERVICE_NAME,
                "method": crate::service::METHOD_UPDATE_GOAL_RENDER,
            },
        },
        "execute": {
            "service": crate::service::SERVICE_NAME,
            "method": crate::service::METHOD_UPDATE_GOAL_EXECUTE,
        },
        "presentCall": {
            "service": crate::service::SERVICE_NAME,
            "method": crate::service::METHOD_UPDATE_GOAL_PRESENT_CALL,
        },
    })
}

/// The `todo_write` registration row (dsh `ctx.tools.register(defineTool)`,
/// call-for-call).
///
/// No `isConcurrencySafe` key (the fail-closed exclusive default), no
/// presentResult/presentationMeta endpoints (the dsh source declares
/// none), and the `other` presentation family riding presentCall.
#[must_use]
pub fn todo_write_registration() -> Value {
    json!({
        "name": "todo_write",
        "description": crate::schema::todo_write_description(true),
        "parameters": crate::schema::todo_write_parameters(),
        "output": {
            "schema": crate::schema::todo_write_output_schema(),
            "render": {
                "service": crate::service::SERVICE_NAME,
                "method": crate::service::METHOD_TODO_RENDER,
            },
        },
        "execute": {
            "service": crate::service::SERVICE_NAME,
            "method": crate::service::METHOD_TODO_EXECUTE,
        },
        "presentCall": {
            "service": crate::service::SERVICE_NAME,
            "method": crate::service::METHOD_TODO_PRESENT_CALL,
        },
    })
}

/// The `present` registration row (dsh `tool-present` `defineTool`,
/// call-for-call).
///
/// No `isConcurrencySafe` key (the fail-closed exclusive default), no
/// presentCall/presentResult/presentationMeta endpoints (the dsh source
/// declares none — it supplies only an `output.render`).
#[must_use]
pub fn present_registration() -> Value {
    json!({
        "name": "present",
        "description": crate::tool_texts_v4::PRESENT_DESCRIPTION,
        "parameters": crate::schema::present_parameters(),
        "output": {
            "schema": crate::schema::present_output_schema(),
            "render": {
                "service": crate::service::SERVICE_NAME,
                "method": crate::service::METHOD_PRESENT_RENDER,
            },
        },
        "execute": {
            "service": crate::service::SERVICE_NAME,
            "method": crate::service::METHOD_PRESENT_EXECUTE,
        },
    })
}
