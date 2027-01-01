use super::{
    MAX_SAFE_INTEGER, MAX_TIMER_DELAY_MS_I64, boolean_default_property, integer_property,
    number_property, object, optional_any_array_property, optional_any_number_property,
    optional_boolean_property, optional_enum_property, optional_integer_property,
    optional_string_array_property, optional_string_property, optional_unbounded_number_property,
    required_integer_property, required_string_property, string_property,
};
use crate::schema::Properties;
use crate::schema::Property;
use crate::schema::Schema;

/// The `fr-agent-preset` declaration (the preset registry row; the dsh
/// `agent-preset-registry` Config twin in kebab-case).
///
/// One plugin name carries two row shapes the assembly composes
/// side-by-side: the registry row (`agent-preset-registry`, the dsh
/// `Config` — `default` required, `selectedDefault` volatile) and the
/// declaration rows (`preset-standard` et al., the dsh
/// `PresetDefinition` — `id`/`order`/`plugins` with the optional
/// `name`/`description`). The dsh validates the two shapes at different
/// faces (the Loader Config schema vs `presets.register`'s own audit);
/// fr's compile face validates per plugin name, so the declaration is
/// the union of both and either-arm acceptance carries the same fact.
pub(super) fn agent_preset_row() -> Schema {
    Schema::Union {
        alternatives: vec![
            object(vec![
                required_string_property(
                    "default",
                    "Preset id a session naming none runs (the deployment default).",
                ),
                optional_string_property(
                    "selected-default",
                    "Preset id the settings section persisted as the user default; overrides `default` at the next boot.",
                ),
            ]),
            object(vec![
                required_string_property("id", "The preset's stable identifier."),
                optional_string_property("name", "Display name; absent falls back to the id."),
                optional_string_property("description", "One sentence on what the preset is for."),
                optional_any_number_property("order", "Roster sort key; absent sorts last."),
                optional_any_array_property(
                    "plugins",
                    "The declared child plugin list (read-only metadata, never mounted; PRD 19.2 52(e)).",
                ),
            ]),
        ],
        default: None,
        description: None,
    }
}

/// The `fr-agent-default-model` declaration (dsh
/// `packages/core/agent-default-model` Config 1:1): the default
/// `provider` / `model` / `reasoning-effort` every Agent entry point reads
/// at creation time. The dsh base bundle pins `deepseek-official` /
/// `deepseek-flash` explicitly; fr declares the same pair as the rail
/// defaults so a row composed without a config still resolves.
pub(super) fn agent_default_model_row() -> Schema {
    object(vec![
        string_property(
            "provider",
            &[],
            "deepseek-official",
            "Registered provider route Agents start on when the Session has no selection.",
        ),
        string_property(
            "model",
            &[],
            "deepseek-flash",
            "Provider-owned model id Agents start on when the Session has no selection.",
        ),
        optional_enum_property(
            "reasoning-effort",
            &["off", "low", "high", "max"],
            "Default thinking effort; absent means the adapter's own default applies.",
        ),
    ])
}

/// The `fr-subagent` declaration (dsh `subagent` Config 1:1): the
/// provider binding, the model-facing tool name, and the two host
/// capacity keys (dsh `maxDepth` default 1, `maxActiveSubagents` default
/// 8). The single fr row mounts both in-process providers and accepts
/// any registered provider name (Q7A: external providers such as the ACP
/// bridge register at runtime; an unregistered name fails closed at
/// delegation). `provider` selects the `subagent` tool's default
/// provider while the fork twin stays fixed (PRD 19.2 item 41).
pub(super) fn subagent_row() -> Schema {
    Schema::Union {
        alternatives: vec![
            subagent_service_row(),
            subagent_model_selection_settings_row(),
        ],
        default: None,
        description: None,
    }
}

