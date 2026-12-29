// Rust guideline compliant 2026-10-29
//! The bash and pwsh tool schemas (dsh `tool-bash` + `tool-pwsh`
//! definition surfaces, verbatim texts under the Q16a-1A FR_ prefix
//! ruling).
//!
//! The model-facing parameter table is the enforced JSON Schema
//! subset; the output contract is the dsh value-schema DSL (per-property
//! `required`, `oneOf` unions, explicit `additionalProperties`).
//! Q97-A pins each tool's complete table; the variants here are the
//! registration-time facts dsh bakes in: the job-backed composition
//! always advertises `run_in_background`, and a confining executor
//! always advertises the escalation pair.

use serde_json::{Value, json};

use crate::catalog_gen;
use crate::tools::timeout_ms_description;

/// The bash tool description (the catalog-frozen constant; the
/// managed-variable sentence carries the FR_ prefix).
#[must_use]
pub fn bash_description() -> String {
    catalog_gen::BASH_DESCRIPTION.to_owned()
}

/// The pwsh tool description (the catalog-frozen base constant).
///
/// The base sentences ride every registration; the Windows-sandbox
/// appendix rides when a confining executor is mounted (every fr
/// composition with confinement; the appendix is the composed source
/// text — the catalog documents the base registration alone).
#[must_use]
pub fn pwsh_description(windows_sandbox: bool) -> String {
    let base = catalog_gen::PWSH_DESCRIPTION.to_owned();
    if !windows_sandbox {
        return base;
    }
    concat!(
        " Under the Windows sandbox, read-only pwsh runs in PowerShell ConstrainedLanguage mode, while ",
        "workspace-write stays in FullLanguage unless host policy says otherwise. In read-only, prefer cmdlets and core types (`[string]`, `[datetime]`, `[regex]`, `[guid]`); ",
        ".NET static calls (`[System.IO.*]::`, `[math]::`), `Add-Type`, COM objects, and reflection fail ",
        "with \"only core types\" errors. `-f` formatting, property access, and core cmdlets work. ",
        "In both confined modes, programs cannot open named pipes, so a command that captures another ",
        "program's output through piped stdio (Node.js `child_process.spawn`/`exec` with the default ",
        "`stdio: 'pipe'`) fails with EPERM, while `stdio: 'inherit'` and `stdio: 'ignore'` spawns ",
        "work and PowerShell's own pipelines are unaffected. That EPERM is the documented boundary: ",
        "do not retry the command another way — escalate the exact command once or restructure it to ",
        "avoid capturing output."
    )
    .to_owned()
}

/// The bash parameter table: the catalog-frozen base plus the
/// registration facts (the background key while a job registry backs
/// the tool; the escalation pair while the composition confines).
#[must_use]
pub fn bash_parameters(background: bool, escalation: bool, promote: bool) -> Value {
    shell_parameters(
        background,
        escalation,
        promote,
        catalog_gen::BASH_COMMAND_TEXT,
        catalog_gen::BASH_DESCRIPTION_PROPERTY_TEXT,
    )
}

/// The pwsh parameter table (the bash twin over the PowerShell texts).
#[must_use]
pub fn pwsh_parameters(background: bool, escalation: bool, promote: bool) -> Value {
    shell_parameters(
        background,
        escalation,
        promote,
        catalog_gen::PWSH_COMMAND_TEXT,
        catalog_gen::PWSH_DESCRIPTION_PROPERTY_TEXT,
    )
}

/// Builds one tool's parameter table (dsh `parameters`): the shared
/// shell core over the two catalog-frozen per-tool texts, plus the
/// background key while a job registry backs the tool, plus the
/// escalation pair while the composition confines. The workdir and
/// `run_in_background` texts are byte-identical across the twins, so the
/// shared builder reads the bash constants (the per-tool diff tests pin
/// both spellings against the catalog).
fn shell_parameters(
    background: bool,
    escalation: bool,
    promote: bool,
    command_text: &str,
    description_property_text: &str,
) -> Value {
    let mut properties = serde_json::Map::new();
    properties.insert(
        "description".to_owned(),
        json!({
            "type": "string",
            "description": description_property_text,
        }),
    );
    properties.insert(
        "command".to_owned(),
        json!({ "type": "string", "description": command_text }),
    );
    properties.insert(
        "timeoutMs".to_owned(),
        json!({ "type": "number", "description": timeout_ms_description(promote) }),
    );
    properties.insert(
        "workdir".to_owned(),
        json!({
            "type": "string",
            "description": catalog_gen::BASH_WORKDIR_TEXT,
        }),
    );
    if background {
        properties.insert(
            "run_in_background".to_owned(),
            json!({
                "type": "boolean",
                "description": catalog_gen::BASH_RUN_IN_BACKGROUND_TEXT
            }),
        );
    }
    if escalation {
        properties.insert(
            "sandbox_permissions".to_owned(),
            json!({
                "type": "string",
                "enum": ["workspace-write", "danger-full-access"],
                "description": fr_sandbox::escalation::sandbox_permissions_description("command"),
            }),
        );
        properties.insert(
            "justification".to_owned(),
            json!({
                "type": "string",
                "description": "Required with sandbox_permissions: one sentence for the user \
            explaining why this exact command needs the wider access. \
            Use the language of the user’s current request."
            }),
        );
    }
    json!({
        "type": "object",
        "properties": properties,
        "required": ["description", "command"],
    })
}

/// The shared shell-tool output contract (dsh `output.schema`, the one
/// `oneOf` over the background handle, the promoted hand-off, and the
/// canonical foreground split).
#[must_use]
pub fn shell_output_schema() -> Value {
    let stream = json!({
        "type": "object",
        "additionalProperties": false,
        "required": true,
        "properties": {
            "text": { "type": "string", "required": true },
            "truncated": { "type": "boolean", "required": true },
            "spillPath": { "type": "string" },
        },
    });
    json!({
        "oneOf": [
            {
                "type": "object",
                "additionalProperties": false,
                "properties": {
                    "kind": { "type": "string", "required": true, "const": "background" },
                    "jobId": { "type": "string", "required": true },
                    "cwd": { "type": "string", "required": true },
                },
            },
            {
                "type": "object",
                "additionalProperties": false,
                "properties": {
                    "kind": { "type": "string", "required": true, "const": "promoted" },
                    "cwd": { "type": "string", "required": true },
                    "jobId": { "type": "string", "required": true },
                    "timeoutMs": { "type": "number", "required": true },
                    "output": { "type": "string", "required": true },
                },
            },
            {
                "type": "object",
                "additionalProperties": false,
                "properties": {
                    "kind": { "type": "string", "required": true, "const": "foreground" },
                    "cwd": { "type": "string", "required": true },
                    "exitCode": { "required": true, "oneOf": [{ "type": "integer" }, { "type": "null" }] },
                    "signal": { "required": true, "oneOf": [{ "type": "string" }, { "type": "null" }] },
                    "timedOut": { "type": "boolean", "required": true },
                    "aborted": { "type": "boolean", "required": true },
                    "stopped": { "type": "string" },
                    "timeoutMs": { "type": "number", "required": true },
                    "stdout": stream,
                    "stderr": stream,
                    "sandbox": {
                        "type": "object",
                        "additionalProperties": false,
                        "properties": {
                            "mode": { "type": "string", "required": true },
                            "denied": { "type": "boolean", "required": true },
                            "enforcement": { "type": "string" },
                            "runnerFailed": { "type": "boolean" },
                        },
                    },
                },
            },
        ],
    })
}

/// The read parameter table (the catalog-frozen base; the caps are the
/// baked dsh defaults, so the frozen `limit` text carries them).
#[must_use]
pub fn read_parameters() -> Value {
    json!({
        "type": "object",
        "properties": {
            "file_path": {
                "type": "string",
                "description": catalog_gen::READ_FILE_PATH_TEXT,
            },
            "offset": {
                "type": "number",
                "description": catalog_gen::READ_OFFSET_TEXT,
            },
            "limit": {
                "type": "number",
                "description": catalog_gen::READ_LIMIT_TEXT,
            },
        },
        "required": ["file_path"],
    })
}