/// The `fr-subagent` service row shape (the dsh `tool-subagent` +
/// `tool-subagent-control` config surface).
fn subagent_service_row() -> Schema {
    object(vec![
        required_string_property(
            "provider",
            "The registered provider the subagent tool starts runs on; any name registered at activation time (an unregistered name fails closed at delegation).",
        ),
        string_property(
            "tool-name",
            &[],
            "subagent",
            "Model-facing tool name; each loaded instance must use a distinct name.",
        ),
        optional_boolean_property(
            "model-selection",
            "Expose optional child provider/model/reasoning_effort fields on the delegation tool; absent keeps them disabled.",
        ),
        boolean_default_property(
            "model-discovery",
            false,
            "Register the shared list_subagent_models tool; enable on only one instance per scope.",
        ),
        boolean_default_property(
            "interrupt",
            true,
            "Register interrupt_agent; false leaves the subagent service interruption API available.",
        ),
        optional_string_property(
            "agent-preset",
            "Default independent child preset id; requires in-process spawn.",
        ),
        optional_string_array_property(
            "allowed-agent-presets",
            "Non-empty preset-id allowlist exposed as the model's optional agent_preset enum; must include agent-preset when both are set.",
        ),
        Property {
            name: "agent-options".to_owned(),
            required: false,
            schema: described(
                object(vec![
                    optional_string_property("provider", "Child LLM provider id default."),
                    optional_string_property("model", "Child LLM model id default."),
                    optional_string_property(
                        "reasoning-effort",
                        "Child reasoning effort default; absent uses the model default.",
                    ),
                    Property {
                        name: "max-tokens".to_owned(),
                        required: false,
                        schema: Schema::Integer {
                            min: Some(1),
                            max: Some(MAX_SAFE_INTEGER),
                            default: None,
                            description: Some(
                                "Child output-token ceiling (positive integer).".to_owned(),
                            ),
                        },
                    },
                ]),
                "Child LLM options applied to every delegation; omitted fields use child-loop defaults.",
            ),
        },
        Property {
            name: "max-depth".to_owned(),
            required: false,
            schema: Schema::Union {
                alternatives: vec![
                    Schema::Integer {
                        min: Some(0),
                        max: Some(MAX_SAFE_INTEGER),
                        default: None,
                        description: None,
                    },
                    Schema::String {
                        candidates: vec!["provider-managed".to_owned()],
                        default: None,
                        description: None,
                    },
                ],
                default: Some(serde_json::json!(1)),
                description: Some(
                    "Default delegation depth for tools without an explicit limit; \"provider-managed\" leaves the recursion budget to the provider."
                        .to_owned(),
                ),
            },
        },
        integer_property(
            "max-active-subagents",
            1,
            Some(MAX_SAFE_INTEGER),
            8,
            "Maximum live children sharing uninterrupted continuable parent links (minimum 1, default 8). Workflow parallel agent() concurrency is bounded by workflow-ptc max-concurrent-agents and must not exceed this value, or excess starts fail with ACTIVATION_LIMIT_REACHED and abort the workflow. Overriding this row's config replaces the whole config object, so keep provider and any desired optional keys.",
        ),
    ])
}

/// Attaches a description to one nested object schema.
fn described(mut schema: Schema, description: &str) -> Schema {
    if let Schema::Object {
        description: slot, ..
    } = &mut schema
    {
        *slot = Some(description.to_owned());
    }
    schema
}

/// The `subagent-model-selection-settings` row shape (the Host
/// model-selection setting namespace; dsh
/// `tool-subagent/model-selection-settings` Config).
fn subagent_model_selection_settings_row() -> Schema {
    object(vec![
        Property {
            name: "enabled".to_owned(),
            required: true,
            schema: Schema::Boolean {
                default: Some(false),
                description: Some("Whether explicit child route selection is enabled.".to_owned()),
            },
        },
        Property {
            name: "allowed-models".to_owned(),
            required: false,
            schema: Schema::Array {
                items: Box::new(object(vec![
                    required_string_property("provider", "Authorized LLM provider id."),
                    required_string_property("model", "Authorized exact model id."),
                ])),
                default: Some(serde_json::json!([])),
                description: Some(
                    "Exact child provider/model routes the setting authorizes.".to_owned(),
                ),
            },
        },
        Property {
            name: "default-model".to_owned(),
            required: false,
            schema: described(
                object(vec![
                    required_string_property("provider", "Default child LLM provider id."),
                    required_string_property("model", "Default child LLM model id."),
                ]),
                "Route replacing parent inheritance for children started without route fields.",
            ),
        },
    ])
}

/// The `fr-subagent-acp` declaration (dsh `subagent-acp` Config 1:1,
/// kebab-case keys): the provider name, the child executable and its
/// arguments, the permission policy, the explicit child environment, and
/// the two dispose graces. The graces stay plain numbers in the rail (dsh
/// `z.number()`); the activation-time constructor enforces the positive
/// finite bound against the shared timer ceiling.
pub(super) fn subagent_acp_row() -> Schema {
    object(vec![
        string_property(
            "provider-name",
            &[],
            "acp",
            "Provider name on the subagents registry.",
        ),
        required_string_property("command", "The executable to spawn for each run."),
        optional_string_array_property("args", "Arguments passed to the command."),
        string_property(
            "permission",
            &["allow", "reject"],
            "reject",
            "How the child's permission prompts are auto-answered.",
        ),
        Property {
            name: "env".to_owned(),
            required: false,
            schema: Schema::Dict {
                values: Box::new(Schema::String {
                    candidates: Vec::new(),
                    default: None,
                    description: None,
                }),
                description: Some(
                    "Extra environment entries merged over the credential-scrubbed parent environment."
                        .to_owned(),
                ),
            },
        },
        number_property(
            "dispose-eof-grace-ms",
            None,
            None,
            6_000.0,
            "EOF-driven quiesce grace for the child on dispose.",
        ),
        number_property(
            "dispose-grace-ms",
            None,
            None,
            3_000.0,
            "Failure-observation and termination-escalation grace.",
        ),
    ])
}

/// The `fr-acp` row: the ACP server entry's deployment route and the
/// `session/list` page size (the dsh `AcpConfig`).
pub(super) fn acp_row() -> Schema {
    object(vec![
        optional_string_property(
            "provider",
            "Deployment provider route for ACP-created agents; absent declares no route.",
        ),
        optional_string_property(
            "model",
            "Deployment model for ACP-created agents; absent declares no route.",
        ),
        integer_property(
            "session-list-page-size",
            1,
            Some(MAX_SAFE_INTEGER),
            100,
            "Maximum summaries returned by one session/list page.",
        ),
    ])
}

/// The `fr-sdk` row (the dsh sdk-jsonrpc-server `JsonRpcConfig` 1:1):
/// the deployment key reporting max-token termination as an accepted
/// result (default false, the dsh `Schema.boolean().default(false)`
/// twin; the shipped sdk bundle maps the environment variable the Q1A
/// way, PRD decision 48) plus the bounded `initialize` startup wait
/// (`startup-wait-ms`, natural up to the dsh `MAX_TIMER_DELAY_MS`,
/// default 0).
pub(super) fn sdk_row() -> Schema {
    object(vec![
        boolean_default_property(
            "max-tokens-as-success",
            false,
            "Report max-token turn/subagent termination as a successful SDK result.",
        ),
        integer_property(
            "startup-wait-ms",
            0,
            Some(MAX_TIMER_DELAY_MS_I64),
            0,
            "Longest initialize wait, in milliseconds, for startup work (MCP first connections) that finishes after Loader settlement; 0 skips it.",
        ),
        boolean_default_property(
            "agent-presets",
            false,
            "Compose SDK Sessions from the agent preset registry (the sdk-preset profile enables it).",
        ),
        string_property(
            "profile",
            &[],
            "sdk",
            "Profile name rendered in the SDK help and diagnostics (the sdk-preset bundle sets sdk-preset).",
        ),
    ])
}

/// The `fr-tui` row (the dsh `TuiConfig.showReasoning` twin at the pinned
/// tui commit): the one reasoning-display deployment key. The schema
/// default stays true (the dsh `z.boolean().default(true)` twin); the
/// plugin applies the same fallback when the key is absent from the
/// activation config (PRD 18.2 reasoning display, decision 52).
pub(super) fn tui_row() -> Schema {
    object(vec![
        boolean_default_property(
            "show-reasoning",
            true,
            "Render model reasoning blocks in the timeline (settled and streamed).",
        ),
        string_property(
            "theme",
            &["auto", "dark", "light"],
            "auto",
            "Terminal palette: dark, light, or auto-detect the reported background.",
        ),
        boolean_default_property(
            "alternate-screen",
            true,
            "Use the alternate screen for the TUI; false keeps the session on the main screen.",
        ),
        string_property(
            "tui-mode",
            &["fullscreen", "regular"],
            "fullscreen",
            "TUI presentation mode: fullscreen (alternate screen) or regular (main screen).",
        ),
        boolean_default_property(
            "exit-transcript",
            false,
            "Print the final transcript after the TUI restores the terminal.",
        ),
        optional_enum_property(
            "fullscreen-exit-output",
            &["transcript", "resume-hint"],
            "Output printed after leaving the fullscreen TUI: transcript or resume-hint (absent prints nothing).",
        ),
        integer_property(
            "editor-padding-x",
            0,
            Some(3),
            0,
            "Horizontal padding inside the TUI composer, in cells per side.",
        ),
        integer_property(
            "output-pad",
            0,
            Some(1),
            1,
            "Horizontal transcript padding in cells per side (pi outputPad).",
        ),
        boolean_default_property(
            "show-hardware-cursor",
            false,
            "Place the terminal hardware cursor; false draws a reverse-video block cursor.",
        ),
        integer_property(
            "autocomplete-max-visible",
            3,
            Some(20),
            5,
            "Maximum visible TUI completion rows (3..=20).",
        ),
        integer_property(
            "terminal-scrollback",
            500,
            Some(50000),
            4000,
            "Retained scrollback lines for the /terminal attach overlay.",
        ),
        Property {
            name: "keybindings".to_owned(),
            required: false,
            schema: Schema::Dict {
                values: Box::new(Schema::String {
                    candidates: Vec::new(),
                    default: None,
                    description: None,
                }),
                description: Some(
                    "Action name to key chord overrides, e.g. {\"search\":\"ctrl+shift+f\"}."
                        .to_owned(),
                ),
            },
        },
    ])
}

/// The PTC launch carrier union property (dsh `LaunchConfig`).
fn ptc_launch_property() -> Property {
    Property {
            name: "launch".to_owned(),
            required: false,
            schema: Schema::Union {
                alternatives: vec![
                    object(vec![
                        Property {
                            name: "kind".to_owned(),
                            required: true,
                            schema: Schema::String {
                                candidates: vec!["node-script".to_owned()],
                                default: None,
                                description: Some("Run an installed Node bootstrap.".to_owned()),
                            },
                        },
                        required_string_property("executable", "Node executable name or path."),
                        optional_string_property(
                            "bootstrap-path",
                            "Absolute preinstalled bootstrap path.",
                        ),
                    ]),
                    object(vec![
                        Property {
                            name: "kind".to_owned(),
                            required: true,
                            schema: Schema::String {
                                candidates: vec!["embedded".to_owned()],
                                default: None,
                                description: Some("Run the embedded PTC worker.".to_owned()),
                            },
                        },
                        required_string_property("executable", "Embedded worker executable."),
                        optional_string_property(
                            "bootstrap-path",
                            "Ignored for the embedded carrier.",
                        ),
                    ]),
                ],
                default: None,
                description: Some(
                    "Worker invocation in the subprocess execution world; omission selects the local carrier (node-script with the node executable).".to_owned(),
                ),
            },
        }
}