/// The write parameter table: the catalog-frozen base plus the
/// escalation pair while the composition confines (the dsh
/// `sandbox.escalationModes.length > 0` spread).
#[must_use]
pub fn write_parameters(escalation: bool) -> Value {
    let (permissions, justification) = crate::fs_sandbox::schema_fields();
    let mut properties = serde_json::Map::new();
    properties.insert(
        "file_path".to_owned(),
        json!({
            "type": "string",
            "description": catalog_gen::WRITE_FILE_PATH_TEXT,
        }),
    );
    properties.insert(
        "content".to_owned(),
        json!({
            "type": "string",
            "description": catalog_gen::WRITE_CONTENT_TEXT,
        }),
    );
    if escalation {
        properties.insert("sandbox_permissions".to_owned(), permissions);
        properties.insert("justification".to_owned(), justification);
    }
    json!({
        "type": "object",
        "properties": properties,
        "required": ["file_path", "content"],
    })
}

/// The edit parameter table (the write twin over the edit texts).
#[must_use]
pub fn edit_parameters(escalation: bool) -> Value {
    let (permissions, justification) = crate::fs_sandbox::schema_fields();
    let mut properties = serde_json::Map::new();
    properties.insert(
        "file_path".to_owned(),
        json!({
            "type": "string",
            "description": catalog_gen::EDIT_FILE_PATH_TEXT,
        }),
    );
    properties.insert(
        "old_string".to_owned(),
        json!({
            "type": "string",
            "description": catalog_gen::EDIT_OLD_STRING_TEXT,
        }),
    );
    properties.insert(
        "new_string".to_owned(),
        json!({
            "type": "string",
            "description": catalog_gen::EDIT_NEW_STRING_TEXT,
        }),
    );
    properties.insert(
        "replace_all".to_owned(),
        json!({
            "type": "boolean",
            "description": catalog_gen::EDIT_REPLACE_ALL_TEXT,
        }),
    );
    if escalation {
        properties.insert("sandbox_permissions".to_owned(), permissions);
        properties.insert("justification".to_owned(), justification);
    }
    json!({
        "type": "object",
        "properties": properties,
        "required": ["file_path", "old_string", "new_string"],
    })
}

/// The `read_image` parameter table (the dsh `applyReadImageTool`
/// parameters).
#[must_use]
pub fn read_image_parameters() -> Value {
    json!({
        "type": "object",
        "properties": {
            "file_path": {
                "type": "string",
                "description": catalog_gen::READ_IMAGE_FILE_PATH_TEXT,
            },
        },
        "required": ["file_path"],
    })
}

/// The `read_image` structured outcome (the dsh `IMAGE_VALUE_SCHEMA`).
#[must_use]
pub fn read_image_value_schema() -> Value {
    json!({
        "type": "object",
        "additionalProperties": false,
        "required": true,
        "properties": {
            "attachmentId": { "type": "string", "required": true },
            "mediaType": {
                "type": "string",
                "enum": ["image/png", "image/jpeg", "image/webp", "image/gif"],
                "required": true,
            },
            "bytes": { "type": "integer", "required": true },
            "width": { "type": "integer", "required": true },
            "height": { "type": "integer", "required": true },
            "name": { "type": "string" },
            "originalDimensions": {
                "type": "object",
                "additionalProperties": false,
                "properties": {
                    "width": { "type": "integer", "required": true },
                    "height": { "type": "integer", "required": true },
                },
            },
        },
    })
}

/// The `read_image` output schema (the dsh read-image `output.schema`).
#[must_use]
pub fn read_image_output_schema() -> Value {
    json!({
        "type": "object",
        "additionalProperties": false,
        "properties": {
            "path": {
                "type": "string",
                "required": true,
                "description": "Canonical absolute path in the filesystem execution world.",
            },
            "image": read_image_value_schema(),
        },
    })
}

/// The read output contract (the dsh `defineTool` `output.schema`,
/// verbatim shapes).
#[must_use]
pub fn read_output_schema() -> Value {
    json!({
        "type": "object",
        "additionalProperties": false,
        "properties": {
            "path": {
                "type": "string",
                "required": true,
                "description": "Canonical absolute path in the filesystem execution world.",
            },
            "offset": { "type": "integer", "required": true },
            "lines": {
                "type": "array",
                "required": true,
                "items": {
                    "type": "object",
                    "additionalProperties": false,
                    "properties": {
                        "number": { "type": "integer", "required": true },
                        "text": { "type": "string", "required": true },
                    },
                },
            },
            "totalLines": { "type": "integer", "required": true },
        },
    })
}

/// The write output contract (the dsh `defineTool` `output.schema`).
#[must_use]
pub fn write_output_schema() -> Value {
    json!({
        "type": "object",
        "additionalProperties": false,
        "properties": {
            "path": {
                "type": "string",
                "required": true,
                "description": "Canonical absolute path in the filesystem execution world.",
            },
            "operation": { "type": "string", "required": true, "enum": ["create", "update"] },
            "before": {
                "required": true,
                "oneOf": [{ "type": "string" }, { "type": "null" }],
            },
            "after": { "type": "string", "required": true },
        },
    })
}

/// The edit output contract (the dsh `defineTool` `output.schema`).
#[must_use]
pub fn edit_output_schema() -> Value {
    json!({
        "type": "object",
        "additionalProperties": false,
        "properties": {
            "path": {
                "type": "string",
                "required": true,
                "description": "Canonical absolute path in the filesystem execution world.",
            },
            "before": { "type": "string", "required": true },
            "after": { "type": "string", "required": true },
        },
    })
}

/// The `web_search` parameter table (the catalog-frozen base; the query
/// cap inside the description text is the baked dsh default).
#[must_use]
pub fn web_search_parameters() -> Value {
    json!({
        "type": "object",
        "properties": {
            "queries": {
                "type": "array",
                "items": { "type": "string" },
                "description": catalog_gen::WEB_SEARCH_QUERIES_TEXT,
            },
        },
        "required": ["queries"],
    })
}

/// The `web_fetch` parameter table (the catalog-frozen base).
#[must_use]
pub fn web_fetch_parameters() -> Value {
    json!({
        "type": "object",
        "properties": {
            "url": {
                "type": "string",
                "description": catalog_gen::WEB_FETCH_URL_TEXT,
            },
        },
        "required": ["url"],
    })
}

/// The `web_search` output contract (the dsh `defineTool` `output.schema`
/// verbatim shapes).
#[must_use]
pub fn web_search_output_schema() -> Value {
    json!({
        "type": "object",
        "additionalProperties": false,
        "properties": {
            "content": { "type": "string" },
            "sources": {
                "type": "array",
                "required": true,
                "items": {
                    "type": "object",
                    "additionalProperties": false,
                    "properties": {
                        "url": { "type": "string", "required": true },
                        "title": { "type": "string" },
                        "snippet": { "type": "string" },
                        "publishedAt": { "type": "string" },
                    },
                },
            },
            "truncated": { "type": "boolean", "required": true },
        },
    })
}

/// The `web_fetch` output contract (the dsh `defineTool` `output.schema`
/// verbatim shapes; the body union carries the html/text kind arms).
#[must_use]
pub fn web_fetch_output_schema() -> Value {
    json!({
        "type": "object",
        "additionalProperties": false,
        "properties": {
            "url": { "type": "string", "required": true },
            "statusCode": { "type": "integer", "required": true },
            "body": {
                "required": true,
                "oneOf": [
                    {
                        "type": "object",
                        "additionalProperties": false,
                        "properties": {
                            "kind": { "type": "string", "required": true, "const": "html" },
                            "content": { "type": "string", "required": true },
                        },
                    },
                    {
                        "type": "object",
                        "additionalProperties": false,
                        "properties": {
                            "kind": { "type": "string", "required": true, "const": "text" },
                            "content": { "type": "string", "required": true },
                        },
                    },
                ],
            },
            "truncated": { "type": "boolean", "required": true },
        },
    })
}