/// The `fr-ptc` row: the PTC runtime deployment table (the dsh
/// `NodeConfig` defaults at config.ts lines 31-44; the integer budgets
/// are safe-integer numbers in the loader's own accounting).
pub(super) fn ptc_row() -> Schema {
    object(vec![
        boolean_default_property(
            "disable-node-api",
            false,
            "Restrict the program-visible API surface to ECMAScript built-ins, standard timers, console, inspect, Image, and host bindings.",
        ),
        integer_property(
            "timeout-ms",
            1,
            Some(MAX_SAFE_INTEGER),
            120_000,
            "Default elapsed deadline, including nested tool and approval waits.",
        ),
        integer_property(
            "max-timeout-ms",
            1,
            Some(MAX_SAFE_INTEGER),
            600_000,
            "Maximum numeric elapsed budget accepted by resolve.",
        ),
        integer_property(
            "max-output-bytes",
            4,
            Some(MAX_SAFE_INTEGER),
            67_108_864,
            "Combined serialized output and completion or diagnostic byte cap.",
        ),
        integer_property(
            "max-old-generation-size-mb",
            1,
            Some(MAX_SAFE_INTEGER),
            512,
            "V8 old-generation heap limit in MiB; native allocations excluded.",
        ),
        integer_property(
            "max-message-bytes",
            1,
            Some(MAX_SAFE_INTEGER),
            134_217_728,
            "Maximum control frame, outstanding argument and queued control-output bytes.",
        ),
        integer_property(
            "max-pending-calls",
            1,
            Some(MAX_SAFE_INTEGER),
            128,
            "Maximum simultaneous host binding calls accepted from a program.",
        ),
        integer_property(
            "stop-grace-ms",
            1,
            Some(MAX_SAFE_INTEGER),
            3_000,
            "Time to wait for cooperative stop acknowledgment before terminating the process.",
        ),
        integer_property(
            "grace-ms",
            1,
            Some(MAX_SAFE_INTEGER),
            3_000,
            "Managed process termination and output-drain grace in milliseconds.",
        ),
        ptc_launch_property(),
        integer_property(
            "max-sub-calls-per-minute",
            1,
            Some(MAX_SAFE_INTEGER),
            1_024,
            "Nested tool-call attempts per minute of resolved runtime timeout.",
        ),
        integer_property(
            "max-parallel-sub-calls",
            1,
            Some(MAX_SAFE_INTEGER),
            10,
            "Maximum overlapping concurrency-safe program sub-calls.",
        ),
        string_property(
            "execution-mode",
            &["persistent-in-memory"],
            "persistent-in-memory",
            "Removed; only the former default persistent-in-memory is accepted as a no-op.",
        ),
        boolean_default_property(
            "script-persistence",
            false,
            "Removed; only the former default false is accepted as a no-op.",
        ),
        boolean_default_property(
            "repl-scoped",
            true,
            "Removed; only the former default true is accepted as a no-op.",
        ),
    ])
}

/// The `fr-llm-retry` declaration: the executor owns no config (dsh
/// `z.object({})`; providers carry `retryPolicy` under their own rows) —
/// an empty closed object rejects any key at assembly time (the dsh
/// schema layer gate; the plugin's `validateConfig` copy keeps the dsh
/// wording for the config-relay slice).
pub(super) fn llm_retry_row() -> Schema {
    let properties = Properties::try_from(Vec::new()).expect("the empty rail carries unique keys");
    Schema::Object {
        properties,
        additional_properties: false,
        description: Some(
            "The provider-retry executor has no config; providers own retry-policy              (PRD decision 47-2A)."
                .to_owned(),
        ),
    }
}

/// The `fr-llm-deepseek` declaration: the model-selection rail keys the
/// host reads when baking the entry facts (`provider`/`model`/`reasoning-effort`,
/// plus the adapter's endpoint key). The row's remaining deployment keys
/// stay open (`additional_properties`) until their own schema slice lands,
/// so existing rows keep validating; the rail itself is exactly the dsh
/// base `agent-default-model` row twin (provider/model defaults, dsh
/// base/cordis.patch.yml:88-94).
pub(super) fn llm_deepseek_row() -> Schema {
    let properties = Properties::try_from(vec![
        string_property(
            "provider",
            &[],
            "deepseek-official",
            "The provider route key this adapter serves.",
        ),
        string_property(
            "model",
            &[],
            "deepseek-flash",
            "The default model id Agents start with.",
        ),
        optional_enum_property(
            "reasoning-effort",
            &["off", "low", "high", "max"],
            "Default thinking effort; absent means the adapter's own default applies.",
        ),
        optional_string_property(
            "base-url",
            "Endpoint base; `$DEEPSEEK_BASE_URL` (trusted layers) overrides at activation.",
        ),
        string_property(
            "api-key-env",
            &[],
            "DEEPSEEK_API_KEY",
            "Environment variable carrying the DeepSeek API key.",
        ),
        integer_property(
            "models-timeout-ms",
            1,
            Some(2_147_483_647),
            5_000,
            "Deadline of one model-listing request and of a first-use wait, in milliseconds.",
        ),
        integer_property(
            "models-max-age-ms",
            0,
            Some(MAX_SAFE_INTEGER),
            600_000,
            "Interval between automatic model-listing refreshes after first use, in milliseconds; zero refreshes on each access only.",
        ),
    ])
    .expect("the rail declaration carries unique keys");
    Schema::Object {
        properties,
        additional_properties: true,
        description: None,
    }
}