/// The `working_directory` parameter table (the catalog-frozen base;
/// the single optional `cd` row).
#[must_use]
pub fn working_directory_parameters() -> Value {
    json!({
        "type": "object",
        "properties": {
            "cd": {
                "type": "string",
                "description": catalog_gen::WORKING_DIRECTORY_CD_TEXT,
            },
        },
    })
}

/// The `working_directory` output contract (the dsh `defineTool`
/// `output.schema` verbatim shape).
#[must_use]
pub fn working_directory_output_schema() -> Value {
    json!({
        "type": "object",
        "additionalProperties": false,
        "properties": {
            "cwd": {
                "type": "string",
                "required": true,
                "description": catalog_gen::WORKING_DIRECTORY_CWD_TEXT,
            },
        },
    })
}

/// The `cordis_inspect_list` parameter table (the catalog-frozen base:
/// the empty object).
#[must_use]
pub fn cordis_inspect_list_parameters() -> Value {
    json!({
        "type": "object",
        "properties": {},
    })
}

/// The `cordis_inspect_query` parameter table (the dsh catalog base,
/// authored in the value-schema DSL and compiled to the raw JSON Schema
/// subset the registration/provider gates accept).
///
/// dsh authors this table as `input: { type: 'json' }` with per-property
/// `required: true`; its define-time walk lowers both. Writing that
/// author shape as raw JSON Schema (the pre-fix table did) shipped a
/// literal `"type": "json"` to the model provider, which rejects the
/// whole `tools` array ("\"json\" is not valid under any of the schemas
/// listed in the 'anyOf' keyword") and fails every session's first
/// turn. The compiler lowers `json` to the annotation-only form and
/// folds the per-property requireds into the root `required` array; the
/// result matches the documented catalog block
/// [`catalog_gen::CORDIS_INSPECT_QUERY_PARAMETERS_JSON`] exactly.
#[must_use]
pub fn cordis_inspect_query_parameters() -> Value {
    fr_tools::schema::parameter_schema_spec_to_json_schema(&json!({
        "platform": {
            "type": "string",
            "required": true,
            "enum": ["host", "client"],
            "description": catalog_gen::CORDIS_INSPECT_QUERY_PLATFORM_TEXT,
        },
        "provider": {
            "type": "string",
            "required": true,
            "description": catalog_gen::CORDIS_INSPECT_QUERY_PROVIDER_TEXT,
        },
        "method": {
            "type": "string",
            "required": true,
            "description": catalog_gen::CORDIS_INSPECT_QUERY_METHOD_TEXT,
        },
        "input": {
            "type": "json",
            "description": catalog_gen::CORDIS_INSPECT_QUERY_INPUT_TEXT,
        },
    }))
    .unwrap_or_else(|_| json!({ "type": "object", "properties": {} }))
}

/// The inspect output contract (the dsh `{ type: 'json' }` shape both
/// tools share).
///
/// The row compiles through the author-facing schema compiler: the raw
/// `json` spelling is an author annotation that fr's registration gate
/// (`assert_supported_json_schema`) refuses verbatim, so the row
/// carries the compiled annotation-only form (the dsh define-time walk
/// bypasses its own `json` node; the fr gate is the same walk's
/// registration face).
#[must_use]
pub fn inspect_output_schema() -> Value {
    fr_tools::schema::value_schema_spec_to_json_schema(&json!({ "type": "json" }))
        .unwrap_or(json!({}))
}

/// The `load_workspace_dependencies` parameter table (the
/// catalog-frozen base: the empty object).
#[must_use]
pub fn load_workspace_dependencies_parameters() -> Value {
    json!({
        "type": "object",
        "properties": {},
    })
}

/// The `load_workspace_dependencies` output contract (the dsh
/// `defineTool` `output.schema` verbatim shape).
#[must_use]
pub fn load_workspace_dependencies_output_schema() -> Value {
    json!({
        "type": "object",
        "additionalProperties": false,
        "properties": {
            "python": { "type": "string", "required": true },
            "node": { "type": "string", "description": "Absent when the payload ships no Node.js." },
            "pnpm": { "type": "string", "description": "Absent when the payload ships no pnpm." },
            "pythonPackages": { "type": "string", "required": true },
            "nodePackages": { "type": "string", "description": "Absent when the payload ships no Node.js." },
            "pythonDistributions": {
                "type": "object",
                "additionalProperties": true,
                "required": true,
                "description": "Bundled distribution names and versions recorded in runtime.json; excludes user-installed additions.",
            },
        },
    })
}

/// The `plugin_manager` parameter table (the catalog-frozen base:
/// the required action enum over the nine optional rows).
#[must_use]
pub fn plugin_manager_parameters() -> Value {
    json!({
        "type": "object",
        "properties": {
            "action": {
                "type": "string",
                "required": true,
                "enum": [
                    "list_plugins",
                    "list_bundles",
                    "set_plugin",
                    "set_bundle",
                    "install_bundle",
                    "remove_bundle",
                    "list_version_exemptions",
                    "set_version_exemption",
                ],
                "description": "Management operation.",
            },
            "target": {
                "type": "string",
                "description": "Plugin entry id, bundle package name, or installation spec, according to action. For an Official catalog entry, pass list_bundles installTarget.spec to install_bundle.",
            },
            "enabled": {
                "type": "boolean",
                "description": "Required for set operations; defaults to true for installation. For set_version_exemption, true grants and false revokes.",
            },
            "runtimeVersion": {
                "type": "string",
                "description": "For set_version_exemption: exact FR version from list_version_exemptions. Target must be the manifest package-name@version, not an alias or version range.",
            },
            "acceptRisk": {
                "type": "boolean",
                "description": "For granting an exemption: true only after warning the user about possible crashes and data loss and receiving explicit permission for this exact plugin/runtime pair. General installation permission is not enough.",
            },
            "approvedBuilds": {
                "type": "array",
                "items": { "type": "string" },
                "description": "For install_bundle: pass names from pendingBuilds only after the user explicitly approves running their install scripts in the conversation. This grants persistent permission for this profile.",
            },
            "registry": {
                "type": "string",
                "description": "For install_bundle: the npm registry URL asked first, when the user names one; otherwise the configured registry is asked, and its configured fallbacks while a registry is unreachable.",
            },
            "offset": {
                "type": "number",
                "description": "Zero-based list offset; defaults to 0.",
            },
            "limit": {
                "type": "number",
                "description": "List page size, from 1 to 100; defaults to 25.",
            },
        },
    })
}

/// The `plugin_manager` output contract (the dsh `defineTool`
/// `output.schema`: the JSON string the execute tail serializes).
#[must_use]
pub fn plugin_manager_output_schema() -> Value {
    json!({ "type": "string" })
}

/// The `skill` parameter table (the dsh `defineTool` `parameters`: the
/// one required row).
#[must_use]
pub fn skill_parameters() -> Value {
    json!({
        "type": "object",
        "properties": {
            "name": {
                "type": "string",
                "required": true,
                "description": "The exact skill name from the available skills list.",
            },
        },
    })
}

/// The `skill` output contract (the dsh `defineTool` `output.schema`:
/// the loaded summary plus the body, with the three-arm resource base).
#[must_use]
pub fn skill_output_schema() -> Value {
    json!({
        "type": "object",
        "additionalProperties": false,
        "properties": {
            "name": { "type": "string", "required": true },
            "provider": { "type": "string", "required": true },
            "resourceBase": {
                "oneOf": [
                    {
                        "type": "object",
                        "additionalProperties": false,
                        "properties": {
                            "kind": { "type": "string", "required": true, "const": "directory" },
                            "path": { "type": "string", "required": true },
                        },
                    },
                    {
                        "type": "object",
                        "additionalProperties": false,
                        "properties": {
                            "kind": { "type": "string", "required": true, "const": "url" },
                            "url": { "type": "string", "required": true },
                        },
                    },
                    {
                        "type": "object",
                        "additionalProperties": false,
                        "properties": {
                            "kind": { "type": "string", "required": true, "const": "opaque" },
                            "description": { "type": "string", "required": true },
                        },
                    },
                ],
            },
            "content": { "type": "string", "required": true },
        },
    })
}