/// The `fr-llm-openai` / `fr-llm-anthropic` declaration: one open
/// `providers` dict of per-route profile objects. The profile keys are
/// owned by the provider's `resolve_route_profile` (dsh `llm-pi-ai`
/// `providers` dict, LLM contract D10b); the rail validates the outer
/// shape and keeps unknown profile keys to the provider's own parser so
/// the diagnostic text stays single-sourced.
pub(super) fn provider_models_property() -> Property {
    Property {
        name: "models".to_owned(),
        required: false,
        schema: Schema::Array {
            items: Box::new(Schema::Object {
                properties: Properties::try_from(vec![
                    required_string_property("id", "Model identifier sent on the wire."),
                    optional_string_property("name", "Human-facing model name."),
                    optional_integer_property("context-window", 1, "Context window token count."),
                    optional_integer_property("max-tokens", 1, "Maximum output tokens."),
                    optional_string_array_property("input", "Accepted input modalities."),
                    Property {
                        name: "reasoning-efforts".to_owned(),
                        required: false,
                        schema: Schema::Union {
                            alternatives: vec![
                                Schema::Boolean {
                                    default: None,
                                    description: None,
                                },
                                Schema::Dict {
                                    values: Box::new(Schema::Union {
                                        alternatives: vec![
                                            Schema::String {
                                                candidates: Vec::new(),
                                                default: None,
                                                description: None,
                                            },
                                            Schema::Any {
                                                description: Some(
                                                    "Null disables a level's wire override."
                                                        .to_owned(),
                                                ),
                                            },
                                        ],
                                        default: None,
                                        description: None,
                                    }),
                                    description: Some("Level name to wire spelling.".to_owned()),
                                },
                            ],
                            default: None,
                            description: Some(
                                "Off, or a mapping of reasoning level names to wire values."
                                    .to_owned(),
                            ),
                        },
                    },
                ])
                .expect("model rows own unique properties"),
                additional_properties: true,
                description: Some("One hand-declared model entry.".to_owned()),
            }),
            default: None,
            description: Some("Explicit model catalog for this hand-declared provider.".to_owned()),
        },
    }
}

pub(super) fn llm_provider_row(plugin: &str) -> Schema {
    let protocols: &[&str] = if plugin == "fr-llm-openai" {
        &["openai-completions", "openai-responses"]
    } else {
        &["anthropic-messages"]
    };
    let profile_properties = vec![
        optional_string_property("display-name", "Human-facing provider name."),
        optional_string_property("api-key-env", "Credential reference used by this provider."),
        optional_enum_property(
            "api",
            protocols,
            "Wire protocol for this hand-declared provider.",
        ),
        optional_string_property("base-url", "Provider endpoint base URL."),
        provider_models_property(),
        optional_integer_property(
            "default-context-window",
            1,
            "Default context capacity for models.",
        ),
        optional_integer_property(
            "default-max-tokens",
            1,
            "Default output capacity for models.",
        ),
        optional_string_array_property("default-input", "Default request modalities."),
    ];
    let profile = Schema::Object {
        properties: Properties::try_from(profile_properties)
            .expect("provider profile owns unique properties"),
        additional_properties: true,
        description: Some(
            "One hand-declared provider route profile (api/base-url/models/api-key-env/compat/retry-policy; provider-owned keys, LLM contract D10b)."
                .to_owned(),
        ),
    };
    let default_provider = if plugin == "fr-llm-openai" {
        "openai"
    } else {
        "anthropic"
    };
    let properties = Properties::try_from(vec![
        string_property(
            "provider",
            &[],
            default_provider,
            "The provider route key this adapter serves as the primary agent route.",
        ),
        optional_string_property(
            "model",
            "The default model id the primary agent route starts with; hand-declared with the route's models.",
        ),
        optional_enum_property(
            "reasoning-effort",
            &["off", "low", "high", "max"],
            "Default thinking effort; absent means the adapter's own default applies.",
        ),
        Property {
            name: "providers".to_owned(),
            required: false,
            schema: Schema::Dict {
                values: Box::new(profile),
                description: Some(
                    "Provider route key to profile; empty keeps the plugin dormant.".to_owned(),
                ),
            },
        },
    ])
    .expect("the provider rail carries unique keys");
    Schema::Object {
        properties,
        additional_properties: false,
        description: Some(format!(
            "The {plugin} provider-routes rail; profiles are hand-declared, no built-in catalog (PRD decision 37/42)."
        )),
    }
}