/// The glob tool description (the composed registration fact).
///
/// The catalog-frozen base carries the sampled over-cap phrase; the
/// baked bundle switch swaps exactly that phrase (the pwsh-appendix
/// composition judgment). The baked cap count equals the catalog's
/// frozen 100, so the counts ride the frozen text.
#[must_use]
pub fn glob_description(sample_over_cap: bool) -> String {
    let base = catalog_gen::GLOB_DESCRIPTION.to_owned();
    if sample_over_cap {
        return base;
    }
    base.replace(
        catalog_gen::GLOB_OVERCAP_SAMPLED_TEXT,
        catalog_gen::GLOB_OVERCAP_HEAD_TEXT,
    )
}

/// The grep tool description (the catalog-frozen constant; the baked
/// match cap equals the catalog's frozen 250).
#[must_use]
pub fn grep_description() -> String {
    catalog_gen::GREP_DESCRIPTION.to_owned()
}

/// The `str_replace_editor` description (the catalog-frozen default).
#[must_use]
pub fn str_replace_editor_description() -> String {
    catalog_gen::STR_REPLACE_EDITOR_DESCRIPTION.to_owned()
}

/// The glob parameter table (the catalog-frozen base).
#[must_use]
pub fn glob_parameters() -> Value {
    json!({
        "type": "object",
        "properties": {
            "pattern": {
                "type": "string",
                "description": catalog_gen::GLOB_PATTERN_TEXT,
            },
            "path": {
                "type": "string",
                "description": catalog_gen::GLOB_PATH_TEXT,
            },
        },
        "required": ["pattern"],
    })
}

/// The grep parameter table (the catalog-frozen base).
#[must_use]
pub fn grep_parameters() -> Value {
    json!({
        "type": "object",
        "properties": {
            "pattern": {
                "type": "string",
                "description": catalog_gen::GREP_PATTERN_TEXT,
            },
            "path": {
                "type": "string",
                "description": catalog_gen::GREP_PATH_TEXT,
            },
            "include": {
                "type": "string",
                "description": catalog_gen::GREP_INCLUDE_TEXT,
            },
        },
        "required": ["pattern"],
    })
}

/// The `str_replace_editor` parameter table (the catalog-frozen base; the
/// five command-scoped keys are the `oneOf` null-tolerant shapes).
#[must_use]
pub fn str_replace_editor_parameters() -> Value {
    json!({
        "type": "object",
        "properties": {
            "command": {
                "type": "string",
                "enum": ["view", "create", "str_replace", "insert"],
                "description": catalog_gen::STR_REPLACE_EDITOR_COMMAND_TEXT,
            },
            "path": {
                "type": "string",
                "description": catalog_gen::STR_REPLACE_EDITOR_PATH_TEXT,
            },
            "file_text": {
                "oneOf": [{ "type": "string" }, { "type": "null" }],
                "description": catalog_gen::STR_REPLACE_EDITOR_FILE_TEXT_TEXT,
            },
            "insert_line": {
                "oneOf": [{ "type": "integer" }, { "type": "null" }],
                "description": catalog_gen::STR_REPLACE_EDITOR_INSERT_LINE_TEXT,
            },
            "new_str": {
                "oneOf": [{ "type": "string" }, { "type": "null" }],
                "description": catalog_gen::STR_REPLACE_EDITOR_NEW_STR_TEXT,
            },
            "old_str": {
                "oneOf": [{ "type": "string" }, { "type": "null" }],
                "description": catalog_gen::STR_REPLACE_EDITOR_OLD_STR_TEXT,
            },
            "view_range": {
                "oneOf": [
                    { "type": "array", "items": { "type": "integer" } },
                    { "type": "null" },
                ],
                "description": catalog_gen::STR_REPLACE_EDITOR_VIEW_RANGE_TEXT,
            },
        },
        "required": ["command", "path"],
    })
}

/// The glob output contract (the dsh `defineTool` `output.schema`).
#[must_use]
pub fn glob_output_schema() -> Value {
    json!({
        "type": "object",
        "additionalProperties": false,
        "properties": {
            "root": { "type": "string", "required": true },
            "paths": {
                "type": "array",
                "required": true,
                "items": { "type": "string" },
            },
        },
    })
}

/// The grep output contract (the dsh `defineTool` `output.schema`).
#[must_use]
pub fn grep_output_schema() -> Value {
    json!({
        "type": "object",
        "additionalProperties": false,
        "properties": {
            "matches": {
                "type": "array",
                "required": true,
                "items": {
                    "type": "object",
                    "additionalProperties": false,
                    "properties": {
                        "path": { "type": "string", "required": true },
                        "lineNumber": { "type": "integer", "required": true },
                        "line": { "type": "string", "required": true },
                    },
                },
            },
        },
    })
}

/// The `str_replace_editor` output contract (the dsh `output.schema`):
/// the plain string.
#[must_use]
pub fn str_replace_editor_output_schema() -> Value {
    json!({ "type": "string" })
}

/// The `todo_write` description for one activation (dsh `describe()`).
///
/// The head, the policy's active-status clause, and the tail join in
/// source order; the composed true-variant equals the catalog-verbatim
/// constant (the freeze test).
#[must_use]
pub fn todo_write_description(allow_parallel: bool) -> String {
    let middle = if allow_parallel {
        crate::catalog_gen::TODO_WRITE_DESCRIPTION_PARALLEL
    } else {
        crate::catalog_gen::TODO_WRITE_DESCRIPTION_SINGLE
    };
    format!(
        "{}{}{}",
        crate::catalog_gen::TODO_WRITE_DESCRIPTION_HEAD,
        middle,
        crate::catalog_gen::TODO_WRITE_DESCRIPTION_TAIL
    )
}

/// The `todo_write` parameter table (the catalog-frozen base; the tool
/// carries no escalation pair and no conditional composition).
#[must_use]
pub fn todo_write_parameters() -> Value {
    json!({
        "type": "object",
        "properties": {
            "todos": {
                "type": "array",
                "description": crate::catalog_gen::TODO_WRITE_TODOS_TEXT,
                "items": {
                    "type": "object",
                    "additionalProperties": false,
                    "properties": {
                        "content": {
                            "type": "string",
                            "description": "What the task is — a short imperative line.",
                        },
                        "status": {
                            "type": "string",
                            "description": "pending (not started) | in_progress (now) | completed (done).",
                            "enum": crate::todo::STATUSES,
                        },
                    },
                    "required": ["content", "status"],
                },
            },
        },
        "required": ["todos"],
    })
}

/// The `todo_write` output contract (the dsh `output.schema`, the
/// schemastery row form): the canonical list plus the status counts; the
/// `inProgress` wire key is the protocol exemption.
#[must_use]
pub fn todo_write_output_schema() -> Value {
    json!({
        "type": "object",
        "additionalProperties": false,
        "properties": {
            "todos": {
                "type": "array",
                "required": true,
                "items": {
                    "type": "object",
                    "additionalProperties": false,
                    "properties": {
                        "content": { "type": "string", "required": true },
                        "status": {
                            "type": "string",
                            "required": true,
                            "enum": crate::todo::STATUSES,
                        },
                    },
                },
            },
            "counts": {
                "type": "object",
                "additionalProperties": false,
                "required": true,
                "properties": {
                    "pending": { "type": "integer", "required": true },
                    "inProgress": { "type": "integer", "required": true },
                    "completed": { "type": "integer", "required": true },
                },
            },
        },
    })
}