/// The `fr-session-title` declaration (dsh session-title Config 1:1,
/// kebab-case keys): the three required deterministic-fallback and
/// accepted-title limits with no defaults (the bundle rows supply
/// 5/40/80). The cross-field `fallback-max-bytes` <= `max-title-bytes`
/// bound is the activation-time revalidation (the 002/22d judgment).
pub(super) fn session_title_row() -> Schema {
    object(vec![
        required_integer_property(
            "fallback-max-words",
            1,
            "Maximum whitespace-delimited words in the built-in fallback title.",
        ),
        required_integer_property(
            "fallback-max-bytes",
            1,
            "Maximum UTF-8 bytes in the built-in fallback title.",
        ),
        required_integer_property(
            "max-title-bytes",
            1,
            "Maximum UTF-8 bytes in any accepted title.",
        ),
    ])
}

/// The `fr-session-title-first-prompt-llm` declaration (dsh
/// session-title-first-prompt-llm Config 1:1, kebab-case keys): the
/// provider's two title-length targets plus the five shared execution
/// controls, all required with no defaults (the bundle row supplies
/// 5/10/4096/4096/60000). The `timeout-ms` ceiling is the shared timer
/// bound (2^31-1); `provider`/`model` are the optional explicit route
/// pair the execution library resolves together.
pub(super) fn session_title_first_prompt_row() -> Schema {
    object(vec![
        required_integer_property("target-words", 1, "Target word count for non-CJK titles."),
        required_integer_property(
            "target-cjk-characters",
            1,
            "Target character count for Chinese, Japanese, or Korean titles.",
        ),
        required_integer_property(
            "max-input-bytes",
            1,
            "Maximum UTF-8 bytes in the provider-prepared user input.",
        ),
        required_integer_property(
            "max-output-tokens",
            1,
            "Output-token cap for the title request, independent of conversation requests.",
        ),
        Property {
            name: "timeout-ms".to_owned(),
            required: true,
            schema: Schema::Integer {
                min: Some(1),
                max: Some(2_147_483_647),
                default: None,
                description: Some(
                    "End-to-end auxiliary request deadline in milliseconds.".to_owned(),
                ),
            },
        },
    ])
}

/// One exact provider/model route object (the dsh `exact` schema).
fn auxiliary_route_object() -> Schema {
    object(vec![
        required_string_property("provider", "Provider route key."),
        required_string_property("model", "Model id."),
    ])
}

/// The shared fields of one managed MCP server entry (dsh
/// `McpManagedServerEntry`); the row plugin rejects `enabled`.
fn mcp_server_entry_properties(include_enabled: bool) -> Vec<Property> {
    let mut properties = vec![
        Property {
            name: "transport".to_owned(),
            required: true,
            schema: Schema::String {
                candidates: vec!["stdio".to_owned(), "streamable-http".to_owned()],
                default: None,
                description: Some("Which transport the instance uses.".to_owned()),
            },
        },
        optional_string_property("command", "stdio: executable used to start the server."),
        optional_string_array_property(
            "args",
            "stdio: arguments passed without shell interpolation.",
        ),
        Property {
            name: "env".to_owned(),
            required: false,
            schema: Schema::Dict {
                values: Box::new(Schema::String {
                    candidates: Vec::new(),
                    default: None,
                    description: None,
                }),
                description: Some("stdio: extra child environment.".to_owned()),
            },
        },
        optional_string_property("cwd", "stdio: working directory for the child process."),
        optional_string_property("url", "streamable-http: MCP endpoint URL."),
        Property {
            name: "headers".to_owned(),
            required: false,
            schema: Schema::Dict {
                values: Box::new(Schema::String {
                    candidates: Vec::new(),
                    default: None,
                    description: None,
                }),
                description: Some("streamable-http: extra request headers.".to_owned()),
            },
        },
    ];
    if include_enabled {
        properties.push(optional_boolean_property(
            "enabled",
            "Durable intent: whether the entry asks for a running instance.",
        ));
    }
    properties.extend([
        optional_any_number_property(
            "tool-call-timeout-ms",
            "Per-tool-call timeout override in milliseconds.",
        ),
        Property {
            name: "startup-timeout-ms".to_owned(),
            required: false,
            schema: Schema::Integer {
                min: Some(1),
                max: Some(2_147_483_647),
                default: Some(30_000),
                description: Some("Per-attempt startup budget in milliseconds.".to_owned()),
            },
        },
        optional_any_number_property(
            "close-timeout-ms",
            "Cleanup budget override in milliseconds.",
        ),
        Property {
            name: "reconnect".to_owned(),
            required: false,
            schema: Schema::Any {
                description: Some(
                    "Reconnect policy; omission uses the mcp-client defaults.".to_owned(),
                ),
            },
        },
        string_property(
            "tool-loading",
            &["eager", "on-demand"],
            "eager",
            "Whether the server's tools load eagerly or on demand.",
        ),
    ]);
    properties
}

/// The `fr-mcp-manager` declaration (dsh `dsh-mcp-manager` Config): the
/// managed `servers` map keyed by server name.
pub(super) fn mcp_manager_row() -> Schema {
    object(vec![Property {
        name: "servers".to_owned(),
        required: false,
        schema: Schema::Dict {
            values: Box::new(object(mcp_server_entry_properties(true))),
            description: Some("Managed servers keyed by server name.".to_owned()),
        },
    }])
}

/// The `fr-mcp-manager-server` declaration (dsh
/// `dsh-mcp-manager/server` Config): one server row beside the manager.
pub(super) fn mcp_manager_server_row() -> Schema {
    let mut properties = vec![required_string_property(
        "server-name",
        "Server name and tool namespace, unique among the manager's servers.",
    )];
    properties.extend(mcp_server_entry_properties(false));
    object(properties)
}

/// The `fr-terminal-panel` declaration (dsh `dsh-terminal-panel`
/// Config 1:1, kebab-case keys): the sidebar-terminal backend controls
/// plus the two user-terminal tool switches fr honors.
pub(super) fn terminal_panel_row() -> Schema {
    object(vec![
        string_property(
            "backend-type",
            &[],
            "shell",
            "Terminal registry type served by sidebar terminals.",
        ),
        integer_property("cols", 2, Some(65_535), 160, "Initial column count."),
        integer_property("rows", 1, Some(65_535), 40, "Initial row count."),
        optional_string_array_property(
            "preferred-shells",
            "Executable names tried among the discovered shells before the default shell.",
        ),
        Property {
            name: "environment".to_owned(),
            required: false,
            schema: Schema::Dict {
                values: Box::new(Schema::String {
                    candidates: Vec::new(),
                    default: None,
                    description: None,
                }),
                description: Some("Variables added to Agent terminal environments.".to_owned()),
            },
        },
        integer_property(
            "startup-silence-ms",
            1,
            Some(2_147_483_647),
            300,
            "Silence that ends terminal startup.",
        ),
        integer_property(
            "startup-timeout-ms",
            1,
            Some(2_147_483_647),
            15_000,
            "Bound on terminal startup.",
        ),
        integer_property(
            "prompt-silence-ms",
            1,
            Some(2_147_483_647),
            300,
            "Silence before a send checks the foreground.",
        ),
        integer_property(
            "probe-interval-ms",
            1,
            Some(2_147_483_647),
            1_000,
            "Minimum interval between foreground inspections.",
        ),
        integer_property(
            "idle-silence-ms",
            1,
            Some(2_147_483_647),
            3_000,
            "Silence that ends a send as inferred_idle.",
        ),
        integer_property(
            "timeout-ms",
            1,
            Some(2_147_483_647),
            30_000,
            "The send bound.",
        ),
        integer_property(
            "max-read-bytes",
            64,
            None,
            262_144,
            "UTF-8 bound on screen reads, send output and startup output.",
        ),
        boolean_default_property(
            "read-user-terminals",
            true,
            "Register the two user-terminal tools.",
        ),
    ])
}

/// The `fr-latest-reminder` declaration (dsh `dsh-latest-reminder`
/// Config 1:1, kebab-case keys): the reminder language and the fallback
/// IANA zone.
pub(super) fn latest_reminder_row() -> Schema {
    object(vec![
        Property {
            name: "language".to_owned(),
            required: false,
            schema: Schema::String {
                candidates: ["zh", "en", "ja", "es", "fr", "de", "ru", "pt"]
                    .into_iter()
                    .map(str::to_owned)
                    .collect(),
                default: None,
                description: Some(
                    "Language of the weekday and language segments; omit to use the host process language, or English when it has no entry."
                        .to_owned(),
                ),
            },
        },
        optional_string_property(
            "time-zone",
            "Zone of the date when the person's message reports no browser zone.",
        ),
    ])
}

/// The `fr-session-auto-resume` declaration (dsh `dsh-session-auto-resume`
/// Config 1:1, kebab-case keys): the two startup policies and the settle /
/// concurrency / selection limits.
pub(super) fn session_auto_resume_row() -> Schema {
    let policy = |name: &str, default: &str, description: &str| Property {
        name: name.to_owned(),
        required: false,
        schema: Schema::String {
            candidates: ["resume", "ask", "off"]
                .into_iter()
                .map(str::to_owned)
                .collect(),
            default: Some(default.to_owned()),
            description: Some(description.to_owned()),
        },
    };
    object(vec![
        policy(
            "policy",
            "resume",
            "Interrupted Sessions after a previous Host process that settled: resume, ask, or off.",
        ),
        policy(
            "unsettled-policy",
            "ask",
            "Interrupted Sessions after a previous Host process that stopped before settling: resume, ask, or off.",
        ),
        integer_property(
            "settle-ms",
            0,
            Some(MAX_SAFE_INTEGER),
            60_000,
            "Milliseconds after startup and after the latest restoration start before the process counts as settled.",
        ),
        integer_property(
            "concurrency",
            1,
            Some(MAX_SAFE_INTEGER),
            2,
            "Most Sessions restored at the same time.",
        ),
        integer_property(
            "selection-limit",
            0,
            Some(MAX_SAFE_INTEGER),
            10,
            "Most undecided Sessions the recovery card lists one by one; above it the user continues all or none.",
        ),
    ])
}