/// The `tool:goal` section text for one deployment threshold (the dsh
/// `guidance(blockedAfter)` composition over the extracted template).
#[must_use]
pub fn goal_section_text(blocked_after: i64) -> String {
    format!(
        "{}{blocked_after}{}",
        crate::catalog_gen::GOAL_SECTION_TEXT_HEAD,
        crate::catalog_gen::GOAL_SECTION_TEXT_TAIL
    )
}

/// The `get_goal` parameter table (the catalog base; no parameters).
///
/// # Panics
///
/// Never in practice: the frozen table is the generator's canonical
/// output, so the parse cannot drift.
#[must_use]
pub fn get_goal_parameters() -> Value {
    serde_json::from_str(crate::catalog_gen::GET_GOAL_PARAMETERS_JSON)
        .expect("the frozen get_goal table parses")
}

/// The `create_goal` parameter table (the catalog-frozen base).
#[must_use]
pub fn create_goal_parameters() -> Value {
    json!({
        "type": "object",
        "properties": {
            "objective": {
                "type": "string",
                "description": crate::catalog_gen::CREATE_GOAL_OBJECTIVE_TEXT,
            },
            "max_goal_rounds": {
                "type": "number",
                "description": crate::catalog_gen::CREATE_GOAL_MAX_GOAL_ROUNDS_TEXT,
            },
        },
        "required": ["objective"],
    })
}

/// The `update_goal` parameter table (the catalog-frozen base).
#[must_use]
pub fn update_goal_parameters() -> Value {
    json!({
        "type": "object",
        "properties": {
            "goal_id": {
                "type": "string",
                "description": crate::catalog_gen::UPDATE_GOAL_GOAL_ID_TEXT,
            },
            "revision": {
                "type": "number",
                "description": crate::catalog_gen::UPDATE_GOAL_REVISION_TEXT,
            },
            "action": {
                "type": "string",
                "description": crate::catalog_gen::UPDATE_GOAL_ACTION_TEXT,
                "enum": crate::goal_tools::UPDATE_ACTIONS,
            },
            "objective": {
                "type": "string",
                "description": crate::catalog_gen::UPDATE_GOAL_OBJECTIVE_TEXT,
            },
            "max_goal_rounds": {
                "type": "number",
                "description": crate::catalog_gen::UPDATE_GOAL_MAX_GOAL_ROUNDS_TEXT,
            },
            "blocked_reason": {
                "type": "string",
                "description": crate::catalog_gen::UPDATE_GOAL_BLOCKED_REASON_TEXT,
            },
        },
        "required": ["goal_id", "revision", "action"],
    })
}

/// The canonical goal-tool output contract (the dsh `GOAL_VALUE_SCHEMA`
/// oneOf shape; the schemastery row form with the `required` flags).
#[must_use]
pub fn goal_output_schema() -> Value {
    json!({
        "oneOf": [
            {
                "type": "object",
                "additionalProperties": false,
                "properties": {
                    "goal": { "type": "null", "required": true },
                },
            },
            {
                "type": "object",
                "additionalProperties": false,
                "properties": {
                    "goal": {
                        "type": "object",
                        "additionalProperties": false,
                        "required": true,
                        "properties": {
                            "id": { "type": "string", "required": true },
                            "revision": { "type": "integer", "required": true },
                            "objective": { "type": "string", "required": true },
                            "phase": {
                                "type": "string",
                                "required": true,
                                "enum": crate::goal::PHASES,
                            },
                            "roundsStarted": { "type": "integer", "required": true },
                            "maxGoalRounds": { "type": "integer", "required": true },
                            "blockedReason": {
                                "type": "object",
                                "additionalProperties": false,
                                "properties": {
                                    "code": { "type": "string", "required": true },
                                    "message": { "type": "string", "required": true },
                                },
                            },
                        },
                    },
                    "activation": {
                        "type": "string",
                        "required": true,
                        "enum": ["armed", "disarmed"],
                    },
                },
            },
        ],
    })
}

/// The `job_output` parameter table (the catalog-frozen base).
///
/// # Panics
///
/// Panics when the frozen catalog JSON stops parsing — the generation
/// contract, pinned by the verify suite.
#[must_use]
pub fn job_output_parameters() -> Value {
    serde_json::from_str(crate::catalog_gen::JOB_OUTPUT_PARAMETERS_JSON)
        .expect("the frozen job_output table parses")
}

/// The `job_list` parameter table (the catalog-frozen base; no rows).
///
/// # Panics
///
/// Panics when the frozen catalog JSON stops parsing — the generation
/// contract, pinned by the verify suite.
#[must_use]
pub fn job_list_parameters() -> Value {
    serde_json::from_str(crate::catalog_gen::JOB_LIST_PARAMETERS_JSON)
        .expect("the frozen job_list table parses")
}

/// The `job_kill` parameter table (the catalog-frozen base).
///
/// # Panics
///
/// Panics when the frozen catalog JSON stops parsing — the generation
/// contract, pinned by the verify suite.
#[must_use]
pub fn job_kill_parameters() -> Value {
    serde_json::from_str(crate::catalog_gen::JOB_KILL_PARAMETERS_JSON)
        .expect("the frozen job_kill table parses")
}

/// The shared job-control projection row (the dsh `PUBLIC_JOB_SCHEMA`):
/// seven keys, the terminal-status enum, camelCase timestamps.
#[must_use]
pub fn public_job_schema() -> Value {
    json!({
        "type": "object",
        "additionalProperties": false,
        "properties": {
            "id": { "type": "string", "required": true },
            "kind": { "type": "string", "required": true },
            "label": { "type": "string", "required": true },
            "status": {
                "type": "string",
                "required": true,
                "enum": ["running", "stopping", "completed", "killed", "failed"],
            },
            "detail": { "type": "string" },
            "startedAt": { "type": "integer", "required": true },
            "finishedAt": { "type": "integer" },
        },
    })
}

/// The `job_output` output contract (the dsh `output.schema`).
#[must_use]
pub fn job_output_schema() -> Value {
    let mut row = public_job_schema();
    row["required"] = json!(true);
    json!({
        "type": "object",
        "additionalProperties": false,
        "properties": {
            "text": { "type": "string", "required": true },
            "job": row,
        },
    })
}

/// The `job_list` output contract (the dsh `output.schema` array).
#[must_use]
pub fn job_list_schema() -> Value {
    json!({ "type": "array", "items": public_job_schema() })
}

/// The `job_kill` output contract (the dsh `output.schema`).
#[must_use]
pub fn job_kill_schema() -> Value {
    let mut row = public_job_schema();
    row["required"] = json!(true);
    json!({
        "type": "object",
        "additionalProperties": false,
        "properties": {
            "outcome": {
                "type": "string",
                "required": true,
                "enum": ["cancellation-requested", "already-finished"],
            },
            "job": row,
        },
    })
}

// The schedule family (dsh `tool-schedule/index.ts`): the four
// parameter tables freeze the catalog rows outright; the output
// contracts ride the dsh source shapes (the schemastery row form with
// property-level `required`).

/// The `schedule_create` parameter table (the catalog-frozen base).
///
/// # Panics
///
/// Panics when the frozen catalog JSON drifts (the generation gate
/// keeps the constant in sync).
#[must_use]
pub fn schedule_create_parameters() -> Value {
    serde_json::from_str(crate::catalog_gen::SCHEDULE_CREATE_PARAMETERS_JSON)
        .expect("the frozen schedule_create table parses")
}

/// The `schedule_delete` parameter table (the catalog-frozen base).
///
/// # Panics
///
/// Panics when the frozen catalog JSON drifts (the generation gate
/// keeps the constant in sync).
#[must_use]
pub fn schedule_delete_parameters() -> Value {
    serde_json::from_str(crate::catalog_gen::SCHEDULE_DELETE_PARAMETERS_JSON)
        .expect("the frozen schedule_delete table parses")
}

/// The `schedule_list` parameter table (the catalog-frozen base).
///
/// # Panics
///
/// Panics when the frozen catalog JSON drifts (the generation gate
/// keeps the constant in sync).
#[must_use]
pub fn schedule_list_parameters() -> Value {
    serde_json::from_str(crate::catalog_gen::SCHEDULE_LIST_PARAMETERS_JSON)
        .expect("the frozen schedule_list table parses")
}