/// The `fr-auxiliary-model` declaration (dsh `dsh-auxiliary-model` Config
/// 1:1, kebab-case keys): the shared model selection, the shared reasoning
/// effort, and the automatic candidate order.
pub(super) fn auxiliary_model_row() -> Schema {
    let route = auxiliary_route_object();
    object(vec![
        Property {
            name: "model".to_owned(),
            required: false,
            schema: Schema::Union {
                alternatives: vec![
                    Schema::String {
                        candidates: vec!["automatic".to_owned()],
                        default: None,
                        description: None,
                    },
                    route.clone(),
                ],
                default: Some(serde_json::json!("automatic")),
                description: Some(
                    "Shared default: automatic selects the first listed candidate, then the caller's primary model; or pin {provider, model}."
                        .to_owned(),
                ),
            },
        },
        optional_string_property(
            "reasoning-effort",
            "Preferred level for tasks that inherit the shared model's effort.",
        ),
        Property {
            name: "candidates".to_owned(),
            required: false,
            schema: Schema::Array {
                items: Box::new(route),
                default: Some(serde_json::json!([
                    { "provider": "deepseek-account", "model": "deepseek-flash" },
                    { "provider": "deepseek-official", "model": "deepseek-flash" },
                ])),
                description: Some(
                    "Deployment order for Automatic. Missing entries allow the next candidate."
                        .to_owned(),
                ),
            },
        },
    ])
}

/// The `fr-auxiliary-model-slot` declaration (dsh
/// `dsh-auxiliary-model/slot` Config 1:1): one task's live model and
/// reasoning-effort preference row.
pub(super) fn auxiliary_model_slot_row() -> Schema {
    let route = auxiliary_route_object();
    object(vec![
        required_string_property(
            "task",
            "The task id (the dsh row id's auxiliary-model-<task> suffix).",
        ),
        Property {
            name: "model".to_owned(),
            required: false,
            schema: Schema::Union {
                alternatives: vec![
                    Schema::String {
                        candidates: vec!["auxiliary".to_owned(), "primary".to_owned()],
                        default: None,
                        description: None,
                    },
                    route,
                ],
                default: None,
                description: Some(
                    "Follow the shared or primary model, or pin a provider and model.".to_owned(),
                ),
            },
        },
        optional_string_property(
            "reasoning-effort",
            "Override the effort for this task only.",
        ),
    ])
}

/// The `fr-session-projection-cache` declaration: both write-behind
/// throttles are required deployment choices (the dsh `Config`), stated
/// explicitly by the composition (REQ-FR-SESSION-23).
pub(super) fn projection_cache_row() -> Schema {
    object(vec![
        required_integer_property(
            "write-every-events",
            1,
            "Committed events per session that force a durable checkpoint write between mandatory points.",
        ),
        required_integer_property(
            "write-interval-ms",
            1,
            "Longest time a dirty checkpoint may stay unwritten between mandatory points, in milliseconds.",
        ),
    ])
}

/// The `fr-agent-loop` row (dsh `dsh-agent-loop` Config): the loop
/// scheduler's per-step parallel cap plus the deprecated-and-ignored
/// `agents` field (dsh 0.4 `z.any()`; create and resume Agents through
/// `ctx.agents`).
pub(super) fn agent_loop_row() -> Schema {
    object(vec![
        integer_property(
            "max-parallel-tool-calls",
            1,
            Some(MAX_SAFE_INTEGER),
            10,
            "Maximum parallel-safe calls in flight per agent step; 1 is serial.",
        ),
        Property {
            name: "agents".to_owned(),
            required: false,
            schema: Schema::Any {
                description: Some(
                    "Deprecated and ignored. Create and resume Agents through ctx.agents."
                        .to_owned(),
                ),
            },
        },
    ])
}

/// The `fr-system-prompt` row: the dsh `dsh-system-prompt` presentation
/// switches plus the `dsh-agent-instructions` loader keys (the single
/// system-prompt plugin carries both faces).
pub(super) fn system_prompt_row() -> Schema {
    object(vec![
        boolean_default_property(
            "include-harness-identity",
            true,
            "Include the fixed harness identity before the deployment persona.",
        ),
        boolean_default_property(
            "include-runtime-context",
            true,
            "Include optional runtime-context snapshots in model history; required context remains.",
        ),
        optional_string_property(
            "persona-prefix",
            "Deployment-wide persona prefix rendered before first-party guidance; omitted renders nothing.",
        ),
        optional_string_property(
            "persona-suffix",
            "Deployment-wide persona suffix rendered after first-party guidance; omitted renders nothing.",
        ),
        optional_string_array_property(
            "tool-order",
            "Model-facing tool names in order with the rest marker exactly once; omitted orders lexicographically.",
        ),
        optional_string_array_property(
            "project-root-markers",
            "Directory entries that identify the project root while walking upward from the current working directory.",
        ),
        number_property(
            "max-bytes",
            None,
            None,
            65_536.0,
            "UTF-8 byte cap for one rendered baseline or dynamic batch; non-positive or non-finite disables loading.",
        ),
        optional_unbounded_number_property(
            "max-source-bytes",
            "Maximum UTF-8 bytes read from one instruction file; larger files are ignored.",
        ),
    ])
}