/// The `schedule_update` parameter table (the catalog-frozen base).
///
/// # Panics
///
/// Panics when the frozen catalog JSON drifts (the generation gate
/// keeps the constant in sync).
#[must_use]
pub fn schedule_update_parameters() -> Value {
    serde_json::from_str(crate::catalog_gen::SCHEDULE_UPDATE_PARAMETERS_JSON)
        .expect("the frozen schedule_update table parses")
}

/// The shared view-variant rows (dsh `SHARED_VIEW_PROPERTIES`).
fn schedule_view_properties() -> serde_json::Map<String, Value> {
    serde_json::from_value(json!({
        "id": { "type": "string", "required": true },
        "title": { "type": "string", "required": true },
        "prompt": { "type": "string", "required": true },
        "scheduledAt": { "type": "string", "required": true },
        "state": { "type": "string", "required": true, "enum": ["scheduled", "overdue"] },
        "deliveryMode": { "type": "string", "required": true, "const": "host" },
    }))
    .expect("the shared view rows parse")
}

/// One view variant with the rule rows appended (dsh `AFTER_VIEW_SCHEMA`
/// and its five siblings).
fn schedule_view_schema(rule_rows: Value) -> Value {
    let mut object = serde_json::Map::new();
    object.insert("type".to_owned(), json!("object"));
    object.insert("additionalProperties".to_owned(), json!(false));
    let mut properties = schedule_view_properties();
    if let Value::Object(rule) = rule_rows {
        for (key, value) in rule {
            properties.insert(key, value);
        }
    }
    object.insert("properties".to_owned(), Value::Object(properties));
    Value::Object(object)
}

/// The full view union (dsh `VIEW_SCHEMA`).
fn schedule_view_union() -> Value {
    json!({
        "oneOf": [
            schedule_view_schema(json!({
                "kind": { "type": "string", "required": true, "const": "after" },
                "afterSeconds": { "type": "integer", "required": true },
            })),
            schedule_view_schema(json!({
                "kind": { "type": "string", "required": true, "const": "at" },
            })),
            schedule_view_schema(json!({
                "kind": { "type": "string", "required": true, "const": "every" },
                "everySeconds": { "type": "integer", "required": true },
            })),
            schedule_view_schema(json!({
                "kind": { "type": "string", "required": true, "const": "daily" },
                "time": { "type": "string", "required": true },
                "timeZone": { "type": "string", "required": true },
            })),
            schedule_view_schema(json!({
                "kind": { "type": "string", "required": true, "const": "weekly" },
                "time": { "type": "string", "required": true },
                "timeZone": { "type": "string", "required": true },
                "weekdays": {
                    "type": "array",
                    "required": true,
                    "items": { "type": "integer" },
                },
            })),
            schedule_view_schema(json!({
                "kind": { "type": "string", "required": true, "const": "cron" },
                "expression": { "type": "string", "required": true },
                "timeZone": { "type": "string", "required": true },
            })),
        ]
    })
}

/// One exact two-field error schema (dsh `basicErrorSchema`).
fn schedule_error_schema(code: &str) -> Value {
    json!({
        "type": "object",
        "additionalProperties": false,
        "properties": {
            "code": { "type": "string", "required": true, "const": code },
            "message": { "type": "string", "required": true },
        },
    })
}

/// The nine-code error union (dsh `ERROR_SCHEMAS`).
fn schedule_error_union() -> Vec<Value> {
    [
        "invalid_prompt",
        "invalid_selector",
        "invalid_rule",
        "invalid_time_zone",
        "not_future",
        "time_out_of_range",
        "frequency_too_high",
        "subagent_session",
        "internal_error",
    ]
    .iter()
    .map(|code| schedule_error_schema(code))
    .collect()
}

/// The `schedule_create` output contract (dsh `CREATE_OUTPUT_SCHEMA`).
#[must_use]
pub fn schedule_create_output_schema() -> Value {
    let mut one_of = vec![schedule_view_union()];
    one_of.extend(schedule_error_union());
    json!({ "oneOf": one_of })
}

/// The `schedule_list` output contract (dsh `LIST_OUTPUT_SCHEMA`).
#[must_use]
pub fn schedule_list_output_schema() -> Value {
    let mut one_of = vec![json!({ "type": "array", "items": schedule_view_union() })];
    one_of.extend(schedule_error_union());
    json!({ "oneOf": one_of })
}

/// The `schedule_delete` output contract (dsh `DELETE_OUTPUT_SCHEMA`).
#[must_use]
pub fn schedule_delete_output_schema() -> Value {
    let mut one_of = vec![
        json!({
            "type": "object",
            "additionalProperties": false,
            "properties": {
                "id": { "type": "string", "required": true },
                "deleted": { "type": "boolean", "required": true, "const": true },
            },
        }),
        json!({
            "type": "object",
            "additionalProperties": false,
            "properties": {
                "id": { "type": "string", "required": true },
                "deleted": { "type": "boolean", "required": true, "const": false },
                "code": {
                    "type": "string",
                    "required": true,
                    "const": "schedule_not_found",
                },
            },
        }),
    ];
    one_of.extend(schedule_error_union());
    json!({ "oneOf": one_of })
}

/// The `schedule_update` output contract (dsh `UPDATE_OUTPUT_SCHEMA`).
#[must_use]
pub fn schedule_update_output_schema() -> Value {
    let mut one_of = vec![
        schedule_view_union(),
        json!({
            "type": "object",
            "additionalProperties": false,
            "properties": {
                "id": { "type": "string", "required": true },
                "updated": { "type": "boolean", "required": true, "const": false },
                "code": {
                    "type": "string",
                    "required": true,
                    "enum": ["schedule_not_found", "schedule_ended", "schedule_conflict"],
                },
            },
        }),
    ];
    one_of.extend(schedule_error_union());
    json!({ "oneOf": one_of })
}

/// The `ask_user_question` parameter table (the catalog-frozen base).
///
/// # Panics
///
/// Panics when the frozen catalog JSON stops parsing — the generation
/// contract, pinned by the verify suite.
#[must_use]
pub fn ask_user_question_parameters() -> Value {
    serde_json::from_str(crate::catalog_gen::ASK_USER_QUESTION_PARAMETERS_JSON)
        .expect("the frozen ask_user_question table parses")
}

/// The `exit_plan_mode` parameter table (the catalog-frozen base).
///
/// # Panics
///
/// Panics when the frozen catalog JSON stops parsing — the generation
/// contract, pinned by the verify suite.
#[must_use]
pub fn exit_plan_mode_parameters() -> Value {
    serde_json::from_str(crate::catalog_gen::EXIT_PLAN_MODE_PARAMETERS_JSON)
        .expect("the frozen exit_plan_mode table parses")
}

/// The legacy `ask_user_question` output contract (the dsh
/// `defineTool` `output.schema`, verbatim shape).
#[must_use]
pub fn ask_user_question_output_schema() -> Value {
    json!({
        "type": "object",
        "additionalProperties": false,
        "properties": {
            "answers": {
                "type": "array",
                "required": true,
                "items": {
                    "type": "object",
                    "additionalProperties": false,
                    "properties": {
                        "id": { "type": "string", "required": true },
                        "selected": {
                            "type": "array",
                            "required": true,
                            "items": { "type": "string" },
                        },
                        "custom": { "type": "string" },
                    },
                },
            },
        },
    })
}

/// The timed variant's `timeout` parameter (dsh
/// `TIMED_WAIT_PARAMETER`; the default rides the baked wait).
#[must_use]
pub fn timed_timeout_parameter(default_seconds: i64) -> Value {
    json!({
        "type": "integer",
        "description": format!(
            "Wait seconds for the entire batch (default {default_seconds}); omit unless the user specifies a duration. Use -1 only when an answer is required before proceeding."
        ),
    })
}

/// The timed variant's output contract (dsh `registerTimedAskUser`
/// `output.schema`: the oneOf pending/answers pair).
#[must_use]
pub fn timed_ask_user_question_output_schema() -> Value {
    json!({
        "oneOf": [
            {
                "type": "object",
                "additionalProperties": false,
                "properties": {
                    "pending": {
                        "type": "boolean",
                        "enum": [true],
                        "required": true,
                        "description": "True when the foreground wait expired before the user submitted an answer batch. The questions remain answerable; this is not a skipped answer.",
                    },
                    "callId": {
                        "type": "string",
                        "required": true,
                        "description": "Tool call whose unanswered questions remain pending.",
                    },
                    "message": {
                        "type": "string",
                        "required": true,
                        "description": "How to continue while the questions stay answerable.",
                    },
                },
            },
            {
                "type": "object",
                "additionalProperties": false,
                "properties": {
                    "answers": {
                        "type": "array",
                        "required": true,
                        "description": "Submitted answer batch with one item per question. A skipped question has empty selected and no custom; unlike pending, the user has completed the batch.",
                        "items": {
                            "type": "object",
                            "additionalProperties": false,
                            "properties": {
                                "id": {
                                    "type": "string",
                                    "required": true,
                                    "description": "Stable question id echoed from the request.",
                                },
                                "selected": {
                                    "type": "array",
                                    "required": true,
                                    "items": { "type": "string" },
                                    "description": "Selected option labels. Empty with no custom means the user explicitly skipped this question.",
                                },
                                "custom": {
                                    "type": "string",
                                    "description": "Optional free-form answer; omitted for a skipped question.",
                                },
                            },
                        },
                    },
                },
            },
        ],
    })
}

/// The `exit_plan_mode` output contract (dsh plan-mode `output.schema`).
#[must_use]
pub fn exit_plan_mode_output_schema() -> Value {
    json!({
        "type": "object",
        "additionalProperties": false,
        "properties": {
            "approved": { "type": "boolean", "required": true },
        },
    })
}

/// The `session_search` parameter table (the catalog-frozen base).
///
/// # Panics
///
/// Panics when the frozen catalog JSON drifts (the generation gate
/// keeps the constant in sync).
#[must_use]
pub fn session_search_parameters() -> Value {
    serde_json::from_str(crate::session_search_v4::SESSION_SEARCH_PARAMETERS_JSON)
        .expect("the frozen session_search table parses")
}

/// The `session_event_search` parameter table (the catalog-frozen
/// base).
///
/// # Panics
///
/// Panics when the frozen catalog JSON drifts.
#[must_use]
pub fn session_event_search_parameters() -> Value {
    serde_json::from_str(crate::session_search_v4::SESSION_EVENT_SEARCH_PARAMETERS_JSON)
        .expect("the frozen session_event_search table parses")
}

/// The `session_trace` parameter table (the catalog-frozen base).
///
/// # Panics
///
/// Panics when the frozen catalog JSON drifts.
#[must_use]
pub fn session_trace_parameters() -> Value {
    serde_json::from_str(crate::catalog_gen::SESSION_TRACE_PARAMETERS_JSON)
        .expect("the frozen session_trace table parses")
}

/// The `session_event_trace` parameter table (the catalog-frozen
/// base).
///
/// # Panics
///
/// Panics when the frozen catalog JSON drifts.
#[must_use]
pub fn session_event_trace_parameters() -> Value {
    serde_json::from_str(crate::catalog_gen::SESSION_EVENT_TRACE_PARAMETERS_JSON)
        .expect("the frozen session_event_trace table parses")
}

/// The `session_event_read` parameter table (the catalog-frozen base).
///
/// # Panics
///
/// Panics when the frozen catalog JSON drifts.
#[must_use]
pub fn session_event_read_parameters() -> Value {
    serde_json::from_str(crate::catalog_gen::SESSION_EVENT_READ_PARAMETERS_JSON)
        .expect("the frozen session_event_read table parses")
}

// The terminal family (dsh `experimental/tool-terminal/index.ts`): the
// parameter tables freeze the catalog rows outright; the output
// contracts ride the dsh source shapes (the schemastery row form with
// property-level `required`, `oneOf` unions, `const` discriminators).

/// The shared terminal session status union (the dsh
/// `SESSION_STATUS_SCHEMA`): running, or exited with code and signal.
#[must_use]
pub fn terminal_session_status_schema() -> Value {
    json!({
        "oneOf": [
            {
                "type": "object",
                "additionalProperties": false,
                "properties": {
                    "kind": { "type": "string", "required": true, "const": "running" },
                },
            },
            {
                "type": "object",
                "additionalProperties": false,
                "properties": {
                    "kind": { "type": "string", "required": true, "const": "exited" },
                    "exitCode": {
                        "required": true,
                        "oneOf": [{ "type": "integer" }, { "type": "null" }],
                    },
                    "signal": {
                        "required": true,
                        "oneOf": [{ "type": "string" }, { "type": "null" }],
                    },
                },
            },
        ],
    })
}

/// The shared session-snapshot property rows (the dsh
/// `SESSION_SNAPSHOT_PROPERTIES`); the caller folds them into the
/// snapshot object or the array items.
#[must_use]
pub fn terminal_snapshot_properties() -> serde_json::Map<String, Value> {
    let mut properties = serde_json::Map::new();
    properties.insert(
        "sessionId".to_owned(),
        json!({ "type": "string", "required": true }),
    );
    properties.insert("name".to_owned(), json!({ "type": "string" }));
    properties.insert(
        "type".to_owned(),
        json!({ "type": "string", "required": true }),
    );
    properties.insert("pid".to_owned(), json!({ "type": "integer" }));
    properties.insert(
        "status".to_owned(),
        json!({ "oneOf": terminal_session_status_schema()["oneOf"], "required": true }),
    );
    properties
}

/// The `terminal_open` parameter table (the catalog-frozen base).
///
/// # Panics
///
/// Panics when the frozen catalog JSON drifts (the generation gate
/// keeps the constant in sync).
#[must_use]
pub fn terminal_open_parameters() -> Value {
    serde_json::from_str(crate::catalog_gen::TERMINAL_OPEN_PARAMETERS_JSON)
        .expect("the frozen terminal_open table parses")
}

/// The `terminal_open` output contract (the snapshot plus the required
/// motd, the dsh spread shape).
#[must_use]
pub fn terminal_open_output_schema() -> Value {
    let mut properties = terminal_snapshot_properties();
    properties.insert(
        "motd".to_owned(),
        json!({ "type": "string", "required": true }),
    );
    json!({
        "type": "object",
        "additionalProperties": false,
        "properties": properties,
    })
}

/// The `terminal_send` tool description (the composed source
/// conditional: the background sentence rides while the composition
/// bakes the knob on, which the catalog documents).
#[must_use]
pub fn terminal_send_description(background: bool) -> String {
    let base = "Send text to a persistent terminal. By default Enter is submitted and the call waits for a prompt, stdin wait, output silence, timeout, or session exit.";
    if background {
        format!("{base} Background mode returns a job id for job_output/job_kill.")
    } else {
        base.to_owned()
    }
}

/// The `terminal_send` parameter table (the catalog-frozen base; the
/// background key rides while the composition bakes the knob on).
///
/// # Panics
///
/// Panics when the frozen catalog JSON drifts (the generation gate
/// keeps the constant in sync).
#[must_use]
pub fn terminal_send_parameters(background: bool) -> Value {
    let mut table =
        serde_json::from_str::<Value>(crate::catalog_gen::TERMINAL_SEND_PARAMETERS_JSON)
            .expect("the frozen terminal_send table parses");
    if !background {
        table["properties"]
            .as_object_mut()
            .expect("the frozen table carries properties")
            .remove("run_in_background");
    }
    table
}

/// The `terminal_send` output contract (the dsh oneOf: the background
/// acknowledgement or the foreground result).
#[must_use]
pub fn terminal_send_output_schema() -> Value {
    json!({
        "oneOf": [
            {
                "type": "object",
                "additionalProperties": false,
                "properties": {
                    "kind": { "type": "string", "required": true, "const": "background" },
                    "jobId": { "type": "string", "required": true },
                },
            },
            {
                "type": "object",
                "additionalProperties": false,
                "properties": {
                    "kind": { "type": "string", "required": true, "const": "foreground" },
                    "viewport": { "type": "string", "required": true },
                    "waitReason": {
                        "type": "string",
                        "required": true,
                        "enum": ["stdin_read", "inferred_idle", "timeout", "session_exit"],
                    },
                    "sessionStatus": {
                        "oneOf": terminal_session_status_schema()["oneOf"],
                        "required": true,
                    },
                    "truncated": { "type": "boolean", "required": true },
                },
            },
        ],
    })
}

/// The `terminal_read` parameter table (the catalog-frozen base).
///
/// # Panics
///
/// Panics when the frozen catalog JSON drifts.
#[must_use]
pub fn terminal_read_parameters() -> Value {
    serde_json::from_str(crate::catalog_gen::TERMINAL_READ_PARAMETERS_JSON)
        .expect("the frozen terminal_read table parses")
}

/// The `terminal_read` output contract (the bounded scrollback page).
#[must_use]
pub fn terminal_read_output_schema() -> Value {
    json!({
        "type": "object",
        "additionalProperties": false,
        "properties": {
            "text": { "type": "string", "required": true },
            "totalLines": { "type": "integer", "required": true },
            "lineBegin": { "type": "integer", "required": true },
            "lineEnd": { "type": "integer", "required": true },
            "truncated": { "type": "boolean", "required": true },
        },
    })
}

/// The `terminal_signal` parameter table (the catalog-frozen base).
///
/// # Panics
///
/// Panics when the frozen catalog JSON drifts.
#[must_use]
pub fn terminal_signal_parameters() -> Value {
    serde_json::from_str(crate::catalog_gen::TERMINAL_SIGNAL_PARAMETERS_JSON)
        .expect("the frozen terminal_signal table parses")
}

/// The `terminal_signal` output contract (the delivered fact).
#[must_use]
pub fn terminal_signal_output_schema() -> Value {
    json!({
        "type": "object",
        "additionalProperties": false,
        "properties": {
            "delivered": { "type": "boolean", "required": true, "const": true },
            "targetPgid": { "type": "integer", "required": true },
        },
    })
}

/// The `terminal_close` parameter table (the catalog-frozen base).
///
/// # Panics
///
/// Panics when the frozen catalog JSON drifts.
#[must_use]
pub fn terminal_close_parameters() -> Value {
    serde_json::from_str(crate::catalog_gen::TERMINAL_CLOSE_PARAMETERS_JSON)
        .expect("the frozen terminal_close table parses")
}

/// The `terminal_close` output contract (the closed outcome word).
#[must_use]
pub fn terminal_close_output_schema() -> Value {
    json!({
        "type": "object",
        "additionalProperties": false,
        "properties": {
            "sessionId": { "type": "string", "required": true },
            "outcome": {
                "type": "string",
                "required": true,
                "enum": ["closed", "already-closing"],
            },
        },
    })
}

/// The `terminal_list` parameter table (the catalog-frozen base; no
/// rows).
///
/// # Panics
///
/// Panics when the frozen catalog JSON drifts.
#[must_use]
pub fn terminal_list_parameters() -> Value {
    serde_json::from_str(crate::catalog_gen::TERMINAL_LIST_PARAMETERS_JSON)
        .expect("the frozen terminal_list table parses")
}

/// The `terminal_list` output contract (the snapshot array).
#[must_use]
pub fn terminal_list_output_schema() -> Value {
    json!({
        "type": "array",
        "items": {
            "type": "object",
            "additionalProperties": false,
            "properties": terminal_snapshot_properties(),
        },
    })
}

// The persistent twins (dsh `tool-bash-persistent` +
// `tool-pwsh-persistent`): the parameter tables freeze the catalog
// rows; the output contract is the shared plain-string shape.

/// The shared persistent-tool output contract (the dsh
/// `{ type: 'string' }`).
#[must_use]
pub fn persistent_output_schema() -> Value {
    json!({ "type": "string" })
}

/// The persistent `bash` parameter table (the catalog-frozen base).
///
/// # Panics
///
/// Panics when the frozen catalog JSON drifts.
#[must_use]
pub fn persistent_bash_parameters() -> Value {
    serde_json::from_str(crate::catalog_gen::BASH_PERSISTENT_PARAMETERS_JSON)
        .expect("the frozen persistent bash table parses")
}

/// The persistent `pwsh` parameter table (the catalog-frozen base).
///
/// # Panics
///
/// Panics when the frozen catalog JSON drifts.
#[must_use]
pub fn persistent_pwsh_parameters() -> Value {
    serde_json::from_str(crate::catalog_gen::PWSH_PERSISTENT_PARAMETERS_JSON)
        .expect("the frozen persistent pwsh table parses")
}

/// The `present` parameter table (the catalog-frozen base).
///
/// # Panics
///
/// Panics when the frozen catalog JSON drifts.
#[must_use]
pub fn present_parameters() -> Value {
    serde_json::from_str(crate::catalog_gen::PRESENT_PARAMETERS_JSON)
        .expect("the frozen present table parses")
}

/// The `present` output contract (the dsh `output.schema`: the turn the
/// files were declared in plus the canonical file list).
#[must_use]
pub fn present_output_schema() -> Value {
    json!({
        "type": "object",
        "additionalProperties": false,
        "properties": {
            "turn": { "type": "integer", "required": true },
            "files": {
                "type": "array",
                "required": true,
                "items": {
                    "type": "object",
                    "additionalProperties": false,
                    "properties": {
                        "path": { "type": "string", "required": true },
                        "description": { "type": "string" },
                    },
                },
            },
        },
    })
}

#[cfg(test)]
mod tests;

/// Converts the crate's authoring dialect (`required: true` inside a
/// property definition) into the standard JSON Schema form (an
/// object-level `required` array), recursively over every object node.
///
/// The tools registry validates the standard dialect (the dsh catalog
/// emits object-level arrays), so every registration payload crossing
/// the wire passes through this conversion — see
/// `plugin_shell::normalize_register_payload`.
pub fn standardize_required(value: &mut serde_json::Value) {
    match value {
        serde_json::Value::Object(object) => {
            let mut required: Vec<serde_json::Value> = Vec::new();
            for (key, member) in object.iter_mut() {
                if key == "properties" {
                    // Schema nodes keyed by property name: read each
                    // authoring boolean, strip it, recurse, and fold the
                    // name into this object's standard array.
                    if let Some(properties) = member.as_object_mut() {
                        for (name, property) in properties.iter_mut() {
                            // The authoring boolean is read and stripped
                            // BEFORE the recursion: the recursion
                            // replaces an object-level boolean with the
                            // computed array, and stripping after it
                            // would delete that array.
                            let is_required = property
                                .get("required")
                                .and_then(serde_json::Value::as_bool)
                                == Some(true);
                            if is_required && let Some(inner) = property.as_object_mut() {
                                inner.remove("required");
                            }
                            standardize_required(property);
                            if is_required {
                                required.push(serde_json::Value::String(name.clone()));
                            }
                        }
                    }
                } else {
                    standardize_required(member);
                }
            }
            // The authoring dialect also marks whole objects with a
            // boolean `required: true`; the standard form only knows the
            // array.
            if object.get("required").and_then(serde_json::Value::as_bool) == Some(true) {
                object.remove("required");
            }
            if !required.is_empty() {
                object
                    .entry("required")
                    .or_insert(serde_json::Value::Array(required));
            }
        }
        serde_json::Value::Array(items) => {
            for item in items {
                standardize_required(item);
            }
        }
        _ => {}
    }
}

#[cfg(test)]
mod standardization_tests;

#[cfg(test)]
mod normalize_probe;
